//! Files between this desktop's user and the viewer.

use anyhow::{Context, Result};
use slip_net::{quinn::{Connection, RecvStream}, transfer::{self, Listing, Shelf}};
use slip_proto::{Files, MAX_COPIED};
use std::{path::PathBuf, sync::atomic::AtomicU64};

pub async fn send_copied(conn: &Connection, paths: Vec<PathBuf>) -> Result<()> {
    let l = Listing::look_up(paths, false, MAX_COPIED, user::enter).await?;
    transfer::send(conn, l, &AtomicU64::new(0), user::enter).await
}

pub async fn receive_copied(rx: &mut RecvStream, files: Files, shelf: Shelf) -> Result<Vec<PathBuf>> {
    transfer::receive(rx, files, move || shelf.place(&user::cache()?), &AtomicU64::new(0), user::enter).await
}

pub async fn receive_dropped(rx: &mut RecvStream, files: Files) -> Result<()> {
    #[cfg(target_os = "linux")]
    if let Some(a) = crate::desktop::agent::AGENT.get() {
        return a.receive(rx, files).await;
    }
    transfer::receive(rx, files, user::downloads, &AtomicU64::new(0), user::enter).await.map(drop)
}

#[cfg(not(windows))]
mod user {
    use super::*;
    pub use slip_net::transfer::{as_is as enter, cache_folder as cache};

    /// The folder has a name in the user's language, which a file tells.
    pub fn downloads() -> Result<PathBuf> {
        let home = PathBuf::from(std::env::var_os("HOME").filter(|h| !h.is_empty()).context("this user has no home folder")?);
        let config = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map_or(home.join(".config"), PathBuf::from);
        let named = std::fs::read_to_string(config.join("user-dirs.dirs")).ok().and_then(|t| super::named(&t, &home));
        Ok(named.unwrap_or(home.join("Downloads")))
    }
}

/// What the file says about downloads: `XDG_DOWNLOAD_DIR="$HOME/Downloads"`
#[cfg(not(windows))]
fn named(text: &str, home: &std::path::Path) -> Option<PathBuf> {
    let value = text.lines().find_map(|l| l.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?.trim().trim_matches('"').replace('\\', "");
    match value.strip_prefix("$HOME") {
        Some(rest) => Some(home.join(rest.trim_matches('/'))),
        None => Some(PathBuf::from(value)).filter(|p| p.is_absolute()),
    }
}

/// The host may run as the system's service. Files are none of its business, only of the user at the screen.
#[cfg(windows)]
pub mod user {
    use super::*;
    use anyhow::bail;
    use std::{any::Any, ffi::OsString, os::windows::ffi::OsStringExt};
    use windows::{
        core::{Owned, GUID},
        Win32::{
            Foundation::{ERROR_NO_TOKEN, ERROR_PRIVILEGE_NOT_HELD, HANDLE},
            Security::{ImpersonateLoggedOnUser, RevertToSelf, TOKEN_DUPLICATE, TOKEN_IMPERSONATE, TOKEN_QUERY},
            System::{Com::CoTaskMemFree, RemoteDesktop::{ProcessIdToSessionId, WTSQueryUserToken}, Threading::{GetCurrentProcessId, GetCurrentThread, OpenThreadToken}},
            UI::Shell::{FOLDERID_Downloads, FOLDERID_LocalAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT},
        },
    };

    /// The user of this session. `None` if the host has only that user's rights itself.
    pub fn token() -> Result<Option<Owned<HANDLE>>> {
        let (mut session, mut token) = (0, HANDLE::default());
        // SAFETY: plain questions to Windows. The token is closed when it is dropped.
        unsafe {
            ProcessIdToSessionId(GetCurrentProcessId(), &mut session)?;
            match WTSQueryUserToken(session, &mut token) {
                Ok(()) => Ok(Some(Owned::new(token))),
                Err(e) if e.code() == ERROR_PRIVILEGE_NOT_HELD.to_hresult() => Ok(None),
                Err(e) if e.code() == ERROR_NO_TOKEN.to_hresult() => bail!("nobody is logged in there"),
                Err(e) => Err(e).context("Windows does not say who is logged in"),
            }
        }
    }

    struct AsUser;
    impl Drop for AsUser {
        fn drop(&mut self) {
            // SAFETY: no preconditions. Going on with this thread would mix up whose rights it has.
            if unsafe { RevertToSelf() }.is_err() {
                std::process::abort();
            }
        }
    }

    pub fn enter() -> Result<Box<dyn Any>> {
        let Some(token) = token()? else { return Ok(Box::new(())) };
        // SAFETY: a valid token of a user.
        unsafe { ImpersonateLoggedOnUser(*token) }.context("cannot act for the user")?;
        Ok(Box::new(AsUser))
    }

    /// A folder of the user whose rights this thread has.
    fn folder(which: &GUID) -> Result<PathBuf> {
        let mut token = HANDLE::default();
        // SAFETY: plain questions to Windows. The token is closed, and the text is copied and freed.
        unsafe {
            let rights = TOKEN_QUERY | TOKEN_IMPERSONATE | TOKEN_DUPLICATE;
            let token = OpenThreadToken(GetCurrentThread(), rights, true, &mut token).is_ok().then(|| Owned::new(token));
            let p = SHGetKnownFolderPath(which, KF_FLAG_DEFAULT, token.as_ref().map(|t| **t)).context("the user has no such folder")?;
            let path = OsString::from_wide(p.as_wide()).into();
            CoTaskMemFree(Some(p.0.cast()));
            Ok(path)
        }
    }

    pub fn downloads() -> Result<PathBuf> {
        folder(&FOLDERID_Downloads)
    }
    pub fn cache() -> Result<PathBuf> {
        Ok(folder(&FOLDERID_LocalAppData)?.join("Slipstream").join("copied"))
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    #[test]
    fn downloads_have_a_name_in_every_language() {
        let named = |t: &str| super::named(t, "/home/ann".as_ref()).map(|p| p.display().to_string());
        assert_eq!(named("# x\nXDG_DOWNLOAD_DIR=\"$HOME/T\u{e9}l\"\n").unwrap(), "/home/ann/T\u{e9}l");
        assert_eq!(named("XDG_DOWNLOAD_DIR=\"/data/in\"").unwrap(), "/data/in");
        assert_eq!([named("XDG_DOWNLOAD_DIR=\"in\""), named("XDG_MUSIC_DIR=\"$HOME/M\"")], [None, None]);
    }
}
