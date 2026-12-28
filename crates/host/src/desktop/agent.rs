//! Talks to the SPICE agent in a virtual machine, for its clipboard and to put files there. It is what machines have
//! anyway: spice-vdagent on Linux, and part of the SPICE guest tools on Windows.
//!
//! The agent reads and writes a serial port that QEMU passes on. Messages travel in chunks of up to 2 KB.

use anyhow::{bail, ensure, Context, Result};
use slip_clipboard::{Changed, Copied, Incoming, MAX_IMAGE, MAX_TEXT};
use slip_net::{quinn::RecvStream, transfer};
use slip_proto::Files;
use std::{
    collections::HashMap,
    os::unix::net::UnixStream as Socket,
    sync::{atomic::{AtomicU32, Ordering::Relaxed}, Arc, Mutex, MutexGuard, OnceLock},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{unix::{OwnedReadHalf, OwnedWriteHalf}, UnixStream},
    sync::mpsc,
    time::{sleep_until, timeout, Instant},
};

/// The agent of the machine that this host shares, if QEMU lets us talk to it.
pub static AGENT: OnceLock<Agent> = OnceLock::new();

const CHUNK: usize = 2048;
/// As much of a file as goes into one message.
const PIECE: usize = 64 << 10;
const LARGEST: usize = MAX_IMAGE + 64;

const CLIPBOARD: u32 = 4;
const CAPABILITIES: u32 = 6;
const GRAB: u32 = 7;
const REQUEST: u32 = 8;
const FILE_START: u32 = 10;
const FILE_STATUS: u32 = 11;
const FILE_DATA: u32 = 12;

/// What the two sides can do, as bits: clipboard on demand, several clipboards, Windows' line ends, no files.
const ON_DEMAND: u32 = 1 << 5;
const SELECTIONS: u32 = 1 << 6;
/// We understand why a file was not taken.
const REASONS: u32 = 1 << 14;
const CRLF: u32 = 1 << 9;
const NO_FILES: u32 = 1 << 13;

const NOTHING: u32 = 0;
const TEXT: u32 = 1;
const PNG: u32 = 2;

const GO_ON: u32 = 0;
const CANCELED: u32 = 1;
const DONE: u32 = 3;

/// In front of a message: who it is for, how long the chunk is, the protocol's version, the kind, and how long it is.
fn message(kind: u32, body: &[u8]) -> Vec<u8> {
    let mut all = Vec::with_capacity(20 + body.len());
    all.extend([1, kind, 0, 0, body.len() as u32].iter().flat_map(|n| n.to_le_bytes()));
    all.extend(body);
    let mut out = Vec::with_capacity(all.len() + all.len() / 200 + 8);
    for chunk in all.chunks(CHUNK) {
        out.extend([1, chunk.len() as u32].iter().flat_map(|n| n.to_le_bytes()));
        out.extend(chunk);
    }
    out
}

/// Tells what this side can do, and asks the agent for the same.
pub fn greeting(ask: bool) -> Vec<u8> {
    message(CAPABILITIES, &[u32::from(ask), ON_DEMAND | SELECTIONS | REASONS].map(u32::to_le_bytes).concat())
}

fn number(b: &[u8], i: usize) -> Option<u32> {
    b.get(i * 4..i * 4 + 4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes)
}

/// Takes messages out of the stream of chunks.
#[derive(Default)]
struct Messages {
    chunks: Vec<u8>,
    message: Vec<u8>,
}

impl Messages {
    fn push(&mut self, data: &[u8]) {
        self.chunks.extend(data);
    }

    fn next(&mut self) -> Result<Option<(u32, Vec<u8>)>> {
        loop {
            if let (Some(kind), Some(len)) = (number(&self.message, 1), number(&self.message, 4)) {
                let len = 20 + len as usize;
                ensure!(len <= LARGEST + 20, "the agent sent an oversized message");
                if self.message.len() >= len {
                    let rest = self.message.split_off(len);
                    let mut m = std::mem::replace(&mut self.message, rest);
                    return Ok(Some((kind, m.split_off(20))));
                }
            }
            let Some(len) = number(&self.chunks, 1).map(|l| l as usize) else { return Ok(None) };
            ensure!(len <= 1 << 20, "the agent sent an oversized chunk");
            if self.chunks.len() < 8 + len {
                return Ok(None);
            }
            self.message.extend(&self.chunks[8..8 + len]);
            self.chunks.drain(..8 + len);
        }
    }
}

#[derive(Default)]
struct State {
    /// What the agent can do, once it has said so.
    can: Option<u32>,
    /// What the viewer copied, for as long as nothing else was copied in the machine.
    ours: Option<Copied>,
    files: HashMap<u32, mpsc::UnboundedSender<u32>>,
}

pub struct Agent {
    state: Arc<Mutex<State>>,
    out: Arc<tokio::sync::Mutex<OwnedWriteHalf>>,
    /// Taken by the clipboard.
    input: Mutex<Option<OwnedReadHalf>>,
}

impl Agent {
    pub fn new(port: Socket) -> Result<Self> {
        port.set_nonblocking(true)?;
        let (r, w) = UnixStream::from_std(port)?.into_split();
        Ok(Self { state: Default::default(), out: Arc::new(tokio::sync::Mutex::new(w)), input: Mutex::new(Some(r)) })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn send(&self, data: Vec<u8>) -> Result<()> {
        // In a task of its own: half a message would confuse the agent for good.
        let out = self.out.clone();
        tokio::spawn(async move { out.lock().await.write_all(&data).await }).await?.context("the machine's agent is gone")
    }

    /// For messages about the clipboard. Newer agents have several, of which this is only ever about the first.
    async fn about(&self, kind: u32, body: Vec<u8>) -> Result<()> {
        let which: &[u8] = if self.state().can.unwrap_or(0) & SELECTIONS != 0 { &[0; 4] } else { &[] };
        self.send(message(kind, &[which, &body].concat())).await
    }

    /// Shares the clipboard, and hears the answers about files, for as long as there is a machine.
    pub async fn run(&self, mut incoming: Incoming, changed: Changed, clipboard: bool) -> Result<()> {
        let mut input = self.input.lock().unwrap_or_else(|e| e.into_inner()).take().context("somebody else listens to the agent")?;
        let (mut messages, mut buf) = (Messages::default(), vec![0; 64 << 10]);
        // An agent that starts later says so itself.
        self.send(greeting(true)).await?;
        let mut offer_at: Option<Instant> = None;
        loop {
            let offer = async {
                match offer_at {
                    Some(t) => sleep_until(t).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                new = incoming.recv() => {
                    let Some(new) = new else { return Ok(()) };
                    if clipboard && !matches!(new, Copied::Files(_)) {
                        self.state().ours = Some(new);
                        offer_at = Some(Instant::now());
                    }
                }
                () = offer => {
                    offer_at = None;
                    let kind = {
                        let s = self.state();
                        s.can.and(s.ours.as_ref()).map(|c| if matches!(c, Copied::Text(_)) { TEXT } else { PNG })
                    };
                    if let Some(kind) = kind {
                        self.about(GRAB, kind.to_le_bytes().into()).await?;
                    }
                }
                n = input.read(&mut buf) => {
                    // The machine was switched off, or this ends.
                    let Ok(n @ 1..) = n else { return Ok(()) };
                    messages.push(&buf[..n]);
                    while let Some((kind, body)) = messages.next()? {
                        if kind == CAPABILITIES {
                            self.state().can = Some(number(&body, 1).unwrap_or(0));
                            if number(&body, 0) == Some(1) {
                                self.send(greeting(false)).await?;
                            }
                            // It connects a few times in a row, and at a login it does not know yet what was copied.
                            offer_at = Some(Instant::now() + Duration::from_millis(500));
                        } else if clipboard || kind == FILE_STATUS {
                            self.heard(kind, &body, &changed).await?;
                        }
                    }
                }
            }
        }
    }

    async fn heard(&self, kind: u32, body: &[u8], changed: &Changed) -> Result<()> {
        if kind == FILE_STATUS {
            if let (Some(id), Some(status)) = (number(body, 0), number(body, 1)) {
                if let Some(f) = self.state().files.get(&id) {
                    let _ = f.send(status);
                }
            }
            return Ok(());
        }
        let can = self.state().can.unwrap_or(0);
        let mut body = body;
        if can & SELECTIONS != 0 {
            let Some((which, rest)) = body.split_first_chunk::<4>() else { return Ok(()) };
            // The others are for what is merely selected.
            if which[0] != 0 {
                return Ok(());
            }
            body = rest;
        }
        match kind {
            GRAB => {
                self.state().ours = None;
                let kinds: Vec<u32> = (0..body.len() / 4).filter_map(|i| number(body, i)).collect();
                // Programs often offer text along with an image of it.
                if let Some(k) = [TEXT, PNG].into_iter().find(|k| kinds.contains(k)) {
                    self.about(REQUEST, k.to_le_bytes().into()).await?;
                }
            }
            REQUEST => {
                let ours = self.state().ours.clone();
                let (kind, data) = match (number(body, 0), ours) {
                    (Some(TEXT), Some(Copied::Text(t))) if can & CRLF != 0 => (TEXT, t.replace("\r\n", "\n").replace('\n', "\r\n").into_bytes()),
                    (Some(TEXT), Some(Copied::Text(t))) => (TEXT, t.into_bytes()),
                    (Some(PNG), Some(Copied::Image(i))) => (PNG, i.to_vec()),
                    _ => (NOTHING, vec![]),
                };
                self.about(CLIPBOARD, [&kind.to_le_bytes()[..], &data].concat()).await?;
            }
            CLIPBOARD => {
                let data = body.get(4..).unwrap_or_default();
                match number(body, 0) {
                    Some(TEXT) if data.len() <= MAX_TEXT => {
                        let text = String::from_utf8_lossy(data);
                        let text = text.trim_end_matches('\0').replace("\r\n", "\n");
                        if !text.is_empty() {
                            changed(Copied::Text(text));
                        }
                    }
                    Some(PNG) if data.starts_with(b"\x89PNG\r\n\x1a\n") => changed(Copied::Image(data.into())),
                    _ => {}
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Passes files on that the viewer sends. The agent puts them where it puts files, usually Downloads or the desktop.
    pub async fn receive(&self, rx: &mut RecvStream, files: Files) -> Result<()> {
        let can = self.state().can.context("The virtual machine takes files once spice-vdagent runs in it, or the SPICE guest tools on Windows")?;
        ensure!(can & NO_FILES == 0, "the agent in the virtual machine is set to take no files");
        ensure!(files.list.iter().all(|f| f.size.is_some()), "folders cannot go into a virtual machine. Pack them into a file first");
        // Names that Windows takes are fine everywhere.
        let names = transfer::places(&files, true)?;
        for (f, name) in files.list.iter().zip(names) {
            let name = name.file_name().context("bad name of a file")?.to_string_lossy().into_owned();
            self.file(rx, &name, f.size.unwrap_or(0)).await.with_context(|| format!("cannot send {name}"))?;
        }
        ensure!(rx.read(&mut [0]).await.context("the transfer was ended")?.is_none(), "there is more than was announced");
        Ok(())
    }

    async fn file(&self, rx: &mut RecvStream, name: &str, size: u64) -> Result<()> {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let id = NEXT.fetch_add(1, Relaxed);
        let (tx, mut status) = mpsc::unbounded_channel();
        self.state().files.insert(id, tx);
        let mut open = Open { agent: self, id, done: false };
        let about = format!("[vdagent-file-xfer]\nname={name}\nsize={size}\n\0");
        self.send(message(FILE_START, &[&id.to_le_bytes(), about.as_bytes()].concat())).await?;
        let first = timeout(Duration::from_secs(10), status.recv()).await.context("the agent in the virtual machine does not answer")?;
        ensure!(first == Some(GO_ON), "{}", why(first));
        let mut left = size;
        let mut buf = vec![0; PIECE];
        loop {
            let most = PIECE.min(left.try_into().unwrap_or(PIECE));
            let mut full = 0;
            while full < most {
                full += rx.read(&mut buf[full..most]).await.context("the transfer was ended")?.context("the transfer ended early")?;
            }
            let head = [&id.to_le_bytes()[..], &(full as u64).to_le_bytes()].concat();
            // The agent takes no more if its disk is full, but may also just be gone.
            tokio::select! {
                r = self.send(message(FILE_DATA, &[&head, &buf[..full]].concat())) => r?,
                s = status.recv() => {
                    open.done = s == Some(DONE);
                    ensure!(open.done && left <= full as u64, "{}", why(s));
                    return Ok(());
                }
            }
            left -= full as u64;
            if left == 0 {
                break;
            }
        }
        let last = timeout(Duration::from_secs(60), status.recv()).await.context("the agent in the virtual machine does not answer")?;
        open.done = last == Some(DONE);
        if !open.done {
            bail!("{}", why(last));
        }
        Ok(())
    }
}

/// A file on its way. The agent deletes what it has of it if this ends early.
struct Open<'a> {
    agent: &'a Agent,
    id: u32,
    done: bool,
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        self.agent.state().files.remove(&self.id);
        if !self.done {
            let (out, end) = (self.agent.out.clone(), message(FILE_STATUS, &[self.id, CANCELED].map(u32::to_le_bytes).concat()));
            tokio::spawn(async move { out.lock().await.write_all(&end).await });
        }
    }
}

fn why(status: Option<u32>) -> &'static str {
    match status {
        Some(CANCELED) => "the virtual machine canceled it",
        Some(4) => "there is not enough space in the virtual machine",
        Some(5) => "the screen of the virtual machine is locked",
        Some(6) => "nobody is logged in there, or spice-vdagent does not run",
        Some(7) => "the agent in the virtual machine is set to take no files",
        Some(_) => "the virtual machine could not write it",
        None => "the machine's agent is gone",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_arrive_whole_however_they_are_cut() {
        let long: Vec<u8> = (0..5000u32).map(|n| n as u8).collect();
        let all = [message(CLIPBOARD, &long), message(GRAB, &[1, 0, 0, 0]), message(REQUEST, &[])].concat();
        for piece in [1, 7, 2056, 100_000] {
            let (mut m, mut got) = (Messages::default(), vec![]);
            for p in all.chunks(piece) {
                m.push(p);
                while let Some(x) = m.next().unwrap() {
                    got.push(x);
                }
            }
            assert!(got == [(CLIPBOARD, long.clone()), (GRAB, vec![1, 0, 0, 0]), (REQUEST, vec![])]);
        }
    }

    #[tokio::test]
    async fn an_agent_gets_and_gives_the_clipboard() {
        let (ours, theirs) = Socket::pair().unwrap();
        theirs.set_nonblocking(true).unwrap();
        let mut theirs = UnixStream::from_std(theirs).unwrap();
        let agent = Arc::new(Agent::new(ours).unwrap());
        let (copy, incoming) = mpsc::unbounded_channel();
        let (heard_tx, mut heard) = mpsc::unbounded_channel();
        let a = agent.clone();
        tokio::spawn(async move { a.run(incoming, Arc::new(move |c| drop(heard_tx.send(c))), true).await });
        let mut m = Messages::default();
        let mut next = async |s: &mut UnixStream| loop {
            if let Some(x) = m.next().unwrap() {
                return x;
            }
            let mut b = [0; 4096];
            let n = s.read(&mut b).await.unwrap();
            m.push(&b[..n]);
        };
        assert_eq!(next(&mut theirs).await.0, CAPABILITIES);
        copy.send(Copied::Text("a\nb".into())).unwrap();
        // As on Windows: one clipboard, and other line ends.
        theirs.write_all(&message(CAPABILITIES, &[0, ON_DEMAND | CRLF].map(u32::to_le_bytes).concat())).await.unwrap();
        assert_eq!(next(&mut theirs).await, (GRAB, TEXT.to_le_bytes().to_vec()));
        theirs.write_all(&message(REQUEST, &TEXT.to_le_bytes())).await.unwrap();
        assert_eq!(next(&mut theirs).await, (CLIPBOARD, b"\x01\0\0\0a\r\nb".to_vec()));
        theirs.write_all(&message(GRAB, &[PNG, TEXT].map(u32::to_le_bytes).concat())).await.unwrap();
        assert_eq!(next(&mut theirs).await, (REQUEST, TEXT.to_le_bytes().to_vec()));
        theirs.write_all(&message(CLIPBOARD, b"\x01\0\0\0c\r\nd\0")).await.unwrap();
        assert!(heard.recv().await.unwrap() == Copied::Text("c\nd".into()));
        // What the viewer copied is no longer the newest.
        theirs.write_all(&message(REQUEST, &TEXT.to_le_bytes())).await.unwrap();
        assert_eq!(next(&mut theirs).await, (CLIPBOARD, vec![0; 4]));
    }
}
