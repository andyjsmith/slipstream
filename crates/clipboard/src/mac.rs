//! The clipboard of macOS.

use crate::{newest, Changed, Copied, Incoming, Look, MAX_IMAGE, MAX_TEXT, TICK};
use anyhow::Result;
use objc2::{rc::autoreleasepool, runtime::ProtocolObject};
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypePNG, NSPasteboardTypeString, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSData, NSString, NSURL};
use std::path::PathBuf;

fn get(board: &NSPasteboard) -> Option<Copied> {
    // SAFETY: the names of the types are constants of the system.
    let (file, text, png) = unsafe { (NSPasteboardTypeFileURL, NSPasteboardTypeString, NSPasteboardTypePNG) };
    let files: Vec<PathBuf> = board.pasteboardItems().into_iter().flat_map(|all| all.to_vec()).filter_map(|i| {
        let url = NSURL::URLWithString(&*i.stringForType(file)?)?;
        // Files are named by numbers here, until one asks for the path.
        Some(PathBuf::from(url.filePathURL()?.path()?.to_string()))
    }).collect();
    if !files.is_empty() {
        return Some(Copied::Files(files));
    }
    if let Some(t) = board.stringForType(text).map(|t| t.to_string()).filter(|t| !t.is_empty()) {
        return (t.len() <= MAX_TEXT).then_some(Copied::Text(t));
    }
    let image = board.dataForType(png).map(|d| d.to_vec())?;
    (image.len() <= MAX_IMAGE).then(|| Copied::Image(image.into()))
}

fn set(board: &NSPasteboard, c: &Copied) -> bool {
    board.clearContents();
    // SAFETY: as above.
    let (text, png) = unsafe { (NSPasteboardTypeString, NSPasteboardTypePNG) };
    match c {
        Copied::Text(t) => board.setString_forType(&NSString::from_str(t), text),
        Copied::Image(i) => board.setData_forType(Some(&NSData::with_bytes(i)), png),
        Copied::Files(all) => {
            let urls: Vec<_> = all.iter().map(|p| ProtocolObject::<dyn NSPasteboardWriting>::from_retained(NSURL::fileURLWithPath(&NSString::from_str(&p.to_string_lossy())))).collect();
            board.writeObjects(&NSArray::from_retained_slice(&urls))
        }
    }
}

pub fn run(mut incoming: Incoming, changed: Changed, look: Look) -> Result<()> {
    let board = NSPasteboard::generalPasteboard();
    // The number grows with every change.
    let mut seen = board.changeCount() - isize::from(look.old);
    let mut last = None;
    while let Ok(new) = newest(&mut incoming) {
        autoreleasepool(|_| {
            if let Some(c) = new {
                if !set(&board, &c) {
                    eprintln!("the clipboard refused it");
                }
                (seen, last) = (board.changeCount(), Some(c));
            } else if look.now() && board.changeCount() != seen {
                seen = board.changeCount();
                // The same files may have other contents now.
                if let Some(c) = get(&board).filter(|c| last.as_ref() != Some(c) || matches!(c, Copied::Files(_))) {
                    last = Some(c.clone());
                    changed(c);
                }
            }
        });
        std::thread::sleep(TICK);
    }
    Ok(())
}
