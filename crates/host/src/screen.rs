//! The latest picture of the desktop, and the pacing between capture, encoder and viewer.
//!
//! Capture always writes into one picture and marks the blocks that really changed. The encoder takes
//! whatever is newest when the viewer is ready for more, so a slow viewer gets fewer frames, never old
//! ones. Blocks that have stopped changing are sent once more as exact pixels.

use crate::codec::{Captured, Picture, Rect};
use slip_proto::{tiles, tiles::Tile, Settings};
use std::{
    sync::{Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// Widest strip of exact pixels in blocks. Narrow enough that a batch can be cut to what a slow network takes.
const STRIP: usize = 16;
/// How far ahead of the network the video may be. Beyond that a new frame would only wait in line, and be old on arrival.
const AHEAD: Duration = Duration::from_millis(30);
/// How long a block must hold still before its exact pixels are worth sending.
const REST: Duration = Duration::from_millis(120);
const BLOCK: usize = tiles::BLOCK as usize;

pub struct Screen {
    inner: Mutex<Inner>,
    wake: Condvar,
    max_in_flight: u64,
    max_fps: u32,
}

#[derive(Clone, Copy)]
struct Block {
    /// Differs from what the encoder last saw.
    changed: bool,
    /// The viewer has its exact pixels.
    exact: bool,
    at: Instant,
}

struct Inner {
    bgra: Vec<u8>,
    width: usize,
    height: usize,
    blocks: Vec<Block>,
    any_changed: bool,
    pts_us: u64,
    captured: u64,
    viewer: Option<Viewer>,
    /// How many frames which viewer got before it was detached.
    before: (u64, u64),
}

/// What the network suggests, beyond the viewer's settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pace {
    /// More frames than this would each have too little bandwidth to look like anything.
    pub fps: u32,
    /// Frames that are on the way at any time because the way is long.
    pub on_the_way: u64,
}

impl Default for Pace {
    fn default() -> Self {
        Self { fps: u32::MAX, on_the_way: 0 }
    }
}

struct Viewer {
    id: u64,
    sent: u64,
    acked: u64,
    need_keyframe: bool,
    settings: Settings,
    pace: Pace,
    /// When the network will be done with what it was given.
    clear: Instant,
    next_video: Instant,
    next_exact: Instant,
    /// When the desktop drew what is in each video frame on the way.
    drawn: std::collections::VecDeque<(u64, u64)>,
}

/// The encoder's own state between calls to [`Screen::next`].
pub struct Encoding {
    pub picture: Picture,
    /// One byte per block, 1 where the picture equals the previous one.
    pub unchanged: Vec<u8>,
    /// Pixels of the exact tiles, one tile after another.
    pub pixels: Vec<u8>,
    batch: usize,
}

impl Encoding {
    pub fn new() -> Self {
        Self { picture: Picture::black(16, 16), unchanged: vec![], pixels: vec![], batch: 128 }
    }

    /// Adjusts how much is refined at once, so that a batch never holds video up for long. `most` is what the network
    /// takes in the time that is all right.
    pub fn packed(&mut self, bytes: usize, most: usize) {
        if bytes < most / 3 {
            self.batch = (self.batch * 2).min(1024);
        } else if bytes > most {
            self.batch = (self.batch / 2).max(4);
        }
    }
}

/// How many of the tiles to send if all of them take `bytes`, but not much more than `most` should go at once.
pub fn that_fit(tiles: &[Tile], bytes: usize, most: usize) -> usize {
    if bytes <= most * 2 { tiles.len() } else { (tiles.len() * most / bytes).max(1) }
}

pub enum Work {
    Video { viewer: u64, seq: u64, keyframe: bool, pts_us: u64, changed: Vec<u8>, settings: Settings },
    Exact { viewer: u64, seq: u64, tiles: Vec<Tile> },
}

impl Screen {
    pub fn new(max_in_flight: u64, max_fps: u32) -> Self {
        Self {
            inner: Mutex::new(Inner {
                bgra: vec![],
                width: 0,
                height: 0,
                blocks: vec![],
                any_changed: false,
                pts_us: 0,
                captured: 0,
                viewer: None,
                before: (0, 0),
            }),
            wake: Condvar::new(),
            max_in_flight: max_in_flight.max(2),
            max_fps,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Takes in a captured picture. A new size starts over with a keyframe.
    pub fn update(&self, f: &Captured<'_>) {
        // H.264 with 4:2:0 color needs even sizes.
        let (w, h) = (f.width & !1, f.height & !1);
        if w == 0 || h == 0 {
            return;
        }
        let now = Instant::now();
        let mut g = self.lock();
        let s = &mut *g;
        let resized = (w, h) != (s.width, s.height);
        if resized {
            let (bw, bh) = tiles::blocks_for(w as u32, h as u32);
            (s.width, s.height) = (w, h);
            s.bgra = vec![0; w * h * 4];
            s.blocks = vec![Block { changed: true, exact: false, at: now }; bw * bh];
            s.any_changed = true;
            if let Some(v) = &mut s.viewer {
                v.need_keyframe = true;
            }
        }
        let (bw, bh) = tiles::blocks_for(w as u32, h as u32);
        let all = [Rect { x: 0, y: 0, w: w as i32, h: h as i32 }];
        let mut any = false;
        for r in if f.rects.is_empty() { &all[..] } else { f.rects } {
            let Some((xs, ys)) = blocks_of(r, bw, bh) else { continue };
            for by in ys.0..ys.1 {
                for bx in xs.0..xs.1 {
                    // Desktops often report more than they changed. Comparing is far cheaper than encoding.
                    if copy_if_different(&mut s.bgra, w, h, f, bx, by) {
                        s.blocks[by * bw + bx] = Block { changed: true, exact: false, at: now };
                        any = true;
                    }
                }
            }
        }
        s.captured += 1;
        if any || resized {
            s.any_changed = true;
            s.pts_us = f.pts_us;
            drop(g);
            self.wake.notify_all();
        }
    }

    /// Starts over with this viewer, replacing any other. For a viewer that was here before, the count of frames goes on:
    /// frames can overtake each other, and with the same numbers again it could not tell new ones from old ones.
    pub fn attach(&self, id: u64, settings: Settings) {
        let now = Instant::now();
        let mut g = self.lock();
        g.leave();
        let sent = if g.before.0 == id { g.before.1 } else { 0 };
        g.viewer = Some(Viewer { id, sent, acked: sent, need_keyframe: true, settings, pace: Pace::default(), clear: now, next_video: now, next_exact: now, drawn: Default::default() });
        drop(g);
        self.wake.notify_all();
    }

    pub fn has(&self, id: u64) -> bool {
        self.lock().viewer.as_ref().is_some_and(|v| v.id == id)
    }

    pub fn detach(&self, id: u64) {
        let mut g = self.lock();
        if g.viewer.as_ref().is_some_and(|v| v.id == id) {
            g.leave();
        }
    }

    fn with_viewer(&self, id: u64, f: impl FnOnce(&mut Viewer)) {
        if let Some(v) = self.lock().viewer.as_mut().filter(|v| v.id == id) {
            f(v);
        }
        self.wake.notify_all();
    }

    /// The viewer shows this frame now. Returns when the desktop drew it, if it was video.
    pub fn ack(&self, id: u64, seq: u64) -> Option<u64> {
        let mut drawn = None;
        self.with_viewer(id, |v| {
            if seq < v.sent {
                v.acked = v.acked.max(seq + 1);
                drawn = v.drawn.iter().find(|d| d.0 == seq).map(|d| d.1);
                v.drawn.retain(|d| d.0 > seq);
            }
        });
        drawn
    }

    pub fn request_keyframe(&self, id: u64) {
        self.with_viewer(id, |v| v.need_keyframe = true);
    }

    pub fn configure(&self, id: u64, settings: Settings) {
        self.with_viewer(id, |v| {
            let video = |s: Settings| Settings { exact: false, audio: false, bitrate_mbps: 0, ..s };
            // These need a new encoder, which starts with a keyframe.
            v.need_keyframe |= video(v.settings) != video(settings);
            v.settings = settings;
            v.next_video = Instant::now();
        });
    }

    pub fn pace(&self, id: u64, pace: Pace) {
        if let Some(v) = self.lock().viewer.as_mut().filter(|v| v.id == id) {
            v.pace = pace;
        }
    }

    /// Holds back exact pixels until the network has had time for the last batch, and with `all` also video.
    pub fn sent(&self, id: u64, exact: bool, takes: Duration, all: bool) {
        self.with_viewer(id, |v| {
            let now = Instant::now();
            if exact {
                v.next_exact = now + takes;
            }
            // A link that was thought slower than it is must not stop everything for long.
            v.clear = if all { (v.clear.max(now) + takes).min(now + Duration::from_secs(1)) } else { now };
        });
    }

    /// These tiles were taken but turned out to be too much for now.
    pub fn put_back(&self, enc: &mut Encoding, sent: &[Tile], rest: &[Tile]) {
        let mut g = self.lock();
        let bw = g.width.div_ceil(BLOCK);
        let blocks = |t: &Tile| (t.w as usize).div_ceil(BLOCK);
        for t in rest {
            let first = t.y as usize / BLOCK * bw + t.x as usize / BLOCK;
            // The size may be another by now, and then everything is sent again anyway.
            g.blocks.iter_mut().skip(first).take(blocks(t)).for_each(|b| b.exact = false);
        }
        enc.batch = sent.iter().map(blocks).sum::<usize>().max(4);
    }

    pub fn captured(&self) -> u64 {
        self.lock().captured
    }

    /// Waits until there is something to send and the viewer has room for it.
    pub fn next(&self, enc: &mut Encoding) -> Work {
        let mut g = self.lock();
        loop {
            let now = Instant::now();
            let mut deadline: Option<Instant> = None;
            let s = &mut *g;
            if let Some(v) = s.viewer.as_mut().filter(|_| s.width > 0) {
                let (in_flight, most) = (v.sent - v.acked, self.max_in_flight + v.pace.on_the_way);
                if (s.any_changed || v.need_keyframe) && in_flight < most {
                    let fps = if v.settings.fps == 0 { self.max_fps } else { v.settings.fps.min(self.max_fps) }.min(v.pace.fps);
                    // A few percent of slack lets a desktop that draws slightly faster go through unheld, which
                    // saves up to a frame of delay.
                    let interval = Duration::from_secs(1).mul_f32(0.93) / fps.max(1);
                    // A little early is fine: the average still holds, and a frame that is a hair ahead of
                    // the clock is not pushed back by a whole desktop refresh.
                    let early = (interval / 4).min(Duration::from_millis(4));
                    if now + AHEAD < v.clear {
                        deadline = Some(v.clear - AHEAD);
                    } else if now + early >= v.next_video {
                        v.next_video = if v.next_video + interval < now { now } else { v.next_video } + interval;
                        return s.take_video(enc);
                    } else {
                        deadline = Some(v.next_video - early);
                    }
                }
                // Video always keeps a slot free.
                if v.settings.exact && !v.need_keyframe && in_flight + 1 < most {
                    let oldest = s.blocks.iter().filter(|b| !b.exact && !b.changed).map(|b| b.at).min();
                    if let Some(at) = oldest {
                        let due = (at + REST).max(v.next_exact).max(v.clear);
                        if now >= due {
                            return s.take_exact(enc, now);
                        }
                        deadline = Some(deadline.map_or(due, |d| d.min(due)));
                    }
                }
            }
            g = match deadline {
                Some(d) => {
                    let wait = d.saturating_duration_since(now).max(Duration::from_micros(100));
                    self.wake.wait_timeout(g, wait).unwrap_or_else(|e| e.into_inner()).0
                }
                None => self.wake.wait(g).unwrap_or_else(|e| e.into_inner()),
            };
        }
    }
}

impl Inner {
    fn leave(&mut self) {
        if let Some(v) = self.viewer.take() {
            self.before = (v.id, v.sent);
        }
    }

    fn take_video(&mut self, enc: &mut Encoding) -> Work {
        let v = self.viewer.as_mut().expect("checked by the caller");
        if (enc.picture.width, enc.picture.height) != (self.width, self.height) {
            enc.picture = Picture::black(self.width, self.height);
            enc.unchanged = vec![0; self.blocks.len()];
            v.need_keyframe = true;
        }
        let keyframe = std::mem::take(&mut v.need_keyframe);
        if keyframe {
            for b in &mut self.blocks {
                (b.changed, b.exact) = (true, false);
            }
        }
        let changed = tiles::pack_blocks(self.blocks.iter().map(|b| b.changed));
        let bw = self.width.div_ceil(BLOCK);
        for (row, blocks) in self.blocks.chunks_mut(bw).enumerate() {
            let mut x = 0;
            while x < bw {
                let start = x;
                while x < bw && blocks[x].changed {
                    x += 1;
                }
                if x > start {
                    enc.picture.convert(&self.bgra, (start, x), row);
                }
                x += (x == start) as usize;
            }
            for (u, b) in enc.unchanged[row * bw..].iter_mut().zip(blocks) {
                *u = !std::mem::take(&mut b.changed) as u8;
            }
        }
        self.any_changed = false;
        let seq = v.sent;
        v.sent += 1;
        v.drawn.push_back((seq, self.pts_us));
        Work::Video { viewer: v.id, seq, keyframe, pts_us: self.pts_us, changed, settings: v.settings }
    }

    fn take_exact(&mut self, enc: &mut Encoding, now: Instant) -> Work {
        let v = self.viewer.as_mut().expect("checked by the caller");
        let bw = self.width.div_ceil(BLOCK);
        let (mut tiles, mut left) = (vec![], enc.batch);
        enc.pixels.clear();
        'rows: for (row, blocks) in self.blocks.chunks_mut(bw).enumerate() {
            let mut x = 0;
            while x < bw {
                let start = x;
                while x < bw && x - start < STRIP && left > 0 && !blocks[x].exact && !blocks[x].changed && blocks[x].at + REST <= now {
                    blocks[x].exact = true;
                    left -= 1;
                    x += 1;
                }
                if x > start {
                    let (px, py) = (start * BLOCK, row * BLOCK);
                    let (w, h) = ((x * BLOCK).min(self.width) - px, BLOCK.min(self.height - py));
                    tiles.push(Tile { x: px as u32, y: py as u32, w: w as u32, h: h as u32 });
                    for y in py..py + h {
                        let at = (y * self.width + px) * 4;
                        enc.pixels.extend_from_slice(&self.bgra[at..at + w * 4]);
                    }
                }
                if left == 0 {
                    break 'rows;
                }
                x += (x == start) as usize;
            }
        }
        let seq = v.sent;
        v.sent += 1;
        Work::Exact { viewer: v.id, seq, tiles }
    }
}

/// Copies one block out of the captured picture. Returns whether it was any different.
fn copy_if_different(to: &mut [u8], w: usize, h: usize, f: &Captured<'_>, bx: usize, by: usize) -> bool {
    let (x, len) = (bx * BLOCK * 4, BLOCK.min(w - bx * BLOCK) * 4);
    let (y0, y1) = ((by * BLOCK).max(f.first_row), (by * BLOCK + BLOCK).min(h));
    let row = |y: usize| (y - f.first_row) * f.stride + x;
    // Only color counts: the fourth byte is padding, and some desktops leave junk there.
    let same = |y: usize, to: &[u8]| {
        let (a, b) = (&to[y * w * 4 + x..][..len], &f.bgra[row(y)..][..len]);
        a.chunks_exact(4).zip(b.chunks_exact(4)).fold(0u32, |d, (a, b)| {
            d | (u32::from_le_bytes([a[0], a[1], a[2], 0]) ^ u32::from_le_bytes([b[0], b[1], b[2], 0]))
        }) == 0
    };
    // The last row may lack its padding.
    let end = y1.min(f.first_row + (f.bgra.len() + f.stride - f.width * 4) / f.stride);
    let Some(first) = (y0..end).find(|y| !same(*y, to)) else { return false };
    for y in first..end {
        to[y * w * 4 + x..][..len].copy_from_slice(&f.bgra[row(y)..][..len]);
    }
    true
}

/// The half-open block ranges a pixel rectangle touches, or `None` if it is off screen.
fn blocks_of(r: &Rect, bw: usize, bh: usize) -> Option<((usize, usize), (usize, usize))> {
    let span = |start: i32, len: i32, max: usize| {
        let a = (start.max(0) as usize / BLOCK).min(max);
        let b = (start.saturating_add(len).max(0) as usize).div_ceil(BLOCK).min(max);
        (a < b).then_some((a, b))
    };
    Some((span(r.x, r.w, bw)?, span(r.y, r.h, bh)?))
}

#[cfg(test)]
mod tests;
