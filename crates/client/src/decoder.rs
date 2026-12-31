//! Linux and macOS: H.264 decoding through FFmpeg, on the GPU where possible.

use crate::canvas::{Chroma, Planes};
use anyhow::{ensure, Context, Result};
use std::ffi::{c_char, c_int, CStr};

#[repr(C)]
#[derive(Default)]
struct Picture {
    plane: [Option<std::ptr::NonNull<u8>>; 3],
    stride: [c_int; 3],
    width: c_int,
    height: c_int,
    nv12: c_int,
}
enum Raw {}
extern "C" {
    fn slip_decoder_new(gpu: c_int, how: *mut *const c_char) -> *mut Raw;
    fn slip_decoder_free(d: *mut Raw);
    fn slip_decode(d: *mut Raw, data: *const u8, len: c_int, out: *mut Picture) -> c_int;
}
/// FFmpeg reads a little past the end.
const PADDING: usize = 64;

struct Running(*mut Raw, Option<String>);
// SAFETY: used by one thread at a time.
unsafe impl Send for Running {}
impl Running {
    fn new(gpu: bool) -> Result<Self> {
        let mut how = std::ptr::null();
        // SAFETY: the name is a constant inside FFmpeg.
        unsafe {
            let d = slip_decoder_new(gpu.into(), &mut how);
            ensure!(!d.is_null(), "FFmpeg has no H.264 decoder");
            Ok(Self(d, (!how.is_null()).then(|| CStr::from_ptr(how).to_string_lossy().into_owned())))
        }
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        // SAFETY: made by the matching call, and freed once.
        unsafe { slip_decoder_free(self.0) };
    }
}

pub struct Decoder {
    /// Decode on the GPU if there is a way.
    wanted: bool,
    /// Whether there is one. None until it was tried.
    found: Option<bool>,
    running: Option<Running>,
    packet: Vec<u8>,
}

impl Decoder {
    pub fn new(gpu: bool) -> Self {
        Self { wanted: gpu, found: None, running: None, packet: vec![] }
    }

    /// How pictures are decoded, for people wondering why it is slow.
    pub fn describe(&self) -> String {
        match &self.running {
            Some(Running(_, Some(how))) => format!("GPU ({how})"),
            _ => "CPU".into(),
        }
    }

    /// Whether the GPU can decode. None if nobody knows yet.
    pub fn hardware(&self) -> Option<bool> {
        self.found
    }

    /// Whether to decode on the GPU if possible. The next frame must be a keyframe.
    pub fn use_hardware(&mut self, on: bool) {
        self.wanted = on;
        self.reset();
    }

    /// Starts over. The next frame must be a keyframe. Needed whenever the size changes.
    pub fn reset(&mut self) {
        self.running = None;
    }

    /// Decodes one frame of at least this size. Returns the picture, if one came out.
    pub fn decode(&mut self, data: &[u8], size: (u32, u32)) -> Result<Option<Planes<'_>>> {
        self.packet.clear();
        self.packet.extend_from_slice(data);
        self.packet.resize(data.len() + PADDING, 0);
        let mut p = Picture::default();
        let r = loop {
            let d = match &self.running {
                Some(d) => d,
                None => {
                    let gpu = self.wanted && self.found != Some(false);
                    let new = Running::new(gpu)?;
                    if gpu {
                        self.found = Some(new.1.is_some());
                    }
                    self.running.insert(new)
                }
            };
            // SAFETY: the data is padded as FFmpeg wants it.
            let r = unsafe { slip_decode(d.0, self.packet.as_ptr(), data.len() as c_int, &mut p) };
            if r < 0 && d.1.is_some() {
                eprintln!("decoding on the CPU, because the GPU decoder failed (code {r})");
                (self.found, self.running) = (Some(false), None);
                continue;
            }
            break r;
        };
        ensure!(r >= 0, "FFmpeg error {r}");
        if r == 0 {
            return Ok(None);
        }
        let (w, h) = (p.width as u32, p.height as u32);
        ensure!(w >= size.0 && h >= size.1, "the picture is {w}x{h} instead of {}x{}", size.0, size.1);
        let half = (size.0.div_ceil(2), size.1.div_ceil(2));
        let plane = |i: usize, bytes: u32, rows: u32| {
            let stride = p.stride[i] as usize;
            let start = p.plane[i].context("a part of the picture is missing")?;
            // SAFETY: FFmpeg holds this many rows until the next call, which needs this borrow to end first.
            // The last row may end where the picture does.
            anyhow::Ok(unsafe { std::slice::from_raw_parts(start.as_ptr(), stride * (rows as usize - 1) + bytes as usize) })
        };
        let color = if p.nv12 != 0 {
            Chroma::Pairs(plane(1, half.0 * 2, half.1)?, p.stride[1] as usize)
        } else {
            Chroma::Apart([(plane(1, half.0, half.1)?, p.stride[1] as usize), (plane(2, half.0, half.1)?, p.stride[2] as usize)])
        };
        Ok(Some(Planes { size, luma: (plane(0, size.0, size.1)?, p.stride[0] as usize), color }))
    }
}
