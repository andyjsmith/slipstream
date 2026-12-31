//! What the pretend USB devices have in common: USB/IP as a driver speaks it, and the requests that every device answers.

use anyhow::Result;
use std::io::Read;

pub const SUBMIT: u32 = 1;
pub const UNLINK: u32 = 2;
pub const SUBMITTED: u32 = 3;
pub const UNLINKED: u32 = 4;
/// Linux's numbers for a refused and for a withdrawn request.
pub const STALLED: i32 = -32;
pub const WITHDRAWN: i32 = -104;
/// More than this in one request is nonsense.
const MOST: usize = 1 << 20;
/// pid.codes keeps some products of this vendor free for devices that nobody can buy.
pub const VENDOR: u16 = 0x1209;

pub enum Request {
    /// `data` is what comes along for the device.
    Submit { seq: u32, endpoint: u32, incoming: bool, length: usize, packets: usize, setup: [u8; 8], data: Vec<u8> },
    Unlink { seq: u32, which: u32 },
}

pub fn read(s: &mut impl Read) -> Result<Request> {
    let mut h = [0u8; 48];
    s.read_exact(&mut h)?;
    let word = |i: usize| u32::from_be_bytes(h[i * 4..i * 4 + 4].try_into().expect("four bytes"));
    let seq = word(1);
    match word(0) {
        UNLINK => Ok(Request::Unlink { seq, which: word(5) }),
        SUBMIT => {
            let (incoming, length) = (word(3) == 1, word(6) as usize);
            let packets = Some(word(8)).filter(|n| *n != u32::MAX).unwrap_or(0) as usize;
            anyhow::ensure!(length <= MOST && packets <= 1024, "a request of {length} bytes in {packets} packets");
            let sent = if incoming { 0 } else { length };
            let mut data = vec![0; sent + packets * 16];
            s.read_exact(&mut data)?;
            data.truncate(sent);
            Ok(Request::Submit { seq, endpoint: word(4), incoming, length, packets, setup: h[40..].try_into().expect("eight bytes"), data })
        }
        other => anyhow::bail!("an unknown request {other}"),
    }
}

/// The head of an answer. What the device sends follows it.
pub fn answer(kind: u32, seq: u32, status: i32, length: usize, packets: usize) -> Vec<u8> {
    let words = [kind, seq, 0, 0, 0, status as u32, length as u32, 0, packets as u32, 0, 0, 0];
    words.iter().flat_map(|n| n.to_be_bytes()).collect()
}

/// How a device describes itself.
pub struct About {
    pub device: Vec<u8>,
    pub configuration: Vec<u8>,
    pub name: &'static str,
}

impl About {
    fn text(&self, index: u8) -> Option<Vec<u8>> {
        let t = match index {
            0 => return Some(vec![4, 3, 9, 4]),
            1 => "Slipstream",
            2 => self.name,
            3 => "1",
            _ => return None,
        };
        let b: Vec<u8> = t.encode_utf16().flat_map(u16::to_le_bytes).collect();
        Some([&[2 + b.len() as u8, 3][..], &b].concat())
    }

    /// Answers what every device is asked. None refuses it, as devices do with what they do not know.
    pub fn answer(&self, setup: [u8; 8]) -> Option<Vec<u8>> {
        let [kind, request, v0, v1, ..] = setup;
        Some(match (kind, request) {
            (0x80, 6) => match v1 {
                1 => self.device.clone(),
                2 => self.configuration.clone(),
                3 => self.text(v0)?,
                _ => return None,
            },
            // Status, configuration, and the setting of an interface
            (0x80..=0x82, 0) => vec![0, 0],
            (0x80, 8) => vec![1],
            (0x81, 10) => vec![0],
            // Clearing a halt, setting a feature, choosing the only configuration there is, and the setting of an interface
            (0x00..=0x02, 1 | 3) | (0x00, 9) | (0x01, 11) => vec![],
            _ => return None,
        })
    }
}

/// Every part of a description states its length, up to the end.
#[cfg(test)]
pub fn is_well_formed(configuration: &[u8]) -> bool {
    let mut i = 0;
    while i < configuration.len() && configuration[i] > 0 {
        i += usize::from(configuration[i]);
    }
    i == configuration.len() && usize::from(u16::from_le_bytes([configuration[2], configuration[3]])) == i
}
