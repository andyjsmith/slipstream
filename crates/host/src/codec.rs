//! The encoder side shared by all systems: captured pictures, color conversion and x264.

use anyhow::{ensure, Context, Result};
use std::{ffi::c_int, ptr::NonNull};

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[repr(C)]
struct EncoderConfig {
    width: c_int,
    height: c_int,
    fps: c_int,
    threads: c_int,
    max_kbps: c_int,
    buffer_kbit: c_int,
    thorough: c_int,
    quality: f32,
}

enum RawEncoder {}

extern "C" {
    #[allow(clippy::too_many_arguments)]
    fn slip_bgra_to_nv12(bgra: *const u8, stride: c_int, y: *mut u8, uv: *mut u8, pitch: c_int, x: c_int, y0: c_int, w: c_int, h: c_int);
    fn slip_encoder_new(cfg: *const EncoderConfig) -> *mut RawEncoder;
    #[allow(clippy::too_many_arguments)]
    fn slip_encoder_encode(
        e: *mut RawEncoder, y: *mut u8, uv: *mut u8, pitch: c_int, unchanged: *mut u8,
        force: c_int, out: *mut *const u8, key: *mut c_int,
    ) -> c_int;
    fn slip_encoder_limit(e: *mut RawEncoder, max_kbps: c_int, buffer_kbit: c_int) -> c_int;
    fn slip_encoder_free(e: *mut RawEncoder);
}

/// One captured picture, borrowed for the length of the callback.
pub struct Captured<'a> {
    pub bgra: &'a [u8],
    pub stride: usize,
    pub width: usize,
    pub height: usize,
    /// The picture row `bgra` starts at, for sources that hand over only the changed rows.
    pub first_row: usize,
    /// Changed areas. Empty means everything may have changed.
    pub rects: &'a [Rect],
    /// When the desktop drew it, on the monotonic clock.
    pub pts_us: u64,
}

pub trait CaptureSink {
    fn frame(&mut self, frame: Captured<'_>);
    fn cursor(&mut self, cursor: Option<slip_proto::CursorImage>);
    /// Waits for a moment if the last picture is still waiting for the encoder. Fetching another would be work for nothing.
    fn until_taken(&mut self) {}
}

/// An NV12 picture, padded to whole 16x16 macroblocks.
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pitch: usize,
    y: Vec<u8>,
    uv: Vec<u8>,
}

impl Picture {
    pub fn black(width: usize, height: usize) -> Self {
        let (pitch, rows) = (width.next_multiple_of(16), height.next_multiple_of(16));
        Self { width, height, pitch, y: vec![16; pitch * rows], uv: vec![128; pitch * rows / 2] }
    }

    #[cfg(test)]
    pub fn first_pixel(&self) -> [u8; 3] {
        [self.y[0], self.uv[0], self.uv[1]]
    }

    /// Macroblock columns and rows.
    pub fn blocks(&self) -> (usize, usize) {
        (self.pitch / 16, self.y.len() / self.pitch / 16)
    }

    /// Converts blocks `x0..x1` of block row `row` from a tightly packed BGRA picture of the same size.
    pub fn convert(&mut self, bgra: &[u8], (x0, x1): (usize, usize), row: usize) {
        assert!(bgra.len() >= self.width * self.height * 4);
        let (x, y) = (x0 * 16, row * 16);
        let (w, h) = ((x1 * 16).min(self.width & !1), (y + 16).min(self.height & !1));
        if x >= w || y >= h {
            return;
        }
        // SAFETY: the area is inside both pictures, as checked above.
        unsafe {
            slip_bgra_to_nv12(
                bgra.as_ptr(), (self.width * 4) as c_int, self.y.as_mut_ptr(), self.uv.as_mut_ptr(), self.pitch as c_int,
                x as c_int, y as c_int, (w - x) as c_int, (h - y) as c_int,
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EncoderSettings {
    pub fps: u32,
    pub threads: u32,
    pub quality: f32,
    /// Spends far more time on each picture to make it smaller.
    pub thorough: bool,
}

/// How much an encoder may put out. Unlike its other settings this can change at any time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limit {
    pub kbps: u32,
    /// How many frames' share of that a single frame may use, so that big changes stay sharp.
    pub burst: f32,
}

impl Limit {
    fn raw(self, fps: u32) -> (c_int, c_int) {
        (self.kbps as c_int, (self.kbps as f32 * self.burst.max(1.0) / fps as f32).ceil() as c_int)
    }
}

pub struct Encoder {
    raw: NonNull<RawEncoder>,
    size: (usize, usize),
    fps: u32,
}

// SAFETY: x264 allows an encoder to be used from any one thread at a time.
unsafe impl Send for Encoder {}

impl Encoder {
    pub fn new(width: usize, height: usize, s: &EncoderSettings, limit: Limit) -> Result<Self> {
        let (max_kbps, buffer_kbit) = limit.raw(s.fps);
        let cfg = EncoderConfig {
            width: width as c_int,
            height: height as c_int,
            fps: s.fps as c_int,
            threads: s.threads as c_int,
            max_kbps,
            buffer_kbit,
            thorough: s.thorough.into(),
            quality: s.quality,
        };
        // SAFETY: plain configuration, copied by the callee.
        let raw = NonNull::new(unsafe { slip_encoder_new(&cfg) }).context("x264 rejected the settings")?;
        Ok(Self { raw, size: (width, height), fps: s.fps })
    }

    pub fn limit(&mut self, limit: Limit) -> Result<()> {
        let (kbps, buffer) = limit.raw(self.fps);
        // SAFETY: the encoder is ours, and nothing else uses it now.
        ensure!(unsafe { slip_encoder_limit(self.raw.as_ptr(), kbps, buffer) } == 0, "x264 rejected {kbps} kbps");
        Ok(())
    }

    /// `unchanged` has one byte per block, 1 where the picture equals the previous one.
    pub fn encode(&mut self, p: &mut Picture, unchanged: &mut [u8], keyframe: bool) -> Result<(Vec<u8>, bool)> {
        let (bw, bh) = p.blocks();
        ensure!(self.size == (p.width, p.height) && unchanged.len() == bw * bh, "picture does not match the encoder");
        let (mut out, mut key) = (std::ptr::null(), 0);
        // SAFETY: the sizes were checked, and the output is copied before the next call.
        unsafe {
            let n = slip_encoder_encode(
                self.raw.as_ptr(), p.y.as_mut_ptr(), p.uv.as_mut_ptr(), p.pitch as c_int, unchanged.as_mut_ptr(),
                keyframe as c_int, &mut out, &mut key,
            );
            ensure!(n > 0, "x264 failed to encode ({n})");
            Ok((std::slice::from_raw_parts(out, n as usize).to_vec(), key != 0))
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: created by slip_encoder_new and freed once.
        unsafe { slip_encoder_free(self.raw.as_ptr()) }
    }
}
