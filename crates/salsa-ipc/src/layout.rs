//! The US keyboard layout, in one place for the RDP adapter's translation
//! and the edge's typing for agents: which key types a character, and the
//! keysyms of characters.

/// The key a character has on the US layout: its set-1 scancode, and whether it needs Shift.
/// The 95 printable ASCII characters have one, and nothing else does.
pub fn us_key(c: char) -> Option<(u16, bool)> {
    /// Each row's unshifted and shifted characters, and its first key's scancode.
    const ROWS: [(&str, &str, u16); 5] = [
        ("1234567890-=", "!@#$%^&*()_+", 0x02),
        ("qwertyuiop[]", "QWERTYUIOP{}", 0x10),
        ("asdfghjkl;'`", "ASDFGHJKL:\"~", 0x1E),
        ("\\zxcvbnm,./", "|ZXCVBNM<>?", 0x2B),
        (" ", "", 0x39),
    ];
    for (plain, shifted, first) in ROWS {
        for (shift, keys) in [(false, plain), (true, shifted)] {
            if let Some(i) = keys.chars().position(|k| k == c) {
                return Some((first + i as u16, shift));
            }
        }
    }
    None
}

/// The character a printable keysym is: itself for 0x20–0x7E and 0xA0–0xFF, and the code point
/// for 0x01000000 + a Unicode scalar value.
pub fn character(keysym: u32) -> Option<char> {
    match keysym {
        0x20..=0x7E | 0xA0..=0xFF => char::from_u32(keysym),
        0x0100_0000..=0x0110_FFFF => char::from_u32(keysym - 0x0100_0000),
        _ => None,
    }
}

/// A character's keysym: the character itself for 0x20–0x7E and 0xA0–0xFF, else 0x01000000 + its
/// code point. The inverse of [`character`] on printable characters.
pub fn keysym(c: char) -> u32 {
    match u32::from(c) {
        n @ (0x20..=0x7E | 0xA0..=0xFF) => n,
        n => 0x0100_0000 + n,
    }
}

/// A keyboard layout an rdp session connects with: `Open.keyboard`'s ids,
/// each with its Windows keyboard layout (KLID), keyboard type and subtype. Every one has 12
/// function keys. A session without one connects with US, as [`KeyboardLayout::Us`] does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum KeyboardLayout {
    Us,
    Gb,
    De,
    Fr,
    Es,
    It,
    Se,
    Jp,
}

impl KeyboardLayout {
    /// Every layout, in the page's order, which is `salsa_proto::control::KEYBOARD_LAYOUTS`'s.
    pub const ALL: [Self; 8] = [
        Self::Us,
        Self::Gb,
        Self::De,
        Self::Fr,
        Self::Es,
        Self::It,
        Self::Se,
        Self::Jp,
    ];

    /// The id the wire carries.
    pub fn id(self) -> &'static str {
        match self {
            Self::Us => "us",
            Self::Gb => "gb",
            Self::De => "de",
            Self::Fr => "fr",
            Self::Es => "es",
            Self::It => "it",
            Self::Se => "se",
            Self::Jp => "jp",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.id() == id)
    }

    /// The Windows keyboard layout: the input locale identifier (KLID) the client core data
    /// carries as `keyboardLayout`.
    pub fn klid(self) -> u32 {
        match self {
            Self::Us => 0x0409,
            Self::Gb => 0x0809,
            Self::De => 0x0407,
            Self::Fr => 0x040C,
            Self::Es => 0x040A,
            Self::It => 0x0410,
            Self::Se => 0x041D,
            Self::Jp => 0x0411,
        }
    }

    /// The keyboard type: 4 (IBM enhanced, 101/102 keys), or 7 for Japanese.
    pub fn keyboard_type(self) -> u32 {
        match self {
            Self::Jp => 7,
            _ => 4,
        }
    }

    /// The keyboard subtype: 2 for a Japanese 106/109-key keyboard, else 0.
    pub fn subtype(self) -> u32 {
        match self {
            Self::Jp => 2,
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_layouts_name_their_windows_layouts() {
        // The table of layouts, row by row: id, KLID, type, subtype.
        let table = [
            (KeyboardLayout::Us, "us", 0x0000_0409, 1033, 4, 0),
            (KeyboardLayout::Gb, "gb", 0x0000_0809, 2057, 4, 0),
            (KeyboardLayout::De, "de", 0x0000_0407, 1031, 4, 0),
            (KeyboardLayout::Fr, "fr", 0x0000_040C, 1036, 4, 0),
            (KeyboardLayout::Es, "es", 0x0000_040A, 1034, 4, 0),
            (KeyboardLayout::It, "it", 0x0000_0410, 1040, 4, 0),
            (KeyboardLayout::Se, "se", 0x0000_041D, 1053, 4, 0),
            (KeyboardLayout::Jp, "jp", 0x0000_0411, 1041, 7, 2),
        ];
        for (layout, id, klid, decimal, ty, sub) in table {
            assert_eq!(layout.id(), id);
            assert_eq!(layout.klid(), klid, "{id}");
            assert_eq!(layout.klid(), decimal, "{id}");
            assert_eq!(layout.keyboard_type(), ty, "{id}");
            assert_eq!(layout.subtype(), sub, "{id}");
            assert_eq!(KeyboardLayout::from_id(id), Some(layout));
        }
        for unknown in ["xx", "", "US", "de ", "ja", "en-us"] {
            assert_eq!(KeyboardLayout::from_id(unknown), None, "{unknown:?}");
        }
        assert_eq!(KeyboardLayout::ALL, table.map(|row| row.0));
    }
}
