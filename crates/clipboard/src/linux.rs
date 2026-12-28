//! How Linux desktops name and write down what is on the clipboard.

use crate::{Copied, MAX_IMAGE, MAX_TEXT};
use std::{ffi::OsString, io::Read, os::{fd::{AsRawFd, OwnedFd}, unix::ffi::{OsStrExt, OsStringExt}}, path::PathBuf};

const TEXT: [&str; 4] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "TEXT"];
const FILES: &str = "text/uri-list";
/// What GNOME's file manager and those related to it look for.
const GNOME_FILES: &str = "x-special/gnome-copied-files";
const IMAGE: &str = "image/png";

/// A pipe from another program as a file whose reads and writes wait. GNOME hands out pipes that do not.
pub fn waiting_file(fd: OwnedFd) -> std::fs::File {
    // SAFETY: only changes a flag of a descriptor we own.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        if flags >= 0 {
            libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags & !libc::O_NONBLOCK);
        }
    }
    fd.into()
}

/// Under which names to offer it.
pub fn kinds_for(c: &Copied) -> &'static [&'static str] {
    match c {
        Copied::Text(_) => &TEXT,
        Copied::Image(_) => &[IMAGE],
        Copied::Files(_) => &[FILES, GNOME_FILES],
    }
}

/// What a program gets that asks for one of these names.
pub fn data(c: &Copied, kind: &str) -> Vec<u8> {
    match c {
        Copied::Text(t) => t.clone().into_bytes(),
        Copied::Image(i) => i.to_vec(),
        Copied::Files(all) if kind == GNOME_FILES => format!("copy\n{}", all.iter().map(uri).collect::<Vec<_>>().join("\n")).into_bytes(),
        Copied::Files(all) => all.iter().map(|p| uri(p) + "\r\n").collect::<String>().into_bytes(),
    }
}

/// What to ask for, the best first. Programs often offer text along with an image of it, and file managers also offer the
/// names of files as text.
pub fn wanted(offered: &[impl AsRef<str>]) -> Vec<&'static str> {
    let has = |k: &&str| offered.iter().any(|o| o.as_ref() == *k);
    let text = TEXT.into_iter().find(has);
    [FILES].into_iter().filter(has).chain(text).chain([IMAGE].into_iter().filter(has)).collect()
}

/// Reads the answer to the end. `None` if it is empty, too long, or not what its name says. Then the next name may do.
pub fn understand(kind: &str, from: impl Read) -> Option<Copied> {
    let most = if kind == IMAGE { MAX_IMAGE } else { MAX_TEXT };
    let mut buf = vec![];
    from.take(most as u64 + 1).read_to_end(&mut buf).ok()?;
    if kind != IMAGE {
        // Some programs count the C string's end as part of the text.
        while buf.last() == Some(&0) {
            buf.pop();
        }
    }
    if buf.is_empty() || buf.len() > most {
        return None;
    }
    match kind {
        IMAGE => buf.starts_with(b"\x89PNG").then(|| Copied::Image(buf.into())),
        FILES => Some(files(&String::from_utf8(buf).ok()?)).filter(|f| !f.is_empty()).map(Copied::Files),
        _ => String::from_utf8(buf).ok().map(Copied::Text),
    }
}

fn uri(p: &PathBuf) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"/-_.~".contains(&b);
    let path = p.as_os_str().as_bytes().iter().map(|b| if plain(*b) { (*b as char).to_string() } else { format!("%{b:02X}") });
    std::iter::once("file://".to_string()).chain(path).collect()
}

/// The files in a list of addresses. Links to web pages come in such lists too.
fn files(list: &str) -> Vec<PathBuf> {
    let path = |l: &str| {
        let rest = l.trim().strip_prefix("file://")?;
        let mut bytes = rest.strip_prefix("localhost").unwrap_or(rest).bytes();
        let mut path = vec![];
        while let Some(b) = bytes.next() {
            path.push(if b == b'%' {
                let hex = [bytes.next()?, bytes.next()?];
                u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?
            } else {
                b
            });
        }
        path.starts_with(b"/").then(|| PathBuf::from(OsString::from_vec(path)))
    };
    list.lines().filter_map(path).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_keep_their_names() {
        let c = Copied::Files(["/tmp/a b.txt", "/tmp/100%/ü#?.png"].map(PathBuf::from).to_vec());
        assert_eq!(understand(FILES, &data(&c, FILES)[..]), Some(c.clone()));
        assert_eq!(data(&c, GNOME_FILES), b"copy\nfile:///tmp/a%20b.txt\nfile:///tmp/100%25/%C3%BC%23%3F.png");
        assert_eq!(files("# note\r\nfile://localhost/x\r\nhttps://example.org/\r\nfile://server/y\r\nfile:///bad%2"), [PathBuf::from("/x")]);
        // A link is taken as text instead.
        assert_eq!(understand(FILES, &b"https://example.org/"[..]), None);
    }

    #[test]
    fn the_most_useful_form_comes_first() {
        assert_eq!(wanted(&["image/png", "text/plain", "text/plain;charset=utf-8", "text/uri-list"]), [FILES, TEXT[0], IMAGE]);
        assert_eq!(wanted(&["text/html", "image/bmp"]), [""; 0]);
        assert_eq!(understand("text/plain", &b"hi\0"[..]), Some(Copied::Text("hi".into())));
        assert_eq!(understand(IMAGE, &b"GIF89a"[..]), None);
    }
}
