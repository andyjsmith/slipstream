//! Sound travels as plain 48 kHz stereo PCM in small datagrams: 1.5 Mbit/s, no codec delay, no CPU cost.

pub const RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
/// Five milliseconds, which fits any network's packet size.
pub const FRAMES_PER_PACKET: usize = 240;
pub const SAMPLES_PER_PACKET: usize = FRAMES_PER_PACKET * CHANNELS;

pub fn encode(seq: u32, samples: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + samples.len() * 2);
    out.extend_from_slice(&seq.to_le_bytes());
    samples.iter().for_each(|s| out.extend_from_slice(&s.to_le_bytes()));
    out
}

pub fn decode(packet: &[u8]) -> Option<(u32, Vec<i16>)> {
    let (seq, body) = packet.split_first_chunk::<4>()?;
    if body.len() != SAMPLES_PER_PACKET * 2 {
        return None;
    }
    Some((u32::from_le_bytes(*seq), body.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip_and_junk() {
        let s: Vec<i16> = (0..SAMPLES_PER_PACKET as i16).map(|i| i * 50 - 9000).collect();
        assert_eq!(decode(&encode(7, &s)), Some((7, s)));
        assert_eq!(decode(&[1, 2, 3]), None);
        assert_eq!(decode(&[0; 100]), None);
    }
}
