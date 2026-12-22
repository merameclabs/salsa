//! Input encoding at the gateway, on the engine thread, from the engine's live state.
//!
//! The browser sends `KeyboardEvent.key`, `.code`, modifiers and composed text, and mouse
//! events in device pixels. libghostty-vt's own key and mouse encoders, configured from the
//! engine with `set_options_from_terminal`, turn them into the bytes a program expects: cursor
//! and keypad modes, the alt prefix, modifyOtherKeys, backarrow, kitty keyboard flags, and the
//! mouse tracking mode and format are all exact. Pastes are sanitized first.

use libghostty_vt::key::{self, Action, Key, Mods};
use libghostty_vt::{focus, mouse};
use salsa_proto::terminal::{MouseAction, MouseButton};

use crate::Terminal;
/// Whether a key went down, auto-repeated, or went up (`Key.action`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyAction {
    #[default]
    Press,
    Repeat,
    Release,
}

/// A key event as the browser reports it (the terminal channel's `Key` message).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyEvent {
    /// `KeyboardEvent.key`, such as `a`, `A`, `Enter` or `ArrowUp`.
    pub key: String,
    /// `KeyboardEvent.code`, such as `KeyA`, `Enter` or `ArrowUp`.
    pub code: String,
    /// Shift 1, alt 2, ctrl 4, meta 8.
    pub mods: u8,
    /// Composed text (IME), if any.
    pub text: Option<String>,
    pub action: KeyAction,
}

impl KeyEvent {
    pub const SHIFT: u8 = 1;
    pub const ALT: u8 = 2;
    pub const CTRL: u8 = 4;
    pub const META: u8 = 8;

    /// A key press with the given `key`, `code` and modifiers.
    #[must_use]
    pub fn press(key: &str, code: &str, mods: u8) -> KeyEvent {
        KeyEvent {
            key: key.into(),
            code: code.into(),
            mods,
            text: None,
            action: KeyAction::Press,
        }
    }

    /// The press a US keyboard makes for `ch`, for tools that type text (`bench`, `probe`).
    #[must_use]
    pub fn for_char(ch: char) -> KeyEvent {
        match ch {
            '\r' | '\n' => KeyEvent::press("Enter", "Enter", 0),
            '\t' => KeyEvent::press("Tab", "Tab", 0),
            '\x1b' => KeyEvent::press("Escape", "Escape", 0),
            '\x7f' => KeyEvent::press("Backspace", "Backspace", 0),
            c if (c as u32) < 0x20 => {
                let letter = char::from(b'a' + (c as u8) - 1);
                KeyEvent::press(
                    &letter.to_string(),
                    &format!("Key{}", letter.to_ascii_uppercase()),
                    Self::CTRL,
                )
            }
            c => {
                let (code, shifted) = us_code_for(c);
                KeyEvent::press(&c.to_string(), code, if shifted { Self::SHIFT } else { 0 })
            }
        }
    }
}

/// A mouse event from the browser (the terminal channel's `Mouse` message).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseEvent {
    pub action: MouseAction,
    pub button: MouseButton,
    /// Shift 1, alt 2, ctrl 4, meta 8.
    pub mods: u8,
    /// Device pixels from the text area's top-left.
    pub x: u32,
    pub y: u32,
}

/// libghostty-vt's button: wheel notches are buttons 4–7, back and forward 8 and 9.
fn engine_button(button: MouseButton) -> Option<mouse::Button> {
    Some(match button {
        MouseButton::None => return None,
        MouseButton::Left => mouse::Button::Left,
        MouseButton::Middle => mouse::Button::Middle,
        MouseButton::Right => mouse::Button::Right,
        MouseButton::WheelUp => mouse::Button::Four,
        MouseButton::WheelDown => mouse::Button::Five,
        MouseButton::WheelLeft => mouse::Button::Six,
        MouseButton::WheelRight => mouse::Button::Seven,
        MouseButton::Back => mouse::Button::Eight,
        MouseButton::Forward => mouse::Button::Nine,
    })
}

/// A button that stays down between its press and release (not a wheel notch).
fn holds(button: MouseButton) -> bool {
    matches!(
        button,
        MouseButton::Left
            | MouseButton::Middle
            | MouseButton::Right
            | MouseButton::Back
            | MouseButton::Forward
    )
}

/// The button's bit in `Encoders::buttons`.
fn button_bit(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 4,
        MouseButton::Back => 8,
        MouseButton::Forward => 16,
        _ => 0,
    }
}

/// The encoders, which keep state between events (the mouse's last cell).
pub(crate) struct Encoders {
    key: key::Encoder<'static>,
    mouse: mouse::Encoder<'static>,
    /// Asks whether the program tracks the mouse at all (see [`Terminal::mouse_tracking`]).
    probe: mouse::Encoder<'static>,
    /// The mouse buttons the session's events have pressed and not released.
    buttons: u8,
}

impl Encoders {
    pub(crate) fn new() -> libghostty_vt::error::Result<Encoders> {
        Ok(Encoders {
            key: key::Encoder::new()?,
            mouse: mouse::Encoder::new()?,
            probe: mouse::Encoder::new()?,
            buttons: 0,
        })
    }
}

/// The bits of `KeyEvent.mods` as libghostty-vt's modifiers.
fn engine_mods(bits: u8) -> Mods {
    let mut mods = Mods::empty();
    for (bit, m) in [
        (KeyEvent::SHIFT, Mods::SHIFT),
        (KeyEvent::ALT, Mods::ALT),
        (KeyEvent::CTRL, Mods::CTRL),
        (KeyEvent::META, Mods::SUPER),
    ] {
        if bits & bit != 0 {
            mods |= m;
        }
    }
    mods
}

impl Terminal {
    /// Encodes a key for the PTY from the engine's current state. A release produces bytes
    /// only when the kitty flags ask for event types.
    pub fn encode_key(&mut self, event: &KeyEvent) -> Vec<u8> {
        let action = match event.action {
            KeyAction::Press => Action::Press,
            KeyAction::Repeat => Action::Repeat,
            KeyAction::Release => Action::Release,
        };
        let Ok(mut ev) = key::Event::new() else {
            return Vec::new();
        };
        let key = key_for_code(&event.code);
        let mods = engine_mods(event.mods);
        let text = event
            .text
            .clone()
            .filter(|t| !t.is_empty())
            .or_else(|| printable(&event.key));
        ev.set_action(action).set_key(key).set_mods(mods);
        if let Some(cp) = unshifted_codepoint(&event.code) {
            ev.set_unshifted_codepoint(cp);
        }
        // Shift is consumed when it produced the text (`A` from shift+a).
        if mods.contains(Mods::SHIFT) && text.is_some() {
            ev.set_consumed_mods(Mods::SHIFT);
        }
        ev.set_utf8(text.clone());
        let encoder = &mut self.encoders.key;
        encoder.set_options_from_terminal(&self.engine);
        let mut out = Vec::new();
        if encoder.encode_to_vec(&ev, &mut out).is_err() {
            out.clear();
        }
        if out.is_empty()
            && action != Action::Release
            && key == Key::Unidentified
            && mods.intersection(Mods::CTRL | Mods::SUPER).is_empty()
        {
            // A key the encoder doesn't know (an IME commit, a dead key's result): send its text.
            if let Some(text) = text {
                if mods.contains(Mods::ALT) {
                    out.push(0x1b);
                }
                out.extend_from_slice(text.as_bytes());
            }
        }
        out
    }

    /// Encodes a mouse event for the PTY, as the program's mouse modes ask; nothing if it
    /// didn't ask for this event. The position is clamped to the screen.
    pub fn encode_mouse(&mut self, event: &MouseEvent) -> Vec<u8> {
        let (cols, rows) = (u32::from(self.cols()), u32::from(self.rows()));
        let [cw, ch] = self.appearance().cell_px.map(u32::from);
        let (width, height) = (cols * cw, rows * ch);
        let held = holds(event.button);
        // A press holds its button from now; a release still counts it as held.
        if event.action == MouseAction::Press && held {
            self.encoders.buttons |= button_bit(event.button);
        }
        let pressed = self.encoders.buttons != 0;
        if event.action == MouseAction::Release {
            self.encoders.buttons &= !button_bit(event.button);
        }
        let Ok(mut ev) = mouse::Event::new() else {
            return Vec::new();
        };
        ev.set_action(match event.action {
            MouseAction::Press => mouse::Action::Press,
            MouseAction::Release => mouse::Action::Release,
            MouseAction::Motion => mouse::Action::Motion,
        })
        .set_button(engine_button(event.button))
        .set_mods(engine_mods(event.mods))
        .set_position(mouse::Position {
            x: event.x.min(width.saturating_sub(1)) as f32,
            y: event.y.min(height.saturating_sub(1)) as f32,
        });
        let encoder = &mut self.encoders.mouse;
        encoder
            .set_options_from_terminal(&self.engine)
            .set_size(mouse::EncoderSize {
                screen_width: width,
                screen_height: height,
                cell_width: cw,
                cell_height: ch,
                padding_top: 0,
                padding_bottom: 0,
                padding_right: 0,
                padding_left: 0,
            })
            .set_any_button_pressed(pressed)
            .set_track_last_cell(true);
        let mut out = Vec::new();
        if encoder.encode_to_vec(&ev, &mut out).is_err() {
            out.clear();
        }
        out
    }

    /// Whether the program tracks the mouse. libghostty-vt's tracking mode is "last change
    /// wins" (setting 1000 and 1002, then resetting 1002, leaves none) and has no getter, and
    /// `is_mouse_tracking` reads the mode bits instead. So ask its own encoder, configured from
    /// the engine, whether a press would be reported: every tracking mode reports presses.
    pub(crate) fn mouse_tracking(&mut self) -> bool {
        let Ok(mut ev) = mouse::Event::new() else {
            return false;
        };
        ev.set_action(mouse::Action::Press)
            .set_button(Some(mouse::Button::Left))
            .set_position(mouse::Position { x: 0.0, y: 0.0 });
        let mut out = Vec::new();
        self.encoders
            .probe
            .set_options_from_terminal(&self.engine)
            .set_size(mouse::EncoderSize {
                screen_width: 1,
                screen_height: 1,
                cell_width: 1,
                cell_height: 1,
                padding_top: 0,
                padding_bottom: 0,
                padding_right: 0,
                padding_left: 0,
            });
        self.encoders.probe.encode_to_vec(&ev, &mut out).is_ok() && !out.is_empty()
    }

    /// Encodes a focus change for the PTY: only while the program set mode 1004.
    #[must_use]
    pub fn encode_focus(&self, focused: bool) -> Vec<u8> {
        if !self.mode(libghostty_vt::terminal::Mode::FOCUS_EVENT) {
            return Vec::new();
        }
        let event = if focused {
            focus::Event::Gained
        } else {
            focus::Event::Lost
        };
        let mut buf = [0u8; 8];
        match event.encode(&mut buf) {
            Ok(n) => buf[..n].to_vec(),
            Err(_) => Vec::new(),
        }
    }

    /// Encodes a paste for the PTY: sanitized ([`sanitize_paste`]), then bracketed if the
    /// program set mode 2004, or else with each LF turned into CR.
    #[must_use]
    pub fn encode_paste(&self, text: &str) -> Vec<u8> {
        let bracketed = self.mode(libghostty_vt::terminal::Mode::BRACKETED_PASTE);
        let clean = sanitize_paste(text);
        let mut data = clean.as_bytes().to_vec();
        let mut out = vec![0u8; data.len() + 16];
        match libghostty_vt::paste::encode(&mut data, bracketed, &mut out) {
            Ok(n) => {
                out.truncate(n);
                out
            }
            Err(libghostty_vt::Error::OutOfSpace { required }) => {
                let mut data = clean.as_bytes().to_vec();
                out.resize(required, 0);
                let n = libghostty_vt::paste::encode(&mut data, bracketed, &mut out).unwrap_or(0);
                out.truncate(n);
                out
            }
            Err(_) => Vec::new(),
        }
    }
}

/// Sanitizes pasted text (and agents' typed text), in this order: every CRLF
/// becomes LF; every `ESC [ 200 ~` and `ESC [ 201 ~` is removed; every C0 control other than
/// HT, LF and CR is removed, and so are DEL and C1 (U+0080–U+009F).
#[must_use]
pub fn sanitize_paste(text: &str) -> String {
    let text = text
        .replace("\r\n", "\n")
        .replace("\x1b[200~", "")
        .replace("\x1b[201~", "");
    text.chars()
        .filter(|&c| match c {
            '\t' | '\n' | '\r' => true,
            '\0'..='\x1f' | '\x7f'..='\u{9f}' => false,
            _ => true,
        })
        .collect()
}

/// `key` as text, if it is a single printable character (not a named key such as `Enter`).
fn printable(key: &str) -> Option<String> {
    let mut chars = key.chars();
    let c = chars.next()?;
    (chars.next().is_none() && !c.is_control()).then(|| key.to_owned())
}

/// The US-layout character of a `KeyboardEvent.code`, unshifted.
fn unshifted_codepoint(code: &str) -> Option<char> {
    if let Some(l) = code.strip_prefix("Key") {
        let c = l.chars().next()?;
        return (l.len() == 1 && c.is_ascii_uppercase()).then(|| c.to_ascii_lowercase());
    }
    if let Some(d) = code.strip_prefix("Digit") {
        return d.chars().next().filter(char::is_ascii_digit);
    }
    PUNCTUATION
        .iter()
        .find(|(c, ..)| *c == code)
        .map(|(_, plain, _)| *plain)
}

/// The `code` that types `c` on a US keyboard, and whether it needs shift.
fn us_code_for(c: char) -> (&'static str, bool) {
    const LETTERS: [&str; 26] = [
        "KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF", "KeyG", "KeyH", "KeyI", "KeyJ", "KeyK",
        "KeyL", "KeyM", "KeyN", "KeyO", "KeyP", "KeyQ", "KeyR", "KeyS", "KeyT", "KeyU", "KeyV",
        "KeyW", "KeyX", "KeyY", "KeyZ",
    ];
    const DIGITS: [&str; 10] = [
        "Digit0", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8",
        "Digit9",
    ];
    const SHIFTED_DIGITS: &str = ")!@#$%^&*(";
    match c {
        'a'..='z' => (LETTERS[(c as u8 - b'a') as usize], false),
        'A'..='Z' => (LETTERS[(c as u8 - b'A') as usize], true),
        '0'..='9' => (DIGITS[(c as u8 - b'0') as usize], false),
        ' ' => ("Space", false),
        _ => {
            if let Some(i) = SHIFTED_DIGITS.find(c) {
                return (DIGITS[i], true);
            }
            for (code, plain, shifted) in PUNCTUATION {
                if c == *plain {
                    return (code, false);
                }
                if c == *shifted {
                    return (code, true);
                }
            }
            ("", false)
        }
    }
}

const PUNCTUATION: &[(&str, char, char)] = &[
    ("Backquote", '`', '~'),
    ("Minus", '-', '_'),
    ("Equal", '=', '+'),
    ("BracketLeft", '[', '{'),
    ("BracketRight", ']', '}'),
    ("Backslash", '\\', '|'),
    ("Semicolon", ';', ':'),
    ("Quote", '\'', '"'),
    ("Comma", ',', '<'),
    ("Period", '.', '>'),
    ("Slash", '/', '?'),
    ("Space", ' ', ' '),
];

/// libghostty-vt's key for a `KeyboardEvent.code` (the W3C names, which its enum mirrors).
fn key_for_code(code: &str) -> Key {
    if let Some(l) = code.strip_prefix("Key")
        && l.len() == 1
        && let Some(c) = l.chars().next().filter(char::is_ascii_uppercase)
    {
        return Key::try_from(Key::A as u32 + u32::from(c as u8 - b'A'))
            .unwrap_or(Key::Unidentified);
    }
    if let Some(d) = code.strip_prefix("Digit")
        && d.len() == 1
        && let Some(c) = d.chars().next().filter(char::is_ascii_digit)
    {
        return Key::try_from(Key::Digit0 as u32 + u32::from(c as u8 - b'0'))
            .unwrap_or(Key::Unidentified);
    }
    if let Some(n) = code.strip_prefix('F').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&n)
    {
        return Key::try_from(Key::F1 as u32 + n - 1).unwrap_or(Key::Unidentified);
    }
    if let Some(d) = code.strip_prefix("Numpad")
        && d.len() == 1
        && let Some(c) = d.chars().next().filter(char::is_ascii_digit)
    {
        return Key::try_from(Key::Numpad0 as u32 + u32::from(c as u8 - b'0'))
            .unwrap_or(Key::Unidentified);
    }
    match code {
        "Backquote" => Key::Backquote,
        "Backslash" => Key::Backslash,
        "BracketLeft" => Key::BracketLeft,
        "BracketRight" => Key::BracketRight,
        "Comma" => Key::Comma,
        "Equal" => Key::Equal,
        "IntlBackslash" => Key::IntlBackslash,
        "Minus" => Key::Minus,
        "Period" => Key::Period,
        "Quote" => Key::Quote,
        "Semicolon" => Key::Semicolon,
        "Slash" => Key::Slash,
        "Backspace" => Key::Backspace,
        "Enter" => Key::Enter,
        "Space" => Key::Space,
        "Tab" => Key::Tab,
        "Delete" => Key::Delete,
        "End" => Key::End,
        "Home" => Key::Home,
        "Insert" => Key::Insert,
        "PageDown" => Key::PageDown,
        "PageUp" => Key::PageUp,
        "ArrowDown" => Key::ArrowDown,
        "ArrowLeft" => Key::ArrowLeft,
        "ArrowRight" => Key::ArrowRight,
        "ArrowUp" => Key::ArrowUp,
        "Escape" => Key::Escape,
        "NumpadAdd" => Key::NumpadAdd,
        "NumpadDecimal" => Key::NumpadDecimal,
        "NumpadDivide" => Key::NumpadDivide,
        "NumpadEnter" => Key::NumpadEnter,
        "NumpadEqual" => Key::NumpadEqual,
        "NumpadMultiply" => Key::NumpadMultiply,
        "NumpadSubtract" => Key::NumpadSubtract,
        "ShiftLeft" => Key::ShiftLeft,
        "ShiftRight" => Key::ShiftRight,
        "ControlLeft" => Key::ControlLeft,
        "ControlRight" => Key::ControlRight,
        "AltLeft" => Key::AltLeft,
        "AltRight" => Key::AltRight,
        "MetaLeft" => Key::MetaLeft,
        "MetaRight" => Key::MetaRight,
        "CapsLock" => Key::CapsLock,
        _ => Key::Unidentified,
    }
}
