//! USB devices of the viewer's computer for a virtual machine. QEMU has a device that stands for one elsewhere, and speaks
//! the usbredir protocol to whoever has it. The viewer speaks USB/IP, as the kernel does. This translates between the two.
//!
//! usbredir's numbers are little-endian, those of USB/IP big-endian.

use anyhow::{ensure, Context, Result};
use std::{collections::{HashMap, HashSet, VecDeque}, sync::{Arc, Mutex}, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::mpsc::{channel, unbounded_channel, Receiver, UnboundedSender},
    task::JoinSet,
};

/// Largest transfer. Linux never asks for more in one piece, and neither does QEMU.
const MOST: usize = 16 << 20;
/// Requests at an interrupt endpoint that wait for the device. With two, nothing is missed between them.
const LISTENING: usize = 2;

mod redir {
    pub const HELLO: u32 = 0;
    pub const CONNECT: u32 = 1;
    pub const RESET: u32 = 3;
    pub const INTERFACES: u32 = 4;
    pub const ENDPOINTS: u32 = 5;
    pub const SET_CONFIGURATION: u32 = 6;
    pub const GET_CONFIGURATION: u32 = 7;
    pub const CONFIGURATION: u32 = 8;
    pub const SET_ALT: u32 = 9;
    pub const GET_ALT: u32 = 10;
    pub const ALT: u32 = 11;
    pub const START_ISO: u32 = 12;
    pub const STOP_ISO: u32 = 13;
    pub const ISO_STATUS: u32 = 14;
    pub const START_INTERRUPT: u32 = 15;
    pub const STOP_INTERRUPT: u32 = 16;
    pub const INTERRUPT_STATUS: u32 = 17;
    pub const CANCEL: u32 = 21;
    pub const CONTROL_DATA: u32 = 100;
    pub const BULK_DATA: u32 = 101;
    pub const ISO_DATA: u32 = 102;
    pub const INTERRUPT_DATA: u32 = 103;
    /// What this side can do: tell a device's version, and packet sizes, count with 64 bits, and make long transfers. QEMU
    /// can do all that since version 2.
    pub const CAPABILITIES: u32 = 1 << 1 | 1 << 4 | 1 << 5 | 1 << 6;
    pub const GOOD: u8 = 0;
    pub const CANCELED: u8 = 1;
    pub const INVALID: u8 = 2;
    pub const FAILED: u8 = 3;
    pub const STALLED: u8 = 4;
    pub const BABBLED: u8 = 6;
}

const SUBMIT: u32 = 1;
const UNLINK: u32 = 2;
const SUBMITTED: u32 = 3;
const UNLINKED: u32 = 4;

const ISO: u8 = 1;
const BULK: u8 = 2;
const INTERRUPT: u8 = 3;
const NONE: u8 = 255;

const GET_DESCRIPTOR: u8 = 6;
const IN: u8 = 0x80;

/// One transfer as the viewer's side understands it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Submit {
    seq: u32,
    endpoint: u8,
    setup: [u8; 8],
    /// How much may come in, or goes out.
    length: usize,
    data: Vec<u8>,
    interval: u32,
    /// For isochronous transfers, the length of each packet.
    packets: Vec<usize>,
}

impl Submit {
    fn encode(&self, device: u32) -> Vec<u8> {
        let incoming = self.endpoint & IN != 0;
        // Short packets are fine, except that isochronous ones start as soon as they can.
        let flags = if self.packets.is_empty() { 0 } else { 2 };
        let head = [
            SUBMIT, self.seq, device, u32::from(incoming), u32::from(self.endpoint & 15), flags, self.length as u32, 0, self.packets.len() as u32, self.interval,
        ];
        let mut b: Vec<u8> = head.iter().flat_map(|n| n.to_be_bytes()).collect();
        b.extend_from_slice(&self.setup);
        b.extend_from_slice(&self.data);
        let mut at = 0;
        for length in &self.packets {
            b.extend([at, *length as u32, 0, 0].iter().flat_map(|n| n.to_be_bytes()));
            at += *length as u32;
        }
        b
    }
}

/// How a transfer went.
struct Done {
    seq: u32,
    status: i32,
    /// How much of it was transferred. `data` has it if it came in.
    length: usize,
    data: Vec<u8>,
    /// For each isochronous packet, its length and how it went.
    packets: Vec<(usize, i32)>,
}

/// What a transfer was for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum For {
    /// A question of our own about the device.
    Us,
    Control { id: u64, head: [u8; 10] },
    Bulk { id: u64, endpoint: u8 },
    InterruptOut { id: u64, endpoint: u8 },
    /// Waits for what an endpoint has to say.
    Listen { endpoint: u8 },
    IsoIn { endpoint: u8 },
    IsoOut { endpoint: u8 },
    SetConfiguration { id: u64, value: u8 },
    SetAlt { id: u64, interface: u8, alt: u8 },
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Endpoint {
    kind: u8,
    interval: u8,
    interface: u8,
    /// The most in one packet, or in the several of a fast isochronous endpoint.
    size: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Interface {
    number: u8,
    alt: u8,
    class: [u8; 3],
    endpoints: Vec<(u8, Endpoint)>,
}

/// Reads a configuration's description. Its lengths come from the device, so none is trusted.
fn interfaces(mut b: &[u8]) -> Vec<Interface> {
    let mut all: Vec<Interface> = vec![];
    while b.len() >= 2 && b[0] >= 2 && usize::from(b[0]) <= b.len() {
        let (d, rest) = b.split_at(b[0].into());
        b = rest;
        match (d[1], d.len()) {
            (4, 9..) => all.push(Interface { number: d[2], alt: d[3], class: [d[5], d[6], d[7]], endpoints: vec![] }),
            (5, 7..) => {
                if let Some(i) = all.last_mut() {
                    let raw = u16::from_le_bytes([d[4], d[5]]);
                    let size = (raw & 0x7ff) * (1 + (raw >> 11 & 3));
                    i.endpoints.push((d[2], Endpoint { kind: d[3] & 3, interval: d[6], interface: i.number, size }));
                }
            }
            _ => {}
        }
    }
    all
}

/// Where usbredir has an endpoint in its lists of 32.
fn place(endpoint: u8) -> usize {
    usize::from((endpoint & IN) >> 3 | endpoint & 15)
}

fn setup(kind: u8, request: u8, value: u16, index: u16, length: u16) -> [u8; 8] {
    let ([a, b], [c, d], [e, f]) = (value.to_le_bytes(), index.to_le_bytes(), length.to_le_bytes());
    [kind, request, a, b, c, d, e, f]
}

fn how(status: i32) -> u8 {
    match status {
        // A short read may say EREMOTEIO.
        0 | -121 => redir::GOOD,
        -104 | -2 => redir::CANCELED,
        -32 => redir::STALLED,
        -75 => redir::BABBLED,
        -22 => redir::INVALID,
        _ => redir::FAILED,
    }
}

struct Iso {
    /// Packets in each transfer, and the largest one.
    each: usize,
    size: usize,
    /// Transfers at once, so that there is no gap.
    at_once: usize,
    waiting: VecDeque<Vec<u8>>,
    id: u64,
}

/// The translation itself, without any input or output: messages go in on one side and come out on the other.
struct Translator {
    speed: u8,
    seq: u32,
    running: HashMap<u32, For>,
    /// Those that QEMU has canceled, until the viewer says so too.
    canceled: HashSet<u32>,
    configuration: u8,
    /// What each configuration has.
    known: HashMap<u8, Vec<Interface>>,
    interfaces: Vec<Interface>,
    alts: HashMap<u8, u8>,
    listening: HashMap<u8, u64>,
    iso: HashMap<u8, Iso>,
    /// Whether the device did something that a reset would undo.
    used: bool,
    to_viewer: Vec<Submit>,
    unlinks: Vec<(u32, u32)>,
    to_machine: Vec<u8>,
}

impl Translator {
    fn new(speed: u32) -> Self {
        let speed = match speed {
            1 => 0,
            2 => 1,
            3 => 2,
            5.. => 3,
            _ => 255,
        };
        Self {
            speed, seq: 0, running: HashMap::new(), canceled: HashSet::new(), configuration: 0, known: HashMap::new(), interfaces: vec![], alts: HashMap::new(),
            listening: HashMap::new(), iso: HashMap::new(), used: false, to_viewer: vec![], unlinks: vec![], to_machine: vec![],
        }
    }

    fn say(&mut self, kind: u32, id: u64, parts: &[&[u8]]) {
        let length: usize = parts.iter().map(|p| p.len()).sum();
        self.to_machine.extend_from_slice(&kind.to_le_bytes());
        self.to_machine.extend_from_slice(&(length as u32).to_le_bytes());
        self.to_machine.extend_from_slice(&id.to_le_bytes());
        parts.iter().for_each(|p| self.to_machine.extend_from_slice(p));
    }

    fn submit(&mut self, why: For, endpoint: u8, setup: [u8; 8], length: usize, data: Vec<u8>, packets: Vec<usize>) -> u32 {
        self.seq = self.seq.wrapping_add(1).max(1);
        let interval = self.endpoint(endpoint).map_or(0, |e| match (e.kind, self.speed) {
            (ISO | INTERRUPT, 2..) => 1 << (e.interval.clamp(1, 16) - 1),
            (ISO, _) => 1 << (e.interval.clamp(1, 16) - 1),
            _ => u32::from(e.interval),
        });
        self.to_viewer.push(Submit { seq: self.seq, endpoint, setup, length, data, interval, packets });
        self.running.insert(self.seq, why);
        self.seq
    }

    fn control(&mut self, why: For, setup: [u8; 8]) -> u32 {
        let length = u16::from_le_bytes([setup[6], setup[7]]);
        self.submit(why, setup[0] & IN, setup, length.into(), vec![], vec![])
    }

    /// Those that the chosen variant of each interface has.
    fn active(&self) -> impl Iterator<Item = &Interface> {
        self.interfaces.iter().filter(|i| self.alts.get(&i.number).copied().unwrap_or(0) == i.alt)
    }

    fn endpoint(&self, address: u8) -> Option<Endpoint> {
        self.active().flat_map(|i| &i.endpoints).find(|(a, _)| *a == address).map(|(_, e)| *e)
    }

    fn describe(&mut self) {
        let mut b = [0u8; 132];
        let mut count = 0;
        for i in self.active().take(32) {
            (b[4 + count], b[36 + count], b[68 + count], b[100 + count]) = (i.number, i.class[0], i.class[1], i.class[2]);
            count += 1;
        }
        b[..4].copy_from_slice(&(count as u32).to_le_bytes());
        self.say(redir::INTERFACES, 0, &[&b]);
        let mut e = [0u8; 160];
        e[..32].fill(NONE);
        (e[place(0)], e[place(IN)]) = (0, 0);
        for (address, x) in self.active().flat_map(|i| &i.endpoints) {
            let at = place(*address);
            (e[at], e[32 + at], e[64 + at]) = (x.kind, x.interval, x.interface);
            e[96 + 2 * at..98 + 2 * at].copy_from_slice(&x.size.to_le_bytes());
        }
        self.say(redir::ENDPOINTS, 0, &[&e]);
    }

    /// Shows the device to the machine.
    fn connect(&mut self, device: &[u8; 18]) {
        self.describe();
        let speed = self.speed;
        self.say(redir::CONNECT, 0, &[&[speed], &device[4..7], &device[8..14]]);
    }

    /// Ends what goes on at the endpoints, because they are about to change or because the machine wants that.
    fn stop(&mut self, wanted: impl Fn(&For) -> bool) {
        let end: Vec<u32> = self.running.iter().filter(|(_, f)| wanted(f)).map(|(s, _)| *s).collect();
        for seq in end {
            self.unlink(seq);
        }
    }

    fn unlink(&mut self, seq: u32) {
        if self.canceled.insert(seq) {
            self.seq = self.seq.wrapping_add(1).max(1);
            self.unlinks.push((self.seq, seq));
        }
    }

    fn quiet(&mut self) {
        self.listening.clear();
        self.iso.clear();
        self.stop(|f| matches!(f, For::Listen { .. } | For::IsoIn { .. } | For::IsoOut { .. }));
    }

    fn listen(&mut self, endpoint: u8, size: u16) {
        self.submit(For::Listen { endpoint }, endpoint, [0; 8], size.into(), vec![], vec![]);
    }

    fn iso_in(&mut self, endpoint: u8) {
        if let Some(i) = self.iso.get(&endpoint) {
            let packets = vec![i.size; i.each];
            self.submit(For::IsoIn { endpoint }, endpoint, [0; 8], packets.iter().sum(), vec![], packets);
        }
    }

    fn from_machine(&mut self, kind: u32, id: u64, b: &[u8]) -> Result<()> {
        let at = |i: usize| b.get(i).copied().context("QEMU sent a message that is too short");
        match kind {
            redir::RESET => {
                if std::mem::take(&mut self.used) {
                    self.quiet();
                    self.stop(|f| !matches!(f, For::Us | For::Reset));
                    // The viewer's side takes this one as meant for the device itself.
                    self.control(For::Reset, setup(0x23, 3, 4, 0, 0));
                }
            }
            redir::SET_CONFIGURATION => {
                let value = at(0)?;
                self.quiet();
                self.control(For::SetConfiguration { id, value }, setup(0, 9, value.into(), 0, 0));
            }
            redir::GET_CONFIGURATION => {
                let now = self.configuration;
                self.say(redir::CONFIGURATION, id, &[&[redir::GOOD, now]]);
            }
            redir::SET_ALT => {
                let (interface, alt) = (at(0)?, at(1)?);
                let gone: Vec<u8> = self.active().filter(|i| i.number == interface).flat_map(|i| i.endpoints.iter().map(|e| e.0)).collect();
                self.listening.retain(|e, _| !gone.contains(e));
                self.iso.retain(|e, _| !gone.contains(e));
                self.stop(|f| matches!(f, For::Listen { endpoint } | For::IsoIn { endpoint } | For::IsoOut { endpoint } if gone.contains(endpoint)));
                self.control(For::SetAlt { id, interface, alt }, setup(1, 11, alt.into(), interface.into(), 0));
            }
            redir::GET_ALT => {
                let interface = at(0)?;
                let alt = self.alts.get(&interface).copied().unwrap_or(0);
                self.say(redir::ALT, id, &[&[redir::GOOD, interface, alt]]);
            }
            redir::START_INTERRUPT => {
                let endpoint = at(0)?;
                self.used = true;
                let good = match self.endpoint(endpoint) {
                    Some(e) if e.kind == INTERRUPT && endpoint & IN != 0 => {
                        if self.listening.insert(endpoint, 0).is_none() {
                            (0..LISTENING).for_each(|_| self.listen(endpoint, e.size));
                        }
                        redir::GOOD
                    }
                    _ => redir::INVALID,
                };
                self.say(redir::INTERRUPT_STATUS, id, &[&[good, endpoint]]);
            }
            redir::STOP_INTERRUPT => {
                let end = at(0)?;
                self.listening.remove(&end);
                self.stop(|f| matches!(f, For::Listen { endpoint } if *endpoint == end));
                self.say(redir::INTERRUPT_STATUS, id, &[&[redir::GOOD, end]]);
            }
            redir::START_ISO => {
                let (endpoint, each, at_once) = (at(0)?, at(1)?.clamp(1, 32), at(2)?.clamp(2, 16));
                self.used = true;
                let good = match self.endpoint(endpoint) {
                    Some(e) if e.kind == ISO => {
                        self.stop(|f| matches!(f, For::IsoIn { endpoint: x } | For::IsoOut { endpoint: x } if *x == endpoint));
                        self.iso.insert(endpoint, Iso { each: each.into(), size: e.size.into(), at_once: at_once.into(), waiting: VecDeque::new(), id: 0 });
                        if endpoint & IN != 0 {
                            (0..at_once).for_each(|_| self.iso_in(endpoint));
                        }
                        redir::GOOD
                    }
                    _ => redir::INVALID,
                };
                self.say(redir::ISO_STATUS, id, &[&[good, endpoint]]);
            }
            redir::STOP_ISO => {
                let end = at(0)?;
                self.iso.remove(&end);
                self.stop(|f| matches!(f, For::IsoIn { endpoint } | For::IsoOut { endpoint } if *endpoint == end));
                self.say(redir::ISO_STATUS, id, &[&[redir::GOOD, end]]);
            }
            redir::CANCEL => {
                let theirs = |f: &For| matches!(f, For::Control { id: i, .. } | For::Bulk { id: i, .. } | For::InterruptOut { id: i, .. } if *i == id);
                self.stop(theirs);
            }
            redir::CONTROL_DATA => {
                let head: [u8; 10] = b.get(..10).context("QEMU sent a message that is too short")?.try_into()?;
                let [_, request, kind, _, v0, v1, i0, i1, l0, l1] = head;
                let length = usize::from(u16::from_le_bytes([l0, l1]));
                let out = kind & IN == 0;
                ensure!(b.len() == 10 + if out { length } else { 0 }, "QEMU sent a control transfer of the wrong length");
                let endpoint = head[0] & 15 | kind & IN;
                self.submit(For::Control { id, head }, endpoint, [kind, request, v0, v1, i0, i1, l0, l1], length, b[10..].to_vec(), vec![]);
            }
            redir::BULK_DATA => {
                ensure!(b.len() >= 10, "QEMU sent a message that is too short");
                let endpoint = b[0];
                let length = usize::from(u16::from_le_bytes([b[2], b[3]])) | usize::from(u16::from_le_bytes([b[8], b[9]])) << 16;
                let out = endpoint & IN == 0;
                ensure!(length <= MOST && b.len() == 10 + if out { length } else { 0 }, "QEMU sent a transfer of the wrong length");
                self.used = true;
                if self.endpoint(endpoint).is_some_and(|e| e.kind == BULK) {
                    self.submit(For::Bulk { id, endpoint }, endpoint, [0; 8], length, b[10..].to_vec(), vec![]);
                } else {
                    self.say(redir::BULK_DATA, id, &[&[endpoint, redir::INVALID, 0, 0, 0, 0, 0, 0, 0, 0]]);
                }
            }
            redir::INTERRUPT_DATA => {
                let endpoint = at(0)?;
                ensure!(b.len() >= 4, "QEMU sent a message that is too short");
                self.used = true;
                if endpoint & IN == 0 && self.endpoint(endpoint).is_some_and(|e| e.kind == INTERRUPT) {
                    let data = b[4..].to_vec();
                    self.submit(For::InterruptOut { id, endpoint }, endpoint, [0; 8], data.len(), data, vec![]);
                } else {
                    self.say(redir::INTERRUPT_DATA, id, &[&[endpoint, redir::INVALID, 0, 0]]);
                }
            }
            redir::ISO_DATA => {
                let endpoint = at(0)?;
                ensure!(b.len() >= 4, "QEMU sent a message that is too short");
                let on_way = self.running.values().filter(|f| matches!(f, For::IsoOut { endpoint: e } if *e == endpoint)).count();
                let Some(i) = self.iso.get_mut(&endpoint).filter(|_| endpoint & IN == 0) else { return Ok(()) };
                i.waiting.push_back(b[4..].to_vec());
                // Late sound is of no use.
                while i.waiting.len() > i.each * i.at_once {
                    i.waiting.pop_front();
                }
                if i.waiting.len() >= i.each && on_way < i.at_once {
                    let packets: Vec<Vec<u8>> = i.waiting.drain(..i.each).collect();
                    let (sizes, data) = (packets.iter().map(Vec::len).collect(), packets.concat());
                    self.submit(For::IsoOut { endpoint }, endpoint, [0; 8], data.len(), data, sizes);
                }
            }
            // Streams within endpoints were not offered, and the rest are answers.
            _ => {}
        }
        Ok(())
    }

    /// A transfer is over. Returns our own ones.
    fn from_viewer(&mut self, d: Done) -> Option<Done> {
        let why = self.running.remove(&d.seq)?;
        let canceled = self.canceled.remove(&d.seq);
        let good = if canceled { redir::CANCELED } else { how(d.status) };
        match why {
            For::Us => return Some(d),
            For::Reset => {
                // The device has forgotten these.
                self.alts.clear();
            }
            For::Control { id, mut head } => {
                head[3] = good;
                head[8..].copy_from_slice(&(d.length.min(0xffff) as u16).to_le_bytes());
                self.say(redir::CONTROL_DATA, id, &[&head, &d.data]);
            }
            For::Bulk { id, endpoint } => {
                let [a, b, c, e] = (d.length as u32).to_le_bytes();
                self.say(redir::BULK_DATA, id, &[&[endpoint, good, a, b, 0, 0, 0, 0, c, e], &d.data]);
            }
            For::InterruptOut { id, endpoint } => {
                let [a, b] = (d.length.min(0xffff) as u16).to_le_bytes();
                self.say(redir::INTERRUPT_DATA, id, &[&[endpoint, good, a, b]]);
            }
            For::Listen { endpoint } => {
                let Some(n) = self.listening.get_mut(&endpoint).filter(|_| !canceled) else { return None };
                let id = *n;
                *n += 1;
                if good == redir::GOOD {
                    let [a, b] = (d.data.len().min(0xffff) as u16).to_le_bytes();
                    self.say(redir::INTERRUPT_DATA, id, &[&[endpoint, good, a, b], &d.data]);
                    if let Some(e) = self.endpoint(endpoint) {
                        self.listen(endpoint, e.size);
                    }
                } else {
                    // The machine clears this up, and then starts anew.
                    self.listening.remove(&endpoint);
                    self.stop(|f| matches!(f, For::Listen { endpoint: e } if *e == endpoint));
                    self.say(redir::INTERRUPT_STATUS, 0, &[&[good, endpoint]]);
                }
            }
            For::IsoIn { endpoint } => {
                if canceled || !self.iso.contains_key(&endpoint) {
                    return None;
                }
                let mut rest = &d.data[..];
                for (length, status) in d.packets {
                    let (data, after) = rest.split_at(length.min(rest.len()));
                    rest = after;
                    let id = self.iso.get_mut(&endpoint).map_or(0, |i| { i.id += 1; i.id - 1 });
                    let [a, b] = (data.len().min(0xffff) as u16).to_le_bytes();
                    self.say(redir::ISO_DATA, id, &[&[endpoint, how(status), a, b], data]);
                }
                if good == redir::GOOD {
                    self.iso_in(endpoint);
                } else {
                    self.iso.remove(&endpoint);
                    self.say(redir::ISO_STATUS, 0, &[&[good, endpoint]]);
                }
            }
            For::IsoOut { .. } => {}
            For::SetConfiguration { id, value } => {
                if good == redir::GOOD {
                    self.configuration = value;
                    self.alts.clear();
                    self.interfaces = self.known.get(&value).cloned().unwrap_or_default();
                    self.describe();
                }
                let now = self.configuration;
                self.say(redir::CONFIGURATION, id, &[&[good, now]]);
            }
            For::SetAlt { id, interface, alt } => {
                if good == redir::GOOD {
                    self.alts.insert(interface, alt);
                    self.describe();
                }
                let now = self.alts.get(&interface).copied().unwrap_or(0);
                self.say(redir::ALT, id, &[&[good, interface, now]]);
            }
        }
        None
    }
}

fn be(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// What was asked of the viewer, as far as it takes to read the answer.
struct Asked {
    incoming: bool,
    length: usize,
    packets: usize,
}
type Asks = Arc<Mutex<HashMap<u32, Asked>>>;

fn lock(asks: &Asks) -> std::sync::MutexGuard<'_, HashMap<u32, Asked>> {
    asks.lock().unwrap_or_else(|e| e.into_inner())
}

/// A message from the viewer.
enum Answer {
    Done(Done),
    /// A cancellation was dealt with: the transfer is over, whatever became of it.
    Unlinked(u32),
}

async fn read_answer(from: &mut (impl AsyncRead + Unpin), asks: &Asks) -> Result<Answer> {
    let mut b = [0u8; 48];
    from.read_exact(&mut b).await.context("the viewer let go of the device")?;
    let (kind, seq) = (be(&b, 0), be(&b, 4));
    if kind == UNLINKED {
        return Ok(Answer::Unlinked(seq));
    }
    ensure!(kind == SUBMITTED, "the viewer sent an unknown message about a USB device");
    let asked = lock(asks).remove(&seq).context("the viewer answered what nobody asked")?;
    let status = be(&b, 20) as i32;
    // If a transfer failed, some controllers say nonsense: a negative length, or a few bytes more than there was room for.
    let length = (be(&b, 24) as i32).max(0) as usize;
    ensure!(length <= asked.length + if status == 0 { 0 } else { 64 }, "the viewer sent more than was asked for: {length} instead of {} bytes", asked.length);
    let mut data = vec![0; if asked.incoming { length } else { 0 }];
    from.read_exact(&mut data).await?;
    data.truncate(asked.length);
    let length = length.min(asked.length);
    let mut packets = vec![];
    for _ in 0..asked.packets {
        let mut p = [0u8; 16];
        from.read_exact(&mut p).await?;
        packets.push((be(&p, 8) as usize, be(&p, 12) as i32));
    }
    Ok(Answer::Done(Done { seq, status, length, data, packets }))
}

struct Message {
    kind: u32,
    id: u64,
    body: Vec<u8>,
}

/// `long` numbers come once both sides have said hello.
async fn read_message(from: &mut (impl AsyncRead + Unpin), long: bool) -> Result<Message> {
    let mut b = [0u8; 16];
    from.read_exact(&mut b[..if long { 16 } else { 12 }]).await.context("the virtual machine let go of the device")?;
    let word = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let length = word(4) as usize;
    ensure!(length <= MOST + 64, "QEMU sent a message that is too long");
    let mut body = vec![0; length];
    from.read_exact(&mut body).await?;
    Ok(Message { kind: word(0), id: u64::from(word(8)) | u64::from(word(12)) << 32, body })
}

/// Writes on its own, so that a side that is slow to read cannot keep us from reading, which it may be waiting for.
fn writer(tasks: &mut JoinSet<Result<()>>, mut to: impl AsyncWrite + Unpin + Send + 'static) -> UnboundedSender<Vec<u8>> {
    let (tx, mut rx) = unbounded_channel::<Vec<u8>>();
    tasks.spawn(async move {
        while let Some(b) = rx.recv().await {
            to.write_all(&b).await?;
        }
        Ok(())
    });
    tx
}

/// Everything about one device.
struct Link {
    t: Translator,
    device: u32,
    asks: Asks,
    unlinking: HashMap<u32, u32>,
    viewer: UnboundedSender<Vec<u8>>,
    answers: Receiver<Answer>,
}

impl Link {
    /// Sends what came up to the viewer.
    fn flush(&mut self) -> Result<()> {
        for s in std::mem::take(&mut self.t.to_viewer) {
            lock(&self.asks).insert(s.seq, Asked { incoming: s.endpoint & IN != 0, length: s.length, packets: s.packets.len() });
            self.viewer.send(s.encode(self.device)).context("the viewer let go of the device")?;
        }
        for (seq, old) in std::mem::take(&mut self.t.unlinks) {
            self.unlinking.insert(seq, old);
            let mut b: Vec<u8> = [UNLINK, seq, self.device, 0, 0, old].iter().flat_map(|n| n.to_be_bytes()).collect();
            b.resize(48, 0);
            self.viewer.send(b).context("the viewer let go of the device")?;
        }
        Ok(())
    }

    fn heard(&mut self, a: Answer) -> Option<Done> {
        match a {
            Answer::Done(d) => self.t.from_viewer(d),
            Answer::Unlinked(seq) => {
                let old = self.unlinking.remove(&seq)?;
                lock(&self.asks).remove(&old);
                self.t.from_viewer(Done { seq: old, status: -104, length: 0, data: vec![], packets: vec![] })
            }
        }
    }

    /// Asks the device something before the machine knows of it.
    async fn ask(&mut self, setup: [u8; 8]) -> Result<Vec<u8>> {
        self.t.control(For::Us, setup);
        self.flush()?;
        let answer = tokio::time::timeout(Duration::from_secs(10), self.answers.recv()).await.context("the device does not answer")?;
        let d = self.heard(answer.context("the viewer let go of the device")?).context("the device answered something else")?;
        ensure!(how(d.status) == redir::GOOD, "the device does not say what it is");
        Ok(d.data)
    }

    /// Finds out what it is, and returns its description.
    async fn learn(&mut self) -> Result<[u8; 18]> {
        let about: [u8; 18] = self.ask(setup(IN, GET_DESCRIPTOR, 1 << 8, 0, 18)).await?.try_into().ok().context("the device does not say what it is")?;
        for n in 0..u16::from(about[17]).min(16) {
            let start = self.ask(setup(IN, GET_DESCRIPTOR, 2 << 8 | n, 0, 9)).await?;
            ensure!(start.len() == 9, "the device does not say what it can do");
            let all = self.ask(setup(IN, GET_DESCRIPTOR, 2 << 8 | n, 0, u16::from_le_bytes([start[2], start[3]]))).await?;
            self.t.known.insert(start[5], interfaces(&all));
        }
        self.t.configuration = self.ask(setup(IN, 8, 0, 0, 1)).await?.first().copied().unwrap_or(0);
        self.t.interfaces = self.t.known.get(&self.t.configuration).cloned().unwrap_or_default();
        Ok(about)
    }
}

/// Carries a device's traffic until one side ends it.
pub async fn serve(
    speed: u32, device: u32, machine: tokio::net::UnixStream, mut from: impl AsyncRead + Unpin + Send + 'static, to: impl AsyncWrite + Unpin + Send + 'static,
) -> Result<()> {
    // These end with this.
    let mut tasks = JoinSet::new();
    let asks = Asks::default();
    let (heard, answers) = channel(64);
    let viewer = writer(&mut tasks, to);
    let expected = asks.clone();
    tasks.spawn(async move {
        loop {
            let a = read_answer(&mut from, &expected).await?;
            if heard.send(a).await.is_err() {
                return Ok(());
            }
        }
    });
    let mut link = Link { t: Translator::new(speed), device, asks, unlinking: HashMap::new(), viewer, answers };
    let about = link.learn().await?;

    let (mut from, to) = machine.into_split();
    let machine = writer(&mut tasks, to);
    let mut hello = [redir::HELLO, 68, 0].iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<u8>>();
    hello.extend_from_slice(b"slipstream");
    hello.resize(12 + 64, 0);
    hello.extend_from_slice(&redir::CAPABILITIES.to_le_bytes());
    machine.send(hello)?;
    let theirs = tokio::time::timeout(Duration::from_secs(10), read_message(&mut from, false)).await.context("QEMU does not answer")??;
    let can = theirs.body.get(64..68).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    ensure!(theirs.kind == redir::HELLO && can & redir::CAPABILITIES == redir::CAPABILITIES, "this QEMU is too old for USB devices");
    link.t.connect(&about);

    let (said, mut messages) = channel(64);
    tasks.spawn(async move {
        loop {
            let m = read_message(&mut from, true).await?;
            if said.send(m).await.is_err() {
                return Ok(());
            }
        }
    });
    loop {
        link.flush()?;
        if !link.t.to_machine.is_empty() {
            machine.send(std::mem::take(&mut link.t.to_machine)).context("the virtual machine let go of the device")?;
        }
        tokio::select! {
            Some(m) = messages.recv() => link.t.from_machine(m.kind, m.id, &m.body)?,
            Some(a) = link.answers.recv() => drop(link.heard(a)),
            // One side is gone.
            Some(r) = tasks.join_next() => return r?,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::UnixStream;

    const DEVICE: [u8; 18] = [18, 1, 0, 2, 0, 0, 0, 64, 0x81, 0x07, 0x67, 0x55, 0x26, 0x01, 0, 0, 0, 1];
    /// One interface with a bulk endpoint each way, and one that listens. The second variant has an isochronous one.
    const CONFIG: [u8; 55] = [
        9, 2, 55, 0, 1, 1, 0, 0x80, 50, 9, 4, 0, 0, 3, 8, 6, 80, 0, 7, 5, 0x81, 2, 0, 2, 0, 7, 5, 0x02, 2, 0, 2, 0, 7, 5, 0x83, 3, 8, 0, 4,
        9, 4, 0, 1, 1, 1, 2, 0, 0, 7, 5, 0x84, 5, 0, 0x0c, 1,
    ];

    /// Answers like a device at the viewer. Says "pong" at its bulk endpoint, "key" at the one that listens, and never
    /// answers the request with the length 666.
    async fn device(s: UnixStream) {
        let (mut from, mut to) = s.into_split();
        let mut keys = 0;
        loop {
            let mut b = [0u8; 48];
            if from.read_exact(&mut b).await.is_err() {
                return;
            }
            let (kind, seq, endpoint, length) = (be(&b, 0), be(&b, 4), be(&b, 16), be(&b, 24) as usize);
            let answer = |kind: u32, status: i32, length: usize, packets: usize| {
                let mut a: Vec<u8> = [kind, seq, 0, 0, 0, status as u32, length as u32, 0, packets as u32, 0].iter().flat_map(|n| n.to_be_bytes()).collect();
                a.resize(48, 0);
                a
            };
            if kind == UNLINK {
                to.write_all(&answer(UNLINKED, -104, 0, 0)).await.unwrap();
                continue;
            }
            let incoming = be(&b, 12) == 1;
            let mut data = vec![0; if incoming { 0 } else { length }];
            from.read_exact(&mut data).await.unwrap();
            let count = be(&b, 32) as usize;
            let mut packets = vec![0; 16 * count];
            from.read_exact(&mut packets).await.unwrap();
            let said: &[u8] = match (endpoint, &b[40..44]) {
                (0, [0x80, 6, 0, 1]) => &DEVICE,
                (0, [0x80, 6, 0, 2]) => &CONFIG[..length.min(55)],
                (0, [0x80, 8, ..]) => &[1],
                (0, [0x80, 6, ..]) => {
                    to.write_all(&answer(SUBMITTED, -32, 0, 0)).await.unwrap();
                    continue;
                }
                (1, _) if length == 666 => continue,
                (1, _) => b"pong",
                (3, _) => {
                    keys += 1;
                    if keys > 3 {
                        continue;
                    }
                    b"key"
                }
                (4, _) => b"soundsou",
                _ => b"",
            };
            to.write_all(&answer(SUBMITTED, 0, if incoming { said.len() } else { length }, count)).await.unwrap();
            to.write_all(said).await.unwrap();
            for i in 0..count {
                let n = if i == 0 { 5u32 } else if i == 1 { 3 } else { 0 };
                to.write_all(&[0u32, 0, n, 0].iter().flat_map(|n| n.to_be_bytes()).collect::<Vec<_>>()).await.unwrap();
            }
        }
    }

    async fn tell(to: &mut UnixStream, kind: u32, id: u64, body: &[u8]) {
        let head = [&kind.to_le_bytes()[..], &(body.len() as u32).to_le_bytes(), &id.to_le_bytes()].concat();
        to.write_all(&[&head, body].concat()).await.unwrap();
    }

    async fn hear(from: &mut UnixStream) -> (u32, u64, Vec<u8>) {
        let m = tokio::time::timeout(Duration::from_secs(5), read_message(from, true)).await.unwrap().unwrap();
        (m.kind, m.id, m.body)
    }

    #[tokio::test]
    async fn a_device_works_in_a_machine() {
        let (viewer, end) = UnixStream::pair().unwrap();
        let (mut qemu, machine) = UnixStream::pair().unwrap();
        tokio::spawn(device(end));
        let (from, to) = viewer.into_split();
        let served = tokio::spawn(serve(3, 0x10002, machine, from, to));

        let hello = read_message(&mut qemu, false).await.unwrap();
        assert_eq!((hello.kind, hello.body.len()), (redir::HELLO, 68));
        let all = [&[redir::HELLO.to_le_bytes(), 68u32.to_le_bytes(), [0; 4]].concat()[..], &[0; 64], &0xffu32.to_le_bytes()].concat();
        qemu.write_all(&all).await.unwrap();
        let (kind, _, b) = hear(&mut qemu).await;
        assert_eq!((kind, b[0], b[36], b[68], b[100]), (redir::INTERFACES, 1, 8, 6, 80));
        let (kind, _, b) = hear(&mut qemu).await;
        // Endpoints 0x81, 0x02, 0x83, and none at 0x84, which belongs to the other variant.
        assert_eq!((kind, b[0], b[17], b[2], b[19], b[20], b[5]), (redir::ENDPOINTS, 0, BULK, BULK, INTERRUPT, NONE, NONE));
        assert_eq!((b[32 + 19], &b[96 + 34..96 + 36]), (4, &[0, 2][..]));
        assert_eq!(hear(&mut qemu).await, (redir::CONNECT, 0, vec![2, 0, 0, 0, 0x81, 0x07, 0x67, 0x55, 0x26, 0x01]));

        tell(&mut qemu, redir::BULK_DATA, 7, &[2, 0, 4, 0, 0, 0, 0, 0, 0, 0, b'p', b'i', b'n', b'g']).await;
        assert_eq!(hear(&mut qemu).await, (redir::BULK_DATA, 7, vec![2, 0, 4, 0, 0, 0, 0, 0, 0, 0]));
        tell(&mut qemu, redir::BULK_DATA, 8, &[0x81, 0, 0, 2, 0, 0, 0, 0, 0, 0]).await;
        assert_eq!(hear(&mut qemu).await, (redir::BULK_DATA, 8, b"\x81\0\x04\0\0\0\0\0\0\0pong".to_vec()));
        // An endpoint that is not there.
        tell(&mut qemu, redir::BULK_DATA, 9, &[0x85, 0, 0, 2, 0, 0, 0, 0, 0, 0]).await;
        assert_eq!(hear(&mut qemu).await.2[1], redir::INVALID);
        // One that gets no answer, until it is canceled.
        tell(&mut qemu, redir::BULK_DATA, 10, &[0x81, 0, 0x9a, 2, 0, 0, 0, 0, 0, 0]).await;
        tell(&mut qemu, redir::CANCEL, 10, &[]).await;
        assert_eq!(hear(&mut qemu).await, (redir::BULK_DATA, 10, vec![0x81, redir::CANCELED, 0, 0, 0, 0, 0, 0, 0, 0]));
        // A question that the device refuses.
        tell(&mut qemu, redir::CONTROL_DATA, 11, &[0x80, 6, 0x80, 0, 0, 3, 0, 0, 4, 0]).await;
        assert_eq!(hear(&mut qemu).await, (redir::CONTROL_DATA, 11, vec![0x80, 6, 0x80, redir::STALLED, 0, 3, 0, 0, 0, 0]));

        tell(&mut qemu, redir::START_INTERRUPT, 12, &[0x83]).await;
        assert_eq!(hear(&mut qemu).await, (redir::INTERRUPT_STATUS, 12, vec![0, 0x83]));
        for id in 0..3 {
            assert_eq!(hear(&mut qemu).await, (redir::INTERRUPT_DATA, id, b"\x83\0\x03\0key".to_vec()));
        }
        // The other variant takes the isochronous endpoint along.
        tell(&mut qemu, redir::SET_ALT, 13, &[0, 1]).await;
        assert_eq!(hear(&mut qemu).await.0, redir::INTERFACES);
        let (kind, _, b) = hear(&mut qemu).await;
        assert_eq!((kind, b[20], b[17], &b[96 + 40..96 + 42]), (redir::ENDPOINTS, ISO, NONE, &2048u16.to_le_bytes()[..]));
        assert_eq!(hear(&mut qemu).await, (redir::ALT, 13, vec![0, 0, 1]));
        tell(&mut qemu, redir::START_ISO, 14, &[0x84, 3, 2]).await;
        assert_eq!(hear(&mut qemu).await, (redir::ISO_STATUS, 14, vec![0, 0x84]));
        for (id, data) in [(0, &b"sound"[..]), (1, b"sou"), (2, b""), (3, b"sound")] {
            assert_eq!(hear(&mut qemu).await, (redir::ISO_DATA, id, [&[0x84, 0, data.len() as u8, 0], data].concat()));
        }
        drop(qemu);
        assert!(served.await.unwrap().is_err());
    }

    #[test]
    fn nonsense_from_a_device_does_no_harm() {
        assert_eq!(interfaces(&[]), []);
        assert_eq!(interfaces(&[0, 4, 9, 9]), []);
        assert_eq!(interfaces(&[7, 5, 0x81, 2, 0, 2, 0, 200, 4]), []);
        let mut t = Translator::new(3);
        for kind in 0..120 {
            // Too short, or for endpoints that are not there.
            let _ = t.from_machine(kind, 1, &[]);
            let _ = t.from_machine(kind, 1, &[0xff; 9]);
        }
        assert!(t.from_viewer(Done { seq: 999, status: 0, length: 5, data: vec![], packets: vec![] }).is_none());
    }

    #[tokio::test]
    async fn wrong_lengths_of_failed_transfers() {
        let asks: Asks = Default::default();
        for (status, length, expected) in [(-32, -8, Some(0)), (0, -8, Some(0)), (-32, 5, Some(4)), (0, 4, Some(4)), (0, 5, None), (-32, 1000, None)] {
            let mut answer: Vec<u8> = [SUBMITTED as i32, 7, 0, 0, 0, status, length, 0, 0, 0, 0, 0].iter().flat_map(|n| n.to_be_bytes()).collect();
            answer.resize(48 + length.max(0) as usize, 1);
            lock(&asks).insert(7, Asked { incoming: true, length: 4, packets: 0 });
            let mut from = &answer[..];
            let got = match read_answer(&mut from, &asks).await {
                Ok(Answer::Done(d)) => {
                    assert!(from.is_empty() && d.data.len() == d.length && d.status == status);
                    Some(d.length)
                }
                _ => None,
            };
            assert_eq!(got, expected, "status {status}, length {length}");
        }
    }
}
