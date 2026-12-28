//! The Windows clipboard.

use crate::{newest, Changed, Copied, Incoming, Look, MAX_IMAGE, MAX_TEXT, TICK};
use anyhow::{ensure, Context, Result};
use std::{ffi::OsString, os::windows::ffi::{OsStrExt, OsStringExt}, path::PathBuf, time::{Duration, Instant}};
use windows::Win32::{
    Foundation::{HANDLE, HGLOBAL},
    System::{DataExchange::*, Memory::*},
};

const UNICODE_TEXT: u32 = 13;
const DIB: u32 = 8;
const HDROP: u32 = 15;
/// How long nothing must have changed before it is read. Programs often copy in several steps, and those that find the
/// clipboard open in between leave out the rest.
const SETTLED: Duration = Duration::from_millis(200);
/// Images with more pixels are left alone, so that a small file cannot fill the memory.
const MAX_PIXELS: u64 = 100_000_000;

/// The clipboard, open for this thread until dropped.
struct Open;
impl Open {
    fn new() -> Result<Self> {
        for _ in 0..20 {
            // SAFETY: no window is needed; Drop closes it.
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(Self);
            }
            // Another program has it for a moment.
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        anyhow::bail!("another program keeps the clipboard")
    }
}
impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: opened by this thread.
        let _ = unsafe { CloseClipboard() };
    }
}

/// What programs call images as PNG files.
fn png_format() -> u32 {
    // SAFETY: a valid name.
    unsafe { RegisterClipboardFormatW(windows::core::w!("PNG")) }
}

fn has(format: u32) -> bool {
    // SAFETY: no preconditions.
    unsafe { IsClipboardFormatAvailable(format) }.is_ok()
}

/// A copy of what is there in this format, while the clipboard is open.
fn read(_: &Open, format: u32, most: usize) -> Result<Vec<u8>> {
    // SAFETY: the memory is read within the size Windows reports, while the clipboard is open.
    unsafe {
        let mem = HGLOBAL(GetClipboardData(format)?.0);
        let len = GlobalSize(mem);
        ensure!(len <= most, "it is too large");
        let p = GlobalLock(mem).cast::<u8>();
        ensure!(!p.is_null(), "cannot read the clipboard");
        let all = std::slice::from_raw_parts(p, len).to_vec();
        let _ = GlobalUnlock(mem);
        Ok(all)
    }
}

fn write(_: &Open, format: u32, data: &[u8]) -> Result<()> {
    // SAFETY: the memory is as large as the data, and belongs to Windows once it is on the clipboard.
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, data.len())?;
        let p = GlobalLock(mem).cast::<u8>();
        ensure!(!p.is_null(), "no memory for the clipboard");
        p.copy_from_nonoverlapping(data.as_ptr(), data.len());
        let _ = GlobalUnlock(mem);
        SetClipboardData(format, Some(HANDLE(mem.0))).context("the clipboard refused it")?;
        Ok(())
    }
}

fn wide(b: &[u8]) -> Vec<u16> {
    b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
}

fn get() -> Result<Option<Copied>> {
    let png = png_format();
    // Whoever copied keeps it open until everything is there.
    let open = Open::new()?;
    // Programs often offer text along with an image of it.
    if has(HDROP) {
        let all = read(&open, HDROP, 64 << 20)?;
        return Ok(Some(dropped(&all)).filter(|f| !f.is_empty()).map(Copied::Files));
    }
    if has(UNICODE_TEXT) {
        let all = wide(&read(&open, UNICODE_TEXT, 64 << 20)?);
        let end = all.iter().position(|c| *c == 0).unwrap_or(all.len());
        // Other systems end lines with one character.
        let text = (end <= MAX_TEXT).then(|| String::from_utf16_lossy(&all[..end]).replace("\r\n", "\n"));
        return Ok(text.filter(|t| !t.is_empty() && t.len() <= MAX_TEXT).map(Copied::Text));
    }
    if has(png) {
        let all = read(&open, png, 256 << 20)?;
        // Windows may round the size up.
        if let Some(len) = png_length(&all).filter(|l| *l <= MAX_IMAGE) {
            return Ok(Some(Copied::Image(all[..len].into())));
        }
    }
    if has(DIB) {
        let dib = read(&open, DIB, 1 << 30)?;
        // Encoding takes a while, and others may be waiting.
        drop(open);
        return Ok(to_png(&dib).filter(|p| p.len() <= MAX_IMAGE).map(|p| Copied::Image(p.into())));
    }
    Ok(None)
}

fn set(c: &Copied) -> Result<()> {
    let bytes = |w: &[u16]| w.iter().flat_map(|c| c.to_le_bytes()).collect::<Vec<u8>>();
    let all = match c {
        Copied::Text(t) => {
            let text: Vec<u16> = t.replace("\r\n", "\n").replace('\n', "\r\n").encode_utf16().chain([0]).collect();
            vec![(UNICODE_TEXT, bytes(&text))]
        }
        // Not every program knows PNG.
        Copied::Image(i) => vec![(png_format(), i.to_vec()), (DIB, to_dib(i)?)],
        Copied::Files(files) => {
            let names: Vec<u16> = files.iter().flat_map(|f| f.as_os_str().encode_wide().chain([0])).chain([0]).collect();
            // DROPFILES: where the names begin, a place on the screen, and that they are in UTF-16.
            let head = [20u32, 0, 0, 0, 1].iter().flat_map(|n| n.to_le_bytes());
            vec![(HDROP, head.chain(bytes(&names)).collect())]
        }
    };
    let open = Open::new()?;
    // SAFETY: opened by this thread.
    unsafe { EmptyClipboard()? };
    all.iter().try_for_each(|(format, data)| write(&open, *format, data))
}

/// The names in a DROPFILES structure.
fn dropped(b: &[u8]) -> Vec<PathBuf> {
    let number = |at: usize| b.get(at..at + 4).map(|n| u32::from_le_bytes([n[0], n[1], n[2], n[3]]));
    // .NET says -1 for names in UTF-16. The other kind is from Windows 95.
    let (Some(start), Some(1..)) = (number(0), number(16)) else { return vec![] };
    let names = wide(b.get(start as usize..).unwrap_or_default());
    names.split(|c| *c == 0).take_while(|n| !n.is_empty()).map(|n| OsString::from_wide(n).into()).collect()
}

/// Where a PNG file ends.
fn png_length(b: &[u8]) -> Option<usize> {
    let mut at = 8;
    if !b.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    loop {
        let head = b.get(at..at + 8)?;
        at = at.checked_add(12 + u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize)?;
        if &head[4..] == b"IEND" {
            return (at <= b.len()).then_some(at);
        }
    }
}

/// Encodes a bitmap with 24 or 32 bits per pixel, which is all that screenshots and programs of today make.
fn to_png(b: &[u8]) -> Option<Vec<u8>> {
    let long = |at: usize| Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?));
    let (header, w, h) = (long(0)? as usize, long(4)? as i32, long(8)? as i32);
    let (bits, packing) = (long(12)? >> 16, long(16)?);
    let (width, height) = (usize::try_from(w).ok()?, h.unsigned_abs() as usize);
    if width == 0 || height == 0 || width as u64 * height as u64 > MAX_PIXELS || !(40..=200).contains(&header) {
        return None;
    }
    // 3 means that masks tell the colors' places. Any others than the usual ones are rare.
    let masks = if packing == 3 { [long(40)?, long(44)?, long(48)?] } else { [0xff0000, 0xff00, 0xff] };
    if !matches!((bits, packing), (24, 0) | (32, 0 | 3)) || masks != [0xff0000, 0xff00, 0xff] {
        return None;
    }
    let start = header + if packing == 3 && header == 40 { 12 } else { 0 } + long(32)? as usize * 4;
    let (bytes, stride) = (bits as usize / 8, (width * bits as usize).div_ceil(32) * 4);
    let rows = b.get(start..start.checked_add(stride * height)?)?;
    let mut rgb = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        // The last row comes first, unless the height is negative.
        let at = if h > 0 { height - 1 - y } else { y } * stride;
        rgb.extend(rows[at..at + width * bytes].chunks_exact(bytes).flat_map(|p| [p[2], p[1], p[0]]));
    }
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, width as u32, height as u32);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    e.set_compression(png::Compression::Fast);
    e.write_header().ok()?.write_image_data(&rgb).ok()?;
    Some(out)
}

/// Decodes a PNG file to a bitmap with 24 bits per pixel. What is transparent becomes white.
fn to_dib(file: &[u8]) -> Result<Vec<u8>> {
    let mut d = png::Decoder::new(std::io::Cursor::new(file));
    d.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = d.read_info()?;
    let (w, h) = (r.info().width, r.info().height);
    ensure!(u64::from(w) * u64::from(h) <= MAX_PIXELS, "the image is too large");
    let mut buf = vec![0; r.output_buffer_size().context("the image is too large")?];
    let info = r.next_frame(&mut buf)?;
    let n = info.color_type.samples();
    let stride = (w as usize * 3).next_multiple_of(4);
    let mut out = Vec::with_capacity(40 + stride * h as usize);
    out.extend([40, w, h, 1 | 24 << 16, 0, (stride * h as usize) as u32, 0, 0, 0, 0].iter().flat_map(|n: &u32| n.to_le_bytes()));
    for row in buf[..info.buffer_size()].chunks_exact(info.line_size).rev() {
        for p in row.chunks_exact(n) {
            let (r, g, b, a) = match *p {
                [v] => (v, v, v, 255),
                [v, a] => (v, v, v, a),
                [r, g, b] => (r, g, b, 255),
                [r, g, b, a, ..] => (r, g, b, a),
                [] => unreachable!("there is at least one"),
            };
            let on_white = |c: u8| ((u32::from(c) * u32::from(a) + 255 * (255 - u32::from(a)) + 127) / 255) as u8;
            out.extend([b, g, r].map(on_white));
        }
        out.resize(out.len().next_multiple_of(4), 0);
    }
    Ok(out)
}

pub fn run(mut incoming: Incoming, changed: Changed, look: Look) -> Result<()> {
    // SAFETY: no preconditions. The number grows with every change.
    let count = || unsafe { GetClipboardSequenceNumber() };
    let mut seen = count().wrapping_sub(look.old.into());
    // The newest number, and since when.
    let mut now = (seen, None::<Instant>);
    let mut last = None;
    while let Ok(new) = newest(&mut incoming) {
        if let Some(c) = new {
            match set(&c) {
                Ok(()) => last = Some(c),
                Err(e) => eprintln!("clipboard: {e:#}"),
            }
            seen = count();
            now = (seen, None);
        }
        if count() != now.0 {
            now = (count(), Some(Instant::now()));
        }
        if look.now() && now.0 != seen && now.1.is_none_or(|t| t.elapsed() >= SETTLED) {
            seen = now.0;
            match get() {
                // The same files may have other contents now.
                Ok(Some(c)) if last.as_ref() != Some(&c) || matches!(c, Copied::Files(_)) => {
                    last = Some(c.clone());
                    changed(c);
                }
                Ok(_) => {}
                Err(e) => eprintln!("clipboard: {e:#}"),
            }
        }
        std::thread::sleep(TICK);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_survive_as_bitmaps() {
        let mut file = vec![];
        let mut e = png::Encoder::new(&mut file, 3, 2);
        e.set_color(png::ColorType::Rgba);
        let pixels: [[u8; 4]; 6] = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [1, 2, 3, 255], [0, 0, 0, 0], [9, 9, 9, 255]];
        e.write_header().unwrap().write_image_data(pixels.as_flattened()).unwrap();
        let dib = to_dib(&file).unwrap();
        assert_eq!(dib.len(), 40 + 2 * 12);
        let back = to_png(&dib).unwrap();
        assert_eq!(png_length(&[&back[..], &[0; 5]].concat()), Some(back.len()));
        let mut r = png::Decoder::new(std::io::Cursor::new(&back)).read_info().unwrap();
        let mut rgb = vec![0; r.output_buffer_size().unwrap()];
        r.next_frame(&mut rgb).unwrap();
        assert_eq!(rgb, [255, 0, 0, 0, 255, 0, 0, 0, 255, 1, 2, 3, 255, 255, 255, 9, 9, 9]);
        assert_eq!(to_png(&dib[..50]), None);
    }

    /// Changes the clipboard of whoever runs it.
    #[test]
    #[ignore]
    fn everything_comes_back() {
        let mut file = vec![];
        let e = png::Encoder::new(&mut file, 1, 1);
        e.write_header().unwrap().write_image_data(&[7]).unwrap();
        for c in [Copied::Text("a\nb".into()), Copied::Image(file.into()), Copied::Files(vec!["C:\\Windows\\win.ini".into(), "C:\\Ü b".into()])] {
            set(&c).unwrap();
            assert!(get().unwrap() == Some(c));
        }
    }
}
