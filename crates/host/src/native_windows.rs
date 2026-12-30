//! What the host needs from Windows besides the desktop itself: a clock, sound and process settings.

use anyhow::Result;
use slip_proto::audio::{CHANNELS, RATE};
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::CloseHandle,
    Media::{timeBeginPeriod, Audio::{Endpoints::IAudioEndpointVolume, *}},
    System::{
        Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED},
        Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
        Threading::*,
    },
    UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
};

/// Settings for the whole process. All are improvements that may fail harmlessly on older systems.
pub fn prepare() {
    // SAFETY: plain calls with valid, correctly sized arguments.
    unsafe {
        // Without this, sizes and mouse positions would be in scaled units.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // Waits are rounded up to 15.6 ms by default, about a whole frame.
        timeBeginPeriod(1);
        let s = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION | PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: 0,
        };
        let _ = SetProcessInformation(
            GetCurrentProcess(), ProcessPowerThrottling, (&raw const s).cast(), size_of_val(&s) as u32,
        );
    }
}

/// Converts a reading of the performance counter to microseconds.
pub fn counter_us(ticks: i64) -> u64 {
    static FREQUENCY: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    let f = *FREQUENCY.get_or_init(|| {
        let mut f = 0;
        // SAFETY: writes to a valid integer; cannot fail on any supported Windows.
        let _ = unsafe { QueryPerformanceFrequency(&mut f) };
        f.max(1)
    });
    (i128::from(ticks.max(0)) * 1_000_000 / i128::from(f)) as u64
}

pub fn monotonic_us() -> u64 {
    let mut t = 0;
    // SAFETY: writes to a valid integer.
    let _ = unsafe { QueryPerformanceCounter(&mut t) };
    counter_us(t)
}

/// Silences the computer's own speakers, or lets them play again. What is played can still be recorded.
/// False if they were like that already.
pub fn mute(on: bool) -> Result<bool> {
    // SAFETY: COM calls with valid arguments. Initializing twice does no harm.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let volume: IAudioEndpointVolume = all.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
        if volume.GetMute()?.as_bool() == on {
            return Ok(false);
        }
        volume.SetMute(on, std::ptr::null())?;
    }
    Ok(true)
}

/// Passes on whatever the default sound output plays, as interleaved 48 kHz stereo. Never returns.
pub fn audio<F: FnMut(&[i16])>(mut on_samples: F) -> Result<()> {
    // SAFETY: no preconditions; this thread keeps COM for its whole life.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let mut complained = false;
    loop {
        match record(&mut on_samples) {
            Ok(()) => complained = false,
            Err(e) => {
                if !std::mem::replace(&mut complained, true) {
                    eprintln!("no sound until there is a working output device: {e:#}");
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    }
}

/// Records until another output becomes the default one.
fn record(on_samples: &mut impl FnMut(&[i16])) -> Result<()> {
    // SAFETY: COM calls with valid arguments. Each buffer is read within the size reported with it and
    // before it is released, and the event outlives the client that signals it.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let default = || -> Result<(IMMDevice, String)> {
            let d = all.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let id = d.GetId()?;
            let name = id.to_string();
            CoTaskMemFree(Some(id.0.cast()));
            Ok((d, name?))
        };
        let (device, name) = default()?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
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
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, &format, None)?;
        let ready = CreateEventW(None, false, false, None)?;
        let mut run = || -> Result<()> {
            client.SetEventHandle(ready)?;
            let capture: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            let mut checked = Instant::now();
            loop {
                WaitForSingleObject(ready, 100);
                while capture.GetNextPacketSize()? > 0 {
                    let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                    capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                    let n = frames as usize * CHANNELS;
                    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                        on_samples(&vec![0; n]);
                    } else {
                        on_samples(std::slice::from_raw_parts(data.cast(), n));
                    }
                    capture.ReleaseBuffer(frames)?;
                }
                if checked.elapsed() > Duration::from_secs(2) {
                    checked = Instant::now();
                    if default()?.1 != name {
                        return Ok(());
                    }
                }
            }
        };
        let r = run();
        drop(client);
        let _ = CloseHandle(ready);
        r
    }
}
