//! Which accounts have their password in the system's store. Keeping this list means that the store, which may have to be
//! unlocked first, is only asked when it has something.

use slip_client::{files::{read, write}, hosts::plain};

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
        let a = plain(address.trim());
        self.0.iter().any(|(b, u)| *b == a && u == user)
    }

    /// The accounts on this host.
    pub fn users(&self, address: &str) -> Vec<String> {
        let a = plain(address);
        self.0.iter().filter(|(b, _)| *b == a).map(|(_, u)| u.clone()).collect()
    }

    /// Notes that a password is there now, or no longer. Another viewer may have changed the list meanwhile.
    pub fn note(&mut self, address: &str, user: &str, there: bool) {
        *self = Self::load();
        self.change(address, user, there);
        write(FILE, &self.text());
    }

    fn change(&mut self, address: &str, user: &str, there: bool) {
        let one = (plain(address), user.to_string());
        self.0.retain(|o| *o != one);
        if there {
            self.0.push(one);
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
        assert!(s.has("BOX", "ann lee") && !s.has("box", "ann") && !s.has("node/102", "root@pam"));
        assert_eq!(s.users("node/101"), ["root@pam"]);
        s.change("box", "ann lee", false);
        assert!(!s.has("box", "ann lee"));
    }
}
