//! Keys travel as Linux evdev codes. This translates them from and to PC scan codes, as Windows uses them.

/// Linux evdev code for a PC scan code (set 1), as Windows reports it.
pub fn evdev(scan: u8, extended: bool) -> Option<u16> {
    Some(match (extended, scan) {
        // Evdev numbered its basic keys after these scan codes.
        (false, 0x01..=0x53 | 0x56..=0x58) => scan.into(),
        (false, 0x59) => 117, // keypad equals
        (false, 0x64..=0x6e) => 183 + u16::from(scan - 0x64), // F13 to F23
        (false, 0x76) => 194, // F24
        // Japanese keyboards: ro, henkan, muhenkan, kana, yen.
        (false, 0x73) => 89,
        (false, 0x79) => 92,
        (false, 0x7b) => 94,
        (false, 0x70) => 93,
        (false, 0x7d) => 124,
        (true, 0x1c) => 96,  // keypad enter
        (true, 0x1d) => 97,  // right ctrl
        (true, 0x35) => 98,  // keypad slash
        (true, 0x37) => 99,  // print screen
        (true, 0x38) => 100, // right alt
        (true, 0x47..=0x49) => 102 + u16::from(scan - 0x47), // home, up, page up
        (true, 0x4b) => 105, // left
        (true, 0x4d) => 106, // right
        (true, 0x4f..=0x53) => 107 + u16::from(scan - 0x4f), // end, down, page down, insert, delete
        (true, 0x5b..=0x5d) => 125 + u16::from(scan - 0x5b), // left and right Windows, menu
        (true, 0x20) => 113, // mute
        (true, 0x2e) => 114, // volume down
        (true, 0x30) => 115, // volume up
        (true, 0x19) => 163, // next track
        (true, 0x22) => 164, // play or pause
        (true, 0x10) => 165, // previous track
        _ => return None,
    })
}

/// The scan code and whether it is an extended one, the reverse of [`evdev`].
pub fn scan_code(code: u16) -> Option<(u8, bool)> {
    [false, true].into_iter().flat_map(|ext| (1..0x80).map(move |s| (s, ext))).find(|(s, ext)| evdev(*s, *ext) == Some(code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(evdev(0x1e, false), Some(30)); // A
        assert_eq!(evdev(0x48, false), Some(72)); // keypad 8
        assert_eq!(evdev(0x48, true), Some(103)); // up arrow
        assert_eq!(evdev(0x53, true), Some(111)); // delete
        assert_eq!(evdev(0x00, false), None);
        assert_eq!(evdev(0x2a, true), None); // fake shift
    }

    #[test]
    fn every_key_survives_the_way_back() {
        for (scan, ext) in (0..=255).flat_map(|s| [(s, false), (s, true)]) {
            if let Some(code) = evdev(scan, ext) {
                assert_eq!(scan_code(code), Some((scan, ext)));
            }
        }
        assert_eq!(scan_code(0), None);
    }
}
