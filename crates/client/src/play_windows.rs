//! Windows: the current output device.

use crate::sound::Shared;
use anyhow::Result;
use slip_proto::audio::{CHANNELS, RATE};
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::CloseHandle,
    Media::Audio::*,
    System::{
        Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED},
        Threading::{CreateEventW, WaitForSingleObject},
    },
};

/// Plays until nothing came for two seconds.
pub fn play(shared: &Shared) -> Result<()> {
    // SAFETY: COM calls with valid arguments; the device buffer is written within the size it was
    // requested with, and the event outlives the client that signals it.
    unsafe {
        // This thread keeps COM for its whole life.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let client: IAudioClient = all.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
        let frame = CHANNELS as u16 * 2;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: CHANNELS as u16,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * u32::from(frame),
            nBlockAlign: frame,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        // Zero asks for the shortest buffer the device allows.
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, &format, None)?;
        let ready = CreateEventW(None, false, false, None)?;
        let run = || -> Result<()> {
            client.SetEventHandle(ready)?;
            let render: IAudioRenderClient = client.GetService()?;
            let size = client.GetBufferSize()?;
            client.Start()?;
            let mut heard = Instant::now();
            while !shared.over() && heard.elapsed() < Duration::from_secs(2) {
                WaitForSingleObject(ready, 200);
                let free = size - client.GetCurrentPadding()?;
                if free == 0 {
                    continue;
                }
                let buf = render.GetBuffer(free)?;
                let out = std::slice::from_raw_parts_mut(buf.cast::<i16>(), free as usize * CHANNELS);
                if shared.jitter().pull(out) {
                    heard = Instant::now();
                }
                render.ReleaseBuffer(free, 0)?;
            }
            client.Stop()?;
            Ok(())
        };
        let r = run();
        drop(client);
        let _ = CloseHandle(ready);
        r
    }
}
