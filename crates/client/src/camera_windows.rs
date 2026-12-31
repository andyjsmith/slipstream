//! Windows: cameras by way of Media Foundation.

use super::{Kind, Native};
use anyhow::{Context, Result};
use slip_proto::CameraMode;
use windows::{
    core::{GUID, PWSTR},
    Win32::{Media::MediaFoundation::*, System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED}},
};

const STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

fn all() -> Result<Vec<(String, IMFActivate)>> {
    // SAFETY: ordinary COM calls. The list and the names are freed after their last use.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
        let mut a = None;
        MFCreateAttributes(&mut a, 1)?;
        let a = a.context("no attributes")?;
        a.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)?;
        let (mut list, mut count) = (std::ptr::null_mut(), 0);
        MFEnumDeviceSources(&a, &mut list, &mut count)?;
        let found = (0..count as usize).filter_map(|i| {
            let device = (*list.add(i)).take()?;
            let (mut name, mut length) = (PWSTR::null(), 0);
            device.GetAllocatedString(&MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, &mut name, &mut length).ok()?;
            let text = name.to_string().ok();
            CoTaskMemFree(Some(name.0.cast()));
            Some((text?, device))
        }).collect();
        CoTaskMemFree(Some(list.cast()));
        Ok(found)
    }
}

pub fn list() -> Vec<String> {
    all().unwrap_or_default().into_iter().map(|c| c.0).collect()
}

/// Turns the camera off when dropped.
struct Source(IMFMediaSource);
impl Drop for Source {
    fn drop(&mut self) {
        // SAFETY: nobody uses it anymore.
        let _ = unsafe { self.0.Shutdown() };
    }
}

fn open(name: &str) -> Result<(Source, IMFSourceReader)> {
    let device = all()?.into_iter().find(|c| c.0 == name).context("it is not connected")?.1;
    // SAFETY: ordinary COM calls.
    unsafe {
        let source = Source(device.ActivateObject().context("it cannot be used")?);
        let reader = MFCreateSourceReaderFromMediaSource(&source.0, None).context("it cannot be used")?;
        Ok((source, reader))
    }
}

fn kind(format: GUID) -> Option<Kind> {
    [(MFVideoFormat_MJPG, Kind::Jpeg), (MFVideoFormat_NV12, Kind::Nv12), (MFVideoFormat_YUY2, Kind::Yuyv)].into_iter().find(|k| k.0 == format).map(|k| k.1)
}

/// What the reader can deliver without converting anything.
fn natives(r: &IMFSourceReader) -> impl Iterator<Item = (Native, IMFMediaType)> + '_ {
    // SAFETY: ordinary COM calls.
    (0..1000).map_while(|i| unsafe { r.GetNativeMediaType(STREAM, i) }.ok()).filter_map(|t| unsafe {
        let kind = kind(t.GetGUID(&MF_MT_SUBTYPE).ok()?)?;
        let (size, rate) = (t.GetUINT64(&MF_MT_FRAME_SIZE).ok()?, t.GetUINT64(&MF_MT_FRAME_RATE).ok()?);
        let (times, per) = ((rate >> 32) as u32, (rate as u32).max(1));
        Some((Native { mode: CameraMode { width: (size >> 32) as u32, height: size as u32, fps: times.saturating_add(per / 2) / per }, kind }, t))
    })
}

pub fn look(name: &str) -> Result<Vec<Native>> {
    let (_source, reader) = open(name)?;
    let all = natives(&reader).map(|n| n.0).collect();
    Ok(all)
}

/// Passes on pictures as the camera makes them, until `done`.
pub fn film(name: &str, n: &Native, send: &mut dyn FnMut(&[u8]), done: &dyn Fn() -> bool) -> Result<()> {
    let (_source, reader) = open(name)?;
    let format = natives(&reader).find(|x| x.0 == *n).context("it no longer has this size")?.1;
    // SAFETY: ordinary COM calls; the buffer is locked while it is read.
    unsafe {
        reader.SetCurrentMediaType(STREAM, None, &format).context("it refuses this size")?;
        while !done() {
            let (mut flags, mut sample) = (0, None);
            reader.ReadSample(STREAM, 0, None, Some(&mut flags), None, Some(&mut sample)).context("it stopped, perhaps because another program uses it")?;
            anyhow::ensure!(flags & (MF_SOURCE_READERF_ERROR.0 | MF_SOURCE_READERF_ENDOFSTREAM.0) as u32 == 0, "it went away");
            let Some(sample) = sample else { continue };
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut length) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut length))?;
            send(std::slice::from_raw_parts(data, length as usize));
            buffer.Unlock()?;
        }
    }
    Ok(())
}
