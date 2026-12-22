//! Cursor-channel messages (channel 4): the pointer's shape, which the client draws
//! itself; where it is; and what a watched agent just did with it or the keyboard.
//! Server → client only.

use crate::DecodeError;
use crate::message::{self, MessageWriter, put, read_message, required};

/// Cursor message type numbers.
pub mod msg_type {
    pub const CURSOR_SHAPE: u64 = 1;
    pub const CURSOR_POSITION: u64 = 2;
    pub const ACT: u64 = 3;
}

/// The largest cursor side, in pixels.
pub const MAX_CURSOR_SIDE: u16 = 256;

/// The largest `CursorPosition` coordinate, in desktop pixels.
pub const MAX_CURSOR_COORD: u16 = 8191;

/// `Act.count`'s largest value: a `type`'s characters (4,096 at most).
pub const MAX_ACT_COUNT: u16 = 4096;

/// `Act.path`'s most points (a drag's: 2–64).
pub const MAX_ACT_POINTS: usize = 64;

/// `Act.keys`' most characters.
pub const MAX_ACT_KEYS: usize = 64;

/// `Act.dx`'s and `Act.dy`'s largest magnitude.
pub const MAX_ACT_SCROLL: i64 = 8191;

/// What an agent's action did (`Act.kind`), as the agent asked for it; `Target` is Follow
/// along's: where the next pointer action will act, ahead of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActKind {
    Click,
    Down,
    Up,
    Drag,
    Scroll,
    Key,
    KeyDown,
    KeyUp,
    Type,
    TypeSecret,
    Target,
}

impl ActKind {
    const ALL: [Self; 11] = [
        Self::Click,
        Self::Down,
        Self::Up,
        Self::Drag,
        Self::Scroll,
        Self::Key,
        Self::KeyDown,
        Self::KeyUp,
        Self::Type,
        Self::TypeSecret,
        Self::Target,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Click => "click",
            Self::Down => "down",
            Self::Up => "up",
            Self::Drag => "drag",
            Self::Scroll => "scroll",
            Self::Key => "key",
            Self::KeyDown => "key_down",
            Self::KeyUp => "key_up",
            Self::Type => "type",
            Self::TypeSecret => "type_secret",
            Self::Target => "target",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// One action of a watched agent's act, as it goes: what the watcher's
/// overlay shows of it. Only `kind` is required; the rest are those its kind has. Never text an
/// agent typed: a `type` says how many characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Act {
    /// Tag 1.
    pub kind: ActKind,
    /// Tags 2 and 3, both or neither: where it acts, in desktop pixels, each at most
    /// [`MAX_CURSOR_COORD`].
    pub at: Option<(u16, u16)>,
    /// Tag 4: the button, as `Pointer.buttons`' bit: 1 left, 2 middle, 4 right.
    pub button: Option<u8>,
    /// Tag 5: a click's count, or the characters a `type` typed: 1–[`MAX_ACT_COUNT`].
    pub count: Option<u16>,
    /// Tag 6: a drag's points, in desktop pixels: 2–[`MAX_ACT_POINTS`] of them, as *uints* x, y,
    /// x, y….
    pub path: Option<Vec<(u16, u16)>>,
    /// Tags 7 and 8: a scroll's notches, right and down positive, each within
    /// ±[`MAX_ACT_SCROLL`].
    pub dx: Option<i64>,
    pub dy: Option<i64>,
    /// Tag 9: a key or a chord, by its name as a person reads it (`Ctrl+S`): 1–[`MAX_ACT_KEYS`]
    /// characters.
    pub keys: Option<String>,
}

impl Act {
    /// An act of `kind` with no other field.
    pub fn new(kind: ActKind) -> Self {
        Self {
            kind,
            at: None,
            button: None,
            count: None,
            path: None,
            dx: None,
            dy: None,
            keys: None,
        }
    }
}

/// The pointer's shape. Either 0 × 0 with a 0 hotspot and no pixels (no cursor is shown), or
/// both sides 1–[`MAX_CURSOR_SIDE`] with the hotspot inside and `width × height × 4` bytes of
/// RGBA pixels, rows top to bottom.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct CursorShape {
    /// Tag 1.
    pub width: u16,
    /// Tag 2.
    pub height: u16,
    /// Tag 3.
    pub hot_x: u16,
    /// Tag 4.
    pub hot_y: u16,
    /// Tag 5.
    pub pixels: Vec<u8>,
}

impl std::fmt::Debug for CursorShape {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CursorShape")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("hot_x", &self.hot_x)
            .field("hot_y", &self.hot_y)
            .field("pixels_len", &self.pixels.len())
            .finish()
    }
}

/// A cursor message. Every field is required.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CursorMessage {
    CursorShape(CursorShape),
    /// Where the pointer is, in desktop pixels, for viewers that don't drive it.
    /// Both fields are required, each at most [`MAX_CURSOR_COORD`].
    CursorPosition {
        x: u16,
        y: u16,
    },
    /// What a watched agent just did.
    Act(Act),
}

impl CursorMessage {
    pub fn msg_type(&self) -> u64 {
        match self {
            Self::CursorShape(_) => msg_type::CURSOR_SHAPE,
            Self::CursorPosition { .. } => msg_type::CURSOR_POSITION,
            Self::Act(_) => msg_type::ACT,
        }
    }

    /// The message's name, as in the spec and the golden vectors.
    pub fn name(&self) -> &'static str {
        match self {
            Self::CursorShape(_) => "CursorShape",
            Self::CursorPosition { .. } => "CursorPosition",
            Self::Act(_) => "Act",
        }
    }

    /// The canonical payload.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = MessageWriter::new(self.msg_type());
        match self {
            Self::CursorShape(s) => {
                w.uint(1, s.width.into())
                    .uint(2, s.height.into())
                    .uint(3, s.hot_x.into())
                    .uint(4, s.hot_y.into())
                    .bytes(5, &s.pixels);
            }
            Self::CursorPosition { x, y } => {
                w.uint(1, (*x).into()).uint(2, (*y).into());
            }
            Self::Act(a) => {
                w.string(1, a.kind.as_str());
                if let Some((x, y)) = a.at {
                    w.uint(2, x.into()).uint(3, y.into());
                }
                if let Some(b) = a.button {
                    w.uint(4, b.into());
                }
                if let Some(c) = a.count {
                    w.uint(5, c.into());
                }
                if let Some(path) = &a.path {
                    let flat: Vec<u64> = path
                        .iter()
                        .flat_map(|&(x, y)| [u64::from(x), u64::from(y)])
                        .collect();
                    w.uints(6, &flat);
                }
                if let Some(dx) = a.dx {
                    w.sint(7, dx);
                }
                if let Some(dy) = a.dy {
                    w.sint(8, dy);
                }
                if let Some(k) = &a.keys {
                    w.string(9, k);
                }
            }
        }
        w.finish()
    }

    pub fn decode(payload: &[u8]) -> Result<Self, DecodeError> {
        let (ty, fields) = read_message(payload)?;
        match ty {
            msg_type::CURSOR_SHAPE => {
                let (mut width, mut height, mut hot_x, mut hot_y) = (None, None, None, None);
                let mut pixels = None;
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut width, raw, cursor_side)?,
                        2 => put(&mut height, raw, cursor_side)?,
                        3 => put(&mut hot_x, raw, message::uint)?,
                        4 => put(&mut hot_y, raw, message::uint)?,
                        5 => put(&mut pixels, raw, message::bytes)?,
                        _ => {}
                    }
                }
                let (width, height) = (required(width)?, required(height)?);
                let (hot_x, hot_y) = (required(hot_x)?, required(hot_y)?);
                let pixels = required(pixels)?;
                // The cross-field rules, after missing_field.
                let valid = if width == 0 || height == 0 {
                    width == 0 && height == 0 && hot_x == 0 && hot_y == 0 && pixels.is_empty()
                } else {
                    hot_x < u64::from(width)
                        && hot_y < u64::from(height)
                        && pixels.len() == usize::from(width) * usize::from(height) * 4
                };
                if !valid {
                    return Err(DecodeError::InvalidValue);
                }
                Ok(Self::CursorShape(CursorShape {
                    width,
                    height,
                    hot_x: hot_x as u16,
                    hot_y: hot_y as u16,
                    pixels,
                }))
            }
            msg_type::CURSOR_POSITION => {
                let (mut x, mut y) = (None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut x, raw, cursor_coord)?,
                        2 => put(&mut y, raw, cursor_coord)?,
                        _ => {}
                    }
                }
                Ok(Self::CursorPosition {
                    x: required(x)?,
                    y: required(y)?,
                })
            }
            msg_type::ACT => decode_act(fields).map(Self::Act),
            _ => Err(DecodeError::UnknownMessageType),
        }
    }
}

fn decode_act(fields: message::Fields<'_>) -> Result<Act, DecodeError> {
    let (mut kind, mut x, mut y, mut button, mut count) = (None, None, None, None, None);
    let (mut path, mut dx, mut dy, mut keys) = (None, None, None, None);
    let scroll = |raw: &[u8]| match message::sint(raw)? {
        n if n.abs() <= MAX_ACT_SCROLL => Ok(n),
        _ => Err(DecodeError::InvalidValue),
    };
    for field in fields {
        let (tag, raw) = field?;
        match tag {
            1 => put(&mut kind, raw, |raw| {
                ActKind::parse(&message::string(raw)?).ok_or(DecodeError::InvalidValue)
            })?,
            2 => put(&mut x, raw, cursor_coord)?,
            3 => put(&mut y, raw, cursor_coord)?,
            4 => put(&mut button, raw, |raw| match message::uint(raw)? {
                b @ (1 | 2 | 4) => Ok(b as u8),
                _ => Err(DecodeError::InvalidValue),
            })?,
            5 => put(&mut count, raw, |raw| {
                message::uint_in(raw, 1, MAX_ACT_COUNT)
            })?,
            6 => put(&mut path, raw, |raw| {
                let v = message::uints(raw)?;
                let points = v.len() / 2;
                if v.len() % 2 != 0
                    || !(2..=MAX_ACT_POINTS).contains(&points)
                    || v.iter().any(|&c| c > u64::from(MAX_CURSOR_COORD))
                {
                    return Err(DecodeError::InvalidValue);
                }
                Ok(v.chunks(2).map(|p| (p[0] as u16, p[1] as u16)).collect())
            })?,
            7 => put(&mut dx, raw, scroll)?,
            8 => put(&mut dy, raw, scroll)?,
            9 => put(&mut keys, raw, |raw| {
                let k = message::string(raw)?;
                match k.chars().count() {
                    1..=MAX_ACT_KEYS => Ok(k),
                    _ => Err(DecodeError::InvalidValue),
                }
            })?,
            _ => {}
        }
    }
    let kind = required(kind)?;
    // The cross-field rule, after missing_field: x and y come together.
    let at = match (x, y) {
        (Some(x), Some(y)) => Some((x, y)),
        (None, None) => None,
        _ => return Err(DecodeError::InvalidValue),
    };
    Ok(Act {
        kind,
        at,
        button,
        count,
        path,
        dx,
        dy,
        keys,
    })
}

/// A cursor side: 0–[`MAX_CURSOR_SIDE`].
fn cursor_side(raw: &[u8]) -> Result<u16, DecodeError> {
    match message::uint(raw)? {
        n if n <= u64::from(MAX_CURSOR_SIDE) => Ok(n as u16),
        _ => Err(DecodeError::InvalidValue),
    }
}

/// A `CursorPosition` coordinate: 0–[`MAX_CURSOR_COORD`].
fn cursor_coord(raw: &[u8]) -> Result<u16, DecodeError> {
    match message::uint(raw)? {
        n if n <= u64::from(MAX_CURSOR_COORD) => Ok(n as u16),
        _ => Err(DecodeError::InvalidValue),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(width: u16, height: u16, hot: (u16, u16), pixels: usize) -> Vec<u8> {
        CursorMessage::CursorShape(CursorShape {
            width,
            height,
            hot_x: hot.0,
            hot_y: hot.1,
            pixels: vec![0xFF; pixels],
        })
        .encode()
    }

    #[test]
    fn cross_field_rules() {
        assert!(CursorMessage::decode(&shape(0, 0, (0, 0), 0)).is_ok());
        assert!(CursorMessage::decode(&shape(256, 256, (255, 255), 256 * 256 * 4)).is_ok());
        for bad in [
            shape(0, 1, (0, 0), 0),
            shape(0, 0, (1, 0), 0),
            shape(0, 0, (0, 0), 4),
            shape(2, 2, (2, 0), 16),
            shape(2, 2, (0, 2), 16),
            shape(2, 2, (0, 0), 15),
            shape(257, 1, (0, 0), 257 * 4),
        ] {
            assert_eq!(CursorMessage::decode(&bad), Err(DecodeError::InvalidValue));
        }
        // missing_field comes before the cross-field rules.
        let missing = MessageWriter::new(1).uint(1, 2).uint(2, 2).finish();
        assert_eq!(
            CursorMessage::decode(&missing),
            Err(DecodeError::MissingField)
        );
    }
}
