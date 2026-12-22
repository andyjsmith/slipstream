//! Hosts this computer has been connected to: how to recognise each, and who logged in there last.

use crate::files;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    pub address: String,
    pub fingerprint: [u8; 32],
    pub user: String,
}

/// Newest first. Kept as lines of "fingerprint address user".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hosts(pub Vec<Known>);

const FILE: &str = "hosts.txt";
const MOST: usize = 200;

/// The same host may be written in several ways.
pub fn plain(address: &str) -> String {
    let (a, machine) = slip_proto::split_machine(address);
    let a = a.to_lowercase();
    let a = a.strip_suffix(&format!(":{}", slip_proto::DEFAULT_PORT)).filter(|h| !h.is_empty()).map(str::to_string).unwrap_or(a);
    if machine.is_empty() { a } else { format!("{a}/{machine}") }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<[u8; 32]> {
    let s: Vec<u8> = s.bytes().filter(|b| !matches!(b, b':' | b'-' | b' ')).collect();
    let mut out = [0; 32];
    if s.len() != 64 {
        return None;
    }
    for (o, two) in out.iter_mut().zip(s.chunks(2)) {
        *o = u8::from_str_radix(std::str::from_utf8(two).ok()?, 16).ok()?;
    }
    Some(out)
}

/// In groups that two people can compare over the phone.
pub fn readable(fingerprint: &[u8; 32]) -> String {
    fingerprint.chunks(16).map(|line| line.chunks(2).map(hex).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\n")
}

impl Hosts {
    pub fn parse(text: &str) -> Self {
        Self(text.lines().filter_map(|l| {
            let mut parts = l.splitn(3, ' ');
            Some(Known { fingerprint: unhex(parts.next()?)?, address: parts.next()?.into(), user: parts.next().unwrap_or("").into() })
        }).collect())
    }

    pub fn text(&self) -> String {
        self.0.iter().map(|k| format!("{} {} {}\n", hex(&k.fingerprint), k.address, k.user)).collect()
    }

    pub fn load() -> Self {
        files::read(FILE).map_or_else(Self::default, |t| Self::parse(&t))
    }

    pub fn find(&self, address: &str) -> Option<&Known> {
        let a = plain(address);
        self.0.iter().find(|k| k.address == a)
    }

    /// How to recognise a host. All virtual machines on it share its identity.
    pub fn fingerprint(&self, address: &str) -> Option<[u8; 32]> {
        let host = |a: &str| plain(slip_proto::split_machine(a).0);
        let a = host(address);
        self.find(address).or_else(|| self.0.iter().find(|k| host(&k.address) == a)).map(|k| k.fingerprint)
    }

    /// Notes a host as the latest one used, and saves.
    pub fn remember(&mut self, address: &str, fingerprint: [u8; 32], user: &str) {
        let address = plain(address);
        self.0.retain(|k| k.address != address);
        // Line ends would break the file. No account has them.
        self.0.insert(0, Known { address, fingerprint, user: user.replace(['\n', '\r'], "") });
        self.0.truncate(MOST);
        files::write(FILE, &self.text());
    }

    pub fn forget(&mut self, address: &str) {
        self.0.retain(|k| k.address != address);
        files::write(FILE, &self.text());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_compared_without_what_goes_without_saying() {
        for a in ["slip://Box", "box:47800", "BOX", "slip://box:47800/"] {
            assert_eq!(plain(a), "box");
        }
        assert_eq!(plain("box:1"), "box:1");
        assert_eq!(plain("slip://Node:47800/Web"), "node/Web");
    }

    #[test]
    fn machines_are_recognised_by_their_host() {
        let h = Hosts(vec![Known { address: "node/101".into(), fingerprint: [7; 32], user: "ann".into() }]);
        assert_eq!(h.fingerprint("NODE/102"), Some([7; 32]));
        assert_eq!(h.fingerprint("node:1/101"), None);
        assert!(h.find("node/102").is_none());
    }

    #[test]
    fn survives_a_round_trip_and_bad_lines() {
        let k = |a: &str, u: &str| Known { address: a.into(), fingerprint: [7; 32], user: u.into() };
        let h = Hosts(vec![k("box", "ann lee"), k("10.0.0.1:99", "")]);
        assert_eq!(Hosts::parse(&h.text()), h);
        assert_eq!(Hosts::parse("nonsense\n00 box ann\n\n"), Hosts::default());
        assert_eq!(unhex(&readable(&[0xab; 32]).replace('\n', " ")), Some([0xab; 32]));
    }
}
