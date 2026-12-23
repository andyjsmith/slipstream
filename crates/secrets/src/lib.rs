//! Keeps passwords where the system keeps its own: the Credential Manager on Windows, the keychain on macOS, and on Linux
//! the Secret Service (GNOME Keyring, KeePassXC and others) or KWallet.
//!
//! These calls wait for the system, which may ask the person to unlock the store. They belong on a thread of their own,
//! and not on one that runs asynchronous tasks.

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "macos", path = "mac.rs")]
#[cfg_attr(not(any(windows, target_os = "macos")), path = "linux.rs")]
mod store;

use anyhow::Result;

/// The password kept for this account on this host.
pub fn get(address: &str, user: &str) -> Result<Option<String>> {
    store::get(address, user)
}

/// Keeps a password, in place of an older one.
pub fn set(address: &str, user: &str, password: &str) -> Result<()> {
    store::set(address, user, password)
}

/// Fine too if there is none.
pub fn forget(address: &str, user: &str) -> Result<()> {
    store::forget(address, user)
}

#[cfg(test)]
mod tests {
    /// Uses the real store of whoever runs this: `cargo test -p slip-secrets -- --ignored`
    #[test]
    #[ignore]
    fn a_password_comes_back_until_it_is_forgotten() {
        let (host, user) = ("slip-test.invalid/7", "ann@pam");
        super::forget(host, user).unwrap();
        assert_eq!(super::get(host, user).unwrap(), None);
        for p in ["first", "zwei \u{1f511} \"ü\" ", "x"] {
            super::set(host, user, p).unwrap();
            assert_eq!(super::get(host, user).unwrap().as_deref(), Some(p));
        }
        assert_eq!(super::get(host, "bob").unwrap(), None);
        assert_eq!(super::get("slip-test.invalid", user).unwrap(), None);
        super::forget(host, user).unwrap();
        super::forget(host, user).unwrap();
        assert_eq!(super::get(host, user).unwrap(), None);
    }
}
