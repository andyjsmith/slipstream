//! Safe wrappers around the Linux parts in C: PipeWire capture and sound.

use crate::codec::{CaptureSink, Captured, Rect};
use anyhow::{ensure, Context, Result};
use std::{ffi::{c_char, c_int, c_void, CStr}, os::fd::{IntoRawFd, OwnedFd}, ptr::NonNull, sync::{Arc, Mutex}};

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
struct Callbacks {
    frame: extern "C" fn(*mut c_void, *const RawFrame),
    cursor: extern "C" fn(*mut c_void, *const RawCursor),
    log: extern "C" fn(*mut c_void, *const c_char),
}

#[repr(C)]
struct CaptureOptions {
    pw_fd: c_int,
    node_id: u32,
    serial: u64,
    max_fps: c_int,
    width: c_int,
    height: c_int,
}

#[repr(C)]
struct MicrophoneCallbacks {
    fill: extern "C" fn(*mut c_void, *mut i16, i32),
    recording: extern "C" fn(*mut c_void, i32),
    wanted: extern "C" fn(*mut c_void) -> i32,
}

enum RawCapture {}

extern "C" {
    fn slip_capture_new(o: *const CaptureOptions, cb: *const Callbacks, user: *mut c_void) -> *mut RawCapture;
    fn slip_capture_run(c: *mut RawCapture) -> c_int;
    fn slip_capture_request(c: *mut RawCapture, width: c_int, height: c_int, max_fps: c_int);
    fn slip_capture_free(c: *mut RawCapture);
    fn slip_microphone_run(cb: *const MicrophoneCallbacks, user: *mut c_void) -> c_int;
    fn slip_audio_run(cb: extern "C" fn(*mut c_void, *const i16, i32), user: *mut c_void) -> c_int;
}

/// A PipeWire video source and how to ask for it.
pub struct Source {
    /// Connection handed out by the portal; `None` uses the session's own PipeWire.
    pub fd: Option<OwnedFd>,
    pub node: u32,
    pub serial: Option<u64>,
    pub max_fps: u32,
    /// Fixed size to ask a flexible source for.
    pub size: Option<(u32, u32)>,
}

/// Lets other threads ask a running capture for another size.
#[derive(Clone, Default)]
pub struct CaptureControl(Arc<Mutex<Option<RawPtr>>>);

struct RawPtr(NonNull<RawCapture>);
// SAFETY: only used for slip_capture_request, which may be called from any thread.
unsafe impl Send for RawPtr {}

impl CaptureControl {
    /// Returns false while no capture is running.
    pub fn request(&self, (w, h): (u32, u32), fps: u32) -> bool {
        let g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the pointer is taken out, under this lock, before the capture is freed.
        g.as_ref().map(|c| unsafe { slip_capture_request(c.0.as_ptr(), w as c_int, h as c_int, fps as c_int) }).is_some()
    }
}

/// Runs the capture loop on this thread until the stream ends.
pub fn capture<S: CaptureSink>(src: Source, control: &CaptureControl, sink: &mut S) -> Result<()> {
    extern "C" fn on_frame<S: CaptureSink>(user: *mut c_void, f: *const RawFrame) {
        // SAFETY: `user` is the `&mut S` passed below, and the C side checked that the buffer covers
        // `stride * height` bytes and stays mapped during the call.
        let (sink, f) = unsafe { (&mut *user.cast::<S>(), &*f) };
        let (stride, height) = (f.stride as usize, f.height as usize);
        sink.frame(Captured {
            bgra: unsafe { std::slice::from_raw_parts(f.bgra, stride * height) },
            stride,
            width: f.width as usize,
            height,
            rects: unsafe { std::slice::from_raw_parts(f.rects, f.n_rects as usize) },
            first_row: 0,
            // Some desktops leave the time out or use another clock.
            pts_us: match (f.pts_ns.max(0) as u64 / 1000, monotonic_us()) {
                (t, now) if t <= now && now - t < 1_000_000 => t,
                (_, now) => now,
            },
        });
    }
    extern "C" fn on_cursor<S: CaptureSink>(user: *mut c_void, c: *const RawCursor) {
        // SAFETY: as above; the C side checked the bitmap against the metadata size.
        let (sink, c) = unsafe { (&mut *user.cast::<S>(), &*c) };
        if c.pixels.is_null() {
            return sink.cursor(None);
        }
        let (w, h, stride) = (c.width as usize, c.height as usize, c.stride as usize);
        let src = unsafe { std::slice::from_raw_parts(c.pixels, stride * h) };
        let mut bgra: Vec<u8> = src.chunks(stride).flat_map(|row| &row[..w * 4]).copied().collect();
        if c.is_rgba != 0 {
            bgra.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        }
        sink.cursor(Some(slip_proto::CursorImage {
            width: w as u32,
            height: h as u32,
            hot_x: c.hot_x.clamp(0, c.width - 1) as u32,
            hot_y: c.hot_y.clamp(0, c.height - 1) as u32,
            bgra,
        }));
    }
    extern "C" fn on_log(_: *mut c_void, msg: *const c_char) {
        // SAFETY: the C side passes a NUL-terminated string.
        eprintln!("{}", unsafe { CStr::from_ptr(msg) }.to_string_lossy());
    }
    let cb = Callbacks { frame: on_frame::<S>, cursor: on_cursor::<S>, log: on_log };
    let (w, h) = src.size.unwrap_or((0, 0));
    let options = CaptureOptions {
        pw_fd: src.fd.map_or(-1, |fd| fd.into_raw_fd()),
        node_id: src.node,
        serial: src.serial.unwrap_or(0),
        max_fps: src.max_fps as c_int,
        width: w as c_int,
        height: h as c_int,
    };
    let lock = || control.0.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: the callbacks and sink outlive the capture, which is freed before this returns, and no
    // other thread can reach it by then.
    let r = unsafe {
        let c = NonNull::new(slip_capture_new(&options, &cb, (sink as *mut S).cast())).context("cannot reach PipeWire")?;
        *lock() = Some(RawPtr(c));
        let r = slip_capture_run(c.as_ptr());
        lock().take();
        slip_capture_free(c.as_ptr());
        r
    };
    ensure!(r == 0, "screen capture failed");
    Ok(())
}

/// Offers a virtual sound output and passes on what is played, as interleaved 48 kHz stereo.
pub fn audio<F: FnMut(&[i16])>(mut on_samples: F) -> Result<()> {
    extern "C" fn samples<F: FnMut(&[i16])>(user: *mut c_void, s: *const i16, frames: i32) {
        // SAFETY: `user` is the closure below, and the C side checked the buffer length.
        unsafe { (*user.cast::<F>())(std::slice::from_raw_parts(s, frames as usize * 2)) }
    }
    // SAFETY: the closure outlives this blocking call and is used by one thread at a time.
    let r = unsafe { slip_audio_run(samples::<F>, (&mut on_samples as *mut F).cast()) };
    ensure!(r == 0, "sound output failed");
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

pub fn monotonic_us() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: writes the time into a valid struct.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000 + t.tv_nsec as u64 / 1000
}
