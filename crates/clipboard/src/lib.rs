//! Watches and sets the text on the desktop's clipboard.

#[cfg(target_os = "linux")]
pub mod wayland;
#[cfg(windows)]
pub mod windows;
#[cfg(target_os = "linux")]
pub mod x11;

use std::{sync::Arc, time::Duration};

/// Longer texts are not shared.
pub const MAX_TEXT: usize = 1 << 20;
/// How often to look for something to do. Nobody pastes faster than this.
const TICK: Duration = Duration::from_millis(50);

/// Texts to put on the clipboard. Watching ends when the sender is gone.
pub type Incoming = tokio::sync::mpsc::UnboundedReceiver<String>;
/// Called with each text someone else puts on the clipboard.
pub type Changed = Arc<dyn Fn(String) + Send + Sync>;

/// The newest text waiting to be set. `Err` once there will be no more.
fn newest(rx: &mut Incoming) -> Result<Option<String>, ()> {
    use tokio::sync::mpsc::error::TryRecvError;
    let mut text = None;
    loop {
        match rx.try_recv() {
            Ok(t) => text = Some(t),
            Err(TryRecvError::Empty) => return Ok(text),
            Err(TryRecvError::Disconnected) => return text.map(Some).ok_or(()),
        }
    }
}

/// A pipe from another program as a file whose reads and writes wait. GNOME hands out pipes that do not.
#[cfg(target_os = "linux")]
pub fn waiting_file(fd: std::os::fd::OwnedFd) -> std::fs::File {
    use std::os::fd::AsRawFd;
    // SAFETY: only changes a flag of a descriptor we own.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        if flags >= 0 {
            libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags & !libc::O_NONBLOCK);
        }
    }
    fd.into()
}

/// Reads a text to its end. `None` if it is empty, too long or not text.
#[cfg(target_os = "linux")]
pub fn read_text(from: impl std::io::Read) -> Option<String> {
    let mut buf = vec![];
    from.take(MAX_TEXT as u64 + 1).read_to_end(&mut buf).ok()?;
    clean(buf)
}

#[cfg(target_os = "linux")]
fn clean(mut buf: Vec<u8>) -> Option<String> {
    // Some programs count the C string's end as part of the text.
    while buf.last() == Some(&0) {
        buf.pop();
    }
    if buf.is_empty() || buf.len() > MAX_TEXT {
        return None;
    }
    String::from_utf8(buf).ok()
}

#[cfg(target_os = "linux")]
use std::io::Read as _;
