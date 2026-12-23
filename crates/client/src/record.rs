//! Linux and macOS: the current input device.

use crate::microphone::Converter;
use anyhow::{Context, Result};
use cpal::{traits::{DeviceTrait, HostTrait, StreamTrait}, SampleFormat};
use std::{
    sync::{atomic::{AtomicBool, Ordering::Relaxed}, mpsc, Arc},
    time::Duration,
};

/// Passes on 48 kHz stereo until `done`.
pub fn record(send: &mut dyn FnMut(&[i16]), done: &dyn Fn() -> bool) -> Result<()> {
    let device = cpal::default_host().default_input_device().context("no input device")?;
    let own = device.default_input_config()?;
    let mut convert = Converter::new(own.channels(), own.sample_rate());
    let failed = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel::<Vec<f32>>();
    let open = |size| {
        let c = cpal::StreamConfig { channels: own.channels(), sample_rate: own.sample_rate(), buffer_size: size };
        let on_error = { let f = failed.clone(); move |_| f.store(true, Relaxed) };
        macro_rules! stream {
            ($kind:ty, $to:expr) => {{
                let tx = tx.clone();
                device.build_input_stream(c, move |s: &[$kind], _: &_| drop(tx.send(s.iter().map($to).collect())), on_error, None)
            }};
        }
        match own.sample_format() {
            SampleFormat::I16 => stream!(i16, |v| f32::from(*v) / 32768.0),
            SampleFormat::I32 => stream!(i32, |v| *v as f32 / 2_147_483_648.0),
            SampleFormat::U8 => stream!(u8, |v| (f32::from(*v) - 128.0) / 128.0),
            _ => stream!(f32, |v| *v),
        }
    };
    // Ten milliseconds, or what the device insists on.
    let stream = open(cpal::BufferSize::Fixed(own.sample_rate() / 100)).or_else(|_| open(cpal::BufferSize::Default))?;
    stream.play()?;
    while !done() {
        anyhow::ensure!(!failed.load(Relaxed), "the input device went away");
        if let Ok(samples) = rx.recv_timeout(Duration::from_millis(100)) {
            send(&convert.convert(&samples));
        }
    }
    Ok(())
}
