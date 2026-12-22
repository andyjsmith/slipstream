//! Evens out sound packets that arrive early, late, or not at all.

use slip_proto::audio::{RATE, SAMPLES_PER_PACKET};
use std::collections::VecDeque;

const fn ms(n: usize) -> usize {
    RATE as usize / 1000 * 2 * n
}
/// Sound held back before playing starts, to cover uneven arrival.
const START: usize = ms(25);
/// More than this is only delay, for example after the network stalled or because the clocks differ.
const MOST: usize = ms(70);

#[derive(Default)]
pub struct Jitter {
    samples: VecDeque<i16>,
    next: Option<u32>,
    playing: bool,
}

impl Jitter {
    pub fn push(&mut self, seq: u32, samples: &[i16]) {
        let ahead = self.next.map_or(0, |n| seq.wrapping_sub(n) as i32);
        if (-50..0).contains(&ahead) {
            return; // late or repeated
        }
        // A few missing packets become silence, which keeps the timing. A long gap is a pause.
        if (1..=6).contains(&ahead) {
            self.samples.extend(std::iter::repeat_n(0, ahead as usize * SAMPLES_PER_PACKET));
        }
        self.next = Some(seq.wrapping_add(1));
        self.samples.extend(samples);
        if self.samples.len() > MOST {
            self.samples.drain(..self.samples.len() - START);
        }
    }

    /// Fills `out`, with silence where there is nothing to play. Returns whether there was sound.
    pub fn pull(&mut self, out: &mut [i16]) -> bool {
        self.playing |= self.samples.len() >= START;
        let n = if self.playing { out.len().min(self.samples.len()) } else { 0 };
        for (o, s) in out.iter_mut().zip(self.samples.drain(..n)) {
            *o = s;
        }
        out[n..].fill(0);
        self.playing &= n == out.len();
        n > 0
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(v: i16) -> Vec<i16> {
        vec![v; SAMPLES_PER_PACKET]
    }

    #[test]
    fn waits_then_plays_in_order_and_fills_gaps() {
        let mut j = Jitter::default();
        let mut out = packet(9);
        j.push(1, &packet(1));
        assert!(!j.pull(&mut out));
        assert_eq!(out, packet(0));
        j.push(2, &packet(2));
        j.push(4, &packet(4));
        j.push(3, &packet(3)); // too late: its place is silent
        j.push(5, &packet(5));
        for want in [1, 2, 0, 4, 5] {
            assert!(j.pull(&mut out));
            assert_eq!(out, packet(want));
        }
        assert!(!j.pull(&mut out) && j.is_empty());
    }

    #[test]
    fn delay_stays_bounded() {
        let mut j = Jitter::default();
        (0..100).for_each(|i| j.push(i, &packet(i as i16)));
        assert!(j.samples.len() <= MOST);
        // A pause on the host leaves a big gap in the numbers, which must not become silence.
        let before = j.samples.len();
        j.push(5000, &packet(1));
        assert_eq!(j.samples.len(), before + SAMPLES_PER_PACKET);
    }
}
