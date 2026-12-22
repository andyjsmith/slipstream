//! One module per way of getting at a desktop: its picture, its input and its screen size.

#[cfg(any(windows, test))]
mod cursor_shape;
#[cfg(target_os = "linux")]
mod ei_input;
#[cfg(target_os = "linux")]
mod gnome;
#[cfg(target_os = "linux")]
mod kde;
#[cfg(target_os = "linux")]
mod kde_cast;
#[cfg(target_os = "linux")]
pub mod qemu;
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
    pub name: std::borrow::Cow<'static, str>,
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

/// Where these screens go on a desktop that counts in scaled pixels, given each one's real scale. Screens that touch
/// keep touching, and none overlap.
#[cfg(any(target_os = "linux", test))]
fn scaled_places(screens: &[ScreenMode], scales: &[f64]) -> Vec<(i32, i32)> {
    let size = |i: usize| {
        let by = |n: u32| (f64::from(n) / scales[i]).round() as i32;
        (by(screens[i].width), by(screens[i].height))
    };
    let mut places: Vec<Option<(i32, i32)>> = vec![None; screens.len()];
    let fits = |places: &[Option<(i32, i32)>], i: usize, (x, y): (i32, i32)| {
        let (w, h) = size(i);
        places.iter().enumerate().all(|(j, p)| {
            let (Some((px, py)), (pw, ph)) = (*p, size(j)) else { return true };
            x >= px + pw || px >= x + w || y >= py + ph || py >= y + h
        })
    };
    // Beside a screen it touches in the viewer's arrangement, moved along the edge as far as that screen is scaled.
    let beside = |i: usize, j: usize, (px, py): (i32, i32)| {
        let (a, b, (w, h), (pw, ph)) = (screens[i], screens[j], size(i), size(j));
        let along = |a: i32, b: i32, len: i32, other: i32| {
            (f64::from(a - b) / scales[j]).round().clamp(f64::from(1 - len), f64::from(other - 1)) as i32
        };
        let overlap = |a: i32, al: u32, b: i32, bl: u32| a < b + bl as i32 && b < a + al as i32;
        if overlap(a.y, a.height, b.y, b.height) {
            let y = py + along(a.y, b.y, h, ph);
            if a.x == b.x + b.width as i32 {
                return Some((px + pw, y));
            }
            if a.x + a.width as i32 == b.x {
                return Some((px - w, y));
            }
        }
        if overlap(a.x, a.width, b.x, b.width) {
            let x = px + along(a.x, b.x, w, pw);
            if a.y == b.y + b.height as i32 {
                return Some((x, py + ph));
            }
            if a.y + a.height as i32 == b.y {
                return Some((x, py - h));
            }
        }
        None
    };
    if let Some(first) = places.first_mut() {
        *first = Some((0, 0));
    }
    while let Some(free) = places.iter().position(|p| p.is_none()) {
        let found = (0..screens.len()).filter(|i| places[*i].is_none()).find_map(|i| {
            (0..screens.len()).find_map(|j| beside(i, j, places[j]?).filter(|p| fits(&places, i, *p)).map(|p| (i, p)))
        });
        let (i, place) = found.unwrap_or_else(|| {
            // Touches none, so it goes to the far right.
            let last = (0..screens.len()).filter_map(|j| places[j].map(|p| (p.0 + size(j).0, p.1))).max();
            (free, last.unwrap_or((0, 0)))
        });
        places[i] = Some(place);
    }
    let places: Vec<_> = places.into_iter().flatten().collect();
    let (left, top) = (places.iter().map(|p| p.0).min().unwrap_or(0), places.iter().map(|p| p.1).min().unwrap_or(0));
    places.into_iter().map(|(x, y)| (x - left, y - top)).collect()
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
    // Set by session.sh: a Wayland desktop that is the only window of an X11 screen.
    if !var("SLIP_NESTED").is_empty() {
        return x11::open(true);
    }
    if !var("WAYLAND_DISPLAY").is_empty() || var("XDG_SESSION_TYPE") == "wayland" {
        if is("GNOME") {
            return gnome::open(fps).await;
        }
        if is("KDE") {
            return kde::open(fps).await;
        }
        bail!("sharing an open Wayland desktop works with KDE and GNOME, not with '{current}'; session.sh can start one to share");
    }
    if !var("DISPLAY").is_empty() {
        return x11::open(false);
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
