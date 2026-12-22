//! The pointer's shape: IronRDP's pointer outputs become `CursorShape`s.
//!
//! - A bitmap (new, colour or cached) is IronRDP's RGBA, not premultiplied, rows top to bottom.
//!   One over SWP's 256 on a side becomes the built-in arrow.
//! - An XOR cursor's inverted pixels are transparent white, SWP's inverting pixel, and every other
//!   clear pixel transparent black: the vendored ironrdp-graphics decodes them so (its SALSA.md),
//!   where the stock crate drew a check pattern. The page draws such a shape (design §9).
//! - Hidden (`SYSPTR_NULL`) is the 0 × 0 shape; the system default (`SYSPTR_DEFAULT`) is
//!   [`default_arrow`], the same bytes every time.
//! - Positions are ignored: viewers' `CursorPosition` comes from elsewhere.
//! - Only the last pointer output of a PDU counts, since IronRDP reports a cached pointer as
//!   hidden, then the bitmap; a shape equal to the last one sent isn't sent again.

use std::sync::Arc;

use ironrdp_graphics::pointer::DecodedPointer;
use salsa_proto::cursor::{CursorShape, MAX_CURSOR_SIDE};

/// The built-in arrow: `#` black, `o` white, `.` clear. Its hot spot is its tip, (0, 0).
const ARROW: [&str; 19] = [
    "o...........",
    "oo..........",
    "o#o.........",
    "o##o........",
    "o###o.......",
    "o####o......",
    "o#####o.....",
    "o######o....",
    "o#######o...",
    "o########o..",
    "o#########o.",
    "o######ooooo",
    "o###o##o....",
    "o##oo##o....",
    "o#o..o##o...",
    "oo...o##o...",
    "o.....o##o..",
    "......o##o..",
    ".......oo...",
];

/// The arrow shown for the system default pointer: black with a white outline, 12 × 19, its hot
/// spot at (0, 0).
pub fn default_arrow() -> CursorShape {
    let width = ARROW[0].len();
    let mut pixels = Vec::with_capacity(width * ARROW.len() * 4);
    for row in ARROW {
        for c in row.bytes() {
            pixels.extend_from_slice(match c {
                b'#' => &[0, 0, 0, 255],
                b'o' => &[255, 255, 255, 255],
                _ => &[0, 0, 0, 0],
            });
        }
    }
    CursorShape {
        width: width as u16,
        height: ARROW.len() as u16,
        hot_x: 0,
        hot_y: 0,
        pixels,
    }
}

/// A pointer output of IronRDP's active stage.
#[derive(Debug, Clone)]
pub enum Pointer {
    Default,
    Hidden,
    Bitmap(Arc<DecodedPointer>),
}

/// A pointer bitmap as a `CursorShape`: the arrow for one SWP can't carry, the 0 × 0 shape for
/// an empty one.
pub fn shape(pointer: &Pointer) -> CursorShape {
    match pointer {
        Pointer::Default => default_arrow(),
        Pointer::Hidden => CursorShape::default(),
        Pointer::Bitmap(p) => {
            let (w, h) = (p.width, p.height);
            if w == 0 || h == 0 {
                return CursorShape::default();
            }
            if w > MAX_CURSOR_SIDE
                || h > MAX_CURSOR_SIDE
                || p.bitmap_data.len() != usize::from(w) * usize::from(h) * 4
            {
                return default_arrow();
            }
            CursorShape {
                width: w,
                height: h,
                hot_x: p.hotspot_x.min(w - 1),
                hot_y: p.hotspot_y.min(h - 1),
                pixels: p.bitmap_data.clone(),
            }
        }
    }
}

/// The last shape sent.
#[derive(Debug, Default)]
pub struct Cursor {
    last: Option<CursorShape>,
}

impl Cursor {
    /// The shape to send for a PDU's last pointer output, if it differs from the last one sent.
    pub fn update(&mut self, pointer: &Pointer) -> Option<CursorShape> {
        let shape = shape(pointer);
        if self.last.as_ref() == Some(&shape) {
            return None;
        }
        self.last = Some(shape.clone());
        Some(shape)
    }
}
