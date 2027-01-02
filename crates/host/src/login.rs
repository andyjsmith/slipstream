//! Checks user names and passwords against the system's own accounts, so there is no second password to keep.

use std::{
    collections::BTreeMap,
    net::IpAddr,
    sync::{Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};

#[cfg_attr(windows, path = "login/windows.rs")]
#[cfg_attr(target_os = "linux", path = "login/pam.rs")]
#[cfg_attr(target_os = "macos", path = "login/mac.rs")]
mod system;
#[cfg(target_os = "linux")]
pub use system::Login;

/// How long an address has to wait after a wrong password. That leaves no room for guessing.
const WRONG: Duration = Duration::from_millis(1500);
/// How many attempts of one address may wait for their turn.
const LINE: usize = 16;

/// A user and the domain or computer they belong to, who may only see their own desktop.
pub type Guest = (String, String);
#[cfg(windows)]
pub use system::may_stay;
#[cfg(windows)]
pub const TAKEN: &str = "Another user is logged in at this computer.";

/// Whether this account may use the desktop. The error is meant for the person who logs in. Blocks.
pub fn check(from: IpAddr, user: &str, password: &str) -> Result<Option<Guest>, String> {
    check_with(from, user, password, system::verify)
}

/// The same with another idea of who is right.
pub fn check_with<T>(from: IpAddr, user: &str, password: &str, verify: impl FnOnce(&str, &str) -> Result<T, String>) -> Result<T, String> {
    let _turn = Turn::wait(from)?;
    let start = Instant::now();
    // An empty password would let anyone in who knows the name of an account that was never given one.
    let r = if user.is_empty() || password.is_empty() || user.len() + password.len() > 1000 || (user.to_string() + password).contains('\0') {
        Err("Wrong user name or password.".to_string())
    } else {
        verify(user, password)
    };
    if r.is_err() {
        std::thread::sleep(WRONG.saturating_sub(start.elapsed()));
    }
    r
}

/// Lets every address try one password at a time, without making it wait for the others.
struct Turn(IpAddr);

/// How many of each address are waiting or being checked, and whether one of them is.
static LINES: Mutex<BTreeMap<IpAddr, (usize, bool)>> = Mutex::new(BTreeMap::new());
static MOVED: Condvar = Condvar::new();

fn lines() -> MutexGuard<'static, BTreeMap<IpAddr, (usize, bool)>> {
    LINES.lock().unwrap_or_else(|e| e.into_inner())
}

impl Turn {
    fn wait(from: IpAddr) -> Result<Self, String> {
        let from = from.to_canonical();
        let mut all = lines();
        let line = all.entry(from).or_default();
        if line.0 >= LINE {
            return Err("Too many login attempts at once. Try again in a moment.".into());
        }
        line.0 += 1;
        while all.get(&from).is_some_and(|l| l.1) {
            all = MOVED.wait(all).unwrap_or_else(|e| e.into_inner());
        }
        all.entry(from).or_default().1 = true;
        Ok(Self(from))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut all = lines();
        if let Some(line) = all.get_mut(&self.0) {
            *line = (line.0 - 1, false);
            if line.0 == 0 {
                all.remove(&self.0);
            }
        }
        MOVED.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attempt(from: &str, right: bool) -> (Result<(), String>, Duration) {
        let start = Instant::now();
        let r = check_with(from.parse().unwrap(), "ann", "secret", |_, _| if right { Ok(()) } else { Err("no".into()) });
        (r, start.elapsed())
    }

    #[test]
    fn guessing_holds_up_only_the_one_who_guesses() {
        std::thread::scope(|s| {
            let flood: Vec<_> = (0..40).map(|_| s.spawn(|| attempt("192.0.2.1", false))).collect();
            std::thread::sleep(Duration::from_millis(200));
            for from in ["192.0.2.2", "::ffff:192.0.2.3", "2001:db8::1"] {
                let (r, took) = attempt(from, true);
                assert!(r.is_ok() && took < Duration::from_millis(500), "{from}: {r:?} after {took:?}");
            }
            let refused = flood.into_iter().map(|f| f.join().unwrap()).filter(|(r, _)| r.as_ref().is_err_and(|e| e.starts_with("Too many"))).count();
            assert_eq!(refused, 40 - LINE);
        });
    }

    #[test]
    fn one_address_tries_one_password_at_a_time() {
        let start = Instant::now();
        std::thread::scope(|s| {
            s.spawn(|| attempt("192.0.2.9", false));
            s.spawn(|| attempt("::ffff:192.0.2.9", false));
        });
        assert!(start.elapsed() >= WRONG * 2);
    }
}
