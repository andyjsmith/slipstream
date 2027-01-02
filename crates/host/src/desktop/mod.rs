//! One module per way of getting at a desktop: its picture, its input and its screen size.

#[cfg(target_os = "linux")]
pub mod agent;
#[cfg(any(windows, test))]
mod cursor_shape;
#[cfg(target_os = "linux")]
mod ei_input;
#[cfg(target_os = "linux")]
mod gnome;
#[cfg(target_os = "linux")]
mod gnome_input;
#[cfg(target_os = "linux")]
mod gnome_session;
#[cfg(target_os = "linux")]
mod kde;
#[cfg(target_os = "linux")]
mod kde_cast;
#[cfg(target_os = "linux")]
mod gl;
#[cfg(target_os = "linux")]
pub mod qemu;
#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(any(target_os = "linux", target_os = "macos", test))]
mod touch;
#[cfg(windows)]
mod inject_windows;
#[cfg(windows)]
mod touch_windows;
#[cfg(windows)]
pub mod virtual_display;
#[cfg(windows)]
pub mod windows;
#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
mod x11_scale;

use crate::Sinks;
use anyhow::Result;
pub use slip_proto::ScreenMode;
#[cfg(any(target_os = "linux", target_os = "macos", test))]
use slip_proto::scaled_places;
use slip_proto::ClientMsg;
use std::{any::Any, sync::{Arc, Mutex}};
use tokio::sync::mpsc::UnboundedReceiver;

pub type Clipboard = Box<dyn FnOnce(slip_clipboard::Incoming, slip_clipboard::Changed) -> Result<()> + Send>;
type Job<T> = Box<dyn FnOnce(T) -> Result<()> + Send>;

/// The fastest rate that virtual screens get.
#[allow(dead_code)]
pub const TOP_HZ: u32 = 480;

/// How often the viewer wants a picture.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rate {
    pub fps: u32,
    /// The desktop should draw no more than that, even if it feels slower.
    pub low_cpu: bool,
}

impl Rate {
    /// How often the desktop should draw. More than the viewer gets makes a slow stream feel faster.
    #[allow(dead_code)]
    pub fn hz(&self) -> u32 {
        self.fps.max(if self.low_cpu { 24 } else { 60 })
    }

    /// The rate for a virtual screen of a desktop that draws in fixed turns. A picture that is not done in time waits for the
    /// next turn, so with shorter turns, less time is lost.
    #[allow(dead_code)]
    pub fn turns(&self) -> u32 {
        match self.fps {
            fps if self.low_cpu || fps < 50 => fps,
            // Two pictures of a program often fell into one turn at 60 Hz, and none into the next: 52 of 60 were seen.
            // Twice as many turns would make programs draw more than most can without a graphics card.
            fps if fps < 120 => fps * 4 / 3,
            fps => (fps * 2).min(TOP_HZ),
        }
    }
}

/// An open desktop. The jobs block and get a thread each.
pub struct Desktop {
    pub name: std::borrow::Cow<'static, str>,
    pub screens: Vec<ScreenMode>,
    /// How many screens it can have.
    pub max_screens: usize,
    pub capture: Job<Sinks>,
    pub input: Job<UnboundedReceiver<ClientMsg>>,
    /// Passes text between the clipboard and the viewer.
    pub clipboard: Clipboard,
    /// The computer's real monitors as they are without a viewer, the main one first. None in virtual machines and in
    /// sessions that were started for viewers.
    pub own: Box<dyn FnMut() -> Vec<ScreenMode> + Send>,
    /// Changes the screens and their refresh rate. May take a moment.
    pub set_mode: Box<dyn FnMut(&[ScreenMode], Rate) -> Result<()> + Send>,
    /// The desktop has moved to screens of ours, and [`Desktop::set_mode`] turns the computer's own off.
    pub alone: bool,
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

/// The offered scale closest to the one the viewer wants, which is in percent, or 0 for the desktop's own choice.
#[cfg(any(target_os = "linux", test))]
fn nearest_scale(wanted: u32, offered: &[f64], own: f64) -> f64 {
    if wanted == 0 {
        return own;
    }
    let far = |s: &&f64| (**s - f64::from(wanted) / 100.0).abs();
    offered.iter().min_by(|a, b| far(a).total_cmp(&far(b))).copied().unwrap_or(1.0)
}

/// A single screen of this size.
pub fn one_screen(width: u32, height: u32) -> Vec<ScreenMode> {
    vec![ScreenMode { width, height, ..Default::default() }]
}

#[cfg(target_os = "linux")]
pub use x11::{seems_locked as x11_seems_locked, show_screen as show_x11_screen};

/// `borrowed`: the desktop is at the computer's own screen, where it must not be seen meanwhile.
#[cfg(target_os = "linux")]
pub async fn open(fps: u32, borrowed: Option<&str>) -> Result<Desktop> {
    use anyhow::bail;
    let session = borrowed.unwrap_or_default().to_owned();
    let borrowed = borrowed.is_some();
    // If it stays locked, the viewer sees the lock screen.
    let unlock = async move { let _ = tokio::task::spawn_blocking(move || crate::seat::unlock(&session)).await; };
    let var = |n: &str| std::env::var(n).unwrap_or_default();
    let current = var("XDG_CURRENT_DESKTOP").to_uppercase();
    let is = |n: &str| current.split(':').any(|d| d == n);
    // Set by session.sh: a Wayland desktop that is the only window of an X11 screen.
    if !var("SLIP_NESTED").is_empty() {
        return x11::open(x11::Kind::Nested);
    }
    if !var("WAYLAND_DISPLAY").is_empty() || var("XDG_SESSION_TYPE") == "wayland" {
        if is("GNOME") {
            // Set by session.sh, also for desktops that nobody logs in to at a computer.
            if !borrowed && !var("SLIP_IN_SESSION").is_empty() {
                if let Err(e) = gnome_session::serve().await {
                    eprintln!("no logging out in GNOME's menu: {e:#}");
                }
            }
            let dark = if borrowed { gnome::Dark::new().await.inspect_err(|e| eprintln!("the monitors stay on for a moment: {e:#}")).ok() } else { None };
            if borrowed {
                unlock.await;
            }
            return gnome::open(fps, borrowed, dark).await;
        }
        if is("KDE") {
            return if borrowed { kde::borrow(fps, unlock).await } else { kde::open(fps).await };
        }
        bail!("sharing an open Wayland desktop works with KDE and GNOME, not with '{current}'; session.sh can start one to share");
    }
    if !var("DISPLAY").is_empty() {
        if !borrowed {
            return x11::open(x11::Kind::Own);
        }
        let desktop = x11::open(x11::Kind::Borrowed);
        unlock.await;
        // Screen locks play with the colors, too.
        let _ = x11::hide_screen();
        return desktop;
    }
    bail!("no desktop found: run this inside one, or start one with session.sh")
}

/// How to find each screen when it comes to placing the pointer: by what the desktop calls it, or else by where it is.
#[cfg(target_os = "linux")]
type Mapping = Arc<Mutex<Vec<(Option<String>, (i32, i32))>>>;

#[cfg(target_os = "linux")]
/// Runs the libei input loop, which is not thread-safe, on the calling thread.
fn run_ei(fd: std::os::fd::OwnedFd, mapping: Mapping, rx: UnboundedReceiver<ClientMsg>) -> Result<()> {
    tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(ei_input::run(fd, mapping, rx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaled_screens_still_touch() {
        let s = |x, y, width, height| ScreenMode { x, y, width, height, scale: 0 };
        let row = [s(0, 0, 3840, 2160), s(3840, 540, 1920, 1080), s(-1920, 0, 1920, 1080)];
        assert_eq!(scaled_places(&row, &[2.0, 1.0, 1.0]), [(1920, 0), (3840, 270), (0, 0)]);
        assert_eq!(scaled_places(&row, &[1.0; 3]), [(1920, 0), (5760, 540), (0, 0)]);
        let above = [s(0, 0, 1920, 1080), s(320, -1440, 2560, 1440)];
        assert_eq!(scaled_places(&above, &[1.0, 1.0]), [(0, 1440), (320, 0)]);
        // A gap, and one that would come to lie on another.
        let odd = [s(0, 0, 1000, 1000), s(5000, 300, 800, 600), s(1000, 0, 800, 600)];
        assert_eq!(scaled_places(&odd, &[1.0; 3]), [(0, 0), (1800, 0), (1000, 0)]);
        assert!(scaled_places(&[], &[]).is_empty());
    }

    #[test]
    fn picks_a_scale() {
        let offered = [1.0, 1.25, 1.5, 2.0];
        assert_eq!((nearest_scale(130, &offered, 1.0), nearest_scale(300, &offered, 1.0)), (1.25, 2.0));
        assert_eq!((nearest_scale(0, &offered, 1.5), nearest_scale(150, &[], 2.0)), (1.5, 1.0));
    }
}
