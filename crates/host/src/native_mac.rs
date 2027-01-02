//! Safe wrappers around the macOS parts in C: ScreenCaptureKit and sound.

use crate::codec::{CaptureSink, Captured, Rect};
use anyhow::{ensure, Result};
use std::ffi::{c_char, c_int, c_void, CStr};

#[repr(C)]
struct RawFrame {
    bgra: *const u8,
    stride: i32,
    width: i32,
    height: i32,
    rects: *const Rect,
    n_rects: i32,
    pts_ns: i64,
}

#[repr(C)]
struct RawCursor {
    width: i32,
    height: i32,
    hot_x: i32,
    hot_y: i32,
    stride: i32,
    pixels: *const u8,
    is_rgba: i32,
}

#[repr(C)]
struct MicrophoneCallbacks {
    fill: extern "C" fn(*mut c_void, *mut i16, i32),
    recording: extern "C" fn(*mut c_void, i32),
    wanted: extern "C" fn(*mut c_void) -> i32,
}

#[repr(C)]
struct Callbacks {
    frame: extern "C" fn(*mut c_void, *const RawFrame),
    cursor: extern "C" fn(*mut c_void, *const RawCursor),
    log: Option<extern "C" fn(*mut c_void, *const c_char)>,
}

/// A display, in points as macOS places it, and in the pixels it is drawn with.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Display {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub id: u32,
    pub width: i32,
    pub height: i32,
}

extern "C" {
    fn slip_mac_screens(out: *mut Display, max: c_int) -> c_int;
    fn slip_mac_capture(
        d: *const Display, first: c_int, max_fps: c_int, cb: *const Callbacks, wanted: extern "C" fn(*mut c_void) -> i32, user: *mut c_void, why: *mut c_char,
    ) -> c_int;
    fn clock_gettime_nsec_np(clock: libc::clockid_t) -> u64;
    fn slip_microphone_run(cb: *const MicrophoneCallbacks, user: *mut c_void) -> c_int;
    fn slip_mac_has_microphone() -> c_int;
    fn slip_audio_run(cb: extern "C" fn(*mut c_void, *const i16, i32), user: *mut c_void) -> c_int;
}

/// The main one comes first.
pub fn displays() -> Vec<Display> {
    let mut all = [Display::default(); 16];
    // SAFETY: the array has as much room as stated.
    let n = unsafe { slip_mac_screens(all.as_mut_ptr(), all.len() as c_int) };
    all[..n.max(0) as usize].to_vec()
}

struct Seen<'a, S> {
    sink: &'a mut S,
    wanted: &'a (dyn Fn() -> bool + Sync),
}

/// Passes on what the display shows, for as long as it is wanted. The first one also brings the sound.
pub fn capture<S: CaptureSink>(d: &Display, first: bool, fps: u32, sink: &mut S, wanted: &(dyn Fn() -> bool + Sync)) -> Result<()> {
    extern "C" fn on_frame<S: CaptureSink>(user: *mut c_void, f: *const RawFrame) {
        // SAFETY: `user` is the `Seen` below. Only one thread at a time uses its sink. The picture stays locked meanwhile.
        let (sink, f) = unsafe { (&mut *(*user.cast::<Seen<S>>()).sink, &*f) };
        let (stride, width, height) = (f.stride as usize, f.width as usize, f.height as usize);
        let now = monotonic_us();
        sink.frame(Captured {
            bgra: unsafe { std::slice::from_raw_parts(f.bgra, stride * height) },
            stride,
            width,
            height,
            first_row: 0,
            rects: unsafe { std::slice::from_raw_parts(f.rects, f.n_rects as usize) },
            pts_us: match f.pts_ns.max(0) as u64 / 1000 {
                t if t <= now && now - t < 1_000_000 => t,
                _ => now,
            },
        });
    }
    extern "C" fn on_cursor<S: CaptureSink>(user: *mut c_void, c: *const RawCursor) {
        // SAFETY: as above, and the pixels are as many as the size says, without gaps.
        let (sink, c) = unsafe { (&mut *(*user.cast::<Seen<S>>()).sink, &*c) };
        let bgra = unsafe { std::slice::from_raw_parts(c.pixels, (c.stride * c.height) as usize) }.to_vec();
        sink.cursor(Some(slip_proto::CursorImage {
            width: c.width as u32,
            height: c.height as u32,
            hot_x: c.hot_x.clamp(0, c.width - 1) as u32,
            hot_y: c.hot_y.clamp(0, c.height - 1) as u32,
            bgra,
        }));
    }
    extern "C" fn on_wanted<S: CaptureSink>(user: *mut c_void) -> i32 {
        // SAFETY: as above. This part is only ever read.
        let wanted = unsafe { (*user.cast::<Seen<S>>()).wanted };
        wanted().into()
    }
    let cb = Callbacks { frame: on_frame::<S>, cursor: on_cursor::<S>, log: None };
    let mut seen = Seen { sink, wanted };
    let mut why = [0 as c_char; 200];
    // SAFETY: everything outlives this blocking call, after which no callback comes. The text has the size that it expects.
    let r = unsafe { slip_mac_capture(d, first.into(), fps as c_int, &cb, on_wanted::<S>, (&raw mut seen).cast(), why.as_mut_ptr()) };
    ensure!(r == 0, "{}", unsafe { CStr::from_ptr(why.as_ptr()) }.to_string_lossy());
    Ok(())
}

/// Passes on what programs play, as interleaved 48 kHz stereo. Does not return.
pub fn audio<F: FnMut(&[i16])>(mut on_samples: F) -> Result<()> {
    extern "C" fn samples<F: FnMut(&[i16])>(user: *mut c_void, s: *const i16, frames: i32) {
        // SAFETY: `user` is the closure below, and there are as many samples as stated.
        unsafe { (*user.cast::<F>())(std::slice::from_raw_parts(s, frames as usize * 2)) }
    }
    // SAFETY: the closure outlives this blocking call and is used by one thread at a time.
    unsafe { slip_audio_run(samples::<F>, (&raw mut on_samples).cast()) };
    Ok(())
}

/// What a virtual microphone needs. All of it is used from several threads.
pub trait Microphone: Sync {
    /// Writes interleaved 48 kHz stereo.
    fn fill(&self, samples: &mut [i16]);
    /// Programs started or stopped listening.
    fn recording(&self, on: bool);
    /// Whether the microphone shall stay there.
    fn wanted(&self) -> bool;
}

/// Offers a virtual microphone until it is no longer wanted.
pub fn microphone<M: Microphone>(m: &M) -> Result<()> {
    extern "C" fn fill<M: Microphone>(user: *mut c_void, s: *mut i16, frames: i32) {
        // SAFETY: `user` is the `&M` below. The C side checked that the buffer has room for these frames.
        unsafe { (*user.cast::<M>()).fill(std::slice::from_raw_parts_mut(s, frames as usize * 2)) }
    }
    extern "C" fn recording<M: Microphone>(user: *mut c_void, on: i32) {
        // SAFETY: as above.
        unsafe { (*user.cast::<M>()).recording(on != 0) }
    }
    extern "C" fn wanted<M: Microphone>(user: *mut c_void) -> i32 {
        // SAFETY: as above.
        unsafe { (*user.cast::<M>()).wanted().into() }
    }
    let cb = MicrophoneCallbacks { fill: fill::<M>, recording: recording::<M>, wanted: wanted::<M> };
    // SAFETY: the callbacks and `m` outlive this blocking call, and only shared references are made from the pointer.
    let r = unsafe { slip_microphone_run(&cb, (m as *const M).cast_mut().cast()) };
    ensure!(r == 0, "the virtual microphone failed");
    Ok(())
}

/// Whether the driver for it is installed.
pub fn has_microphone() -> bool {
    // SAFETY: no preconditions.
    unsafe { slip_mac_has_microphone() != 0 }
}

/// The clock that macOS tells the time of pictures with.
pub fn monotonic_us() -> u64 {
    // SAFETY: no preconditions.
    unsafe { clock_gettime_nsec_np(libc::CLOCK_UPTIME_RAW) / 1000 }
}

pub fn host_name() -> String {
    let mut name = [0u8; 256];
    // SAFETY: the buffer is as large as stated.
    unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len() - 1) };
    let name = name.split(|b| *b == 0).next().unwrap_or_default();
    String::from_utf8_lossy(name).trim_end_matches(".local").to_string()
}
