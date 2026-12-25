//! The `salsa frame` ⇄ `salsa encode` channel ([`Channel::Picture`](crate::Channel::Picture)): fd 4
//! of each. `salsa frame` writes the session's picture into a sealed memfd
//! and offers it; `salsa encode` reads the rects it names, and answers when it has. One picture is
//! in flight at a time.

use serde::{Deserialize, Serialize};

use crate::Message;

/// The `salsa frame` ⇄ `salsa encode` channel's version. Version 2 added
/// [`FrameToEncode::Quiet`].
pub const PICTURE_IPC_VERSION: u32 = 2;

/// The most rects one `Picture` names: more become their bounding box.
pub const MAX_DAMAGE_RECTS: usize = 64;

/// A rect of the picture, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl Rect {
    /// The smallest rect that holds both.
    pub fn union(self, other: Self) -> Self {
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self.right().max(other.right());
        let y1 = self.bottom().max(other.bottom());
        Self {
            x: x0,
            y: y0,
            width: (x1 - u32::from(x0)) as u16,
            height: (y1 - u32::from(y0)) as u16,
        }
    }

    /// One past the last column.
    pub fn right(self) -> u32 {
        u32::from(self.x) + u32::from(self.width)
    }

    /// One past the last row.
    pub fn bottom(self) -> u32 {
        u32::from(self.y) + u32::from(self.height)
    }

    /// Whether it is non-empty and lies within a `width` × `height` picture.
    pub fn within(self, width: u16, height: u16) -> bool {
        self.width > 0
            && self.height > 0
            && self.right() <= u32::from(width)
            && self.bottom() <= u32::from(height)
    }
}

/// `salsa frame` → `salsa encode`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameToEncode {
    /// A new geometry. Carries one fd: a memfd of width × height × 4 bytes (RGBA, rows top to
    /// bottom), sealed with `F_SEAL_SHRINK`, `F_SEAL_GROW` and `F_SEAL_SEAL`. It goes as soon as
    /// the picture's surface exists, which may be before anything is drawn on it: no `Picture`
    /// is in the memfd until one comes.
    Geometry { width: u16, height: u16 },
    /// The memfd holds the picture, with `damage` changed since the last `Picture` (all of it
    /// after a `Geometry`): 1..=[`MAX_DAMAGE_RECTS`] rects. `source` is the newest display
    /// `FrameEnd.frame` in it.
    Picture { source: u64, damage: Vec<Rect> },
    /// Of the next `Picture`'s damage, these rects are sent to the video's viewer as they are
    /// ([`crate::frame::FromFrame::Direct`]): a stream whose viewer takes exact parts doesn't
    /// code them for their own sake. At most [`MAX_DAMAGE_RECTS`].
    Quiet { rects: Vec<Rect> },
}

/// `salsa encode` → `salsa frame`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EncodeToFrame {
    /// The memfd's picture has been read: `salsa frame` may write it again.
    Taken { source: u64 },
}

impl Message for FrameToEncode {
    fn fds(&self) -> usize {
        match self {
            Self::Geometry { .. } => 1,
            Self::Picture { .. } | Self::Quiet { .. } => 0,
        }
    }
}

impl Message for EncodeToFrame {}
