//! The Credential Manager. Windows encrypts these with the person's login.

use anyhow::{ensure, Context, Result};
use windows::{core::{HSTRING, PWSTR}, Win32::{Foundation::ERROR_NOT_FOUND, Security::Credentials::*}};

fn name(address: &str, user: &str) -> HSTRING {
    format!("Slipstream:{user}@{address}").into()
}

pub fn get(address: &str, user: &str) -> Result<Option<String>> {
    let mut found = std::ptr::null_mut();
    // SAFETY: the name outlives the call. What is found belongs to us until it is freed, and its text is as long as stated;
    // it need not be aligned for anything larger than bytes.
    unsafe {
        match CredReadW(&name(address, user), CRED_TYPE_GENERIC, None, &mut found) {
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => return Ok(None),
            r => r.context("Windows did not give the saved password")?,
        }
        let c = &*found;
        let bytes = if c.CredentialBlob.is_null() { &[] } else { std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize) };
        let text: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        CredFree(found.cast());
        Ok(Some(String::from_utf16_lossy(&text)))
    }
}

pub fn set(address: &str, user: &str, password: &str) -> Result<()> {
    let mut blob: Vec<u8> = password.encode_utf16().flat_map(u16::to_le_bytes).collect();
    ensure!(blob.len() <= CRED_MAX_CREDENTIAL_BLOB_SIZE as usize, "the password is too long for Windows to save");
    let (target, account) = (name(address, user), HSTRING::from(user));
    let c = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target.as_ptr().cast_mut()),
        UserName: PWSTR(account.as_ptr().cast_mut()),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        // Not carried to the person's other computers.
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    // SAFETY: all of it outlives the call, which only reads.
    unsafe { CredWriteW(&c, 0) }.context("Windows did not save the password")
}

pub fn forget(address: &str, user: &str) -> Result<()> {
    // SAFETY: the name outlives the call.
    match unsafe { CredDeleteW(&name(address, user), CRED_TYPE_GENERIC, None) } {
        Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(()),
        r => r.context("Windows did not remove the saved password"),
    }
}
