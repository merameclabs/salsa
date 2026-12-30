//! What RFB's input means to the computer: an X keysym and a pointer's
//! button mask, turned into what Windows' `SendInput` takes. Kept apart from Windows' calls, so
//! that the rules are tested on any machine.
//!
//! - **Keys:** a keysym with a key of its own (Return, the arrows, F1, the modifiers…) is that
//!   virtual key. A character is typed as itself (`KEYEVENTF_UNICODE`), whatever the layout and
//!   whether or not Shift is held, so an agent's text arrives as it was sent; while Ctrl, Alt or
//!   the Windows key is held a letter or digit is its virtual key instead ([`shortcut_vk`]), so
//!   that Ctrl+C is a shortcut, and the same one on every layout. A key is released as it was pressed, whatever was held between.
//!   Which virtual keys take `KEYEVENTF_EXTENDEDKEY` is `enigo`'s to say.
//! - **The pointer:** buttons 1, 2 and 3 are left, middle and right; 4 and 5 a notch of the wheel
//!   up and down, 6 and 7 left and right, on the press alone.

use std::collections::HashMap;

/// What a key event sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sent {
    /// A virtual key.
    Vk(u8),
    /// A character, as UTF-16 (`KEYEVENTF_UNICODE`, one input per unit).
    Unicode(Vec<u16>),
}

/// The virtual key of a keysym with a key of its own.
fn special(keysym: u32) -> Option<u8> {
    Some(match keysym {
        0xff08 => 0x08,                                    // BackSpace
        0xff09 | 0xfe20 => 0x09,                           // Tab, ISO_Left_Tab
        0xff0d => 0x0d,                                    // Return
        0xff13 => 0x13,                                    // Pause
        0xff14 => 0x91,                                    // Scroll_Lock
        0xff1b => 0x1b,                                    // Escape
        0xff50 => 0x24,                                    // Home
        0xff51 => 0x25,                                    // Left
        0xff52 => 0x26,                                    // Up
        0xff53 => 0x27,                                    // Right
        0xff54 => 0x28,                                    // Down
        0xff55 => 0x21,                                    // Prior
        0xff56 => 0x22,                                    // Next
        0xff57 => 0x23,                                    // End
        0xff61 => 0x2c,                                    // Print
        0xff63 => 0x2d,                                    // Insert
        0xff67 => 0x5d,                                    // Menu
        0xff7f => 0x90,                                    // Num_Lock
        0xff8d => 0x0d,                                    // KP_Enter
        0xff95 => 0x24,                                    // KP_Home
        0xff96 => 0x25,                                    // KP_Left
        0xff97 => 0x26,                                    // KP_Up
        0xff98 => 0x27,                                    // KP_Right
        0xff99 => 0x28,                                    // KP_Down
        0xff9a => 0x21,                                    // KP_Prior
        0xff9b => 0x22,                                    // KP_Next
        0xff9c => 0x23,                                    // KP_End
        0xff9e => 0x2d,                                    // KP_Insert
        0xff9f => 0x2e,                                    // KP_Delete
        0xffaa => 0x6a,                                    // KP_Multiply
        0xffab => 0x6b,                                    // KP_Add
        0xffad => 0x6d,                                    // KP_Subtract
        0xffae => 0x6e,                                    // KP_Decimal
        0xffaf => 0x6f,                                    // KP_Divide
        0xffb0..=0xffb9 => 0x60 + (keysym - 0xffb0) as u8, // KP_0..KP_9
        0xffbe..=0xffc9 => 0x70 + (keysym - 0xffbe) as u8, // F1..F12
        0xffe1 => 0xa0,                                    // Shift_L
        0xffe2 => 0xa1,                                    // Shift_R
        0xffe3 => 0xa2,                                    // Control_L
        0xffe4 => 0xa3,                                    // Control_R
        0xffe5 => 0x14,                                    // Caps_Lock
        0xffe7 | 0xffeb => 0x5b,                           // Meta_L, Super_L: the Windows key
        0xffe8 | 0xffec => 0x5c,                           // Meta_R, Super_R
        0xffe9 => 0xa4,                                    // Alt_L
        0xffea | 0xfe03 => 0xa5,                           // Alt_R, ISO_Level3_Shift (AltGr)
        0xffff => 0x2e,                                    // Delete
        _ => return None,
    })
}

/// The character a keysym types: Latin-1's keysyms are their code points, and `0x01000000 + U`
/// is any other.
fn character(keysym: u32) -> Option<char> {
    match keysym {
        0x20..=0x7e | 0xa0..=0xff => char::from_u32(keysym),
        0x0100_0100..=0x0110_ffff => char::from_u32(keysym - 0x0100_0000),
        _ => None,
    }
}

/// A character's virtual key in a shortcut: a letter's or digit's is its upper-case ASCII code, on
/// every layout (`VK_A`…`VK_Z`, `0`…`9`), and `+`, `-`, `,` and `.` have keys that Windows names on
/// every layout too (a browser's zoom, an application's settings); any other character is typed as
/// itself.
pub fn shortcut_vk(c: char) -> Option<u8> {
    Some(match c {
        '+' | '=' => 0xbb, // VK_OEM_PLUS
        ',' => 0xbc,       // VK_OEM_COMMA
        '-' => 0xbd,       // VK_OEM_MINUS
        '.' => 0xbe,       // VK_OEM_PERIOD
        c if c.is_ascii_alphanumeric() => c.to_ascii_uppercase() as u8,
        _ => return None,
    })
}

/// Whether the keysym is a modifier that makes a character a shortcut: Ctrl, the left Alt, or the
/// Windows key (not Shift, and not AltGr, which composes characters).
fn shortcut_modifier(keysym: u32) -> bool {
    matches!(
        keysym,
        0xffe3 | 0xffe4 | 0xffe9 | 0xffe7 | 0xffe8 | 0xffeb | 0xffec
    )
}

/// The keyboard as RFB has pressed it: what each held keysym sent, so that its release sends the
/// same, and whether a shortcut modifier is held.
#[derive(Debug, Default)]
pub struct Keyboard {
    held: HashMap<u32, Sent>,
}

impl Keyboard {
    /// What a key event sends. `None` for a keysym it doesn't know, or the release of a
    /// character it never pressed.
    pub fn event(&mut self, keysym: u32, down: bool) -> Option<Sent> {
        if !down {
            return self
                .held
                .remove(&keysym)
                .or_else(|| special(keysym).map(Sent::Vk));
        }
        if let Some(sent) = self.held.get(&keysym) {
            // A repeat: the same again.
            return Some(sent.clone());
        }
        let sent = if let Some(vk) = special(keysym) {
            Sent::Vk(vk)
        } else {
            let c = character(keysym)?;
            let shortcut = self.held.keys().any(|k| shortcut_modifier(*k));
            match shortcut_vk(c).filter(|_| shortcut) {
                Some(vk) => Sent::Vk(vk),
                None => Sent::Unicode(c.encode_utf16(&mut [0; 2]).to_vec()),
            }
        };
        self.held.insert(keysym, sent.clone());
        Some(sent)
    }

    /// Whether pressing `keysym` now is Ctrl+Alt+Del, the secure attention sequence: Delete (or
    /// the keypad's) while a Ctrl and an Alt are held. Windows takes it from no `SendInput`, so
    /// the client as a service sends it otherwise ([`crate::service`]).
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub fn secure_attention(&self, keysym: u32, down: bool) -> bool {
        let held = |keys: &[u32]| keys.iter().any(|k| self.held.contains_key(k));
        down && matches!(keysym, 0xffff | 0xff9f)
            && held(&[0xffe3, 0xffe4])
            && held(&[0xffe9, 0xffea])
    }
}

/// A pointer button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// What a change of the button mask does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mouse {
    Button {
        button: Button,
        down: bool,
    },
    /// One notch: `WHEEL_DELTA` (120), positive up or right.
    Wheel {
        horizontal: bool,
        delta: i32,
    },
}

/// The pointer's button changes from mask `old` to `new`, in RFB's bit order.
pub fn mouse_changes(old: u8, new: u8) -> Vec<Mouse> {
    let mut changes = Vec::new();
    for (bit, button) in [(0, Button::Left), (1, Button::Middle), (2, Button::Right)] {
        let (was, is) = (old >> bit & 1 == 1, new >> bit & 1 == 1);
        if was != is {
            changes.push(Mouse::Button { button, down: is });
        }
    }
    for (bit, horizontal, delta) in [
        (3, false, 120),
        (4, false, -120),
        (5, true, -120),
        (6, true, 120),
    ] {
        if old >> bit & 1 == 0 && new >> bit & 1 == 1 {
            changes.push(Mouse::Wheel { horizontal, delta });
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_are_typed_as_themselves_and_shortcuts_as_keys() {
        let mut kb = Keyboard::default();
        // Text: each character as itself, Shift or not.
        assert_eq!(kb.event(0x61, true), Some(Sent::Unicode(vec![0x61])));
        assert_eq!(kb.event(0x61, false), Some(Sent::Unicode(vec![0x61])));
        assert_eq!(kb.event(0xffe1, true), Some(Sent::Vk(0xa0)));
        assert_eq!(kb.event(0x41, true), Some(Sent::Unicode(vec![0x41])));
        assert_eq!(kb.event(0x41, false), Some(Sent::Unicode(vec![0x41])));
        kb.event(0xffe1, false);
        // é (Latin-1) and € (0x01000000 + U+20AC), and one beyond the BMP.
        assert_eq!(kb.event(0xe9, true), Some(Sent::Unicode(vec![0xe9])));
        assert_eq!(
            kb.event(0x0100_20ac, true),
            Some(Sent::Unicode(vec![0x20ac]))
        );
        assert_eq!(
            kb.event(0x0101_f600, true),
            Some(Sent::Unicode(vec![0xd83d, 0xde00]))
        );
        for keysym in [0xe9, 0x0100_20ac, 0x0101_f600] {
            assert!(kb.event(keysym, false).is_some());
        }
        // Ctrl+C: the layout's key for c, released as pressed though Ctrl went up first.
        assert_eq!(kb.event(0xffe3, true), Some(Sent::Vk(0xa2)));
        assert_eq!(kb.event(0x63, true), Some(Sent::Vk(0x43)));
        assert_eq!(kb.event(0xffe3, false), Some(Sent::Vk(0xa2)));
        assert_eq!(kb.event(0x63, false), Some(Sent::Vk(0x43)));
        // A browser's zoom.
        kb.event(0xffe3, true);
        assert_eq!(kb.event(0x2d, true), Some(Sent::Vk(0xbd)));
        assert_eq!(kb.event(0x2d, false), Some(Sent::Vk(0xbd)));
        assert_eq!(kb.event(0x3d, true), Some(Sent::Vk(0xbb)));
        kb.event(0x3d, false);
        kb.event(0xffe3, false);
        // A character the layout has no key for is typed as itself, even with Ctrl.
        kb.event(0xffe3, true);
        assert_eq!(kb.event(0xe9, true), Some(Sent::Unicode(vec![0xe9])));
        kb.event(0xffe3, false);
        // Keys of their own.
        assert_eq!(kb.event(0xff0d, true), Some(Sent::Vk(0x0d)));
        assert_eq!(kb.event(0xff51, true), Some(Sent::Vk(0x25)));
        assert_eq!(kb.event(0xffc9, true), Some(Sent::Vk(0x7b)));
        assert_eq!(kb.event(0xffff, true), Some(Sent::Vk(0x2e)));
        // Unknown keysyms, and a release of a character never pressed, send nothing.
        assert_eq!(kb.event(0xfe50, true), None);
        assert_eq!(kb.event(0x7a, false), None);
        // A release of a key of its own never pressed is sent: nothing stays held.
        assert_eq!(kb.event(0xffe9, false), Some(Sent::Vk(0xa4)));
    }

    #[test]
    fn ctrl_alt_del_is_the_secure_attention_sequence() {
        let mut k = Keyboard::default();
        // The session menu's Send Ctrl+Alt+Del: Control_L, Alt_L, Delete.
        assert!(!k.secure_attention(0xffff, true));
        k.event(0xffe3, true);
        assert!(!k.secure_attention(0xffff, true));
        k.event(0xffe9, true);
        assert!(k.secure_attention(0xffff, true));
        assert!(k.secure_attention(0xff9f, true));
        assert!(!k.secure_attention(0xffff, false));
        // Ctrl+Alt with another key, or Ctrl+Shift+Del, isn't.
        assert!(!k.secure_attention(0xff08, true));
        k.event(0xffe9, false);
        k.event(0xffe1, true);
        assert!(!k.secure_attention(0xffff, true));
        // The right-hand keys are as good.
        let mut k = Keyboard::default();
        k.event(0xffe4, true);
        k.event(0xffea, true);
        assert!(k.secure_attention(0xffff, true));
    }

    #[test]
    fn the_mask_becomes_buttons_and_notches() {
        use Button::*;
        assert_eq!(mouse_changes(0, 0), vec![]);
        assert_eq!(
            mouse_changes(0, 1),
            vec![Mouse::Button {
                button: Left,
                down: true
            }]
        );
        assert_eq!(
            mouse_changes(1, 4),
            vec![
                Mouse::Button {
                    button: Left,
                    down: false
                },
                Mouse::Button {
                    button: Right,
                    down: true
                }
            ]
        );
        assert_eq!(
            mouse_changes(0, 8),
            vec![Mouse::Wheel {
                horizontal: false,
                delta: 120
            }]
        );
        // The wheel's release does nothing; its next press is a notch again.
        assert_eq!(mouse_changes(8, 0), vec![]);
        assert_eq!(
            mouse_changes(0, 16),
            vec![Mouse::Wheel {
                horizontal: false,
                delta: -120
            }]
        );
        assert_eq!(
            mouse_changes(2, 2 | 64),
            vec![Mouse::Wheel {
                horizontal: true,
                delta: 120
            }]
        );
    }
}
