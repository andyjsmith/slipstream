//! Which accounts have their password in the system's store. Keeping this list means that the store, which may have to be
//! unlocked first, is only asked when it has something.

use slip_client::{files::{read, write}, hosts::host_of};

const FILE: &str = "passwords.txt";

/// Lines of "address user". The passwords themselves are not here.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Saved(Vec<(String, String)>);

impl Saved {
    fn parse(text: &str) -> Self {
        Self(text.lines().filter_map(|l| l.split_once(' ')).map(|(a, u)| (a.into(), u.into())).collect())
    }

    fn text(&self) -> String {
        self.0.iter().map(|(a, u)| format!("{a} {u}\n")).collect()
    }

    pub fn load() -> Self {
        read(FILE).map_or_else(Self::default, |t| Self::parse(&t))
    }

    pub fn has(&self, address: &str, user: &str) -> bool {
        self.place(address, user).is_some()
    }

    /// Where the store has the password of this account. Virtual machines have none of their own: it is the host that
    /// checks it, so one password serves for all of them.
    pub fn place(&self, address: &str, user: &str) -> Option<String> {
        self.places(address, user).into_iter().next()
    }

    /// The same with those from before version 0.4, which were kept for each machine. The host's own comes first.
    pub fn places(&self, address: &str, user: &str) -> Vec<String> {
        let host = host_of(address);
        let mut all: Vec<_> = self.0.iter().filter(|(a, u)| u == user && host_of(a) == host).map(|(a, _)| a.clone()).collect();
        all.sort_by_key(|a| *a != host);
        all
    }

    /// The accounts on this host.
    pub fn users(&self, address: &str) -> Vec<String> {
        let host = host_of(address);
        let mut all: Vec<_> = self.0.iter().filter(|(a, _)| host_of(a) == host).map(|(_, u)| u.clone()).collect();
        all.sort();
        all.dedup();
        all
    }

    /// Notes that a password is there now, or no longer. Another viewer may have changed the list meanwhile.
    pub fn note(&mut self, address: &str, user: &str, there: bool) {
        *self = Self::load();
        self.change(address, user, there);
        write(FILE, &self.text());
    }

    fn change(&mut self, address: &str, user: &str, there: bool) {
        let host = host_of(address);
        self.0.retain(|(a, u)| u != user || host_of(a) != host);
        if there {
            self.0.push((host, user.to_string()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_are_found_however_the_host_is_written() {
        let mut s = Saved::default();
        s.change("slip://Box:47800", "ann lee", true);
        s.change("box", "ann lee", true);
        s.change("node/101", "root@pam", true);
        assert_eq!(Saved::parse(&s.text()), s);
        assert_eq!(s.0.len(), 2);
        assert!(s.has("BOX", "ann lee") && !s.has("box", "ann") && !s.has("node:1/101", "root@pam"));
        s.change("box", "ann lee", false);
        assert!(!s.has("box", "ann lee"));
    }

    #[test]
    fn machines_share_the_password_of_their_host() {
        let mut s = Saved::parse("node/101 root@pam\nnode/102 root@pam\nnode/102 ann@pve\n");
        assert_eq!(s.place("node/103", "root@pam").as_deref(), Some("node/101"));
        assert_eq!(s.users("node/7"), ["ann@pve", "root@pam"]);
        s.0.push(("node".into(), "root@pam".into()));
        assert_eq!(s.places("node/102", "root@pam"), ["node", "node/101", "node/102"]);
        s.change("node/103", "root@pam", true);
        assert_eq!(s.text(), "node/102 ann@pve\nnode root@pam\n");
        s.change("node/101", "ann@pve", false);
        assert_eq!(s.text(), "node root@pam\n");
    }
}
