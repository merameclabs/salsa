//! The edge ⇄ `salsa frame` channel ([`Channel::Frame`](crate::Channel::Frame)): `salsa frame`'s
//! fd 3. The edge relays the adapter's display stream; `salsa frame` keeps
//! the session's decoded picture and offers it to `salsa encode` ([`crate::picture`]).

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::Message;
use crate::picture::Rect;

/// The edge ⇄ `salsa frame` channel's version. Version 2 added [`FromFrame::Done`];
/// version 3 [`ToFrame::Observe`] and [`FromFrame::Observation`]; version 4
/// the tiles: `Done`'s changed set, size and refining count, [`ToFrame::Tiles`],
/// [`FromFrame::Tiles`] and [`Observation::tiles`]; version 5 the stills:
/// [`ToFrame::Still`] and [`FromFrame::Still`]; version 6 (lossy observations) an observation's
/// [`Image::format`]; version 7 [`ObserveRequest::blank`] and
/// [`ObserveRequest::inks`], [`ToFrame::Tiles`]'s `typing` and `find`, and [`TileHashes::inks`],
/// `line` and [`TileHashes::places`]; version 8
/// [`Ink::shapes`], [`Ink::around`] and [`Ink::laid`], and [`TileHashes::around`] in place of `line`, and no `field` or `pinned` on
/// an [`Ink`] (the edge blanks a typed field itself); version 9 (a tls target's refused sign-in)
/// [`FromFrame::XrdpLog`] and [`FromFrame::Drawn`]; version 10 (the audit track recorded at the
/// source) [`ToFrame::Audit`] and [`FromFrame::Audit`]; version 11 (display checkpoints)
/// [`ToFrame::Checkpoints`] and [`FromFrame::Checkpoint`]; version 12
/// [`Observation::inks`], and [`Typing::Before`]'s field; version 13 (a
/// type_secret's ink greys a field of another page laid out like its form) [`Laid::marks`];
/// version 14 [`FromFrame::Greyed`]; version 15 [`AuditSample::Size`]'s `codec`; version 16 (a
/// tls target's open doesn't wait where the picture can't be xrdp's own) [`FromFrame::Desktop`];
/// version 17 (a still screen's pixels over the video) [`ToFrame::Exact`] and
/// [`FromFrame::Exact`]; version 18 (a small change of a still screen goes as it is)
/// [`ToFrame::Direct`] and [`FromFrame::Direct`]; version 19 (a held open's stream starts at the
/// frame its picture stands on) [`FromFrame::Whole`]; version 20 (exact parts as zstd frames,
/// and none of what the viewer has) [`ToFrame::Exact`]'s `zstd`, `have` and `sure`; version 21
/// (an act stops before a press on a page its agent never saw) [`Observation::cells`].
pub const FRAME_IPC_VERSION: u32 = 21;

/// The box a still is fitted into, landscape; (720, 1280) for an upright
/// picture.
pub const STILL_BOX: (u16, u16) = (1280, 720);
/// The most bytes a still's JPEG may have: one over it is left out.
pub const MAX_STILL_BYTES: usize = 2 * 1024 * 1024;

/// `salsa frame`'s answer to [`ToFrame::Still`]: a baseline JPEG of the whole
/// picture fitted into [`STILL_BOX`]. Its `Debug` gives the JPEG's size, never its bytes.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Still {
    pub id: u64,
    /// The newest `FrameEnd.frame` composed in it.
    pub frame: u64,
    /// The picture's size.
    pub surface: (u16, u16),
    /// The image's size.
    pub width: u16,
    pub height: u16,
    /// `None` before any picture, or over [`MAX_STILL_BYTES`].
    pub jpeg: Option<Vec<u8>>,
}

impl std::fmt::Debug for Still {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Still")
            .field("id", &self.id)
            .field("frame", &self.frame)
            .field("surface", &self.surface)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("jpeg_len", &self.jpeg.as_ref().map(Vec::len))
            .finish()
    }
}

/// The side of a tile of the picture's grid: tile `i = ty · cols + tx` is
/// the square at (64 · tx, 64 · ty), narrower or shorter at the right and bottom edges.
pub const TILE: u16 = 64;

/// The tile grid of a `width` × `height` picture: (cols, rows), each ⌈side / [`TILE`]⌉.
pub fn grid(width: u16, height: u16) -> (usize, usize) {
    (
        usize::from(width).div_ceil(usize::from(TILE)),
        usize::from(height).div_ceil(usize::from(TILE)),
    )
}

/// The side of a cell of the picture's finer grid ([`Observation::cells`]): small enough that a
/// few of them are one line of text, without its neighbours.
pub const CELL: u16 = 8;

/// The cells of a `width` × `height` picture that `r` overlaps, row by row; none when `r`,
/// clipped to the picture, is empty.
pub fn cells_of(r: Rect, width: u16, height: u16) -> impl Iterator<Item = usize> {
    let side = usize::from(CELL);
    let cols = usize::from(width).div_ceil(side);
    let span = |from: u16, to: u32, size: u16| {
        let (from, to) = (usize::from(from), (to as usize).min(usize::from(size)));
        from / side..if from < to { to.div_ceil(side) } else { 0 }
    };
    let (tx, ty) = (span(r.x, r.right(), width), span(r.y, r.bottom(), height));
    ty.flat_map(move |ty| tx.clone().map(move |tx| ty * cols + tx))
}

/// How long a Progressive tile whose newest pass isn't final counts as refining,
/// in `salsa frame`'s count and in the edge's hold of a settle.
pub const REFINE_FOR: Duration = Duration::from_millis(2000);

/// Whether tile `i` is in a `Done`'s `changed` set: bit `i % 8` (least significant first) of byte
/// `i / 8`.
pub fn changed_has(changed: &[u8], i: usize) -> bool {
    changed.get(i / 8).is_some_and(|b| b & (1 << (i % 8)) != 0)
}

/// The tiles in a `Done`'s `changed` set, ascending.
pub fn changed_tiles(changed: &[u8]) -> impl Iterator<Item = usize> + '_ {
    changed.iter().enumerate().flat_map(|(at, &byte)| {
        (0..8)
            .filter(move |bit| byte & (1 << bit) != 0)
            .map(move |bit| at * 8 + bit)
    })
}

/// The tiles of a `width` × `height` picture's grid that `r` overlaps, row by row; none when `r`,
/// clipped to the picture, is empty.
pub fn tiles_of(r: Rect, width: u16, height: u16) -> impl Iterator<Item = usize> {
    let side = usize::from(TILE);
    let cols = grid(width, height).0;
    let (x0, y0) = (usize::from(r.x), usize::from(r.y));
    let x1 = (r.right() as usize).min(usize::from(width));
    let y1 = (r.bottom() as usize).min(usize::from(height));
    let (tx, ty) = if x0 < x1 && y0 < y1 {
        (
            x0 / side..(x1 - 1) / side + 1,
            y0 / side..(y1 - 1) / side + 1,
        )
    } else {
        (0..0, 0..0)
    };
    ty.flat_map(move |ty| tx.clone().map(move |tx| ty * cols + tx))
}

/// The most bytes an observation's image may have, so that a reply fits one
/// IPC message.
pub const MAX_OBSERVE_BYTES: u32 = 3_145_728;

/// Edge → `salsa frame`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToFrame {
    /// Display-channel (16) messages in the adapter's order, each one SWP message that decoded at
    /// the edge: at most [`MAX_DISPLAY_BATCH`](crate::MAX_DISPLAY_BATCH) bytes in one `ToFrame`.
    Display(Vec<Vec<u8>>),
    /// The dev stats: `salsa frame` answers [`FromFrame::Reply`] with the same `id`.
    Query {
        id: u64,
    },
    Shutdown,
    /// An observation of the current picture: `salsa frame` answers
    /// [`FromFrame::Observation`] with the same `id`.
    Observe(ObserveRequest),
    /// The current picture's tile hashes: `salsa frame` answers
    /// [`FromFrame::Tiles`] with the same `id`. With a `typing`, the picture is kept before a
    /// `type_secret`'s first key, or what it drew since is told ([`TileHashes::inks`]); and the
    /// places of each of `find` (what is around typed fields, [`TileHashes::around`]) on the picture now
    /// ([`TileHashes::places`]). At most [`MAX_BLANKS`] of them.
    Tiles {
        id: u64,
        typing: Option<Typing>,
        find: Vec<Ink>,
    },
    /// A still of the current picture: `salsa frame` answers
    /// [`FromFrame::Still`] with the same `id`.
    Still {
        id: u64,
    },
    /// The current picture's pixels as they are, for a viewer of its video
    /// (`salsa_frame::exact`): within `rects` (all of it for `None`) but what `avoid` touches,
    /// until they come to `budget` bytes. `salsa frame` answers [`FromFrame::Exact`] with the
    /// same `id`. With `zstd` the parts are zstd frames of their pixels, each as large a
    /// rectangle of what is asked for as can be (the viewer's client draws those); else PNGs.
    /// A tile wholly within `have` is in no part and is not left either: the viewer has it
    /// exact already, from a part sent for another rect. A zstd frame of more than twice what
    /// the budget has left is not sent but left, unless `sure` and the answer's first: the
    /// screen has stopped, and nothing but its parts is behind them.
    Exact {
        id: u64,
        rects: Option<Vec<crate::picture::Rect>>,
        avoid: Vec<crate::picture::Rect>,
        have: Vec<crate::picture::Rect>,
        budget: u32,
        zstd: bool,
        sure: bool,
    },
    /// The video's viewer takes exact parts (`on`), or no longer does. While it does, a small
    /// change of a screen that is otherwise still isn't left to the video: `salsa frame` sends
    /// its pixels at once ([`FromFrame::Direct`]) and tells `salsa encode` that it did
    /// ([`crate::picture::FrameToEncode::Quiet`]).
    Direct {
        on: bool,
    },
    /// Start the audit track (`docs/design/display-and-media.md` §7.5, `[recording]
    /// audit_track`): from now on `salsa frame` sends [`FromFrame::Audit`] samples of its
    /// picture, at most 2 a second. A second one changes nothing.
    Audit,
    /// Start the display checkpoints (`docs/design/display-and-media.md` §7.5, `[recording]
    /// checkpoints`): from now on `salsa frame` sends [`FromFrame::Checkpoint`] parts, a
    /// checkpoint every 5 s at most. A second one changes nothing.
    Checkpoints,
}

/// The largest access unit of the audit track that the session's recording takes: a record's
/// largest payload (1,048,640 bytes, `salsa_rec::MAX_RECORD`) less its kind and key bytes.
pub const MAX_AUDIT_ACCESS_UNIT: usize = 1_048_640 - 2;

/// One sample of the audit track (`salsa_frame::audit`), which the edge records as it comes. Its
/// `Debug` gives an access unit's size, never its bytes.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuditSample {
    /// The video's coded size (even sides, at most 1920 × 1080) and its codec, once, before its
    /// first access unit.
    Size {
        width: u16,
        height: u16,
        codec: crate::encode::VideoCodec,
    },
    /// An access unit of the codec (an AV1 temporal unit; an H.264 one in Annex B); the first is
    /// a key frame with the stream's headers.
    Video { key: bool, data: Vec<u8> },
    /// The track stopped (its encoder failed): nothing more of it comes.
    Stopped,
}

impl std::fmt::Debug for AuditSample {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Size {
                width,
                height,
                codec,
            } => f
                .debug_struct("Size")
                .field("codec", codec)
                .field("width", width)
                .field("height", height)
                .finish(),
            Self::Video { key, data } => f
                .debug_struct("Video")
                .field("key", key)
                .field("bytes", &data.len())
                .finish(),
            Self::Stopped => f.write_str("Stopped"),
        }
    }
}

/// What a [`ToFrame::Tiles`] asks about a `type_secret`'s typing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Typing {
    /// Keep the picture as it is, before the first key into this field (picture pixels): what
    /// the typing draws is told from it. The audit track greys the field from here, until an
    /// observation blanks it no longer.
    Before(Rect),
    /// What the typing into this field (picture pixels) drew since the picture kept: its
    /// [`Ink`]s, in [`TileHashes::inks`]. None when no picture was kept, or it was of another size.
    Drew(Rect),
}

/// What an observation asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObserveRequest {
    pub id: u64,
    /// In picture pixels; `None`: the whole picture. Clamped to the picture.
    pub region: Option<Rect>,
    /// The image is the region [`fit`] into this box.
    pub box_width: u16,
    pub box_height: u16,
    /// The pointer, in picture pixels; `None`: no arrow is drawn.
    pub cursor: Option<(u16, u16)>,
    /// A PNG over this comes as a JPEG; one that is over it as a JPEG too is left out
    /// ([`Omitted::MaxBytes`]). At most [`MAX_OBSERVE_BYTES`].
    pub max_bytes: u32,
    /// When the newest frame composed is this one, no image ([`Omitted::Unchanged`]).
    pub unless_frame: Option<u64>,
    /// Rectangles in picture pixels painted over in the image, before it is encoded: the fields a
    /// `type_secret` typed into. At most [`MAX_BLANKS`].
    pub blank: Vec<Rect>,
    /// What a `type_secret` drew in its fields, blanked wherever it is found ([`Ink`]). At most
    /// [`MAX_BLANKS`].
    pub inks: Vec<Ink>,
}

/// The most rectangles an observation blanks, and the most inks; more are ignored.
pub const MAX_BLANKS: usize = 64;

/// The largest block of a field's [`Ink`]: about a character's width and a quarter of a line's
/// height, so that a field drawn over part of the lines above and below it (a terminal's) still has
/// most of its blocks in its own line.
pub const INK_BLOCK: (u16, u16) = (8, 4);
/// The most blocks an [`Ink`] is found by.
pub const MAX_INK_BLOCKS: usize = 1024;
/// The most inks one typing makes.
pub const MAX_INKS: usize = 16;

/// The size of `field`'s blocks: [`INK_BLOCK`], or less in a field smaller than it.
pub fn ink_block(field: Rect) -> (u16, u16) {
    (
        field.width.clamp(1, INK_BLOCK.0),
        field.height.clamp(1, INK_BLOCK.1),
    )
}

/// The top-left corners of `field`'s blocks, row-major: a grid of [`ink_block`]s from its corner,
/// the last column and row moved in to end at its edges. None for an empty field.
pub fn ink_blocks(field: Rect) -> Vec<(u16, u16)> {
    let (bw, bh) = ink_block(field);
    let starts = |from: u16, len: u16, b: u16| -> Vec<u16> {
        if len == 0 {
            return Vec::new();
        }
        let mut v: Vec<u16> = (0..len.div_ceil(b))
            .map(|i| from + (i * b).min(len - b))
            .collect();
        v.dedup();
        v
    };
    let xs = starts(field.x, field.width, bw);
    starts(field.y, field.height, bh)
        .into_iter()
        .flat_map(|y| xs.iter().map(move |&x| (x, y)))
        .collect()
}

/// What a `type_secret` drew, in its field or wherever its keys
/// went: a group of the screen's blocks that the typing changed and that hold something new (not
/// what was on the screen before and only moved, as a terminal's lines do when it scrolls), by
/// their pixels' hashes, so that `salsa frame` finds them wherever they are now, scrolled or
/// moved, and blanks the box they were in ([`Ink::at`]) there. A place is found where at least
/// [`Ink::needs`] of its blocks are, each where it was in the box: the cursor's blocks, which
/// change again, and those that took in a line beside it, which may change too, aren't needed.
///
/// Drawn again in other colours, one for each it had (a terminal's reverse video, its selection),
/// it is found by its blocks' shapes ([`Ink::shapes`]). What is around it as it was drawn
/// ([`Ink::around`]) tells where it is when neither can: selected or drawn again in place (a
/// browser's selection, with other anti-aliasing), its box is blanked wherever that is too. Its
/// `Debug` gives the blocks' count, not their hashes.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ink {
    /// The box of the blocks that changed, in picture pixels where the typing drew them.
    pub at: Rect,
    /// The blocks' size ([`ink_block`] of the picture).
    pub block: (u16, u16),
    /// Each block found by its hash: its corner, from `at`'s, and the hash of its pixels.
    pub blocks: Vec<(u16, u16, u64)>,
    /// The shape of each of `blocks`, in their order: the hash of where each pixel's colour is
    /// the same as the one left of it and the one above it, which colours swapped or changed one
    /// for one keep. Empty for what is around something.
    pub shapes: Vec<u64>,
    /// What was around it on the picture as it was drawn, itself an `Ink` (with none around it):
    /// the picture's blocks on the rows above and below it, the whole width, that no other block
    /// of the picture was the same as. `None` when fewer than two such blocks. Sent without its
    /// own `around` ([`around_wire`]).
    #[serde(with = "around_wire")]
    pub around: Option<Box<Ink>>,
    /// For what is around something: where its rows had blocks of more than one colour, by which
    /// it is in place though none of its blocks is the same ([`Laid`]). `None` for what a typing
    /// drew.
    pub laid: Option<Laid>,
}

/// [`Ink::around`] on the wire: an [`Ink`] with nothing around it and no shapes, so that a
/// message can't nest them. postcard has no depth limit, so a message of nested ones (a `salsa frame` that went
/// wrong) would overflow the edge's stack as it is read.
mod around_wire {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::{Ink, Laid, Rect};

    #[derive(Serialize)]
    struct Sent<'a> {
        at: &'a Rect,
        block: &'a (u16, u16),
        blocks: &'a [(u16, u16, u64)],
        laid: &'a Option<Laid>,
    }

    #[derive(Deserialize)]
    struct Read {
        at: Rect,
        block: (u16, u16),
        blocks: Vec<(u16, u16, u64)>,
        laid: Option<Laid>,
    }

    pub(super) fn serialize<S: Serializer>(
        around: &Option<Box<Ink>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        around
            .as_deref()
            .map(|i| Sent {
                at: &i.at,
                block: &i.block,
                blocks: &i.blocks,
                laid: &i.laid,
            })
            .serialize(s)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Box<Ink>>, D::Error> {
        Ok(Option::<Read>::deserialize(d)?.map(|r| {
            Box::new(Ink {
                at: r.at,
                block: r.block,
                blocks: r.blocks,
                shapes: Vec::new(),
                around: None,
                laid: r.laid,
            })
        }))
    }
}

/// Where the rows around something had blocks of more than one colour ([`Ink::laid`]): its
/// layout, without its pixels. Most of those blocks still of more than one colour, and few others
/// that weren't, and most of the blocks it is found by ([`Ink::blocks`]) still of their marks, it
/// is in place though its pixels changed: selected, or drawn again in other colours. Its `Debug`
/// gives how many were.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Laid {
    /// Its rows, in picture pixels: the blocks within `top` to `bottom`, the whole width.
    pub top: u16,
    pub bottom: u16,
    /// What it is around, whose rows it leaves out.
    pub hole: Rect,
    /// A bit for each of those blocks in [`ink_blocks`] order (of the picture), set when it was of
    /// more than one colour.
    pub bits: Vec<u64>,
    /// For each of the blocks it is found by ([`Ink::blocks`]), in their order, its marks: a bit
    /// for each of its pixels (row by row, at most 32) that stands out from the block's commonest
    /// colour, which a page selected, or drawn again in other colours, keeps and another page's
    /// labels don't. Empty in what was kept before there were marks.
    #[serde(default)]
    pub marks: Vec<u32>,
}

impl std::fmt::Debug for Laid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Laid")
            .field("top", &self.top)
            .field("bottom", &self.bottom)
            .field("hole", &self.hole)
            .field(
                "set",
                &self.bits.iter().map(|b| b.count_ones()).sum::<u32>(),
            )
            .finish()
    }
}

impl std::fmt::Debug for Ink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ink")
            .field("at", &self.at)
            .field("block", &self.block)
            .field("blocks", &self.blocks.len())
            .field("shapes", &self.shapes.len())
            .field("around", &self.around)
            .field("laid", &self.laid)
            .finish()
    }
}

impl Ink {
    /// How many of its blocks a place must have to be where it is: a third of them, rounded up,
    /// and at least two when it has two. A third, so that a short code's two digits found among
    /// other digits aren't it, and what changed beside it since (the cursor that went on, the
    /// lines around it) needn't be.
    pub fn needs(&self) -> usize {
        self.blocks.len().div_ceil(3).max(self.blocks.len().min(2))
    }
}

/// An observation image's format: a PNG, or a JPEG when the PNG was over `max_bytes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImageFormat {
    Png,
    Jpeg,
}

impl ImageFormat {
    /// The format whose signature `bytes` starts with: PNG's eight bytes, or JPEG's SOI and a
    /// marker (`FF D8 FF`).
    pub fn of(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(Self::Jpeg)
        } else {
            None
        }
    }

    /// The format of an image given in base64, from its first characters: PNG's are `iVBORw0KGgo`,
    /// JPEG's `/9j/`.
    pub fn of_base64(data: &str) -> Option<Self> {
        if data.starts_with("iVBORw0KGgo") {
            Some(Self::Png)
        } else if data.starts_with("/9j/") {
            Some(Self::Jpeg)
        } else {
            None
        }
    }

    /// Its media type: `image/png` or `image/jpeg`.
    pub fn media_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
        }
    }
}

/// An observation's image: a PNG (8-bit RGB, not interlaced), or a baseline JPEG (4:2:0) when the
/// PNG was over the request's `max_bytes`. Its `Debug` gives its size, never its bytes.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Image {
    pub width: u16,
    pub height: u16,
    pub format: ImageFormat,
    pub data: Vec<u8>,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Image")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("format", &self.format)
            .field("bytes", &self.data.len())
            .finish()
    }
}

/// Why an observation has no image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Omitted {
    /// The picture hasn't changed since the request's `unless_frame`, which the answer's `frame` is.
    Unchanged,
    /// The image is over the request's `max_bytes` as a PNG and as a JPEG.
    MaxBytes,
}

impl Omitted {
    /// The API's name: `"unchanged"` or `"max_bytes"`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Unchanged => "unchanged",
            Self::MaxBytes => "max_bytes",
        }
    }
}

/// `salsa frame`'s answer to [`ToFrame::Observe`]. Its `Debug` gives the hashes' count.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observation {
    pub id: u64,
    /// The newest `FrameEnd.frame` that changed the picture (0 before any), or the request's
    /// `unless_frame` when nothing has since.
    pub frame: u64,
    /// The picture's size (0 × 0 before there is one).
    pub width: u16,
    pub height: u16,
    /// The region, as clamped; `None`: the whole picture.
    pub region: Option<Rect>,
    /// Milliseconds since `frame` was composed.
    pub age_ms: u32,
    pub image: Option<Image>,
    pub omitted: Option<Omitted>,
    /// The picture's tile hashes at `frame`, row-major: empty without a picture, and
    /// between a `Layout` that resized it and its `FrameEnd` (their grid is still the old size's).
    pub tiles: Vec<u64>,
    /// How the picture's [`CELL`] × [`CELL`] squares look, row-major, all of them whatever the
    /// region: the mean luma of the left half in the high byte, of the right half in the low one.
    /// Empty when `tiles` is.
    pub cells: Vec<u16>,
    /// Where the image has what the request's `inks` drew painted over: the boxes of each where
    /// it was found, in picture pixels, each once. Empty when nothing was painted (no image was
    /// made, [`Omitted::Unchanged`]). At most [`MAX_INKS_PAINTED`].
    pub inks: Vec<Rect>,
}

/// The most boxes of inks an observation paints: each of [`MAX_BLANKS`] inks at its 16 best
/// places and where what was around it is.
pub const MAX_INKS_PAINTED: usize = MAX_BLANKS * 17;

impl std::fmt::Debug for Observation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Observation")
            .field("id", &self.id)
            .field("frame", &self.frame)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("region", &self.region)
            .field("age_ms", &self.age_ms)
            .field("image", &self.image)
            .field("omitted", &self.omitted)
            .field("tiles", &self.tiles.len())
            .field("cells", &self.cells.len())
            .field("inks", &self.inks)
            .finish()
    }
}

/// `salsa frame`'s answer to [`ToFrame::Tiles`]: the picture's tile hashes now, row-major on its
/// grid; empty, and 0 × 0, before there is a picture. Its `Debug` gives the hashes' count.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileHashes {
    pub id: u64,
    /// The newest `FrameEnd.frame` composed.
    pub frame: u64,
    pub width: u16,
    pub height: u16,
    pub hashes: Vec<u64>,
    /// With [`ToFrame::Tiles`]'s [`Typing::Drew`], what the typing drew: at most [`MAX_INKS`].
    pub inks: Vec<Ink>,
    /// With [`Typing::Drew`], what is around the field, as [`Ink::around`] is around an ink: by
    /// it the field is found wherever it is now, whatever it shows (its dots shown as text, its
    /// text selected): in place, moved with its form, or scrolled with its terminal's lines; or
    /// nowhere, gone (the page or the dialog went, the terminal scrolled it off). `None` when
    /// nothing there tells it.
    pub around: Option<Ink>,
    /// The places of each of [`ToFrame::Tiles`]'s `find`, as [`ObserveRequest::inks`] are found:
    /// the offsets from where it was, the most-matched first.
    pub places: Vec<Vec<(i32, i32)>>,
}

impl std::fmt::Debug for TileHashes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TileHashes")
            .field("id", &self.id)
            .field("frame", &self.frame)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("hashes", &self.hashes.len())
            .field("inks", &self.inks)
            .field("around", &self.around)
            .field("places", &self.places)
            .finish()
    }
}

/// The image size of a `width` × `height` picture in a `box_width` × `box_height` box:
/// as it is when it fits, else scaled down to touch the box, keeping its aspect,
/// rounded to the nearest pixel, at least 1.
pub fn fit(width: u32, height: u32, box_width: u32, box_height: u32) -> (u32, u32) {
    let (w, h, bw, bh) = (
        u64::from(width),
        u64::from(height),
        u64::from(box_width),
        u64::from(box_height),
    );
    if w <= bw && h <= bh {
        return (width, height);
    }
    if bw * h <= bh * w {
        (box_width, ((2 * h * bw + w) / (2 * w)).max(1) as u32)
    } else {
        (((2 * w * bh + h) / (2 * h)).max(1) as u32, box_height)
    }
}

/// One axis of an image coordinate `x` (an image `image` pixels long) on a screen `screen` pixels
/// long: the screen pixel under the image pixel's centre. `norm1000` is this with `image` 1000.
pub fn to_screen(x: u32, image: u32, screen: u32) -> u32 {
    let (x, w, s) = (u64::from(x), u64::from(image.max(1)), u64::from(screen));
    ((2 * x + 1) * s / (2 * w)).min(s.saturating_sub(1)) as u32
}

/// One axis of a screen coordinate on an image: the inverse of [`to_screen`].
pub fn to_image(x: u32, screen: u32, image: u32) -> u32 {
    to_screen(x, screen, image)
}

impl std::fmt::Debug for ToFrame {
    // The display messages are pixels: their count and size are enough.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Display(messages) => f
                .debug_struct("Display")
                .field("messages", &messages.len())
                .field("bytes", &messages.iter().map(Vec::len).sum::<usize>())
                .finish(),
            Self::Query { id } => f.debug_struct("Query").field("id", id).finish(),
            Self::Shutdown => f.write_str("Shutdown"),
            Self::Observe(r) => f.debug_tuple("Observe").field(r).finish(),
            Self::Tiles { id, typing, find } => f
                .debug_struct("Tiles")
                .field("id", id)
                .field("typing", typing)
                .field("find", find)
                .finish(),
            Self::Still { id } => f.debug_struct("Still").field("id", id).finish(),
            Self::Exact {
                id,
                rects,
                avoid,
                have,
                budget,
                zstd,
                sure,
            } => f
                .debug_struct("Exact")
                .field("id", id)
                .field("rects", &rects.as_ref().map(Vec::len))
                .field("avoid", &avoid.len())
                .field("have", &have.len())
                .field("budget", budget)
                .field("zstd", zstd)
                .field("sure", sure)
                .finish(),
            Self::Direct { on } => f.debug_struct("Direct").field("on", on).finish(),
            Self::Audit => f.write_str("Audit"),
            Self::Checkpoints => f.write_str("Checkpoints"),
        }
    }
}

/// `salsa frame` → edge. Its `Debug` gives the tile sets' lengths, not their contents.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromFrame {
    /// The answer to `Query{id}`: a JSON object.
    Reply { id: u64, json: String },
    /// Every display frame up to `frame` is composed: sent once a
    /// `ToFrame::Display` batch that holds a `FrameEnd` is applied, with its last
    /// `FrameEnd.frame`, whether or not that picture went to `salsa encode` at once. Sent too,
    /// with the newest frame composed, for a batch that changed the picture outside a frame (a
    /// surface deleted or placed between frames, as Windows deletes its logon screen's before it
    /// draws the desktop): the picture an observation takes is then another.
    ///
    /// With the picture's size after the batch (0 × 0 before there is one), the tiles
    /// the batch changed (bit `i % 8` of byte `i / 8` is tile `i` of that
    /// picture's grid, ⌈cols · rows / 8⌉ bytes; empty when none changed), and how many
    /// Progressive tiles are still refining. `blank`: the picture has a whole 64 × 64
    /// tile and every whole tile has the same hash (one colour): Windows' black or plain screens
    /// while it logs on or reconnects, on which no settle answers settled.
    Done {
        frame: u64,
        width: u16,
        height: u16,
        changed: Vec<u8>,
        refining: u32,
        blank: bool,
    },
    /// The answer to [`ToFrame::Observe`].
    Observation(Observation),
    /// The answer to [`ToFrame::Tiles`].
    Tiles(TileHashes),
    /// The answer to [`ToFrame::Still`].
    Still(Still),
    /// The answer to [`ToFrame::Exact`]: the display frame the picture shows, its parts as PNGs
    /// or as zstd frames, as asked (none before a picture), and the rects the budget didn't
    /// reach.
    Exact {
        id: u64,
        source: u64,
        parts: Vec<(crate::picture::Rect, Vec<u8>)>,
        left: Vec<crate::picture::Rect>,
    },
    /// A small change of a still screen, as it is: the rects that display frame `source`
    /// changed, each a PNG ([`ToFrame::Direct`]). Sent before the frame's `Done`.
    Direct {
        source: u64,
        parts: Vec<(crate::picture::Rect, Vec<u8>)>,
    },
    /// A composed picture shows xrdp's Connection Log window, whole: what xrdp draws, and all it
    /// says, when the host refused the account of a tls target's Client Info PDU. Sent once, at
    /// the first such picture, before its `Done`.
    XrdpLog,
    /// A composed picture is first more than a plain screen (under 95% of its whole tiles alike):
    /// a host drew its desktop, where xrdp's own screen while it logs on is plain. Sent once,
    /// before its `Done`; never for a picture that sent `XrdpLog`.
    Drawn,
    /// A sample of the audit track, after [`ToFrame::Audit`].
    Audit(AuditSample),
    /// One part of a display checkpoint, after [`ToFrame::Checkpoints`]: a `checkpoint` record's
    /// payload (`salsa_rec::checkpoint`), at most [`MAX_CHECKPOINT_PART`] bytes.
    Checkpoint(Vec<u8>),
    /// What the typings drew is found at other places than where it was last found:
    /// the boxes `salsa frame` greys now, between
    /// the agent's screens, as an observation's [`Observation::inks`] has them. The inks it looks
    /// for are those of the last observation with an image, and what a typing drew since
    /// ([`TileHashes::inks`]). Looked for again as the picture changes, at most 10 times a second.
    Greyed { inks: Vec<Rect> },
    /// A composed picture can't be xrdp's own screen: neither its plain screen while it logs on
    /// nor its Connection Log window, whole or in part, which lies inside the screen's top and
    /// left edges with xrdp's one background colour around it. Here those edges have more than
    /// one colour: the host draws a desktop of its own, so its sign-in wasn't refused. Sent once,
    /// before the picture's `Done`; never for a picture that sent `XrdpLog`. A desktop whose
    /// edges are one colour sends only `Drawn`.
    Desktop,
    /// The picture that is about to send `Desktop` stands on display frame `frame`: that frame
    /// redrew the whole output from its own bytes, and nothing drawn before it in the epoch is
    /// needed for it or for what follows (`salsa frame`'s `standing`). `lead`: the display
    /// messages, encoded, that go at that frame's start in the place of what was drawn before
    /// it (a Progressive surface's band layout, which draws nothing). Sent just before that
    /// `Desktop`, and only when the picture does.
    Whole { frame: u64, lead: Vec<Vec<u8>> },
}

/// The largest checkpoint part `salsa frame` sends: a record's largest payload
/// (`salsa_rec::MAX_RECORD`).
pub const MAX_CHECKPOINT_PART: usize = 1_048_640;

impl std::fmt::Debug for FromFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Reply { id, json } => f
                .debug_struct("Reply")
                .field("id", id)
                .field("json", json)
                .finish(),
            Self::Done {
                frame,
                width,
                height,
                changed,
                refining,
                blank,
            } => f
                .debug_struct("Done")
                .field("frame", frame)
                .field("width", width)
                .field("height", height)
                .field("changed", &changed.len())
                .field("refining", refining)
                .field("blank", blank)
                .finish(),
            Self::Observation(o) => f.debug_tuple("Observation").field(o).finish(),
            Self::Tiles(t) => f.debug_tuple("Tiles").field(t).finish(),
            Self::Still(s) => f.debug_tuple("Still").field(s).finish(),
            Self::Direct { source, parts } => f
                .debug_struct("Direct")
                .field("source", source)
                .field("parts", &parts.len())
                .field("bytes", &parts.iter().map(|p| p.1.len()).sum::<usize>())
                .finish(),
            Self::Exact {
                id,
                source,
                parts,
                left,
            } => f
                .debug_struct("Exact")
                .field("id", id)
                .field("source", source)
                .field("parts", &parts.len())
                .field("bytes", &parts.iter().map(|p| p.1.len()).sum::<usize>())
                .field("left", &left.len())
                .finish(),
            Self::XrdpLog => f.write_str("XrdpLog"),
            Self::Drawn => f.write_str("Drawn"),
            Self::Audit(a) => f.debug_tuple("Audit").field(a).finish(),
            Self::Checkpoint(p) => f
                .debug_struct("Checkpoint")
                .field("bytes", &p.len())
                .finish(),
            Self::Greyed { inks } => f.debug_struct("Greyed").field("inks", inks).finish(),
            Self::Desktop => f.write_str("Desktop"),
            Self::Whole { frame, lead } => f
                .debug_struct("Whole")
                .field("frame", frame)
                .field("lead", &lead.len())
                .finish(),
        }
    }
}

impl Message for ToFrame {}
impl Message for FromFrame {}

#[cfg(test)]
mod tests {
    use super::*;

    /// A field's blocks cover it, the last moved in.
    #[test]
    fn a_fields_blocks_cover_it() {
        let field = Rect {
            x: 100,
            y: 50,
            width: 20,
            height: 14,
        };
        assert_eq!(ink_block(field), (8, 4));
        let corners = ink_blocks(field);
        assert_eq!(corners.len(), 3 * 4);
        assert_eq!(corners[..4], [(100, 50), (108, 50), (112, 50), (100, 54)]);
        assert_eq!(corners[11], (112, 60));
        let narrow = Rect {
            x: 0,
            y: 0,
            width: 3,
            height: 2,
        };
        assert_eq!(ink_block(narrow), (3, 2));
        assert_eq!(ink_blocks(narrow), [(0, 0)]);
        assert!(ink_blocks(Rect { width: 0, ..narrow }).is_empty());
    }

    #[test]
    fn fit_and_maps_round_as_specified() {
        // The default box.
        assert_eq!(fit(1920, 1080, 1366, 768), (1365, 768));
        // Within the box: unchanged, whatever its shape.
        assert_eq!(fit(1024, 768, 1366, 768), (1024, 768));
        assert_eq!(fit(1366, 768, 1366, 768), (1366, 768));
        assert_eq!(fit(200, 700, 1366, 768), (200, 700));
        // Wide: the width touches the box.
        assert_eq!(fit(4000, 1000, 2000, 2000), (2000, 500));
        assert_eq!(fit(3000, 1000, 1366, 768), (1366, 455));
        assert_eq!(fit(8192, 1, 200, 200), (200, 1));
        // Tall: the height touches the box.
        assert_eq!(fit(1000, 3000, 1366, 768), (256, 768));
        assert_eq!(fit(1, 8192, 200, 200), (1, 200));
        assert_eq!(fit(1920, 1080, 800, 600), (800, 450));
        // Stills, into STILL_BOX.
        assert_eq!(fit(1920, 1080, 1280, 720), (1280, 720));
        assert_eq!(fit(1024, 768, 1280, 720), (960, 720));
        assert_eq!(fit(800, 600, 1280, 720), (800, 600));

        // To the screen: the pixel under the image pixel's centre, within the screen.
        assert_eq!(to_screen(0, 1365, 1920), 0);
        assert_eq!(to_screen(683, 1365, 1920), 961);
        assert_eq!(to_screen(682, 1365, 1920), 960);
        assert_eq!(to_screen(1364, 1365, 1920), 1919);
        assert_eq!(to_screen(767, 768, 1080), 1079);
        assert_eq!(to_screen(5, 1024, 1024), 5);
        // norm1000.
        assert_eq!(to_screen(0, 1000, 1920), 0);
        assert_eq!(to_screen(500, 1000, 1920), 960);
        assert_eq!(to_screen(999, 1000, 1920), 1919);
        assert_eq!(to_screen(999, 1000, 768), 767);
        // To the image.
        assert_eq!(to_image(0, 1920, 1365), 0);
        assert_eq!(to_image(960, 1920, 1365), 682);
        assert_eq!(to_image(1919, 1920, 1365), 1364);
        assert_eq!(to_image(1079, 1080, 768), 767);

        // Image → screen → image comes back, for every x of a scaled image.
        for (w, s) in [
            (1365, 1920),
            (768, 1080),
            (450, 1080),
            (800, 1920),
            (1000, 1024),
            (7, 8191),
        ] {
            for x in 0..w {
                let xs = to_screen(x, w, s);
                assert!(xs < s);
                assert_eq!(to_image(xs, s, w), x, "{x} in {w} on {s}");
            }
        }
    }
}
