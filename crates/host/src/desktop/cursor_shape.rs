//! Turns the three kinds of Windows cursors into one premultiplied BGRA picture.

pub enum Kind {
    /// One bit per pixel: a mask of what to keep above a mask of what to invert.
    Mono,
    /// BGRA with straight alpha.
    Colour,
    /// BGR, and a mask in place of alpha: 0 replaces the screen, anything else inverts it.
    Masked,
}

/// Returns width, height and pixels, or `None` if the data is too short.
pub fn to_bgra(kind: Kind, width: usize, height: usize, pitch: usize, data: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let height = if matches!(kind, Kind::Mono) { height / 2 } else { height };
    let row = if matches!(kind, Kind::Mono) { width.div_ceil(8) } else { width * 4 };
    let rows = if matches!(kind, Kind::Mono) { height * 2 } else { height };
    if width == 0 || height == 0 || width > 1024 || height > 1024 || pitch < row || data.len() < pitch * rows {
        return None;
    }
    let mut out = vec![0u8; width * height * 4];
    let mut inverted = vec![false; width * height];
    for y in 0..height {
        for x in 0..width {
            let i = y * width + x;
            let px = match kind {
                Kind::Mono => {
                    let bit = |y: usize| data[y * pitch + x / 8] >> (7 - x % 8) & 1 != 0;
                    match (bit(y), bit(y + height)) {
                        (false, false) => [0, 0, 0, 255],
                        (false, true) => [255; 4],
                        (true, false) => [0; 4],
                        (true, true) => {
                            inverted[i] = true;
                            [0, 0, 0, 255]
                        }
                    }
                }
                Kind::Colour | Kind::Masked => {
                    let p = &data[y * pitch + x * 4..][..4];
                    match kind {
                        Kind::Masked if p[3] == 0 => [p[0], p[1], p[2], 255],
                        Kind::Masked if p[..3] == [0; 3] => [0; 4],
                        Kind::Masked => {
                            inverted[i] = true;
                            [0, 0, 0, 255]
                        }
                        _ => {
                            let by_alpha = |c: u8| (u32::from(c) * u32::from(p[3]) / 255) as u8;
                            [by_alpha(p[0]), by_alpha(p[1]), by_alpha(p[2]), p[3]]
                        }
                    }
                }
            };
            out[i * 4..][..4].copy_from_slice(&px);
        }
    }
    // Inverting cannot be expressed here. Black with a white edge, as for the text cursor, shows on anything.
    for y in 0..height {
        for x in 0..width {
            let i = y * width + x;
            if out[i * 4 + 3] != 0 {
                continue;
            }
            let near = (y.saturating_sub(1)..(y + 2).min(height))
                .any(|ny| (x.saturating_sub(1)..(x + 2).min(width)).any(|nx| inverted[ny * width + nx]));
            if near {
                out[i * 4..][..4].copy_from_slice(&[255; 4]);
            }
        }
    }
    Some((width, height, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_is_premultiplied() {
        let (w, h, px) = to_bgra(Kind::Colour, 1, 1, 4, &[200, 100, 50, 128]).unwrap();
        assert_eq!((w, h, px), (1, 1, vec![100, 50, 25, 128]));
    }

    #[test]
    fn mono_has_all_four_kinds_and_an_edge() {
        // Pixels: black, white, keep, invert; then the row padding.
        let (w, h, px) = to_bgra(Kind::Mono, 4, 2, 4, &[0b0011_0000, 0, 0, 0, 0b0101_0000, 0, 0, 0]).unwrap();
        assert_eq!((w, h), (4, 1));
        assert_eq!(px, [[0, 0, 0, 255], [255; 4], [255; 4], [0, 0, 0, 255]].concat());
    }

    #[test]
    fn masked_replaces_or_keeps() {
        let (.., px) = to_bgra(Kind::Masked, 2, 1, 8, &[1, 2, 3, 0, 0, 0, 0, 255]).unwrap();
        assert_eq!(px, [1, 2, 3, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn short_data_is_refused() {
        assert!(to_bgra(Kind::Colour, 32, 32, 128, &[0; 100]).is_none());
        assert!(to_bgra(Kind::Mono, 32, 64, 4, &[0; 255]).is_none());
    }
}
