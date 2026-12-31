//! Connection files: an address, a user name and settings, as text with the ending ".slipstream". Never a password.

use crate::prefs::Prefs;
use anyhow::{ensure, Context, Result};
use std::{io::Read, path::{Path, PathBuf}};

pub const ENDING: &str = "slipstream";
/// No connection file is this long.
const MOST: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Connection {
    pub address: String,
    pub user: String,
    /// All lines of the file. Those about settings change the person's own ones.
    text: String,
}

impl Connection {
    fn parse(text: &str) -> Result<Self> {
        // Notepad may put a mark in front.
        let text = text.trim_start_matches('\u{feff}');
        let line = |name: &str| text.lines().filter_map(|l| l.split_once('=')).find(|(n, _)| n.trim() == name).map(|(_, v)| v.trim());
        let (user, address) = crate::split_user(line("address").unwrap_or_default());
        ensure!(!address.is_empty(), "it has no line \"address = ...\"");
        ensure!(!address.contains(char::is_whitespace), "its address has a space in it");
        let user = line("user").map(str::to_string).filter(|u| !u.is_empty()).or(user).unwrap_or_default();
        Ok(Self { address, user, text: text.into() })
    }

    pub fn read(path: &Path) -> Result<Self> {
        let read = || {
            let mut text = String::new();
            std::fs::File::open(path)?.take(MOST).read_to_string(&mut text)?;
            Self::parse(&text)
        };
        read().with_context(|| format!("cannot open {}", path.display()))
    }

    /// The person's settings with those of the file in their place.
    pub fn settings(&self, own: &Prefs) -> Prefs {
        let mut p = own.clone();
        p.apply(&self.text);
        p
    }

    /// Whoever made the file may not be the one who opens it, so these are pointed out.
    pub fn shares(&self, own: &Prefs) -> Vec<&'static str> {
        let p = self.settings(own);
        let printing = |p: &Prefs| p.printing != slip_client::print::To::Nowhere;
        [
            (p.microphone && !own.microphone, "the microphone"),
            (!p.camera.is_empty() && own.camera.is_empty(), "the camera"),
            (p.clipboard && !own.clipboard, "the clipboard"),
            (printing(&p) && !printing(own), "printing"),
        ].into_iter().filter_map(|(new, what)| new.then_some(what)).collect()
    }
}

fn text(address: &str, user: &str, prefs: &Prefs) -> String {
    let line = |s: &str| s.replace(['\n', '\r'], "");
    format!("# Slipstream connection\naddress = {}\nuser = {}\n{}", line(address), line(user), prefs.text())
}

pub fn write(path: &Path, address: &str, user: &str, prefs: &Prefs) -> Result<()> {
    std::fs::write(path, text(address, user, prefs)).with_context(|| format!("cannot save {}", path.display()))
}

/// The file that is meant, if it is one. Systems pass files as paths or as links.
pub fn named(what: &str) -> Option<PathBuf> {
    if let Some(link) = what.strip_prefix("file://") {
        let path = decode(link.strip_prefix("localhost").unwrap_or(link));
        // file:///C:/a on Windows
        let path = if cfg!(windows) { path.trim_start_matches('/').to_string() } else { path };
        return Some(path.into());
    }
    let ours = Path::new(what).extension().is_some_and(|e| e.eq_ignore_ascii_case(ENDING));
    (ours && !what.contains("://")).then(|| what.into())
}

fn decode(link: &str) -> String {
    let b = link.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| link.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Adds the ending if somebody left it out.
pub fn with_ending(path: PathBuf) -> PathBuf {
    if named(&path.to_string_lossy()).is_some() {
        return path;
    }
    let mut name = path.into_os_string();
    name.push(".");
    name.push(ENDING);
    name.into()
}

/// A name for a new file, from the address.
pub fn name(address: &str) -> String {
    let (host, machine) = slip_proto::split_machine(address);
    let host = host.rsplit_once(':').filter(|(h, _)| !h.contains(':') || h.ends_with(']')).map_or(host, |(h, _)| h);
    let name = if machine.is_empty() { host.to_string() } else { format!("{host}-{machine}") };
    let name: String = name.chars().map(|c| if c.is_alphanumeric() || "-_. ".contains(c) { c } else { '-' }).collect();
    format!("{}.{ENDING}", name.trim_matches(['.', ' ', '-']))
}

#[cfg(test)]
mod tests {
    use super::*;
    use slip_client::print::To;

    #[test]
    fn a_file_keeps_everything_but_only_changes_what_it_says() {
        let mut p = Prefs { scale: 150, all_displays: true, skip_displays: vec!["0,0,1920x1080".into()], ..Default::default() };
        p.settings.quality = 40;
        let c = Connection::parse(&text("node/101", "root@pam", &p)).unwrap();
        assert_eq!((c.address.as_str(), c.user.as_str()), ("node/101", "root@pam"));
        assert_eq!(c.settings(&Prefs::default()), p);
        let c = Connection::parse("\u{feff}address=slip://ann@box:5\r\nquality = 0\r\n").unwrap();
        assert_eq!((c.address.as_str(), c.user.as_str()), ("box:5", "ann"));
        let q = c.settings(&p);
        assert_eq!((q.settings.quality, q.scale), (1, 150));
        for bad in ["", "user = ann", "address = ", "address = a b", "\u{0}\u{1}"] {
            assert!(Connection::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn files_that_share_more_are_pointed_out() {
        let c = Connection::parse("address = box\nmicrophone = true\nclipboard = true\nprinting = printer").unwrap();
        assert_eq!(c.shares(&Prefs::default()), ["the microphone", "printing"]);
        assert!(c.shares(&Prefs { microphone: true, printing: To::Viewer, ..Default::default() }).is_empty());
    }

    #[test]
    fn files_and_addresses_are_told_apart() {
        for (what, is) in [("a.slipstream", true), ("C:\\x y\\A.SLIPSTREAM", true), ("box", false), ("slip://box.slipstream", false), ("box/a", false)] {
            assert_eq!(named(what).is_some(), is, "{what}");
        }
        #[cfg(not(windows))]
        assert_eq!(named("file:///home/ann/my%20box%C3%A9%2.slipstream"), Some("/home/ann/my boxé%2.slipstream".into()));
        #[cfg(windows)]
        assert_eq!(named("file:///C:/my%20box.slipstream"), Some("C:/my box.slipstream".into()));
        assert_eq!(with_ending("a.b".into()), PathBuf::from("a.b.slipstream"));
        assert_eq!(with_ending("a.Slipstream".into()), PathBuf::from("a.Slipstream"));
        assert_eq!((name("node:5000/101"), name("[fe80::1]:5"), name("box.lan")), ("node-101.slipstream".into(), "fe80--1.slipstream".into(), "box.lan.slipstream".into()));
    }
}
