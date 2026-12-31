//! The few things every system does in its own way.

#[cfg(windows)]
pub use windows_only::*;

#[cfg(not(windows))]
mod others {
    pub fn start() {}
    /// Nothing is grabbed here: the window system decides which keys it keeps.
    pub fn grab_keys(_: impl Fn(u16, bool) + Send + 'static) {}
    pub fn grabbing(_: super::Grab) {}
    pub fn has_windows_key() -> bool {
        false
    }
    /// winit tells of movements here.
    pub fn watch_mouse(_: impl Fn(i32, i32) + Send + 'static) {}
    pub fn lock_mouse(_: bool) {}
}
#[cfg(not(windows))]
pub use others::*;

#[cfg(target_os = "macos")]
#[path = "open_mac.rs"]
mod open_mac;
#[cfg(target_os = "macos")]
pub use open_mac::on_open;

#[cfg(windows)]
mod windows_only {
    use std::{cell::RefCell, collections::HashMap, sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, Ordering::Relaxed}};
    use windows::Win32::{
        Foundation::*,
        System::{Console::*, LibraryLoader::GetModuleHandleW, Threading::*},
        Graphics::Gdi::{GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST},
        UI::{HiDpi::GetDpiForWindow, Input::{KeyboardAndMouse::*, *}, Shell::{DefSubclassProc, SetWindowSubclass}, WindowsAndMessaging::*},
    };
    use super::{Grab, Taken};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    pub fn handle(w: &winit::window::Window) -> Option<HWND> {
        match w.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
            _ => None,
        }
    }

    thread_local!(static BEFORE: RefCell<HashMap<isize, (WINDOWPLACEMENT, u32)>> = RefCell::default());

    /// A window that was minimized while the display's scale changed only learns of it as it comes back, before it has its
    /// size again. winit works out the new size from the one at that moment, which is none, and the window would be too
    /// small to be seen. So the size from before is put back, for the new scale.
    pub fn keep_size(w: &winit::window::Window) {
        if let Some(h) = handle(w) {
            // SAFETY: the window is ours and belongs to this thread.
            unsafe {
                let _ = SetWindowSubclass(h, Some(scaled), 1, 0);
            }
        }
    }

    unsafe extern "system" fn scaled(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, _: usize) -> LRESULT {
        let place = || {
            let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            GetWindowPlacement(h, &mut p).is_ok().then_some(p)
        };
        match msg {
            // Comes right before the other one, while the size is still known.
            WM_GETDPISCALEDSIZE => {
                let hidden = IsIconic(h).as_bool().then(place).flatten().map(|p| (p, GetDpiForWindow(h)));
                BEFORE.with_borrow_mut(|b| match hidden {
                    Some(p) => b.insert(h.0 as isize, p),
                    None => b.remove(&(h.0 as isize)),
                });
            }
            WM_DPICHANGED => {
                let r = DefSubclassProc(h, msg, wp, lp);
                let before = BEFORE.with_borrow_mut(|b| b.remove(&(h.0 as isize)));
                if let (Some((before, old)), Some(mut now)) = (before, place()) {
                    let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                    let _ = GetMonitorInfoW(MonitorFromRect(&before.rcNormalPosition, MONITOR_DEFAULTTONEAREST), &mut m);
                    now.rcNormalPosition = rescaled(before.rcNormalPosition, m.rcMonitor, m.rcWork, old as i32, (wp.0 & 0xffff) as i32);
                    if IsIconic(h).as_bool() {
                        now.showCmd = SW_SHOWMINNOACTIVE.0 as u32;
                    }
                    let _ = SetWindowPlacement(h, &now);
                }
                return r;
            }
            _ => {}
        }
        DefSubclassProc(h, msg, wp, lp)
    }

    /// The place of a window at another scale: as large as before for the eye, but not larger than the display. One that
    /// fills the display goes on doing so.
    fn rescaled(r: RECT, monitor: RECT, work: RECT, old: i32, new: i32) -> RECT {
        if r.left <= monitor.left && r.top <= monitor.top && r.right >= monitor.right && r.bottom >= monitor.bottom {
            return r;
        }
        let size = |a: i32, b: i32, most: i32| ((b - a) * new / old.max(1)).min(most);
        let (w, h) = (size(r.left, r.right, work.right - work.left), size(r.top, r.bottom, work.bottom - work.top));
        let (x, y) = (r.left.min(work.right - w).max(work.left), r.top.min(work.bottom - h).max(work.top));
        RECT { left: x, top: y, right: x + w, bottom: y + h }
    }

    /// Writes to the terminal this was started from, if any, and asks Windows to run this program promptly even when
    /// another window has the focus. A frame that waits 20 ms for a CPU is a visible stutter, and the viewer uses very
    /// little CPU in total.
    pub fn start() {
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
            StateMask: 0,
        };
        // SAFETY: passes a valid struct and its size. Failure only means default scheduling, or no terminal.
        unsafe {
            // Attaching replaces outputs that were sent to a file.
            if GetStdHandle(STD_OUTPUT_HANDLE).map_or(true, |h| h.is_invalid() || h.0.is_null()) {
                let _ = AttachConsole(ATTACH_PARENT_PROCESS);
            }
            let me = GetCurrentProcess();
            let _ = SetPriorityClass(me, HIGH_PRIORITY_CLASS);
            let _ = SetProcessInformation(me, ProcessPowerThrottling, (&raw const state).cast(), size_of_val(&state) as u32);
        }
    }

    type OnKey = Box<dyn Fn(u16, bool) + Send>;
    thread_local!(static HOOK: RefCell<Option<(OnKey, Taken)>> = const { RefCell::new(None) });
    static GRAB: AtomicU8 = AtomicU8::new(Grab::Nothing as u8);
    static HOOKED: AtomicBool = AtomicBool::new(false);

    /// Which of the keys that Windows keeps for itself go to the remote desktop now.
    pub fn grabbing(what: Grab) {
        GRAB.store(what as u8, Relaxed);
    }

    /// Whether the Windows key comes from here alone, so that windows should ignore it.
    pub fn has_windows_key() -> bool {
        HOOKED.load(Relaxed)
    }

    /// Calls `f` with the keys taken from Windows. This has a thread of its own: Windows waits for the answer to each key
    /// only for a moment, then acts on the key itself, and gives up on programs that are late too often.
    pub fn grab_keys(f: impl Fn(u16, bool) + Send + 'static) {
        std::thread::spawn(move || {
            HOOK.set(Some((Box::new(f), Taken::default())));
            // SAFETY: the hook lives as long as this thread, which handles messages until the program ends.
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
                let me = GetModuleHandleW(None).ok().map(Into::into);
                if let Err(e) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(system_keys), me, 0) {
                    return eprintln!("the Windows key stays here: {e}");
                }
                HOOKED.store(true, Relaxed);
                let mut m = MSG::default();
                while GetMessageW(&mut m, None, 0, 0).0 > 0 {
                    DispatchMessageW(&m);
                }
            }
        });
    }

    type OnMotion = Box<dyn Fn(i32, i32) + Send>;
    // Whom to tell, and where a mouse was that only knows places: those of virtual machines and remote sessions.
    thread_local!(static MOTION: RefCell<Option<(OnMotion, Option<(i32, i32)>)>> = const { RefCell::new(None) });
    /// The window that hears of movements.
    static LISTENER: AtomicIsize = AtomicIsize::new(0);
    const LISTEN: u32 = WM_APP;

    /// Calls `f` with the mouse's movements while it is locked, as the mouse counts them. winit would ask for raw input from
    /// keyboards along with it, and then the hook above is no longer called.
    pub fn watch_mouse(f: impl Fn(i32, i32) + Send + 'static) {
        std::thread::spawn(move || {
            MOTION.set(Some((Box::new(f), None)));
            // SAFETY: the window belongs to this thread, which handles its messages until the program ends.
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
                let Ok(w) = CreateWindowExW(WINDOW_EX_STYLE(0), windows::core::w!("Message"), None, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) else {
                    return eprintln!("games will not get the mouse: {}", windows::core::Error::from_thread());
                };
                LISTENER.store(w.0 as isize, Relaxed);
                let mut m = MSG::default();
                while GetMessageW(&mut m, None, 0, 0).0 > 0 {
                    match m.message {
                        LISTEN => listen(w, m.wParam.0 != 0),
                        WM_INPUT => moved(HRAWINPUT(m.lParam.0 as *mut _)),
                        _ => {}
                    }
                    // Also lets Windows clean up after raw input.
                    DispatchMessageW(&m);
                }
            }
        });
    }

    pub fn lock_mouse(on: bool) {
        let w = HWND(LISTENER.load(Relaxed) as *mut _);
        if !w.is_invalid() {
            // SAFETY: the window lives as long as the program.
            let _ = unsafe { PostMessageW(Some(w), LISTEN, WPARAM(on.into()), LPARAM(0)) };
        }
    }

    fn listen(w: HWND, on: bool) {
        MOTION.with_borrow_mut(|m| if let Some(m) = m { m.1 = None });
        // The general desktop page's mouse. RIDEV_INPUTSINK, because the window in front is another one of ours.
        let mice = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE }, hwndTarget: if on { w } else { HWND::default() } };
        // SAFETY: one valid entry of the stated size.
        if let Err(e) = unsafe { RegisterRawInputDevices(&[mice], size_of::<RAWINPUTDEVICE>() as u32) } {
            eprintln!("cannot listen to the mouse: {e}");
        }
    }

    fn moved(input: HRAWINPUT) {
        let (mut raw, mut size) = (RAWINPUT::default(), size_of::<RAWINPUT>() as u32);
        // SAFETY: a mouse's message fits, and Windows is told how much room there is. The union is a mouse's if it says so.
        let m = unsafe {
            let n = GetRawInputData(input, RID_INPUT, Some((&raw mut raw).cast()), &mut size, size_of::<RAWINPUTHEADER>() as u32);
            if n == u32::MAX || n == 0 || raw.header.dwType != RIM_TYPEMOUSE.0 {
                return;
            }
            raw.data.mouse
        };
        MOTION.with_borrow_mut(|to| {
            let Some((f, last)) = to else { return };
            let (x, y) = (m.lLastX, m.lLastY);
            let has = |flag: MOUSE_STATE| m.usFlags.0 & flag.0 != 0;
            if !has(MOUSE_MOVE_ABSOLUTE) {
                if (x, y) != (0, 0) {
                    f(x, y);
                }
                return;
            }
            // Counted from 0 to 65535 across the screens.
            let all = has(MOUSE_VIRTUAL_DESKTOP);
            let (w, h) = if all { (SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN) } else { (SM_CXSCREEN, SM_CYSCREEN) };
            // SAFETY: no preconditions.
            let at = |v: i32, len| (i64::from(v) * i64::from(unsafe { GetSystemMetrics(len) }) / 65536) as i32;
            let now = (at(x, w), at(y, h));
            if let Some(was) = last.replace(now).filter(|was| *was != now) {
                f(now.0 - was.0, now.1 - was.1);
            }
        });
    }

    /// Whether one of our windows has the keyboard.
    pub fn in_front() -> bool {
        let mut pid = 0;
        // SAFETY: plain questions to Windows; without a window in front, the process stays 0.
        unsafe {
            GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
            pid == GetCurrentProcessId()
        }
    }

    unsafe extern "system" fn system_keys(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
            let vk = VIRTUAL_KEY(k.vkCode as u16);
            let down = |k: VIRTUAL_KEY| GetAsyncKeyState(k.0.into()) < 0;
            let needs = match vk {
                VK_LWIN | VK_RWIN => Grab::Start,
                VK_ESCAPE if down(VK_CONTROL) => Grab::Start,
                VK_TAB | VK_ESCAPE | VK_F4 | VK_SPACE if k.flags.contains(LLKHF_ALTDOWN) => Grab::All,
                _ => Grab::Nothing,
            };
            let wanted = needs != Grab::Nothing && GRAB.load(Relaxed) >= needs as u8 && in_front();
            let pressed = !matches!(wp.0 as u32, WM_KEYUP | WM_SYSKEYUP);
            // Programs that make up key presses may leave out the scan code.
            let key = match vk {
                VK_LWIN => Some(125),
                VK_RWIN => Some(126),
                _ => slip_proto::keys::evdev(k.scanCode as u8, k.flags.contains(LLKHF_EXTENDED)),
            };
            let taken = key.is_some_and(|key| HOOK.with_borrow_mut(|h| {
                let Some((f, taken)) = h else { return false };
                let ours = taken.key(key, pressed, wanted, down(vk));
                if ours {
                    f(key, pressed);
                }
                ours
            }));
            if taken {
                return LRESULT(1);
            }
        }
        CallNextHookEx(None, code, wp, lp)
    }
}

/// Which of the keys that Windows keeps for itself go to the remote desktop. Each one includes those before it.
#[derive(Clone, Copy, PartialEq)]
#[repr(u8)]
pub enum Grab {
    Nothing,
    /// The Windows key and Ctrl+Esc, which open the Start menu.
    Start,
    /// Also those that leave the window, such as Alt+Tab.
    All,
}

/// The keys whose press was taken from Windows. It must see the release of exactly the others, or it thinks they are held.
#[cfg(any(windows, test))]
#[derive(Default)]
struct Taken(std::collections::BTreeSet<u16>);

#[cfg(any(windows, test))]
impl Taken {
    /// Whether to take this one. `seen`: Windows already knows that the key is down.
    fn key(&mut self, key: u16, pressed: bool, wanted: bool, seen: bool) -> bool {
        if pressed && wanted && (self.0.contains(&key) || !seen) {
            self.0.insert(key);
            return true;
        }
        self.0.remove(&key) && !pressed
    }
}

#[cfg(test)]
mod tests {
    use super::Taken;

    #[test]
    fn windows_sees_both_ends_of_a_key_or_none() {
        let (mut t, win) = (Taken::default(), 125);
        // Taken, with repeats, and let go after the window lost the keyboard.
        assert!(t.key(win, true, true, false) && t.key(win, true, true, false) && t.key(win, false, false, false));
        // Pressed elsewhere, for example Win+1 to come here: the rest belongs to Windows too.
        assert!(!t.key(win, true, false, false) && !t.key(win, true, true, true) && !t.key(win, false, true, true));
        // The release was never seen, for example because the screen got locked.
        assert!(t.key(win, true, true, false));
        assert!(!t.key(win, true, false, false) && !t.key(win, false, false, true));
    }
}

/// Needs someone logged in, and presses the Windows key there: `slip-viewer-….exe --ignored --nocapture`
#[cfg(all(test, windows))]
mod at_screen {
    use super::*;
    use std::{sync::mpsc, time::{Duration, Instant}};
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use winit::{event::*, event_loop::*, platform::{pump_events::EventLoopExtPumpEvents, windows::EventLoopBuilderExtWindows}, window::*};

    struct Seen(Option<Window>, Vec<String>);
    impl winit::application::ApplicationHandler for Seen {
        fn resumed(&mut self, el: &ActiveEventLoop) {
            self.0 = Some(el.create_window(Window::default_attributes().with_title("key test")).unwrap());
        }
        fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, e: WindowEvent) {
            if let WindowEvent::KeyboardInput { event, .. } = e {
                self.1.push(format!("{:?}", event.physical_key));
            }
        }
    }

    fn press(up: bool) {
        let ki = KEYBDINPUT { wVk: VK_LWIN, wScan: 0x5b, dwFlags: KEYEVENTF_EXTENDEDKEY | if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, ..Default::default() };
        let i = INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } };
        // SAFETY: one valid event of the stated size.
        unsafe { SendInput(&[i], size_of::<INPUT>() as i32) };
    }

    #[test]
    #[ignore]
    fn the_windows_key_and_the_locked_mouse_come_here() {
        let mut el = EventLoop::builder().with_any_thread(true).build().unwrap();
        // As in the viewer. Without this the hook is never called.
        el.listen_device_events(DeviceEvents::Never);
        let mut seen = Seen(None, vec![]);
        let mut wait = |seen: &mut Seen, ms| {
            let t = Instant::now();
            while t.elapsed() < Duration::from_millis(ms) {
                el.pump_app_events(Some(Duration::from_millis(20)), seen);
            }
        };
        let (tx, keys) = mpsc::channel();
        grab_keys(move |k, down| {
            let _ = tx.send((k, down));
        });
        let (tx, steps) = mpsc::channel();
        watch_mouse(move |x, y| {
            let _ = tx.send((x, y));
        });
        wait(&mut seen, 500);
        let step = |dx, dy| {
            let i = INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, dwFlags: MOUSEEVENTF_MOVE, ..Default::default() } } };
            // SAFETY: one valid event of the stated size.
            unsafe { SendInput(&[i], size_of::<INPUT>() as i32) };
        };
        seen.0.as_ref().unwrap().focus_window();
        wait(&mut seen, 500);
        seen.1.clear();
        grabbing(Grab::Start);
        // Free, locked at one spot, and free again. The keyboard hook has to work while it is locked.
        step(5, 5);
        wait(&mut seen, 100);
        seen.0.as_ref().unwrap().set_cursor_grab(CursorGrabMode::Locked).unwrap();
        lock_mouse(true);
        wait(&mut seen, 200);
        let early: Vec<_> = steps.try_iter().collect();
        (0..200).for_each(|_| step(-7, 3));
        press(false);
        wait(&mut seen, 100);
        press(true);
        wait(&mut seen, 700);
        let got: Vec<_> = keys.try_iter().collect();
        let moved = steps.try_iter().fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        lock_mouse(false);
        seen.0.as_ref().unwrap().set_cursor_grab(CursorGrabMode::None).unwrap();
        wait(&mut seen, 200);
        step(9, 9);
        wait(&mut seen, 200);
        let late: Vec<_> = steps.try_iter().collect();
        println!("mouse: {early:?}, {moved:?}, {late:?}");
        println!("in front: {}, hook: {got:?}, window: {:?}", in_front(), seen.1);
        assert!(in_front() && got == [(125, true), (125, false)] && seen.1.is_empty());
        assert!(early.is_empty() && moved == (-1400, 600) && late.is_empty());
    }
}
