//! Android key codes and typed text to PC (XT set 1) scancodes. Extended keys carry 0x80.

pub const SHIFT: u32 = 0x2a;

pub fn android_to_scancode(key: i32) -> Option<u32> {
    const LETTERS: [u32; 26] = [
        0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19, 0x10, 0x13,
        0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c,
    ];
    Some(match key {
        7 => 0x0b,                              // 0
        8..=16 => key as u32 - 8 + 0x02,        // 1-9
        29..=54 => LETTERS[(key - 29) as usize], // A-Z
        131..=140 => key as u32 - 131 + 0x3b,   // F1-F10
        141 => 0x57,
        142 => 0x58,
        19 => 0xc8, // arrows
        20 => 0xd0,
        21 => 0xcb,
        22 => 0xcd,
        55 => 0x33, // , .
        56 => 0x34,
        57 => 0x38, // alt
        58 => 0xb8,
        59 => SHIFT,
        60 => 0x36,
        61 => 0x0f, // tab
        62 => 0x39, // space
        66 => 0x1c, // enter
        67 => 0x0e, // backspace
        68 => 0x29, // ` - = [ ] \ ; ' /
        69 => 0x0c,
        70 => 0x0d,
        71 => 0x1a,
        72 => 0x1b,
        73 => 0x2b,
        74 => 0x27,
        75 => 0x28,
        76 => 0x35,
        92 => 0xc9, // page up / down
        93 => 0xd1,
        111 => 0x01, // escape
        112 => 0xd3, // delete
        113 => 0x1d, // ctrl
        114 => 0x9d,
        115 => 0x3a, // caps lock
        116 => 0x46, // scroll lock
        117 => 0xdb, // meta
        118 => 0xdc,
        122 => 0xc7, // home / end / insert
        123 => 0xcf,
        124 => 0xd2,
        82 => 0xdd, // menu
        120 => 0xb7, // print screen
        143 => 0x45, // num lock
        144 => 0x52, // numpad
        145 => 0x4f,
        146 => 0x50,
        147 => 0x51,
        148 => 0x4b,
        149 => 0x4c,
        150 => 0x4d,
        151 => 0x47,
        152 => 0x48,
        153 => 0x49,
        154 => 0xb5,
        155 => 0x37,
        156 => 0x4a,
        157 => 0x4e,
        158 => 0x53,
        160 => 0x9c,
        _ => return None,
    })
}

/// Scancode and whether shift is needed, on a US layout.
pub fn char_to_scancode(c: char) -> Option<(u32, bool)> {
    const ROWS: [(&str, &str, u32); 4] = [
        ("1234567890-=", "!@#$%^&*()_+", 0x02),
        ("qwertyuiop[]", "QWERTYUIOP{}", 0x10),
        ("asdfghjkl;'`", "ASDFGHJKL:\"~", 0x1e),
        ("\\zxcvbnm,./", "|ZXCVBNM<>?", 0x2b),
    ];
    match c {
        ' ' => return Some((0x39, false)),
        '\n' => return Some((0x1c, false)),
        '\t' => return Some((0x0f, false)),
        _ => {}
    }
    ROWS.iter().find_map(|&(plain, shifted, first)| {
        let at = |row: &str| row.chars().position(|r| r == c).map(|i| first + i as u32);
        at(plain).map(|s| (s, false)).or_else(|| at(shifted).map(|s| (s, true)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_and_digits_agree_between_tables() {
        for (i, c) in ('a'..='z').enumerate() {
            assert_eq!(android_to_scancode(29 + i as i32), char_to_scancode(c).map(|k| k.0), "{c}");
            assert_eq!(char_to_scancode(c.to_ascii_uppercase()), char_to_scancode(c).map(|k| (k.0, true)));
        }
        for (i, c) in ('0'..='9').enumerate() {
            assert_eq!(android_to_scancode(7 + i as i32), char_to_scancode(c).map(|k| k.0), "{c}");
        }
    }

    #[test]
    fn all_printable_ascii_can_be_typed() {
        for b in 0x20u8..0x7f {
            assert!(char_to_scancode(b as char).is_some(), "{}", b as char);
        }
        assert!(char_to_scancode('é').is_none());
        assert!(android_to_scancode(-1).is_none());
    }
}
