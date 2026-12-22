//! Ready pictures in ordinary memory, for programs that draw them in their own way.

use crate::decoder::Decoder;
use anyhow::{ensure, Context, Result};
use slip_proto::tiles::Tile;

/// A decoded picture: BT.709 at video levels, with colour at half the size. Every part comes with its bytes per row.
pub struct Planes<'a> {
    pub size: (u32, u32),
    pub luma: (&'a [u8], usize),
    pub colour: Colour<'a>,
}

pub enum Colour<'a> {
    /// Both values next to each other.
    Pairs(&'a [u8], usize),
    /// Each in a plane of its own.
    Apart([(&'a [u8], usize); 2]),
}

/// One screen of the desktop as it looks now. Video fills in the blocks that changed, exact pixels replace blocks
/// that stopped moving.
pub struct Canvas {
    size: (u32, u32),
    pixels: Vec<u8>,
    decoder: Decoder,
    /// Changed areas whose picture has not come out of the decoder yet.
    pending: Vec<Tile>,
}

impl Canvas {
    pub fn new(gpu: bool) -> Self {
        Self { size: (0, 0), pixels: vec![], decoder: Decoder::new(gpu), pending: vec![] }
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Four bytes a pixel: blue, green, red and 255. No space between rows.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn describe(&self) -> String {
        self.decoder.describe()
    }

    /// Prepares for the frames of another connection. What there is stays visible until they come.
    pub fn reset(&mut self) {
        self.decoder.reset();
        self.pending.clear();
    }

    /// Prepares for pictures of this size. Returns whether that is another one.
    pub fn set_size(&mut self, size: (u32, u32)) -> Result<bool> {
        if self.size == size {
            return Ok(false);
        }
        ensure!((16..=8192).contains(&size.0) && (16..=8192).contains(&size.1), "unusable picture size {size:?}");
        self.reset();
        self.size = size;
        self.pixels.clear();
        self.pixels.resize(size.0 as usize * size.1 as usize * 4, 0);
        self.pixels.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        Ok(true)
    }

    /// Decodes one frame. Returns the areas that look different now.
    pub fn decode(&mut self, data: &[u8], changed: Vec<Tile>) -> Result<Vec<Tile>> {
        self.pending.extend(changed);
        let Some(p) = self.decoder.decode(data, self.size)? else { return Ok(vec![]) };
        let areas = merge_rows(std::mem::take(&mut self.pending));
        for t in &areas {
            paint(&mut self.pixels, &p, *t);
        }
        Ok(areas)
    }

    /// Puts exact pixels in place. `bgra` holds all tiles one after the other, all inside the picture.
    pub fn exact(&mut self, tiles: &[Tile], bgra: &[u8]) -> Result<()> {
        let (width, mut rest) = (self.size.0 as usize * 4, bgra);
        for t in tiles {
            ensure!(t.x + t.w <= self.size.0 && t.y + t.h <= self.size.1, "exact pixels outside the picture");
            let (now, after) = rest.split_at_checked((t.w * t.h * 4) as usize).context("exact pixels are missing")?;
            rest = after;
            for (y, row) in now.chunks_exact(t.w as usize * 4).enumerate() {
                let start = (t.y as usize + y) * width + t.x as usize * 4;
                let to = &mut self.pixels[start..start + row.len()];
                for (o, i) in to.chunks_exact_mut(4).zip(row.chunks_exact(4)) {
                    o.copy_from_slice(&[i[0], i[1], i[2], 255]);
                }
            }
        }
        Ok(())
    }
}

/// Joins areas that sit exactly below each other, so there is less to draw.
/// Expects them in reading order, as they come out of a frame.
pub fn merge_rows(tiles: Vec<Tile>) -> Vec<Tile> {
    let mut out: Vec<Tile> = Vec::with_capacity(tiles.len());
    for t in tiles {
        let above = out.iter_mut().rev().take(64).find(|o| o.x == t.x && o.w == t.w && o.y + o.h == t.y);
        match above {
            Some(o) => o.h += t.h,
            None => out.push(t),
        }
    }
    out
}

/// Turns one area of a decoded picture into BGRA. It is inside the picture.
fn paint(to: &mut [u8], p: &Planes, t: Tile) {
    let (width, x, w) = (p.size.0 as usize, t.x as usize, t.w as usize);
    for y in t.y as usize..(t.y + t.h) as usize {
        let luma = &p.luma.0[y * p.luma.1 + x..][..w];
        let out = &mut to[(y * width + x) * 4..][..w * 4];
        match &p.colour {
            Colour::Pairs(c, stride) => {
                let c = &c[y / 2 * stride..];
                row(out, luma, x, |i| (c[i * 2], c[i * 2 + 1]));
            }
            Colour::Apart([(u, su), (v, sv)]) => {
                let (u, v) = (&u[y / 2 * su..], &v[y / 2 * sv..]);
                row(out, luma, x, |i| (u[i], v[i]));
            }
        }
    }
}

#[inline(always)]
fn row(out: &mut [u8], luma: &[u8], x: usize, colour: impl Fn(usize) -> (u8, u8)) {
    // BT.709 video levels to full-range colour, in 65536ths.
    let put = |o: &mut [u8], y: u8, r: i32, g: i32, b: i32| {
        let y = (i32::from(y) - 16) * 76309 + 32768;
        let c = |v: i32| (v >> 16).clamp(0, 255) as u8;
        o.copy_from_slice(&[c(y + b), c(y + g), c(y + r), 255]);
    };
    let at = |i: usize| {
        let (u, v) = colour(i);
        let (u, v) = (i32::from(u) - 128, i32::from(v) - 128);
        (v * 117489, u * -13975 - v * 34925, u * 138438)
    };
    // Areas begin at whole blocks, so always at an even pixel.
    for (i, (o, y)) in out.chunks_mut(8).zip(luma.chunks(2)).enumerate() {
        let (r, g, b) = at(x / 2 + i);
        for (o, y) in o.chunks_exact_mut(4).zip(y) {
            put(o, *y, r, g, b);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn areas_below_each_other_are_joined() {
        let t = |x, y, w, h| Tile { x, y, w, h };
        let rows = vec![t(0, 0, 32, 16), t(64, 0, 16, 16), t(0, 16, 32, 16), t(64, 16, 32, 16), t(0, 48, 32, 16)];
        assert_eq!(merge_rows(rows), [t(0, 0, 32, 32), t(64, 0, 16, 16), t(64, 16, 32, 16), t(0, 48, 32, 16)]);
    }

    #[test]
    fn colours_come_out_right_and_only_inside_the_area() {
        // Red in BT.709 at video levels is 63, 102, 240.
        let (luma, u, v) = (vec![63; 32 * 32], vec![102; 16 * 16], vec![240; 16 * 16]);
        let pairs: Vec<u8> = u.iter().zip(&v).flat_map(|(u, v)| [*u, *v]).collect();
        for colour in [Colour::Pairs(&pairs, 32), Colour::Apart([(&u, 16), (&v, 16)])] {
            let mut px = vec![7; 32 * 32 * 4];
            paint(&mut px, &Planes { size: (32, 32), luma: (&luma, 32), colour }, Tile { x: 16, y: 16, w: 16, h: 16 });
            let at = |x: usize, y: usize| &px[(y * 32 + x) * 4..][..4];
            assert_eq!(at(15, 16), [7; 4]);
            assert_eq!(at(16, 15), [7; 4]);
            for c in [at(16, 16), at(31, 31)] {
                assert!(c[0] <= 2 && c[1] <= 2 && c[2] >= 253 && c[3] == 255, "{c:?}");
            }
        }
    }

    #[test]
    fn exact_pixels_land_in_place() {
        let mut c = Canvas::new(false);
        assert!(c.set_size((32, 16)).unwrap());
        assert!(!c.set_size((32, 16)).unwrap());
        c.exact(&[Tile { x: 16, y: 0, w: 16, h: 16 }], &[9; 16 * 16 * 4]).unwrap();
        assert_eq!(c.pixels()[15 * 4..17 * 4], [0, 0, 0, 255, 9, 9, 9, 255]);
        assert!(c.exact(&[Tile { x: 32, y: 0, w: 16, h: 16 }], &[0; 1024]).is_err());
    }
}
