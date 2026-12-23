//! The desktop that a user has open at the computer itself, and keeping it private while a viewer uses it.

use anyhow::{ensure, Context, Result};
use std::{
    collections::HashMap,
    fs::File,
    io::Read,
    os::{fd::AsRawFd, unix::fs::{MetadataExt, OpenOptionsExt}},
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

/// A desktop at the computer's own screen.
pub struct Local {
    /// The system's name for the session.
    pub id: String,
    /// What its programs find in their environment.
    pub env: HashMap<String, String>,
}

fn facts(id: &str) -> HashMap<String, String> {
    let out = Command::new("loginctl").args(["show-session", id]).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.into(), v.into())).collect()
}

/// Whether these facts describe a desktop of this user that is on the screen now. One that waits behind another
/// user's cannot draw.
fn is_shown(f: &HashMap<String, String>, uid: u32) -> bool {
    let is = |k: &str, v: &str| f.get(k).is_some_and(|x| x == v);
    is("User", &uid.to_string()) && is("Seat", "seat0") && is("Class", "user") && is("Active", "yes") && (is("Type", "wayland") || is("Type", "x11"))
}

/// Whether the host can share a desktop with this environment without having started it.
fn is_known(env: &HashMap<String, String>) -> bool {
    let has = |k: &str| env.get(k).is_some_and(|v| !v.is_empty());
    if env.get("XDG_SESSION_TYPE").is_some_and(|t| t == "x11") {
        return has("DISPLAY");
    }
    let desktop = env.get("XDG_CURRENT_DESKTOP").map(|d| d.to_uppercase()).unwrap_or_default();
    has("WAYLAND_DISPLAY") && desktop.split(':').any(|d| d == "GNOME" || d == "KDE")
}

/// The user's desktop at the computer, if there is one the host can share.
pub fn find(uid: u32) -> Option<Local> {
    let list = Command::new("loginctl").args(["list-sessions", "--no-legend"]).output().ok()?;
    let list = String::from_utf8_lossy(&list.stdout).into_owned();
    let all = list.lines().filter_map(|l| l.split_whitespace().next()).map(|id| (id, facts(id)));
    let (id, facts) = all.into_iter().find(|(_, f)| is_shown(f, uid))?;
    let mut pids: Vec<u32> = std::fs::read_dir("/proc").ok()?.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect();
    pids.sort_unstable();
    let all: Vec<_> = pids.iter().filter_map(|p| {
        let dir = PathBuf::from(format!("/proc/{p}"));
        let mine = std::fs::metadata(&dir).ok()?.uid() == uid;
        mine.then(|| std::fs::read(dir.join("environ")).ok()).flatten().map(|e| environment(&e))
    }).collect();
    let Some(mut env) = pick(all, id, facts.get("Type")?) else {
        eprintln!("the desktop that user {uid} has open at the computer is of a kind that cannot be shared");
        return None;
    };
    env.insert("XDG_SESSION_ID".into(), id.into());
    // An open connection that KWin gave to that one program.
    env.remove("WAYLAND_SOCKET");
    Some(Local { id: id.into(), env })
}

/// The environment of the oldest program that knows all of it and runs in this session.
fn pick(all: Vec<HashMap<String, String>>, id: &str, kind: &str) -> Option<HashMap<String, String>> {
    // Programs in a desktop that the host or its script started belong to that.
    let ours = |e: &HashMap<String, String>| e.contains_key("SLIP_DIR") || e.get("WAYLAND_DISPLAY").is_some_and(|w| w == "wayland-7");
    let mut fit: Vec<_> = all.into_iter().filter(|e| !ours(e) && e.get("XDG_SESSION_TYPE").is_some_and(|t| t == kind) && is_known(e)).collect();
    // GNOME 50 does not tell programs which session they are in. One that is told is the better choice.
    let names = |e: &HashMap<String, String>| e.get("XDG_SESSION_ID").map(|i| i == id);
    let best = fit.iter().position(|e| names(e) == Some(true)).or_else(|| fit.iter().position(|e| names(e).is_none()))?;
    Some(fit.swap_remove(best))
}

fn environment(raw: &[u8]) -> HashMap<String, String> {
    let entries = raw.split(|b| *b == 0).filter_map(|e| std::str::from_utf8(e).ok()?.split_once('='));
    entries.map(|(k, v)| (k.into(), v.into())).collect()
}

/// `None` if the session is gone.
fn is_locked(id: &str) -> Option<bool> {
    facts(id).get("LockedHint").map(|l| l == "yes")
}

fn tell(id: &str, lock: bool) {
    let _ = Command::new("loginctl").args([if lock { "lock-session" } else { "unlock-session" }, id]).status();
}

fn wait_for(time: Duration, done: impl Fn() -> bool) -> bool {
    let begun = Instant::now();
    loop {
        if done() {
            return true;
        }
        if begun.elapsed() > time {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn unlock(id: &str) {
    let said_so = is_locked(id) == Some(true);
    // Not every desktop says that it is locked. XFCE does not.
    tell(id, false);
    if said_so {
        wait_for(Duration::from_secs(4), || is_locked(id) != Some(true));
    } else {
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// Locks the desktop this runs in. `seems_locked` is another way to tell. Returns whether it is locked, or gone.
pub fn lock(id: &str, seems_locked: impl Fn() -> bool) -> bool {
    let done = || is_locked(id) != Some(false) || seems_locked();
    if done() {
        return true;
    }
    tell(id, true);
    if wait_for(Duration::from_secs(3), done) {
        return true;
    }
    // What the desktops themselves use, and last the login screen of LightDM.
    let ways: [&[&str]; 4] = [&["xflock4"], &["cinnamon-screensaver-command", "--lock"], &["mate-screensaver-command", "--lock"], &["dm-tool", "lock"]];
    ways.iter().any(|w| Command::new(w[0]).args(&w[1..]).status().is_ok_and(|s| s.success()) && wait_for(Duration::from_secs(2), done))
}

/// Whether the graphics card feeds any monitor right now.
pub fn screens_on() -> bool {
    let all = std::fs::read_dir("/sys/class/drm").into_iter().flatten().flatten();
    all.filter_map(|c| std::fs::read_to_string(c.path().join("enabled")).ok()).any(|e| e.trim() == "enabled")
}

/// Keyboards and mice of the computer, held so that nobody there can use the desktop meanwhile. Ctrl+Alt+Del is noticed.
#[derive(Default)]
pub struct Held {
    devices: HashMap<PathBuf, File>,
    keys: [bool; 3],
}

const READ: u64 = 2 << 30;
const WRITE: u64 = 1 << 30;

impl Held {
    /// Takes devices that are new, too.
    pub fn hold(&mut self) {
        let all = std::fs::read_dir("/dev/input").into_iter().flatten().flatten().map(|e| e.path());
        let all: Vec<_> = all.filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("event"))).collect();
        self.devices.retain(|p, _| all.contains(p));
        for path in all {
            if self.devices.contains_key(&path) {
                continue;
            }
            let Ok(f) = File::options().read(true).custom_flags(libc::O_NONBLOCK).open(&path) else { continue };
            let mut keys = [0u8; 96];
            // SAFETY: the kernel fills in at most the size that is part of the request; the other one takes a number.
            let grabbed = unsafe {
                let ask = READ | (keys.len() as u64) << 16 | u64::from(b'E') << 8 | (0x20 + 1);
                libc::ioctl(f.as_raw_fd(), ask as _, keys.as_mut_ptr()) >= 0
                    && is_for_hands(&keys)
                    && libc::ioctl(f.as_raw_fd(), (WRITE | 4 << 16 | u64::from(b'E') << 8 | 0x90) as _, 1 as libc::c_int) == 0
            };
            if grabbed {
                self.devices.insert(path, f);
            }
        }
    }

    /// Whether someone at the computer pressed Ctrl+Alt+Del since the last time.
    pub fn wanted_back(&mut self) -> bool {
        const EVENT: usize = size_of::<libc::input_event>();
        let mut back = false;
        let mut buf = [0u8; EVENT * 64];
        for f in self.devices.values_mut() {
            while let Ok(n @ 1..) = f.read(&mut buf) {
                // The kind, the code and the value come after the time.
                for e in buf[..n].chunks_exact(EVENT).map(|e| &e[EVENT - 8..]) {
                    let (kind, code) = (u16::from_ne_bytes([e[0], e[1]]), u16::from_ne_bytes([e[2], e[3]]));
                    back |= kind == 1 && press(&mut self.keys, code, e[4..8] != [0; 4]);
                }
            }
        }
        back
    }
}

/// Keyboards, mice and touchpads, but not the power button.
fn is_for_hands(keys: &[u8]) -> bool {
    let has = |code: usize| keys[code / 8] & 1 << (code % 8) != 0;
    const A: usize = 30;
    const LEFT: usize = 0x110;
    const TOUCH: usize = 0x14a;
    has(A) || has(LEFT) || has(TOUCH)
}

/// Follows Ctrl, Alt and Del. True once all are down.
fn press(keys: &mut [bool; 3], code: u16, down: bool) -> bool {
    let Some(i) = [[29, 97], [56, 100], [111, 83]].iter().position(|k| k.contains(&code)) else { return false };
    keys[i] = down;
    down && keys.iter().all(|k| *k)
}

/// Runs what `host` starts, with the desktop unlocked and out of reach for whoever is at the computer. Needs root's rights.
pub fn lend(id: &str, stop: &std::sync::atomic::AtomicBool, host: impl FnOnce() -> Result<std::process::Child>) -> Result<()> {
    let mut held = Held::default();
    held.hold();
    // If it stays locked, the viewer sees the lock screen.
    unlock(id);
    let mut child = host()?;
    let (mut told, mut looked) = (None::<Instant>, Instant::now());
    let status = loop {
        if let Some(s) = child.try_wait().context("wait for the host")? {
            break s;
        }
        let back = held.wanted_back();
        if told.is_none() && (back || stop.load(std::sync::atomic::Ordering::Relaxed)) {
            // It locks the desktop before it ends.
            // SAFETY: a child that was not waited for yet, so the number is still its own.
            unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
            told = Some(Instant::now());
        }
        if told.is_some_and(|t| t.elapsed() > Duration::from_secs(10)) {
            let _ = child.kill();
        }
        if looked.elapsed() > Duration::from_secs(2) {
            held.hold();
            looked = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    // Again, in case the host could not.
    tell(id, true);
    ensure!(status.success(), "the host ended with {status}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(text: &str) -> HashMap<String, String> {
        environment(text.replace(' ', "\0").as_bytes())
    }

    #[test]
    fn finds_only_desktops_at_the_computer() {
        let at = "User=1001 Seat=seat0 Class=user Active=yes Type=wayland";
        assert!(is_shown(&map(at), 1001) && is_shown(&map(&at.replace("wayland", "x11")), 1001));
        for (a, b) in [("1001", "1002"), ("seat0", ""), ("Class=user", "Class=greeter"), ("Active=yes", "Active=no"), ("wayland", "tty")] {
            assert!(!is_shown(&map(&at.replace(a, b)), 1001), "{b}");
        }
    }

    #[test]
    fn knows_what_it_can_share() {
        let on = |d: &str| is_known(&map(&format!("XDG_SESSION_TYPE=wayland WAYLAND_DISPLAY=wayland-0 XDG_CURRENT_DESKTOP={d}")));
        assert!(on("KDE") && on("ubuntu:GNOME") && !on("COSMIC") && !on("sway"));
        assert!(!is_known(&map("XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=KDE")));
        assert!(is_known(&map("XDG_SESSION_TYPE=x11 DISPLAY=:0 XDG_CURRENT_DESKTOP=XFCE")));
    }

    #[test]
    fn takes_the_environment_of_the_right_session() {
        let on = |more: &str| map(&format!("XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=GNOME {more}"));
        let from = |all: &[&str]| pick(all.iter().map(|m| on(m)).collect(), "3", "wayland").map(|e| e["WAYLAND_DISPLAY"].clone());
        assert_eq!(from(&["", "WAYLAND_DISPLAY=a", "WAYLAND_DISPLAY=b XDG_SESSION_ID=3"]).as_deref(), Some("b"));
        assert_eq!(from(&["WAYLAND_DISPLAY=c XDG_SESSION_ID=4", "WAYLAND_DISPLAY=wayland-7", "WAYLAND_DISPLAY=a"]).as_deref(), Some("a"));
        assert_eq!(from(&["WAYLAND_DISPLAY=c XDG_SESSION_ID=4", "WAYLAND_DISPLAY=d SLIP_DIR=/x"]), None);
    }

    #[test]
    fn three_keys_take_it_back() {
        let mut k = [false; 3];
        assert!(!press(&mut k, 29, true) && !press(&mut k, 30, true) && !press(&mut k, 111, true));
        assert!(press(&mut k, 100, true));
        assert!(!press(&mut k, 111, false) && !press(&mut k, 29, false) && !press(&mut k, 111, true));
    }

    #[test]
    fn leaves_the_power_button() {
        let with = |codes: &[usize]| {
            let mut k = [0u8; 96];
            codes.iter().for_each(|c| k[c / 8] |= 1 << (c % 8));
            is_for_hands(&k)
        };
        assert!(with(&[30, 31]) && with(&[0x110]) && !with(&[116]) && !with(&[]));
    }
}
