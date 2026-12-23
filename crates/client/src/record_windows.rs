//! Windows: the current input device.

use anyhow::Result;
use slip_proto::audio::{CHANNELS, RATE};
use windows::Win32::{
    Foundation::CloseHandle,
    Media::Audio::*,
    System::{
        Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED},
        Threading::{CreateEventW, WaitForSingleObject},
    },
};

/// Passes on 48 kHz stereo until `done`.
pub fn record(send: &mut dyn FnMut(&[i16]), done: &dyn Fn() -> bool) -> Result<()> {
    // SAFETY: COM calls with valid arguments; the device's buffer is read within the size it reports, before it is given
    // back, and the event outlives the client that signals it.
    unsafe {
        // This thread keeps COM for its whole life.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let client: IAudioClient = all.GetDefaultAudioEndpoint(eCapture, eConsole)?.Activate(CLSCTX_ALL, None)?;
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
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, &format, None)?;
        let ready = CreateEventW(None, false, false, None)?;
        let mut run = || -> Result<()> {
            client.SetEventHandle(ready)?;
            let capture: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            while !done() {
                WaitForSingleObject(ready, 200);
                while capture.GetNextPacketSize()? > 0 {
                    let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                    capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                    let count = frames as usize * CHANNELS;
                    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                        send(&vec![0; count]);
                    } else {
                        send(std::slice::from_raw_parts(data.cast::<i16>(), count));
                    }
                    capture.ReleaseBuffer(frames)?;
                }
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
