//! Small changes as a still image. Video codecs go over the whole picture for every frame, however little of it is new, and
//! what comes into view for the first time cannot be predicted from earlier pictures anyway.

use anyhow::{Context, Result};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use slip_proto::tiles::{still_places, unpack_blocks, BLOCK};

/// How a still image is made.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    /// 1 to 100, as in JPEG.
    pub quality: u8,
    /// Every pixel has a color of its own. Better for text, and slower.
    pub full_color: bool,
}

/// Blocks of a picture that go into one image.
pub struct Still {
    bgra: Vec<u8>,
    size: (u32, u32),
}

impl Still {
    /// Collects the blocks in this list out of a tightly packed picture.
    pub fn new(bgra: &[u8], (w, h): (usize, usize), blocks: &[u8]) -> Result<Self> {
        let (places, size) = still_places(&unpack_blocks(blocks, w as u32, h as u32)?);
        let stride = size.0 as usize * 4;
        let mut all = vec![0; stride * size.1 as usize];
        for (t, x, y) in places {
            let (len, full) = (t.w as usize * 4, t.w.next_multiple_of(BLOCK) as usize * 4);
            for row in 0..BLOCK {
                // Beyond the picture's edge its last pixels go on, which costs the least.
                let from = ((t.y + row.min(t.h - 1)) as usize * w + t.x as usize) * 4;
                let to = &mut all[(y + row) as usize * stride + x as usize * 4..][..full];
                to[..len].copy_from_slice(&bgra[from..from + len]);
                let last = [to[len - 4], to[len - 3], to[len - 2], to[len - 1]];
                to[len..].chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&last));
            }
        }
        Ok(Self { bgra: all, size })
    }

    pub fn blocks(&self) -> u32 {
        self.size.0 * self.size.1 / (BLOCK * BLOCK)
    }

    pub fn encode(&self, look: Look) -> Result<Vec<u8>> {
        let Self { bgra, size } = self;
        let mut out = Vec::with_capacity(bgra.len() / 16);
        let mut e = Encoder::new(&mut out, look.quality);
        e.set_sampling_factor(if look.full_color { SamplingFactor::F_1_1 } else { SamplingFactor::F_2_2 });
        e.encode(bgra, size.0 as u16, size.1 as u16, ColorType::Bgra).context("cannot make a still image")?;
        Ok(out)
    }
}
