//! The encoder side shared by all systems: captured pictures, color conversion, x264, and encoders on graphics cards.

use anyhow::{ensure, Context, Result};
use std::{ffi::{c_char, c_int, CStr}, ptr::NonNull, sync::{Mutex, MutexGuard}};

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
enum RawGpu {}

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
    fn slip_gpu_new(kind: c_int, cfg: *const EncoderConfig, why: *mut c_char) -> *mut RawGpu;
    fn slip_gpu_name(g: *const RawGpu) -> *const c_char;
    fn slip_gpu_upload(g: *mut RawGpu, slot: c_int, y: *const u8, uv: *const u8, pitch: c_int, unchanged: *const u8) -> c_int;
    fn slip_gpu_encode(g: *mut RawGpu, slot: c_int, force: c_int, out: *mut *const u8, key: *mut c_int) -> c_int;
    fn slip_gpu_limit(g: *mut RawGpu, max_kbps: c_int, buffer_kbit: c_int) -> c_int;
    fn slip_gpu_free(g: *mut RawGpu);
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
    /// The desktop is no longer shown. The next viewer must not see its last picture.
    #[cfg(windows)]
    fn forget(&mut self);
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

    /// Converts these blocks from a tightly packed BGRA picture of the same size, on several cores if there are many.
    pub fn convert(&mut self, bgra: &[u8], blocks: &[bool]) {
        assert!(bgra.len() >= self.width * self.height * 4);
        let (bw, bh) = self.blocks();
        assert_eq!(blocks.len(), bw * bh);
        /// It takes one core about half a millisecond for these. Less is not worth waking others for.
        const EACH: usize = 2500;
        static CORES: std::sync::LazyLock<usize> = std::sync::LazyLock::new(|| (std::thread::available_parallelism().map_or(1, |n| n.get()) / 2).clamp(1, 4));
        let parts = (blocks.iter().filter(|c| **c).count() / EACH).clamp(1, *CORES);
        let rows = bh.div_ceil(parts).max(1);
        let (width, height, pitch) = (self.width, self.height, self.pitch);
        let mut all = self.y.chunks_mut(rows * 16 * pitch).zip(self.uv.chunks_mut(rows * 8 * pitch)).zip(blocks.chunks(rows * bw)).enumerate().map(|(i, ((y, uv), blocks))| {
            let top = i * rows * 16;
            move || convert_rows(&bgra[top.min(height) * width * 4..], (width, height.saturating_sub(top)), y, uv, pitch, blocks)
        });
        let first = all.next();
        std::thread::scope(|s| {
            all.for_each(|part| drop(s.spawn(part)));
            if let Some(mut part) = first {
                part();
            }
        });
    }
}

/// Converts these blocks of a picture, or of a part of one that has whole rows of blocks.
fn convert_rows(bgra: &[u8], (width, height): (usize, usize), y: &mut [u8], uv: &mut [u8], pitch: usize, blocks: &[bool]) {
    for (row, blocks) in blocks.chunks(pitch / 16).enumerate() {
        let top = row * 16;
        let bottom = (top + 16).min(height & !1);
        for (x0, x1) in crate::screen::runs(blocks) {
            let (x, end) = (x0 * 16, (x1 * 16).min(width & !1));
            if x >= end || top >= bottom {
                continue;
            }
            assert!(bgra.len() >= width * bottom * 4 && y.len() >= pitch * bottom && uv.len() >= pitch * bottom / 2);
            // SAFETY: the area is inside both pictures, as checked above.
            unsafe {
                slip_bgra_to_nv12(
                    bgra.as_ptr(), (width * 4) as c_int, y.as_mut_ptr(), uv.as_mut_ptr(), pitch as c_int,
                    x as c_int, top as c_int, (end - x) as c_int, (bottom - top) as c_int,
                );
            }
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

/// Where pictures are encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum Gpu {
    /// Intel and AMD on Linux
    VaApi = 0,
    /// NVIDIA
    Nvenc = 1,
    /// Intel on Windows
    MediaFoundation = 2,
    /// Macs
    VideoToolbox = 3,
}

impl Gpu {
    pub const ALL: [Self; 4] = [Self::Nvenc, Self::VaApi, Self::MediaFoundation, Self::VideoToolbox];
}

/// x264, on the processor.
pub struct Encoder {
    raw: NonNull<RawEncoder>,
    size: (usize, usize),
    fps: u32,
}

// SAFETY: x264 allows an encoder to be used from any one thread at a time.
unsafe impl Send for Encoder {}

impl Encoder {
    pub fn new(width: usize, height: usize, s: &EncoderSettings, limit: Limit) -> Result<Self> {
        // SAFETY: plain configuration, copied by the callee.
        let raw = NonNull::new(unsafe { slip_encoder_new(&config(width, height, s, limit)) }).context("x264 rejected the settings")?;
        Ok(Self { raw, size: (width, height), fps: s.fps })
    }

    pub fn limit(&mut self, limit: Limit) -> Result<()> {
        let (kbps, buffer) = limit.raw(self.fps);
        // SAFETY: the encoder is ours, and nothing else uses it now.
        let r = unsafe { slip_encoder_limit(self.raw.as_ptr(), kbps, buffer) };
        ensure!(r == 0, "the encoder rejected {kbps} kbps ({r})");
        Ok(())
    }

    /// `unchanged` has one byte per block, 1 where the picture equals the previous one.
    /// Returns the encoded picture and whether it is a keyframe.
    pub fn encode(&mut self, p: &mut Picture, unchanged: &mut [u8], keyframe: bool) -> Result<(Vec<u8>, bool)> {
        let (bw, bh) = p.blocks();
        ensure!(self.size == (p.width, p.height) && unchanged.len() == bw * bh, "picture does not match the encoder");
        let (mut out, mut key) = (std::ptr::null(), 0);
        // SAFETY: the sizes were checked, and the output is copied before the next call.
        unsafe {
            let n = slip_encoder_encode(
                self.raw.as_ptr(), p.y.as_mut_ptr(), p.uv.as_mut_ptr(), p.pitch as c_int, unchanged.as_mut_ptr(), keyframe as c_int, &mut out, &mut key,
            );
            ensure!(n > 0, "x264 failed ({n})");
            Ok((std::slice::from_raw_parts(out, n as usize).to_vec(), key != 0))
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: created by the matching function and freed once.
        unsafe { slip_encoder_free(self.raw.as_ptr()) }
    }
}

/// An encoder on a graphics card. It has room for a few pictures, so that one can be prepared while it encodes another.
pub struct GpuEncoder {
    raw: NonNull<RawGpu>,
    size: (usize, usize),
    fps: u32,
    uploading: Mutex<()>,
    encoding: Mutex<()>,
    slots: [Mutex<()>; Self::SLOTS],
}

// SAFETY: one thread may upload to a slot while another encodes from a different one, and the locks see to that.
unsafe impl Send for GpuEncoder {}
// SAFETY: as above.
unsafe impl Sync for GpuEncoder {}

impl GpuEncoder {
    pub const SLOTS: usize = 2;

    /// The error says why that is not possible.
    pub fn new(gpu: Gpu, width: usize, height: usize, s: &EncoderSettings, limit: Limit) -> Result<Self> {
        let mut why = [0 as c_char; 200];
        // SAFETY: plain configuration, copied by the callee. The text has the size that it expects, and it ends it.
        let raw = unsafe { slip_gpu_new(gpu as c_int, &config(width, height, s, limit), why.as_mut_ptr()) };
        // SAFETY: as above.
        let raw = NonNull::new(raw).with_context(|| unsafe { CStr::from_ptr(why.as_ptr()) }.to_string_lossy().into_owned())?;
        Ok(Self { raw, size: (width, height), fps: s.fps, uploading: Default::default(), encoding: Default::default(), slots: Default::default() })
    }

    pub fn name(&self) -> String {
        // SAFETY: the name lives as long as the encoder.
        unsafe { CStr::from_ptr(slip_gpu_name(self.raw.as_ptr())) }.to_string_lossy().into_owned()
    }

    /// `unchanged` has one byte per block, 1 where the picture equals the last one that was uploaded.
    pub fn upload(&self, slot: usize, p: &Picture, unchanged: &[u8]) -> Result<()> {
        let (bw, bh) = p.blocks();
        ensure!(self.size == (p.width, p.height) && unchanged.len() == bw * bh, "picture does not match the encoder");
        let _held = (hold(&self.uploading), hold(&self.slots[slot]));
        // SAFETY: the sizes were checked, and nothing else uses the slot.
        let r = unsafe { slip_gpu_upload(self.raw.as_ptr(), slot as c_int, p.y.as_ptr(), p.uv.as_ptr(), p.pitch as c_int, unchanged.as_ptr()) };
        ensure!(r == 0, "the graphics card took no picture ({r})");
        Ok(())
    }

    /// Encodes what was uploaded there. Returns the encoded picture and whether it is a keyframe.
    pub fn encode(&self, slot: usize, keyframe: bool, limit: Limit) -> Result<(Vec<u8>, bool)> {
        let _held = (hold(&self.encoding), hold(&self.slots[slot]));
        let ((kbps, buffer), mut out, mut key) = (limit.raw(self.fps), std::ptr::null(), 0);
        // SAFETY: nothing else encodes or uses the slot, and the output is copied before the next call.
        unsafe {
            let r = slip_gpu_limit(self.raw.as_ptr(), kbps, buffer);
            ensure!(r == 0, "the graphics card rejected {kbps} kbps ({r})");
            let n = slip_gpu_encode(self.raw.as_ptr(), slot as c_int, keyframe as c_int, &mut out, &mut key);
            ensure!(n > 0, "the graphics card failed to encode ({n})");
            Ok((std::slice::from_raw_parts(out, n as usize).to_vec(), key != 0))
        }
    }
}

impl Drop for GpuEncoder {
    fn drop(&mut self) {
        // SAFETY: created by the matching function and freed once.
        unsafe { slip_gpu_free(self.raw.as_ptr()) }
    }
}

fn hold(m: &Mutex<()>) -> MutexGuard<'_, ()> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn config(width: usize, height: usize, s: &EncoderSettings, limit: Limit) -> EncoderConfig {
    let (max_kbps, buffer_kbit) = limit.raw(s.fps);
    EncoderConfig {
        width: width as c_int,
        height: height as c_int,
        fps: s.fps as c_int,
        threads: s.threads as c_int,
        max_kbps,
        buffer_kbit,
        thorough: s.thorough.into(),
        quality: s.quality,
    }
}

#[cfg(test)]
mod tests;
