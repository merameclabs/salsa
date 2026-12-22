//! The VNC keyboard extensions: QEMU's Extended Key Event and LED state, in a person's session
//! (an agent types keysyms, and asks for neither).
//!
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

/// A session's keyboard: what the server confirmed, and both sides' lock states.
#[derive(Debug, Default)]
pub struct Keyboard {
    /// The server confirmed QEMU's Extended Key Event.
    qemu: bool,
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
    }

    /// A key on the wire: QEMU's Extended Key Event when the server confirmed it and the key has
    /// a scancode, else a KeyEvent.
    pub fn message(&self, keysym: u32, down: bool, code: Option<u16>) -> Vec<u8> {
        match code {
            Some(code) if self.qemu => rfb::qemu_key_event(down, keysym, code).to_vec(),
            _ => rfb::key_event(down, keysym).to_vec(),
        }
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

    #[test]
    fn lock_bits() {
        assert_eq!(lock_bit(0xFFE5, None), 4);
        assert_eq!(lock_bit(0xFFE5, Some(0x1E)), 0, "the scancode decides");
        assert_eq!(lock_bit(0x61, Some(0x45)), 2);
        assert_eq!(lock_bit(0xFF14, None), 1);
        assert_eq!(lock_bit(0x61, None), 0);
    }
}
