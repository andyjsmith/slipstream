//! One connection, from the address to pictures in a window.

use crate::{draw::{Gpu, Scene, Window}, keys, view::{Act, Phase, View}};
use anyhow::Result;
use slip_client::{canvas::Canvas, link::{self, Answer, Event, Link, Target}, screen, sound, transfers::Give};
use slip_proto::{tiles::Tile, ClientMsg, CursorImage, MouseButton, ScreenMode, Settings};
use wgpu::SurfaceTargetUnsafe;
use std::{
    path::PathBuf,
    sync::{atomic::{AtomicBool, Ordering::Relaxed}, mpsc, Arc, Condvar, Mutex, MutexGuard},
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// What the apps show or ask. Mostly [`Event`], but as plain numbers and texts, which every language takes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct News {
    pub kind: i32,
    pub flag: bool,
    pub number: i64,
    pub text: String,
    pub detail: String,
    pub data: Vec<u8>,
}

/// The numbers of the kinds of [`News`]. The apps have the same list.
pub mod kind {
    pub const STATUS: i32 = 1;
    pub const TRUST: i32 = 2;
    pub const LOGIN: i32 = 3;
    pub const CONNECTED: i32 = 4;
    pub const LOST: i32 = 5;
    pub const ASK: i32 = 6;
    pub const ENDED: i32 = 7;
    pub const CLIPBOARD: i32 = 8;
    pub const ACCEPTS: i32 = 9;
    pub const RECORDING: i32 = 10;
    pub const NOTICE: i32 = 11;
    pub const COPIED_IMAGE: i32 = 12;
    pub const COPIED_FILES: i32 = 13;
    pub const TRANSFER: i32 = 14;
    pub const TRANSFER_ENDED: i32 = 15;
    pub const BUZZ: i32 = 16;
    pub const FIRST_PICTURE: i32 = 17;
}

fn news(e: Event) -> Option<News> {
    let new = |kind| News { kind, ..Default::default() };
    let text = |kind, text: String| News { kind, text, ..Default::default() };
    let transfer = |kind, t: link::Transfer, detail| News { kind, flag: t.sending, number: t.id as i64, text: t.name, detail, data: vec![] };
    Some(match e {
        Event::Status(s) => text(kind::STATUS, s),
        Event::Trust { fingerprint, changed } => News { flag: changed, ..text(kind::TRUST, slip_client::hosts::readable(&fingerprint)) },
        Event::Login { wrong } => News { flag: wrong.is_some(), ..text(kind::LOGIN, wrong.unwrap_or_default()) },
        Event::Connected(i) => News { detail: i.desktop, ..text(kind::CONNECTED, i.host) },
        Event::Lost => new(kind::LOST),
        Event::Ask(s, taken) => News { flag: taken, ..text(kind::ASK, s) },
        Event::Ended(s) => text(kind::ENDED, s),
        Event::Clipboard(s) => text(kind::CLIPBOARD, s),
        Event::CopiedImage(data) => News { data, ..new(kind::COPIED_IMAGE) },
        Event::CopiedFiles(f) => text(kind::COPIED_FILES, f.iter().map(|f| f.to_string_lossy()).collect::<Vec<_>>().join("\n")),
        Event::Transfer(t) => {
            let part = (t.done * 100).checked_div(t.total).unwrap_or(0).to_string();
            transfer(kind::TRANSFER, t, part)
        }
        Event::TransferEnded { transfer: t, error } => transfer(kind::TRANSFER_ENDED, t, error.unwrap_or_default()),
        Event::Accepts(a) => News { flag: a.microphone, number: i64::from(a.images) | i64::from(a.files) << 1 | i64::from(a.drops) << 2, ..new(kind::ACCEPTS) },
        Event::Recording(on) => News { flag: on, ..new(kind::RECORDING) },
        Event::Notice(s) => text(kind::NOTICE, s),
        // Drawn here; and phones share no USB devices and no cameras.
        Event::Cursor(_) | Event::Filming(_) | Event::Usb(..) | Event::Warnings(_) => return None,
    })
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

enum Job {
    Draw,
    /// A window to draw in, or none any longer. Says when it is done with the old one.
    Window(Option<SurfaceTargetUnsafe>, (u32, u32), mpsc::Sender<()>),
    Resize((u32, u32)),
    Quit,
}
// SAFETY: the window's owner waits until the drawing thread is done with it.
unsafe impl Send for Job {}

/// What the threads have in common.
struct Stage {
    view: Mutex<View>,
    gpu: Mutex<Option<Gpu>>,
    /// Whether there is a window. The host sends nothing while there is none.
    open: (Mutex<bool>, Condvar),
    closing: AtomicBool,
    cursor: Mutex<Option<CursorImage>>,
    jobs: mpsc::Sender<Job>,
    begun: Instant,
}

impl Stage {
    fn draw(&self) {
        let _ = self.jobs.send(Job::Draw);
    }
    fn set_open(&self, open: bool) {
        *lock(&self.open.0) = open;
        self.open.1.notify_all();
    }
    /// Runs on the decoder's thread. Waits for a window, which keeps a phone in a pocket from receiving pictures.
    fn show(&self, canvas: &Canvas, changed: &[Tile]) {
        drop(self.open.1.wait_while(lock(&self.open.0), |open| !*open && !self.closing.load(Relaxed)));
        if self.closing.load(Relaxed) {
            return;
        }
        let size = canvas.size();
        if let Some(g) = &mut *lock(&self.gpu) {
            if let Err(e) = g.show(size, canvas.pixels(), changed) {
                eprintln!("cannot draw: {e:#}");
            }
        }
        lock(&self.view).set_desktop(size.0 as f32, size.1 as f32);
        self.draw();
    }
    fn now(&self) -> u64 {
        self.begun.elapsed().as_millis() as u64
    }
}

pub type Emit = Arc<dyn Fn(News) + Send + Sync>;

pub struct Options {
    pub target: Target,
    pub settings: Settings,
    pub screen: Option<ScreenMode>,
    pub clipboard: bool,
    pub touchpad: bool,
    pub density: f32,
}

pub struct Session {
    runtime: tokio::runtime::Runtime,
    link: Link,
    shared: Arc<link::Shared>,
    stage: Arc<Stage>,
    state: Arc<screen::State>,
    threads: Vec<JoinHandle<()>>,
    /// Bits of [`keys::MODIFIERS`] that wait for the next key.
    waiting: Mutex<u32>,
    out: Out,
}

impl Session {
    pub fn start(o: Options, emit: Emit) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).thread_name("slipstream").enable_all().build()?;
        let (jobs, work) = mpsc::channel();
        let stage = Arc::new(Stage {
            view: Mutex::new(View::new(o.density, o.touchpad)), gpu: Mutex::default(), open: Default::default(), closing: AtomicBool::new(false),
            cursor: Mutex::default(), jobs, begun: Instant::now(),
        });
        let shared = Arc::<link::Shared>::default();
        shared.clipboard.store(o.clipboard, Relaxed);
        shared.offers.copies.store(o.clipboard, Relaxed);
        shared.want(o.settings, o.screen.into_iter().collect());
        let (st, em) = (stage.clone(), emit.clone());
        let mut first = true;
        let (state, decoding) = screen::start(0, &shared, true, move |canvas, changed| {
            st.show(canvas, changed);
            if std::mem::take(&mut first) {
                em(News { kind: kind::FIRST_PICTURE, ..Default::default() });
            }
        })?;
        let _inside = runtime.enter();
        let (st, em) = (stage.clone(), emit.clone());
        let link = link::start(o.target, shared.clone(), Arc::new(sound::start()), move |e| match e {
            Event::Cursor(c) => {
                // Kept first: a window that opens meanwhile takes it from there.
                *lock(&st.cursor) = c;
                if let Some(g) = &mut *lock(&st.gpu) {
                    g.set_cursor(lock(&st.cursor).as_ref());
                }
                st.draw();
            }
            e => {
                if let Some(n) = news(e) {
                    em(n);
                }
            }
        });
        drop(_inside);
        let out = Out { input: link.input.clone(), state: state.clone(), emit };
        let (st, o) = (stage.clone(), out.clone());
        let drawing = std::thread::Builder::new().name("slip drawing".into()).spawn(move || draw(&st, &work, &o))?;
        Ok(Self { runtime, link, shared, stage, state, threads: vec![decoding, drawing], waiting: Mutex::new(0), out })
    }

    /// Says goodbye. Takes well under a second.
    pub fn close(self) {
        self.stage.closing.store(true, Relaxed);
        self.stage.open.1.notify_all();
        self.runtime.block_on(self.link.close());
        self.shared.show_on(0, None);
        let _ = self.stage.jobs.send(Job::Quit);
        self.threads.into_iter().for_each(|t| drop(t.join()));
        self.runtime.shutdown_timeout(Duration::from_millis(100));
    }

    pub fn trust(&self) {
        self.link.answer(Answer::Trust);
    }
    pub fn login(&self, user: String, password: String) {
        self.link.answer(Answer::Login { user, password });
    }
    pub fn again(&self) {
        self.link.answer(Answer::Again);
    }

    /// Draws there from now on, or nowhere. Does not touch the old window any longer once this returns.
    ///
    /// # Safety
    /// The window stays there until it is replaced or taken away here, or the session closes.
    pub unsafe fn set_window(&self, window: Option<SurfaceTargetUnsafe>, size: (u32, u32)) {
        if window.is_none() {
            self.stage.set_open(false);
        }
        lock(&self.stage.view).set_window(size.0 as f32, size.1 as f32);
        let (done, wait) = mpsc::channel();
        if self.stage.jobs.send(Job::Window(window, size, done)).is_ok() {
            let _ = wait.recv();
        }
    }

    pub fn resize(&self, size: (u32, u32)) {
        lock(&self.stage.view).set_window(size.0 as f32, size.1 as f32);
        let _ = self.stage.jobs.send(Job::Resize(size));
    }

    fn with_view<T>(&self, f: impl FnOnce(&mut View) -> T) -> T {
        let r = f(&mut lock(&self.stage.view));
        self.stage.draw();
        r
    }

    /// The keyboard covers this many pixels from below.
    pub fn set_covered(&self, pixels: f32) {
        self.with_view(|v| v.set_covered(pixels));
    }
    pub fn set_touchpad(&self, on: bool) {
        self.with_view(|v| (v.touchpad, v.pointer_shown) = (on, on));
    }
    pub fn toggle_zoom(&self) {
        self.with_view(View::toggle_zoom);
    }

    fn act(&self, acts: Vec<Act>) {
        self.out.pass_on(acts);
    }
    fn send(&self, m: ClientMsg) {
        let _ = self.link.input.send(m);
    }

    pub fn touch(&self, phase: Phase, id: i64, x: f32, y: f32) {
        let now = self.stage.now();
        let acts = self.with_view(|v| v.touch(phase, id, x, y, now));
        self.act(acts);
    }
    pub fn mouse(&self, x: f32, y: f32) {
        let a = self.with_view(|v| v.mouse(x, y));
        self.act(vec![a]);
    }
    pub fn mouse_by(&self, dx: f32, dy: f32) {
        let a = self.with_view(|v| v.mouse_by(dx, dy));
        self.act(vec![a]);
    }
    /// 0 to 4: left, right, middle, back, forward.
    pub fn button(&self, button: i32, pressed: bool) {
        use MouseButton::*;
        if let Some(b) = usize::try_from(button).ok().and_then(|b| [Left, Right, Middle, Back, Forward].get(b).copied()) {
            self.send(ClientMsg::MouseButton { button: b, pressed });
        }
    }
    pub fn wheel(&self, dx: i32, dy: i32) {
        self.send(ClientMsg::Wheel { dx, dy });
    }

    /// A key of a real keyboard.
    pub fn key(&self, code: u16, pressed: bool) {
        self.send(ClientMsg::Key { code, pressed });
    }
    pub fn release_all(&self) {
        *lock(&self.waiting) = 0;
        self.send(ClientMsg::ReleaseAll);
    }
    /// Holds one of [`keys::MODIFIERS`] for the next key, or no longer. Returns the bits of all that wait.
    pub fn modifier(&self, which: u32) -> u32 {
        let mut w = lock(&self.waiting);
        if (which as usize) < keys::MODIFIERS.len() {
            *w ^= 1 << which;
        }
        *w
    }
    /// Presses and releases a key, together with the modifiers that wait for it.
    pub fn tap(&self, code: u16) {
        self.press(code, false);
    }
    fn press(&self, code: u16, shift: bool) {
        let waiting = std::mem::take(&mut *lock(&self.waiting));
        let held: Vec<u16> = keys::MODIFIERS.iter().enumerate().filter(|(i, k)| waiting & (1 << i) != 0 || shift && **k == keys::SHIFT).map(|(_, k)| *k).collect();
        held.iter().for_each(|k| self.key(*k, true));
        self.key(code, true);
        self.key(code, false);
        held.iter().rev().for_each(|k| self.key(*k, false));
    }
    /// Types this. Returns the characters that have no key.
    pub fn text(&self, text: &str) -> String {
        text.chars().filter(|c| match keys::key(*c) {
            Some((code, shift)) => {
                self.press(code, shift);
                false
            }
            None => true,
        }).collect()
    }

    pub fn copy_text(&self, text: String) {
        if !text.is_empty() && text.len() <= 1 << 20 {
            self.shared.give(Give::Outdated);
            self.send(ClientMsg::Clipboard(text));
        }
    }
    pub fn copy_image(&self, png: Vec<u8>) {
        self.shared.give(Give::Image(png.into()));
    }
    /// To the downloads there.
    pub fn send_files(&self, files: Vec<PathBuf>) {
        if !files.is_empty() {
            self.shared.give(Give::Dropped(files));
        }
    }
    pub fn cancel(&self, transfer: i64) {
        self.shared.give(Give::Cancel(transfer as u64));
    }
    pub fn set_microphone(&self, on: bool) {
        self.shared.offers.set(on, self.shared.offers.printing(), self.shared.offers.copies.load(Relaxed));
    }
    pub fn set_settings(&self, s: Settings) {
        self.shared.want_settings(s);
        self.send(ClientMsg::Settings(s));
    }
    pub fn set_screen(&self, s: ScreenMode) {
        self.shared.want_screens(vec![s]);
        self.send(ClientMsg::Screens(vec![s]));
    }

    /// For people wondering how fast it is. Empty while there is no picture.
    pub fn stats(&self) -> String {
        let ((w, h), (fps, mbps)) = (self.state.size(), self.state.speed());
        if w == 0 {
            return String::new();
        }
        let decoder = if self.state.on_gpu.load(Relaxed) { "GPU" } else { "CPU" };
        format!("{fps:.0} FPS  {mbps:.1} Mbps  {:.1} ms  {w}x{h}  {decoder}", self.shared.rtt_us.load(Relaxed) as f32 / 1e3)
    }
}

/// Where the acts of fingers go.
#[derive(Clone)]
struct Out {
    input: tokio::sync::mpsc::UnboundedSender<ClientMsg>,
    state: Arc<screen::State>,
    emit: Emit,
}

impl Out {
    fn pass_on(&self, acts: Vec<Act>) {
        let (w, h) = self.state.size();
        let part = |v: f32, len: u32| (v / (len.max(2) - 1) as f32 * 65535.0).round().clamp(0.0, 65535.0) as u16;
        for a in acts {
            let m = match a {
                Act::Move(x, y) => ClientMsg::MouseMove { screen: 0, x: part(x, w), y: part(y, h) },
                Act::Button(button, pressed) => ClientMsg::MouseButton { button, pressed },
                Act::Wheel(dx, dy) => ClientMsg::Wheel { dx, dy },
                Act::Buzz => {
                    (self.emit)(News { kind: kind::BUZZ, ..Default::default() });
                    continue;
                }
            };
            let _ = self.input.send(m);
        }
    }
}

/// The ways to draw, best first. A window of Android takes only one at a time: with both in one [`wgpu::Instance`], Vulkan has the
/// window already when OpenGL turns out to be the one that works.
const WAYS: &[wgpu::Backends] = if cfg!(target_os = "android") { &[wgpu::Backends::VULKAN, wgpu::Backends::GL] } else { &[wgpu::Backends::all()] };

/// The same window once more.
fn same(target: &SurfaceTargetUnsafe) -> SurfaceTargetUnsafe {
    match target {
        SurfaceTargetUnsafe::RawHandle { raw_display_handle, raw_window_handle } => {
            SurfaceTargetUnsafe::RawHandle { raw_display_handle: *raw_display_handle, raw_window_handle: *raw_window_handle }
        }
        #[cfg(target_vendor = "apple")]
        SurfaceTargetUnsafe::CoreAnimationLayer(layer) => SurfaceTargetUnsafe::CoreAnimationLayer(*layer),
        #[allow(unreachable_patterns)]
        _ => unreachable!("the apps make no others"),
    }
}

/// The drawing thread.
fn draw(stage: &Stage, work: &mpsc::Receiver<Job>, out: &Out) {
    let instance = |way: usize| wgpu::Instance::new(wgpu::InstanceDescriptor { backends: WAYS[way], ..wgpu::InstanceDescriptor::new_without_display_handle() });
    // The one in use, which is the first that worked.
    let mut way = (0, instance(0));
    let mut window: Option<Window> = None;
    loop {
        let deadline = lock(&stage.view).deadline();
        let first = match deadline {
            Some(d) => work.recv_timeout(Duration::from_millis(d.saturating_sub(stage.now()))),
            None => work.recv().map_err(Into::into),
        };
        let mut dirty = false;
        let jobs = match first {
            Ok(j) => Some(j),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        for j in jobs.into_iter().chain(std::iter::from_fn(|| work.try_recv().ok())) {
            match j {
                Job::Draw => dirty = true,
                Job::Resize(size) => {
                    if let (Some(w), Some(g)) = (&mut window, &*lock(&stage.gpu)) {
                        if w.size() != size {
                            w.resize(&g.device, size);
                        }
                    }
                    dirty = true;
                }
                Job::Window(new, size, done) => {
                    window = None;
                    if let Some(target) = new {
                        let made = loop {
                            // SAFETY: whoever sent it keeps it until this thread says that it is done with it.
                            let made = unsafe { way.1.create_surface_unsafe(same(&target)) }.map_err(anyhow::Error::from).and_then(|s| {
                                let mut gpu = lock(&stage.gpu);
                                let old = gpu.take();
                                let (w, mut g) = Window::new(&way.1, s, size, old)?;
                                g.set_cursor(lock(&stage.cursor).as_ref());
                                *gpu = Some(g);
                                Ok(w)
                            });
                            match made {
                                Err(e) if way.0 + 1 < WAYS.len() => {
                                    eprintln!("cannot draw with {:?}: {e:#}", WAYS[way.0]);
                                    way = (way.0 + 1, instance(way.0 + 1));
                                }
                                made => break made,
                            }
                        };
                        match made {
                            Ok(w) => {
                                window = Some(w);
                                stage.set_open(true);
                            }
                            Err(e) => eprintln!("cannot draw: {e:#}"),
                        }
                    }
                    let _ = done.send(());
                    dirty = true;
                }
                Job::Quit => return,
            }
        }
        let acts = lock(&stage.view).tick(stage.now());
        if !acts.is_empty() {
            out.pass_on(acts);
        }
        let Some(w) = window.as_ref().filter(|_| dirty) else { continue };
        let Some((device, queue)) = lock(&stage.gpu).as_ref().map(|g| (g.device.clone(), g.queue.clone())) else { continue };
        // Waits for the display, and not while the decoder wants the GPU.
        let frame = match w.next(&device) {
            Ok(Some(f)) => f,
            Ok(None) => continue,
            Err(e) => {
                eprintln!("cannot draw: {e:#}");
                continue;
            }
        };
        let scene = {
            let v = lock(&stage.view);
            Scene { desktop: v.place(), scale: v.scale(), density: v.density(), pointer: v.pointer_shown.then(|| v.pointer_place()) }
        };
        if let Some(g) = &*lock(&stage.gpu) {
            g.draw(&frame.texture, &scene);
        }
        queue.present(frame);
    }
}
