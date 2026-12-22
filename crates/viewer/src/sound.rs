//! Linux and macOS: plays the host's sound through the current output device.

use crate::jitter::Jitter;
use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use slip_proto::audio::{CHANNELS, RATE};
use std::{
    sync::{atomic::{AtomicBool, Ordering::Relaxed}, Arc, Condvar, Mutex},
    time::{Duration, Instant},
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
    let mut complained = false;
    loop {
        drop(shared.1.wait_while(shared.0.lock().unwrap_or_else(|e| e.into_inner()), |j| j.is_empty()));
        // The device is open only while there is something to hear, and reopening picks up a newly plugged-in headset.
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
    let device = cpal::default_host().default_output_device().context("no output device")?;
    let config = |buffer_size| cpal::StreamConfig { channels: CHANNELS as u16, sample_rate: RATE, buffer_size };
    let heard = Arc::new(Mutex::new(Instant::now()));
    let failed = Arc::new(AtomicBool::new(false));
    let open = |c: cpal::StreamConfig| {
        let (shared, heard, failed) = (shared.clone(), heard.clone(), failed.clone());
        device.build_output_stream(
            c,
            move |out: &mut [i16], _: &_| {
                if shared.0.lock().unwrap_or_else(|e| e.into_inner()).pull(out) {
                    *heard.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                }
            },
            move |_| failed.store(true, Relaxed),
            None,
        )
    };
    // Ten milliseconds, or what the device insists on.
    let stream = open(config(cpal::BufferSize::Fixed(RATE / 100))).or_else(|_| open(config(cpal::BufferSize::Default)))?;
    stream.play()?;
    while heard.lock().unwrap_or_else(|e| e.into_inner()).elapsed() < Duration::from_secs(2) {
        anyhow::ensure!(!failed.load(Relaxed), "the output device went away");
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}
