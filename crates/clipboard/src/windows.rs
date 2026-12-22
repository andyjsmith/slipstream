//! The Windows clipboard.

use crate::{newest, Changed, Incoming, MAX_TEXT, TICK};
use anyhow::{Context, Result};
use windows::Win32::{
    Foundation::{HANDLE, HGLOBAL},
    System::{DataExchange::*, Memory::*},
};

const UNICODE_TEXT: u32 = 13;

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

fn get() -> Result<Option<String>> {
    // SAFETY: the memory is read within the size Windows reports, while the clipboard is open.
    unsafe {
        if IsClipboardFormatAvailable(UNICODE_TEXT).is_err() {
            return Ok(None);
        }
        let _open = Open::new()?;
        let mem = HGLOBAL(GetClipboardData(UNICODE_TEXT)?.0);
        let len = GlobalSize(mem) / 2;
        let p = GlobalLock(mem).cast::<u16>();
        anyhow::ensure!(!p.is_null(), "cannot read the clipboard");
        let all = std::slice::from_raw_parts(p, len);
        let end = all.iter().position(|c| *c == 0).unwrap_or(len);
        let text = (end <= MAX_TEXT).then(|| String::from_utf16_lossy(&all[..end]));
        let _ = GlobalUnlock(mem);
        // Other systems end lines with one character.
        Ok(text.map(|t| t.replace("\r\n", "\n")).filter(|t| !t.is_empty() && t.len() <= MAX_TEXT))
    }
}

fn set(text: &str) -> Result<()> {
    let text: Vec<u16> = text.replace("\r\n", "\n").replace('\n', "\r\n").encode_utf16().chain([0]).collect();
    // SAFETY: the memory is as large as the text, and belongs to Windows once it is on the clipboard.
    unsafe {
        let _open = Open::new()?;
        EmptyClipboard()?;
        let mem = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2)?;
        let p = GlobalLock(mem).cast::<u16>();
        anyhow::ensure!(!p.is_null(), "no memory for the clipboard");
        p.copy_from_nonoverlapping(text.as_ptr(), text.len());
        let _ = GlobalUnlock(mem);
        SetClipboardData(UNICODE_TEXT, Some(HANDLE(mem.0))).context("the clipboard refused the text")?;
        Ok(())
    }
}

pub fn run(mut incoming: Incoming, changed: Changed) -> Result<()> {
    // SAFETY: no preconditions. The number grows with every change.
    let count = || unsafe { GetClipboardSequenceNumber() };
    let mut seen = count();
    let mut last = None;
    while let Ok(new) = newest(&mut incoming) {
        if let Some(t) = new {
            match set(&t) {
                Ok(()) => last = Some(t),
                Err(e) => eprintln!("clipboard: {e:#}"),
            }
            seen = count();
        } else if count() != seen {
            seen = count();
            match get() {
                Ok(Some(t)) if last.as_ref() != Some(&t) => {
                    last = Some(t.clone());
                    changed(t);
                }
                Ok(_) => {}
                Err(e) => eprintln!("clipboard: {e:#}"),
            }
        }
        std::thread::sleep(TICK);
    }
    Ok(())
}
