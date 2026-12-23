//! Printing on Windows, which can draw PDF pages by itself.

use anyhow::{bail, ensure, Context, Result};
use std::path::Path;
use windows::{
    core::{w, HSTRING, PCWSTR, PWSTR},
    Data::Pdf::{PdfDocument, PdfPageRenderOptions},
    Graphics::Imaging::BitmapEncoder,
    Storage::{StorageFile, Streams::{DataReader, InMemoryRandomAccessStream}},
    Win32::{
        Graphics::{Gdi::*, Printing::GetDefaultPrinterW},
        Storage::Xps::{AbortDoc, EndDoc, EndPage, StartDocW, StartPage, DOCINFOW},
        System::Com::{CoInitializeEx, COINIT_MULTITHREADED},
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
};

pub fn open(file: &Path) -> Result<()> {
    // SAFETY: the strings outlive the call.
    let r = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(file), None, None, SW_SHOWNORMAL) };
    ensure!(r.0 as isize > 32, "no program for PDF files is installed");
    Ok(())
}

/// A printer that is being drawn on.
struct Printer(HDC);

impl Drop for Printer {
    fn drop(&mut self) {
        // SAFETY: made by CreateDCW and deleted once.
        let _ = unsafe { DeleteDC(self.0) };
    }
}

pub fn print(title: &str, file: &Path) -> Result<()> {
    // SAFETY: plain calls with valid arguments; strings and pixels outlive the calls that read them.
    unsafe {
        // The thread may be used again, and keeps COM then.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let document = PdfDocument::LoadFromFileAsync(&StorageFile::GetFileFromPathAsync(&HSTRING::from(file))?.join()?)?.join()?;
        let mut name = [0u16; 512];
        let mut len = name.len() as u32;
        ensure!(GetDefaultPrinterW(Some(PWSTR(name.as_mut_ptr())), &mut len).as_bool(), "this computer has no default printer");
        let dc = CreateDCW(None, PCWSTR(name.as_ptr()), None, None);
        ensure!(!dc.is_invalid(), "the default printer does not answer");
        let printer = Printer(dc);
        let title = HSTRING::from(title);
        let info = DOCINFOW { cbSize: size_of::<DOCINFOW>() as i32, lpszDocName: PCWSTR(title.as_ptr()), ..Default::default() };
        ensure!(StartDocW(printer.0, &info) > 0, "printing was canceled");
        for i in 0..document.PageCount()? {
            if let Err(e) = page(&document, i, &printer) {
                AbortDoc(printer.0);
                return Err(e);
            }
        }
        ensure!(EndDoc(printer.0) > 0, "the printer did not take the document");
    }
    Ok(())
}

unsafe fn page(document: &PdfDocument, index: u32, printer: &Printer) -> Result<()> {
    let dc = printer.0;
    let page = document.GetPage(index)?;
    let size = page.Size()?;
    let of = |i| GetDeviceCaps(Some(dc), i);
    let (dpi_x, dpi_y) = (of(LOGPIXELSX) as f32, of(LOGPIXELSY) as f32);
    let (paper_w, paper_h) = (of(PHYSICALWIDTH) as f32, of(PHYSICALHEIGHT) as f32);
    // The size is in 96ths of an inch. A page that is larger than the paper becomes smaller, and one that lies on its side is turned.
    let turned = (size.Width > size.Height) != (paper_w > paper_h);
    let (w, h) = (size.Width / 96.0, size.Height / 96.0);
    let (across, down) = if turned { (h, w) } else { (w, h) };
    let fit = (paper_w / dpi_x / across).min(paper_h / dpi_y / down).min(1.0);
    // More than 300 dots for an inch cannot be seen, but take long to send.
    let dots = dpi_x.min(300.0) * fit;
    let options = PdfPageRenderOptions::new()?;
    options.SetDestinationWidth((w * dots).round().max(1.0) as u32)?;
    options.SetDestinationHeight((h * dots).round().max(1.0) as u32)?;
    options.SetBitmapEncoderId(BitmapEncoder::BmpEncoderId()?)?;
    let stream = InMemoryRandomAccessStream::new()?;
    page.RenderWithOptionsToStreamAsync(&stream, &options)?.join()?;
    let len = u32::try_from(stream.Size()?)?;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    reader.LoadAsync(len)?.join()?;
    let mut file = vec![0u8; len as usize];
    reader.ReadBytes(&mut file)?;
    let picture = Picture::read(&file).context("Windows drew the page in an unknown way")?;
    let picture = if turned { picture.turned() } else { picture };
    ensure!(StartPage(dc) > 0, "the printer did not start a page");
    let (to_w, to_h) = ((across * fit * dpi_x) as i32, (down * fit * dpi_y) as i32);
    // What is drawn on starts where the printer can print, not at the edge of the paper.
    let (x, y) = ((paper_w as i32 - to_w) / 2 - of(PHYSICALOFFSETX), (paper_h as i32 - to_h) / 2 - of(PHYSICALOFFSETY));
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: picture.width as i32, biHeight: -(picture.height as i32), biPlanes: 1, biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    SetStretchBltMode(dc, HALFTONE);
    let drawn = StretchDIBits(
        dc, x, y, to_w, to_h, 0, 0, picture.width as i32, picture.height as i32, Some(picture.pixels.as_ptr().cast()), &info, DIB_RGB_COLORS, SRCCOPY,
    );
    if drawn == 0 || EndPage(dc) <= 0 {
        bail!("the printer did not take a page");
    }
    Ok(())
}

/// Rows from top to bottom, four bytes for a pixel.
struct Picture {
    width: usize,
    height: usize,
    pixels: Vec<u32>,
}

impl Picture {
    /// Reads a BMP file with 24 or 32 bits for a pixel.
    fn read(file: &[u8]) -> Option<Self> {
        let word = |i: usize| Some(i32::from_le_bytes(file.get(i..i + 4)?.try_into().ok()?));
        let (start, width, height) = (usize::try_from(word(10)?).ok()?, usize::try_from(word(18)?).ok()?, word(22)?);
        let bytes = usize::from(*file.get(28)?) / 8;
        if !(bytes == 3 || bytes == 4) || width == 0 || height == 0 {
            return None;
        }
        let rows = height.unsigned_abs() as usize;
        let stride = (width * bytes).next_multiple_of(4);
        let mut pixels = Vec::with_capacity(width * rows);
        for y in 0..rows {
            let y = if height > 0 { rows - 1 - y } else { y };
            let row = file.get(start + y * stride..)?.get(..width * bytes)?;
            pixels.extend(row.chunks_exact(bytes).map(|p| u32::from_le_bytes([p[0], p[1], p[2], 0])));
        }
        Some(Self { width, height: rows, pixels })
    }

    fn turned(&self) -> Self {
        let pixels = (0..self.width).flat_map(|x| (0..self.height).rev().map(move |y| self.pixels[y * self.width + x])).collect();
        Self { width: self.height, height: self.width, pixels }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_turns_pictures() {
        let mut file = vec![0u8; 54];
        file[10] = 54;
        file[18] = 1;
        file[22] = 2;
        file[28] = 24;
        file.extend([1, 1, 1, 0, 2, 2, 2, 0]);
        let p = Picture::read(&file).unwrap();
        assert_eq!((p.width, p.height, p.pixels.as_slice()), (1, 2, &[0x20202u32, 0x10101][..]));
        let t = p.turned();
        assert_eq!((t.width, t.height, t.pixels.as_slice()), (2, 1, &[0x10101u32, 0x20202][..]));
        assert!(Picture::read(&file[..56]).is_none());
    }
}
