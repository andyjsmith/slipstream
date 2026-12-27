//! Exact pixels for areas at rest, and the list of blocks a video frame touches.

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};

/// Side of a block in pixels. The same as an H.264 macroblock.
pub const BLOCK: u32 = 16;

/// An area in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tile {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// An area that shows what was elsewhere in the picture before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Move {
    pub to: Tile,
    /// Where it comes from.
    pub x: u32,
    pub y: u32,
}

impl Move {
    pub fn from(&self) -> Tile {
        Tile { x: self.x, y: self.y, ..self.to }
    }
}

/// Makes sure that everything moved lies inside the picture, before and after.
pub fn check_moves(moves: &[Move], width: u32, height: u32) -> Result<()> {
    let fits = |t: Tile| t.x.checked_add(t.w).is_some_and(|e| e <= width) && t.y.checked_add(t.h).is_some_and(|e| e <= height);
    ensure!(moves.iter().all(|m| m.to.w > 0 && m.to.h > 0 && fits(m.to) && fits(m.from())), "move outside the picture");
    // They never overlap, so more would be an attempt to keep the viewer busy.
    let area: u64 = moves.iter().map(|m| u64::from(m.to.w) * u64::from(m.to.h)).sum();
    ensure!(area <= u64::from(width) * u64::from(height), "more moves than picture");
    Ok(())
}

pub fn blocks_for(width: u32, height: u32) -> (usize, usize) {
    (width.div_ceil(BLOCK) as usize, height.div_ceil(BLOCK) as usize)
}

/// Lengths of alternating runs, starting with unchanged blocks, as LEB128 numbers.
pub fn pack_blocks(changed: impl Iterator<Item = bool>) -> Vec<u8> {
    let (mut out, mut state, mut run) = (vec![], false, 0u32);
    let mut put = |mut n: u32| loop {
        let b = (n & 0x7f) as u8;
        n >>= 7;
        out.push(if n > 0 { b | 0x80 } else { b });
        if n == 0 {
            break;
        }
    };
    for c in changed {
        if c != state {
            put(run);
            (state, run) = (c, 0);
        }
        run += 1;
    }
    if state {
        put(run);
    }
    out
}

/// Changed areas as strips one block high, clipped to the picture.
pub fn unpack_blocks(packed: &[u8], width: u32, height: u32) -> Result<Vec<Tile>> {
    let (bw, bh) = blocks_for(width, height);
    let (total, bw) = (bw * bh, bw);
    let (mut out, mut at, mut changed) = (vec![], 0usize, false);
    let mut bytes = packed.iter();
    while let Some(&first) = bytes.next() {
        let (mut n, mut b, mut shift) = ((first & 0x7f) as usize, first, 7);
        while b & 0x80 != 0 {
            b = *bytes.next().context("block list is cut short")?;
            ensure!(shift < 28, "block list has a bad number");
            n |= ((b & 0x7f) as usize) << shift;
            shift += 7;
        }
        let end = at + n;
        ensure!(end <= total, "block list is longer than the picture");
        while changed && at < end {
            let (row, col) = (at / bw, at % bw);
            let len = (end - at).min(bw - col);
            let (x, y) = (col as u32 * BLOCK, row as u32 * BLOCK);
            out.push(Tile { x, y, w: (len as u32 * BLOCK).min(width - x), h: BLOCK.min(height - y) });
            at += len;
        }
        at = end;
        changed = !changed;
    }
    Ok(out)
}

/// How many blocks lie side by side in a still image. Rows of blocks follow each other.
pub const STILLS_ACROSS: u32 = 64;

/// Where the blocks of a list are in a still image, which has them one after the other. Returns parts of the picture, each
/// with its place in the image, and the image's size.
pub fn still_places(strips: &[Tile]) -> (Vec<(Tile, u32, u32)>, (u32, u32)) {
    let (mut out, mut n) = (Vec::with_capacity(strips.len()), 0);
    for s in strips {
        let mut x = s.x;
        while x < s.x + s.w {
            let len = (s.x + s.w - x).div_ceil(BLOCK).min(STILLS_ACROSS - n % STILLS_ACROSS);
            let w = (len * BLOCK).min(s.x + s.w - x);
            out.push((Tile { x, w, ..*s }, n % STILLS_ACROSS * BLOCK, n / STILLS_ACROSS * BLOCK));
            (x, n) = (x + w, n + len);
        }
    }
    (out, (n.min(STILLS_ACROSS) * BLOCK, n.div_ceil(STILLS_ACROSS) * BLOCK))
}

/// Compresses BGRA pixels, given as rows of `width * 4` bytes for each tile in turn.
pub struct Packer(zstd::bulk::Compressor<'static>, Vec<u8>);

impl Packer {
    pub fn new() -> Result<Self> {
        Ok(Self(zstd::bulk::Compressor::new(1)?, vec![]))
    }
    /// `rows` are the pixel rows of all tiles in order.
    pub fn pack<'a>(&mut self, rows: impl Iterator<Item = &'a [u8]>) -> Result<Vec<u8>> {
        self.1.clear();
        for row in rows {
            // Storing each pixel's difference from its left neighbor makes smooth areas compress well.
            self.1.extend_from_slice(&row[..row.len().min(4)]);
            self.1.extend(row.iter().skip(4).zip(row).map(|(p, left)| p.wrapping_sub(*left)));
        }
        Ok(self.0.compress(&self.1)?)
    }
}

/// Reverses [`Packer::pack`]: the pixels of all tiles, one after another.
pub fn unpack(tiles: &[Tile], width: u32, height: u32, data: &[u8]) -> Result<Vec<u8>> {
    let mut size = 0usize;
    for t in tiles {
        let fits = |start: u32, len: u32, max: u32| len > 0 && start.checked_add(len).is_some_and(|e| e <= max);
        ensure!(fits(t.x, t.w, width) && fits(t.y, t.h, height), "tile outside the picture");
        size += t.w as usize * t.h as usize * 4;
        ensure!(size <= width as usize * height as usize * 4, "more tiles than picture");
    }
    let mut px = zstd::bulk::decompress(data, size).context("damaged tile data")?;
    ensure!(px.len() == size, "tile data has the wrong size");
    let mut rest = &mut px[..];
    for t in tiles {
        let (tile, after) = rest.split_at_mut((t.w * t.h * 4) as usize);
        for row in tile.chunks_exact_mut(t.w as usize * 4) {
            for i in 4..row.len() {
                row[i] = row[i].wrapping_add(row[i - 4]);
            }
        }
        rest = after;
    }
    Ok(px)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_of_a_still_image_follow_each_other() {
        let t = |x, y, w, h| Tile { x, y, w, h };
        // 60 blocks, then a strip that has to go on in the next row, whose last block is cut off by the picture's edge.
        let (places, size) = still_places(&[t(0, 0, 960, 16), t(1600, 1072, 88, 8)]);
        assert_eq!(places, [(t(0, 0, 960, 16), 0, 0), (t(1600, 1072, 64, 8), 960, 0), (t(1664, 1072, 24, 8), 0, 16)]);
        assert_eq!(size, (1024, 32));
        assert_eq!(still_places(&[t(16, 16, 16, 16)]).1, (16, 16));
    }

    #[test]
    fn block_lists_round_trip() {
        // 100x40 pixels: 7 by 3 blocks, the last column 4 wide and the last row 8 high.
        let on = [0usize, 1, 6, 7, 8, 20];
        let packed = pack_blocks((0..21).map(|i| on.contains(&i)));
        let t = |x, y, w, h| Tile { x, y, w, h };
        assert_eq!(
            unpack_blocks(&packed, 100, 40).unwrap(),
            [t(0, 0, 32, 16), t(96, 0, 4, 16), t(0, 16, 32, 16), t(96, 32, 4, 8)]
        );
        assert!(unpack_blocks(&pack_blocks((0..21).map(|_| false)), 100, 40).unwrap().is_empty());
        let all = pack_blocks((0..8160).map(|_| true));
        assert!(all.len() <= 3);
        assert_eq!(unpack_blocks(&all, 1920, 1080).unwrap().len(), 68);
    }

    #[test]
    fn moves_stay_inside() {
        let m = |x, y, fx, fy| Move { to: Tile { x, y, w: 16, h: 16 }, x: fx, y: fy };
        assert!(check_moves(&[m(0, 0, 84, 24), m(84, 24, 0, 0)], 100, 40).is_ok());
        for bad in [m(85, 0, 0, 0), m(0, 0, 0, 25), m(0, 0, u32::MAX, 0)] {
            assert!(check_moves(&[bad], 100, 40).is_err());
        }
        assert!(check_moves(&[m(0, 0, 1, 1); 16], 100, 40).is_err());
    }

    #[test]
    fn hostile_block_lists_are_errors() {
        assert!(unpack_blocks(&[0, 0xff], 100, 40).is_err());
        assert!(unpack_blocks(&[0, 22], 100, 40).is_err());
        assert!(unpack_blocks(&[0xff; 9], 100, 40).is_err());
    }

    #[test]
    fn pixels_round_trip_exactly() {
        let tiles = [Tile { x: 0, y: 0, w: 16, h: 16 }, Tile { x: 90, y: 32, w: 10, h: 8 }];
        let px: Vec<u8> = (0..(256 + 80) * 4u32).map(|i| (i * i / 7) as u8).collect();
        let (a, b) = px.split_at(1024);
        let data = Packer::new().unwrap().pack(a.chunks(64).chain(b.chunks(40))).unwrap();
        assert_eq!(unpack(&tiles, 100, 40, &data).unwrap(), px);
        assert!(unpack(&tiles, 99, 40, &data).is_err());
        assert!(unpack(&tiles[..1], 100, 40, &data).is_err());
        assert!(unpack(&tiles, 100, 40, &data[..data.len() / 2]).is_err());
    }
}
