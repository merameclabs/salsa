//! The VNC keyboard: what a key goes to the server as, for a page, an embedder and an agent alike,
//! and the keyboard extensions, QEMU's Extended Key Event and LED state, in a person's session (an
//! agent types keysyms, and asks for neither).
//!
//! - **Under Shift**. A VNC server types the keysym it is sent, and
//!   lifts Shift where its layout has it without (RFC 6143, 7.5.4), so the program would miss the
//!   Shift of a shortcut. Two are sent as what they are with Shift:
//!   - a letter of a shortcut (Shift with Control, Alt, Meta or Super) as its capital: with Caps
//!     Lock on, a browser names Ctrl+Shift+S by the small letter. With Shift alone a small letter
//!     is text, which someone with Caps Lock on typed, and stays;
//!   - Tab as ISO_Left_Tab, to a server that says it is built on LibVNCServer (ServerIdentity):
//!     x11vnc is, and lifts Shift for a Tab. The RFC asks clients for a shifted Tab, so every
//!     other server gets that.
//!
//!   A key's release is what its press was, whether or not Shift is still down. A scancode beside the
//!   keysym changes none of this: TigerVNC takes it, and types by the keysym all the same.
//! - **Extended Key Event** (pseudo-encoding −258): once the server has confirmed it (its rect of
//!   that encoding), a key that came with its scancode (SWP `KeySym.code`, from the page's
//!   `KeyboardEvent.code`) goes as QEMU's message, with the keysym and the XT scancode: QEMU types
//!   the key the scancode names, in the guest's layout. Until then, and for a key with no
//!   scancode (composed text, an agent's), a KeyEvent with the keysym, as before.
//! - **LED state** (pseudo-encoding −261): the server's Caps, Num and Scroll Lock. The page sends
//!   its own as `Sync`s (when the desktop takes the keyboard, and when they change); before the
//!   controller's next key, and at a `Sync`, a lock that differs is toggled on the server, by its
//!   key pressed and released: VNC has no message that sets one, as RDP's `TS_SYNC_EVENT` does.
//!   A server that never reported its LED state gets no toggle, and neither does one whose
//!   controller left until its page's next `Sync`.
//! - **The model.** A lock key the controller presses toggles the lock on both sides, so the
//!   session flips both bits at once, and so for its own toggles: the server's LED report comes
//!   later (a QEMU guest sets its LEDs when it has read the key). A report that disagrees with a
//!   bit flipped since the last report is taken as one from before the flip, and is ignored
//!   once for that bit; the next is believed.

use super::rfb;

/// `Sync.locks`' bits the server's LED state has: Scroll, Num and Caps Lock.
pub const LOCKS: u8 = 0b111;

/// The lock a key toggles, as its `Sync.locks` bit, or 0: by its scancode when it has one, else
/// by its keysym.
pub fn lock_bit(keysym: u32, code: Option<u16>) -> u8 {
    match code {
        Some(0x46) => 1,
        Some(0x45) => 2,
        Some(0x3A) => 4,
        Some(_) => 0,
        None => match keysym {
            0xFF14 => 1,
            0xFF7F => 2,
            0xFFE5 => 4,
            _ => 0,
        },
    }
}

/// Each lock's key: the keysym and the set-1 scancode the session toggles it with.
fn lock_key(bit: u8) -> (u32, u16) {
    match bit {
        1 => (0xFF14, 0x46),
        2 => (0xFF7F, 0x45),
        _ => (0xFFE5, 0x3A),
    }
}

const TAB: u32 = 0xFF09;
const ISO_LEFT_TAB: u32 = 0xFE20;

/// Shift_L and Shift_R.
fn is_shift(keysym: u32) -> bool {
    matches!(keysym, 0xFFE1 | 0xFFE2)
}

/// Shift, Control, Meta, Alt or Super, either side: no lock.
fn is_modifier(keysym: u32) -> bool {
    matches!(keysym, 0xFFE1..=0xFFE4 | 0xFFE7..=0xFFEC)
}

/// A letter's keysym as its capital's; any other as it is, and a letter whose capital is no
/// single one (ß).
fn capital(keysym: u32) -> u32 {
    let point = match keysym {
        0x20..=0xFF => keysym,
        0x0100_0100..=0x0110_FFFF => keysym - 0x0100_0000,
        _ => return keysym,
    };
    let mut upper = char::from_u32(point)
        .into_iter()
        .flat_map(char::to_uppercase);
    match (upper.next().map(u32::from), upper.next()) {
        (Some(c @ ..=0xFF), None) => c,
        (Some(c), None) => 0x0100_0000 + c,
        _ => keysym,
    }
}

/// A session's keyboard: what the server confirmed, and both sides' lock states.
#[derive(Debug, Default)]
pub struct Keyboard {
    /// The server confirmed QEMU's Extended Key Event.
    qemu: bool,
    /// The server is built on LibVNCServer.
    libvncserver: bool,
    /// The modifiers held.
    modifiers: Vec<u32>,
    /// Keys held that were sent as another keysym: the key's own, and the one sent.
    sent_as: Vec<(u32, u32)>,
    /// The server's lock states, once it has reported them, with the toggles sent since.
    server: Option<u8>,
    /// The controller's, from its last `Sync`, with the lock keys it pressed since.
    page: Option<u8>,
    /// Bits flipped since the server's last report: a report that disagrees is ignored once.
    flipped: u8,
    /// Lock keys the controller holds: no toggle while one is down.
    held: u8,
    /// Toggles sent: the dev stats' `keyboard.lock_toggles`.
    pub toggles: u64,
    /// The controller's keys sent as QEMU's Extended Key Event: the dev stats'
    /// `keyboard.qemu_key_events`.
    pub qemu_events: u64,
}

impl Keyboard {
    /// The server confirmed QEMU's Extended Key Event.
    pub fn confirmed(&mut self) {
        self.qemu = true;
    }

    /// The server named LibVNCServer in its ServerIdentity.
    pub fn libvncserver(&mut self) {
        self.libvncserver = true;
    }

    /// The server's LED state.
    pub fn leds(&mut self, state: u8) {
        let state = state & LOCKS;
        let Some(known) = self.server else {
            self.server = Some(state);
            return;
        };
        // A flipped bit the report contradicts is kept, once: the report came before the flip.
        let kept = (known ^ state) & self.flipped;
        self.flipped = 0;
        self.server = Some((state & !kept) | (known & kept));
    }

    /// The server's lock states as the session knows them: the dev stats' `keyboard.leds`.
    pub fn server(&self) -> Option<u8> {
        self.server
    }

    /// The controller's `Sync`: its lock states, which the server's are set to.
    pub fn sync(&mut self, locks: u8, out: &mut Vec<u8>) {
        self.page = Some(locks & LOCKS);
        self.reconcile(out);
    }

    /// A key from the controller, onto `out`: after the toggles that set the server's locks to
    /// the page's, for a press of any key but a lock's.
    pub fn key(&mut self, keysym: u32, down: bool, code: Option<u16>, out: &mut Vec<u8>) {
        let bit = lock_bit(keysym, code);
        if bit == 0 {
            if down {
                self.reconcile(out);
            }
        } else if down {
            // A repeat isn't a new toggle.
            if self.held & bit == 0 {
                self.held |= bit;
                self.flip(bit);
                self.page = self.page.map(|p| p ^ bit);
            }
        } else {
            self.held &= !bit;
        }
        if code.is_some() && self.qemu {
            self.qemu_events += 1;
        }
        out.extend_from_slice(&self.message(keysym, down, code));
    }

    /// Every key is released: the controller left, or input froze. Its lock states are forgotten
    /// until its next `Sync` (its page sends one when the desktop takes the keyboard again): no
    /// toggle sets the server to what a page that is gone wanted.
    pub fn released(&mut self) {
        self.held = 0;
        self.page = None;
        self.modifiers.clear();
        self.sent_as.clear();
    }

    /// A key on the wire: QEMU's Extended Key Event when the server confirmed it and the key has
    /// a scancode, else a KeyEvent, of the keysym [`Keyboard::under_shift`] gives.
    pub fn message(&mut self, keysym: u32, down: bool, code: Option<u16>) -> Vec<u8> {
        let code = code.filter(|_| self.qemu);
        let keysym = self.under_shift(keysym, down);
        match code {
            Some(code) => rfb::qemu_key_event(down, keysym, code).to_vec(),
            None => rfb::key_event(down, keysym).to_vec(),
        }
    }

    /// What a key is sent as (module doc, "Under Shift"), its release as its press was.
    fn under_shift(&mut self, keysym: u32, down: bool) -> u32 {
        if is_modifier(keysym) {
            self.modifiers.retain(|&m| m != keysym);
            if down {
                self.modifiers.push(keysym);
            }
            return keysym;
        }
        if let Some(i) = self.sent_as.iter().position(|&(own, _)| own == keysym) {
            return if down {
                self.sent_as[i].1
            } else {
                self.sent_as.swap_remove(i).1
            };
        }
        if !down || !self.modifiers.iter().any(|&m| is_shift(m)) {
            return keysym;
        }
        let sent = if keysym == TAB && self.libvncserver {
            ISO_LEFT_TAB
        } else if self.modifiers.iter().any(|&m| !is_shift(m)) {
            capital(keysym)
        } else {
            keysym
        };
        if sent != keysym {
            self.sent_as.push((keysym, sent));
        }
        sent
    }

    /// The server's bit flipped by a key sent to it.
    fn flip(&mut self, bit: u8) {
        if let Some(server) = self.server.as_mut() {
            *server ^= bit;
            self.flipped |= bit;
        }
    }

    /// Toggles each lock whose state differs between the page and the server, by its key.
    fn reconcile(&mut self, out: &mut Vec<u8>) {
        let (Some(page), Some(server)) = (self.page, self.server) else {
            return;
        };
        if self.held != 0 {
            return;
        }
        let differ = page ^ server;
        for bit in [4, 2, 1] {
            if differ & bit == 0 {
                continue;
            }
            let (keysym, code) = lock_key(bit);
            out.extend_from_slice(&self.message(keysym, true, Some(code)));
            out.extend_from_slice(&self.message(keysym, false, Some(code)));
            self.flip(bit);
            self.toggles += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(down: bool) -> Vec<u8> {
        rfb::key_event(down, 0xFFE5).to_vec()
    }

    /// Before the server's report nothing is toggled; after it, a Sync that differs toggles the
    /// lock once, and a key from the page goes after the toggle.
    #[test]
    fn a_sync_toggles_what_differs() {
        let mut k = Keyboard::default();
        let mut out = Vec::new();
        k.sync(4, &mut out);
        assert!(out.is_empty());
        k.leds(0);
        k.key(0x61, true, None, &mut out);
        assert_eq!(
            out,
            [caps(true), caps(false), rfb::key_event(true, 0x61).to_vec()].concat()
        );
        assert_eq!((k.server(), k.toggles), (Some(4), 1));
        // Agreed: nothing more.
        out.clear();
        k.key(0x61, false, None, &mut out);
        k.key(0x62, true, None, &mut out);
        assert_eq!(
            out,
            [rfb::key_event(false, 0x61), rfb::key_event(true, 0x62)].concat()
        );
        assert_eq!(k.toggles, 1);
    }

    /// The controller's own Caps Lock toggles both sides: no toggle of the session's after it,
    /// even when the server's report from before the press comes late. The next report is
    /// believed.
    #[test]
    fn a_lock_key_flips_both_and_a_late_report_is_ignored_once() {
        let mut k = Keyboard::default();
        let mut out = Vec::new();
        k.leds(0);
        k.sync(0, &mut out);
        k.key(0xFFE5, true, Some(0x3A), &mut out);
        k.key(0xFFE5, true, Some(0x3A), &mut out); // a repeat
        k.key(0xFFE5, false, Some(0x3A), &mut out);
        assert_eq!(k.server(), Some(4));
        // A report from before the press.
        k.leds(0);
        assert_eq!(k.server(), Some(4));
        out.clear();
        k.key(0x61, true, None, &mut out);
        assert_eq!(out, rfb::key_event(true, 0x61));
        // Someone else turns Caps Lock off on the server: the next key turns it back on.
        k.leds(0);
        assert_eq!(k.server(), Some(0));
        out.clear();
        k.key(0x62, true, None, &mut out);
        assert_eq!(
            out,
            [caps(true), caps(false), rfb::key_event(true, 0x62).to_vec()].concat()
        );
        assert_eq!(k.toggles, 1);
    }

    /// With QEMU's Extended Key Event confirmed, a key with a scancode goes as QEMU's message, a
    /// key without one as a KeyEvent, and the session's toggles by their scancodes. No toggle
    /// while a lock key is held.
    #[test]
    fn confirmed_keys_go_with_their_scancodes() {
        let mut k = Keyboard::default();
        let mut out = Vec::new();
        k.key(0x61, true, Some(0x1E), &mut out);
        assert_eq!(out, rfb::key_event(true, 0x61), "before the confirmation");
        k.confirmed();
        out.clear();
        k.key(0x61, false, Some(0x1E), &mut out);
        k.key(0xE9, true, None, &mut out);
        assert_eq!(
            out,
            [
                rfb::qemu_key_event(false, 0x61, 0x1E).to_vec(),
                rfb::key_event(true, 0xE9).to_vec()
            ]
            .concat()
        );
        // The server has Num and Scroll Lock on; the page presses Num Lock (off on both now), and
        // its Sync, which wants Caps Lock alone, comes while Num Lock is held: nothing is toggled
        // until it is released, then Caps and Scroll Lock are, by their scancodes.
        k.leds(2 | 1);
        out.clear();
        k.key(0xFF7F, true, Some(0x45), &mut out);
        assert_eq!(k.server(), Some(1));
        out.clear();
        k.sync(4, &mut out);
        assert!(out.is_empty());
        k.key(0xFF7F, false, Some(0x45), &mut out);
        out.clear();
        k.key(0x61, true, Some(0x1E), &mut out);
        let toggle = |code, keysym| {
            [
                rfb::qemu_key_event(true, keysym, code),
                rfb::qemu_key_event(false, keysym, code),
            ]
            .concat()
        };
        assert_eq!(
            out,
            [
                toggle(0x3A, 0xFFE5),
                toggle(0x46, 0xFF14),
                rfb::qemu_key_event(true, 0x61, 0x1E).to_vec()
            ]
            .concat()
        );
        assert_eq!(k.server(), Some(4));
    }

    /// After the controller leaves, its lock states toggle nothing until a `Sync` comes again.
    #[test]
    fn a_page_that_left_toggles_nothing() {
        let mut k = Keyboard::default();
        let mut out = Vec::new();
        k.leds(4);
        k.sync(4, &mut out);
        k.released();
        k.leds(0);
        k.key(0x61, true, None, &mut out);
        assert_eq!(out, rfb::key_event(true, 0x61));
        out.clear();
        k.sync(4, &mut out);
        assert_eq!(out, [caps(true), caps(false)].concat());
    }

    /// The keysyms sent for `keys`, each a keysym and whether it goes down.
    fn sent(k: &mut Keyboard, code: Option<u16>, keys: &[(u32, bool)]) -> Vec<u32> {
        let mut out = Vec::new();
        keys.iter()
            .map(|&(keysym, down)| {
                out.clear();
                k.key(keysym, down, code, &mut out);
                // A KeyEvent has its keysym at 4, and so has QEMU's.
                u32::from_be_bytes(out[4..8].try_into().unwrap())
            })
            .collect()
    }

    const SHIFTS: [u32; 2] = [0xFFE1, 0xFFE2];
    const CTRL: u32 = 0xFFE3;

    /// A shifted Tab is ISO_Left_Tab to a server on LibVNCServer alone, with either Shift; an
    /// ordinary Tab never is. Its repeats and its release are the press's, with Shift up already
    /// or pressed since.
    #[test]
    fn a_shifted_tab_is_what_the_server_takes() {
        for shift in SHIFTS {
            let press = [(shift, true), (TAB, true), (TAB, false), (shift, false)];
            let mut k = Keyboard::default();
            assert_eq!(sent(&mut k, None, &press), [shift, TAB, TAB, shift]);
            k.libvncserver();
            assert_eq!(
                sent(&mut k, None, &press),
                [shift, ISO_LEFT_TAB, ISO_LEFT_TAB, shift]
            );
            assert_eq!(sent(&mut k, None, &[(TAB, true), (TAB, false)]), [TAB, TAB]);
            // Shift goes up first; the next Tab is an ordinary one.
            let early = [
                (shift, true),
                (TAB, true),
                (shift, false),
                (TAB, true),
                (TAB, false),
                (TAB, true),
                (TAB, false),
            ];
            assert_eq!(
                sent(&mut k, None, &early),
                [
                    shift,
                    ISO_LEFT_TAB,
                    shift,
                    ISO_LEFT_TAB,
                    ISO_LEFT_TAB,
                    TAB,
                    TAB
                ]
            );
            // Pressed before Shift, a Tab stays one.
            let late = [(TAB, true), (shift, true), (TAB, false), (shift, false)];
            assert_eq!(sent(&mut k, None, &late), [TAB, shift, TAB, shift]);
        }
        // Its scancode beside it changes nothing.
        let mut k = Keyboard::default();
        k.libvncserver();
        k.confirmed();
        assert_eq!(
            sent(&mut k, Some(0x0F), &[(SHIFTS[0], true), (TAB, true)]),
            [SHIFTS[0], ISO_LEFT_TAB]
        );
        assert_eq!(
            sent(
                &mut k,
                Some(0x1F),
                &[
                    (CTRL, true),
                    (u32::from('s'), true),
                    (u32::from('s'), false)
                ]
            ),
            [CTRL, u32::from('S'), u32::from('S')]
        );
    }

    /// A shortcut's letter goes as its capital under Shift, on every server; text doesn't, nor a
    /// digit, whose shifted character is the server's layout's to say.
    #[test]
    fn a_shortcuts_letter_is_its_capital() {
        let a = |c: char| match u32::from(c) {
            c @ ..=0xFF => c,
            c => 0x0100_0000 + c,
        };
        for (own, with) in [
            ('s', 'S'),
            ('S', 'S'),
            ('é', 'É'),
            ('ж', 'Ж'),
            ('ÿ', 'Ÿ'),
            ('ß', 'ß'),
            ('1', '1'),
            ('-', '-'),
        ] {
            let mut k = Keyboard::default();
            let text = [(SHIFTS[0], true), (a(own), true), (a(own), false)];
            assert_eq!(
                sent(&mut k, None, &text),
                [SHIFTS[0], a(own), a(own)],
                "text: {own}"
            );
            // Shift is still down; the release comes with both modifiers up.
            for other in [CTRL, 0xFFE7, 0xFFEA, 0xFFEB] {
                let keys = [
                    (SHIFTS[0], true),
                    (other, true),
                    (a(own), true),
                    (other, false),
                    (SHIFTS[0], false),
                    (a(own), false),
                ];
                assert_eq!(
                    sent(&mut k, None, &keys),
                    [SHIFTS[0], other, a(with), other, SHIFTS[0], a(with)],
                    "{own}"
                );
            }
            assert_eq!(
                sent(
                    &mut k,
                    None,
                    &[(CTRL, true), (a(own), true), (a(own), false)]
                ),
                [CTRL, a(own), a(own)]
            );
        }
    }

    /// Everything let go of (`Pacer::release`): what was sent is released, and nothing of it is
    /// left for the next controller.
    #[test]
    fn what_was_sent_is_let_go_of() {
        let mut k = Keyboard::default();
        k.libvncserver();
        sent(&mut k, None, &[(SHIFTS[0], true), (TAB, true)]);
        assert_eq!(
            k.message(TAB, false, None),
            rfb::key_event(false, ISO_LEFT_TAB)
        );
        assert_eq!(
            k.message(SHIFTS[0], false, None),
            rfb::key_event(false, SHIFTS[0])
        );
        k.released();
        sent(&mut k, None, &[(SHIFTS[0], true), (TAB, true)]);
        k.released();
        assert_eq!(sent(&mut k, None, &[(TAB, true), (TAB, false)]), [TAB, TAB]);
    }

    #[test]
    fn lock_bits() {
        assert_eq!(lock_bit(0xFFE5, None), 4);
        assert_eq!(lock_bit(0xFFE5, Some(0x1E)), 0, "the scancode decides");
        assert_eq!(lock_bit(0x61, Some(0x45)), 2);
        assert_eq!(lock_bit(0xFF14, None), 1);
        assert_eq!(lock_bit(0x61, None), 0);
    }
}
