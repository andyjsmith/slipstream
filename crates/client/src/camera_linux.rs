//! Linux: cameras by way of the kernel's V4L2.

use super::{Kind, Native};
use anyhow::{Context, Result};
use slip_proto::CameraMode;
use std::ffi::{c_char, c_int, CStr};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Mode {
    width: u32,
    height: u32,
    fps: u32,
    raw: u32,
}

#[repr(C)]
struct Handle {
    _private: [u8; 0],
}

extern "C" {
    fn slip_camera_look(number: c_int, name: *mut c_char, modes: *mut Mode, most: c_int) -> c_int;
    fn slip_camera_open(number: c_int, mode: *const Mode) -> *mut Handle;
    fn slip_camera_read(c: *mut Handle, data: *mut *const u8) -> i64;
    fn slip_camera_close(c: *mut Handle);
}

/// Its number, its name, and what it can do.
fn all() -> impl Iterator<Item = (c_int, String, Vec<Native>)> {
    (0..64).filter_map(|n| {
        let (mut name, mut modes) = ([0 as c_char; 33], [Mode::default(); 64]);
        // SAFETY: both have room for what is stated, and the name is always ended.
        let count = unsafe { slip_camera_look(n, name.as_mut_ptr(), modes.as_mut_ptr(), 64) };
        // SAFETY: as above.
        let name = unsafe { CStr::from_ptr(name.as_ptr()) }.to_string_lossy().into_owned();
        let modes = modes[..usize::try_from(count).ok()?].iter().map(|m| Native {
            mode: CameraMode { width: m.width, height: m.height, fps: m.fps }, kind: if m.raw == 0 { Kind::Jpeg } else { Kind::Yuyv },
        });
        Some((n, name, modes.collect()))
    }).filter(|(.., modes): &(_, _, Vec<_>)| !modes.is_empty())
}

pub fn list() -> Vec<String> {
    all().map(|c| c.1).collect()
}

pub fn look(name: &str) -> Result<Vec<Native>> {
    Ok(all().find(|c| c.1 == name).context("it is not connected")?.2)
}

struct Open(*mut Handle);
impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: opened by `film`, and closed only here.
        unsafe { slip_camera_close(self.0) }
    }
}

/// Passes on pictures as the camera makes them, until `done`.
pub fn film(name: &str, n: &Native, send: &mut dyn FnMut(&[u8]), done: &dyn Fn() -> bool) -> Result<()> {
    let number = all().find(|c| c.1 == name).context("it is not connected")?.0;
    let m = Mode { width: n.mode.width, height: n.mode.height, fps: n.mode.fps, raw: u32::from(n.kind != Kind::Jpeg) };
    // SAFETY: the mode is only read during the call.
    let c = Open(unsafe { slip_camera_open(number, &m) });
    if c.0.is_null() {
        return Err(std::io::Error::last_os_error()).context("it cannot be used, perhaps because another program uses it");
    }
    while !done() {
        let mut data = std::ptr::null();
        // SAFETY: the camera is open, and the picture stays until the next call.
        let picture = unsafe {
            match slip_camera_read(c.0, &mut data) {
                0 => continue,
                l @ 1.. => std::slice::from_raw_parts(data, l as usize),
                _ => return Err(std::io::Error::last_os_error()).context("it went away"),
            }
        };
        send(picture);
    }
    Ok(())
}
