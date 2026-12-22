//! The viewer window: input goes to the host, and the host's cursor shape is drawn by Windows itself.

use crate::{
    layout::{desktop_size, fit, to_remote},
    prefs::Prefs,
};
use anyhow::{Context, Result};
use slip_proto::{keys::evdev, ClientMsg, CursorImage, MouseButton};
use std::{cell::RefCell, ffi::c_void};
use tokio::sync::mpsc::UnboundedSender;
use windows::{
    core::{w, HSTRING},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};

/// `lparam` is a `Box<Option<CursorImage>>`.
const WM_CURSOR: u32 = WM_APP + 1;
/// `lparam` is a `Box<String>`.
const WM_TITLE: u32 = WM_APP + 2;
/// `lparam` is a `Box<String>` with the reason. `wparam` is 1 if connecting again makes sense.
const WM_ENDED: u32 = WM_APP + 3;
/// `wparam` and `lparam` are the picture's new width and height.
const WM_PICTURE: u32 = WM_APP + 4;
/// Runs out once the window has kept its size for a moment.
const RESIZE_TIMER: usize = 1;

struct State {
    hwnd: HWND,
    input: UnboundedSender<ClientMsg>,
    retry: UnboundedSender<()>,
    on_resize: Box<dyn Fn((u32, u32))>,
    picture: (i32, i32),
    cursor: HCURSOR,
    own_cursor: bool,
    buttons: u32,
    fullscreen: Option<WINDOWPLACEMENT>,
    focused: bool,
    prefs: Prefs,
    max_fps: u32,
    /// The user is dragging the window's edge right now.
    sizing: bool,
    /// Desktop size last asked for.
    asked: Option<(u32, u32)>,
}

thread_local!(static STATE: RefCell<Option<State>> = const { RefCell::new(None) });

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Lets other threads reach the window.
#[derive(Clone, Copy)]
pub struct Handle(pub isize);

impl Handle {
    pub fn hwnd(self) -> HWND {
        HWND(self.0 as *mut c_void)
    }
    fn post<T>(self, msg: u32, v: T) {
        self.post_with(msg, 0, v);
    }
    fn post_with<T>(self, msg: u32, w: usize, v: T) {
        let p = Box::into_raw(Box::new(v));
        // SAFETY: the window procedure takes the box back; if posting fails it is freed here.
        unsafe {
            if PostMessageW(Some(self.hwnd()), msg, WPARAM(w), LPARAM(p as isize)).is_err() {
                drop(Box::from_raw(p));
            }
        }
    }
    pub fn cursor(self, c: Option<CursorImage>) {
        self.post(WM_CURSOR, c);
    }
    pub fn picture(self, (w, h): (u32, u32)) {
        // SAFETY: plain numbers. If the window is gone, nobody needs them.
        let _ = unsafe { PostMessageW(Some(self.hwnd()), WM_PICTURE, WPARAM(w as usize), LPARAM(h as isize)) };
    }
    pub fn title(self, t: String) {
        self.post(WM_TITLE, t);
    }
    pub fn ended(self, why: String) {
        self.post(WM_ENDED, why);
    }
    /// Asks whether to connect again. The answer arrives on the channel given to [`create`].
    pub fn stopped(self, why: String) {
        self.post_with(WM_ENDED, 1, why);
    }
}

/// Asks Windows to run this program promptly even when another window has the focus. A frame that
/// waits 20 ms for a CPU is a visible stutter, and the viewer uses very little CPU in total.
pub fn run_promptly() {
    use windows::Win32::System::Threading::*;
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        StateMask: 0,
    };
    // SAFETY: passes a valid struct and its size. Failure only means default scheduling.
    unsafe {
        let me = GetCurrentProcess();
        let _ = SetPriorityClass(me, HIGH_PRIORITY_CLASS);
        let _ = SetProcessInformation(me, ProcessPowerThrottling, (&raw const state).cast(), size_of_val(&state) as u32);
    }
}

pub fn client_size(hwnd: HWND) -> (u32, u32) {
    let mut r = RECT::default();
    // SAFETY: fills a valid struct.
    let _ = unsafe { GetClientRect(hwnd, &mut r) };
    (r.right.max(0) as u32, r.bottom.max(0) as u32)
}

fn monitor(hwnd: HWND) -> MONITORINFO {
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: fills a valid struct. There is always a nearest monitor.
    let _ = unsafe { GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi) };
    mi
}

pub fn monitor_size(hwnd: HWND) -> (u32, u32) {
    let r = monitor(hwnd).rcMonitor;
    ((r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32)
}

/// Resizes the window around a picture, if the screen has room, and centres it.
fn place(hwnd: HWND, (w, h): (u32, u32)) {
    // SAFETY: valid structs, on the window's thread.
    unsafe {
        let mut r = RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 };
        let _ = AdjustWindowRectExForDpi(&mut r, WS_OVERLAPPEDWINDOW, true, WINDOW_EX_STYLE(0), GetDpiForWindow(hwnd));
        let a = monitor(hwnd).rcWork;
        let (w, h) = ((r.right - r.left).min(a.right - a.left), (r.bottom - r.top).min(a.bottom - a.top));
        let (x, y) = ((a.left + a.right - w) / 2, (a.top + a.bottom - h) / 2);
        let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Tells the window what the host offers. `asked` is the desktop size already asked for.
pub fn connected(hwnd: HWND, picture: (u32, u32), asked: Option<(u32, u32)>, max_fps: u32) {
    with(|s| {
        s.picture = (picture.0 as i32, picture.1 as i32);
        (s.asked, s.max_fps) = (asked, max_fps);
    });
    if asked.is_none() {
        place(hwnd, picture);
    }
    show_menu_bar(hwnd);
}

pub fn create(prefs: Prefs, input: UnboundedSender<ClientMsg>, retry: UnboundedSender<()>, on_resize: Box<dyn Fn((u32, u32))>) -> Result<Handle> {
    // SAFETY: standard window creation, on the thread that later runs the message loop.
    unsafe {
        // Real pixels: Windows must not blur the picture by scaling it.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let module = GetModuleHandleW(None)?;
        let arrow = LoadCursorW(None, IDC_ARROW)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: module.into(),
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            lpszClassName: w!("slip-viewer"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0), class.lpszClassName, w!("Slipstream"), WS_OVERLAPPEDWINDOW, CW_USEDEFAULT,
            CW_USEDEFAULT, 1280, 720, None, None, Some(module.into()), None,
        )?;
        show_menu_bar(hwnd);
        place(hwnd, (1920, 1080));
        STATE.with(|s| {
            *s.borrow_mut() = Some(State {
                hwnd, input, retry, on_resize, picture: (1920, 1080), cursor: arrow,
                own_cursor: false, buttons: 0, fullscreen: None, focused: false,
                prefs, max_fps: 0, sizing: false, asked: None,
            })
        });
        show_menu_bar(hwnd);
        Ok(Handle(hwnd.0 as isize))
    }
}

/// What a menu entry does.
#[derive(Clone, Copy)]
enum Action {
    Fps(u32),
    Quality(u8),
    Bitrate(u32),
    Exact,
    Sound,
    AutoResize,
    Clipboard,
    FullScreen,
    Close,
}

/// Menu entries by command number, starting at 1.
type Actions = Vec<Action>;

thread_local!(static ACTIONS: RefCell<Actions> = const { RefCell::new(vec![]) });

/// Builds the menu with the current settings ticked.
unsafe fn build_menu(prefs: &Prefs, max_fps: u32, display_hz: u32, full: bool, bar: bool) -> windows::core::Result<HMENU> {
    let mut actions = Actions::new();
    let mut add = |menu: HMENU, text: &str, ticked: bool, a: Action| {
        actions.push(a);
        let tick = if ticked { MF_CHECKED } else { MF_UNCHECKED };
        AppendMenuW(menu, MF_STRING | tick, actions.len(), &HSTRING::from(text))
    };
    let s = &prefs.settings;
    let sub = |menu: HMENU, child: HMENU, text: &str| AppendMenuW(menu, MF_POPUP, child.0 as usize, &HSTRING::from(text));
    let menu = if bar { CreateMenu()? } else { CreatePopupMenu()? };

    let speed = CreatePopupMenu()?;
    add(speed, &format!("As fast as the host allows ({max_fps})"), s.fps == 0, Action::Fps(0))?;
    let mut rates = vec![30, 60, 90, 120, 144, 165, 240, display_hz, s.fps];
    rates.retain(|r| *r > 1 && (max_fps == 0 || *r <= max_fps || *r == s.fps));
    rates.sort_unstable();
    rates.dedup();
    for r in rates {
        let note = if r == display_hz { " (this display)" } else { "" };
        add(speed, &format!("{r} FPS{note}"), s.fps == r, Action::Fps(r))?;
    }
    sub(menu, speed, "&Frame rate")?;

    let quality = CreatePopupMenu()?;
    let mut levels = vec![(40, "Low"), (60, "Medium"), (75, "High"), (90, "Very high"), (100, "Best")];
    if !levels.iter().any(|l| l.0 == s.quality) {
        levels.push((s.quality, "Custom"));
        levels.sort_unstable();
    }
    for (q, name) in levels {
        add(quality, &format!("{name} ({q})"), s.quality == q, Action::Quality(q))?;
    }
    AppendMenuW(quality, MF_SEPARATOR, 0, None)?;
    add(quality, "Sharpen still areas to exact pixels", s.exact, Action::Exact)?;
    AppendMenuW(quality, MF_SEPARATOR, 0, None)?;
    let mut limits = vec![0, 10, 25, 50, 100, 200, s.bitrate_mbps];
    limits.sort_unstable();
    limits.dedup();
    for m in limits {
        let text = if m == 0 { "No bandwidth limit".into() } else { format!("At most {m} Mbps") };
        add(quality, &text, s.bitrate_mbps == m, Action::Bitrate(m))?;
    }
    sub(menu, quality, "&Quality")?;

    let view = CreatePopupMenu()?;
    add(view, "Full screen\tCtrl+Alt+Enter", full, Action::FullScreen)?;
    add(view, "Resize desktop with window", prefs.auto_resize, Action::AutoResize)?;
    add(view, "Share clipboard", prefs.clipboard, Action::Clipboard)?;
    add(view, "Play sound", s.audio, Action::Sound)?;
    if !bar {
        AppendMenuW(view, MF_SEPARATOR, 0, None)?;
        add(view, "Disconnect", false, Action::Close)?;
    }
    sub(menu, view, "&View")?;
    ACTIONS.set(actions);
    Ok(menu)
}

fn current_menu(hwnd: HWND, bar: bool) -> Option<HMENU> {
    // SAFETY: reads the display's refresh rate, then builds a menu this thread owns.
    unsafe {
        let dc = GetDC(Some(hwnd));
        let hz = GetDeviceCaps(Some(dc), VREFRESH).max(0) as u32;
        ReleaseDC(Some(hwnd), dc);
        let (prefs, max, full) = with(|s| (s.prefs, s.max_fps, s.fullscreen.is_some()))?;
        build_menu(&prefs, max, hz, full, bar).ok()
    }
}

/// Puts up-to-date menus at the top of the window. Full screen has none.
fn show_menu_bar(hwnd: HWND) {
    let full = with(|s| s.fullscreen.is_some()) == Some(true);
    // Before the state exists there are no settings to show, but the bar must take its space already.
    // SAFETY: the old menu is freed only after the window stopped using it.
    unsafe {
        let old = GetMenu(hwnd);
        let new = if full {
            None
        } else {
            current_menu(hwnd, true).or_else(|| {
                let m = CreateMenu().ok()?;
                AppendMenuW(m, MF_STRING, 0, w!("...")).ok().map(|()| m)
            })
        };
        let _ = SetMenu(hwnd, new);
        if !old.is_invalid() {
            let _ = DestroyMenu(old);
        }
    }
}

fn popup_menu(hwnd: HWND) {
    let Some(menu) = current_menu(hwnd, false) else { return };
    // SAFETY: the menu is freed after it closes. Its commands arrive as ordinary messages.
    unsafe {
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_TOPALIGN, p.x, p.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
    }
}

unsafe fn act(hwnd: HWND, a: Action) {
    with(|s| {
        let p = &mut s.prefs;
        match a {
            Action::Fps(n) => p.settings.fps = n,
            Action::Quality(n) => p.settings.quality = n,
            Action::Bitrate(n) => p.settings.bitrate_mbps = n,
            Action::Exact => p.settings.exact ^= true,
            Action::Sound => p.settings.audio ^= true,
            Action::AutoResize => p.auto_resize ^= true,
            Action::Clipboard => {
                p.clipboard ^= true;
                crate::app::SHARE_CLIPBOARD.store(p.clipboard, std::sync::atomic::Ordering::Relaxed);
            }
            Action::FullScreen | Action::Close => return,
        }
        p.save();
        let _ = s.input.send(ClientMsg::Settings(s.prefs.settings));
    });
    match a {
        Action::FullScreen => toggle_fullscreen(hwnd),
        Action::Close => drop(PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0))),
        _ => {
            show_menu_bar(hwnd);
            resize_soon(hwnd);
        }
    }
}

/// Asks for a desktop of the window's size, once the size has settled.
fn resize_soon(hwnd: HWND) {
    // SAFETY: a timer on this thread's window. Setting it again restarts it.
    unsafe { SetTimer(Some(hwnd), RESIZE_TIMER, 150, None) };
}

fn ask_for_size(hwnd: HWND) {
    with(|s| {
        let (w, h) = client_size(hwnd);
        if s.sizing || !s.prefs.auto_resize || w == 0 || h == 0 {
            return;
        }
        let (width, height) = desktop_size((w, h));
        if s.asked.replace((width, height)) != Some((width, height)) {
            let _ = s.input.send(ClientMsg::Screens(crate::app::screens(Some((width, height)))));
        }
    });
}

/// Shows the window and handles messages until it is closed.
pub fn run(h: Handle, fullscreen: bool) -> Result<()> {
    // SAFETY: the hook and the loop live on this thread.
    unsafe {
        let _ = ShowWindow(h.hwnd(), SW_SHOW);
        if fullscreen {
            toggle_fullscreen(h.hwnd());
        }
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(system_keys), Some(GetModuleHandleW(None)?.into()), 0)
            .context("keyboard hook")?;
        let mut m = MSG::default();
        // No TranslateMessage: the host wants keys, not characters.
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            DispatchMessageW(&m);
        }
        let _ = UnhookWindowsHookEx(hook);
    }
    Ok(())
}

fn down(k: VIRTUAL_KEY) -> bool {
    // SAFETY: no preconditions.
    unsafe { GetAsyncKeyState(k.0.into()) < 0 }
}

/// In full screen, sends keys Windows would keep for itself (Windows key, Alt+Tab) to the host.
unsafe extern "system" fn system_keys(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
        let alt = k.flags.contains(LLKHF_ALTDOWN);
        let vk = VIRTUAL_KEY(k.vkCode as u16);
        let reserved = matches!(vk, VK_LWIN | VK_RWIN) || (alt && matches!(vk, VK_TAB | VK_ESCAPE | VK_F4)) || (vk == VK_ESCAPE && down(VK_CONTROL));
        let released = matches!(wp.0 as u32, WM_KEYUP | WM_SYSKEYUP);
        let taken = reserved
            && with(|s| {
                let grab = s.focused && s.fullscreen.is_some();
                if grab {
                    if let Some(code) = evdev(k.scanCode as u8, k.flags.contains(LLKHF_EXTENDED)) {
                        let _ = s.input.send(ClientMsg::Key { code, pressed: !released });
                    }
                }
                grab
            }) == Some(true);
        if taken {
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

fn key(vk: VIRTUAL_KEY, lp: isize, pressed: bool) {
    let (mut scan, mut ext) = ((lp >> 16) as u8, lp >> 24 & 1 != 0);
    if scan == 0 {
        // Keys from on-screen keyboards and automation can lack a scan code.
        // SAFETY: no preconditions.
        let s = unsafe { MapVirtualKeyW(vk.0.into(), MAPVK_VK_TO_VSC_EX) };
        (scan, ext) = (s as u8, s >> 8 == 0xe0);
    }
    let code = match vk {
        VK_PAUSE => Some(119),
        VK_NUMLOCK => Some(69),
        _ => evdev(scan, ext),
    };
    let Some(code) = code else { return };
    with(|s| {
        // Windows reports Print Screen only when it is released.
        if vk == VK_SNAPSHOT && !pressed {
            let _ = s.input.send(ClientMsg::Key { code, pressed: true });
        }
        let _ = s.input.send(ClientMsg::Key { code, pressed });
    });
}

fn button(button: MouseButton, pressed: bool) {
    let capture = with(|s| {
        let bit = 1 << button as u32;
        if pressed { s.buttons |= bit } else { s.buttons &= !bit }
        let _ = s.input.send(ClientMsg::MouseButton { button, pressed });
        (s.hwnd, s.buttons != 0)
    });
    // Outside the state borrow, because these send messages back to the window.
    // SAFETY: called on the window's thread.
    unsafe {
        match capture {
            Some((hwnd, true)) => drop(SetCapture(hwnd)),
            _ => drop(ReleaseCapture()),
        }
    }
}

fn mouse_move(lp: isize) {
    let (x, y) = (i32::from(lp as i16), i32::from((lp >> 16) as i16));
    with(|s| {
        let (w, h) = client_size(s.hwnd);
        let (x, y) = to_remote(fit((w as i32, h as i32), s.picture), x, y);
        let _ = s.input.send(ClientMsg::MouseMove { screen: 0, x, y });
    });
}

unsafe fn toggle_fullscreen(hwnd: HWND) {
    let old = with(|s| s.fullscreen.take()).flatten();
    if let Some(p) = old {
        SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_OVERLAPPEDWINDOW | WS_VISIBLE).0 as isize);
        show_menu_bar(hwnd);
        let _ = SetWindowPlacement(hwnd, &p);
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
        return;
    }
    let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    if GetWindowPlacement(hwnd, &mut p).is_ok() {
        let r = monitor(hwnd).rcMonitor;
        with(|s| s.fullscreen = Some(p));
        show_menu_bar(hwnd);
        SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP | WS_VISIBLE).0 as isize);
        let _ = SetWindowPos(hwnd, Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED);
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let vk = VIRTUAL_KEY(wp.0 as u16);
    match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if matches!(vk, VK_RETURN | VK_M) && down(VK_CONTROL) && down(VK_MENU) {
                if lp.0 >> 30 & 1 == 0 {
                    with(|s| s.input.send(ClientMsg::ReleaseAll));
                    if vk == VK_M { popup_menu(hwnd) } else { toggle_fullscreen(hwnd) }
                }
            } else {
                key(vk, lp.0, true);
            }
        }
        WM_KEYUP | WM_SYSKEYUP => key(vk, lp.0, false),
        WM_MOUSEMOVE => mouse_move(lp.0),
        WM_LBUTTONDOWN => button(MouseButton::Left, true),
        WM_LBUTTONUP => button(MouseButton::Left, false),
        WM_RBUTTONDOWN => button(MouseButton::Right, true),
        WM_RBUTTONUP => button(MouseButton::Right, false),
        WM_MBUTTONDOWN => button(MouseButton::Middle, true),
        WM_MBUTTONUP => button(MouseButton::Middle, false),
        WM_XBUTTONDOWN | WM_XBUTTONUP => {
            button(if wp.0 >> 16 == 1 { MouseButton::Back } else { MouseButton::Forward }, msg == WM_XBUTTONDOWN);
            return LRESULT(1);
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let d = i32::from((wp.0 >> 16) as i16);
            let m = if msg == WM_MOUSEWHEEL { ClientMsg::Wheel { dx: 0, dy: -d } } else { ClientMsg::Wheel { dx: d, dy: 0 } };
            with(|s| s.input.send(m));
        }
        WM_SETCURSOR if lp.0 as u16 as u32 == HTCLIENT => {
            SetCursor(with(|s| s.cursor));
            return LRESULT(1);
        }
        WM_SETFOCUS => drop(with(|s| s.focused = true)),
        WM_KILLFOCUS => {
            with(|s| {
                s.focused = false;
                s.buttons = 0;
                s.input.send(ClientMsg::ReleaseAll)
            });
            let _ = ReleaseCapture();
        }
        WM_SIZE => {
            with(|s| (s.on_resize)(client_size(hwnd)));
            resize_soon(hwnd);
        }
        WM_ENTERSIZEMOVE => drop(with(|s| s.sizing = true)),
        WM_EXITSIZEMOVE => {
            with(|s| s.sizing = false);
            resize_soon(hwnd);
        }
        WM_TIMER if wp.0 == RESIZE_TIMER => {
            let _ = KillTimer(Some(hwnd), RESIZE_TIMER);
            ask_for_size(hwnd);
        }
        WM_PICTURE => drop(with(|s| s.picture = (wp.0 as i32, lp.0 as i32))),
        WM_COMMAND if lp.0 == 0 => {
            let action = ACTIONS.with_borrow(|a| a.get((wp.0 & 0xffff).wrapping_sub(1)).copied());
            if let Some(a) = action {
                act(hwnd, a);
            }
        }
        // The video thread paints everything; erasing first would flicker.
        WM_ERASEBKGND => return LRESULT(1),
        WM_CURSOR => {
            let image = *Box::from_raw(lp.0 as *mut Option<CursorImage>);
            let new = image.as_ref().map_or(Ok(HCURSOR::default()), make_cursor);
            if let Ok(new) = new {
                let old = with(|s| {
                    let old = std::mem::replace(&mut s.cursor, new);
                    std::mem::replace(&mut s.own_cursor, true).then_some(old)
                });
                let mut p = POINT::default();
                if GetCursorPos(&mut p).is_ok() && WindowFromPoint(p) == hwnd {
                    SetCursor(Some(new));
                }
                if let Some(old) = old.flatten().filter(|c| !c.is_invalid()) {
                    let _ = DestroyIcon(old.into());
                }
            }
        }
        WM_TITLE => drop(SetWindowTextW(hwnd, &HSTRING::from(*Box::from_raw(lp.0 as *mut String)))),
        WM_ENDED => {
            let why = *Box::from_raw(lp.0 as *mut String);
            let buttons = if wp.0 == 1 { MB_RETRYCANCEL } else { MB_OK };
            if MessageBoxW(Some(hwnd), &HSTRING::from(why), w!("Slipstream"), buttons | MB_ICONINFORMATION) == IDRETRY {
                with(|s| s.retry.send(()));
            } else {
                let _ = DestroyWindow(hwnd);
            }
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

fn make_cursor(c: &CursorImage) -> Result<HCURSOR> {
    let (w, h) = (c.width as usize, c.height as usize);
    anyhow::ensure!((1..=512).contains(&w) && (1..=512).contains(&h) && c.bgra.len() == w * h * 4, "bad cursor image");
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: the bitmap holds w*h*4 bytes, matching the checked image; both bitmaps are freed after use.
    unsafe {
        let mut bits = std::ptr::null_mut();
        let color = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, w * h * 4);
        for (d, s) in dst.chunks_exact_mut(4).zip(c.bgra.chunks_exact(4)) {
            let a = u32::from(s[3]);
            // Windows cursors want colour that is not multiplied by alpha.
            for i in 0..3 {
                d[i] = if a == 0 { 0 } else { (u32::from(s[i]) * 255 / a).min(255) as u8 };
            }
            d[3] = s[3];
        }
        let mask_bits = vec![0u8; w.div_ceil(16) * 2 * h];
        let mask = CreateBitmap(w as i32, h as i32, 1, 1, Some(mask_bits.as_ptr().cast()));
        let icon = CreateIconIndirect(&ICONINFO { fIcon: FALSE, xHotspot: c.hot_x, yHotspot: c.hot_y, hbmMask: mask, hbmColor: color });
        let _ = DeleteObject(mask.into());
        let _ = DeleteObject(color.into());
        Ok(HCURSOR(icon?.0))
    }
}
