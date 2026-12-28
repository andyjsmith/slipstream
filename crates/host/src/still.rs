//! Small changes as a still image. Video codecs go over the whole picture for every frame, however little of it is new, and
//! what comes into view for the first time cannot be predicted from earlier pictures anyway.

use anyhow::{Context, Result};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use slip_proto::tiles::{still_places, unpack_blocks, BLOCK};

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

    /// The quality is 1 to 100, as in JPEG.
    pub fn encode(&self, quality: u8) -> Result<Vec<u8>> {
        let Self { bgra, size } = self;
        let mut out = Vec::with_capacity(bgra.len() / 16);
        let mut e = Encoder::new(&mut out, quality);
        // Every pixel has a color of its own. With fewer colors than pixels, decoders blend those of neighbors, and in this
        // image the neighbors come from elsewhere on the screen. That gave lines in wrong colors.
        e.set_sampling_factor(SamplingFactor::F_1_1);
        e.encode(bgra, size.0 as u16, size.1 as u16, ColorType::Bgra).context("cannot make a still image")?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zune_jpeg::{zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions}, JpegDecoder};

    #[test]
    fn colors_stay_in_their_blocks() {
        // Red above blue, and next to it in the image.
        let (w, h) = (1024usize, 32usize);
        let color = |x: usize, y: usize| if (x / 16 + y / 16) % 2 == 0 { [0, 0, 220, 255] } else { [220, 0, 0, 255] };
        let bgra: Vec<u8> = (0..w * h).flat_map(|i| color(i % w, i / w)).collect();
        let all = slip_proto::tiles::pack_blocks((0..w * h / 256).map(|_| true));
        let data = Still::new(&bgra, (w, h), &all).unwrap().encode(90).unwrap();
        let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::BGRA);
        let out = JpegDecoder::new_with_options(ZCursor::new(&data[..]), options).decode().unwrap();
        assert_eq!(out.len(), bgra.len());
        let worst = out.iter().zip(&bgra).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst < 12, "a color is off by {worst}");
    }
}
