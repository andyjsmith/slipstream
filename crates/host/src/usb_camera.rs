//! A camera for programs here, which shows what the viewer's camera films. It is a pretend USB device of the video class
//! 1.0, which every system knows, on a wire that speaks USB/IP. Its pictures are JPEG files, and go out in bulk: they come
//! over a network anyway, so there is no fixed time for them.

use crate::usb_wire::{answer, read, About, Request, STALLED, SUBMITTED, UNLINKED, VENDOR, WITHDRAWN};
use anyhow::{bail, Result};
use slip_proto::{CameraMode, UsbDevice, MAX_CAMERA_PICTURE};
use std::{
    collections::VecDeque,
    io::{Read, Write},
    sync::{mpsc::{channel, Receiver, RecvTimeoutError, Sender}, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tokio::sync::watch;

/// High speed.
pub const DEVICE: UsbDevice = UsbDevice { speed: 3, id: 1 << 16 | 3 };
const PRODUCT: u16 = 0x0002;
/// The endpoint for pictures.
const PICTURES: u8 = 0x81;
/// A piece of a picture, with its two bytes of header. It is what Linux asks for at once, so each request gets one piece.
const PIECE: usize = 16384;
/// Without requests for this long, the program has stopped.
const PATIENCE: Duration = Duration::from_secs(1);

pub enum Event {
    Picture(CameraMode, Vec<u8>),
    Request(Request),
    /// The viewer shares another camera, or none.
    Changed,
    /// The other side of the wire is gone.
    Gone,
}

/// The camera of the viewer that is connected, if it shares one.
pub struct Camera {
    offered: Mutex<Vec<CameraMode>>,
    changed: Condvar,
    /// To whoever plays the camera at the moment.
    to: Mutex<Option<Sender<Event>>>,
    /// The size in which a program films at the moment.
    pub filming: watch::Sender<Option<CameraMode>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Camera {
    pub fn new() -> Self {
        Self { offered: Mutex::default(), changed: Condvar::new(), to: Mutex::new(None), filming: watch::Sender::new(None) }
    }

    /// Nonsense counts as no camera.
    pub fn offer(&self, mut modes: Vec<CameraMode>) {
        if modes.len() > slip_proto::MAX_CAMERA_MODES || !modes.iter().all(CameraMode::is_sane) {
            modes.clear();
        }
        let mut now = lock(&self.offered);
        if *now != modes {
            *now = modes;
            self.changed.notify_all();
            drop(now);
            self.tell(Event::Changed);
        }
    }

    pub fn offered(&self) -> Vec<CameraMode> {
        lock(&self.offered).clone()
    }

    /// Waits until there is a camera, or with `gone` until there is none.
    fn wait(&self, gone: bool) -> Vec<CameraMode> {
        self.changed.wait_while(lock(&self.offered), |m| m.is_empty() != gone).unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn tell(&self, e: Event) {
        if let Some(t) = &*lock(&self.to) {
            let _ = t.send(e);
        }
    }

    /// Takes in a picture. One that nobody films anymore, or in another size, is of no use.
    pub fn show(&self, mode: CameraMode, picture: Vec<u8>) {
        if *self.filming.borrow() == Some(mode) && picture.starts_with(&[0xff, 0xd8]) {
            self.tell(Event::Picture(mode, picture));
        }
    }

    pub fn set_filming(&self, mode: Option<CameraMode>) {
        self.filming.send_if_modified(|was| std::mem::replace(was, mode) != mode);
    }

    /// What happens from now on.
    pub fn listen(&self) -> (Sender<Event>, Receiver<Event>) {
        let (tx, rx) = channel();
        *lock(&self.to) = Some(tx.clone());
        (tx, rx)
    }

    /// Has `plug_in` play a camera whenever the viewer shares one. Never returns.
    pub fn run(&self, plug_in: impl Fn(&Self, &[CameraMode]) -> Result<()>) {
        loop {
            let modes = self.wait(false);
            let start = Instant::now();
            let ended = plug_in(self, &modes);
            *lock(&self.to) = None;
            self.set_filming(None);
            if let Err(e) = ended {
                eprintln!("no camera: {e:#}");
                // Somebody may have unplugged it here. Then it comes back, but not over and over.
                if start.elapsed() < Duration::from_secs(10) {
                    self.wait(true);
                }
            }
        }
    }
}

fn about(modes: &[CameraMode]) -> About {
    let ([v0, v1], [p0, p1]) = (VENDOR.to_le_bytes(), PRODUCT.to_le_bytes());
    let frames: Vec<u8> = modes.iter().zip(1u8..).flat_map(|(m, i)| {
        let bits = (m.width * m.height * 2).saturating_mul(m.fps * 8).to_le_bytes();
        let ([w, h], interval) = ([m.width as u16, m.height as u16], interval(m).to_le_bytes());
        [&[30, 0x24, 7, i, 0][..], &w.to_le_bytes(), &h.to_le_bytes(), &bits, &bits, &largest(m).to_le_bytes(), &interval, &[1], &interval].concat()
    }).collect();
    let [t0, t1] = (31 + frames.len() as u16).to_le_bytes();
    let body = [
        // Two interfaces that make one camera
        &[8, 11, 0, 2, 14, 3, 0, 2][..],
        // Interface 0 says what there is: a lens that leads to the computer.
        &[9, 4, 0, 0, 0, 14, 1, 0, 2],
        &[13, 0x24, 1, 0, 1, 40, 0, 0, 0x6c, 0xdc, 2, 1, 1],
        &[18, 0x24, 2, 1, 1, 2, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0],
        &[9, 0x24, 3, 2, 1, 1, 0, 1, 0],
        // Interface 1 sends JPEG files in these sizes.
        &[9, 4, 1, 0, 1, 14, 2, 0, 0],
        &[14, 0x24, 1, 1, t0, t1, PICTURES, 0, 2, 0, 0, 0, 1, 0],
        &[11, 0x24, 6, 1, modes.len() as u8, 1, 1, 0, 0, 0, 0],
        &frames,
        &[6, 0x24, 13, 1, 1, 4],
        &[7, 5, PICTURES, 2, 0, 2, 0],
    ].concat();
    let [l0, l1] = (9 + body.len() as u16).to_le_bytes();
    About {
        device: vec![18, 1, 0, 2, 0xef, 2, 1, 64, v0, v1, p0, p1, 0, 1, 1, 2, 3, 1],
        configuration: [&[9, 2, l0, l1, 2, 1, 0, 0x80, 50][..], &body].concat(),
        name: "Slipstream camera",
    }
}

/// Between two pictures, in units of 100 ns.
fn interval(m: &CameraMode) -> u32 {
    10_000_000 / m.fps
}

/// The most bytes that a picture may have.
fn largest(m: &CameraMode) -> u32 {
    (m.width * m.height * 2).clamp(1 << 16, MAX_CAMERA_PICTURE as u32)
}

/// What the device is set to.
struct State<'a> {
    about: About,
    modes: &'a [CameraMode],
    /// The size that a program asks about, and the one it films in.
    asked: usize,
    chosen: usize,
}

impl State<'_> {
    fn settings(&self, which: usize) -> Vec<u8> {
        let m = &self.modes[which];
        let mut b = vec![1, 0, 1, which as u8 + 1];
        b.extend(interval(m).to_le_bytes());
        // Nothing to say about key pictures, quality, and delay
        b.extend([0; 10]);
        b.extend(largest(m).to_le_bytes());
        b.extend((PIECE as u32).to_le_bytes());
        b
    }

    /// Answers a request about the device itself. None refuses it.
    fn control(&mut self, setup: [u8; 8], data: &[u8]) -> Option<Vec<u8>> {
        let [kind, request, _, which, index, _, l0, l1] = setup;
        let mut answer = match (kind, request, which) {
            // A program tries settings, and then takes them.
            (0x21, 1, 1 | 2) if index == 1 => {
                let wanted = usize::from(*data.get(3)?).clamp(1, self.modes.len()) - 1;
                self.asked = wanted;
                if which == 2 {
                    self.chosen = wanted;
                }
                vec![]
            }
            (0xa1, 0x81..=0x83 | 0x87, 1) if index == 1 => self.settings(self.asked),
            (0xa1, 0x81, 2) if index == 1 => self.settings(self.chosen),
            (0xa1, 0x85, 1 | 2) if index == 1 => vec![26, 0],
            // Can be read and written
            (0xa1, 0x86, 1 | 2) if index == 1 => vec![3],
            _ => self.about.answer(setup)?,
        };
        answer.truncate(u16::from_le_bytes([l0, l1]).into());
        Some(answer)
    }
}

/// Is the camera until the viewer no longer shares this one, or the driver lets go of it. The caller then closes the wire.
pub fn run(mut from: impl Read + Send + 'static, mut to: impl Write, c: &Camera, modes: &[CameraMode]) -> Result<()> {
    let (tx, events) = c.listen();
    std::thread::Builder::new().name("camera in".into()).spawn(move || {
        while let Ok(r) = read(&mut from) {
            if tx.send(Event::Request(r)).is_err() {
                return;
            }
        }
        let _ = tx.send(Event::Gone);
    })?;
    let mut s = State { about: about(modes), modes, asked: 0, chosen: 0 };
    // Requests for pictures, and when the last of them came.
    let mut waiting: VecDeque<(u32, usize)> = VecDeque::new();
    let mut last = Instant::now();
    // The picture on its way with how much of it is sent, and the one after it.
    let (mut sending, mut next) = (None::<(Vec<u8>, usize)>, None::<Vec<u8>>);
    let mut odd = 0;
    while c.offered() == modes {
        while let (Some((seq, length)), true) = (waiting.front().copied(), sending.is_some() || next.is_some()) {
            let (picture, at) = sending.take().or_else(|| next.take().map(|p| (p, 0))).expect("one of them");
            let part = (length.clamp(3, PIECE) - 2).min(picture.len() - at);
            let end = at + part == picture.len();
            let mut b = answer(SUBMITTED, seq, 0, part + 2, 0);
            b.extend([2, 0x80 | u8::from(end) << 1 | odd]);
            b.extend(&picture[at..at + part]);
            to.write_all(&b)?;
            waiting.pop_front();
            if end {
                odd ^= 1;
            } else {
                sending = Some((picture, at + part));
            }
        }
        let mut stopped = waiting.is_empty() && last.elapsed() > PATIENCE;
        let b = match events.recv_timeout(Duration::from_millis(250)) {
            // Only the newest one matters.
            Ok(Event::Picture(m, p)) => {
                if m == modes[s.chosen] && p.len() <= largest(&m) as usize && c.filming.borrow().is_some() {
                    next = Some(p);
                }
                continue;
            }
            Ok(Event::Request(Request::Submit { seq, endpoint: 0, incoming, length, setup, data, .. })) => {
                // This is how systems tell a camera without fixed times that nobody films anymore.
                stopped = setup[..2] == [2, 1] && setup[4] == PICTURES || setup[..2] == [1, 11] || setup[..2] == [0, 9];
                match s.control(setup, &data) {
                    Some(mut data) => {
                        data.truncate(length);
                        let mut b = answer(SUBMITTED, seq, 0, if incoming { data.len() } else { length }, 0);
                        b.extend(data);
                        b
                    }
                    None => answer(SUBMITTED, seq, STALLED, 0, 0),
                }
            }
            Ok(Event::Request(Request::Submit { seq, incoming: true, packets: 0, length, .. })) => {
                waiting.push_back((seq, length));
                last = Instant::now();
                c.set_filming(Some(modes[s.chosen]));
                continue;
            }
            Ok(Event::Request(Request::Submit { seq, packets, .. })) => answer(SUBMITTED, seq, STALLED, 0, packets),
            Ok(Event::Request(Request::Unlink { seq, which })) => {
                let before = waiting.len();
                waiting.retain(|w| w.0 != which);
                answer(UNLINKED, seq, if waiting.len() < before { WITHDRAWN } else { 0 }, 0, 0)
            }
            Ok(Event::Gone) | Err(RecvTimeoutError::Disconnected) => bail!("the driver let go of it"),
            Ok(Event::Changed) | Err(RecvTimeoutError::Timeout) => vec![],
        };
        if stopped {
            (sending, next) = (None, None);
            c.set_filming(None);
        }
        to.write_all(&b)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb_wire::{is_well_formed, SUBMIT, UNLINK};
    use std::net::{Shutdown, TcpListener, TcpStream};

    const MODES: [CameraMode; 2] = [CameraMode { width: 1280, height: 720, fps: 30 }, CameraMode { width: 640, height: 480, fps: 25 }];

    fn submit(seq: u32, endpoint: u32, incoming: bool, length: usize, setup: [u8; 8], data: &[u8]) -> Vec<u8> {
        let words = [SUBMIT, seq, 0x10003, u32::from(incoming), endpoint, 0, length as u32, 0, 0, 1];
        let mut b: Vec<u8> = words.iter().flat_map(|n| n.to_be_bytes()).collect();
        b.extend(setup);
        b.extend(data);
        b
    }

    #[test]
    fn describes_itself() {
        for n in 1..=2 {
            let a = about(&MODES[..n]);
            assert!(is_well_formed(&a.configuration) && a.device.len() == 18);
        }
        let mut s = State { about: about(&MODES), modes: &MODES, asked: 0, chosen: 0 };
        let get = |s: &mut State, request| s.control([0xa1, request, 0, 1, 1, 0, 26, 0], &[]).unwrap();
        let mut wish = get(&mut s, 0x81);
        assert_eq!((wish.len(), wish[3], &wish[4..8]), (26, 1, &333_333u32.to_le_bytes()[..]));
        // Trying does not choose yet, and a size that is not there becomes one that is.
        wish[3] = 9;
        assert_eq!(s.control([0x21, 1, 0, 1, 1, 0, 26, 0], &wish), Some(vec![]));
        assert_eq!((get(&mut s, 0x81)[3], s.chosen), (2, 0));
        assert_eq!(s.control([0x21, 1, 0, 2, 1, 0, 26, 0], &wish), Some(vec![]));
        assert_eq!(s.chosen, 1);
        assert_eq!(s.control([0xa1, 0x81, 0, 2, 0, 0, 1, 0], &[]), None);
    }

    #[test]
    fn nonsense_is_no_camera() {
        let c = Camera::new();
        c.offer(vec![CameraMode { width: 1280, height: 720, fps: 0 }]);
        assert!(c.offered().is_empty());
        c.offer(vec![MODES[0]; 9]);
        assert!(c.offered().is_empty());
        c.offer(MODES.to_vec());
        assert_eq!(c.offered(), MODES);
    }

    #[test]
    fn sends_pictures_while_somebody_films() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut driver = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        driver.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let ours = l.accept().unwrap().0;
        let c = Camera::new();
        c.offer(MODES.to_vec());
        std::thread::scope(|scope| {
            let running = scope.spawn(|| {
                let r = run(ours.try_clone().unwrap(), &ours, &c, &MODES);
                let _ = ours.shutdown(Shutdown::Both);
                r
            });
            let until = |on: Option<CameraMode>| {
                let start = Instant::now();
                while *c.filming.borrow() != on {
                    assert!(start.elapsed() < Duration::from_secs(5));
                    std::thread::sleep(Duration::from_millis(5));
                }
            };
            for seq in 1..=4 {
                driver.write_all(&submit(seq, 1, true, PIECE, [0; 8], &[])).unwrap();
            }
            until(Some(MODES[0]));
            // One in the wrong size, one that is no picture, and one that takes two pieces.
            c.show(MODES[1], vec![0xff, 0xd8, 1]);
            c.show(MODES[0], vec![1, 2, 3]);
            let mut picture = vec![7; 20_000];
            picture[..2].copy_from_slice(&[0xff, 0xd8]);
            c.show(MODES[0], picture.clone());
            let mut piece = |seq: u8, flags: u8| {
                let mut h = [0u8; 48];
                driver.read_exact(&mut h).unwrap();
                let mut b = vec![0; u32::from_be_bytes(h[24..28].try_into().unwrap()) as usize];
                driver.read_exact(&mut b).unwrap();
                assert_eq!((h[3], h[7], b[0], b[1]), (3, seq, 2, flags));
                b.split_off(2)
            };
            let first = piece(1, 0x80);
            assert_eq!((first.len(), [first, piece(2, 0x82)].concat() == picture), (PIECE - 2, true));
            c.show(MODES[0], picture[..100].to_vec());
            assert_eq!(piece(3, 0x83).len(), 100);
            // The program stops: what it asked for is withdrawn, and it says so.
            let unlink: Vec<u8> = [UNLINK, 9, 0x10003, 0, 0, 4].iter().flat_map(|n| n.to_be_bytes()).chain([0; 24]).collect();
            driver.write_all(&unlink).unwrap();
            driver.write_all(&submit(10, 0, false, 0, [2, 1, 0, 0, PICTURES, 0, 0, 0], &[])).unwrap();
            until(None);
            c.offer(vec![]);
            assert!(running.join().unwrap().is_ok());
        });
    }
}
