//! Checks user names and passwords against the system's own accounts, so there is no second password to keep.

use std::{sync::Mutex, time::{Duration, Instant}};

#[cfg_attr(windows, path = "login/windows.rs")]
#[cfg_attr(target_os = "linux", path = "login/pam.rs")]
mod system;
#[cfg(target_os = "linux")]
pub use system::Login;

/// Only one attempt is looked at at a time, and wrong ones take a while. That leaves no room for guessing.
static TURN: Mutex<()> = Mutex::new(());
const WRONG: Duration = Duration::from_millis(1500);

/// A user and the domain or computer they belong to, who may only see their own desktop.
pub type Guest = (String, String);
#[cfg(windows)]
pub use system::may_stay;
#[cfg(windows)]
pub const TAKEN: &str = "Another user is logged in at this computer.";

/// Whether this account may use the desktop. The error is meant for the person who logs in. Blocks.
pub fn check(user: &str, password: &str) -> Result<Option<Guest>, String> {
    check_with(user, password, system::verify)
}

/// The same with another idea of who is right.
pub fn check_with<T>(user: &str, password: &str, verify: impl FnOnce(&str, &str) -> Result<T, String>) -> Result<T, String> {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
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
