//! The controller's keys for an RDP session: *translated* mode, where the
//! page sends what a key types (an X keysym) and the adapter finds its key in the server's
//! layout, or sends it as a Unicode event; and the hold that keeps keys behind a clipboard
//! advertisement.
//!
//! - **The layout** is the one fixed at connect: the session's (`OpenRdp.keyboard`), or US
//!   (0x0409) without one.
//! - **A named key** (Return, an arrow, a modifier) is its scancode.
//! - **A character the layout has** is its key's scancode when Control or Alt is down at the
//!   server (a shortcut names a key), or when the layout's Shift state for it is the server's;
//!   otherwise it is a Unicode event, and so is a character the layout lacks.
//! - **A character by its Unicode keysym** (U+0061 as 0x01000061, which X pairs with the plain
//!   0x61) asks for the character, whatever key types it: a Unicode event, where the server takes
//!   them and neither Control nor Alt is down. An agent's text comes so on Windows, whose sessions
//!   keep the layout their account signed in with.
//! - **An agent's character** by its plain keysym is the key that types it, whatever is down: its
//!   `key` names keys (`j`, `shift+7`), and its text comes by Unicode keysyms or with the Shift
//!   each character needs.
//! - **A Unicode event** is a press and a release for each UTF-16 code unit; the keysym's own
//!   release then sends nothing. A server whose input capabilities lack `INPUT_FLAG_UNICODE`
//!   gets none: the keysym then counts as dropped.
//! - **What is down at the server** is what [`Input`] holds, whichever message pressed it:
//!   translation presses and releases no modifier of its own.
//! - **Physical mode** (`Scancode`) passes through, and counts.
//! - **A session whose layout isn't US**: the US table would mistype every
//!   character, so a printable keysym goes as a Unicode event, and named keys go by the table
//!   above. While Control, Alt or the Windows key is down it is the key that types it on that
//!   layout: a shortcut means its letter (Ctrl+Z is the key right of T on a German keyboard), and
//!   Windows makes no shortcut of a Unicode event.
//! - **The lock states** (`Sync`) go as a `TS_SYNC_EVENT`, in order with the keys.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use ironrdp_pdu::input::fast_path::{FastPathInputEvent, KeyboardFlags, SynchronizeFlags};
use salsa_ipc::{PointerInput, RichClip};

use super::input::Input;

/// The modifiers' scancodes, left and right.
pub const SHIFT: [u16; 2] = [0x2A, 0x36];
pub const CONTROL: [u16; 2] = [0x1D, 0xE01D];
pub const ALT: [u16; 2] = [0x38, 0xE038];
const INSERT: u16 = 0xE052;
pub const META: [u16; 2] = [0xE05B, 0xE05C];

/// The dev stats' `keys`: presses sent as scancodes, from either message; Unicode
/// press events sent, one per UTF-16 unit; and presses of keysyms that have no key and no
/// character. A release counts nowhere. And the `Sync`s sent to the server.
#[derive(Debug, Default)]
pub struct KeyCounts {
    pub scancodes: AtomicU64,
    pub unicode: AtomicU64,
    pub dropped: AtomicU64,
    pub syncs: AtomicU64,
}

impl KeyCounts {
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "scancodes": self.scancodes.load(Ordering::Relaxed),
            "unicode": self.unicode.load(Ordering::Relaxed),
            "dropped": self.dropped.load(Ordering::Relaxed),
            "syncs": self.syncs.load(Ordering::Relaxed),
        })
    }
}

/// The scancode of a named key's keysym. `None` for Pause, ISO_Level3_Shift
/// and anything else it doesn't list.
pub fn named(keysym: u32) -> Option<u16> {
    Some(match keysym {
        0xFF08 => 0x0E,   // BackSpace
        0xFF09 => 0x0F,   // Tab
        0xFF0D => 0x1C,   // Return
        0xFF1B => 0x01,   // Escape
        0xFF50 => 0xE047, // Home
        0xFF51 => 0xE04B, // Left
        0xFF52 => 0xE048, // Up
        0xFF53 => 0xE04D, // Right
        0xFF54 => 0xE050, // Down
        0xFF55 => 0xE049, // Prior
        0xFF56 => 0xE051, // Next
        0xFF57 => 0xE04F, // End
        0xFF63 => INSERT,
        0xFFFF => 0xE053, // Delete
        0xFF67 => 0xE05D, // Menu
        0xFF61 => 0xE037, // Print
        0xFF14 => 0x46,   // Scroll_Lock
        0xFF7F => 0x45,   // Num_Lock
        0xFFE5 => 0x3A,   // Caps_Lock
        // F1–F10, then F11 and F12.
        0xFFBE..=0xFFC7 => 0x3B + (keysym - 0xFFBE) as u16,
        0xFFC8 => 0x57,
        0xFFC9 => 0x58,
        0xFFE1 => SHIFT[0],
        0xFFE2 => SHIFT[1],
        0xFFE3 => CONTROL[0],
        0xFFE4 => CONTROL[1],
        0xFFE9 => ALT[0],
        0xFFEA => ALT[1],
        0xFFEB => META[0],
        0xFFEC => META[1],
        _ => return None,
    })
}

// The US layout's table and the keysyms' characters are shared with the edge's typing for
// agents.
use salsa_ipc::layout::KeyboardLayout;
pub use salsa_ipc::layout::{character, us_key};

/// The Unicode events that type `c`: for each UTF-16 code unit, a press and then a release.
pub fn unicode_events(c: char) -> Vec<FastPathInputEvent> {
    let mut units = [0u16; 2];
    c.encode_utf16(&mut units)
        .iter()
        .flat_map(|&unit| {
            [
                FastPathInputEvent::UnicodeKeyboardEvent(KeyboardFlags::empty(), unit),
                FastPathInputEvent::UnicodeKeyboardEvent(KeyboardFlags::RELEASE, unit),
            ]
        })
        .collect()
}

/// A key from the controller, as either message carries it, or its lock states, which go in
/// order with its keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// Translated mode: an X keysym.
    KeySym { keysym: u32, down: bool },
    /// Physical mode: a set-1 scancode.
    Scancode { code: u16, down: bool },
    /// The lock states: `Sync.locks`, a `TS_SYNC_EVENT`'s flags.
    Sync { locks: u8 },
}

/// What waits behind a clipboard advertisement: a key, or the controller's next text, which is
/// advertised only once the keys before it have gone (a paste's keystroke follows
/// its own text, never a later one).
#[derive(Debug)]
enum Waiting {
    Key(Key),
    Text(RichClip),
}

/// The controller's pointer and keys, as the events the server gets.
#[derive(Debug)]
pub struct Controls {
    /// What is held at the server, and where the pointer is.
    pub input: Input,
    /// Each keysym that is down, oldest first, with the scancode its press sent: none for one
    /// that went as a Unicode event, or nowhere.
    down: Vec<(u32, Option<u16>)>,
    /// Keys, and texts behind them, waiting for a clipboard advertisement's answer, in order.
    waiting: VecDeque<Waiting>,
    /// Keys wait until this: the answer, or the deadline.
    hold_until: Option<Instant>,
    /// A paste's keystroke that comes before this is dropped: what it pastes isn't there.
    no_paste: Option<Instant>,
    /// The key of the one that was, until its release.
    unpasted: Option<Key>,
    /// The server takes Unicode keyboard events: its input capabilities' `INPUT_FLAG_UNICODE`.
    unicode: bool,
    /// The layout the session connected with. Only with US does a character go by the US table.
    layout: KeyboardLayout,
    /// An agent's session: a character is the key it names ([`Self::scancode_for`]).
    agent: bool,
    pub counts: std::sync::Arc<KeyCounts>,
}

impl Controls {
    /// Controls for a server that takes Unicode keyboard events, or (`unicode` false) doesn't.
    pub fn new(input: Input, unicode: bool, counts: std::sync::Arc<KeyCounts>) -> Self {
        Self {
            input,
            down: Vec::new(),
            waiting: VecDeque::new(),
            hold_until: None,
            no_paste: None,
            unpasted: None,
            unicode,
            layout: KeyboardLayout::Us,
            agent: false,
            counts,
        }
    }

    /// Controls for a session that connected with `keyboard`: `None` is US.
    pub fn with_layout(mut self, keyboard: Option<KeyboardLayout>) -> Self {
        self.layout = keyboard.unwrap_or(KeyboardLayout::Us);
        self
    }

    /// Controls for an agent's session, or a person's.
    pub fn for_agent(mut self, agent: bool) -> Self {
        self.agent = agent;
        self
    }

    /// The server's input capabilities changed (a reactivation).
    pub fn set_unicode(&mut self, unicode: bool) {
        self.unicode = unicode;
    }

    /// The pointer never waits.
    pub fn pointer(&mut self, p: PointerInput) -> Vec<FastPathInputEvent> {
        self.input.pointer(p)
    }

    /// Whether what comes now has to wait: a hold is on, or something still waits before it.
    fn behind(&self) -> bool {
        self.hold_until.is_some() || !self.waiting.is_empty()
    }

    /// One key: its events, or none while keys are held behind a clipboard advertisement.
    pub fn key(&mut self, key: Key) -> Vec<FastPathInputEvent> {
        if self.behind() {
            self.waiting.push_back(Waiting::Key(key));
            return Vec::new();
        }
        self.send(key)
    }

    /// The controller's text: given back to be advertised now, or `None` while keys wait, behind
    /// which it waits in turn (for [`Self::take_text`]). So a second paste's format list never
    /// overtakes the first paste's keystroke, and the hold isn't stretched past its deadline.
    pub fn text(&mut self, text: RichClip) -> Option<RichClip> {
        if self.behind() {
            self.waiting.push_back(Waiting::Text(text));
            return None;
        }
        Some(text)
    }

    /// Keys wait from now until [`Self::resume`], which the caller calls at the server's answer
    /// or at `until`, whichever comes first. A hold already on keeps its own deadline.
    pub fn hold(&mut self, until: Instant) {
        self.hold_until.get_or_insert(until);
    }

    /// What the controller pasted isn't on the server's clipboard, and won't be for now: the
    /// keystroke that comes with it, by `until`, is dropped. It would paste what is there.
    pub fn drop_paste(&mut self, until: Instant) {
        self.no_paste = Some(until);
    }

    /// Whether `key` is that keystroke, or its repeat or release: the first key with Ctrl, in any
    /// layout, or Shift+Insert.
    fn unpasted(&mut self, key: Key) -> bool {
        let (pressed, down) = match key {
            Key::KeySym { keysym, down } => (Key::KeySym { keysym, down: true }, down),
            Key::Scancode { code, down } => (Key::Scancode { code, down: true }, down),
            Key::Sync { .. } => return false,
        };
        if self.unpasted == Some(pressed) {
            self.unpasted.take_if(|_| !down);
            return true;
        }
        let Some(until) = self.no_paste.filter(|_| down) else {
            return false;
        };
        let code = match key {
            Key::KeySym { keysym, .. } => named(keysym),
            Key::Scancode { code, .. } => Some(code),
            Key::Sync { .. } => None,
        };
        let held = |codes: [u16; 2]| codes.iter().any(|c| self.input.holds(*c));
        let modifier = code.is_some_and(|c| [CONTROL, SHIFT, ALT].iter().any(|m| m.contains(&c)));
        let pastes = held(CONTROL) && !modifier || held(SHIFT) && code == Some(INSERT);
        if Instant::now() >= until {
            self.no_paste = None;
            return false;
        }
        if pastes {
            self.no_paste = None;
            self.unpasted = Some(pressed);
        }
        pastes
    }

    /// When the hold ends by itself, if keys are held.
    pub fn hold_deadline(&self) -> Option<Instant> {
        self.hold_until
    }

    /// The hold is over: the keys that waited, in order, up to a text that waited behind them.
    /// That text is then first in line, for [`Self::take_text`], and what came after it still
    /// waits.
    pub fn resume(&mut self) -> Vec<FastPathInputEvent> {
        self.hold_until = None;
        let mut events = Vec::new();
        while let Some(Waiting::Key(key)) = self.waiting.front() {
            let key = *key;
            self.waiting.pop_front();
            events.extend(self.send(key));
        }
        events
    }

    /// The text first in line once [`Self::resume`] has sent the keys before it: the caller
    /// advertises it, holds the keys after it, and resumes again if no hold began.
    pub fn take_text(&mut self) -> Option<RichClip> {
        if self.hold_until.is_some() {
            return None;
        }
        match self.waiting.pop_front()? {
            Waiting::Text(text) => Some(text),
            key @ Waiting::Key(_) => {
                self.waiting.push_front(key);
                None
            }
        }
    }

    /// Releases every held key, newest first, then every held button, and forgets them and the
    /// keys that waited: at the controller's detach, a freeze and the session's end. A hold in
    /// progress ends with it.
    pub fn release(&mut self) -> Vec<FastPathInputEvent> {
        self.waiting.clear();
        self.hold_until = None;
        self.no_paste = None;
        self.unpasted = None;
        self.down.clear();
        self.input.release()
    }

    fn send(&mut self, key: Key) -> Vec<FastPathInputEvent> {
        if self.unpasted(key) {
            return Vec::new();
        }
        match key {
            Key::Scancode { code, down } => {
                if down {
                    self.counts.scancodes.fetch_add(1, Ordering::Relaxed);
                }
                vec![self.input.scancode(code, down)]
            }
            Key::Sync { locks } => {
                self.counts.syncs.fetch_add(1, Ordering::Relaxed);
                vec![FastPathInputEvent::SyncEvent(
                    SynchronizeFlags::from_bits_truncate(locks),
                )]
            }
            Key::KeySym { keysym, down: true } => self.press(keysym),
            Key::KeySym {
                keysym,
                down: false,
            } => self.lift(keysym),
        }
    }

    /// A keysym's press. One that is already down sends its press again.
    fn press(&mut self, keysym: u32) -> Vec<FastPathInputEvent> {
        let repeated = self
            .down
            .iter()
            .find(|(k, _)| *k == keysym)
            .map(|(_, s)| *s);
        let scancode = match repeated {
            Some(Some(code)) => Some(code),
            _ => self.scancode_for(keysym),
        };
        if repeated.is_none() {
            self.down.push((keysym, scancode));
        }
        if let Some(code) = scancode {
            self.counts.scancodes.fetch_add(1, Ordering::Relaxed);
            return vec![self.input.scancode(code, true)];
        }
        match character(keysym).filter(|_| self.unicode) {
            Some(c) => {
                self.counts
                    .unicode
                    .fetch_add(c.len_utf16() as u64, Ordering::Relaxed);
                unicode_events(c)
            }
            None => {
                self.counts.dropped.fetch_add(1, Ordering::Relaxed);
                Vec::new()
            }
        }
    }

    /// A keysym's release: the release of the scancode its press sent, if it sent one. Every
    /// keysym that pressed that key is then up: a page releases a key once, by the keysym of its
    /// first press, though a repeat under Shift pressed it as another.
    fn lift(&mut self, keysym: u32) -> Vec<FastPathInputEvent> {
        let Some(at) = self.down.iter().position(|(k, _)| *k == keysym) else {
            return Vec::new();
        };
        match self.down.remove(at).1 {
            Some(code) => {
                self.down.retain(|(_, s)| *s != Some(code));
                vec![self.input.scancode(code, false)]
            }
            None => Vec::new(),
        }
    }

    /// The scancode a keysym's press goes as, by what is down at the server; `None` for one that
    /// goes as a Unicode event, or nowhere. In a session whose layout isn't US, a character has
    /// one only in a shortcut.
    fn scancode_for(&self, keysym: u32) -> Option<u16> {
        if let Some(code) = named(keysym) {
            return Some(code);
        }
        let held = |codes: [u16; 2]| codes.iter().any(|c| self.input.holds(*c));
        let chord = held(CONTROL) || held(ALT);
        if self.agent
            && keysym < 0x0100_0000
            && let Some(code) = self.layout.plain_key(character(keysym)?)
        {
            return Some(code);
        }
        if self.layout != KeyboardLayout::Us {
            return if chord || held(META) {
                self.layout.shortcut_key(character(keysym)?)
            } else {
                None
            };
        }
        let (code, shift) = us_key(character(keysym)?)?;
        if keysym >= 0x0100_0000 && self.unicode && !chord {
            return None;
        }
        (chord || shift == held(SHIFT)).then_some(code)
    }
}
