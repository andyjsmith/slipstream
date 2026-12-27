//! Still images, in which the host sends small changes.

use anyhow::{ensure, Context, Result};
use slip_proto::{tiles::{still_places, unpack_blocks, Tile}, FrameHeader};
use zune_jpeg::{zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions}, JpegDecoder};

/// The parts of a picture that came as a still image.
#[derive(Default)]
pub struct Stills {
    /// Each with the byte in `bgra` where it begins. All are inside the picture.
    pub parts: Vec<(Tile, usize)>,
    pub bgra: Vec<u8>,
    /// Bytes from one row to the next.
    pub stride: usize,
}

impl Stills {
    /// Takes the blocks that are here out of areas whose video is still to come: it would be older. Areas are made of
    /// whole blocks.
    pub fn replace(&self, pending: &mut Vec<Tile>) {
        for (s, _) in &self.parts {
            if pending.is_empty() {
                return;
            }
            let mut out = Vec::with_capacity(pending.len() + 2);
            for t in pending.drain(..) {
                let (x0, x1) = (t.x.max(s.x), (t.x + t.w).min(s.x + s.w));
                let (y0, y1) = (t.y.max(s.y), (t.y + t.h).min(s.y + s.h));
                if x0 >= x1 || y0 >= y1 {
                    out.push(t);
                    continue;
                }
                let around = [
                    Tile { h: y0 - t.y, ..t },
                    Tile { y: y0, h: y1 - y0, w: x0 - t.x, ..t },
                    Tile { x: x1, y: y0, w: t.x + t.w - x1, h: y1 - y0 },
                    Tile { y: y1, h: t.y + t.h - y1, ..t },
                ];
                out.extend(around.into_iter().filter(|t| t.w > 0 && t.h > 0));
            }
            *pending = out;
        }
    }

    /// The pixels of one part, with `stride` bytes from row to row.
    pub fn rows(&self, t: &Tile, at: usize) -> impl Iterator<Item = &[u8]> + use<'_> {
        let (w, h) = (t.w as usize * 4, t.h as usize);
        self.bgra[at..].chunks(self.stride).take(h).map(move |r| &r[..w])
    }
}

/// Decodes what belongs to the frame with this header.
pub fn decode(h: &FrameHeader, data: &[u8]) -> Result<Stills> {
    if data.is_empty() {
        return Ok(Stills::default());
    }
    let (places, size) = still_places(&unpack_blocks(&h.stills, h.width, h.height)?);
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::BGRA);
    let mut d = JpegDecoder::new_with_options(ZCursor::new(data), options);
    d.decode_headers().ok().context("the still image is damaged")?;
    ensure!(d.dimensions() == Some((size.0 as usize, size.1 as usize)), "the still image has the wrong size");
    let bgra = d.decode().ok().context("the still image is damaged")?;
    let stride = size.0 as usize * 4;
    ensure!(bgra.len() == stride * size.1 as usize, "the still image has the wrong size");
    Ok(Stills { parts: places.into_iter().map(|(t, x, y)| (t, y as usize * stride + x as usize * 4)).collect(), bgra, stride })
}

/// Takes the body of a frame apart: video, still image, exact pixels.
pub fn split<'a>(h: &FrameHeader, body: &'a [u8]) -> Result<(&'a [u8], &'a [u8], &'a [u8])> {
    let (video, rest) = body.split_at_checked(h.video_len as usize).context("the frame is cut short")?;
    let (stills, exact) = rest.split_at_checked(h.stills_len as usize).context("the frame is cut short")?;
    Ok((video, stills, exact))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_blocks_are_taken_out_of_what_is_to_come() {
        let t = |x, y, w, h| Tile { x, y, w, h };
        let s = Stills { parts: vec![(t(16, 16, 32, 16), 0)], ..Default::default() };
        let mut pending = vec![t(0, 0, 64, 48), t(80, 0, 16, 16), t(32, 16, 16, 16)];
        s.replace(&mut pending);
        assert_eq!(pending, [t(0, 0, 64, 16), t(0, 16, 16, 16), t(48, 16, 16, 16), t(0, 32, 64, 16), t(80, 0, 16, 16)]);
    }

    #[test]
    fn a_damaged_image_is_refused() {
        let h = FrameHeader { width: 64, height: 64, stills: slip_proto::tiles::pack_blocks([true, true].into_iter()), stills_len: 3, ..Default::default() };
        assert!(decode(&h, &[1, 2, 3]).is_err());
        assert!(split(&h, &[1, 2]).is_err());
        assert!(decode(&h, &[]).unwrap().parts.is_empty());
    }
}
