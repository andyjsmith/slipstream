//! Turns what an on-screen keyboard types into keys. Hosts know keys by their place, so this goes by the US layout.

pub const SHIFT: u16 = 42;
/// Keys that wait for the next one, in the order of their bits.
pub const MODIFIERS: [u16; 4] = [29, 56, SHIFT, 125];

/// The key for a character, and whether it needs Shift.
pub fn key(c: char) -> Option<(u16, bool)> {
    const ROWS: [(u16, &str, &str); 4] = [
        (2, "1234567890-=", "!@#$%^&*()_+"),
        (16, "qwertyuiop[]", "QWERTYUIOP{}"),
        (30, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
        (43, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
    ];
    // Phones like to type these instead of the plain ones.
    let c = match c {
        '\n' | '\r' => return Some((28, false)),
        '\t' => return Some((15, false)),
        '\u{8}' => return Some((14, false)),
        '\u{1b}' => return Some((1, false)),
        ' ' | '\u{a0}' => return Some((57, false)),
        '‘' | '’' => '\'',
        '“' | '”' => '"',
        '–' | '—' => '-',
        c => c,
    };
    ROWS.iter().find_map(|(first, plain, shifted)| {
        let at = |row: &str| row.chars().position(|r| r == c).map(|i| first + i as u16);
        at(plain).map(|k| (k, false)).or_else(|| at(shifted).map(|k| (k, true)))
    })
}

/// The key for a number that USB keyboards use.
pub fn from_usb(usage: u32) -> Option<u16> {
    #[rustfmt::skip]
    const FROM_A: [u8; 108] = [
        30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45, 21, 44, // A to Z
        2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 28, 1, 14, 15, 57, 12, 13, 26, 27, 43, 43, 39, 40, 41, 51, 52, 53, 58, // 1 to Caps Lock
        59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 87, 88, 99, 70, 119, 110, 102, 104, 111, 107, 109, 106, 105, 108, 103, // F1 to Up
        69, 98, 55, 74, 78, 96, 79, 80, 81, 75, 76, 77, 71, 72, 73, 82, 83, 86, 127, 116, 117, // the number pad
        183, 184, 185, 186, 187, 188, 189, 190, // F13 to F20
    ];
    const FROM_CTRL: [u8; 8] = [29, 42, 56, 125, 97, 54, 100, 126];
    let at = |all: &[u8], first: u32| usage.checked_sub(first).and_then(|i| all.get(i as usize)).map(|c| u16::from(*c));
    at(&FROM_A, 4).or_else(|| at(&FROM_CTRL, 0xe0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_numbers_become_keys() {
        for (usage, code) in [(4, 30), (0x1d, 44), (0x27, 11), (0x28, 28), (0x39, 58), (0x3a, 59), (0x45, 88), (0x52, 103), (0x53, 69), (0x63, 83), (0x68, 183), (0x6f, 190), (0xe0, 29), (0xe7, 126)] {
            assert_eq!(from_usb(usage), Some(code), "{usage:#x}");
        }
        assert!([0, 3, 0x70, 0xe8].iter().all(|u| from_usb(*u).is_none()));
    }

    #[test]
    fn characters_become_keys() {
        for (c, k) in [('a', (30, false)), ('A', (30, true)), ('`', (41, false)), ('~', (41, true)), ('\\', (43, false)), ('z', (44, false)), ('?', (53, true)), ('0', (11, false)), ('+', (13, true)), ('}', (27, true)), ('’', (40, false)), ('…', (0, false))] {
            assert_eq!(key(c), Some(k).filter(|k| k.0 > 0), "{c}");
        }
        assert!((' '..='~').all(|c| key(c).is_some()));
    }
}
