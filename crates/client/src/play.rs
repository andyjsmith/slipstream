//! Linux and macOS: the current output device.

use crate::sound::Shared;
use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use slip_proto::audio::{CHANNELS, RATE};
use std::{
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

/// Why a stream stopped. Devices also report things that do not stop it, such as a buffer that came too late.
#[derive(Default)]
pub struct Failed(OnceLock<String>);

impl Failed {
    pub fn note(&self, e: &cpal::Error) {
        use cpal::ErrorKind::{DeviceChanged, RealtimeDenied, Xrun};
        if !matches!(e.kind(), DeviceChanged | RealtimeDenied | Xrun) {
            let _ = self.0.set(e.to_string());
        }
    }

    pub fn check(&self) -> Result<()> {
        self.0.get().map_or(Ok(()), |why| Err(anyhow::anyhow!("the device stopped: {why}")))
    }
}

/// Plays until nothing came for two seconds.
pub fn play(shared: &Shared) -> Result<()> {
    let device = cpal::default_host().default_output_device().context("no output device")?;
    let config = |buffer_size| cpal::StreamConfig { channels: CHANNELS as u16, sample_rate: RATE, buffer_size };
    let heard = Arc::new(Mutex::new(Instant::now()));
    let failed = Arc::new(Failed::default());
    let open = |c: cpal::StreamConfig| {
        let (shared, heard, failed) = (shared.clone(), heard.clone(), failed.clone());
        device.build_output_stream(
            c,
            move |out: &mut [i16], _: &_| {
                if shared.jitter().pull(out) {
                    *heard.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                }
            },
            move |e| failed.note(&e),
            None,
        )
    };
    // Ten milliseconds, or what the device insists on.
    let stream = open(config(cpal::BufferSize::Fixed(RATE / 100))).or_else(|_| open(config(cpal::BufferSize::Default)))?;
    stream.play()?;
    while !shared.over() && heard.lock().unwrap_or_else(|e| e.into_inner()).elapsed() < Duration::from_secs(2) {
        failed.check()?;
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}
