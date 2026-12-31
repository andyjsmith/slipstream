//! A microphone for Windows, which only lets signed drivers add one. But it knows USB microphones, so this is one: a device
//! of USB's audio class 1.0 with 48 kHz stereo, on a wire that speaks USB/IP.

use crate::{devices::Microphone, usb_wire::{answer, read, About, Request, STALLED, SUBMITTED, UNLINKED, VENDOR, WITHDRAWN}};
use anyhow::Result;
use slip_proto::UsbDevice;
use std::{
    collections::VecDeque,
    io::Write,
    net::{Shutdown, TcpStream},
    sync::mpsc::{sync_channel, RecvTimeoutError},
    time::{Duration, Instant},
};

/// Full speed, with one packet each millisecond.
#[cfg_attr(not(windows), allow(dead_code))]
pub const DEVICE: UsbDevice = UsbDevice { speed: 2, id: 1 << 16 | 2 };
/// 48 samples of two channels.
const PACKET: usize = 192;
const PRODUCT: u16 = 0x0001;

fn device() -> Vec<u8> {
    let ([v0, v1], [p0, p1]) = (VENDOR.to_le_bytes(), PRODUCT.to_le_bytes());
    vec![18, 1, 0, 2, 0, 0, 0, 64, v0, v1, p0, p1, 0, 1, 1, 2, 3, 1]
}

fn configuration() -> Vec<u8> {
    let parts: [&[u8]; 11] = [
        // Interface 0 says what there is: a microphone that leads to the computer.
        &[9, 4, 0, 0, 0, 1, 1, 0, 0],
        &[9, 0x24, 1, 0, 1, 30, 0, 1, 1],
        &[12, 0x24, 2, 1, 1, 2, 0, 2, 3, 0, 0, 0],
        &[9, 0x24, 3, 2, 1, 1, 0, 1, 0],
        // Interface 1 has two settings: silent, and sending.
        &[9, 4, 1, 0, 0, 1, 2, 0, 0],
        &[9, 4, 1, 1, 1, 1, 2, 0, 0],
        &[7, 0x24, 1, 2, 1, 1, 0],
        // Two channels of 16 bits at one rate, 48000.
        &[11, 0x24, 2, 1, 2, 2, 16, 1, 0x80, 0xbb, 0],
        &[9, 5, 0x81, 5, PACKET as u8, 0, 1, 0, 0],
        &[7, 0x25, 1, 0, 0, 0, 0],
        &[],
    ];
    let body = parts.concat();
    let [l0, l1] = (9 + body.len() as u16).to_le_bytes();
    [&[9, 2, l0, l1, 2, 1, 0, 0x80, 50][..], &body].concat()
}

fn about() -> About {
    About { device: device(), configuration: configuration(), name: "Slipstream microphone" }
}

/// What the device is set to.
#[derive(Default)]
struct State {
    sending: bool,
}

impl State {
    /// Answers a request about the device itself. None refuses it, as devices do with what they do not know.
    fn control(&mut self, setup: [u8; 8]) -> Option<Vec<u8>> {
        let [kind, request, v0, _, index, _, l0, l1] = setup;
        let mut answer = about().answer(setup)?;
        match (kind, request) {
            (0x81, 10) => answer = vec![u8::from(index == 1 && self.sending)],
            (0x01, 11) if index == 1 => self.sending = v0 == 1,
            (0x00, 9) => self.sending = false,
            _ => {}
        }
        answer.truncate(u16::from_le_bytes([l0, l1]).into());
        Some(answer)
    }
}

/// Is the microphone until the viewer no longer shares one, or the driver lets go of it.
pub fn run(mut driver: TcpStream, m: &Microphone) -> Result<()> {
    let mut from = driver.try_clone()?;
    let (tx, requests) = sync_channel(64);
    let reader = std::thread::Builder::new().name("microphone in".into()).spawn(move || {
        while let Ok(r) = read(&mut from) {
            if tx.send(r).is_err() {
                break;
            }
        }
    })?;
    let mut state = State::default();
    // Requests for sound, and when the last of it has been recorded.
    let mut waiting: VecDeque<(u32, usize, Instant)> = VecDeque::new();
    let r = loop {
        if !m.is_offered() {
            break Ok(());
        }
        let now = Instant::now();
        if let Some((seq, packets, _)) = waiting.pop_front_if(|w| w.2 <= now) {
            let mut samples = vec![0i16; packets * PACKET / 2];
            m.pull(&mut samples);
            let mut b = answer(SUBMITTED, seq, 0, packets * PACKET, packets);
            b.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
            b.extend((0..packets).flat_map(|i| [i * PACKET, PACKET, PACKET, 0]).flat_map(|n| (n as u32).to_be_bytes()));
            if let Err(e) = driver.write_all(&b) {
                break Err(e.into());
            }
            continue;
        }
        let patience = waiting.front().map_or(Duration::from_millis(200), |w| w.2 - now);
        let b = match requests.recv_timeout(patience) {
            Ok(Request::Submit { seq, endpoint: 1.., incoming: true, packets, length, .. }) if packets * PACKET <= length && packets > 0 => {
                let begin = waiting.back().map_or(now, |w| w.2).max(now);
                waiting.push_back((seq, packets, begin + Duration::from_millis(packets as u64)));
                continue;
            }
            Ok(Request::Submit { seq, endpoint: 1.., packets, .. }) => answer(SUBMITTED, seq, STALLED, 0, packets),
            Ok(Request::Submit { seq, incoming, length, setup, .. }) => match state.control(setup) {
                Some(mut data) => {
                    m.set_recording(state.sending);
                    data.truncate(length);
                    let mut b = answer(SUBMITTED, seq, 0, if incoming { data.len() } else { length }, 0);
                    b.extend(data);
                    b
                }
                None => answer(SUBMITTED, seq, STALLED, 0, 0),
            },
            Ok(Request::Unlink { seq, which }) => {
                let before = waiting.len();
                waiting.retain(|w| w.0 != which);
                answer(UNLINKED, seq, if waiting.len() < before { WITHDRAWN } else { 0 }, 0, 0)
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break Err(anyhow::anyhow!("the driver let go of it")),
        };
        if let Err(e) = driver.write_all(&b) {
            break Err(e.into());
        }
    };
    let _ = driver.shutdown(Shutdown::Both);
    drop(requests);
    let _ = reader.join();
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb_wire::{is_well_formed, SUBMIT, UNLINK};
    use std::{io::Read, net::TcpListener};

    fn submit(seq: u32, endpoint: u32, incoming: bool, length: usize, packets: usize, setup: [u8; 8]) -> Vec<u8> {
        let words = [SUBMIT, seq, 0x10002, u32::from(incoming), endpoint, 0, length as u32, 0, packets as u32, 1];
        let mut b: Vec<u8> = words.iter().flat_map(|n| n.to_be_bytes()).collect();
        b.extend(setup);
        b.resize(b.len() + packets * 16, 0);
        b
    }

    #[test]
    fn describes_itself() {
        let c = configuration();
        assert!(is_well_formed(&c) && device().len() == 18);
        let mut s = State::default();
        assert_eq!(s.control([0x80, 6, 0, 2, 0, 0, 9, 0]).unwrap(), c[..9]);
        assert_eq!(s.control([0x80, 6, 0, 0x22, 0, 0, 9, 0]), None);
        assert_eq!(s.control([0x81, 10, 0, 0, 1, 0, 1, 0]), Some(vec![0]));
        assert_eq!(s.control([1, 11, 1, 0, 1, 0, 0, 0]), Some(vec![]));
        assert_eq!(s.control([0x81, 10, 0, 0, 1, 0, 1, 0]), Some(vec![1]));
    }

    #[test]
    fn sends_sound_in_time() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let driver = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let ours = l.accept().unwrap().0;
        for s in [&driver, &ours] {
            s.set_nodelay(true).unwrap();
        }
        let m = Microphone::new();
        m.offer(true);
        std::thread::scope(|s| {
            let running = s.spawn(|| run(ours, &m));
            // Closed if anything here fails, which ends the other side.
            let mut driver = driver;
            let mut head = [0u8; 48];
            driver.write_all(&submit(1, 0, false, 0, 0, [1, 11, 1, 0, 1, 0, 0, 0])).unwrap();
            driver.read_exact(&mut head).unwrap();
            assert!(m.in_use());
            // The second request is withdrawn before its time.
            let begun = Instant::now();
            for seq in 2..5 {
                driver.write_all(&submit(seq, 1, true, 20 * PACKET, 20, [0; 8])).unwrap();
            }
            let unlink: Vec<u8> = [UNLINK, 9, 0x10002, 0, 0, 3].iter().flat_map(|n| n.to_be_bytes()).chain([0; 24]).collect();
            driver.write_all(&unlink).unwrap();
            driver.read_exact(&mut head).unwrap();
            assert_eq!((head[3], head[7], i32::from_be_bytes(head[20..24].try_into().unwrap())), (4, 9, WITHDRAWN));
            for seq in [2, 4] {
                driver.read_exact(&mut head).unwrap();
                assert_eq!((head[3], head[7]), (3, seq));
                driver.read_exact(&mut vec![0; 20 * (PACKET + 16)]).unwrap();
            }
            assert!(begun.elapsed() >= Duration::from_millis(59));
            m.offer(false);
            assert!(running.join().unwrap().is_ok());
        });
    }
}
