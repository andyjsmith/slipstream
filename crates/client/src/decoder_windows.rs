//! Windows: H.264 decoding through Media Foundation. The viewer has its own way with pictures that stay on the GPU;
//! here they end up in ordinary memory, for which decoding on the CPU is the shortest way.

use crate::canvas::{Colour, Planes};
use anyhow::{bail, ensure, Context, Result};
use windows::{
    core::Interface,
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED},
    },
};

pub struct Decoder {
    running: Option<IMFTransform>,
    picture: Vec<u8>,
    time: i64,
}

impl Decoder {
    /// Create and use on one thread only.
    pub fn new(_gpu: bool) -> Self {
        Self { running: None, picture: vec![], time: 0 }
    }

    /// How pictures are decoded, for people wondering why it is slow.
    pub fn describe(&self) -> String {
        "CPU".into()
    }

    /// Starts over. The next frame must be a keyframe. Needed whenever the size changes.
    pub fn reset(&mut self) {
        self.running = None;
    }

    /// Decodes one frame of at least this size. Returns the picture, if one came out.
    pub fn decode(&mut self, data: &[u8], size: (u32, u32)) -> Result<Option<Planes<'_>>> {
        let decoder = match &self.running {
            Some(d) => d.clone(),
            None => {
                // SAFETY: no preconditions. A thread that already uses COM in another way keeps doing so.
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                    MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
                }
                self.running.insert(new_decoder(None, size)?).clone()
            }
        };
        let mut shape = None;
        // SAFETY: the buffer is locked while written, and `data` fits its size.
        unsafe {
            let buf = MFCreateMemoryBuffer(data.len().try_into()?)?;
            let mut p = std::ptr::null_mut();
            buf.Lock(&mut p, None, None)?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            buf.Unlock()?;
            buf.SetCurrentLength(data.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buf)?;
            // The times only need to increase; pictures are shown as soon as they are decoded.
            sample.SetSampleTime(self.time)?;
            sample.SetSampleDuration(100_000)?;
            self.time += 100_000;
            decoder.ProcessInput(0, &sample, 0).context("decoder refused a frame")?;
            while let Some(s) = self.take(&decoder, size)? {
                shape = Some(s);
            }
        }
        Ok(shape.map(|(pitch, height)| {
            let (luma, colour) = self.picture.split_at(pitch * height);
            Planes { size, luma: (luma, pitch), colour: Colour::Pairs(colour, pitch) }
        }))
    }

    /// Copies the next finished picture, and returns its bytes per row and its rows.
    unsafe fn take(&mut self, decoder: &IMFTransform, size: (u32, u32)) -> Result<Option<(usize, usize)>> {
        loop {
            let info = decoder.GetOutputStreamInfo(0)?;
            let mut out = MFT_OUTPUT_DATA_BUFFER::default();
            if info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 == 0 {
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(info.cbSize)?)?;
                out.pSample = std::mem::ManuallyDrop::new(Some(sample));
            }
            let (mut out, mut status) = ([out], 0);
            let r = decoder.ProcessOutput(0, &mut out, &mut status);
            let [out] = out;
            let sample = std::mem::ManuallyDrop::into_inner(out.pSample);
            drop(std::mem::ManuallyDrop::into_inner(out.pEvents));
            match r {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    set_output(decoder)?;
                    continue;
                }
                Err(e) => return Err(e).context("decode"),
            }
            let Some(sample) = sample else { return Ok(None) };
            let ty = decoder.GetOutputCurrentType(0)?;
            let full = ty.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (width, height) = ((full >> 32) as u32, full as u32);
            let pitch = ty.GetUINT32(&MF_MT_DEFAULT_STRIDE).unwrap_or(width);
            ensure!(width >= size.0 && height >= size.1 && pitch >= width && pitch <= 1 << 16, "unexpected decoder output");
            let (pitch, height) = (pitch as usize, height as usize);
            let buf = sample.GetBufferByIndex(0)?;
            let (mut p, mut len) = (std::ptr::null_mut(), 0);
            buf.Lock(&mut p, None, Some(&mut len))?;
            let enough = len as usize >= pitch * height * 3 / 2;
            if enough {
                self.picture.clear();
                self.picture.extend_from_slice(std::slice::from_raw_parts(p, pitch * height * 3 / 2));
            }
            buf.Unlock()?;
            ensure!(enough, "the decoder returned a short picture");
            return Ok(Some((pitch, height)));
        }
    }
}

/// A decoder for pictures of this size, which uses the GPU if given one.
pub fn new_decoder(manager: Option<&IMFDXGIDeviceManager>, (w, h): (u32, u32)) -> Result<IMFTransform> {
    // SAFETY: ordinary COM calls; the decoder keeps its own reference to the manager.
    unsafe {
        let t: IMFTransform =
            CoCreateInstance(&CMSH264DecoderMFT, None, CLSCTX_INPROC_SERVER).context("Windows has no H.264 decoder")?;
        // Without this the decoder holds several pictures back.
        t.GetAttributes()?.SetUINT32(&MF_LOW_LATENCY, 1)?;
        if let Some(m) = manager {
            t.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, m.as_raw() as usize).context("decoder cannot use the GPU")?;
        }
        let ty = MFCreateMediaType()?;
        ty.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        ty.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        ty.SetUINT64(&MF_MT_FRAME_SIZE, u64::from(w) << 32 | u64::from(h))?;
        ty.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetInputType(0, &ty, 0)?;
        set_output(&t)?;
        t.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        t.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        Ok(t)
    }
}

/// Takes the first NV12 format the decoder offers.
///
/// # Safety
/// Media Foundation has been started.
pub unsafe fn set_output(t: &IMFTransform) -> Result<()> {
    for i in 0.. {
        let Ok(ty) = t.GetOutputAvailableType(0, i) else { break };
        if ty.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12 {
            return t.SetOutputType(0, &ty, 0).context("set decoder output");
        }
    }
    bail!("decoder offers no NV12 output")
}
