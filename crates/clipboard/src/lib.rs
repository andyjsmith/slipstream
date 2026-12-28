//! Watches and sets what is on the desktop's clipboard: text, an image, or files.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(target_os = "linux")]
pub mod wayland;
#[cfg(windows)]
pub mod windows;
#[cfg(target_os = "linux")]
pub mod x11;

#[cfg(target_os = "linux")]
pub use linux::{data, kinds_for, understand, wanted, waiting_file};

use std::{
    path::PathBuf,
    sync::{atomic::{AtomicBool, Ordering::Relaxed}, Arc},
    time::Duration,
};

/// Longer texts are not shared.
pub const MAX_TEXT: usize = 1 << 20;
pub use slip_proto::MAX_IMAGE;
/// How often to look for something to do. Nobody pastes faster than this.
const TICK: Duration = Duration::from_millis(50);

/// What somebody copied.
#[derive(Clone, PartialEq, Eq)]
pub enum Copied {
    Text(String),
    /// As a PNG file.
    Image(Arc<[u8]>),
    Files(Vec<PathBuf>),
}

impl std::fmt::Debug for Copied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // What people copy does not belong in logs.
        match self {
            Self::Text(t) => write!(f, "Text({} bytes)", t.len()),
            Self::Image(i) => write!(f, "Image({} bytes)", i.len()),
            Self::Files(all) => write!(f, "Files({})", all.len()),
        }
    }
}

/// What to put on the clipboard. Watching ends when the sender is gone.
pub type Incoming = tokio::sync::mpsc::UnboundedReceiver<Copied>;
/// Called with each thing someone else puts on the clipboard.
pub type Changed = Arc<dyn Fn(Copied) + Send + Sync>;

/// When to read the clipboard. What is copied in between is read later, if it is still there.
#[derive(Clone)]
pub struct Look {
    pub now: Arc<AtomicBool>,
    /// Also read what was there from the beginning.
    pub old: bool,
}

impl Look {
    /// Always, but only what is copied from now on.
    pub fn always() -> Self {
        Self { now: Arc::new(AtomicBool::new(true)), old: false }
    }
    fn now(&self) -> bool {
        self.now.load(Relaxed)
    }
}

/// Runs on whichever clipboard this program sees. An error early on means that there is none.
pub fn run(incoming: Incoming, changed: Changed, look: Look) -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    {
        // GNOME keeps the clipboard from windows without the focus, but not from its X server.
        if std::env::var_os("WAYLAND_DISPLAY").is_some() && wayland::possible() {
            return wayland::run(incoming, changed, look);
        }
        x11::run(incoming, changed, look)
    }
    #[cfg(windows)]
    return windows::run(incoming, changed, look);
    #[cfg(target_os = "macos")]
    return mac::run(incoming, changed, look);
}

/// The newest thing waiting to be set. `Err` once there will be no more.
fn newest(rx: &mut Incoming) -> Result<Option<Copied>, ()> {
    use tokio::sync::mpsc::error::TryRecvError;
    let mut new = None;
    loop {
        match rx.try_recv() {
            Ok(t) => new = Some(t),
            Err(TryRecvError::Empty) => return Ok(new),
            Err(TryRecvError::Disconnected) => return new.map(Some).ok_or(()),
        }
    }
}
