//! One module per way of getting at a desktop: its picture, its input and its screen size.

#[cfg(any(windows, test))]
mod cursor_shape;
#[cfg(target_os = "linux")]
mod ei_input;
#[cfg(target_os = "linux")]
mod gnome;
#[cfg(target_os = "linux")]
mod kde;
#[cfg(windows)]
pub mod virtual_display;
#[cfg(windows)]
mod windows;
#[cfg(target_os = "linux")]
mod x11;

use crate::Sink;
use anyhow::Result;
use slip_proto::ClientMsg;
use std::any::Any;
use tokio::sync::mpsc::UnboundedReceiver;

/// What the viewer would like the screen to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

pub type Clipboard = Box<dyn FnOnce(slip_clipboard::Incoming, slip_clipboard::Changed) -> Result<()> + Send>;
type Job<T> = Box<dyn FnOnce(T) -> Result<()> + Send>;

/// An open desktop. The jobs block and get a thread each.
pub struct Desktop {
    pub name: &'static str,
    pub size: (u32, u32),
    pub capture: Job<Sink>,
    pub input: Job<UnboundedReceiver<ClientMsg>>,
    /// Passes text between the clipboard and the viewer.
    pub clipboard: Clipboard,
    /// Changes size and refresh rate. May take a moment.
    pub set_mode: Box<dyn FnMut(Mode) -> Result<()> + Send>,
    /// Whatever must stay alive for as long as the desktop is shared.
    pub keep: Box<dyn Any + Send>,
}

#[cfg(windows)]
pub async fn open(fps: u32) -> Result<Desktop> {
    windows::open(fps)
}

#[cfg(target_os = "linux")]
pub async fn open(fps: u32) -> Result<Desktop> {
    use anyhow::bail;
    let var = |n: &str| std::env::var(n).unwrap_or_default();
    let current = var("XDG_CURRENT_DESKTOP").to_uppercase();
    let is = |n: &str| current.split(':').any(|d| d == n);
    if !var("WAYLAND_DISPLAY").is_empty() || var("XDG_SESSION_TYPE") == "wayland" {
        if is("GNOME") {
            return gnome::open(fps).await;
        }
        if is("KDE") {
            return kde::open(fps).await;
        }
        bail!("sharing a Wayland desktop works with KDE and GNOME so far, not with '{current}'");
    }
    if !var("DISPLAY").is_empty() {
        return x11::open();
    }
    bail!("no desktop found: run this inside one, or start one with session.sh")
}

#[cfg(target_os = "linux")]
/// Runs the libei input loop, which is not thread-safe, on the calling thread.
fn run_ei(fd: std::os::fd::OwnedFd, mapping_id: Option<String>, rx: UnboundedReceiver<ClientMsg>) -> Result<()> {
    tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(ei_input::run(fd, mapping_id, rx))
}
