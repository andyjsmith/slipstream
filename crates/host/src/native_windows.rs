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

/// The computer's own speakers, which are silent while a viewer has the sound.
pub mod speakers {
    use super::*;
    use anyhow::Context;
    use std::{path::PathBuf, sync::{Mutex, MutexGuard}};
    use windows::core::HSTRING;

    /// An output as it was before. The level is kept too: it can change with the viewer's volume keys, and some speakers
    /// lose it when they are silenced.
    #[derive(Debug, Clone, PartialEq)]
    pub(super) struct Output {
        pub id: String,
        pub level: f32,
        pub muted: bool,
    }

    /// Those that we silenced. The one in use can be another one afterward, such as when those of monitors go away with
    /// them. None while they may play.
    static SILENCED: Mutex<Option<Vec<Output>>> = Mutex::new(None);

    fn silenced() -> MutexGuard<'static, Option<Vec<Output>>> {
        SILENCED.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The same list for the next host, in case this one is stopped before it can put them back.
    fn note() -> PathBuf {
        crate::service::data_dir().join("speakers")
    }

    pub(super) fn to_text(all: &[Output]) -> String {
        all.iter().map(|o| format!("{} {} {}\n", o.level, o.muted, o.id)).collect()
    }

    pub(super) fn from_text(text: &str) -> Vec<Output> {
        let one = |l: &str| {
            let mut p = l.splitn(3, ' ');
            let level = p.next()?.parse().ok().filter(|l| (0.0..=1.0).contains(l))?;
            Some(Output { level, muted: p.next()?.parse().ok()?, id: p.next()?.into() })
        };
        text.lines().filter_map(one).collect()
    }

    fn write(all: &[Output]) {
        let r = if all.is_empty() { std::fs::remove_file(note()) } else { std::fs::write(note(), to_text(all)) };
        if let Err(e) = r.or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }) {
            eprintln!("cannot note which speakers are silent: {e}");
        }
    }

    fn left_silent() -> Vec<Output> {
        std::fs::read_to_string(note()).map(|t| from_text(&t)).unwrap_or_default()
    }

    fn outputs() -> Result<IMMDeviceEnumerator> {
        // SAFETY: plain COM calls. Initializing twice does no harm.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            Ok(CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?)
        }
    }

    /// Silences the output in use. What is played can still be recorded.
    pub fn silence() {
        silenced().get_or_insert_with(left_silent);
        follow();
    }

    /// Silences the output that is in use now, if the one before is silent.
    pub fn follow() {
        let mut all = silenced();
        let Some(all) = all.as_mut() else { return };
        // Without speakers there is nothing to do.
        let _ = (|| -> Result<()> {
            // SAFETY: COM calls with valid arguments; the ID is freed once.
            unsafe {
                let device = outputs()?.GetDefaultAudioEndpoint(eRender, eConsole)?;
                let id = device.GetId()?;
                let text = id.to_string();
                CoTaskMemFree(Some(id.0.cast()));
                let id = text?;
                let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
                if !all.iter().any(|o| o.id == id) {
                    all.push(Output { id, level: volume.GetMasterVolumeLevelScalar()?, muted: volume.GetMute()?.as_bool() });
                    write(all);
                }
                volume.SetMute(true, std::ptr::null())?;
            }
            Ok(())
        })();
    }

    /// Keeps this output silent if it should be. Volume keys and programs can turn it back on at any time.
    pub fn stay_silent(volume: &IAudioEndpointVolume) {
        // SAFETY: COM calls with valid arguments.
        unsafe {
            if volume.GetMute().is_ok_and(|m| !m.as_bool()) && silenced().is_some() {
                let _ = volume.SetMute(true, std::ptr::null());
            }
        }
    }

    /// Puts the outputs back as they were. Those of monitors take a moment to return.
    pub fn restore() {
        let Some(all) = silenced().take().or_else(|| Some(left_silent())).filter(|all| !all.is_empty()) else { return };
        let left = put_back(all.clone());
        write(&left);
        std::thread::spawn(move || {
            // Once more for all, in case that something else changes them while the monitors come back.
            let (start, mut left, mut again) = (Instant::now(), left, true);
            while again || !left.is_empty() && start.elapsed() < Duration::from_secs(60) {
                std::thread::sleep(Duration::from_millis(1500));
                let mut now = silenced();
                // A viewer that came back has the rest, too.
                if let Some(now) = now.as_mut() {
                    left.retain(|o| !now.iter().any(|n| n.id == o.id));
                    now.append(&mut left);
                    write(now);
                    return;
                }
                left = put_back(if std::mem::take(&mut again) { all.clone() } else { left });
                write(&left);
            }
        });
    }

    /// Returns those that are not there.
    fn put_back(mut all: Vec<Output>) -> Vec<Output> {
        all.retain(|o| {
            let r = (|| -> Result<()> {
                // SAFETY: COM calls with valid arguments; the string outlives the call.
                unsafe {
                    let device = outputs()?.GetDevice(&HSTRING::from(o.id.as_str())).context("it is gone")?;
                    let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
                    volume.SetMute(o.muted, std::ptr::null())?;
                    // After that, because some speakers start over from nothing.
                    volume.SetMasterVolumeLevelScalar(o.level, std::ptr::null())?;
                }
                Ok(())
            })();
            r.is_err()
        });
        all
    }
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
        speakers::follow();
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let volume: Option<IAudioEndpointVolume> = device.Activate(CLSCTX_ALL, None).ok();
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
                volume.iter().for_each(speakers::stay_silent);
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

#[cfg(test)]
mod tests {
    use super::speakers::*;

    #[test]
    fn speakers_are_noted_and_read_back() {
        let all = vec![Output { id: "{0.0.0.00000000}.{a b}".into(), level: 0.37, muted: false }, Output { id: "x".into(), level: 1.0, muted: true }];
        assert_eq!(from_text(&to_text(&all)), all);
        assert_eq!(from_text("7 false loud\nbroken\n0.5 maybe x\n"), vec![]);
    }
}
