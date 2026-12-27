//! Video-channel messages (`video/0`, channel 17): the gateway's video stream of a
//! desktop session (AV1, or H.264 from a server built with it), which the browser decodes with
//! WebCodecs, and stills (JPEGs, type
//! 3) for joiners, slow watchers, `stills` watchers and watchers over the frame budget. Server →
//! client only. The codec checks each field's range; the video rules (README §6c) are the
//! receiver's.

use crate::DecodeError;
use crate::display::side;
use crate::message::{self, MessageWriter, put, read_message, required};

/// Video message type numbers.
pub mod msg_type {
    pub const VIDEO_CONFIG: u64 = 1;
    pub const VIDEO_FRAME: u64 = 2;
    pub const STILL: u64 = 3;
    pub const EXACT: u64 = 4;
    pub const SCREEN: u64 = 5;
}

/// The largest `VideoConfig.width` and `height`, as a display surface's.
pub const MAX_VIDEO_SIDE: u16 = crate::display::MAX_SIDE;

/// Starts a stream: the decoder's codec, the surface's size, and the picture's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoConfig {
    /// Tag 1: the WebCodecs codec string ([`valid_codec`]): AV1's `av01.P.LLT.DD`, VP9's
    /// `vp09.PP.LL.DD`, or H.264's `avc1.` and six lowercase hex digits.
    pub codec: String,
    /// Tags 2 and 3: the desktop's surface size, each 1–[`MAX_VIDEO_SIDE`].
    pub width: u16,
    pub height: u16,
    /// Tags 4 and 5: the decoded picture's size, 1–`width` and 1–`height`. Its top-left
    /// `picture_width × picture_height` pixels are drawn over the whole surface.
    pub picture_width: u16,
    pub picture_height: u16,
    /// Tag 6: how the stream's YUV maps to RGB. Absent means
    /// [`VideoColor::Bt709Full`], and the canonical encoding writes it only when it is another.
    pub color: VideoColor,
}

/// A V stream's colour: what the decoder is configured with, whatever the
/// stream's VUI says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum VideoColor {
    /// `bt709-full`: primaries BT.709, transfer sRGB, matrix BT.709, full range: `salsa encode`'s.
    #[default]
    Bt709Full,
    /// `bt601-limited`: primaries BT.709, transfer sRGB, matrix SMPTE 170M (BT.601's), limited
    /// range: NVENC's conversion of RGB input, and the GPU broker's software stand-in's.
    Bt601Limited,
}

impl VideoColor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bt709Full => "bt709-full",
            Self::Bt601Limited => "bt601-limited",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "bt709-full" => Some(Self::Bt709Full),
            "bt601-limited" => Some(Self::Bt601Limited),
            _ => None,
        }
    }
}

impl VideoConfig {
    /// Whether every field is in range, and the picture no larger than the surface.
    pub fn valid(&self) -> bool {
        let sides = [
            self.width,
            self.height,
            self.picture_width,
            self.picture_height,
        ];
        valid_codec(&self.codec)
            && sides.iter().all(|s| (1..=MAX_VIDEO_SIDE).contains(s))
            && self.picture_width <= self.width
            && self.picture_height <= self.height
    }
}

/// One access unit.
#[derive(Clone, PartialEq, Eq)]
pub struct VideoFrame {
    /// Tag 1: at least 1, counting from 1 per session across configs.
    pub frame: u64,
    /// Tag 2: a key frame, which a decoder can start at: it begins with the stream's headers (an
    /// AV1 sequence header; an H.264 IDR's SPS and PPS).
    pub key: bool,
    /// Tag 3: the same picture encoded again at a higher quality, with no new content.
    pub refine: bool,
    /// Tag 4: one access unit of the config's codec, non-empty: an AV1 temporal unit (its OBUs,
    /// each with its size, and no temporal delimiter needed), a VP9 frame, or an H.264 access unit
    /// in Annex B form.
    pub data: Vec<u8>,
    /// Tag 5, optional, at least 1: a droppable access unit on a frame stream of its own (README
    /// §3a): the frame it follows, which a client decodes it right after or not at all.
    pub after: Option<u64>,
    /// Tag 6, optional: the parts of the picture this access unit codes, 1 to [`MAX_CODED`]
    /// rects of picture pixels (x, y, width, height; each side at least 1). Everywhere else it
    /// decodes to what the access unit before it does, so a client that drew that one draws
    /// these alone, and what it drew of an `Exact` elsewhere stays. Without it: the whole
    /// picture.
    pub coded: Option<Vec<[u16; 4]>>,
}

/// The most rects a [`VideoFrame`]'s `coded` names.
pub const MAX_CODED: usize = 64;

/// A part of the desktop's picture as it is, pixel for pixel: `width` × `height` at (`x`, `y`)
/// of the surface, as a PNG or (`zstd`) as one zstd frame of its pixels, drawn over the video's
/// picture there. Sent while the screen is
/// still, to a viewer whose `Open` or `Resume` said `exact`, on a stream whose picture is the
/// surface's size; the video goes on from its own picture, and a later `VideoFrame` draws over it
/// where it is `coded`.
#[derive(Clone, PartialEq, Eq)]
pub struct Exact {
    /// Tags 1 to 4: the part, each side 1–[`MAX_VIDEO_SIDE`].
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
    /// Tag 5, non-empty: a PNG of that size, 8 bits, RGB or a palette's; or, with `zstd`, one
    /// zstd frame whose content is the part's pixels, `width` × `height` × 4 bytes of R, G, B
    /// and 255, rows top to bottom (a `zstd-raw` payload, README §6: the frame states its
    /// content size, and asks for no window over 1 MiB).
    pub data: Vec<u8>,
    /// Tag 6, when true: the part shows what the screen changed to (a small change sent as it
    /// is, with no `VideoFrame` of it), not the stream's own picture made exact. A client counts
    /// its drawing as a picture presented, as it does a `VideoFrame` that is no refinement.
    pub fresh: bool,
    /// Tag 7, when true: `data` is a zstd frame, not a PNG. Only to a client whose `Hello` said
    /// `exact_zstd`.
    pub zstd: bool,
}

/// The most tiles a [`Screen`] has.
pub const MAX_SCREEN_TILES: usize = 4096;

/// The desktop's whole picture as it is, pixel for pixel, ahead of its stream's first
/// `VideoFrame`: the surface in tiles, each one zstd frame of its pixels (rows top to bottom,
/// each R, G, B, A: the display channel's zstd-raw, README §6b). Sent after a `VideoConfig`, to
/// a viewer whose `Hello` said `screen`, where the picture's bytes cost the link less than the
/// wait for the key frame's encoding; the stream's key frame follows and draws over it.
#[derive(Clone, PartialEq, Eq)]
pub struct Screen {
    /// Tags 1 and 2: the surface's size, each 1–[`MAX_VIDEO_SIDE`]: its `VideoConfig`'s.
    pub width: u16,
    pub height: u16,
    /// Tag 3: the tiles, 1 to [`MAX_SCREEN_TILES`], each inside the surface with sides of at
    /// least 1 and at least one byte of `data`.
    pub tiles: Vec<ScreenTile>,
    /// Tag 4: the tiles' zstd frames one after another, in the tiles' order: as many bytes as
    /// the tiles say.
    pub data: Vec<u8>,
}

/// One tile of a [`Screen`]: its rect of the surface, and how many of `data`'s bytes are its.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenTile {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
    pub bytes: u32,
}

impl Screen {
    /// The cross-field rules: every tile inside the surface, and `data` as long as they say.
    pub fn valid(&self) -> bool {
        let inside = |t: &ScreenTile| {
            t.width >= 1
                && t.height >= 1
                && t.bytes >= 1
                && u32::from(t.x) + u32::from(t.width) <= u32::from(self.width)
                && u32::from(t.y) + u32::from(t.height) <= u32::from(self.height)
        };
        let bytes: u64 = self.tiles.iter().map(|t| u64::from(t.bytes)).sum();
        (1..=MAX_SCREEN_TILES).contains(&self.tiles.len())
            && self.tiles.iter().all(inside)
            && bytes == self.data.len() as u64
    }
}

impl std::fmt::Debug for Screen {
    // The data is pixels: its length is enough.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Screen")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("tiles", &self.tiles.len())
            .field("data_len", &self.data.len())
            .finish()
    }
}

impl std::fmt::Debug for Exact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Exact")
            .field("x", &self.x)
            .field("y", &self.y)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("data_len", &self.data.len())
            .field("fresh", &self.fresh)
            .field("zstd", &self.zstd)
            .finish()
    }
}

impl std::fmt::Debug for VideoFrame {
    // The data is an encoded picture: its length is enough.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoFrame")
            .field("frame", &self.frame)
            .field("key", &self.key)
            .field("refine", &self.refine)
            .field("data_len", &self.data.len())
            .field("after", &self.after)
            .field("coded", &self.coded)
            .finish()
    }
}

/// Why a [`Still`] was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StillReason {
    /// The slot waits for its rung's key frame after a `Join`, `Resume` or return from `away`.
    Join,
    /// The slot fell behind on the watch rung and rejoins.
    Behind,
    /// The slot's egress is `stills`.
    Stills,
    /// The watch rung is off under the frame budget.
    Budget,
}

impl StillReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Join => "join",
            Self::Behind => "behind",
            Self::Stills => "stills",
            Self::Budget => "budget",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "join" => Some(Self::Join),
            "behind" => Some(Self::Behind),
            "stills" => Some(Self::Stills),
            "budget" => Some(Self::Budget),
            _ => None,
        }
    }
}

/// A JPEG of the whole desktop, drawn over the whole surface. A still ends the video
/// stream for the client: the next `VideoFrame` comes after a new `VideoConfig` (rule 5).
#[derive(Clone, PartialEq, Eq)]
pub struct Still {
    /// Tag 1: the display frame it shows.
    pub source: u64,
    /// Tags 2 and 3: the image's size, each 1–[`MAX_VIDEO_SIDE`].
    pub width: u16,
    pub height: u16,
    /// Tags 4 and 5: the desktop's surface size, each 1–[`MAX_VIDEO_SIDE`] and at least the
    /// image's.
    pub surface_width: u16,
    pub surface_height: u16,
    /// Tag 6.
    pub reason: StillReason,
    /// Tag 7: a JPEG, non-empty.
    pub data: Vec<u8>,
}

impl Still {
    /// Whether every side is in range, and the image no larger than the surface.
    pub fn valid(&self) -> bool {
        let sides = [
            self.width,
            self.height,
            self.surface_width,
            self.surface_height,
        ];
        sides.iter().all(|s| (1..=MAX_VIDEO_SIDE).contains(s))
            && self.width <= self.surface_width
            && self.height <= self.surface_height
            && !self.data.is_empty()
    }
}

impl std::fmt::Debug for Still {
    // The data is an image: its length is enough.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Still")
            .field("source", &self.source)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("surface_width", &self.surface_width)
            .field("surface_height", &self.surface_height)
            .field("reason", &self.reason)
            .field("data_len", &self.data.len())
            .finish()
    }
}

/// A video message. Every field is required.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoMessage {
    VideoConfig(VideoConfig),
    VideoFrame(VideoFrame),
    Still(Still),
    Exact(Exact),
    Screen(Screen),
}

impl VideoMessage {
    pub fn msg_type(&self) -> u64 {
        match self {
            Self::VideoConfig(_) => msg_type::VIDEO_CONFIG,
            Self::VideoFrame(_) => msg_type::VIDEO_FRAME,
            Self::Still(_) => msg_type::STILL,
            Self::Exact(_) => msg_type::EXACT,
            Self::Screen(_) => msg_type::SCREEN,
        }
    }

    /// The message's name, as in the spec and the golden vectors.
    pub fn name(&self) -> &'static str {
        match self {
            Self::VideoConfig(_) => "VideoConfig",
            Self::VideoFrame(_) => "VideoFrame",
            Self::Still(_) => "Still",
            Self::Exact(_) => "Exact",
            Self::Screen(_) => "Screen",
        }
    }

    /// The canonical payload.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = MessageWriter::new(self.msg_type());
        match self {
            Self::VideoConfig(c) => {
                w.string(1, &c.codec)
                    .uint(2, c.width.into())
                    .uint(3, c.height.into())
                    .uint(4, c.picture_width.into())
                    .uint(5, c.picture_height.into());
                if c.color != VideoColor::Bt709Full {
                    w.string(6, c.color.as_str());
                }
            }
            Self::VideoFrame(f) => {
                w.uint(1, f.frame)
                    .bool(2, f.key)
                    .bool(3, f.refine)
                    .bytes(4, &f.data);
                if let Some(after) = f.after {
                    w.uint(5, after);
                }
                if let Some(coded) = &f.coded {
                    let packed: Vec<u8> = (coded.iter().flatten())
                        .flat_map(|side| side.to_be_bytes())
                        .collect();
                    w.bytes(6, &packed);
                }
            }
            Self::Exact(e) => {
                w.uint(1, e.x.into())
                    .uint(2, e.y.into())
                    .uint(3, e.width.into())
                    .uint(4, e.height.into())
                    .bytes(5, &e.data);
                if e.fresh {
                    w.bool(6, true);
                }
                if e.zstd {
                    w.bool(7, true);
                }
            }
            Self::Screen(s) => {
                let tiles: Vec<u64> = (s.tiles.iter())
                    .flat_map(|t| {
                        [
                            t.x.into(),
                            t.y.into(),
                            t.width.into(),
                            t.height.into(),
                            t.bytes.into(),
                        ]
                    })
                    .collect();
                w.uint(1, s.width.into())
                    .uint(2, s.height.into())
                    .uints(3, &tiles)
                    .bytes(4, &s.data);
            }
            Self::Still(s) => {
                w.uint(1, s.source)
                    .uint(2, s.width.into())
                    .uint(3, s.height.into())
                    .uint(4, s.surface_width.into())
                    .uint(5, s.surface_height.into())
                    .string(6, s.reason.as_str())
                    .bytes(7, &s.data);
            }
        }
        w.finish()
    }

    pub fn decode(payload: &[u8]) -> Result<Self, DecodeError> {
        let (ty, fields) = read_message(payload)?;
        match ty {
            msg_type::VIDEO_CONFIG => {
                let (mut codec, mut width, mut height) = (None, None, None);
                let (mut picture_width, mut picture_height) = (None, None);
                let mut color = None;
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut codec, raw, |raw| {
                            let codec = message::string(raw)?;
                            if valid_codec(&codec) {
                                Ok(codec)
                            } else {
                                Err(DecodeError::InvalidValue)
                            }
                        })?,
                        2 => put(&mut width, raw, side)?,
                        3 => put(&mut height, raw, side)?,
                        4 => put(&mut picture_width, raw, side)?,
                        5 => put(&mut picture_height, raw, side)?,
                        6 => put(&mut color, raw, |raw| {
                            VideoColor::parse(&message::string(raw)?)
                                .ok_or(DecodeError::InvalidValue)
                        })?,
                        _ => {}
                    }
                }
                let config = VideoConfig {
                    codec: required(codec)?,
                    width: required(width)?,
                    height: required(height)?,
                    picture_width: required(picture_width)?,
                    picture_height: required(picture_height)?,
                    color: color.unwrap_or_default(),
                };
                // The cross-field rule, after missing_field.
                if !config.valid() {
                    return Err(DecodeError::InvalidValue);
                }
                Ok(Self::VideoConfig(config))
            }
            msg_type::VIDEO_FRAME => {
                let (mut frame, mut key, mut refine, mut data) = (None, None, None, None);
                let mut after = None;
                let mut coded = None;
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut frame, raw, message::positive)?,
                        2 => put(&mut key, raw, message::bool)?,
                        3 => put(&mut refine, raw, message::bool)?,
                        4 => put(&mut data, raw, |raw| {
                            if raw.is_empty() {
                                return Err(DecodeError::InvalidValue);
                            }
                            message::bytes(raw)
                        })?,
                        5 => put(&mut after, raw, message::positive)?,
                        6 => put(&mut coded, raw, |raw| {
                            let packed = message::bytes(raw)?;
                            let (eights, rest) = packed.as_chunks::<8>();
                            let rects: Vec<[u16; 4]> = eights
                                .iter()
                                .map(|r| [0, 2, 4, 6].map(|i| u16::from_be_bytes([r[i], r[i + 1]])))
                                .collect();
                            let whole = rest.is_empty();
                            let sized = rects.iter().all(|r| r[2] >= 1 && r[3] >= 1);
                            if !whole || !sized || !(1..=MAX_CODED).contains(&rects.len()) {
                                return Err(DecodeError::InvalidValue);
                            }
                            Ok(rects)
                        })?,
                        _ => {}
                    }
                }
                Ok(Self::VideoFrame(VideoFrame {
                    frame: required(frame)?,
                    key: required(key)?,
                    refine: required(refine)?,
                    data: required(data)?,
                    after,
                    coded,
                }))
            }
            msg_type::STILL => {
                let (mut source, mut width, mut height) = (None, None, None);
                let (mut surface_width, mut surface_height) = (None, None);
                let (mut reason, mut data) = (None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut source, raw, message::uint)?,
                        2 => put(&mut width, raw, side)?,
                        3 => put(&mut height, raw, side)?,
                        4 => put(&mut surface_width, raw, side)?,
                        5 => put(&mut surface_height, raw, side)?,
                        6 => put(&mut reason, raw, |raw| {
                            StillReason::parse(&message::string(raw)?)
                                .ok_or(DecodeError::InvalidValue)
                        })?,
                        7 => put(&mut data, raw, |raw| {
                            if raw.is_empty() {
                                return Err(DecodeError::InvalidValue);
                            }
                            message::bytes(raw)
                        })?,
                        _ => {}
                    }
                }
                let still = Still {
                    source: required(source)?,
                    width: required(width)?,
                    height: required(height)?,
                    surface_width: required(surface_width)?,
                    surface_height: required(surface_height)?,
                    reason: required(reason)?,
                    data: required(data)?,
                };
                // The surface rules, after missing_field.
                if !still.valid() {
                    return Err(DecodeError::InvalidValue);
                }
                Ok(Self::Still(still))
            }
            msg_type::EXACT => {
                let (mut x, mut y, mut width, mut height, mut data) =
                    (None, None, None, None, None);
                let (mut fresh, mut zstd) = (None, None);
                let place = |raw: &[u8]| -> Result<u16, DecodeError> {
                    u16::try_from(message::uint(raw)?)
                        .ok()
                        .filter(|v| *v < MAX_VIDEO_SIDE)
                        .ok_or(DecodeError::InvalidValue)
                };
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut x, raw, place)?,
                        2 => put(&mut y, raw, place)?,
                        3 => put(&mut width, raw, side)?,
                        4 => put(&mut height, raw, side)?,
                        5 => put(&mut data, raw, |raw| {
                            if raw.is_empty() {
                                return Err(DecodeError::InvalidValue);
                            }
                            message::bytes(raw)
                        })?,
                        6 => put(&mut fresh, raw, message::bool)?,
                        7 => put(&mut zstd, raw, message::bool)?,
                        _ => {}
                    }
                }
                Ok(Self::Exact(Exact {
                    x: required(x)?,
                    y: required(y)?,
                    width: required(width)?,
                    height: required(height)?,
                    data: required(data)?,
                    fresh: fresh.unwrap_or(false),
                    zstd: zstd.unwrap_or(false),
                }))
            }
            msg_type::SCREEN => {
                let (mut width, mut height, mut tiles, mut data) = (None, None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut width, raw, side)?,
                        2 => put(&mut height, raw, side)?,
                        3 => put(&mut tiles, raw, |raw| {
                            let values = message::uints(raw)?;
                            let (fives, rest) = values.as_chunks::<5>();
                            if !rest.is_empty() {
                                return Err(DecodeError::InvalidValue);
                            }
                            let side = |v: u64| u16::try_from(v).ok();
                            fives
                                .iter()
                                .map(|t| {
                                    Some(ScreenTile {
                                        x: side(t[0])?,
                                        y: side(t[1])?,
                                        width: side(t[2])?,
                                        height: side(t[3])?,
                                        bytes: u32::try_from(t[4]).ok()?,
                                    })
                                })
                                .collect::<Option<Vec<_>>>()
                                .ok_or(DecodeError::InvalidValue)
                        })?,
                        4 => put(&mut data, raw, message::bytes)?,
                        _ => {}
                    }
                }
                let screen = Screen {
                    width: required(width)?,
                    height: required(height)?,
                    tiles: required(tiles)?,
                    data: required(data)?,
                };
                // The cross-field rules, after missing_field.
                if !screen.valid() {
                    return Err(DecodeError::InvalidValue);
                }
                Ok(Self::Screen(screen))
            }
            _ => Err(DecodeError::UnknownMessageType),
        }
    }
}

/// A codec the gateway's video stream may be, as a viewer names what it decodes
/// (`Open.video`, `Join.video` and `Resume.video`), in the server's order of choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VideoCodec {
    /// `av1`: AV1, Main profile, 8 bits, 4:2:0.
    Av1,
    /// `vp9`: VP9, profile 0.
    Vp9,
    /// `h264`: H.264, which only a server built with its encoder makes.
    H264,
}

impl VideoCodec {
    pub const ALL: [VideoCodec; 3] = [Self::Av1, Self::Vp9, Self::H264];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Av1 => "av1",
            Self::Vp9 => "vp9",
            Self::H264 => "h264",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == s)
    }

    /// The codec of a valid `VideoConfig.codec` string.
    pub fn of(codec: &str) -> Option<Self> {
        if !valid_codec(codec) {
            return None;
        }
        match &codec[..4] {
            "av01" => Some(Self::Av1),
            "vp09" => Some(Self::Vp9),
            _ => Some(Self::H264),
        }
    }

    fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// The codecs a viewer decodes with WebCodecs: `video` on `Open`, `Join` and `Resume`, a list of
/// [`VideoCodec`] names in [`VideoCodec::ALL`]'s order, none twice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct VideoCodecs(u8);

impl VideoCodecs {
    /// What a viewer that sends no `video` is taken to decode: H.264 alone, which is what a
    /// client older than the field probed before it asked for V.
    pub const LEGACY: Self = Self(1 << VideoCodec::H264 as u8);

    /// Every codec.
    pub const ALL: Self = Self(0b111);

    pub fn of(codecs: &[VideoCodec]) -> Self {
        Self(codecs.iter().fold(0, |bits, c| bits | c.bit()))
    }

    pub fn contains(self, codec: VideoCodec) -> bool {
        self.0 & codec.bit() != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Its codecs, in [`VideoCodec::ALL`]'s order.
    pub fn iter(self) -> impl Iterator<Item = VideoCodec> {
        VideoCodec::ALL
            .into_iter()
            .filter(move |c| self.contains(*c))
    }

    /// The canonical field: each codec's name, in order.
    pub fn names(self) -> Vec<String> {
        self.iter().map(|c| c.as_str().to_owned()).collect()
    }

    /// From a decoded field: every name a [`VideoCodec`]'s, in order, none twice.
    pub fn from_names(names: &[String]) -> Option<Self> {
        let mut last = None;
        let mut bits = 0;
        for name in names {
            let codec = VideoCodec::parse(name)?;
            if last.is_some_and(|l| l >= codec) {
                return None;
            }
            last = Some(codec);
            bits |= codec.bit();
        }
        Some(Self(bits))
    }
}

/// A `VideoConfig.codec`, as WebCodecs takes it:
/// - AV1: `av01.P.LLT.DD`, the profile (0–2), the level's index (two digits, 00–31), the tier
///   (`M` or `H`) and the bit depth (`08`, `10` or `12`);
/// - VP9: `vp09.PP.LL.DD`, the profile (00–03), the level (two digits) and the bit depth;
/// - H.264: `avc1.` followed by exactly six lowercase hex digits (the SPS's `profile_idc`,
///   constraint flags and `level_idc`).
pub fn valid_codec(codec: &str) -> bool {
    let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    let depth = |s: &str| matches!(s, "08" | "10" | "12");
    if let Some(hex) = codec.strip_prefix("avc1.") {
        return hex.len() == 6 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    }
    let parts: Vec<&str> = codec.split('.').collect();
    match parts[..] {
        ["av01", profile, level, bits] => {
            matches!(profile, "0" | "1" | "2")
                && level.is_ascii()
                && level.len() == 3
                && digits(&level[..2], 2)
                && level[..2] <= *"31"
                && matches!(&level[2..], "M" | "H")
                && depth(bits)
        }
        ["vp09", profile, level, bits] => {
            matches!(profile, "00" | "01" | "02" | "03") && digits(level, 2) && depth(bits)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(codec: &str, size: (u64, u64), picture: (u64, u64)) -> Vec<u8> {
        MessageWriter::new(msg_type::VIDEO_CONFIG)
            .string(1, codec)
            .uint(2, size.0)
            .uint(3, size.1)
            .uint(4, picture.0)
            .uint(5, picture.1)
            .finish()
    }

    #[test]
    fn codec_strings() {
        for good in [
            "avc1.42c028",
            "av01.0.05M.08",
            "av01.0.31H.10",
            "av01.2.00M.12",
            "vp09.00.31.08",
        ] {
            assert!(valid_codec(good), "{good}");
        }
        for bad in [
            "av01.0.05M",
            "av01.3.05M.08",
            "av01.0.5M.08",
            "av01.0.32M.08",
            "av01.0.05L.08",
            "av01.0.05M.8",
            "av01.0.05M.08.1",
            "AV01.0.05M.08",
            "vp09.0.31.08",
            "vp09.04.31.08",
            "vp09.00.3.08",
            "vp09.00.31.09",
            "vp8",
            "hev1.1.6.L93.B0",
            "",
            "av01",
            "av01.0.\u{20ac}.08",
        ] {
            assert!(!valid_codec(bad), "{bad}");
        }
        assert_eq!(VideoCodec::of("av01.0.05M.08"), Some(VideoCodec::Av1));
        assert_eq!(VideoCodec::of("vp09.00.31.08"), Some(VideoCodec::Vp9));
        assert_eq!(VideoCodec::of("avc1.42c028"), Some(VideoCodec::H264));
        assert_eq!(VideoCodec::of("avc1.42C028"), None);
    }

    #[test]
    fn codec_lists() {
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let both = VideoCodecs::from_names(&names(&["av1", "h264"])).unwrap();
        assert!(both.contains(VideoCodec::Av1) && both.contains(VideoCodec::H264));
        assert!(!both.contains(VideoCodec::Vp9));
        assert_eq!(both.names(), names(&["av1", "h264"]));
        assert_eq!(both, VideoCodecs::of(&[VideoCodec::H264, VideoCodec::Av1]));
        assert!(VideoCodecs::from_names(&[]).unwrap().is_empty());
        assert_eq!(VideoCodecs::LEGACY.names(), names(&["h264"]));
        for bad in [&["h264", "av1"][..], &["av1", "av1"], &["hevc"], &["AV1"]] {
            assert_eq!(VideoCodecs::from_names(&names(bad)), None, "{bad:?}");
        }
    }

    #[test]
    fn config_rules() {
        assert!(VideoMessage::decode(&config("avc1.42c028", (8192, 1), (8192, 1))).is_ok());
        assert!(VideoMessage::decode(&config("av01.0.05M.08", (2, 2), (2, 2))).is_ok());
        for bad in [
            config("avc1.42C028", (2, 2), (2, 2)),
            config("avc1.42c02", (2, 2), (2, 2)),
            config("avc1.42c0288", (2, 2), (2, 2)),
            config("vp09.42c028", (2, 2), (2, 2)),
            config("avc1.42c028", (0, 2), (1, 2)),
            config("avc1.42c028", (8193, 2), (2, 2)),
            config("avc1.42c028", (2, 2), (3, 2)),
            config("avc1.42c028", (2, 2), (2, 3)),
            config("avc1.42c028", (2, 2), (0, 2)),
        ] {
            assert_eq!(VideoMessage::decode(&bad), Err(DecodeError::InvalidValue));
        }
        // missing_field comes before the cross-field rule.
        let missing = MessageWriter::new(msg_type::VIDEO_CONFIG)
            .string(1, "avc1.42c028")
            .uint(2, 2)
            .uint(3, 2)
            .uint(4, 3)
            .finish();
        assert_eq!(
            VideoMessage::decode(&missing),
            Err(DecodeError::MissingField)
        );
    }

    #[test]
    fn video_config_color_is_tag_6_and_defaults_to_bt709_full() {
        let base = || {
            let mut w = MessageWriter::new(msg_type::VIDEO_CONFIG);
            w.string(1, "avc1.640028")
                .uint(2, 1920)
                .uint(3, 1080)
                .uint(4, 1920)
                .uint(5, 1080);
            w
        };
        let decoded = |payload: &[u8]| match VideoMessage::decode(payload) {
            Ok(VideoMessage::VideoConfig(c)) => Ok(c),
            other => Err(other),
        };
        // Absent: BT.709 at full range.
        let plain = decoded(&base().finish()).expect("valid");
        assert_eq!(plain.color, VideoColor::Bt709Full);
        // The canonical encoding leaves bt709-full out, so earlier payloads are unchanged.
        assert_eq!(
            VideoMessage::VideoConfig(plain.clone()).encode(),
            base().finish()
        );
        // Written out, either value decodes.
        for color in [VideoColor::Bt709Full, VideoColor::Bt601Limited] {
            let payload = base().string(6, color.as_str()).finish();
            assert_eq!(decoded(&payload).expect("valid").color, color);
        }
        // bt601-limited is tag 6, a string, and round-trips.
        let limited = VideoConfig {
            color: VideoColor::Bt601Limited,
            ..plain
        };
        let payload = VideoMessage::VideoConfig(limited.clone()).encode();
        assert_eq!(payload, base().string(6, "bt601-limited").finish());
        assert_eq!(decoded(&payload).expect("valid"), limited);
        // Any other value is invalid.
        for bad in ["bt2020", "BT601-LIMITED", ""] {
            assert_eq!(
                VideoMessage::decode(&base().string(6, bad).finish()),
                Err(DecodeError::InvalidValue)
            );
        }
        assert_eq!(VideoColor::parse("bt709-full"), Some(VideoColor::Bt709Full));
    }

    #[test]
    fn an_exact_says_fresh_in_tag_6_and_only_when_it_is() {
        let exact = |fresh| Exact {
            x: 8,
            y: 16,
            width: 4,
            height: 11,
            data: vec![0x89, 0x50],
            fresh,
            zstd: false,
        };
        let (plain, fresh) = (
            VideoMessage::Exact(exact(false)).encode(),
            VideoMessage::Exact(exact(true)).encode(),
        );
        // One that isn't fresh is the message a client that knows no tag 6 was always sent.
        assert!(fresh.len() > plain.len());
        assert_eq!(fresh[..plain.len()], plain[..]);
        assert_eq!(
            VideoMessage::decode(&plain),
            Ok(VideoMessage::Exact(exact(false)))
        );
        assert_eq!(
            VideoMessage::decode(&fresh),
            Ok(VideoMessage::Exact(exact(true)))
        );
    }

    #[test]
    fn a_screen_is_its_tiles_inside_the_surface_and_their_bytes() {
        let tile = |x, y, bytes| ScreenTile {
            x,
            y,
            width: 256,
            height: 100,
            bytes,
        };
        let screen = Screen {
            width: 512,
            height: 100,
            tiles: vec![tile(0, 0, 2), tile(256, 0, 3)],
            data: vec![1, 2, 3, 4, 5],
        };
        let payload = VideoMessage::Screen(screen.clone()).encode();
        assert_eq!(
            VideoMessage::decode(&payload),
            Ok(VideoMessage::Screen(screen.clone()))
        );
        assert!(format!("{screen:?}").contains("data_len: 5"));
        let bad = |change: &dyn Fn(&mut Screen)| {
            let mut s = screen.clone();
            change(&mut s);
            VideoMessage::decode(&VideoMessage::Screen(s).encode())
        };
        // A tile outside the surface, one with no side or no bytes, bytes that aren't the
        // data's, and no tile at all.
        assert_eq!(bad(&|s| s.tiles[1].x = 257), Err(DecodeError::InvalidValue));
        assert_eq!(
            bad(&|s| s.tiles[0].height = 101),
            Err(DecodeError::InvalidValue)
        );
        assert_eq!(
            bad(&|s| s.tiles[0].width = 0),
            Err(DecodeError::InvalidValue)
        );
        assert_eq!(
            bad(&|s| s.tiles[0].bytes = 0),
            Err(DecodeError::InvalidValue)
        );
        assert_eq!(bad(&|s| s.data.push(6)), Err(DecodeError::InvalidValue));
        assert_eq!(bad(&|s| s.tiles.clear()), Err(DecodeError::InvalidValue));
        // Tiles that aren't fives.
        let mut w = MessageWriter::new(msg_type::SCREEN);
        w.uint(1, 512)
            .uint(2, 100)
            .uints(3, &[0, 0, 256, 100])
            .bytes(4, &[1]);
        assert_eq!(
            VideoMessage::decode(&w.finish()),
            Err(DecodeError::InvalidValue)
        );
    }

    #[test]
    fn an_exact_says_zstd_in_tag_7_and_only_when_it_is() {
        let exact = |fresh, zstd| Exact {
            x: 8,
            y: 16,
            width: 4,
            height: 11,
            data: vec![0x28, 0xb5, 0x2f, 0xfd],
            fresh,
            zstd,
        };
        let (plain, packed) = (
            VideoMessage::Exact(exact(true, false)).encode(),
            VideoMessage::Exact(exact(true, true)).encode(),
        );
        // A PNG's message is the one a client that knows no tag 7 was always sent.
        assert!(packed.len() > plain.len());
        assert_eq!(packed[..plain.len()], plain[..]);
        for (fresh, zstd) in [(false, false), (false, true), (true, false), (true, true)] {
            let m = VideoMessage::Exact(exact(fresh, zstd));
            assert_eq!(VideoMessage::decode(&m.encode()), Ok(m));
        }
    }

    #[test]
    fn debug_hides_the_data() {
        let f = VideoMessage::VideoFrame(VideoFrame {
            frame: 1,
            key: true,
            refine: false,
            data: vec![0xAB; 3],
            after: None,
            coded: None,
        });
        assert!(format!("{f:?}").contains("data_len: 3"));
    }
}
