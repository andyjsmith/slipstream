//! Accounts on macOS, through its directory of users.

use super::Guest;
use std::ffi::{c_char, c_int, CString};

extern "C" {
    fn slip_mac_password(user: *const c_char, password: *const c_char) -> c_int;
}

/// Only the user whose desktop this is may come in, as the host runs with their rights.
pub fn verify(user: &str, password: &str) -> Result<Option<Guest>, String> {
    let wrong = || "Wrong user name or password.".to_string();
    let (Ok(name), Ok(password)) = (CString::new(user), CString::new(password)) else { return Err(wrong()) };
    // SAFETY: both are valid texts that outlive the call.
    if unsafe { slip_mac_password(name.as_ptr(), password.as_ptr()) } == 0 {
        return Err(wrong());
    }
    // SAFETY: the entry is read before the next call, and logins are checked one after the other.
    let (uid, own) = unsafe {
        let entry = libc::getpwnam(name.as_ptr());
        if entry.is_null() {
            return Err(wrong());
        }
        ((*entry).pw_uid, libc::getuid())
    };
    if uid == own { Ok(None) } else { Err("Another user is logged in at this computer.".into()) }
}
