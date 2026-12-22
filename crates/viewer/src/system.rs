//! The few things every system does in its own way.

#[cfg(windows)]
pub use windows_only::*;

#[cfg(not(windows))]
mod others {
    use std::sync::Arc;
    pub fn start() {}
    /// Nothing is grabbed here: the window system decides which keys it keeps.
    pub fn grab_keys(_: Arc<dyn Fn(u16, bool)>) {}
    pub fn grabbing(_: bool) {}
}
#[cfg(not(windows))]
pub use others::*;

#[cfg(windows)]
mod windows_only {
    use std::{cell::RefCell, sync::{atomic::{AtomicBool, Ordering::Relaxed}, Arc}};
    use windows::Win32::{
        Foundation::*,
        System::{Console::*, LibraryLoader::GetModuleHandleW, Threading::*},
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    };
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

    type OnKey = Arc<dyn Fn(u16, bool)>;
    thread_local!(static ON_KEY: RefCell<Option<OnKey>> = const { RefCell::new(None) });
    static GRAB: AtomicBool = AtomicBool::new(false);

    /// Whether keys that Windows keeps for itself (Windows key, Alt+Tab) go to the remote desktop now.
    pub fn grabbing(on: bool) {
        GRAB.store(on, Relaxed);
    }

    /// Call once, on the thread that handles the windows' messages.
    pub fn grab_keys(f: OnKey) {
        ON_KEY.set(Some(f));
        // SAFETY: the hook lives as long as the program, on a thread that handles messages.
        unsafe {
            let me = GetModuleHandleW(None).ok().map(Into::into);
            if let Err(e) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(system_keys), me, 0) {
                eprintln!("the Windows key stays here: {e}");
            }
        }
    }

    unsafe extern "system" fn system_keys(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 && GRAB.load(Relaxed) {
            let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
            let alt = k.flags.contains(LLKHF_ALTDOWN);
            let vk = VIRTUAL_KEY(k.vkCode as u16);
            let ctrl = GetAsyncKeyState(VK_CONTROL.0.into()) < 0;
            if matches!(vk, VK_LWIN | VK_RWIN) || (alt && matches!(vk, VK_TAB | VK_ESCAPE | VK_F4 | VK_SPACE)) || (vk == VK_ESCAPE && ctrl) {
                let pressed = !matches!(wp.0 as u32, WM_KEYUP | WM_SYSKEYUP);
                if let Some(code) = slip_proto::keys::evdev(k.scanCode as u8, k.flags.contains(LLKHF_EXTENDED)) {
                    ON_KEY.with_borrow(|f| f.iter().for_each(|f| f(code, pressed)));
                    return LRESULT(1);
                }
            }
        }
        CallNextHookEx(None, code, wp, lp)
    }
}
