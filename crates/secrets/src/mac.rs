//! The login keychain.

use anyhow::{Context, Result};
use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

/// errSecItemNotFound
const NONE: i32 = -25300;

fn service(address: &str) -> String {
    format!("Slipstream: {address}")
}

pub fn get(address: &str, user: &str) -> Result<Option<String>> {
    match get_generic_password(&service(address), user) {
        Ok(p) => Ok(Some(String::from_utf8(p).context("the saved password is not text")?)),
        Err(e) if e.code() == NONE => Ok(None),
        Err(e) => Err(e).context("the keychain did not give the saved password"),
    }
}

pub fn set(address: &str, user: &str, password: &str) -> Result<()> {
    set_generic_password(&service(address), user, password.as_bytes()).context("the keychain did not save the password")
}

pub fn forget(address: &str, user: &str) -> Result<()> {
    match delete_generic_password(&service(address), user) {
        Err(e) if e.code() != NONE => Err(e).context("the keychain did not remove the saved password"),
        _ => Ok(()),
    }
}
