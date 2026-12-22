//! Terminal-channel (channel 3) messages. The server runs the authoritative terminal and sends
//! each viewer `Diff`s in a restricted VT subset; clients send `Key`, `Paste`, `Resize` and
//! `Ack`. The raw byte stream's `Input` and `Output` are retired but still decode. The channel
//! also has the client's `Appearance`, `Mouse` and `Focus`, and the server's `Modes`, `Notice`
//! and `Clipboard`.

use crate::DecodeError;
use crate::message::{self, Fields, MessageWriter, put, read_message, required};

/// Terminal message type numbers.
pub mod msg_type {
    /// Retired: the server answers it with `Error{code: "unsupported"}`.
    pub const INPUT: u64 = 1;
    pub const RESIZE: u64 = 2;
    /// Retired: the server never sends it.
    pub const OUTPUT: u64 = 3;
    pub const DIFF: u64 = 4;
    pub const ACK: u64 = 5;
    pub const KEY: u64 = 6;
    pub const PASTE: u64 = 7;
    pub const APPEARANCE: u64 = 8;
    pub const MOUSE: u64 = 9;
    pub const FOCUS: u64 = 10;
    pub const MODES: u64 = 11;
    pub const NOTICE: u64 = 12;
    pub const CLIPBOARD: u64 = 13;
}

/// The most bytes one `Input` carries.
pub const MAX_INPUT: usize = 64 * 1024;

/// The longest `Paste.text`, in bytes.
pub const MAX_PASTE: usize = 1024 * 1024;

/// The longest `Clipboard.text`, in bytes.
pub const MAX_CLIPBOARD: usize = 1024 * 1024;

/// The longest `Notice.kind` and `Notice.detail`, in bytes.
pub const MAX_NOTICE_FIELD: usize = 64;

/// A theme: foreground, background, cursor, then palette entries 0–15, each `0xRRGGBB`.
pub type Theme = [u32; THEME_LEN];

/// The number of colours in a [`Theme`].
pub const THEME_LEN: usize = 19;

/// The largest `cell_px` dimension, in device pixels. Both are at least 1.
pub const MAX_CELL_PX: u16 = 1024;

/// The theme a session gets when its client sends none: ghostty-web 0.4.0's default.
pub const DEFAULT_THEME: Theme = [
    0xd4d4d4, 0x1e1e1e, 0xffffff, // foreground, background, cursor
    0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5, //
    0x666666, 0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xffffff,
];

/// The cell size, in device pixels (width, height), a session gets when its client sends none.
pub const DEFAULT_CELL_PX: [u16; 2] = [9, 18];

/// `Key.mods` bits.
pub mod mods {
    pub const SHIFT: u64 = 1;
    pub const ALT: u64 = 2;
    pub const CTRL: u64 = 4;
    pub const META: u64 = 8;
}

/// `Key.action`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    Press,
    Repeat,
    /// Produces bytes only when the program asked for kitty event types.
    Release,
}

impl KeyAction {
    pub fn as_u64(self) -> u64 {
        match self {
            Self::Press => 0,
            Self::Repeat => 1,
            Self::Release => 2,
        }
    }

    pub fn from_u64(n: u64) -> Option<Self> {
        match n {
            0 => Some(Self::Press),
            1 => Some(Self::Repeat),
            2 => Some(Self::Release),
            _ => None,
        }
    }
}

/// A screen update for one viewer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Diff {
    /// Tag 1: per viewer, starting at 1.
    pub seq: u64,
    /// Tag 2: the geometry epoch. The first diff of an epoch is full.
    pub epoch: u64,
    /// Tag 3.
    pub cols: u64,
    /// Tag 4.
    pub rows: u64,
    /// Tag 5: restricted-VT bytes for the client's emulator.
    pub data: Vec<u8>,
    /// Tag 6: the diff repaints the whole screen.
    pub full: bool,
    /// Tag 7, optional: lines the diff skipped, `[first_line, count]` with `count` ≥ 1. Lines
    /// count those scrolled off the primary screen.
    pub gap: Option<[u64; 2]>,
    /// Tag 8, optional: the screen's current foreground, background and cursor colours, each
    /// `0xRRGGBB`. Sent in a full diff and whenever they change.
    pub colors: Option<[u32; 3]>,
    /// Tag 9, optional, at least 1: the highest input `seq` the server wrote to the program at
    /// least 50 ms before it took this diff's screen. The controller's diffs only.
    pub echo_ack: Option<u64>,
}

/// A key event, as the browser reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// Tag 1: `KeyboardEvent.key`.
    pub key: String,
    /// Tag 2: `KeyboardEvent.code`.
    pub code: String,
    /// Tag 3: [`mods`] bits.
    pub mods: u64,
    /// Tag 4, optional: the composed text.
    pub text: Option<String>,
    /// Tag 5.
    pub action: KeyAction,
    /// Tag 6, optional, at least 1: the input's number. Only the browser's controller page sends
    /// it, on presses and repeats; see [`TerminalMessage::Paste`].
    pub seq: Option<u64>,
}

/// The browser's look: what the server answers colour and size queries from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Appearance {
    /// Tag 1: exactly [`THEME_LEN`] colours, each at most `0xFFFFFF`.
    pub theme: Theme,
    /// Tag 2: the cell's width and height in device pixels, each 1–[`MAX_CELL_PX`].
    pub cell_px: [u16; 2],
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: DEFAULT_THEME,
            cell_px: DEFAULT_CELL_PX,
        }
    }
}

/// `Mouse.action`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Motion,
}

impl MouseAction {
    pub fn as_u64(self) -> u64 {
        match self {
            Self::Press => 0,
            Self::Release => 1,
            Self::Motion => 2,
        }
    }

    pub fn from_u64(n: u64) -> Option<Self> {
        match n {
            0 => Some(Self::Press),
            1 => Some(Self::Release),
            2 => Some(Self::Motion),
            _ => None,
        }
    }
}

/// `Mouse.button`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    None,
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
    Back,
    Forward,
}

impl MouseButton {
    /// Every button, in wire order.
    pub const ALL: [MouseButton; 10] = [
        Self::None,
        Self::Left,
        Self::Middle,
        Self::Right,
        Self::WheelUp,
        Self::WheelDown,
        Self::WheelLeft,
        Self::WheelRight,
        Self::Back,
        Self::Forward,
    ];

    pub fn as_u64(self) -> u64 {
        Self::ALL.iter().position(|b| *b == self).unwrap_or(0) as u64
    }

    pub fn from_u64(n: u64) -> Option<Self> {
        Self::ALL.get(usize::try_from(n).ok()?).copied()
    }
}

/// A mouse event from the controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mouse {
    /// Tag 1.
    pub action: MouseAction,
    /// Tag 2.
    pub button: MouseButton,
    /// Tag 3: [`mods`] bits.
    pub mods: u64,
    /// Tags 4 and 5: the position in device pixels from the text area's top-left.
    pub x: u64,
    pub y: u64,
}

/// What the program asked for, so the browser knows how much input to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modes {
    /// Tag 1: 0 none, 1 X10 (9), 2 normal (1000), 3 button (1002), 4 any motion (1003).
    pub mouse: u8,
    /// Tag 2: focus reports (1004).
    pub focus: bool,
    /// Tag 3: the wheel sends arrow keys (the alternate screen with 1007, and no mouse mode).
    pub alt_scroll: bool,
    /// Tag 4, optional (written only when true): the program asked for key releases (the kitty
    /// keyboard protocol's report-event-types flag), so the client sends them.
    pub releases: bool,
}

/// The most `Modes.mouse` can be.
pub const MAX_MOUSE_LEVEL: u8 = 4;

/// `Notice.action`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeAction {
    Blocked,
    Allowed,
}

impl NoticeAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Blocked => "blocked",
            Self::Allowed => "allowed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "blocked" => Some(Self::Blocked),
            "allowed" => Some(Self::Allowed),
            _ => None,
        }
    }
}

/// A side effect the remote program tried, and what the policy did (`count` of them since the
/// last notice of this kind).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// Tag 1: at most [`MAX_NOTICE_FIELD`] bytes, such as `clipboard_write`.
    pub kind: String,
    /// Tag 2.
    pub action: NoticeAction,
    /// Tag 3: at least 1.
    pub count: u64,
    /// Tag 4, optional: at most [`MAX_NOTICE_FIELD`] bytes, such as `zmodem`.
    pub detail: Option<String>,
}

impl Notice {
    /// Writes the fields; the input channel's `Notice` shares them.
    pub(crate) fn write(&self, w: &mut MessageWriter) {
        w.string(1, &self.kind)
            .string(2, self.action.as_str())
            .uint(3, self.count);
        if let Some(detail) = &self.detail {
            w.string(4, detail);
        }
    }

    pub(crate) fn read(fields: Fields<'_>) -> Result<Self, DecodeError> {
        let (mut kind, mut action, mut count, mut detail) = (None, None, None, None);
        for field in fields {
            let (tag, raw) = field?;
            match tag {
                1 => put(&mut kind, raw, notice_field)?,
                2 => put(&mut action, raw, |raw| {
                    NoticeAction::parse(&message::string(raw)?).ok_or(DecodeError::InvalidValue)
                })?,
                3 => put(&mut count, raw, message::positive)?,
                4 => put(&mut detail, raw, notice_field)?,
                _ => {}
            }
        }
        Ok(Self {
            kind: required(kind)?,
            action: required(action)?,
            count: required(count)?,
            detail,
        })
    }
}

/// A terminal message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalMessage {
    /// Client → server, retired: tag 1 `data`, required, at most [`MAX_INPUT`] bytes.
    Input { data: Vec<u8> },
    /// Client → server: tags 1 `cols` and 2 `rows`, both required. Only the controller's count.
    Resize { cols: u64, rows: u64 },
    /// Server → client, retired: tag 1 `data`, required.
    Output { data: Vec<u8> },
    /// Server → client. Every field is required.
    Diff(Diff),
    /// Client → server: tag 1 `seq`, required, once the diff is in the client's emulator.
    Ack { seq: u64 },
    /// Client → server.
    Key(Key),
    /// Client → server: tag 1 `text`, required, at most [`MAX_PASTE`] bytes; tag 2 `seq`,
    /// optional, at least 1. Key presses, repeats and pastes share one input sequence, counted
    /// from 1 per session and carried across a resume.
    Paste { text: String, seq: Option<u64> },
    /// Client → server, controller only: every field is required.
    Appearance(Appearance),
    /// Client → server, controller only: every field is required.
    Mouse(Mouse),
    /// Client → server, controller only: tag 1 `focused`, required.
    Focus { focused: bool },
    /// Server → client: every field is required.
    Modes(Modes),
    /// Server → client.
    Notice(Notice),
    /// Server → client, to the controller only: tag 1 `text`, required, at most
    /// [`MAX_CLIPBOARD`] bytes.
    Clipboard { text: String },
}

impl TerminalMessage {
    pub fn msg_type(&self) -> u64 {
        match self {
            Self::Input { .. } => msg_type::INPUT,
            Self::Resize { .. } => msg_type::RESIZE,
            Self::Output { .. } => msg_type::OUTPUT,
            Self::Diff(_) => msg_type::DIFF,
            Self::Ack { .. } => msg_type::ACK,
            Self::Key(_) => msg_type::KEY,
            Self::Paste { .. } => msg_type::PASTE,
            Self::Appearance(_) => msg_type::APPEARANCE,
            Self::Mouse(_) => msg_type::MOUSE,
            Self::Focus { .. } => msg_type::FOCUS,
            Self::Modes(_) => msg_type::MODES,
            Self::Notice(_) => msg_type::NOTICE,
            Self::Clipboard { .. } => msg_type::CLIPBOARD,
        }
    }

    /// The message's name, as in the spec and the golden vectors.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Input { .. } => "Input",
            Self::Resize { .. } => "Resize",
            Self::Output { .. } => "Output",
            Self::Diff(_) => "Diff",
            Self::Ack { .. } => "Ack",
            Self::Key(_) => "Key",
            Self::Paste { .. } => "Paste",
            Self::Appearance(_) => "Appearance",
            Self::Mouse(_) => "Mouse",
            Self::Focus { .. } => "Focus",
            Self::Modes(_) => "Modes",
            Self::Notice(_) => "Notice",
            Self::Clipboard { .. } => "Clipboard",
        }
    }

    /// Whether only the server sends this message: one from a client is a protocol error.
    pub fn server_to_client(&self) -> bool {
        matches!(
            self,
            Self::Output { .. }
                | Self::Diff(_)
                | Self::Modes(_)
                | Self::Notice(_)
                | Self::Clipboard { .. }
        )
    }

    /// The canonical payload.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = MessageWriter::new(self.msg_type());
        match self {
            Self::Input { data } | Self::Output { data } => {
                w.bytes(1, data);
            }
            Self::Resize { cols, rows } => {
                w.uint(1, *cols).uint(2, *rows);
            }
            Self::Diff(d) => {
                w.uint(1, d.seq)
                    .uint(2, d.epoch)
                    .uint(3, d.cols)
                    .uint(4, d.rows)
                    .bytes(5, &d.data)
                    .bool(6, d.full);
                if let Some(gap) = d.gap {
                    w.uints(7, &gap);
                }
                if let Some(colors) = d.colors {
                    w.uints(8, &colors.map(u64::from));
                }
                if let Some(ack) = d.echo_ack {
                    w.uint(9, ack);
                }
            }
            Self::Ack { seq } => {
                w.uint(1, *seq);
            }
            Self::Key(k) => {
                w.string(1, &k.key).string(2, &k.code).uint(3, k.mods);
                if let Some(text) = &k.text {
                    w.string(4, text);
                }
                w.uint(5, k.action.as_u64());
                if let Some(seq) = k.seq {
                    w.uint(6, seq);
                }
            }
            Self::Paste { text, seq } => {
                w.string(1, text);
                if let Some(seq) = seq {
                    w.uint(2, *seq);
                }
            }
            Self::Clipboard { text } => {
                w.string(1, text);
            }
            Self::Appearance(a) => {
                let theme: Vec<u64> = a.theme.iter().map(|&c| c.into()).collect();
                w.uints(1, &theme).uints(2, &a.cell_px.map(u64::from));
            }
            Self::Mouse(m) => {
                w.uint(1, m.action.as_u64())
                    .uint(2, m.button.as_u64())
                    .uint(3, m.mods)
                    .uint(4, m.x)
                    .uint(5, m.y);
            }
            Self::Focus { focused } => {
                w.bool(1, *focused);
            }
            Self::Modes(m) => {
                w.uint(1, m.mouse.into())
                    .bool(2, m.focus)
                    .bool(3, m.alt_scroll);
                if m.releases {
                    w.bool(4, true);
                }
            }
            Self::Notice(n) => n.write(&mut w),
        }
        w.finish()
    }

    pub fn decode(payload: &[u8]) -> Result<Self, DecodeError> {
        let (ty, fields) = read_message(payload)?;
        match ty {
            msg_type::INPUT | msg_type::OUTPUT => {
                let mut data = None;
                for field in fields {
                    let (tag, raw) = field?;
                    if tag == 1 {
                        put(&mut data, raw, |raw| {
                            if ty == msg_type::INPUT && raw.len() > MAX_INPUT {
                                return Err(DecodeError::InvalidValue);
                            }
                            message::bytes(raw)
                        })?;
                    }
                }
                let data = required(data)?;
                Ok(if ty == msg_type::INPUT {
                    Self::Input { data }
                } else {
                    Self::Output { data }
                })
            }
            msg_type::RESIZE => {
                let (mut cols, mut rows) = (None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut cols, raw, message::uint)?,
                        2 => put(&mut rows, raw, message::uint)?,
                        _ => {}
                    }
                }
                Ok(Self::Resize {
                    cols: required(cols)?,
                    rows: required(rows)?,
                })
            }
            msg_type::DIFF => {
                let (mut seq, mut epoch, mut cols, mut rows) = (None, None, None, None);
                let (mut data, mut full, mut gap) = (None, None, None);
                let (mut colors, mut echo_ack) = (None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut seq, raw, message::uint)?,
                        2 => put(&mut epoch, raw, message::uint)?,
                        3 => put(&mut cols, raw, message::uint)?,
                        4 => put(&mut rows, raw, message::uint)?,
                        5 => put(&mut data, raw, message::bytes)?,
                        6 => put(&mut full, raw, message::bool)?,
                        7 => put(&mut gap, raw, gap_value)?,
                        8 => put(&mut colors, raw, colors_value)?,
                        9 => put(&mut echo_ack, raw, message::positive)?,
                        _ => {}
                    }
                }
                Ok(Self::Diff(Diff {
                    seq: required(seq)?,
                    epoch: required(epoch)?,
                    cols: required(cols)?,
                    rows: required(rows)?,
                    data: required(data)?,
                    full: required(full)?,
                    gap,
                    colors,
                    echo_ack,
                }))
            }
            msg_type::ACK => {
                let mut seq = None;
                for field in fields {
                    let (tag, raw) = field?;
                    if tag == 1 {
                        put(&mut seq, raw, message::uint)?;
                    }
                }
                Ok(Self::Ack {
                    seq: required(seq)?,
                })
            }
            msg_type::KEY => {
                let (mut key, mut code, mut mods, mut text, mut action) =
                    (None, None, None, None, None);
                let mut seq = None;
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut key, raw, message::string)?,
                        2 => put(&mut code, raw, message::string)?,
                        3 => put(&mut mods, raw, message::uint)?,
                        4 => put(&mut text, raw, message::string)?,
                        5 => put(&mut action, raw, |raw| {
                            KeyAction::from_u64(message::uint(raw)?)
                                .ok_or(DecodeError::InvalidValue)
                        })?,
                        6 => put(&mut seq, raw, message::positive)?,
                        _ => {}
                    }
                }
                Ok(Self::Key(Key {
                    key: required(key)?,
                    code: required(code)?,
                    mods: required(mods)?,
                    text,
                    action: required(action)?,
                    seq,
                }))
            }
            msg_type::PASTE => {
                let (mut text, mut seq) = (None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut text, raw, |raw| {
                            if raw.len() > MAX_PASTE {
                                return Err(DecodeError::InvalidValue);
                            }
                            message::string(raw)
                        })?,
                        2 => put(&mut seq, raw, message::positive)?,
                        _ => {}
                    }
                }
                Ok(Self::Paste {
                    text: required(text)?,
                    seq,
                })
            }
            msg_type::APPEARANCE => {
                let (mut theme, mut cell_px) = (None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut theme, raw, theme_value)?,
                        2 => put(&mut cell_px, raw, cell_px_value)?,
                        _ => {}
                    }
                }
                Ok(Self::Appearance(Appearance {
                    theme: required(theme)?,
                    cell_px: required(cell_px)?,
                }))
            }
            msg_type::MOUSE => {
                let (mut action, mut button, mut mods, mut x, mut y) =
                    (None, None, None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut action, raw, |raw| {
                            MouseAction::from_u64(message::uint(raw)?)
                                .ok_or(DecodeError::InvalidValue)
                        })?,
                        2 => put(&mut button, raw, |raw| {
                            MouseButton::from_u64(message::uint(raw)?)
                                .ok_or(DecodeError::InvalidValue)
                        })?,
                        3 => put(&mut mods, raw, message::uint)?,
                        4 => put(&mut x, raw, message::uint)?,
                        5 => put(&mut y, raw, message::uint)?,
                        _ => {}
                    }
                }
                Ok(Self::Mouse(Mouse {
                    action: required(action)?,
                    button: required(button)?,
                    mods: required(mods)?,
                    x: required(x)?,
                    y: required(y)?,
                }))
            }
            msg_type::FOCUS => {
                let mut focused = None;
                for field in fields {
                    let (tag, raw) = field?;
                    if tag == 1 {
                        put(&mut focused, raw, message::bool)?;
                    }
                }
                Ok(Self::Focus {
                    focused: required(focused)?,
                })
            }
            msg_type::MODES => {
                let (mut mouse, mut focus, mut alt_scroll, mut releases) = (None, None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut mouse, raw, |raw| match message::uint(raw)? {
                            n if n <= u64::from(MAX_MOUSE_LEVEL) => Ok(n as u8),
                            _ => Err(DecodeError::InvalidValue),
                        })?,
                        2 => put(&mut focus, raw, message::bool)?,
                        3 => put(&mut alt_scroll, raw, message::bool)?,
                        4 => put(&mut releases, raw, message::bool)?,
                        _ => {}
                    }
                }
                Ok(Self::Modes(Modes {
                    mouse: required(mouse)?,
                    focus: required(focus)?,
                    alt_scroll: required(alt_scroll)?,
                    releases: releases.unwrap_or(false),
                }))
            }
            msg_type::NOTICE => Notice::read(fields).map(Self::Notice),
            msg_type::CLIPBOARD => {
                let mut text = None;
                for field in fields {
                    let (tag, raw) = field?;
                    if tag == 1 {
                        put(&mut text, raw, |raw| {
                            if raw.len() > MAX_CLIPBOARD {
                                return Err(DecodeError::InvalidValue);
                            }
                            message::string(raw)
                        })?;
                    }
                }
                Ok(Self::Clipboard {
                    text: required(text)?,
                })
            }
            _ => Err(DecodeError::UnknownMessageType),
        }
    }
}

/// A *uints* holding exactly [`THEME_LEN`] colours, each at most `0xFFFFFF`.
pub(crate) fn theme_value(raw: &[u8]) -> Result<Theme, DecodeError> {
    let values = message::uints(raw)?;
    let mut theme = [0; THEME_LEN];
    if values.len() != THEME_LEN {
        return Err(DecodeError::InvalidValue);
    }
    for (slot, v) in theme.iter_mut().zip(values) {
        *slot = u32::try_from(v)
            .ok()
            .filter(|&c| c <= 0xFF_FFFF)
            .ok_or(DecodeError::InvalidValue)?;
    }
    Ok(theme)
}

/// A *uints* holding exactly 2 values, each 1–[`MAX_CELL_PX`].
pub(crate) fn cell_px_value(raw: &[u8]) -> Result<[u16; 2], DecodeError> {
    match message::uints(raw)?.as_slice() {
        &[w, h]
            if (1..=u64::from(MAX_CELL_PX)).contains(&w)
                && (1..=u64::from(MAX_CELL_PX)).contains(&h) =>
        {
            Ok([w as u16, h as u16])
        }
        _ => Err(DecodeError::InvalidValue),
    }
}

/// `Diff.gap`: a *uints* holding exactly `[first_line, count]`, with `count` ≥ 1.
fn gap_value(raw: &[u8]) -> Result<[u64; 2], DecodeError> {
    match message::uints(raw)?.as_slice() {
        &[first, count] if count >= 1 => Ok([first, count]),
        _ => Err(DecodeError::InvalidValue),
    }
}

/// `Diff.colors`: a *uints* holding exactly 3 colours, each at most `0xFFFFFF`.
fn colors_value(raw: &[u8]) -> Result<[u32; 3], DecodeError> {
    match message::uints(raw)?.as_slice() {
        &[fg, bg, cursor] => {
            let colour = |v: u64| {
                u32::try_from(v)
                    .ok()
                    .filter(|&c| c <= 0xFF_FFFF)
                    .ok_or(DecodeError::InvalidValue)
            };
            Ok([colour(fg)?, colour(bg)?, colour(cursor)?])
        }
        _ => Err(DecodeError::InvalidValue),
    }
}

/// `Notice.kind` and `Notice.detail`: a *string* of at most [`MAX_NOTICE_FIELD`] bytes.
fn notice_field(raw: &[u8]) -> Result<String, DecodeError> {
    if raw.len() > MAX_NOTICE_FIELD {
        return Err(DecodeError::InvalidValue);
    }
    message::string(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_is_limited_to_64_kib() {
        let ok = TerminalMessage::Input {
            data: vec![b'a'; MAX_INPUT],
        };
        assert_eq!(TerminalMessage::decode(&ok.encode()), Ok(ok));
        let big = TerminalMessage::Input {
            data: vec![b'a'; MAX_INPUT + 1],
        };
        assert_eq!(
            TerminalMessage::decode(&big.encode()),
            Err(DecodeError::InvalidValue)
        );
        let output = TerminalMessage::Output {
            data: vec![b'a'; MAX_INPUT + 1],
        };
        assert_eq!(TerminalMessage::decode(&output.encode()), Ok(output));
    }

    #[test]
    fn paste_is_limited_to_1_mib() {
        let ok = TerminalMessage::Paste {
            text: "p".repeat(MAX_PASTE),
            seq: Some(crate::varint::MAX),
        };
        assert_eq!(TerminalMessage::decode(&ok.encode()), Ok(ok));
        let big = TerminalMessage::Paste {
            text: "p".repeat(MAX_PASTE + 1),
            seq: None,
        };
        assert_eq!(
            TerminalMessage::decode(&big.encode()),
            Err(DecodeError::InvalidValue)
        );
    }

    #[test]
    fn messages_round_trip() {
        for m in [
            TerminalMessage::Diff(Diff {
                seq: 1,
                epoch: 2,
                cols: 80,
                rows: 24,
                data: b"\x1b[1;1Hhi".to_vec(),
                full: true,
                gap: Some([100, 7]),
                colors: Some([0xd4d4d4, 0x002b36, 0xffffff]),
                echo_ack: Some(12),
            }),
            TerminalMessage::Appearance(Appearance::default()),
            TerminalMessage::Mouse(Mouse {
                action: MouseAction::Motion,
                button: MouseButton::Forward,
                mods: mods::SHIFT,
                x: 94,
                y: 99,
            }),
            TerminalMessage::Focus { focused: false },
            TerminalMessage::Modes(Modes {
                mouse: 4,
                focus: true,
                alt_scroll: false,
                releases: true,
            }),
            TerminalMessage::Notice(Notice {
                kind: "file_transfer".into(),
                action: NoticeAction::Blocked,
                count: 3,
                detail: Some("zmodem".into()),
            }),
            TerminalMessage::Clipboard { text: "hé".into() },
            TerminalMessage::Ack { seq: 70_000 },
            TerminalMessage::Key(Key {
                key: "a".into(),
                code: "KeyA".into(),
                mods: mods::CTRL | mods::SHIFT,
                text: Some("A".into()),
                action: KeyAction::Repeat,
                seq: Some(3),
            }),
            TerminalMessage::Paste {
                text: "héllo\n".into(),
                seq: Some(4),
            },
        ] {
            assert_eq!(TerminalMessage::decode(&m.encode()), Ok(m));
        }
    }
}
