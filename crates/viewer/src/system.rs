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
}
#[cfg(not(windows))]
pub use others::*;

#[cfg(windows)]
mod windows_only {
    use std::{cell::RefCell, sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed}};
    use windows::Win32::{
        Foundation::*,
        System::{Console::*, LibraryLoader::GetModuleHandleW, Threading::*},
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    };
    use super::{Grab, Taken};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    pub fn handle(w: &winit::window::Window) -> Option<HWND> {
        match w.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
            _ => None,
        }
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
    fn the_windows_key_comes_here_only() {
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
        wait(&mut seen, 500);
        seen.0.as_ref().unwrap().focus_window();
        wait(&mut seen, 500);
        seen.1.clear();
        grabbing(Grab::Start);
        press(false);
        wait(&mut seen, 100);
        press(true);
        wait(&mut seen, 700);
        let got: Vec<_> = keys.try_iter().collect();
        println!("in front: {}, hook: {got:?}, window: {:?}", in_front(), seen.1);
        assert!(in_front() && got == [(125, true), (125, false)] && seen.1.is_empty());
    }
}
