//! Input-channel messages (channel 1): a desktop session's pointer and keys, from the
//! client, and the server's notices.

use crate::DecodeError;
use crate::control::{MAX_DESKTOP_SIDE, MIN_DESKTOP_SIDE, desktop_scale};
use crate::message::{self, MessageWriter, put, read_message, required};
use crate::terminal::Notice;

/// Input message type numbers.
pub mod msg_type {
    pub const POINTER: u64 = 1;
    pub const KEY_SYM: u64 = 2;
    pub const NOTICE: u64 = 3;
    pub const SCANCODE: u64 = 4;
    pub const SYNC: u64 = 5;
    pub const RESIZE: u64 = 6;
}

/// `Sync.locks` bits: each set when that lock is on. RDP's `TS_SYNC_EVENT` flags.
pub mod locks {
    pub const SCROLL_LOCK: u8 = 1;
    pub const NUM_LOCK: u8 = 2;
    pub const CAPS_LOCK: u8 = 4;
    pub const KANA_LOCK: u8 = 8;
    pub const ALL: u8 = SCROLL_LOCK | NUM_LOCK | CAPS_LOCK | KANA_LOCK;
}

/// The largest pointer coordinate.
pub const MAX_POINTER_COORD: u16 = 8191;

/// `Pointer.buttons` bits: the buttons held.
pub mod buttons {
    pub const LEFT: u8 = 1;
    pub const MIDDLE: u8 = 2;
    pub const RIGHT: u8 = 4;
    pub const ALL: u8 = LEFT | MIDDLE | RIGHT;
}

/// The largest X keysym: 29 bits.
pub const MAX_KEYSYM: u32 = 0x1FFF_FFFF;

/// Whether `code` is a `Scancode.code`: a PC/AT set-1 make code 0x01–0x7F, or 0xE001–0xE07F
/// for a key with the 0xE0 prefix.
pub fn is_scancode(code: u64) -> bool {
    matches!(code, 0x01..=0x7F | 0xE001..=0xE07F)
}

/// A `Pointer.dx` or `dy`: a *sint* within ±[`MAX_POINTER_COORD`].
fn pointer_motion(raw: &[u8]) -> Result<i16, DecodeError> {
    match message::sint(raw)? {
        n if n.unsigned_abs() <= u64::from(MAX_POINTER_COORD) => Ok(n as i16),
        _ => Err(DecodeError::InvalidValue),
    }
}

/// A field that must be a set-1 scancode ([`is_scancode`]).
fn scancode(raw: &[u8]) -> Result<u16, DecodeError> {
    match message::uint(raw)? {
        n if is_scancode(n) => Ok(n as u16),
        _ => Err(DecodeError::InvalidValue),
    }
}

/// `Pointer.wheel`: one notch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wheel {
    Up,
    Down,
    Left,
    Right,
}

impl Wheel {
    pub fn as_u64(self) -> u64 {
        match self {
            Self::Up => 1,
            Self::Down => 2,
            Self::Left => 3,
            Self::Right => 4,
        }
    }

    pub fn from_u64(n: u64) -> Option<Self> {
        match n {
            1 => Some(Self::Up),
            2 => Some(Self::Down),
            3 => Some(Self::Left),
            4 => Some(Self::Right),
            _ => None,
        }
    }
}

/// The pointer, in surface pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pointer {
    /// Tags 1 and 2: each at most [`MAX_POINTER_COORD`].
    pub x: u16,
    pub y: u16,
    /// Tag 3: the [`buttons`] held, 0–7.
    pub buttons: u8,
    /// Tag 4, optional: one wheel notch at (x, y).
    pub wheel: Option<Wheel>,
    /// Tag 5, optional at decode, at least 1: the browser numbers every `Pointer` of an
    /// attachment from 1. The edge drops a motion datagram that isn't past every one it has passed
    /// on (README §6b).
    pub seq: Option<u64>,
    /// Tags 6 `dx` and 7 `dy`, optional, both or neither, each a *sint* within
    /// ±[`MAX_POINTER_COORD`]: the page has locked the pointer, which moved (dx, dy) desktop pixels
    /// since its last `Pointer`; (x, y) is where it draws the cursor. A press, a release or a
    /// wheel notch under the lock carries (0, 0).
    pub relative: Option<(i16, i16)>,
}

/// An input message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputMessage {
    /// Client → server.
    Pointer(Pointer),
    /// Client → server: tag 1 `keysym`, 1–[`MAX_KEYSYM`]; tag 2 `down` (both required); tag 3
    /// `code`, optional: the set-1 scancode of the key that made it ([`is_scancode`]), from
    /// `KeyboardEvent.code`. A vnc session sends it as QEMU's Extended Key Event to a server that
    /// takes one; an rdp session ignores it.
    KeySym {
        keysym: u32,
        down: bool,
        code: Option<u16>,
    },
    /// Client → server: tag 1 `code`, a set-1 scancode ([`is_scancode`]); tag 2
    /// `down` (both required).
    Scancode { code: u16, down: bool },
    /// Server → client: as the terminal channel's `Notice`.
    Notice(Notice),
    /// Client → server: tag 1 `locks`, required, 0–15: the [`locks`] that are on. An
    /// rdp session sets its server's lock states with it; a vnc session toggles its server's lock
    /// keys to it, where the server reports its LED state (the VNC keyboard extensions).
    Sync { locks: u8 },
    /// Client → server: the desktop this attachment's page now wants, as `Open.size`
    /// and `Open.scale` would ask for it. Tag 1 `width`, even, and tag 2 `height`, each
    /// [`MIN_DESKTOP_SIDE`]–[`MAX_DESKTOP_SIDE`]; tag 3 `scale`,
    /// [`MIN_DESKTOP_SCALE`](crate::control::MIN_DESKTOP_SCALE)–[`MAX_DESKTOP_SCALE`](crate::control::MAX_DESKTOP_SCALE) (all required).
    Resize { width: u16, height: u16, scale: u16 },
}

impl InputMessage {
    pub fn msg_type(&self) -> u64 {
        match self {
            Self::Pointer(_) => msg_type::POINTER,
            Self::KeySym { .. } => msg_type::KEY_SYM,
            Self::Scancode { .. } => msg_type::SCANCODE,
            Self::Notice(_) => msg_type::NOTICE,
            Self::Sync { .. } => msg_type::SYNC,
            Self::Resize { .. } => msg_type::RESIZE,
        }
    }

    /// The message's name, as in the spec and the golden vectors.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Pointer(_) => "Pointer",
            Self::KeySym { .. } => "KeySym",
            Self::Scancode { .. } => "Scancode",
            Self::Notice(_) => "Notice",
            Self::Sync { .. } => "Sync",
            Self::Resize { .. } => "Resize",
        }
    }

    /// The canonical payload.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = MessageWriter::new(self.msg_type());
        match self {
            Self::Pointer(p) => {
                w.uint(1, p.x.into())
                    .uint(2, p.y.into())
                    .uint(3, p.buttons.into());
                if let Some(wheel) = p.wheel {
                    w.uint(4, wheel.as_u64());
                }
                if let Some(seq) = p.seq {
                    w.uint(5, seq);
                }
                if let Some((dx, dy)) = p.relative {
                    w.sint(6, dx.into()).sint(7, dy.into());
                }
            }
            Self::KeySym { keysym, down, code } => {
                w.uint(1, (*keysym).into()).bool(2, *down);
                if let Some(code) = code {
                    w.uint(3, (*code).into());
                }
            }
            Self::Scancode { code, down } => {
                w.uint(1, (*code).into()).bool(2, *down);
            }
            Self::Notice(n) => n.write(&mut w),
            Self::Sync { locks } => {
                w.uint(1, (*locks).into());
            }
            Self::Resize {
                width,
                height,
                scale,
            } => {
                w.uint(1, (*width).into())
                    .uint(2, (*height).into())
                    .uint(3, (*scale).into());
            }
        }
        w.finish()
    }

    pub fn decode(payload: &[u8]) -> Result<Self, DecodeError> {
        let (ty, fields) = read_message(payload)?;
        match ty {
            msg_type::POINTER => {
                let (mut x, mut y, mut buttons, mut wheel) = (None, None, None, None);
                let (mut seq, mut dx, mut dy) = (None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut x, raw, pointer_coord)?,
                        2 => put(&mut y, raw, pointer_coord)?,
                        3 => put(&mut buttons, raw, |raw| match message::uint(raw)? {
                            n if n <= u64::from(buttons::ALL) => Ok(n as u8),
                            _ => Err(DecodeError::InvalidValue),
                        })?,
                        4 => put(&mut wheel, raw, |raw| {
                            Wheel::from_u64(message::uint(raw)?).ok_or(DecodeError::InvalidValue)
                        })?,
                        5 => put(&mut seq, raw, message::positive)?,
                        6 => put(&mut dx, raw, pointer_motion)?,
                        7 => put(&mut dy, raw, pointer_motion)?,
                        _ => {}
                    }
                }
                let (x, y, buttons) = (required(x)?, required(y)?, required(buttons)?);
                // The cross-field rule, after missing_field: dx and dy come together.
                let relative = match (dx, dy) {
                    (Some(dx), Some(dy)) => Some((dx, dy)),
                    (None, None) => None,
                    _ => return Err(DecodeError::InvalidValue),
                };
                Ok(Self::Pointer(Pointer {
                    x,
                    y,
                    buttons,
                    wheel,
                    seq,
                    relative,
                }))
            }
            msg_type::KEY_SYM => {
                let (mut keysym, mut down, mut code) = (None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut keysym, raw, |raw| match message::uint(raw)? {
                            n if (1..=u64::from(MAX_KEYSYM)).contains(&n) => Ok(n as u32),
                            _ => Err(DecodeError::InvalidValue),
                        })?,
                        2 => put(&mut down, raw, message::bool)?,
                        3 => put(&mut code, raw, scancode)?,
                        _ => {}
                    }
                }
                Ok(Self::KeySym {
                    keysym: required(keysym)?,
                    down: required(down)?,
                    code,
                })
            }
            msg_type::SCANCODE => {
                let (mut code, mut down) = (None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut code, raw, scancode)?,
                        2 => put(&mut down, raw, message::bool)?,
                        _ => {}
                    }
                }
                Ok(Self::Scancode {
                    code: required(code)?,
                    down: required(down)?,
                })
            }
            msg_type::NOTICE => Notice::read(fields).map(Self::Notice),
            msg_type::SYNC => {
                let mut value = None;
                for field in fields {
                    let (tag, raw) = field?;
                    if tag == 1 {
                        put(&mut value, raw, |raw| match message::uint(raw)? {
                            n if n <= u64::from(locks::ALL) => Ok(n as u8),
                            _ => Err(DecodeError::InvalidValue),
                        })?;
                    }
                }
                Ok(Self::Sync {
                    locks: required(value)?,
                })
            }
            msg_type::RESIZE => {
                let (mut width, mut height, mut scale) = (None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut width, raw, |raw| match desktop_side(raw)? {
                            n if n % 2 == 0 => Ok(n),
                            _ => Err(DecodeError::InvalidValue),
                        })?,
                        2 => put(&mut height, raw, desktop_side)?,
                        3 => put(&mut scale, raw, desktop_scale)?,
                        _ => {}
                    }
                }
                Ok(Self::Resize {
                    width: required(width)?,
                    height: required(height)?,
                    scale: required(scale)?,
                })
            }
            _ => Err(DecodeError::UnknownMessageType),
        }
    }
}

/// `Resize.width` and `Resize.height`: a *uint*, [`MIN_DESKTOP_SIDE`]–[`MAX_DESKTOP_SIDE`].
fn desktop_side(raw: &[u8]) -> Result<u16, DecodeError> {
    message::uint_in(raw, MIN_DESKTOP_SIDE, MAX_DESKTOP_SIDE)
}

fn pointer_coord(raw: &[u8]) -> Result<u16, DecodeError> {
    match message::uint(raw)? {
        n if n <= u64::from(MAX_POINTER_COORD) => Ok(n as u16),
        _ => Err(DecodeError::InvalidValue),
    }
}
