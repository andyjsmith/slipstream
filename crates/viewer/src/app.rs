//! The program around the windows: where input goes, what is shown, and which screens the desktop should have.

use crate::{
    file, keys,
    layout::{desktop_size, fit_below, nearer_step, chosen, to_pixels, to_remote, window_under, Area},
    prefs::Prefs,
    screen::{self, Job, Options, Overlay, Report},
    system::{self, Grab},
    ui::{self, Act, Page, Screen, View},
    video::Surface,
    Args, Opened,
};
use anyhow::{Context, Result};
use slip_client::{camera, hosts::{host_of, Hosts}, link::{self, Answer, Link, Shared, Target}, sound, transfers::Give, usb};
use slip_clipboard::{Copied, Look};
use slip_proto::{ClientMsg, CursorImage, MouseButton, ScreenMode, TouchPhase, MAX_FINGERS, MAX_SCREENS};
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{atomic::Ordering::Relaxed, mpsc, Arc},
    time::{Duration, Instant},
};
use tokio::sync::mpsc::UnboundedSender;
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event::{ElementState, MouseScrollDelta, StartCause, Touch, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    keyboard::{KeyCode, ModifiersState, PhysicalKey},
    monitor::MonitorHandle,
    window::{Cursor, CursorGrabMode, CustomCursor, Fullscreen, Icon, Window, WindowAttributes, WindowId},
};

#[derive(Debug)]
pub enum AppEvent {
    /// From the connection with this number. Older ones no longer matter.
    Link(u64, link::Event),
    Screen(WindowId, Report),
    Key(u16, bool),
    /// The mouse moved by this much, on systems where winit does not tell.
    Motion(i32, i32),
    /// The USB devices here, or why there are none.
    Usb(Result<Vec<usb::Local>, String>),
    /// The cameras here.
    Cameras(Vec<String>),
    /// Something was copied here.
    Copied(Copied),
    /// This system only shares text, and only with egui.
    TextOnly,
    /// Files were chosen or dropped to send them.
    Send(Vec<PathBuf>),
    /// Files are held over a window, or no longer.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Over(bool),
    /// The password the system keeps for the connection with this number.
    Stored(u64, Result<Option<String>, String>),
    /// The system keeps the password of this account now, or no longer, or why that did not work.
    Kept { address: String, user: String, there: bool, problem: Option<String> },
    /// The connection file somebody chose, to open it or to save to it.
    Chosen { save: bool, path: Option<PathBuf> },
    /// The system wants this file or link opened.
    #[cfg(target_os = "macos")]
    Open(String),
    /// Another part of egui wants to be drawn.
    Repaint,
}

/// A window and the thread that draws in it.
struct Pane {
    window: Arc<Window>,
    jobs: mpsc::Sender<Job>,
    done: std::thread::JoinHandle<()>,
    picture: Option<(u32, u32)>,
    /// Where its display is, for systems that do not tell where a window is.
    place: Option<PhysicalPosition<i32>>,
}

/// The displays, from left to right. On Wayland, winit can list each of them more than once.
fn displays(w: &Window) -> Vec<MonitorHandle> {
    let mut all: Vec<_> = w.available_monitors().collect();
    all.sort_by_key(|m| (m.position().x, m.position().y, m.name()));
    all.dedup_by_key(|m| (m.position(), m.name()));
    all
}

/// Makes a new window part of the main one: one button in the taskbar, and both are minimized, restored and
/// brought to the front together.
#[cfg(windows)]
fn belonging_to(main: &Window, a: WindowAttributes) -> WindowAttributes {
    use winit::{platform::windows::WindowAttributesExtWindows, raw_window_handle::{HasWindowHandle, RawWindowHandle}};
    match main.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => a.with_owner_window(h.hwnd.get()).with_skip_taskbar(true),
        _ => a,
    }
}

fn area(m: &MonitorHandle) -> Area {
    let (p, s) = (m.position(), m.size());
    Area { x: p.x, y: p.y, w: s.width as i32, h: s.height as i32 }
}

impl Pane {
    fn new(el: &ActiveEventLoop, attributes: WindowAttributes, i: usize, app: &App) -> Result<Self> {
        let window = Arc::new(el.create_window(attributes).context("cannot open a window")?);
        #[cfg(windows)]
        let surface = Surface::new(&window)?;
        #[cfg(not(windows))]
        let surface = Surface::new(&window, Box::new(el.owned_display_handle()))?;
        #[cfg(windows)]
        system::keep_size(&window);
        let (id, proxy) = (window.id(), app.proxy.clone());
        let report = move |r| drop(proxy.send_event(AppEvent::Screen(id, r)));
        let size = window.inner_size();
        let (jobs, done) = screen::start(surface, (size.width, size.height), i as u8, app.shared.clone(), Options { hardware: app.ui.prefs.hardware, ..app.options.clone() }, report)?;
        let to = jobs.clone();
        app.shared.show_on(i, Some(Box::new(move |u| to.send(Job::Picture(u)).is_ok())));
        Ok(Self { window, jobs, done, picture: None, place: None })
    }

    /// Where its upper left corner is among all displays.
    fn corner(&self) -> (i32, i32) {
        self.window.inner_position().ok().or(self.place).map(|p| (p.x, p.y)).unwrap_or_default()
    }

    /// Pixels for one step of [`Pane::corner`]. Wayland, which does not tell where a window is, counts places
    /// in units that are as large as the display's scale; the others count pixels.
    fn step(&self, scale: f64) -> f64 {
        if self.window.inner_position().is_err() { scale } else { 1.0 }
    }

    fn close(self) {
        let _ = self.jobs.send(Job::Quit);
        // It must not draw in a window that is gone. A driver that hangs shall not take the program with it.
        let begun = Instant::now();
        while !self.done.is_finished() && begun.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// Whether the mouse is locked: it then moves nothing here, and only its movement goes to the remote desktop.
#[derive(Clone, Copy, PartialEq)]
enum Lock {
    Free,
    /// Until the pointer shows again there.
    Game,
    /// Until the same keys are pressed again.
    Keys,
}

struct App {
    args: Args,
    options: Options,
    proxy: EventLoopProxy<AppEvent>,
    shared: Arc<Shared>,
    sound: Arc<sound::Player>,
    ctx: egui::Context,
    egui: Option<egui_winit::State>,
    ui: Screen,
    /// The first is the main one; others are there in full screen on several displays.
    panes: Vec<Pane>,
    link: Option<Link>,
    link_number: u64,
    /// Asked for on the command line and not used up yet.
    target: Option<Target>,
    /// An account whose password is to be saved once it has worked.
    to_save: Option<(String, String, String)>,
    /// The system's store was asked for this connection's password.
    store_asked: bool,
    /// A window to choose a file is open.
    choosing: bool,
    asked: Vec<ScreenMode>,
    full: bool,
    focused: bool,
    modifiers: ModifiersState,
    held: BTreeSet<u16>,
    /// Mouse buttons held down, and whether on the controls.
    buttons: u32,
    on_controls: bool,
    pointer: (usize, PhysicalPosition<f64>),
    remote_cursor: Option<Cursor>,
    /// A program there hid the pointer, as games do.
    hidden_there: bool,
    lock: Lock,
    /// Parts of a step that were not sent yet.
    rest: (f64, f64),
    /// Where the pointer is while it is locked, if it can only be kept inside the window: on X11.
    kept: Option<PhysicalPosition<f64>>,
    controls_cursor: egui::CursorIcon,
    /// This computer's clipboard. `None` if only egui knows a way to it.
    clipboard: Option<UnboundedSender<Copied>>,
    /// Whether to read it.
    look: Look,
    /// What was last seen or put on it.
    copied: Option<Copied>,
    /// The host said what it takes, so things can be sent.
    ready: bool,
    /// This host has not got what was copied here before.
    behind: bool,
    /// Files dropped one after the other.
    dropping: Vec<PathBuf>,
    #[cfg(target_os = "linux")]
    drops: Option<crate::drop_wayland::Drops>,
    repaint_at: Option<Instant>,
    resize_at: Option<Instant>,
    hide_bar_at: Option<Instant>,
    /// Fingers on a touchscreen: their number here, and for the host unless they are on the controls.
    touches: Vec<(u64, Option<u8>)>,
    failed: Option<anyhow::Error>,
}

/// Settings of the command line take the place of others.
fn from_command_line(args: &Args, prefs: &mut Prefs) {
    let s = &mut prefs.settings;
    s.mode = args.mode.unwrap_or(s.mode);
    s.fps = args.fps.unwrap_or(s.fps);
    s.quality = args.quality.unwrap_or(s.quality);
    s.bitrate_mbps = args.bitrate_mbps.unwrap_or(s.bitrate_mbps);
    s.audio = args.sound.unwrap_or(s.audio);
    s.fit = args.size.unwrap_or(s.fit);
    prefs.scale = args.scale.unwrap_or(prefs.scale);
    prefs.all_displays |= args.all_displays;
    prefs.full_screen |= args.fullscreen;
    prefs.microphone = args.microphone.unwrap_or(prefs.microphone);
    if let Some(name) = &args.camera {
        prefs.camera = if name == "off" { String::new() } else { name.clone() };
    }
    prefs.printing = args.printing.unwrap_or(prefs.printing);
}

pub fn run(args: Args, target: Option<Target>, opened: Option<Result<Opened>>) -> Result<()> {
    system::start();
    let rt = tokio::runtime::Runtime::new()?;
    let _in_runtime = rt.enter();
    let mut prefs = Prefs::load();
    from_command_line(&args, &mut prefs);

    let events = EventLoop::<AppEvent>::with_user_event().build().context("no display to open a window on")?;
    // Windows does not call the keyboard hook of a program in front that also asks for raw input from keyboards.
    #[cfg(windows)]
    events.listen_device_events(winit::event_loop::DeviceEvents::Never);
    let proxy = events.create_proxy();
    #[cfg(target_os = "macos")]
    let _delegate = {
        let proxy = proxy.clone();
        system::on_open(move |what| drop(proxy.send_event(AppEvent::Open(what))))
    };
    let shared = Arc::new(Shared::default());
    shared.offers.set_usb(args.usb.clone());
    let ctx = egui::Context::default();
    ui::style(&ctx);
    let mut ui = Screen::new(prefs, Hosts::load());
    ui.attached.clone_from(&args.usb);
    // An account without a host is for the page that asks for one.
    if let Some(u) = &args.user {
        ui.user.clone_from(u);
    }
    let mut app = App {
        options: Options { no_gpu: args.no_gpu, hardware: true, stats: args.stats, snapshot: args.snapshot.clone() },
        args, proxy, shared, sound: Arc::new(sound::start()), ctx, egui: None, ui, panes: vec![], link: None,
        link_number: 0, target, to_save: None, store_asked: false, choosing: false, asked: vec![], full: false, focused: true, modifiers: ModifiersState::empty(), held: BTreeSet::new(),
        buttons: 0, on_controls: true, pointer: (0, PhysicalPosition::new(0.0, 0.0)), remote_cursor: None, hidden_there: false, lock: Lock::Free, rest: (0.0, 0.0), kept: None,
        controls_cursor: egui::CursorIcon::Default, clipboard: None, look: Look { now: Default::default(), old: true }, copied: None, ready: false, behind: true, dropping: vec![],
        #[cfg(target_os = "linux")]
        drops: None,
        repaint_at: None, resize_at: None, hide_bar_at: None, touches: vec![], failed: None,
    };
    match opened {
        Some(Ok((path, c))) => app.use_file(path, &c),
        Some(Err(e)) => app.ui.error = Some(format!("{e:#}")),
        None => {}
    }
    app.offer();
    events.run_app(&mut app)?;
    // What follows takes a moment, and nobody should have to look at a frozen window.
    app.panes.iter().for_each(|p| p.window.set_visible(false));
    if let Some(link) = app.link.take() {
        let _ = rt.block_on(tokio::time::timeout(Duration::from_millis(500), link.close()));
    }
    app.panes.drain(..).rev().for_each(Pane::close);
    app.failed.map_or(Ok(()), Err)
}

/// The dirty work of a remote cursor: straight colors, which is what winit wants.
fn cursor(el: &ActiveEventLoop, c: &CursorImage) -> Option<Cursor> {
    let mut rgba = Vec::with_capacity(c.bgra.len());
    for p in c.bgra.chunks_exact(4) {
        let a = u32::from(p[3]);
        let straight = |v: u8| if a == 0 { 0 } else { (u32::from(v) * 255 / a).min(255) as u8 };
        rgba.extend([straight(p[2]), straight(p[1]), straight(p[0]), p[3]]);
    }
    let n = |v: u32| u16::try_from(v).ok();
    let source = CustomCursor::from_rgba(rgba, n(c.width)?, n(c.height)?, n(c.hot_x.min(c.width - 1))?, n(c.hot_y.min(c.height - 1))?).ok()?;
    Some(el.create_custom_cursor(source).into())
}

impl App {
    fn main(&self) -> &Arc<Window> {
        &self.panes[0].window
    }

    fn view(&self) -> View {
        let w = self.main();
        let hz = w.current_monitor().and_then(|m| m.refresh_rate_millihertz()).unwrap_or(0);
        let (all, here) = self.displays();
        let areas: Vec<_> = all.iter().map(area).collect();
        let steps = all.iter().enumerate().map(|(i, m)| nearer_step(&areas, i, self.panes[0].step(m.scale_factor()))).collect();
        View { full: self.full, displays: areas, steps, here: here.unwrap_or(0), display_hz: (hz + 500) / 1000 }
    }

    /// All displays, and which of them the main window is on, if that is known.
    fn displays(&self) -> (Vec<MonitorHandle>, Option<usize>) {
        let all = displays(self.main());
        let here = self.main().current_monitor().and_then(|m| all.iter().position(|a| (a.position(), a.name()) == (m.position(), m.name())));
        (all, here)
    }

    /// The displays for full screen, the main window's first. Empty if it just stays where it is.
    fn chosen(&self) -> Vec<MonitorHandle> {
        let most = self.ui.info.as_ref().map_or(1, |i| i.max_screens as usize).min(MAX_SCREENS);
        if !self.ui.prefs.all_displays || most < 2 {
            return vec![];
        }
        let (all, here) = self.displays();
        let places: Vec<Area> = all.iter().map(area).collect();
        chosen(&places, &self.ui.prefs.skip_displays, here.unwrap_or(0), most).into_iter().map(|i| all[i].clone()).collect()
    }

    /// Pixels at the top of a window which the picture leaves free.
    fn top(&self, pane: usize) -> u32 {
        if pane == 0 { (self.ui.top * self.main().scale_factor() as f32).round() as u32 } else { 0 }
    }

    fn send(&self, m: ClientMsg) {
        if let (Some(l), true) = (&self.link, self.ui.desktop()) {
            let _ = l.input.send(m);
        }
    }

    fn lock(&mut self, to: Lock) {
        let was = std::mem::replace(&mut self.lock, to);
        if (was == Lock::Free) == (to == Lock::Free) {
            return;
        }
        let w = self.panes[self.pointer.0.min(self.panes.len() - 1)].window.clone();
        if to == Lock::Free {
            self.panes.iter().for_each(|p| drop(p.window.set_cursor_grab(CursorGrabMode::None)));
        } else {
            self.kept = None;
            if w.set_cursor_grab(CursorGrabMode::Locked).is_err() {
                if let Err(e) = w.set_cursor_grab(CursorGrabMode::Confined) {
                    eprintln!("the mouse cannot be locked here: {e}");
                    self.lock = Lock::Free;
                    return;
                }
                self.kept = Some(self.pointer.1);
            }
        }
        system::lock_mouse(to != Lock::Free);
        self.rest = (0.0, 0.0);
        self.name_window();
        self.show_cursor();
    }

    /// The pointer moved, and goes back to the middle before it reaches an edge.
    fn keep(&mut self, pane: usize, at: PhysicalPosition<f64>) {
        let Some(was) = self.kept.filter(|_| pane == self.pointer.0) else { return };
        let w = &self.panes[pane].window;
        let size = w.inner_size();
        let middle = PhysicalPosition::new(f64::from(size.width / 2), f64::from(size.height / 2));
        (self.kept, self.pointer.1) = (Some(at), at);
        if at == middle {
            // This is where it was put.
            return;
        }
        let far = |v: f64, middle: f64| (v - middle).abs() > middle / 2.0;
        if far(at.x, middle.x) || far(at.y, middle.y) {
            let _ = w.set_cursor_position(middle);
        }
        self.motion(at.x - was.x, at.y - was.y);
    }

    /// The mouse moved by this much while it is locked.
    fn motion(&mut self, x: f64, y: f64) {
        if self.lock == Lock::Free {
            return;
        }
        let (x, y) = (self.rest.0 + x, self.rest.1 + y);
        let (dx, dy) = (x.trunc(), y.trunc());
        self.rest = (x - dx, y - dy);
        if (dx, dy) != (0.0, 0.0) {
            self.send(ClientMsg::MouseMotion { dx: dx as i32, dy: dy as i32 });
        }
    }

    fn name_window(&self) {
        let hint = if self.lock == Lock::Free { "" } else { " - Ctrl+Alt+G frees the mouse" };
        self.main().set_title(&self.ui.info.as_ref().map_or("Slipstream".into(), |i| format!("{} - Slipstream{hint}", i.host)));
    }

    fn release_all(&mut self) {
        self.held.clear();
        self.touches.retain(|(_, there)| there.is_none());
        self.buttons = 0;
        self.send(ClientMsg::ReleaseAll);
    }

    /// Draws the controls anew, and does what was clicked.
    fn repaint(&mut self, el: &ActiveEventLoop) {
        self.repaint_at = None;
        let window = self.main().clone();
        let view = self.view();
        let Some(state) = self.egui.as_mut() else { return };
        let input = state.take_egui_input(&window);
        let (mut acts, ui) = (vec![], &mut self.ui);
        let top = ui.top;
        let mut out = self.ctx.run_ui(input, |u| acts.extend(ui.show(u, &view)));
        self.controls_cursor = std::mem::take(&mut out.platform_output.cursor_icon);
        state.handle_platform_output(&window, out.platform_output);
        let delay = out.viewport_output.values().map(|v| v.repaint_delay).min().unwrap_or(Duration::MAX);
        if delay < Duration::from_secs(3600) {
            // No faster than a display shows it: animations are the only ones to ask for "at once".
            self.repaint_at = Some(Instant::now() + delay.max(Duration::from_millis(8)));
        }
        let shapes = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        let overlay = Overlay { shapes, textures: std::mem::take(&mut out.textures_delta), pixels_per_point: out.pixels_per_point, top: self.top(0) };
        if let Err(mpsc::SendError(Job::Overlay(mut o))) = self.panes[0].jobs.send(Job::Overlay(overlay)) {
            o.textures.clear();
        }
        if top != self.ui.top {
            self.resize_at = Some(Instant::now());
        }
        self.show_cursor();
        acts.into_iter().for_each(|a| self.act(el, a));
    }

    fn act(&mut self, el: &ActiveEventLoop, a: Act) {
        match a {
            Act::Connect => {
                let (user, address) = crate::split_user(&self.ui.address);
                self.ui.address = address;
                self.ui.user = user.unwrap_or(std::mem::take(&mut self.ui.user));
                let password = std::mem::take(&mut self.ui.password);
                self.note_password(&password);
                self.connect(Target { address: self.ui.address.clone(), user: self.ui.user.clone(), password, remember: true, ..Default::default() });
            }
            Act::Cancel => {
                self.link = None;
                // Whoever started this with an address wanted just that one desktop.
                if self.args.host.is_some() && self.ui.info.is_some() {
                    return el.exit();
                }
                self.leave(None);
            }
            Act::Answer(answer) => {
                if let Answer::Login { password, .. } = &answer {
                    self.note_password(password);
                }
                if let Some(l) = &self.link {
                    l.answer(answer);
                }
                if self.ui.info.is_none() {
                    self.ui.go(Page::Busy(format!("Connecting to {}...", self.ui.address)));
                }
            }
            Act::Changed => {
                self.save_prefs();
                self.offer();
                self.send(ClientMsg::Settings(self.ui.prefs.settings));
                if self.full {
                    self.arrange(el);
                }
                self.resize_at = Some(Instant::now());
            }
            Act::FullScreen => self.full_screen(el, !self.full),
            Act::AllDisplays => {
                self.ui.prefs.all_displays ^= true;
                self.save_prefs();
                if !self.full && self.ui.prefs.all_displays {
                    self.full_screen(el, true);
                }
                self.arrange(el);
            }
            // On Windows, the others go along with the main one.
            Act::Minimize if cfg!(windows) => self.main().set_minimized(true),
            Act::Minimize => self.panes.iter().for_each(|p| p.window.set_minimized(true)),
            Act::CtrlAltDel => {
                for (code, pressed) in [(29, true), (56, true), (111, true), (111, false), (56, false), (29, false)] {
                    self.send(ClientMsg::Key { code, pressed });
                }
            }
            Act::ListUsb => {
                let proxy = self.proxy.clone();
                tokio::spawn(async move {
                    let _ = proxy.send_event(AppEvent::Usb(usb::list().await.map_err(|e| format!("{e:#}"))));
                });
            }
            Act::ListCameras => {
                let proxy = self.proxy.clone();
                std::thread::spawn(move || proxy.send_event(AppEvent::Cameras(camera::list())));
            }
            Act::SendFiles => {
                self.release_all();
                let (proxy, answer) = (self.proxy.clone(), rfd::AsyncFileDialog::new().set_parent(self.main().as_ref()).pick_files());
                tokio::spawn(async move {
                    let files = answer.await.unwrap_or_default().iter().map(|f| f.path().into()).collect();
                    let _ = proxy.send_event(AppEvent::Send(files));
                });
            }
            Act::StopTransfer(id) => self.shared.give(Give::Cancel(id)),
            Act::Usb => self.shared.offers.set_usb(self.ui.attached.clone()),
            Act::Forget(address) => {
                self.ui.hosts.forget(&address);
                // Other machines there still need it.
                if self.ui.hosts.nearest(&address).is_none() {
                    for user in self.ui.saved.users(&address) {
                        self.store(address.clone(), user, None);
                    }
                }
            }
            Act::Open => self.choose(false),
            Act::SaveAs => self.choose(true),
            Act::Save => {
                match &self.ui.file {
                    Some((path, _)) => self.write_file(path.clone()),
                    None => self.keep_prefs(),
                }
            }
            Act::CloseFile => {
                if self.ui.file.take().is_some() {
                    self.ui.file_shares.clear();
                    self.ui.prefs = self.ui.own.clone();
                    self.offer();
                }
            }
        }
        self.repaint_at = Some(Instant::now());
    }

    /// What the host may use of this computer, and how to decode.
    fn offer(&self) {
        self.panes.iter().for_each(|p| drop(p.jobs.send(Job::Hardware(self.ui.prefs.hardware))));
        self.shared.clipboard.store(self.ui.prefs.clipboard, Relaxed);
        self.shared.offers.set(self.ui.prefs.microphone, self.ui.prefs.printing, self.ui.prefs.clipboard);
        self.shared.offers.set_camera(&self.ui.prefs.camera);
    }

    /// Settings that came from a file only go back there, and only when somebody asks for it. Those that change while
    /// connected are for this connection, also until somebody asks.
    fn save_prefs(&mut self) {
        if self.ui.file.is_none() && self.ui.info.is_none() {
            self.keep_prefs();
        }
    }

    /// The next connections start with the settings as they are now.
    fn keep_prefs(&mut self) {
        self.ui.prefs.save();
        self.ui.own = self.ui.prefs.clone();
    }

    /// Takes the account and settings of a connection file.
    fn use_file(&mut self, path: PathBuf, c: &file::Connection) {
        let own = Prefs::load();
        let prefs = c.settings(&own);
        self.ui.file_shares = c.shares(&own);
        self.ui.file = Some((path, prefs.clone()));
        self.ui.prefs = prefs;
        from_command_line(&self.args, &mut self.ui.prefs);
        self.offer();
        let user = Some(c.user.clone()).filter(|u| !u.is_empty()).or_else(|| self.ui.hosts.find(&c.address).map(|k| k.user.clone()));
        self.ui.account(c.address.clone(), user.unwrap_or_default());
        self.ui.error = None;
        self.ui.go(Page::Connect);
    }

    fn open_file(&mut self, path: PathBuf) -> bool {
        let opened = file::Connection::read(&path);
        match &opened {
            Ok(c) => self.use_file(path, c),
            Err(e) => self.ui.error = Some(format!("{e:#}")),
        }
        opened.is_ok()
    }

    /// A click on a file or link while the viewer runs, which only macOS tells it. Another desktop gets a viewer of its own.
    #[cfg(target_os = "macos")]
    fn open(&mut self, what: String) {
        if self.link.is_some() {
            let started = std::env::current_exe().and_then(|me| std::process::Command::new(me).arg(&what).spawn());
            if let Err(e) = started {
                self.ui.notice = Some((format!("cannot open {what}: {e}"), Instant::now()));
            }
            return;
        }
        let ready = match file::named(&what) {
            Some(path) => self.open_file(path),
            None => {
                let (user, address) = crate::split_user(&what);
                let user = user.or_else(|| self.ui.hosts.find(&address).map(|k| k.user.clone()));
                self.ui.account(address, user.unwrap_or_default());
                true
            }
        };
        if ready {
            let (address, user) = (self.ui.address.clone(), self.ui.user.clone());
            self.connect(Target { address, user, remember: true, ..Default::default() });
        }
    }

    fn write_file(&mut self, path: PathBuf) {
        // Nobody has pressed "Connect" yet, which would have taken them apart.
        let (user, address) = crate::split_user(self.ui.address.trim());
        let user = user.unwrap_or(self.ui.user.clone());
        let text = match file::write(&path, &address, &user, &self.ui.prefs) {
            Ok(()) => format!("Saved to {}", path.display()),
            Err(e) => format!("{e:#}"),
        };
        if let Some((open, kept)) = self.ui.file.as_mut().filter(|(p, _)| *p == path) {
            (*open, *kept) = (path, self.ui.prefs.clone());
        }
        self.ui.notice = Some((text, Instant::now()));
    }

    /// Opens the system's window to choose a file.
    fn choose(&mut self, save: bool) {
        if std::mem::replace(&mut self.choosing, true) {
            return;
        }
        // Nothing is left pressed on the remote desktop while its window does not see the keys.
        self.release_all();
        let dialog = rfd::AsyncFileDialog::new().set_parent(self.main().as_ref()).add_filter("Slipstream connection", &[file::ENDING]);
        let proxy = self.proxy.clone();
        let done = move |path: Option<rfd::FileHandle>| drop(proxy.send_event(AppEvent::Chosen { save, path: path.map(|p| p.path().into()) }));
        // macOS wants the window to be made here, on the main thread. Its answer can be waited for anywhere.
        if save {
            let (_, address) = crate::split_user(self.ui.address.trim());
            let open = self.ui.file.as_ref().and_then(|(p, _)| Some(p.file_name()?.to_string_lossy().into_owned()));
            let answer = dialog.set_file_name(open.unwrap_or_else(|| file::name(&address))).save_file();
            tokio::spawn(async move { done(answer.await) });
        } else {
            let answer = dialog.pick_file();
            tokio::spawn(async move { done(answer.await) });
        }
    }

    fn chosen_file(&mut self, save: bool, path: Option<PathBuf>) {
        self.choosing = false;
        let Some(path) = path else { return };
        if !save {
            // Somebody may have connected meanwhile.
            if self.link.is_none() {
                self.open_file(path);
            }
            return;
        }
        let whole = file::with_ending(path.clone());
        if whole != path && whole.exists() {
            // Nobody was asked about this one.
            self.ui.notice = Some((format!("{} is there already", whole.display()), Instant::now()));
            return;
        }
        self.write_file(whole);
    }

    /// Notes a typed password to save it once it has worked, or removes a saved one that is no longer wanted.
    fn note_password(&mut self, password: &str) {
        let (address, user) = (self.ui.address.clone(), self.ui.user.clone());
        self.to_save = None;
        if !self.ui.save {
            if self.ui.is_saved() {
                self.store(address, user, None);
            }
        } else if !password.is_empty() && !user.is_empty() {
            self.to_save = Some((address, user, password.into()));
        }
    }

    /// Has the system keep a password, or forget it. The system may ask the person something first.
    fn store(&mut self, address: String, user: String, password: Option<String>) {
        let host = host_of(&address);
        let old = self.ui.saved.places(&address, &user);
        if password.is_none() {
            // It is not used again, whatever the system says.
            self.ui.saved.note(&address, &user, false);
        }
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let there = password.is_some();
            let r = match password {
                // What was kept for single machines is out of date then.
                Some(p) => slip_secrets::set(&host, &user, &p).map(|()| old.iter().filter(|a| **a != host).for_each(|a| drop(slip_secrets::forget(a, &user)))),
                None => old.iter().try_for_each(|a| slip_secrets::forget(a, &user)),
            };
            let problem = r.err().map(|e| format!("{e:#}"));
            let _ = proxy.send_event(AppEvent::Kept { address, user, there, problem });
        });
    }

    fn connect(&mut self, target: Target) {
        self.link = None;
        self.store_asked = false;
        self.link_number += 1;
        self.ui.error = None;
        self.ui.go(Page::Busy(format!("Connecting to {}...", target.address)));
        // Starting at the right size saves the desktop from changing right away.
        self.asked = self.modes(true);
        self.shared.want(self.ui.prefs.settings, self.asked.clone());
        let (n, proxy) = (self.link_number, self.proxy.clone());
        let emit = move |e| drop(proxy.send_event(AppEvent::Link(n, e)));
        self.link = Some(link::start(target, self.shared.clone(), self.sound.clone(), emit));
    }

    /// Back to the connect page.
    fn leave(&mut self, error: Option<String>) {
        (self.link, self.to_save) = (None, None);
        (self.ui.info, self.ui.error, self.ui.hosts) = (None, error, Hosts::load());
        self.ui.speed.clear();
        if self.ui.file.is_none() {
            self.ui.prefs = self.ui.own.clone();
            self.offer();
        }
        self.ui.go(Page::Connect);
        self.panes.iter_mut().for_each(|p| p.picture = None);
        self.remote_cursor = None;
        // The next host is another matter. The microphone and printer are settings, a device is not.
        self.ui.attached.clear();
        self.shared.offers.set_usb(vec![]);
        (self.ui.usb, self.ui.recording, self.ui.filming) = (None, false, false);
        (self.ready, self.behind) = (false, true);
        self.ui.transfers.clear();
        self.set_full(false);
        self.close_others();
        self.hidden_there = false;
        self.lock(Lock::Free);
        self.name_window();
        self.repaint_at = Some(Instant::now());
    }

    fn close_others(&mut self) {
        while self.panes.len() > 1 {
            self.shared.show_on(self.panes.len() - 1, None);
            self.panes.pop().into_iter().for_each(Pane::close);
        }
    }

    fn set_full(&mut self, on: bool) {
        self.full = on;
        self.ui.bar = false;
        let w = self.main();
        w.set_fullscreen(on.then(|| Fullscreen::Borderless(self.chosen().into_iter().next().or(w.current_monitor()))));
    }

    fn can_lock(&self) -> bool {
        self.shared.motion.load(Relaxed) && self.focused && self.ui.desktop() && !self.ui.settings && !self.on_controls
    }

    fn full_screen(&mut self, el: &ActiveEventLoop, on: bool) {
        self.lock(Lock::Free);
        self.release_all();
        self.set_full(on);
        self.arrange(el);
        // The bar shows itself once, so that everyone knows where it is.
        (self.ui.bar, self.hide_bar_at) = (on, Some(Instant::now() + Duration::from_millis(1800)));
        self.repaint_at = Some(Instant::now());
    }

    /// Opens or closes the windows on the other displays.
    fn arrange(&mut self, el: &ActiveEventLoop) {
        self.resize_at = Some(Instant::now() + Duration::from_millis(150));
        let mut others = if self.full { self.chosen() } else { vec![] };
        if others.is_empty() {
            return self.close_others();
        }
        let main = others.remove(0);
        // It may have been on a display that is now left out, or it is not known where it is.
        if self.panes[0].place != Some(main.position()) || self.displays().1.is_none() {
            // Some Wayland desktops only look at the display when a window becomes full screen.
            if !cfg!(windows) && self.panes[0].place.is_some() {
                self.main().set_fullscreen(None);
            }
            self.main().set_fullscreen(Some(Fullscreen::Borderless(Some(main.clone()))));
        }
        self.panes[0].place = Some(main.position());
        if self.panes[1..].iter().map(|p| p.place).eq(others.iter().map(|m| Some(m.position()))) {
            return;
        }
        self.close_others();
        for m in others {
            let at = m.position();
            let a = with_icon(Window::default_attributes().with_title("Slipstream"))
                .with_position(m.position()).with_fullscreen(Some(Fullscreen::Borderless(Some(m))));
            #[cfg(windows)]
            let a = belonging_to(self.main(), a);
            match Pane::new(el, a, self.panes.len(), self) {
                Ok(p) => self.panes.push(Pane { place: Some(at), ..p }),
                Err(e) => eprintln!("a display stays unused: {e:#}"),
            }
        }
        self.main().focus_window();
    }

    /// The screens the desktop should have. The host may prefer its own, depending on the settings.
    fn modes(&self, connecting: bool) -> Vec<ScreenMode> {
        let p = &self.ui.prefs;
        if self.panes.is_empty() {
            return vec![];
        }
        let (x0, y0) = self.panes[0].corner();
        let mut modes: Vec<_> = self.panes.iter().enumerate().map(|(i, pane)| {
            let w = &pane.window;
            // Full screen comes later, but the bar is known to be there or not.
            let soon = connecting && i == 0 && p.full_screen;
            let monitor = w.current_monitor().map(|m| m.size()).filter(|_| soon);
            let size = monitor.unwrap_or(w.inner_size());
            let factor = w.scale_factor();
            let top = if soon { 0 } else if connecting { (ui::BAR as f64 * factor).round() as u32 } else { self.top(i) };
            let (width, height) = desktop_size((size.width, size.height.saturating_sub(top)));
            let (x, y) = if i == 0 { (0, 0) } else { (pane.corner().0 - x0, pane.corner().1 - y0) };
            let scale = match p.scale {
                0 => (factor * 100.0).round() as u32,
                1 => 0,
                s => s,
            };
            ScreenMode { x, y, width, height, scale }
        }).collect();
        let steps: Vec<f64> = self.panes.iter().map(|p| p.step(p.window.scale_factor())).collect();
        if steps.iter().any(|s| *s != 1.0) {
            to_pixels(&mut modes, &steps);
        }
        modes
    }

    fn ask_for_screens(&mut self) {
        let size = self.main().inner_size();
        if self.ui.info.is_none() || size.width == 0 || size.height == 0 || self.main().is_minimized() == Some(true) {
            return;
        }
        let modes = self.modes(false);
        self.shared.want(self.ui.prefs.settings, modes.clone());
        if !modes.is_empty() && modes != self.asked {
            self.send(ClientMsg::Screens(modes.clone()));
            self.asked = modes;
        }
    }

    fn link_event(&mut self, el: &ActiveEventLoop, e: link::Event) {
        match e {
            link::Event::Status(s) => self.ui.go(Page::Busy(s)),
            link::Event::Trust { fingerprint, changed } => self.ui.go(Page::Trust { fingerprint, changed }),
            link::Event::Login { wrong: None } if self.ui.save && self.ui.is_saved() && !self.store_asked => {
                self.store_asked = true;
                self.ui.go(Page::Busy("Getting the saved password...".into()));
                let (n, proxy) = (self.link_number, self.proxy.clone());
                let user = self.ui.user.clone();
                let host = self.ui.saved.place(&self.ui.address, &user).unwrap_or_default();
                std::thread::spawn(move || {
                    let found = slip_secrets::get(&host, &user).map_err(|e| format!("{e:#}"));
                    let _ = proxy.send_event(AppEvent::Stored(n, found));
                });
            }
            link::Event::Login { wrong } => {
                self.to_save = None;
                self.ui.go(Page::Login { wrong });
            }
            link::Event::Ask(what, _) => self.ui.go(Page::Ask(what)),
            link::Event::Lost => {
                self.ready = false;
                (self.ui.recording, self.ui.filming) = (false, false);
                self.ui.go(Page::Lost);
            }
            link::Event::Accepts(a) => {
                (self.ui.accepts, self.ready) = (a, true);
                if std::mem::take(&mut self.behind) && self.ui.prefs.clipboard {
                    if let Some(c) = self.copied.clone() {
                        self.share(c);
                    }
                }
            }
            link::Event::Warnings(w) => {
                w.iter().for_each(|w| println!("warning from the host: {} {}", w.text, w.fix));
                self.ui.warnings = w;
            }
            link::Event::Recording(on) => self.ui.recording = on,
            link::Event::Filming(on) => self.ui.filming = on,
            link::Event::Notice(text) => {
                eprintln!("{text}");
                self.ui.notice = Some((text, Instant::now()));
            }
            link::Event::Transfer(t) => {
                match self.ui.transfers.iter_mut().find(|(old, _)| old.id == t.id) {
                    Some((old, _)) => *old = t,
                    None => self.ui.transfers.push((t, Instant::now())),
                }
            }
            link::Event::TransferEnded { transfer: t, error } => {
                let shown = self.ui.transfers.iter().any(|(old, since)| old.id == t.id && since.elapsed() > ui::SHORT);
                self.ui.transfers.retain(|(old, _)| old.id != t.id);
                let text = match error {
                    Some(why) if t.dropped => format!("The files were not sent: {why}"),
                    Some(why) => format!("What was copied did not arrive: {why}"),
                    // Ended on purpose, or replaced by something newer.
                    None if t.done < t.total => return,
                    None if t.dropped && !self.ui.accepts.files => format!("Sent: {}", t.name),
                    None if t.dropped => format!("Sent to the Downloads folder there: {}", t.name),
                    None if shown => format!("Ready to paste: {}", t.name),
                    None => return,
                };
                self.ui.notice = Some((text, Instant::now()));
            }
            link::Event::Usb(bus, _, why) => {
                self.ui.attached.retain(|b| *b != bus);
                if let Some(why) = why {
                    eprintln!("USB device {bus}: {why}");
                    self.ui.notice = Some((format!("USB device {bus}: {why}"), Instant::now()));
                }
            }
            link::Event::Ended(why) => {
                eprintln!("{why}");
                self.leave(Some(why));
            }
            link::Event::Connected(info) => {
                println!("connected to {} ({}), up to {} FPS and {} screens", info.host, info.desktop, info.max_fps, info.max_screens);
                (self.ui.accepts, self.ui.recording, self.ui.filming) = Default::default();
                self.ui.warnings.clear();
                let first = self.ui.info.replace(info).is_none();
                self.name_window();
                self.ui.go(Page::Desktop);
                if let Some((address, user, password)) = self.to_save.take() {
                    self.store(address, user, Some(password));
                }
                self.on_controls = false;
                if first && self.ui.prefs.full_screen {
                    self.full_screen(el, true);
                }
                self.arrange(el);
            }
            link::Event::Cursor(c) => {
                self.hidden_there = c.is_none();
                if self.lock == Lock::Game && !self.hidden_there {
                    self.lock(Lock::Free);
                }
                self.remote_cursor = c.and_then(|c| cursor(el, &c));
                return self.show_cursor();
            }
            link::Event::Clipboard(t) => {
                self.copied_there(Copied::Text(t));
                return;
            }
            link::Event::CopiedImage(png) => {
                self.copied_there(Copied::Image(png.into()));
                return;
            }
            link::Event::CopiedFiles(files) => {
                self.copied_there(Copied::Files(files));
                return;
            }
        }
        self.repaint_at = Some(Instant::now());
    }

    /// Passes on what was copied here while the viewer was not in front.
    fn offer_clipboard(&mut self) {
        if self.clipboard.is_some() || !self.ui.prefs.clipboard || !self.ui.desktop() {
            return;
        }
        let text = self.egui.as_mut().and_then(|s| s.clipboard_text()).filter(|t| !t.is_empty() && t.len() <= slip_clipboard::MAX_TEXT);
        if let Some(c) = text.map(Copied::Text).filter(|c| Some(c) != self.copied.as_ref()) {
            self.share(c.clone());
            self.copied = Some(c);
        }
    }

    /// Puts something from the remote desktop on this computer's clipboard.
    fn copied_there(&mut self, c: Copied) {
        match (&self.clipboard, &c) {
            (Some(to), _) => drop(to.send(c.clone())),
            (None, Copied::Text(t)) => if let Some(state) = self.egui.as_mut() {
                state.set_clipboard_text(t.clone());
            },
            (None, _) => {}
        }
        self.copied = Some(c);
    }

    /// Sends what was copied here.
    fn share(&mut self, c: Copied) {
        match c {
            Copied::Text(t) => {
                self.shared.give(Give::Outdated);
                self.send(ClientMsg::Clipboard(t));
            }
            Copied::Image(png) => self.shared.give(Give::Image(png)),
            Copied::Files(files) => self.shared.give(Give::Copied(files)),
        }
    }

    fn show_cursor(&self) {
        let w = &self.panes[self.pointer.0.min(self.panes.len() - 1)].window;
        if self.lock != Lock::Free {
            w.set_cursor_visible(false);
        } else if self.on_controls {
            use egui::CursorIcon as I;
            use winit::window::CursorIcon as W;
            w.set_cursor_visible(true);
            w.set_cursor(match self.controls_cursor {
                I::Text => W::Text,
                I::PointingHand => W::Pointer,
                I::ResizeHorizontal => W::EwResize,
                _ => W::Default,
            });
        } else if let Some(c) = &self.remote_cursor {
            w.set_cursor(c.clone());
            w.set_cursor_visible(true);
        } else {
            // Until the first cursor arrives, showing none would only confuse.
            w.set_cursor_visible(self.ui.info.is_none() || self.panes[0].picture.is_none());
        }
    }

    /// Whether this spot of the main window belongs to the controls.
    fn is_control(&self, pane: usize, at: PhysicalPosition<f64>) -> bool {
        let f = self.main().scale_factor();
        let p = egui::pos2((at.x / f) as f32, (at.y / f) as f32);
        !self.ui.desktop() || (pane == 0 && self.ui.areas.iter().any(|a| a.contains(p)))
    }

    fn mouse_at(&mut self, pane: usize, at: PhysicalPosition<f64>) {
        let before = std::mem::replace(&mut self.pointer, (pane, at)).0;
        // What began on one side stays there until the buttons are up.
        let was = self.on_controls;
        if self.buttons == 0 {
            self.on_controls = self.is_control(pane, at);
        }
        // Each window has a cursor of its own, which may have changed since the mouse was there.
        if was != self.on_controls || before != pane {
            self.show_cursor();
        }
        if self.full && pane == 0 && self.buttons == 0 && self.ui.desktop() {
            let (w, f) = (f64::from(self.main().inner_size().width), self.main().scale_factor());
            if at.y < 2.0 && (w * 0.2..w * 0.8).contains(&at.x) {
                self.hide_bar_at = None;
                if !std::mem::replace(&mut self.ui.bar, true) {
                    self.repaint_at = Some(Instant::now());
                }
            } else if self.ui.bar && !self.on_controls && at.y > 48.0 * f {
                self.hide_bar_at.get_or_insert(Instant::now() + Duration::from_millis(500));
            } else if self.on_controls {
                self.hide_bar_at = None;
            }
        }
        if self.on_controls {
            return;
        }
        let (mut pane, mut at) = (pane, at);
        if self.buttons != 0 && self.panes.len() > 1 {
            let step = |p: &Pane| p.step(p.window.scale_factor());
            let windows: Vec<_> = self.panes.iter().map(|p| {
                let ((x, y), size) = (p.corner(), p.window.inner_size().to_logical::<f64>(step(p)));
                Area { x, y, w: size.width.round() as i32, h: size.height.round() as i32 }
            }).collect();
            let k = step(&self.panes[pane]);
            let (to, (x, y)) = window_under(&windows, pane, (at.x / k, at.y / k));
            let k = step(&self.panes[to]);
            (pane, at) = (to, PhysicalPosition::new(x * k, y * k));
        }
        if let Some((x, y)) = self.there(pane, at) {
            self.send(ClientMsg::MouseMove { screen: pane as u8, x, y });
        }
    }

    /// Where on the remote screen this is.
    fn there(&self, pane: usize, at: PhysicalPosition<f64>) -> Option<(u16, u16)> {
        let p = &self.panes[pane];
        let size = p.window.inner_size();
        let (w, h) = p.picture?;
        let area = fit_below(self.top(pane) as i32, (size.width as i32, size.height as i32), (w as i32, h as i32));
        Some(to_remote(area, at.x.floor() as i32, at.y.floor() as i32))
    }

    /// A finger belongs to the controls or to the desktop, wherever it came down.
    fn touch(&mut self, pane: usize, t: Touch) {
        const STAYS: Duration = Duration::from_secs(4);
        if t.phase == winit::event::TouchPhase::Started {
            let mut there = None;
            let edge = 14.0 * self.main().scale_factor();
            if self.full && pane == 0 && self.ui.desktop() && !self.ui.bar && !self.ui.pinned && t.location.y < edge {
                // As the mouse does there.
                (self.ui.bar, self.hide_bar_at) = (true, Some(Instant::now() + STAYS));
                self.repaint_at = Some(Instant::now());
                return;
            }
            if !self.is_control(pane, t.location) {
                if std::mem::take(&mut self.ui.settings) | std::mem::take(&mut self.ui.reading) {
                    self.repaint_at = Some(Instant::now());
                }
                there = (0..MAX_FINGERS).find(|n| self.touches.iter().all(|(_, f)| *f != Some(*n)));
                if there.is_none() {
                    return;
                }
            }
            self.touches.retain(|(id, _)| *id != t.id);
            self.touches.push((t.id, there));
        }
        let Some((_, there)) = self.touches.iter().copied().find(|(id, _)| *id == t.id) else { return };
        let phase = match t.phase {
            winit::event::TouchPhase::Started => TouchPhase::Down,
            winit::event::TouchPhase::Moved => TouchPhase::Move,
            winit::event::TouchPhase::Ended => TouchPhase::Up,
            winit::event::TouchPhase::Cancelled => TouchPhase::Cancel,
        };
        if matches!(phase, TouchPhase::Up | TouchPhase::Cancel) {
            self.touches.retain(|(id, _)| *id != t.id);
        }
        if let Some(finger) = there {
            if let Some((x, y)) = self.there(pane, t.location) {
                self.send(ClientMsg::Touch { screen: pane as u8, finger, phase, x, y });
            }
        } else {
            if self.full && self.ui.bar {
                self.hide_bar_at = Some(Instant::now() + STAYS);
            }
            let w = self.main().clone();
            if let Some(s) = self.egui.as_mut() {
                let _ = s.on_window_event(&w, &WindowEvent::Touch(t));
                self.repaint_at = Some(Instant::now());
            }
        }
    }

    fn key(&mut self, code: u16, pressed: bool) {
        // The volume keys always work here too. What is heard comes from here, so once is enough.
        if matches!(code, 113..=115) && self.ui.prefs.settings.audio {
            return;
        }
        if pressed {
            self.held.insert(code);
        } else if !self.held.remove(&code) {
            // Its press went elsewhere, for example to the controls.
            return;
        }
        self.send(ClientMsg::Key { code, pressed });
    }

    fn over(&mut self, on: bool) {
        self.ui.dragging = on;
        self.repaint_at = Some(Instant::now());
    }

    /// Text goes to the controls whenever they ask for some.
    fn typing_here(&self) -> bool {
        !self.ui.desktop() || (self.ui.settings && self.ctx.egui_wants_keyboard_input())
    }

    fn window_event(&mut self, el: &ActiveEventLoop, pane: usize, e: WindowEvent) {
        // The controls need to know all about their window, but of the mouse and keys only what is theirs.
        let theirs = match &e {
            WindowEvent::CursorMoved { .. } => pane == 0,
            WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. } => self.on_controls,
            WindowEvent::KeyboardInput { event, .. } => self.typing_here() || (self.ui.settings && event.physical_key == PhysicalKey::Code(KeyCode::Escape)),
            WindowEvent::Ime(_) => self.typing_here(),
            _ => pane == 0,
        };
        if let WindowEvent::Touch(t) = e {
            return self.touch(pane, t);
        }
        if let WindowEvent::CursorMoved { position, .. } = e {
            if self.lock != Lock::Free {
                return self.keep(pane, position);
            }
            let was = self.on_controls;
            self.mouse_at(pane, position);
            // Over the desktop, the controls hear once that the mouse has left them.
            if pane == 0 && (self.on_controls || was) {
                let w = self.main().clone();
                let left = WindowEvent::CursorLeft { device_id: winit::event::DeviceId::dummy() };
                if let Some(s) = self.egui.as_mut() {
                    let _ = s.on_window_event(&w, if self.on_controls { &e } else { &left });
                    self.repaint_at = Some(Instant::now());
                }
            }
            return;
        }
        if theirs {
            let w = self.main().clone();
            if self.egui.as_mut().is_some_and(|s| s.on_window_event(&w, &e).repaint) {
                self.repaint_at = Some(Instant::now());
            }
        }
        match e {
            WindowEvent::CloseRequested if pane == 0 => el.exit(),
            WindowEvent::CloseRequested => self.full_screen(el, false),
            WindowEvent::RedrawRequested => {
                // Parts of the window were lost, so all of it has to be shown again.
                let PhysicalSize { width, height } = self.panes[pane].window.inner_size();
                let _ = self.panes[pane].jobs.send(Job::Resize((width, height)));
            }
            WindowEvent::Resized(PhysicalSize { width, height }) => {
                let _ = self.panes[pane].jobs.send(Job::Resize((width, height)));
                self.resize_at = Some(Instant::now() + Duration::from_millis(120));
                if pane == 0 {
                    // Along with the window, not after it.
                    self.repaint(el);
                }
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                self.resize_at = Some(Instant::now() + Duration::from_millis(120));
                self.repaint_at = Some(Instant::now());
            }
            WindowEvent::Focused(on) => {
                // With several windows, one may gain it before the other says that it lost it.
                self.focused = on || self.panes.iter().any(|p| p.window.has_focus());
                if on { self.offer_clipboard() } else { self.release_all() }
            }
            WindowEvent::HoveredFile(_) => self.over(true),
            WindowEvent::HoveredFileCancelled => self.over(false),
            WindowEvent::DroppedFile(path) => {
                self.over(false);
                self.dropping.push(path);
            }
            WindowEvent::ModifiersChanged(m) => self.modifiers = m.state(),
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } => {
                let PhysicalKey::Code(code) = event.physical_key else { return };
                let pressed = event.state == ElementState::Pressed;
                let ours = self.modifiers.control_key() && self.modifiers.alt_key() && self.ui.info.is_some();
                if ours && matches!(code, KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::KeyM | KeyCode::KeyG) {
                    if pressed && !event.repeat {
                        self.release_all();
                        if code == KeyCode::KeyM {
                            self.ui.settings ^= true;
                            self.ui.reading = false;
                            self.repaint_at = Some(Instant::now());
                        } else if code != KeyCode::KeyG {
                            self.full_screen(el, !self.full);
                        } else if self.lock != Lock::Free {
                            self.lock(Lock::Free);
                        } else if self.can_lock() {
                            self.lock(Lock::Keys);
                        }
                    }
                } else if !theirs && !(system::has_windows_key() && matches!(code, KeyCode::SuperLeft | KeyCode::SuperRight)) {
                    if let Some(code) = keys::evdev(code) {
                        // Windows tells of Print Screen only when it is let go.
                        if cfg!(windows) && code == 99 && !pressed && !self.held.contains(&code) {
                            self.key(code, true);
                        }
                        self.key(code, pressed);
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                use winit::event::MouseButton as B;
                let (bit, button) = match button {
                    B::Left => (1, MouseButton::Left),
                    B::Right => (2, MouseButton::Right),
                    B::Middle => (4, MouseButton::Middle),
                    B::Back => (8, MouseButton::Back),
                    B::Forward => (16, MouseButton::Forward),
                    B::Other(_) => return,
                };
                let pressed = state == ElementState::Pressed;
                if pressed { self.buttons |= bit } else { self.buttons &= !bit }
                if !self.on_controls {
                    if pressed && (std::mem::take(&mut self.ui.settings) | std::mem::take(&mut self.ui.reading)) {
                        self.repaint_at = Some(Instant::now());
                    }
                    if pressed && self.lock == Lock::Free && self.hidden_there && self.ui.prefs.games && self.can_lock() {
                        self.lock(Lock::Game);
                    }
                    self.send(ClientMsg::MouseButton { button, pressed });
                } else if self.buttons == 0 {
                    let (pane, at) = self.pointer;
                    self.mouse_at(pane, at);
                }
            }
            WindowEvent::MouseWheel { delta, .. } if !self.on_controls => {
                let (x, y) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (f64::from(x) * 120.0, f64::from(y) * 120.0),
                    // About as far as a wheel notch scrolls.
                    MouseScrollDelta::PixelDelta(p) => (p.x * 2.4, p.y * 2.4),
                };
                self.send(ClientMsg::Wheel { dx: -x.round() as i32, dy: -y.round() as i32 });
            }
            _ => {}
        }
    }
}

#[cfg(not(windows))]
fn with_icon(a: WindowAttributes) -> WindowAttributes {
    a.with_window_icon(Icon::from_rgba(ui::ICON.to_vec(), 64, 64).ok())
}

/// Windows wants one for the title bar and one for the taskbar. Both come from the program's own icon, at twice the
/// size they have on an ordinary display.
#[cfg(windows)]
fn with_icon(a: WindowAttributes) -> WindowAttributes {
    use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
    let icon = |n: u32| Icon::from_resource(1, Some(PhysicalSize::new(n, n))).ok();
    a.with_window_icon(icon(32)).with_taskbar_icon(icon(48))
}

impl ApplicationHandler<AppEvent> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if !self.panes.is_empty() {
            return;
        }
        // As large as fits, up to a full HD desktop.
        let monitor = el.primary_monitor().or_else(|| el.available_monitors().next());
        let mut a = with_icon(Window::default_attributes().with_title("Slipstream")).with_min_inner_size(LogicalSize::new(480.0, 360.0));
        a = match monitor {
            Some(m) if m.size().width > 0 => {
                let (s, f) = (m.size(), m.scale_factor());
                let bar = (f64::from(ui::BAR) * f) as u32;
                let size = PhysicalSize::new(1920.min(s.width * 9 / 10), (1080 + bar).min(s.height * 85 / 100));
                let at = m.position();
                a.with_inner_size(size).with_position(PhysicalPosition::new(
                    at.x + (s.width - size.width) as i32 / 2, at.y + (s.height - size.height) as i32 / 3,
                ))
            }
            _ => a.with_inner_size(LogicalSize::new(1280.0, 754.0)),
        };
        let pane = match Pane::new(el, a, 0, self) {
            Ok(p) => p,
            Err(e) => {
                self.failed = Some(e);
                return el.exit();
            }
        };
        let w = pane.window.clone();
        self.panes.push(pane);
        self.egui = Some(egui_winit::State::new(self.ctx.clone(), egui::ViewportId::ROOT, el, Some(w.scale_factor() as f32), Some(winit::window::Theme::Dark), Some(2048)));
        let proxy = self.proxy.clone();
        self.ctx.set_request_repaint_callback(move |_| drop(proxy.send_event(AppEvent::Repaint)));
        let proxy = self.proxy.clone();
        let mouse = proxy.clone();
        system::grab_keys(move |code, pressed| drop(proxy.send_event(AppEvent::Key(code, pressed))));
        system::watch_mouse(move |x, y| drop(mouse.send_event(AppEvent::Motion(x, y))));
        let (proxy, (to_clipboard, incoming)) = (self.proxy.clone(), tokio::sync::mpsc::unbounded_channel());
        let look = self.look.clone();
        self.clipboard = Some(to_clipboard);
        std::thread::spawn(move || {
            let news = proxy.clone();
            if let Err(e) = slip_clipboard::run(incoming, Arc::new(move |c| drop(news.send_event(AppEvent::Copied(c)))), look) {
                eprintln!("only text can be copied and pasted: {e:#}");
                let _ = proxy.send_event(AppEvent::TextOnly);
            }
        });
        #[cfg(target_os = "linux")]
        {
            use crate::drop_wayland::{listen, Drag};
            let proxy = self.proxy.clone();
            self.drops = listen(w.as_ref(), move |d| drop(proxy.send_event(match d {
                Drag::Over(on) => AppEvent::Over(on),
                Drag::Dropped(files) => AppEvent::Send(files),
            })));
        }
        if let Some(t) = self.target.take() {
            self.ui.account(t.address.clone(), t.user.clone());
            self.connect(t);
        }
        self.repaint(el);
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, e: WindowEvent) {
        if let Some(i) = self.panes.iter().position(|p| p.window.id() == id) {
            self.window_event(el, i, e);
        }
    }

    #[cfg(target_os = "linux")]
    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.drops = None;
    }

    fn user_event(&mut self, el: &ActiveEventLoop, e: AppEvent) {
        match e {
            AppEvent::Link(n, e) if n == self.link_number && self.link.is_some() => self.link_event(el, e),
            AppEvent::Link(..) => {}
            AppEvent::Key(code, pressed) => self.key(code, pressed),
            AppEvent::Motion(x, y) => self.motion(x.into(), y.into()),
            AppEvent::Usb(found) => {
                self.ui.usb = Some(found);
                self.repaint_at = Some(Instant::now());
            }
            AppEvent::Cameras(found) => {
                self.ui.cameras = Some(found);
                self.repaint_at = Some(Instant::now());
            }
            // Whoever switched it off meanwhile does not want it shared.
            AppEvent::Copied(c) if self.look.now.load(Relaxed) => {
                self.share(c.clone());
                self.copied = Some(c);
            }
            AppEvent::Copied(_) => {}
            AppEvent::TextOnly => self.clipboard = None,
            AppEvent::Send(files) => self.dropping.extend(files),
            AppEvent::Over(on) => self.over(on),
            AppEvent::Stored(n, found) => {
                let Some(link) = self.link.as_ref().filter(|_| n == self.link_number) else { return };
                match found {
                    Ok(Some(password)) => {
                        link.answer(Answer::Login { user: self.ui.user.clone(), password });
                        self.ui.go(Page::Busy(format!("Connecting to {}...", self.ui.address)));
                    }
                    other => {
                        // Somebody removed it from the store, or the store stays closed.
                        if let Err(why) = other {
                            self.ui.notice = Some((format!("No saved password: {why}"), Instant::now()));
                        }
                        self.ui.go(Page::Login { wrong: None });
                    }
                }
                self.repaint_at = Some(Instant::now());
            }
            AppEvent::Kept { address, user, there, problem } => {
                if let Some(why) = problem {
                    let what = if there { "not saved" } else { "not removed" };
                    eprintln!("the password was {what}: {why}");
                    self.ui.notice = Some((format!("The password was {what}: {why}"), Instant::now()));
                } else if there {
                    self.ui.saved.note(&address, &user, true);
                }
                self.repaint_at = Some(Instant::now());
            }
            AppEvent::Chosen { save, path } => {
                self.chosen_file(save, path);
                self.repaint_at = Some(Instant::now());
            }
            #[cfg(target_os = "macos")]
            AppEvent::Open(what) => {
                self.open(what);
                self.repaint_at = Some(Instant::now());
            }
            AppEvent::Repaint => {
                self.repaint_at.get_or_insert(Instant::now() + Duration::from_millis(8));
            }
            AppEvent::Screen(id, r) => {
                let Some(i) = self.panes.iter().position(|p| p.window.id() == id) else { return };
                match r {
                    Report::Hardware(can) => self.ui.hardware = can,
                    Report::Size(s) => {
                        self.panes[i].picture = Some(s);
                        self.show_cursor();
                    }
                    Report::Speed { fps, mbps, network_ms, show_ms } if i == 0 => {
                        let text = format!("{fps:.0} FPS   {mbps:.1} Mbps   network {network_ms:.1} ms   decode {show_ms:.1} ms");
                        // A bar nobody sees needs no new text.
                        if self.ui.info.is_some() && self.ui.speed != text {
                            self.ui.speed = text;
                            if !self.full || self.ui.bar || self.ui.pinned || self.ui.settings || self.ui.reading {
                                self.repaint_at.get_or_insert(Instant::now());
                            }
                        }
                    }
                    Report::Speed { .. } => {}
                    Report::Failed(why) => {
                        eprintln!("{why}");
                        self.failed = Some(anyhow::anyhow!(why));
                        el.exit();
                    }
                }
            }
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: winit::event::DeviceId, e: winit::event::DeviceEvent) {
        // X11 tells of each movement twice while the pointer is kept in a window.
        if let (winit::event::DeviceEvent::MouseMotion { delta: (x, y) }, None) = (e, self.kept) {
            self.motion(x, y);
        }
    }

    fn new_events(&mut self, _: &ActiveEventLoop, _: StartCause) {}

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.panes.is_empty() {
            return;
        }
        let now = Instant::now();
        let due = |t: &mut Option<Instant>| if t.is_some_and(|t| t <= now) { t.take().is_some() } else { false };
        if due(&mut self.hide_bar_at) && std::mem::take(&mut self.ui.bar) {
            self.repaint_at = Some(now);
        }
        if due(&mut self.repaint_at) {
            self.repaint(el);
        }
        if due(&mut self.resize_at) {
            self.ask_for_screens();
        }
        if self.lock != Lock::Free && !self.can_lock() {
            self.lock(Lock::Free);
        }
        self.look.now.store(self.focused && self.ready && self.ui.desktop() && self.ui.prefs.clipboard, Relaxed);
        if !self.dropping.is_empty() {
            let files = std::mem::take(&mut self.dropping);
            if self.ui.desktop() {
                self.shared.give(Give::Dropped(files));
            }
        }
        // In a window, Alt+Tab still leads away from it.
        system::grabbing(match self.focused && !self.typing_here() {
            true if self.full => Grab::All,
            true => Grab::Start,
            false => Grab::Nothing,
        });
        let next = [self.hide_bar_at, self.repaint_at, self.resize_at].into_iter().flatten().min();
        el.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}
