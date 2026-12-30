//! The viewer for phones and tablets, without its menus: connection, pictures, touch, and keys. The apps in `apps/` add
//! the lists and questions, in what each system has for that.

#[cfg(target_os = "android")]
mod android;
pub mod draw;
#[cfg(target_os = "ios")]
mod ios;
pub mod keys;
pub mod session;
pub mod view;

use slip_proto::{Fit, Mode, ScreenMode, Settings};

/// What the apps' settings come as.
pub fn settings(fps: i32, quality: i32, mbps: i32, mode: i32, sound: bool, fit: i32) -> Settings {
    let mode = usize::try_from(mode).ok().and_then(|m| Mode::ALL.get(m)).copied().unwrap_or_default();
    let fit = usize::try_from(fit).ok().and_then(|f| Fit::ALL.get(f)).copied().unwrap_or_default();
    Settings { fps: fps.max(0) as u32, quality: quality.clamp(1, 100) as u8, bitrate_mbps: mbps.max(0) as u32, mode, fit, audio: sound, ..Settings::default() }
}

/// One screen of this size. None leaves it as it is there.
pub fn screen(width: i32, height: i32, scale: i32) -> Option<ScreenMode> {
    (width > 0 && height > 0).then(|| ScreenMode { x: 0, y: 0, width: width as u32, height: height as u32, scale: scale.max(0) as u32 })
}

/// As both systems number them here.
pub fn phase(n: i32) -> view::Phase {
    match n {
        0 => view::Phase::Down,
        1 => view::Phase::Move,
        2 => view::Phase::Up,
        _ => view::Phase::Cancel,
    }
}
