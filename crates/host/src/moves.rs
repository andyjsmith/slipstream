//! Finds areas that only moved, such as a dragged window or a scrolled page, by looking at the pictures. Hardly any desktop
//! says so by itself. The viewer then copies pixels it has, which costs neither encoding nor bandwidth nor sharpness.
//!
//! Patterns that stand out in the last picture are looked up in the new one, and vote on how far things went. The best
//! votes are then checked pixel by pixel, so a move is never wrong, only missed at times.

use slip_proto::tiles::{Move, Tile, BLOCK as SIDE};
use std::{collections::HashMap, time::{Duration, Instant}};

const BLOCK: usize = SIDE as usize;
/// Fewer changed blocks than this are left to the encoder.
const WORTH: usize = 24;
/// Different movements in one picture.
const MOST_WAYS: usize = 3;
const MOST_MOVES: usize = 400;
/// Pixels to search in at once. A strip of a window is enough to see where all of it went.
const STRIP_PIXELS: usize = 100_000;
/// Strips to try in one picture, before what is left counts as new.
const MOST_STRIPS: usize = 5;
const SLOTS: usize = 1 << 16;
/// How far a pattern reaches to the right and down.
const REACH: (usize, usize) = (10, 8);
/// Every how many rows of the new picture are looked at.
const STEP: usize = 4;

/// Steps in which the age of pixels is counted.
const TICK: Duration = Duration::from_millis(16);
/// The viewer has this pixel exactly.
const EXACT: u16 = 0;

pub struct Moves {
    /// The picture that the viewer has, apart from what the video lost.
    seen: Vec<u8>,
    /// Where the next picture is put together. The two trade places then, as copying whole films would take longer than all
    /// the rest.
    pub coming: Vec<u8>,
    /// Blocks of `coming` that differ from `seen`.
    stale: Vec<bool>,
    /// For every pixel, `EXACT` or when it came as video. It moves along, so what has long been the same can become exact
    /// even while it moves.
    since: Vec<u16>,
    lifted: Vec<u16>,
    start: Instant,
    searched: Instant,
    size: (usize, usize),
    slots: Vec<(u32, u32)>,
    /// Searches in a row that found nothing, and how many pictures to skip for it: a film never moves as a whole.
    misses: u32,
    skip: u32,
    /// The strip that said the most last time.
    good: usize,
}

/// The bytes of a pixel that count.
const COLOR: u32 = 0xff_ffff;
const EMPTY: u32 = u32::MAX;
const TWICE: u32 = u32::MAX - 1;

impl Moves {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            seen: vec![], coming: vec![], stale: vec![], since: vec![], lifted: vec![], start: now, searched: now, size: (0, 0), slots: vec![], misses: 0, skip: 0, good: 0,
        }
    }

    /// The time as `since` has it, never `EXACT`.
    fn tick(&self) -> u16 {
        (self.start.elapsed().as_millis() / TICK.as_millis() % u128::from(u16::MAX)) as u16 + 1
    }

    /// Prepares for pictures of this size. `restart` has to follow.
    pub fn resize(&mut self, (w, h): (usize, usize)) {
        self.size = (w, h);
        self.seen = vec![0; w * h * 4];
        self.coming = vec![0; w * h * 4];
        self.stale = vec![true; w.div_ceil(BLOCK) * h.div_ceil(BLOCK)];
    }

    /// The last picture that was taken in.
    pub fn picture(&self) -> &[u8] {
        &self.seen
    }

    /// Takes in all of `coming`, which the viewer gets as video.
    pub fn restart(&mut self) {
        let (w, h) = self.size;
        std::mem::swap(&mut self.seen, &mut self.coming);
        self.stale.fill(true);
        self.since.clear();
        self.since.resize(w * h, self.tick());
        (self.misses, self.skip) = (0, 0);
    }

    /// Takes in the next picture, whose changed blocks are in `coming`. Those that the viewer has already, here or elsewhere,
    /// are no longer `changed` after. `surely`: they all differ from the last picture, so there is no need to look.
    pub fn next(&mut self, changed: &mut [bool], surely: bool) -> Vec<Move> {
        let (w, h) = self.size;
        let bw = w.div_ceil(BLOCK);
        let mut count = 0;
        let mut coming = std::mem::take(&mut self.coming);
        for (i, (c, stale)) in changed.iter_mut().zip(&mut self.stale).enumerate() {
            let t = block(i, w, h);
            if *c {
                // It may have changed back since the last picture.
                *c = surely || !same(&coming, &self.seen, w, t, (0, 0));
                count += usize::from(*c);
            } else if *stale {
                copy(&self.seen, &mut coming, w, t);
            }
            *stale = *c;
        }
        let bgra = &coming[..];
        let mut moves = vec![];
        if count >= WORTH {
            // After a pause, this is something new. A drag should not begin with skipped pictures because of a film before.
            if self.searched.elapsed() > Duration::from_millis(100) {
                (self.misses, self.skip) = (0, 0);
            }
            self.searched = Instant::now();
            if self.skip > 0 {
                self.skip -= 1;
            } else {
                moves = self.search(bgra, changed, bw);
                self.misses = if moves.is_empty() { self.misses + 1 } else { 0 };
                self.skip = (self.misses / 2).min(8);
            }
        }
        for i in (0..changed.len()).filter(|i| changed[*i]) {
            let t = block(i, w, h);
            self.mark(&t, false);
        }
        self.coming = std::mem::replace(&mut self.seen, coming);
        moves
    }

    fn search(&mut self, bgra: &[u8], changed: &mut [bool], bw: usize) -> Vec<Move> {
        let (w, h) = self.size;
        let (mut x0, mut x1, mut y0, mut y1) = (bw, 0, h, 0);
        for i in (0..changed.len()).filter(|i| changed[*i]) {
            (x0, x1) = (x0.min(i % bw), x1.max(i % bw + 1));
            (y0, y1) = (y0.min(i / bw * BLOCK), y1.max((i / bw + 1) * BLOCK));
        }
        let (area, y1) = ((x0, x1), y1.min(h));
        let (left, right) = (x0 * BLOCK, (x1 * BLOCK).min(w));
        let strip = (STRIP_PIXELS / (y1 - y0).max(1)).clamp(160, right - left + 160);
        // After a miss, a glance has to do.
        let strips = (right - left).div_ceil(strip).min(if self.misses == 0 { MOST_STRIPS } else { 2 });
        let mut rest = changed.iter().filter(|c| **c).count();
        // Around a moving window, a wide shadow is new in every picture.
        let enough = rest / 2;
        // The block numbers of one movement in reading order, before they become areas.
        let mut ways: Vec<Option<(i32, i32)>> = vec![None; changed.len()];
        let mut tried: Vec<(i32, i32)> = vec![];
        let (mut most, mut begun) = (0, false);
        // Spread evenly from edge to edge.
        let start_of = |n: usize| left + (right - left).saturating_sub(strip) * n / (strips - 1).max(1);
        let mut left_over: Vec<usize> = (0..strips).collect();
        let mut n = self.good.min(strips - 1);
        while rest > enough && !left_over.is_empty() {
            if begun {
                // On with where most is unexplained.
                let open = |n: usize| {
                    let columns = start_of(n) / BLOCK..(start_of(n) + strip).min(right).div_ceil(BLOCK);
                    (y0 / BLOCK..y1.div_ceil(BLOCK)).map(|by| columns.clone().filter(|bx| changed[by * bw + bx] && ways[by * bw + bx].is_none()).count()).sum::<usize>()
                };
                n = left_over.iter().copied().max_by_key(|n| open(*n)).unwrap_or(0);
            }
            begun = true;
            left_over.retain(|o| *o != n);
            let start = start_of(n);
            let mut best = 0;
            let mut all: Vec<(usize, (i32, i32), Vec<usize>)> = vec![];
            for way in self.vote(bgra, (start, (start + strip).min(right)), (y0, y1)) {
                if !tried.contains(&way) {
                    tried.push(way);
                    let fit = self.fitting(bgra, changed, &ways, way, area, (y0, y1));
                    all.push((fit.iter().filter(|i| changed[**i]).count(), way, fit));
                }
            }
            // Plain areas fit almost any movement, so the one that explains most comes first.
            all.sort_by_key(|f| std::cmp::Reverse(f.0));
            for (_, way, mut fit) in all {
                fit.retain(|i| ways[*i].is_none());
                let gain = fit.iter().filter(|i| changed[**i]).count();
                if gain >= WORTH / 3 {
                    rest -= gain;
                    best = best.max(gain);
                    fit.into_iter().for_each(|i| ways[i] = Some(way));
                }
            }
            if best > most {
                (most, self.good) = (best, n);
            }
            // Where most was unexplained, nothing new turned up. The rest is what came into view, not what moved.
            if best == 0 && most > 0 {
                break;
            }
        }
        if ways.iter().all(|w| w.is_none()) {
            return vec![];
        }
        let mut moves = self.areas(&ways, changed, bw);
        if moves.len() > MOST_MOVES {
            moves.sort_by_key(|m| std::cmp::Reverse(m.to.w * m.to.h));
            moves.truncate(MOST_MOVES);
        }
        self.lifted.clear();
        for m in &moves {
            for y in m.y..m.y + m.to.h {
                self.lifted.extend_from_slice(&self.since[y as usize * w + m.x as usize..][..m.to.w as usize]);
            }
        }
        let mut lifted = &self.lifted[..];
        for m in &moves {
            for y in m.to.y..m.to.y + m.to.h {
                let (row, rest) = lifted.split_at(m.to.w as usize);
                self.since[y as usize * w + m.to.x as usize..][..row.len()].copy_from_slice(row);
                lifted = rest;
            }
        }
        for m in &moves {
            for by in m.to.y / SIDE..(m.to.y + m.to.h).div_ceil(SIDE) {
                let start = by as usize * bw;
                changed[start + (m.to.x / SIDE) as usize..start + (m.to.x + m.to.w).div_ceil(SIDE) as usize].fill(false);
            }
        }
        moves
    }

    /// The blocks in this area that show what was this far away before.
    fn fitting(
        &self, bgra: &[u8], changed: &[bool], taken: &[Option<(i32, i32)>], way: (i32, i32), xs: (usize, usize), (y0, y1): (usize, usize),
    ) -> Vec<usize> {
        let (w, h) = self.size;
        let bw = w.div_ceil(BLOCK);
        let fits = |i: &usize| {
            let t = block(*i, w, h);
            // Blocks that look the same after the move as before keep areas in one piece, unless they get worse. Plain ones
            // cost next to nothing to send and come out right. Copies would spread the errors that edges leave around
            // them: a dragged window drew colored lines across itself that way.
            taken[*i].is_none()
                && source(&t, way, (w, h))
                && same(bgra, &self.seen, w, t, way)
                && (self.is_crisp(t, way) || if changed[*i] { !plain(bgra, w, t) } else { !self.is_crisp(t, (0, 0)) })
        };
        (y0 / BLOCK..y1.div_ceil(BLOCK)).flat_map(|by| by * bw + xs.0..by * bw + xs.1).filter(fits).collect()
    }

    /// Joins blocks that moved the same way.
    fn areas(&self, ways: &[Option<(i32, i32)>], changed: &[bool], bw: usize) -> Vec<Move> {
        let (w, h) = self.size;
        let mut out: Vec<Move> = vec![];
        // The areas that reach down to the row above.
        let mut open: Vec<usize> = vec![];
        for by in 0..ways.len() / bw {
            let (row, moved) = (&ways[by * bw..][..bw], &changed[by * bw..][..bw]);
            let (mut x, mut now) = (0, vec![]);
            while x < bw {
                let (Some(way), true) = (row[x], moved[x]) else {
                    x += 1;
                    continue;
                };
                let len = row[x..].iter().take_while(|v| **v == Some(way)).count();
                let len = moved[x..x + len].iter().rposition(|c| *c).map_or(1, |l| l + 1);
                let (a, b) = (block(by * bw + x, w, h), block(by * bw + x + len - 1, w, h));
                let to = Tile { w: b.x + b.w - a.x, ..a };
                let from = (to.x.wrapping_add_signed(-way.0), to.y.wrapping_add_signed(-way.1));
                let above = open.iter().copied().find(|i| {
                    let m = &out[*i];
                    (m.to.x, m.to.w, m.x, m.y + m.to.h) == (to.x, to.w, from.0, from.1)
                });
                now.push(above.unwrap_or(out.len()));
                match above {
                    Some(i) => out[i].to.h += to.h,
                    None => out.push(Move { to, x: from.0, y: from.1 }),
                }
                x += len;
            }
            open = now;
        }
        out
    }

    /// The likeliest movements in this area, best first.
    fn vote(&mut self, bgra: &[u8], (x0, x1): (usize, usize), (y0, y1): (usize, usize)) -> Vec<(i32, i32)> {
        if x1 - x0 < BLOCK * 2 || y1 - y0 < BLOCK * 2 {
            return vec![];
        }
        let (w, len) = (self.size.0, x1 - x0 - REACH.0);
        self.slots.clear();
        self.slots.resize(SLOTS, (0, EMPTY));
        let (mut pixels, mut upper, mut lower) = (vec![0; x1 - x0], vec![0; len], vec![vec![0; len]; REACH.1]);
        let (mut used, mut places) = (0, vec![]);
        // Going up, so that the rows below are known.
        for y in (y0..y1).rev() {
            hash_row(&self.seen[(y * w + x0) * 4..][..(x1 - x0) * 4], &mut pixels, &mut upper);
            if y + REACH.1 < y1 && used < SLOTS / 2 {
                stand_out(&pixels, &upper, &lower[y % REACH.1], &mut places, |x, hash| {
                    let mut at = slot(hash);
                    while self.slots[at].1 != EMPTY && self.slots[at].0 != hash {
                        at = (at + 1) % SLOTS;
                    }
                    let new = self.slots[at].1 == EMPTY;
                    used += usize::from(new);
                    self.slots[at] = (hash, if new { (y * w + x0 + x) as u32 } else { TWICE });
                });
            }
            std::mem::swap(&mut upper, &mut lower[y % REACH.1]);
        }
        let mut votes: HashMap<(i32, i32), u32> = HashMap::new();
        let mut below = vec![0; len];
        for y in (y0..y1 - REACH.1).step_by(STEP) {
            hash_row(&bgra[((y + REACH.1) * w + x0) * 4..][..(x1 - x0) * 4], &mut pixels, &mut below);
            hash_row(&bgra[(y * w + x0) * 4..][..(x1 - x0) * 4], &mut pixels, &mut upper);
            stand_out(&pixels, &upper, &below, &mut places, |x, hash| {
                let mut at = slot(hash);
                while self.slots[at].1 != EMPTY && self.slots[at].0 != hash {
                    at = (at + 1) % SLOTS;
                }
                let was = self.slots[at].1;
                if was < TWICE {
                    let (was, x) = (was as usize, x0 + x);
                    *votes.entry((x as i32 - (was % w) as i32, y as i32 - (was / w) as i32)).or_default() += 1;
                }
            });
        }
        votes.remove(&(0, 0));
        // Even a single vote counts, as a sparse window has few patterns. Every block is compared before it is moved.
        let mut votes: Vec<_> = votes.into_iter().collect();
        votes.sort_by_key(|v| (std::cmp::Reverse(v.1), v.0));
        let least = votes.first().map_or(0, |v| v.1 / 8);
        votes.into_iter().take_while(|v| v.1 >= least).take(MOST_WAYS).map(|v| v.0).collect()
    }

    /// Whether the viewer has exactly what goes to `t` with this movement.
    fn is_crisp(&self, t: Tile, way: (i32, i32)) -> bool {
        let (x, y) = (t.x.wrapping_add_signed(-way.0) as usize, t.y.wrapping_add_signed(-way.1) as usize);
        (y..y + t.h as usize).all(|y| youngest_of(&self.since[y * self.size.0 + x..][..t.w as usize], 0) == u16::MAX)
    }

    /// How long the viewer has had what a block shows, wherever it was then. None if it has the exact pixels.
    pub fn age(&self, block_index: usize) -> Option<Duration> {
        let (t, now) = (block(block_index, self.size.0, self.size.1), self.tick());
        let mut youngest = u16::MAX;
        for y in t.y as usize..(t.y + t.h) as usize {
            youngest = youngest.min(youngest_of(&self.since[y * self.size.0 + t.x as usize..][..t.w as usize], now));
        }
        (youngest != u16::MAX).then(|| TICK * u32::from(youngest))
    }

    /// Notes that the viewer gets the exact pixels of this area, or that it does not after all.
    pub fn mark(&mut self, t: &Tile, exact: bool) {
        let since = if exact { EXACT } else { self.tick() };
        for y in t.y as usize..(t.y + t.h) as usize {
            self.since[y * self.size.0 + t.x as usize..][..t.w as usize].fill(since);
        }
    }
}

fn block(i: usize, w: usize, h: usize) -> Tile {
    let bw = w.div_ceil(BLOCK);
    let (x, y) = (i % bw * BLOCK, i / bw * BLOCK);
    Tile { x: x as u32, y: y as u32, w: BLOCK.min(w - x) as u32, h: BLOCK.min(h - y) as u32 }
}

/// Whether the place it comes from is inside the picture.
fn source(t: &Tile, (dx, dy): (i32, i32), (w, h): (usize, usize)) -> bool {
    let (x, y) = (t.x as i32 - dx, t.y as i32 - dy);
    x >= 0 && y >= 0 && x as usize + t.w as usize <= w && y as usize + t.h as usize <= h
}

/// Whether an area shows what was this far away before. Only color counts, not the fourth byte.
fn same(now: &[u8], was: &[u8], w: usize, t: Tile, (dx, dy): (i32, i32)) -> bool {
    let (x, y) = (t.x.wrapping_add_signed(-dx) as usize, t.y.wrapping_add_signed(-dy) as usize);
    let len = t.w as usize * 4;
    (0..t.h as usize).all(|row| {
        same_colors(&now[((t.y as usize + row) * w + t.x as usize) * 4..][..len], &was[((y + row) * w + x) * 4..][..len])
    })
}

/// Whether an area has only one color.
fn plain(bgra: &[u8], w: usize, t: Tile) -> bool {
    let row = |y: usize| &bgra[((t.y as usize + y) * w + t.x as usize) * 4..][..t.w as usize * 4];
    let first = row(0);
    same_colors(&first[4..], &first[..first.len() - 4]) && (1..t.h as usize).all(|y| same_colors(row(y), first))
}

/// Makes a second version of a function for processors with AVX2, which most have, and picks one at run time.
macro_rules! faster {
    ($(#[$doc:meta])* $vis:vis fn $name:ident($($arg:ident: $t:ty),*) $(-> $r:ty)? $body:block) => {
        $(#[$doc])*
        #[inline]
        $vis fn $name($($arg: $t),*) $(-> $r)? {
            #[inline(always)]
            fn any($($arg: $t),*) $(-> $r)? $body
            #[cfg(target_arch = "x86_64")]
            {
                #[target_feature(enable = "avx2")]
                fn avx2($($arg: $t),*) $(-> $r)? {
                    any($($arg),*)
                }
                if std::arch::is_x86_feature_detected!("avx2") {
                    // SAFETY: the processor has it.
                    return unsafe { avx2($($arg),*) };
                }
            }
            any($($arg),*)
        }
    };
}

faster! {
    /// Whether two rows of pixels look the same. The fourth byte is padding, and some desktops leave junk there.
    pub fn same_colors(a: &[u8], b: &[u8]) -> bool {
        let mut different = 0;
        // Plain loops, because calls into iterators may stay outside of the faster version.
        for (a, b) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0) {
            different |= u32::from_le_bytes(*a) ^ u32::from_le_bytes(*b);
        }
        different & COLOR == 0
    }
}

faster! {
    /// How many ticks ago the newest of these came. The highest number stands for exact ones.
    fn youngest_of(since: &[u16], now: u16) -> u16 {
        let mut youngest = u16::MAX;
        for s in since {
            let age = if *s == EXACT { u16::MAX } else { now.wrapping_sub(*s).min(u16::MAX - 1) };
            youngest = if age < youngest { age } else { youngest };
        }
        youngest
    }
}

faster! {
    /// A number for each place in a row that depends on the pixels up to `REACH` further right.
    fn hash_row(row: &[u8], pixels: &mut [u32], out: &mut [u32]) {
        for (to, p) in pixels.iter_mut().zip(row.as_chunks::<4>().0) {
            *to = u32::from_le_bytes(*p) & COLOR;
        }
        let n = out.len();
        let (a, b, c, d, e) = (&pixels[..n], &pixels[1..][..n], &pixels[3..][..n], &pixels[6..][..n], &pixels[REACH.0..][..n]);
        for i in 0..n {
            out[i] = a[i] ^ b[i].rotate_left(5) ^ c[i].rotate_left(11) ^ d[i].rotate_left(17) ^ e[i].rotate_left(23);
        }
    }
}

faster! {
    /// Picks about one place in 32, by its own look and not by where it is.
    fn pick(hashes: &[u32], places: &mut Vec<u32>) {
        places.clear();
        let picked = |h: u32| (h ^ (h >> 9) ^ (h >> 18)) & 31 == 0;
        for (n, part) in hashes.chunks(16).enumerate() {
            // Most have none, and that is quick to see for all of them at once.
            let mut any = false;
            for h in part {
                any |= picked(*h);
            }
            if any {
                places.extend(part.iter().enumerate().filter(|(_, h)| picked(**h)).map(|(i, _)| (n * 16 + i) as u32));
            }
        }
    }
}

/// Goes through the places that stand out. Those without any pattern say nothing.
#[inline(always)]
fn stand_out(pixels: &[u32], upper: &[u32], lower: &[u32], places: &mut Vec<u32>, mut found: impl FnMut(usize, u32)) {
    pick(upper, places);
    for x in places.iter().map(|x| *x as usize) {
        if pixels[x] != pixels[x + 3] || pixels[x] != pixels[x + REACH.0] {
            found(x, upper[x].wrapping_mul(0x9e37_79b1) ^ lower[x].wrapping_mul(0x85eb_ca77).rotate_left(13));
        }
    }
}

fn copy(from: &[u8], to: &mut [u8], w: usize, t: Tile) {
    for y in t.y as usize..(t.y + t.h) as usize {
        let part = (y * w + t.x as usize) * 4..(y * w + (t.x + t.w) as usize) * 4;
        to[part.clone()].copy_from_slice(&from[part]);
    }
}

fn slot(hash: u32) -> usize {
    (hash.wrapping_mul(0xc2b2_ae35) >> 16) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u32);
    impl Rng {
        fn next(&mut self, below: usize) -> usize {
            self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
            (self.0 >> 8) as usize % below
        }
    }

    /// Something like text: marks on a plain ground.
    fn text(w: usize, h: usize, r: &mut Rng) -> Vec<u8> {
        let mut px = [30u8, 30, 30, 9].repeat(w * h);
        for _ in 0..w * h / 40 {
            let (x, y, c) = (r.next(w - 6), r.next(h), r.next(200) as u8 + 40);
            px[(y * w + x) * 4..][..(1 + r.next(5)) * 4].fill(c);
        }
        px
    }

    fn put(to: &mut [u8], w: usize, h: usize, from: &[u8], fw: usize, (x, y): (i32, i32)) {
        for (row, line) in from.chunks_exact(fw * 4).enumerate() {
            for (col, p) in line.chunks_exact(4).enumerate() {
                let (x, y) = (x + col as i32, y + row as i32);
                if (0..w as i32).contains(&x) && (0..h as i32).contains(&y) {
                    to[(y as usize * w + x as usize) * 4..][..4].copy_from_slice(p);
                }
            }
        }
    }

    fn start(m: &mut Moves, bgra: &[u8], size: (usize, usize)) {
        m.resize(size);
        m.coming.copy_from_slice(&bgra[..size.0 * size.1 * 4]);
        m.restart();
    }

    /// Hands over only the blocks that changed.
    fn next(m: &mut Moves, bgra: &[u8], changed: &mut [bool]) -> Vec<Move> {
        let (w, h) = m.size;
        (0..changed.len()).filter(|i| changed[*i]).for_each(|i| copy(bgra, &mut m.coming, w, block(i, w, h)));
        let moves = m.next(changed, false);
        assert!(m.picture() == &bgra[..w * h * 4]);
        moves
    }

    /// What a viewer does, with video that loses nothing.
    fn play(canvas: &mut [u8], now: &[u8], w: usize, h: usize, moves: &[Move], changed: &[bool]) {
        slip_proto::tiles::check_moves(moves, w as u32, h as u32).unwrap();
        let old = canvas.to_vec();
        for m in moves {
            for y in 0..m.to.h {
                let at = |x: u32, y: u32| (y as usize * w + x as usize) * 4;
                let len = m.to.w as usize * 4;
                canvas[at(m.to.x, m.to.y + y)..][..len].copy_from_slice(&old[at(m.x, m.y + y)..][..len]);
            }
        }
        for i in (0..changed.len()).filter(|i| changed[*i]) {
            let t = block(i, w, h);
            for y in t.y..t.y + t.h {
                let at = (y as usize * w + t.x as usize) * 4;
                canvas[at..][..t.w as usize * 4].copy_from_slice(&now[at..][..t.w as usize * 4]);
            }
        }
    }

    #[test]
    fn a_dragged_window_moves_and_the_picture_stays_right() {
        let (w, h) = (1000, 602);
        let mut r = Rng(7);
        let (wall, window) = (text(w, h, &mut r), text(400, 300, &mut r));
        let mut now = wall.clone();
        put(&mut now, w, h, &window, 400, (100, 100));
        let mut m = Moves::new();
        start(&mut m, &now, (w, h));
        let mut canvas = now.clone();
        m.mark(&Tile { x: 0, y: 0, w: w as u32, h: h as u32 }, true);
        let (mut at, mut blocks) = ((100, 100), 0);
        for _ in 0..40 {
            at = (at.0 + r.next(61) as i32 - 25, at.1 + r.next(41) as i32 - 18);
            let before = std::mem::replace(&mut now, wall.clone());
            put(&mut now, w, h, &window, 400, at);
            // Which blocks change differs from picture to picture.
            let mut changed: Vec<bool> = (0..w.div_ceil(16) * h.div_ceil(16)).map(|i| !same(&now, &before, w, block(i, w, h), (0, 0))).collect();
            let moves = next(&mut m, &now, &mut changed);
            play(&mut canvas, &now, w, h, &moves, &changed);
            assert!(canvas == now);
            blocks += moves.iter().map(|m| m.to.w * m.to.h / 256).sum::<u32>();
            // Nothing that moved with the window lost its exact pixels.
            assert!((0..changed.len()).filter(|i| changed[*i]).all(|i| m.age(i).is_some()));
        }
        // The window has 475 blocks, and 88 of them lie across its edge.
        assert!(blocks > 40 * 330, "{blocks}");
        let inside = block((at.1 as usize / 16 + 9) * w.div_ceil(16) + at.0 as usize / 16 + 12, w, h);
        assert!(m.is_crisp(inside, (0, 0)));
    }

    /// Next to an edge, plain areas are a little off at the viewer. Copies must not spread that across a window.
    #[test]
    fn plain_areas_are_not_copied_from_where_they_are_off() {
        let (w, h) = (640, 480);
        let mut r = Rng(5);
        let wall = text(w, h, &mut r);
        let mut window = [250u8; 4].repeat(300 * 200);
        put(&mut window, 300, 200, &text(300, 30, &mut r), 300, (0, 0));
        let mut m = Moves::new();
        let mut before = wall.clone();
        put(&mut before, w, h, &window, 300, (40, 40));
        start(&mut m, &before, (w, h));
        let mut moved = 0;
        for i in 1..20 {
            let mut now = wall.clone();
            put(&mut now, w, h, &window, 300, (40 + i * 7, 40 + i * 5));
            let was: Vec<bool> = (0..40 * 30).map(|i| !same(&now, &before, w, block(i, w, h), (0, 0))).collect();
            let mut changed = was.clone();
            moved += next(&mut m, &now, &mut changed).len();
            for i in (0..was.len()).filter(|i| was[*i] && plain(&now, w, block(*i, w, h))) {
                assert!(changed[i]);
            }
            before = now;
        }
        assert!(moved > 0);
    }

    #[test]
    fn two_panes_scroll_at_once() {
        let (w, h) = (1280, 720);
        let mut r = Rng(3);
        let (a, b) = (text(600, 3000, &mut r), text(600, 3000, &mut r));
        let draw = |ya: i32, yb: i32| {
            let mut px = [80u8; 4].repeat(w * h);
            put(&mut px, w, h, &a, 600, (0, -ya));
            put(&mut px, w, h, &b, 600, (640, -yb));
            px
        };
        let mut m = Moves::new();
        let mut canvas = draw(0, 1000);
        start(&mut m, &canvas, (w, h));
        for i in 1..20 {
            let now = draw(i * 53, 1000 - i * 17);
            let mut changed = vec![true; 80 * 45];
            let moves = next(&mut m, &now, &mut changed);
            play(&mut canvas, &now, w, h, &moves, &changed);
            assert!(canvas == now);
            let left = changed.iter().filter(|c| **c).count();
            assert!(left < 420, "{left}");
        }
    }

    #[test]
    fn other_pictures_are_not_moves() {
        let (w, h) = (640, 480);
        let mut r = Rng(1);
        let mut m = Moves::new();
        start(&mut m, &text(w, h, &mut r), (w, h));
        for _ in 0..12 {
            m.searched = Instant::now();
            let mut changed = vec![true; 40 * 30];
            assert!(next(&mut m, &text(w, h, &mut r), &mut changed).is_empty());
            assert!(changed.iter().filter(|c| **c).count() > 1100);
        }
        assert!(m.skip > 0);
        // What is as before counts as such, even if marked.
        let seen = m.seen.clone();
        let mut changed = vec![true; 40 * 30];
        assert!(next(&mut m, &seen, &mut changed).is_empty() && !changed.contains(&true));
    }

    #[test]
    #[ignore = "measures time"]
    fn how_long_it_takes() {
        for (w, h) in [(1920, 1080), (3840, 2160)] {
            let mut r = Rng(5);
            let page = text(w, h + 400, &mut r);
            let mut m = Moves::new();
            start(&mut m, &page[..w * h * 4], (w, h));
            let films: Vec<Vec<u8>> = (0..2).map(|_| (0..w * h * 4).map(|_| r.next(250) as u8).collect()).collect();
            let time = |m: &mut Moves, bgra: &[u8]| {
                m.coming.copy_from_slice(&bgra[..w * h * 4]);
                let t = Instant::now();
                m.next(&mut vec![true; w.div_ceil(16) * h.div_ceil(16)], false);
                t.elapsed()
            };
            let scroll: Duration = (1..=20).map(|i| time(&mut m, &page[i * 20 * w * 4..])).sum();
            let noise: Duration = (0..20).map(|i| {
                (m.skip, m.misses) = (0, 0);
                time(&mut m, &films[i % 2])
            }).sum();
            println!("{w}x{h}: scrolling {:?}, noise {:?}", scroll / 20, noise / 20);
        }
    }
}
