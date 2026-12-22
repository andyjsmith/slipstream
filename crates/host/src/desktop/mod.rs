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

use crate::Sinks;
use anyhow::Result;
pub use slip_proto::ScreenMode;
use slip_proto::ClientMsg;
use std::{any::Any, sync::{Arc, Mutex}};
use tokio::sync::mpsc::UnboundedReceiver;

pub type Clipboard = Box<dyn FnOnce(slip_clipboard::Incoming, slip_clipboard::Changed) -> Result<()> + Send>;
type Job<T> = Box<dyn FnOnce(T) -> Result<()> + Send>;

/// An open desktop. The jobs block and get a thread each.
pub struct Desktop {
    pub name: &'static str,
    pub screens: Vec<ScreenMode>,
    /// How many screens it can have.
    pub max_screens: usize,
    pub capture: Job<Sinks>,
    pub input: Job<UnboundedReceiver<ClientMsg>>,
    /// Passes text between the clipboard and the viewer.
    pub clipboard: Clipboard,
    /// Changes the screens and their refresh rate. May take a moment.
    pub set_mode: Box<dyn FnMut(&[ScreenMode], u32) -> Result<()> + Send>,
    /// Whatever must stay alive for as long as the desktop is shared.
    pub keep: Box<dyn Any + Send>,
}

/// The screens as they are now, for the parts that place the pointer or cut the picture into screens.
#[derive(Clone, Default)]
pub struct Arrangement(Arc<Mutex<Vec<ScreenMode>>>);

impl Arrangement {
    pub fn new(screens: Vec<ScreenMode>) -> Self {
        Self(Arc::new(Mutex::new(screens)))
    }
    pub fn set(&self, screens: Vec<ScreenMode>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = screens;
    }
    pub fn get(&self, i: usize) -> Option<ScreenMode> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).get(i).copied()
    }
    /// Turns a place on one screen, 0..=65535 on each axis, into the middle of a pixel of the whole desktop.
    pub fn pixel(&self, screen: u8, x: u16, y: u16) -> Option<(i32, i32)> {
        let s = self.get(screen.into()).or_else(|| self.get(0))?;
        let at = |v: u16, len: u32| (u64::from(v) * u64::from(len.saturating_sub(1)) / 65535) as i32;
        Some((s.x + at(x, s.width), s.y + at(y, s.height)))
    }
}

/// A single screen of this size.
pub fn one_screen(width: u32, height: u32) -> Vec<ScreenMode> {
    vec![ScreenMode { width, height, ..Default::default() }]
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
