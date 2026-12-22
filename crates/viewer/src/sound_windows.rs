//! Plays the host's sound through the current Windows output device.

use crate::jitter::Jitter;
use anyhow::Result;
use slip_proto::audio::{CHANNELS, RATE};
use std::{
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::CloseHandle,
    Media::Audio::*,
    System::{
        Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED},
        Threading::{CreateEventW, WaitForSingleObject},
    },
};

type Shared = Arc<(Mutex<Jitter>, Condvar)>;

pub struct Player(Shared);

/// Starts the thread that plays. It ends with the program and holds nothing that needs tidying up.
pub fn start() -> Player {
    let shared = Shared::default();
    let s = shared.clone();
    if let Err(e) = std::thread::Builder::new().name("sound".into()).spawn(move || play_forever(&s)) {
        eprintln!("no sound: {e}");
    }
    Player(shared)
}

impl Player {
    /// Plays sound from a connection until it closes.
    pub async fn feed(&self, conn: &slip_net::quinn::Connection) {
        // Every host counts its packets from its own start.
        *self.0 .0.lock().unwrap_or_else(|e| e.into_inner()) = Jitter::default();
        while let Ok(d) = conn.read_datagram().await {
            if let Some((seq, samples)) = slip_proto::audio::decode(&d) {
                self.0 .0.lock().unwrap_or_else(|e| e.into_inner()).push(seq, &samples);
                self.0 .1.notify_one();
            }
        }
    }
}

fn play_forever(shared: &Shared) {
    // SAFETY: no preconditions; this thread keeps COM for its whole life.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let mut complained = false;
    loop {
        let wait = shared.1.wait_while(shared.0.lock().unwrap_or_else(|e| e.into_inner()), |j| j.is_empty());
        drop(wait);
        // The device is open only while there is something to hear: an open one keeps the PC awake,
        // and reopening picks up a newly plugged-in headset.
        match play(shared) {
            Ok(()) => complained = false,
            Err(e) => {
                if !std::mem::replace(&mut complained, true) {
                    eprintln!("cannot play sound: {e:#}");
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

fn play(shared: &Shared) -> Result<()> {
    // SAFETY: COM calls with valid arguments; the device buffer is written within the size it was
    // requested with, and the event outlives the client that signals it.
    unsafe {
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
            while heard.elapsed() < Duration::from_secs(2) {
                WaitForSingleObject(ready, 200);
                let free = size - client.GetCurrentPadding()?;
                if free == 0 {
                    continue;
                }
                let buf = render.GetBuffer(free)?;
                let out = std::slice::from_raw_parts_mut(buf.cast::<i16>(), free as usize * CHANNELS);
                if shared.0.lock().unwrap_or_else(|e| e.into_inner()).pull(out) {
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
