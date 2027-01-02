//! The desktop of macOS as it is on the computer's own display.

use super::{touch::Fingers, Desktop, ScreenMode};
use crate::{native::{self, displays, Display}, Sinks};
use anyhow::{ensure, Context, Result};
use slip_proto::{ClientMsg, MouseButton};
use std::{
    collections::BTreeSet,
    ffi::c_int,
    sync::{atomic::{AtomicBool, AtomicU32, Ordering::Relaxed}, Arc},
    time::{Duration, Instant},
};
use tokio::sync::mpsc::UnboundedReceiver;

extern "C" {
    fn slip_mac_missing() -> c_int;
    fn slip_mac_stay_awake(on: c_int);
    fn slip_mac_set_mode(id: u32, width: c_int, height: c_int) -> c_int;
    fn slip_mac_undo_modes();
    fn slip_mac_mouse(what: c_int, button: c_int, x: f64, y: f64, dx: c_int, dy: c_int, clicks: c_int, flags: u64);
    fn slip_mac_wheel(dx: c_int, dy: c_int, flags: u64);
    fn slip_mac_key(code: u16, down: c_int, repeats: c_int, flags: u64);
    fn slip_mac_caps_lock();
    fn slip_mac_pointer(x: *mut f64, y: *mut f64);
    fn slip_mac_double_click_seconds() -> f64;
}

/// Lets the display sleep again when the host ends. macOS brings back its size by itself then.
struct Awake;
impl Drop for Awake {
    fn drop(&mut self) {
        stay_awake(false);
    }
}

fn stay_awake(on: bool) {
    // SAFETY: only used by the thread that opens the desktop, and then by the one that changes its size.
    unsafe { slip_mac_stay_awake(on.into()) }
}

fn mode(d: &Display) -> ScreenMode {
    ScreenMode { width: d.width as u32, height: d.height as u32, ..Default::default() }
}

fn main_display() -> Result<Display> {
    displays().first().copied().context("no display found: run this as the user who is logged in at the computer")
}

pub fn open() -> Result<Desktop> {
    // SAFETY: no preconditions.
    let missing = unsafe { slip_mac_missing() };
    let settings = "System Settings > Privacy & Security";
    ensure!(missing & 1 == 0, "macOS does not let this program record the screen. Allow it under {settings} > Screen & System Audio Recording, then start it again");
    if missing & 2 != 0 {
        eprintln!("viewers cannot use the mouse and keyboard until macOS allows it under {settings} > Accessibility");
    }
    // A display that sleeps is not there.
    stay_awake(true);
    let start = Instant::now();
    while displays().is_empty() && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(100));
    }
    let own = mode(&main_display()?);
    let fps = Arc::new(AtomicU32::new(60));
    let changed = Arc::new(AtomicBool::new(false));
    let rate = fps.clone();
    Ok(Desktop {
        alone: false,
        name: "macOS".into(),
        max_screens: 1,
        screens: vec![own],
        capture: Box::new(move |sinks| capture(&sinks, &rate)),
        input: Box::new(input),
        clipboard: Box::new(|incoming, copied| slip_clipboard::run(incoming, copied, slip_clipboard::Look::always())),
        own: Box::new(move || vec![own]),
        set_mode: Box::new(move |want, r| {
            let Some(want) = want.first() else {
                if changed.swap(false, Relaxed) {
                    // SAFETY: no preconditions.
                    unsafe { slip_mac_undo_modes() };
                }
                stay_awake(false);
                return Ok(());
            };
            fps.store(r.fps, Relaxed);
            stay_awake(true);
            let now = main_display()?;
            if (now.width as u32, now.height as u32) != (want.width, want.height) {
                changed.store(true, Relaxed);
                // SAFETY: a display that is there.
                let r = unsafe { slip_mac_set_mode(now.id, want.width as c_int, want.height as c_int) };
                ensure!(r == 0, "macOS refused (code {r})");
            }
            Ok(())
        }),
        keep: Box::new(Awake),
    })
}

fn capture(sinks: &Sinks, fps: &AtomicU32) -> Result<()> {
    let mut sink = sinks.on(0);
    let mut complained = false;
    loop {
        let limit = fps.load(Relaxed);
        let r = main_display().and_then(|d| {
            native::capture(&d, limit, &mut sink, &|| {
                fps.load(Relaxed) == limit && displays().first().is_some_and(|now| *now == d)
            })
        });
        match r {
            Ok(()) => complained = false,
            Err(e) => {
                // It also ends when the display sleeps or changes.
                if !std::mem::replace(&mut complained, true) {
                    eprintln!("the screen is not available now: {e:#}");
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
}

const LEFT: c_int = 0;
const MOVE: c_int = 0;
const PRESS: c_int = 1;
const RELEASE: c_int = 2;

/// What macOS wants to know about keys that change others. The low bits tell left from right.
fn flag(code: u16) -> u64 {
    match code {
        42 => 0x2_0002,
        54 => 0x2_0004,
        29 => 0x4_0001,
        97 => 0x4_2000,
        56 => 0x8_0020,
        100 => 0x8_0040,
        125 => 0x10_0008,
        126 => 0x10_0010,
        _ => 0,
    }
}

/// Keys that macOS marks as being on the keypad, or with a function of their own.
fn kind(key: u16) -> u64 {
    const PAD: u64 = 0x20_0000;
    const FUNCTION: u64 = 0x80_0000;
    match key {
        0x7b..=0x7e => PAD | FUNCTION,
        0x41 | 0x43 | 0x45 | 0x47 | 0x4b | 0x4c | 0x4e | 0x51..=0x59 | 0x5b | 0x5c => PAD,
        0x60..=0x65 | 0x67 | 0x69 | 0x6a | 0x6b | 0x6d | 0x6f | 0x71..=0x7a | 0x40 | 0x4f | 0x50 | 0x5a => FUNCTION,
        _ => 0,
    }
}

struct Input {
    keys: BTreeSet<u16>,
    buttons: BTreeSet<c_int>,
    at: (f64, f64),
    /// The last press: which button, when, where, and how many there were in a row.
    last: Option<(c_int, Instant, (f64, f64))>,
    clicks: c_int,
    wheel: (i32, i32),
}

impl Input {
    fn flags(&self) -> u64 {
        self.keys.iter().fold(0x100, |all, k| all | flag(*k))
    }

    fn go(&mut self, to: (f64, f64), by: (i32, i32)) {
        self.at = to;
        let button = self.buttons.first().copied().unwrap_or(-1);
        // SAFETY: plain values, here and below.
        unsafe { slip_mac_mouse(MOVE, button, to.0, to.1, by.0, by.1, 0, self.flags()) }
    }

    fn button(&mut self, n: c_int, down: bool) {
        if if down { !self.buttons.insert(n) } else { !self.buttons.remove(&n) } {
            return;
        }
        if down {
            let near = |p: (f64, f64)| (p.0 - self.at.0).abs() < 5.0 && (p.1 - self.at.1).abs() < 5.0;
            let limit = unsafe { slip_mac_double_click_seconds() };
            let again = self.last.is_some_and(|(b, t, p)| b == n && near(p) && t.elapsed().as_secs_f64() < limit);
            self.clicks = if again { self.clicks + 1 } else { 1 };
            self.last = Some((n, Instant::now(), self.at));
        }
        unsafe { slip_mac_mouse(if down { PRESS } else { RELEASE }, n, self.at.0, self.at.1, 0, 0, self.clicks, self.flags()) }
    }

    fn key(&mut self, code: u16, down: bool) {
        if code == 58 {
            // This one is a state, not a key.
            if down && self.keys.insert(code) {
                unsafe { slip_mac_caps_lock() };
            } else if !down {
                self.keys.remove(&code);
            }
            return;
        }
        let Some(key) = mac_key(code) else { return };
        let new = if down { self.keys.insert(code) } else { self.keys.remove(&code) };
        let modifier = flag(code) != 0;
        if new || (down && !modifier) {
            unsafe { slip_mac_key(key, down.into(), (!new).into(), self.flags() | kind(key)) };
        }
    }

    fn take(&mut self, msg: ClientMsg) -> Result<()> {
        match msg {
            ClientMsg::MouseMove { x, y, .. } => {
                let d = main_display()?;
                let place = |v: u16, len: f64| f64::from(v) / 65535.0 * (len - 1.0);
                let to = (d.x + place(x, d.w), d.y + place(y, d.h));
                let by = ((to.0 - self.at.0).round() as i32, (to.1 - self.at.1).round() as i32);
                self.go(to, by);
            }
            ClientMsg::MouseMotion { dx, dy } => {
                let d = main_display()?;
                let (mut x, mut y) = (0.0, 0.0);
                unsafe { slip_mac_pointer(&mut x, &mut y) };
                let to = ((x + f64::from(dx)).clamp(d.x, d.x + d.w - 1.0), (y + f64::from(dy)).clamp(d.y, d.y + d.h - 1.0));
                self.go(to, (dx, dy));
            }
            ClientMsg::MouseButton { button, pressed } => self.button(match button {
                MouseButton::Left => LEFT,
                MouseButton::Right => 1,
                MouseButton::Middle => 2,
                MouseButton::Back => 3,
                MouseButton::Forward => 4,
            }, pressed),
            ClientMsg::Wheel { dx, dy } => {
                // A notch is about three lines, or 40 points. macOS counts up and left as positive.
                self.wheel = (self.wheel.0 - dx, self.wheel.1 - dy);
                let (x, y) = (self.wheel.0 / 3, self.wheel.1 / 3);
                self.wheel = (self.wheel.0 % 3, self.wheel.1 % 3);
                if (x, y) != (0, 0) {
                    unsafe { slip_mac_wheel(x, y, self.flags()) };
                }
            }
            ClientMsg::Key { code, pressed } => self.key(code, pressed),
            ClientMsg::ReleaseAll => {
                self.keys.clone().into_iter().for_each(|k| self.key(k, false));
                self.buttons.clone().into_iter().for_each(|b| self.button(b, false));
            }
            _ => {}
        }
        Ok(())
    }
}

fn input(mut rx: UnboundedReceiver<ClientMsg>) -> Result<()> {
    let mut i = Input { keys: BTreeSet::new(), buttons: BTreeSet::new(), at: (0.0, 0.0), last: None, clicks: 0, wheel: (0, 0) };
    let mut fingers = Fingers::default();
    while let Some(msg) = rx.blocking_recv() {
        for m in fingers.as_mouse(msg) {
            // Without a display, there is no place to point at.
            let _ = i.take(m);
        }
    }
    let _ = i.take(ClientMsg::ReleaseAll);
    Ok(())
}

/// What macOS calls the key at the place of this one of Linux.
fn mac_key(code: u16) -> Option<u16> {
    Some(match code {
        1 => 0x35,
        // The digits, minus, and equals
        2..=13 => [0x12, 0x13, 0x14, 0x15, 0x17, 0x16, 0x1a, 0x1c, 0x19, 0x1d, 0x1b, 0x18][usize::from(code - 2)],
        14 => 0x33,
        15 => 0x30,
        // Q to the right bracket
        16..=27 => [0x0c, 0x0d, 0x0e, 0x0f, 0x11, 0x10, 0x20, 0x22, 0x1f, 0x23, 0x21, 0x1e][usize::from(code - 16)],
        28 => 0x24,
        29 => 0x3b,
        // A to the apostrophe
        30..=40 => [0x00, 0x01, 0x02, 0x03, 0x05, 0x04, 0x26, 0x28, 0x25, 0x29, 0x27][usize::from(code - 30)],
        41 => 0x32,
        42 => 0x38,
        43 => 0x2a,
        // Z to the slash
        44..=53 => [0x06, 0x07, 0x08, 0x09, 0x0b, 0x2d, 0x2e, 0x2b, 0x2f, 0x2c][usize::from(code - 44)],
        54 => 0x3c,
        55 => 0x43,
        56 => 0x3a,
        57 => 0x31,
        // F1 to F10
        59..=68 => [0x7a, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6d][usize::from(code - 59)],
        // Num Lock is where Clear is.
        69 => 0x47,
        // The keypad, from 7 to the decimal point
        71..=83 => [0x59, 0x5b, 0x5c, 0x4e, 0x56, 0x57, 0x58, 0x45, 0x53, 0x54, 0x55, 0x52, 0x41][usize::from(code - 71)],
        // The key beside the left Shift on European keyboards
        86 => 0x0a,
        87 => 0x67,
        88 => 0x6f,
        89 => 0x5e,
        90 | 93 | 122 => 0x68,
        123 => 0x66,
        96 => 0x4c,
        97 => 0x3e,
        98 => 0x4b,
        100 => 0x3d,
        102 => 0x73,
        103 => 0x7e,
        104 => 0x74,
        105 => 0x7b,
        106 => 0x7c,
        107 => 0x77,
        108 => 0x7d,
        109 => 0x79,
        // Insert is where Help is.
        110 => 0x72,
        111 => 0x75,
        113 => 0x4a,
        114 => 0x49,
        115 => 0x48,
        117 => 0x51,
        124 => 0x5d,
        125 => 0x37,
        126 => 0x36,
        127 => 0x6e,
        // F13 to F20
        183..=190 => [0x69, 0x6b, 0x71, 0x6a, 0x40, 0x4f, 0x50, 0x5a][usize::from(code - 183)],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_two_keys_are_the_same() {
        let all: Vec<_> = (0..256).filter(|c| ![93, 122].contains(c)).filter_map(mac_key).collect();
        assert_eq!(all.len(), all.iter().collect::<BTreeSet<_>>().len());
        assert_eq!((mac_key(30), mac_key(44), mac_key(28)), (Some(0), Some(6), Some(0x24)));
    }
}
