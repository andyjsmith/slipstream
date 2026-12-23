//! Sends this computer's microphone to the host, while a program there records from it.

use slip_net::quinn::Connection;
use slip_proto::audio::{encode, SAMPLES_PER_PACKET};
use std::{
    sync::{atomic::{AtomicBool, AtomicU32, Ordering::Relaxed}, Arc},
    time::Duration,
};

/// Records until dropped, or until `allowed` is false.
pub struct Recorder(Arc<AtomicBool>);

impl Drop for Recorder {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

/// Every connection has one count, also when recording stops and starts again.
static NEXT: AtomicU32 = AtomicU32::new(0);

pub fn start(conn: Connection, allowed: Arc<AtomicBool>) -> Recorder {
    let over = Arc::new(AtomicBool::new(false));
    let (stop, closed) = (over.clone(), conn.clone());
    let done = move || stop.load(Relaxed) || !allowed.load(Relaxed) || closed.close_reason().is_some();
    let still = done.clone();
    let mut waiting: Vec<i16> = Vec::with_capacity(SAMPLES_PER_PACKET * 4);
    let mut send = move |samples: &[i16]| {
        waiting.extend_from_slice(samples);
        while waiting.len() >= SAMPLES_PER_PACKET && !still() {
            let packet: Vec<i16> = waiting.drain(..SAMPLES_PER_PACKET).collect();
            let _ = conn.send_datagram(encode(NEXT.fetch_add(1, Relaxed), &packet).into());
        }
    };
    let run = move || {
        let mut complained = false;
        while !done() {
            if let Err(e) = crate::record::record(&mut send, &done) {
                if !std::mem::replace(&mut complained, true) {
                    eprintln!("cannot use the microphone: {e:#}");
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    };
    if let Err(e) = std::thread::Builder::new().name("microphone".into()).spawn(run) {
        eprintln!("no microphone: {e}");
    }
    Recorder(over)
}

/// Turns what a device records into 48 kHz stereo.
#[cfg(any(not(windows), test))]
pub(crate) struct Converter {
    channels: usize,
    /// Input frames for one output frame.
    step: f64,
    /// Where the next output frame lies, counted from the last frame of the previous call.
    at: f64,
    last: [f32; 2],
}

#[cfg(any(not(windows), test))]
impl Converter {
    pub(crate) fn new(channels: u16, rate: u32) -> Self {
        Self { channels: usize::from(channels.max(1)), step: f64::from(rate) / f64::from(slip_proto::audio::RATE), at: 1.0, last: [0.0; 2] }
    }

    pub(crate) fn convert(&mut self, input: &[f32]) -> Vec<i16> {
        let count = input.len() / self.channels;
        let frame = |i: usize| -> [f32; 2] {
            if i == 0 {
                return self.last;
            }
            let f = &input[(i - 1) * self.channels..];
            // One microphone goes to both sides. Of more than two, the first two count.
            [f[0], if self.channels > 1 { f[1] } else { f[0] }]
        };
        let mut out = Vec::with_capacity((count as f64 / self.step) as usize * 2 + 2);
        while self.at < count as f64 || (self.at == count as f64 && count > 0) {
            let (i, part) = (self.at as usize, self.at.fract() as f32);
            let (a, b) = (frame(i), if part > 0.0 { frame(i + 1) } else { frame(i) });
            out.extend((0..2).map(|c| ((a[c] + (b[c] - a[c]) * part).clamp(-1.0, 1.0) * 32767.0) as i16));
            self.at += self.step;
        }
        if count > 0 {
            self.last = frame(count);
            self.at -= count as f64;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_rates_and_channels() {
        // Already right: nothing changes, wherever the pieces are cut.
        let mut same = Converter::new(2, 48_000);
        let all: Vec<f32> = (0..200).map(|i| i as f32 / 400.0).collect();
        let out: Vec<i16> = [&all[..60], &all[60..62], &all[62..]].iter().flat_map(|p| same.convert(p)).collect();
        assert_eq!(out, all.iter().map(|v| (v * 32767.0) as i16).collect::<Vec<_>>());
        // One second of a rising line from a mono microphone at 44.1 kHz, in uneven pieces.
        let mut c = Converter::new(1, 44_100);
        let line: Vec<f32> = (0..44_100).map(|i| i as f32 / 44_100.0).collect();
        let out: Vec<i16> = line.chunks(441 + 7).flat_map(|p| c.convert(p)).collect();
        assert!((95_990..=96_002).contains(&out.len()), "{}", out.len());
        assert!(out.chunks(2).all(|f| f[0] == f[1]) && out.windows(3).all(|w| w[2] >= w[0] && w[2] - w[0] <= 2));
    }
}
