//! Display-channel messages (`display/0`, channel 16): the protocol-neutral display
//! model a desktop session's adapter translates its source protocol into. Server → client only.
//! The codec checks each field's range; the display rules (README §6b) are the receiver's.

use crate::DecodeError;
use crate::message::{self, MessageWriter, put, read_message, required};

/// Display message type numbers.
pub mod msg_type {
    pub const EPOCH: u64 = 1;
    pub const CREATE_SURFACE: u64 = 2;
    pub const CODEC: u64 = 3;
    pub const SURFACE_TO_SURFACE: u64 = 4;
    pub const FRAME_BEGIN: u64 = 5;
    pub const FRAME_END: u64 = 6;
    pub const LAYOUT: u64 = 7;
    pub const DELETE_SURFACE: u64 = 8;
    pub const MAP_SURFACE_TO_OUTPUT: u64 = 9;
    pub const SOLID_FILL: u64 = 10;
    pub const SURFACE_TO_CACHE: u64 = 11;
    pub const CACHE_TO_SURFACE: u64 = 12;
    pub const EVICT_CACHE: u64 = 13;
    pub const PACKED: u64 = 14;
    pub const CODEC_PART: u64 = 15;
}

/// `Codec.codec` 1: one zstd frame of the rect's pixels, rows top to bottom, each R, G, B, A.
pub const CODEC_ZSTD_RAW: u64 = 1;

/// `Codec.codec` 2: exactly width × height × 4 bytes, rows top to bottom, each B, G, R
/// and a fourth byte the output ignores: RDP's XRGB_8888 and ARGB_8888 as GFX sends them.
pub const CODEC_UNCOMPRESSED: u64 = 2;

/// `Codec.codec` 3: one RDP 6.0 bitmap stream (MS-RDPEGDI 2.2.2.5.1), as GFX's
/// `RDPGFX_CODECID_PLANAR` carries it, rows top to bottom.
pub const CODEC_PLANAR: u64 = 3;

/// `Codec.codec` 4: one ClearCodec bitmap stream (MS-RDPEGFX 2.2.4.1) for the rect, as
/// GFX's `RDPGFX_CODECID_CLEARCODEC` carries it.
pub const CODEC_CLEARCODEC: u64 = 4;

/// `Codec.codec` 5: one RemoteFX Progressive bitmap stream (MS-RDPEGFX 2.2.4.2), as
/// GFX's `WireToSurface2` carries it. Its rect is its whole surface: the stream itself names the
/// tiles and regions it draws.
pub const CODEC_PROGRESSIVE: u64 = 5;

/// `Codec.codec` 6: one Alpha bitmap stream (MS-RDPEGFX 2.2.4.3). It carries opacity
/// only, and the output is opaque, so it changes no pixel.
pub const CODEC_ALPHA: u64 = 6;

/// `Codec.codec` 7: one AVC420 bitmap stream (MS-RDPEGFX 2.2.4.4), as GFX's
/// `RDPGFX_CODECID_AVC420` carries it, with the gateway's SPS: `numRegionRects` (u32 LE), that many
/// RECT16s, that many quantQuality pairs, then one H.264 access unit in Annex B form (a main view).
pub const CODEC_AVC420: u64 = 7;

/// `Codec.codec` 8: one AVC444 bitmap stream (MS-RDPEGFX 2.2.4.5): a u32 LE
/// `streamInfo` (its low 30 bits the first stream's length, its top 2 bits LC), then one or two
/// AVC420 bitmap streams, the main view and the auxiliary view.
pub const CODEC_AVC444: u64 = 8;

/// `Codec.codec` 9: one AVC444v2 bitmap stream (MS-RDPEGFX 2.2.4.6), laid out as
/// [`CODEC_AVC444`]'s.
pub const CODEC_AVC444V2: u64 = 9;

/// `Codec.codec` 10 (Legacy RDP hosts): one bitmap of a legacy RDP host's Bitmap Update
/// (MS-RDPBCGR 2.2.9.1.1.3.1.2.2, `TS_BITMAP_DATA`), for a host that draws without the graphics
/// pipeline: a [`BitmapHeader`], then the bitmap's data, rows bottom to top. The rect is drawn from
/// the bitmap's top-left corner: the bitmap is at least as wide and as high as the rect.
pub const CODEC_BITMAP: u64 = 10;

/// `Codec.codec` 11 (RemoteFX and NSCodec): one RemoteFX message (MS-RDPRFX 2.2.2), as a legacy
/// host's Set or Stream Surface Bits or GFX's `RDPGFX_CODECID_CAVIDEO` carries it: at least one
/// frame, each a region and a tileset. Its tiles lie at the rect's top-left plus 64 times their
/// indices, and draw where a region rect (from the rect's top-left; none for the whole rect) and the
/// rect cover. Only `salsa frame` draws it: a session that sends it is served as V.
pub const CODEC_REMOTEFX: u64 = 11;

/// `Codec.codec` 12 (RemoteFX and NSCodec): one NSCodec bitmap of a legacy host's Set or Stream
/// Surface Bits: an [`NscodecHeader`], then an NSCodec bitmap stream (MS-RDPNSC 2.2.1) of that
/// size, its rows bottom to top (as FreeRDP's client draws them). The rect is drawn from the bitmap's top-left corner: the bitmap is at least as wide and as
/// high as the rect. Only `salsa frame` draws it: a session that sends it is served as V.
pub const CODEC_NSCODEC: u64 = 12;

/// The header of a [`CODEC_NSCODEC`] payload: the bitmap's width and height (u16 LE each,
/// 1–[`MAX_SIDE`]), then its stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NscodecHeader {
    pub width: u16,
    pub height: u16,
}

impl NscodecHeader {
    /// The header's length in a payload.
    pub const LEN: usize = 4;

    /// The header and the stream after it, or `None` when the header isn't one.
    pub fn parse(payload: &[u8]) -> Option<(Self, &[u8])> {
        let (head, data) = payload.split_first_chunk::<{ Self::LEN }>()?;
        let header = Self {
            width: u16::from_le_bytes([head[0], head[1]]),
            height: u16::from_le_bytes([head[2], head[3]]),
        };
        let sides =
            (1..=MAX_SIDE).contains(&header.width) && (1..=MAX_SIDE).contains(&header.height);
        sides.then_some((header, data))
    }

    /// A payload: this header, then `stream`.
    pub fn payload(&self, stream: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(Self::LEN + stream.len());
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&self.height.to_le_bytes());
        out.extend_from_slice(stream);
        out
    }
}

/// `Codec.codec` 13 (Tight's JPEG): one JPEG image (ITU T.81 in its JFIF form) of exactly the
/// rect's size, as a VNC server's Tight JPEG rect carries it: its frame is baseline, extended or
/// progressive Huffman (SOF0 to SOF2) of 8 bits, with 1 or 3 components ([`JpegHeader`]). A
/// person's vnc session asks for it while a passthrough primary on the LAN watches.
pub const CODEC_JPEG: u64 = 13;

/// What a [`CODEC_JPEG`] payload's frame header says: the image's size and its components.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JpegHeader {
    pub width: u16,
    pub height: u16,
    /// 1 (greyscale) or 3 (YCbCr).
    pub components: u8,
}

impl JpegHeader {
    /// The frame header of a JPEG that starts with SOI, or `None` when it isn't one the decoders
    /// take: a frame other than SOF0 to SOF2 (lossless, arithmetic, hierarchical), a precision
    /// other than 8 bits, a component count other than 1 or 3, a side of 0 (a height a DNL
    /// marker gives) or over [`MAX_SIDE`], or a scan, an end or the data's end before the frame.
    pub fn parse(payload: &[u8]) -> Option<Self> {
        let mut rest = payload.strip_prefix(&[0xFF, 0xD8])?;
        loop {
            // A marker, after any fill bytes; then a segment with its length.
            let at = rest.iter().position(|&b| b != 0xFF)?;
            if at == 0 {
                return None;
            }
            let marker = rest[at];
            let len = usize::from(u16::from_be_bytes([*rest.get(at + 1)?, *rest.get(at + 2)?]));
            let segment = rest.get(at + 3..at + 1 + len)?;
            match marker {
                0xC0..=0xC2 => {
                    let [precision, h1, h0, w1, w0, components, ..] = *segment else {
                        return None;
                    };
                    let header = Self {
                        width: u16::from_be_bytes([w1, w0]),
                        height: u16::from_be_bytes([h1, h0]),
                        components,
                    };
                    let sides = (1..=MAX_SIDE).contains(&header.width)
                        && (1..=MAX_SIDE).contains(&header.height);
                    let fits = segment.len() == 6 + 3 * usize::from(components);
                    return (precision == 8 && matches!(components, 1 | 3) && sides && fits)
                        .then_some(header);
                }
                // DHT, DAC and JPG aren't frames; any other SOF is one the decoders don't take.
                0xC4 | 0xC8 | 0xCC => {}
                0xC3..=0xCF => return None,
                // Tables, restart intervals, application data and comments come before the frame.
                0xDB | 0xDD | 0xE0..=0xEF | 0xFE => {}
                _ => return None,
            }
            rest = &rest[at + 1 + len..];
        }
    }
}

/// The header of a [`CODEC_BITMAP`] payload: 6 bytes, then the bitmap's data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BitmapHeader {
    /// The bitmap's width and height (u16 LE each), 1–[`MAX_SIDE`].
    pub width: u16,
    pub height: u16,
    /// Its bits per pixel (u8): 15, 16, 24 or 32.
    pub bpp: u8,
    /// Its data is compressed (bit 0 of a u8 whose other bits are 0): Interleaved RLE
    /// (MS-RDPBCGR 2.2.9.1.1.3.1.2.4) below 32 bpp, an RDP 6.0 bitmap stream (MS-RDPEGDI
    /// 2.2.2.5.1) at 32. Uncompressed, it is exactly width × height pixels of `bpp`: RGB555 or
    /// RGB565 (u16 LE), B, G, R, or B, G, R and a byte the output ignores.
    pub compressed: bool,
}

impl BitmapHeader {
    /// The header's length in a payload.
    pub const LEN: usize = 6;

    /// The header and the data after it, or `None` when the header isn't one.
    pub fn parse(payload: &[u8]) -> Option<(Self, &[u8])> {
        let (head, data) = payload.split_first_chunk::<{ Self::LEN }>()?;
        let header = Self {
            width: u16::from_le_bytes([head[0], head[1]]),
            height: u16::from_le_bytes([head[2], head[3]]),
            bpp: head[4],
            compressed: match head[5] {
                0 => false,
                1 => true,
                _ => return None,
            },
        };
        let sides =
            (1..=MAX_SIDE).contains(&header.width) && (1..=MAX_SIDE).contains(&header.height);
        (sides && matches!(header.bpp, 15 | 16 | 24 | 32)).then_some((header, data))
    }

    /// A payload: this header, then `data`.
    pub fn payload(&self, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(Self::LEN + data.len());
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&self.height.to_le_bytes());
        out.push(self.bpp);
        out.push(u8::from(self.compressed));
        out.extend_from_slice(data);
        out
    }

    /// The bytes an uncompressed bitmap of this size and depth holds.
    pub fn uncompressed_len(&self) -> usize {
        usize::from(self.width) * usize::from(self.height) * usize::from(self.bpp.div_ceil(8))
    }
}

/// A codec's name, as the dev stats, the probe's report and `gfx replay --ops` write it.
pub fn codec_name(codec: u64) -> Option<&'static str> {
    Some(match codec {
        CODEC_ZSTD_RAW => "zstd-raw",
        CODEC_UNCOMPRESSED => "uncompressed",
        CODEC_PLANAR => "planar",
        CODEC_CLEARCODEC => "clearcodec",
        CODEC_PROGRESSIVE => "progressive",
        CODEC_ALPHA => "alpha",
        CODEC_AVC420 => "avc420",
        CODEC_AVC444 => "avc444",
        CODEC_AVC444V2 => "avc444v2",
        CODEC_BITMAP => "bitmap",
        CODEC_REMOTEFX => "remotefx",
        CODEC_NSCODEC => "nscodec",
        CODEC_JPEG => "jpeg",
        _ => return None,
    })
}

/// The largest surface side, and the largest rect side, in pixels.
pub const MAX_SIDE: u16 = 8192;

/// The largest x or y of a rect's or a point's top left.
pub const MAX_COORD: u16 = MAX_SIDE - 1;

/// The most surfaces a layout epoch holds at once (rule 2).
pub const MAX_SURFACES: usize = 256;

/// The most pixels a layout epoch's surfaces hold together (rule 2): 8192 × 4096.
pub const MAX_SURFACE_PIXELS: u64 = 8192 * 4096;

/// The most values `SurfaceToSurface.points` and `CacheToSurface.points` hold: 256 points.
pub const MAX_POINT_VALUES: usize = 512;

/// The most values `SolidFill.rects` holds: 256 rects.
pub const MAX_RECT_VALUES: usize = 1024;

/// The largest cache slot (rule 7): slots are 1–25,600, as FreeRDP's client holds them.
pub const MAX_CACHE_SLOT: u16 = 25_600;

/// The most bytes the cache's bitmaps hold together (rule 7), at width × height × 4 each:
/// MS-RDPEGFX 3.3.1.4's 100 MB cache.
pub const MAX_CACHE_BYTES: u64 = 104_857_600;

/// `Epoch.reason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpochReason {
    /// The session's first epoch.
    Start,
    /// The source's framebuffer changed size.
    Resize,
    /// A viewer joined or resumed, and everyone gets a fresh full frame.
    Refresh,
    /// The target reset its graphics pipeline in-channel, after the gateway's re-advertise or on its
    /// own.
    Reset,
}

impl EpochReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Resize => "resize",
            Self::Refresh => "refresh",
            Self::Reset => "reset",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "start" => Some(Self::Start),
            "resize" => Some(Self::Resize),
            "refresh" => Some(Self::Refresh),
            "reset" => Some(Self::Reset),
            _ => None,
        }
    }
}

/// A codec payload for a rect of a surface.
#[derive(Clone, PartialEq, Eq)]
pub struct Codec {
    /// Tag 1: 1–65535.
    pub surface: u16,
    /// Tag 2: [`CODEC_ZSTD_RAW`], [`CODEC_UNCOMPRESSED`], [`CODEC_PLANAR`], [`CODEC_CLEARCODEC`],
    /// [`CODEC_PROGRESSIVE`], [`CODEC_ALPHA`], [`CODEC_AVC420`], [`CODEC_AVC444`],
    /// [`CODEC_AVC444V2`], [`CODEC_BITMAP`], [`CODEC_REMOTEFX`], [`CODEC_NSCODEC`] or
    /// [`CODEC_JPEG`].
    pub codec: u64,
    /// Tags 3 and 4: the rect's top left, each at most [`MAX_COORD`].
    pub x: u16,
    pub y: u16,
    /// Tags 5 and 6: the rect's size, each 1–[`MAX_SIDE`].
    pub width: u16,
    pub height: u16,
    /// Tag 7: non-empty.
    pub payload: Vec<u8>,
}

impl std::fmt::Debug for Codec {
    // The payload is pixels: its length is enough.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Codec")
            .field("surface", &self.surface)
            .field("codec", &self.codec)
            .field("x", &self.x)
            .field("y", &self.y)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("payload_len", &self.payload.len())
            .finish()
    }
}

/// The first bytes of the next `Codec`'s payload (type 15): a payload over one message's
/// [`MAX_PART`] goes as `CodecPart`s and then its `Codec`, each with the next bytes, and the
/// receiver joins them, to at most [`MAX_JOINED`] bytes, before the display rules see the `Codec`.
#[derive(Clone, PartialEq, Eq)]
pub struct CodecPart {
    /// Tag 1: the `Codec`'s codec.
    pub codec: u64,
    /// Tag 2: non-empty.
    pub payload: Vec<u8>,
}

impl std::fmt::Debug for CodecPart {
    // The payload is pixels: its length is enough.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodecPart")
            .field("codec", &self.codec)
            .field("payload_len", &self.payload.len())
            .finish()
    }
}

/// The most bytes of a codec payload one `Codec` or `CodecPart` carries: the message stays within
/// one recording record and the 1 MiB display message a client reassembles.
pub const MAX_PART: usize = 1_048_512;

/// The most display messages one `Packed` carries (its `count`).
pub const MAX_PACKED: u32 = 4096;

/// The most bytes a `Codec`'s payload holds once its `CodecPart`s are joined to it: 16 MiB.
pub const MAX_JOINED: usize = 16 * 1024 * 1024;

/// Joins `CodecPart`s to the `Codec` they come before, as a receiver does before the display
/// rules (README §6b, `CodecPart`). A part, or a `Codec` that has parts, comes out joined; every
/// other message as it came.
#[derive(Debug, Default)]
pub struct Joiner {
    /// The parts so far: their codec, and their bytes.
    parts: Option<(u64, Vec<u8>)>,
}

/// Why a stream's `CodecPart`s don't join: what follows a part isn't a part or a `Codec` of its
/// codec, or the payload is over [`MAX_JOINED`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinError(pub String);

impl Joiner {
    /// `m`, joined: `None` while it is a part (the next message goes on with it); the `Codec`
    /// with every part's bytes before its own; or the message as it came. After an error the
    /// stream is broken.
    pub fn join<'a>(
        &mut self,
        m: &'a DisplayMessage,
    ) -> Result<Option<std::borrow::Cow<'a, DisplayMessage>>, JoinError> {
        let over = || JoinError(format!("a codec payload over {MAX_JOINED} bytes"));
        match (self.parts.take(), m) {
            (None, DisplayMessage::CodecPart(part)) => {
                if part.payload.len() >= MAX_JOINED {
                    return Err(over());
                }
                self.parts = Some((part.codec, part.payload.clone()));
                Ok(None)
            }
            (Some((codec, mut bytes)), DisplayMessage::CodecPart(part)) if part.codec == codec => {
                // The `Codec` that ends them has a byte at least.
                if bytes.len() + part.payload.len() >= MAX_JOINED {
                    return Err(over());
                }
                bytes.extend_from_slice(&part.payload);
                self.parts = Some((codec, bytes));
                Ok(None)
            }
            (Some((codec, mut bytes)), DisplayMessage::Codec(c)) if c.codec == codec => {
                if bytes.len() + c.payload.len() > MAX_JOINED {
                    return Err(over());
                }
                bytes.extend_from_slice(&c.payload);
                Ok(Some(std::borrow::Cow::Owned(DisplayMessage::Codec(
                    Codec {
                        payload: bytes,
                        ..*c
                    },
                ))))
            }
            (Some((codec, _)), m) => Err(JoinError(format!(
                "a {} after a CodecPart of codec {codec}, where a part or a Codec of its codec belongs",
                m.name()
            ))),
            (None, m) => Ok(Some(std::borrow::Cow::Borrowed(m))),
        }
    }
}

/// `payload` as the messages that carry it: a `CodecPart` for each [`MAX_PART`] bytes but the
/// last, then `codec` with the rest. A payload within [`MAX_PART`] is `codec` alone.
pub fn codec_parts(mut codec: Codec) -> Vec<DisplayMessage> {
    let mut messages = Vec::new();
    while codec.payload.len() > MAX_PART {
        let rest = codec.payload.split_off(MAX_PART);
        messages.push(DisplayMessage::CodecPart(CodecPart {
            codec: codec.codec,
            payload: std::mem::replace(&mut codec.payload, rest),
        }));
    }
    messages.push(DisplayMessage::Codec(codec));
    messages
}

/// A display message. Every field is required.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayMessage {
    /// Resets everything: surfaces and codec contexts. Tag 1 `epoch`, at least 1; tag 2
    /// `reason`.
    Epoch {
        epoch: u64,
        reason: EpochReason,
    },
    /// Makes a surface, opaque black. Tag 1 `surface`, 1–65535; tags 2 `width` and 3 `height`,
    /// each 1–[`MAX_SIDE`].
    CreateSurface {
        surface: u16,
        width: u16,
        height: u16,
    },
    Codec(Codec),
    /// Copies `rect` (x, y, width, height) of `source` to each point (x, y) of `destination`.
    /// Tag 1 `source` and tag 3 `destination`, 1–65535; tag 2 `rect`, exactly 4 values; tag 4
    /// `points`, an even count of 2–[`MAX_POINT_VALUES`] values.
    SurfaceToSurface {
        source: u16,
        rect: [u16; 4],
        destination: u16,
        points: Vec<u16>,
    },
    /// Tag 1 `frame`: at least 1.
    FrameBegin {
        frame: u64,
    },
    /// Tag 1 `frame`: at least 1.
    FrameEnd {
        frame: u64,
    },
    /// Makes (or resizes) a layout epoch's output, opaque black (RDP's ResetGraphics).
    /// Tags 1 `width` and 2 `height`, each 1–[`MAX_SIDE`].
    Layout {
        width: u16,
        height: u16,
    },
    /// Removes a surface. Tag 1 `surface`, 1–65535.
    DeleteSurface {
        surface: u16,
    },
    /// Places a surface's top left at (x, y) of the output. Tag 1 `surface`, 1–65535; tags 2 `x`
    /// and 3 `y`, each at most [`MAX_COORD`].
    MapSurfaceToOutput {
        surface: u16,
        x: u16,
        y: u16,
    },
    /// Paints each rect of the surface with the colour, opaque. Tag 1 `surface`,
    /// 1–65535; tag 2 `color`, exactly 3 bytes: R, G, B; tag 3 `rects`, 4–[`MAX_RECT_VALUES`]
    /// values in fours (x, y, width, height).
    SolidFill {
        surface: u16,
        color: [u8; 3],
        rects: Vec<u16>,
    },
    /// Copies the rect's pixels into the cache slot. Tag 1 `surface`, 1–65535; tag 2
    /// `slot`, 1–[`MAX_CACHE_SLOT`]; tag 3 `rect`, exactly 4 values.
    SurfaceToCache {
        surface: u16,
        slot: u16,
        rect: [u16; 4],
    },
    /// Copies the slot's bitmap to each point of the surface. Tag 1 `slot`,
    /// 1–[`MAX_CACHE_SLOT`]; tag 2 `surface`, 1–65535; tag 3 `points`, an even count of
    /// 2–[`MAX_POINT_VALUES`] values.
    CacheToSurface {
        slot: u16,
        surface: u16,
        points: Vec<u16>,
    },
    /// Empties the cache slot. Tag 1 `slot`, 1–[`MAX_CACHE_SLOT`].
    EvictCache {
        slot: u16,
    },
    /// One display message, packed (README §6b): tag 1 `data`, non-empty, the next bytes of the
    /// attachment's zstd stream, which decompress to exactly one display message. Sent only to an
    /// attachment that asked for it (`Open.pack`, `Join.pack`, `Resume.pack`); never recorded, and
    /// never in a model's input.
    ///
    /// With tag 2 `count`, 1–[`MAX_PACKED`], it is that many display messages, none of them a
    /// `Packed`: `data` decompresses to each one's length, a u32 little-endian, and then its
    /// bytes, one after another. Only to a client whose `Hello` said `packed_many`.
    Packed {
        data: Vec<u8>,
        count: Option<u32>,
    },
    /// The first bytes of the next `Codec`'s payload ([`CodecPart`]).
    CodecPart(CodecPart),
}

impl DisplayMessage {
    pub fn msg_type(&self) -> u64 {
        match self {
            Self::Epoch { .. } => msg_type::EPOCH,
            Self::CreateSurface { .. } => msg_type::CREATE_SURFACE,
            Self::Codec(_) => msg_type::CODEC,
            Self::SurfaceToSurface { .. } => msg_type::SURFACE_TO_SURFACE,
            Self::FrameBegin { .. } => msg_type::FRAME_BEGIN,
            Self::FrameEnd { .. } => msg_type::FRAME_END,
            Self::Layout { .. } => msg_type::LAYOUT,
            Self::DeleteSurface { .. } => msg_type::DELETE_SURFACE,
            Self::MapSurfaceToOutput { .. } => msg_type::MAP_SURFACE_TO_OUTPUT,
            Self::SolidFill { .. } => msg_type::SOLID_FILL,
            Self::SurfaceToCache { .. } => msg_type::SURFACE_TO_CACHE,
            Self::CacheToSurface { .. } => msg_type::CACHE_TO_SURFACE,
            Self::EvictCache { .. } => msg_type::EVICT_CACHE,
            Self::Packed { .. } => msg_type::PACKED,
            Self::CodecPart(_) => msg_type::CODEC_PART,
        }
    }

    /// The message's name, as in the spec and the golden vectors.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Epoch { .. } => "Epoch",
            Self::CreateSurface { .. } => "CreateSurface",
            Self::Codec(_) => "Codec",
            Self::SurfaceToSurface { .. } => "SurfaceToSurface",
            Self::FrameBegin { .. } => "FrameBegin",
            Self::FrameEnd { .. } => "FrameEnd",
            Self::Layout { .. } => "Layout",
            Self::DeleteSurface { .. } => "DeleteSurface",
            Self::MapSurfaceToOutput { .. } => "MapSurfaceToOutput",
            Self::SolidFill { .. } => "SolidFill",
            Self::SurfaceToCache { .. } => "SurfaceToCache",
            Self::CacheToSurface { .. } => "CacheToSurface",
            Self::EvictCache { .. } => "EvictCache",
            Self::Packed { .. } => "Packed",
            Self::CodecPart(_) => "CodecPart",
        }
    }

    /// The canonical payload.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = MessageWriter::new(self.msg_type());
        match self {
            Self::Epoch { epoch, reason } => {
                w.uint(1, *epoch).string(2, reason.as_str());
            }
            Self::CreateSurface {
                surface,
                width,
                height,
            } => {
                w.uint(1, (*surface).into())
                    .uint(2, (*width).into())
                    .uint(3, (*height).into());
            }
            Self::Codec(c) => {
                w.uint(1, c.surface.into())
                    .uint(2, c.codec)
                    .uint(3, c.x.into())
                    .uint(4, c.y.into())
                    .uint(5, c.width.into())
                    .uint(6, c.height.into())
                    .bytes(7, &c.payload);
            }
            Self::SurfaceToSurface {
                source,
                rect,
                destination,
                points,
            } => {
                w.uint(1, (*source).into())
                    .uints(2, &rect.map(u64::from))
                    .uint(3, (*destination).into())
                    .uints(4, &wide(points));
            }
            Self::FrameBegin { frame } | Self::FrameEnd { frame } => {
                w.uint(1, *frame);
            }
            Self::Layout { width, height } => {
                w.uint(1, (*width).into()).uint(2, (*height).into());
            }
            Self::DeleteSurface { surface } => {
                w.uint(1, (*surface).into());
            }
            Self::MapSurfaceToOutput { surface, x, y } => {
                w.uint(1, (*surface).into())
                    .uint(2, (*x).into())
                    .uint(3, (*y).into());
            }
            Self::SolidFill {
                surface,
                color,
                rects,
            } => {
                w.uint(1, (*surface).into())
                    .bytes(2, color)
                    .uints(3, &wide(rects));
            }
            Self::SurfaceToCache {
                surface,
                slot,
                rect,
            } => {
                w.uint(1, (*surface).into())
                    .uint(2, (*slot).into())
                    .uints(3, &rect.map(u64::from));
            }
            Self::CacheToSurface {
                slot,
                surface,
                points,
            } => {
                w.uint(1, (*slot).into())
                    .uint(2, (*surface).into())
                    .uints(3, &wide(points));
            }
            Self::EvictCache { slot } => {
                w.uint(1, (*slot).into());
            }
            Self::Packed { data, count } => {
                w.bytes(1, data);
                if let Some(count) = count {
                    w.uint(2, (*count).into());
                }
            }
            Self::CodecPart(part) => {
                w.uint(1, part.codec).bytes(2, &part.payload);
            }
        }
        w.finish()
    }

    pub fn decode(payload: &[u8]) -> Result<Self, DecodeError> {
        let (ty, fields) = read_message(payload)?;
        match ty {
            msg_type::EPOCH => {
                let (mut epoch, mut reason) = (None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut epoch, raw, message::positive)?,
                        2 => put(&mut reason, raw, |raw| {
                            EpochReason::parse(&message::string(raw)?)
                                .ok_or(DecodeError::InvalidValue)
                        })?,
                        _ => {}
                    }
                }
                Ok(Self::Epoch {
                    epoch: required(epoch)?,
                    reason: required(reason)?,
                })
            }
            msg_type::CREATE_SURFACE => {
                let (mut surface, mut width, mut height) = (None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut surface, raw, surface_id)?,
                        2 => put(&mut width, raw, side)?,
                        3 => put(&mut height, raw, side)?,
                        _ => {}
                    }
                }
                Ok(Self::CreateSurface {
                    surface: required(surface)?,
                    width: required(width)?,
                    height: required(height)?,
                })
            }
            msg_type::CODEC => {
                let (mut surface, mut codec, mut x, mut y) = (None, None, None, None);
                let (mut width, mut height, mut payload) = (None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut surface, raw, surface_id)?,
                        2 => put(&mut codec, raw, |raw| match message::uint(raw)? {
                            c if codec_name(c).is_some() => Ok(c),
                            _ => Err(DecodeError::InvalidValue),
                        })?,
                        3 => put(&mut x, raw, coord)?,
                        4 => put(&mut y, raw, coord)?,
                        5 => put(&mut width, raw, side)?,
                        6 => put(&mut height, raw, side)?,
                        7 => put(&mut payload, raw, |raw| {
                            if raw.is_empty() {
                                return Err(DecodeError::InvalidValue);
                            }
                            message::bytes(raw)
                        })?,
                        _ => {}
                    }
                }
                Ok(Self::Codec(Codec {
                    surface: required(surface)?,
                    codec: required(codec)?,
                    x: required(x)?,
                    y: required(y)?,
                    width: required(width)?,
                    height: required(height)?,
                    payload: required(payload)?,
                }))
            }
            msg_type::SURFACE_TO_SURFACE => {
                let (mut source, mut rect, mut destination, mut points) = (None, None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut source, raw, surface_id)?,
                        2 => put(&mut rect, raw, rect_value)?,
                        3 => put(&mut destination, raw, surface_id)?,
                        4 => put(&mut points, raw, points_value)?,
                        _ => {}
                    }
                }
                Ok(Self::SurfaceToSurface {
                    source: required(source)?,
                    rect: required(rect)?,
                    destination: required(destination)?,
                    points: required(points)?,
                })
            }
            msg_type::FRAME_BEGIN | msg_type::FRAME_END => {
                let mut frame = None;
                for field in fields {
                    let (tag, raw) = field?;
                    if tag == 1 {
                        put(&mut frame, raw, message::positive)?;
                    }
                }
                let frame = required(frame)?;
                Ok(if ty == msg_type::FRAME_BEGIN {
                    Self::FrameBegin { frame }
                } else {
                    Self::FrameEnd { frame }
                })
            }
            msg_type::LAYOUT => {
                let (mut width, mut height) = (None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut width, raw, side)?,
                        2 => put(&mut height, raw, side)?,
                        _ => {}
                    }
                }
                Ok(Self::Layout {
                    width: required(width)?,
                    height: required(height)?,
                })
            }
            msg_type::DELETE_SURFACE => {
                let mut surface = None;
                for field in fields {
                    let (tag, raw) = field?;
                    if tag == 1 {
                        put(&mut surface, raw, surface_id)?;
                    }
                }
                Ok(Self::DeleteSurface {
                    surface: required(surface)?,
                })
            }
            msg_type::MAP_SURFACE_TO_OUTPUT => {
                let (mut surface, mut x, mut y) = (None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut surface, raw, surface_id)?,
                        2 => put(&mut x, raw, coord)?,
                        3 => put(&mut y, raw, coord)?,
                        _ => {}
                    }
                }
                Ok(Self::MapSurfaceToOutput {
                    surface: required(surface)?,
                    x: required(x)?,
                    y: required(y)?,
                })
            }
            msg_type::SOLID_FILL => {
                let (mut surface, mut color, mut rects) = (None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut surface, raw, surface_id)?,
                        2 => put(&mut color, raw, |raw| {
                            <[u8; 3]>::try_from(raw).map_err(|_| DecodeError::InvalidValue)
                        })?,
                        3 => put(&mut rects, raw, rects_value)?,
                        _ => {}
                    }
                }
                Ok(Self::SolidFill {
                    surface: required(surface)?,
                    color: required(color)?,
                    rects: required(rects)?,
                })
            }
            msg_type::SURFACE_TO_CACHE => {
                let (mut surface, mut slot, mut rect) = (None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut surface, raw, surface_id)?,
                        2 => put(&mut slot, raw, cache_slot)?,
                        3 => put(&mut rect, raw, rect_value)?,
                        _ => {}
                    }
                }
                Ok(Self::SurfaceToCache {
                    surface: required(surface)?,
                    slot: required(slot)?,
                    rect: required(rect)?,
                })
            }
            msg_type::CACHE_TO_SURFACE => {
                let (mut slot, mut surface, mut points) = (None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut slot, raw, cache_slot)?,
                        2 => put(&mut surface, raw, surface_id)?,
                        3 => put(&mut points, raw, points_value)?,
                        _ => {}
                    }
                }
                Ok(Self::CacheToSurface {
                    slot: required(slot)?,
                    surface: required(surface)?,
                    points: required(points)?,
                })
            }
            msg_type::EVICT_CACHE => {
                let mut slot = None;
                for field in fields {
                    let (tag, raw) = field?;
                    if tag == 1 {
                        put(&mut slot, raw, cache_slot)?;
                    }
                }
                Ok(Self::EvictCache {
                    slot: required(slot)?,
                })
            }
            msg_type::PACKED => {
                let (mut data, mut count) = (None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut data, raw, |raw| {
                            if raw.is_empty() {
                                return Err(DecodeError::InvalidValue);
                            }
                            message::bytes(raw)
                        })?,
                        2 => put(&mut count, raw, |raw| {
                            u32::try_from(message::uint(raw)?)
                                .ok()
                                .filter(|n| (1..=MAX_PACKED).contains(n))
                                .ok_or(DecodeError::InvalidValue)
                        })?,
                        _ => {}
                    }
                }
                Ok(Self::Packed {
                    data: required(data)?,
                    count,
                })
            }
            msg_type::CODEC_PART => {
                let (mut codec, mut payload) = (None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut codec, raw, |raw| match message::uint(raw)? {
                            c if codec_name(c).is_some() => Ok(c),
                            _ => Err(DecodeError::InvalidValue),
                        })?,
                        2 => put(&mut payload, raw, |raw| {
                            if raw.is_empty() {
                                return Err(DecodeError::InvalidValue);
                            }
                            message::bytes(raw)
                        })?,
                        _ => {}
                    }
                }
                Ok(Self::CodecPart(CodecPart {
                    codec: required(codec)?,
                    payload: required(payload)?,
                }))
            }
            _ => Err(DecodeError::UnknownMessageType),
        }
    }
}

/// A list of coordinates and sides as the writer takes them.
fn wide(values: &[u16]) -> Vec<u64> {
    values.iter().map(|&v| v.into()).collect()
}

/// A cache slot: 1–[`MAX_CACHE_SLOT`].
fn cache_slot(raw: &[u8]) -> Result<u16, DecodeError> {
    match message::uint(raw)? {
        n if (1..=u64::from(MAX_CACHE_SLOT)).contains(&n) => Ok(n as u16),
        _ => Err(DecodeError::InvalidValue),
    }
}

/// `SolidFill.rects`: 4–[`MAX_RECT_VALUES`] values in fours, each x, y, width and height.
fn rects_value(raw: &[u8]) -> Result<Vec<u16>, DecodeError> {
    let values = message::uints(raw)?;
    if values.is_empty() || values.len() % 4 != 0 || values.len() > MAX_RECT_VALUES {
        return Err(DecodeError::InvalidValue);
    }
    values
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            if i % 4 < 2 {
                coord_value(v)
            } else {
                side_value(v)
            }
        })
        .collect()
}

/// A surface id: 1–65535.
fn surface_id(raw: &[u8]) -> Result<u16, DecodeError> {
    match message::uint(raw)? {
        n @ 1..=0xFFFF => Ok(n as u16),
        _ => Err(DecodeError::InvalidValue),
    }
}

/// A side: 1–[`MAX_SIDE`].
pub(crate) fn side(raw: &[u8]) -> Result<u16, DecodeError> {
    side_value(message::uint(raw)?)
}

fn side_value(n: u64) -> Result<u16, DecodeError> {
    if (1..=u64::from(MAX_SIDE)).contains(&n) {
        Ok(n as u16)
    } else {
        Err(DecodeError::InvalidValue)
    }
}

/// A coordinate: at most [`MAX_COORD`].
fn coord(raw: &[u8]) -> Result<u16, DecodeError> {
    coord_value(message::uint(raw)?)
}

fn coord_value(n: u64) -> Result<u16, DecodeError> {
    if n <= u64::from(MAX_COORD) {
        Ok(n as u16)
    } else {
        Err(DecodeError::InvalidValue)
    }
}

/// `SurfaceToSurface.rect`: exactly x, y, width and height.
fn rect_value(raw: &[u8]) -> Result<[u16; 4], DecodeError> {
    match message::uints(raw)?.as_slice() {
        &[x, y, w, h] => Ok([
            coord_value(x)?,
            coord_value(y)?,
            side_value(w)?,
            side_value(h)?,
        ]),
        _ => Err(DecodeError::InvalidValue),
    }
}

/// `SurfaceToSurface.points` and `CacheToSurface.points`: an even count of 2–[`MAX_POINT_VALUES`] coordinates.
fn points_value(raw: &[u8]) -> Result<Vec<u16>, DecodeError> {
    let values = message::uints(raw)?;
    if values.is_empty() || values.len() % 2 != 0 || values.len() > MAX_POINT_VALUES {
        return Err(DecodeError::InvalidValue);
    }
    values.into_iter().map(coord_value).collect()
}

/// A display stream's frame rate, as `salsa rdp probe`'s report and a test of an rdp target's
/// connection give it (`fps_max`), on the reader's clock: the most frames that ended within any one
/// second, as they were read. The server's pacing is its own: FreeRDP's shadow server slows to
/// the frames in flight and, after it was held up, catches up on its schedule back to back, so a
/// second can hold more frames than the server's usual rate, or none.
/// Whatever the pacing, it is at most every frame, and at least the frames of the busiest of the
/// whole seconds the watch spans.
#[derive(Debug, Default)]
pub struct FrameRate {
    /// When the frames of the last second ended.
    ends: std::collections::VecDeque<std::time::Instant>,
    /// The most at once.
    pub max: u64,
}

impl FrameRate {
    /// `count` frames ended at `now`, which is no earlier than the last call's.
    pub fn ended(&mut self, now: std::time::Instant, count: u64) {
        for _ in 0..count {
            self.ends.push_back(now);
        }
        while self
            .ends
            .front()
            .is_some_and(|&at| now.duration_since(at) >= std::time::Duration::from_secs(1))
        {
            self.ends.pop_front();
        }
        self.max = self.max.max(self.ends.len() as u64);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_at_their_edges() {
        let ok = DisplayMessage::CreateSurface {
            surface: 0xFFFF,
            width: MAX_SIDE,
            height: 1,
        };
        assert_eq!(DisplayMessage::decode(&ok.encode()), Ok(ok));
        let over = MessageWriter::new(msg_type::CREATE_SURFACE)
            .uint(1, 0x1_0000)
            .uint(2, 1)
            .uint(3, 1)
            .finish();
        assert_eq!(
            DisplayMessage::decode(&over),
            Err(DecodeError::InvalidValue)
        );
        let points = MessageWriter::new(msg_type::SURFACE_TO_SURFACE)
            .uint(1, 1)
            .uints(2, &[0, 0, 1, 1])
            .uint(3, 1)
            .uints(4, &[0; MAX_POINT_VALUES + 2])
            .finish();
        assert_eq!(
            DisplayMessage::decode(&points),
            Err(DecodeError::InvalidValue)
        );
    }

    #[test]
    fn swp_avc_codecs_roundtrip() {
        for (codec, name) in [
            (CODEC_AVC420, "avc420"),
            (CODEC_AVC444, "avc444"),
            (CODEC_AVC444V2, "avc444v2"),
        ] {
            assert_eq!(codec_name(codec), Some(name));
            let m = DisplayMessage::Codec(Codec {
                surface: 1,
                codec,
                x: 0,
                y: 5,
                width: 640,
                height: 355,
                payload: vec![1, 0, 0, 0],
            });
            assert_eq!(DisplayMessage::decode(&m.encode()), Ok(m));
        }
        assert_eq!(codec_name(14), None);
        let ten = MessageWriter::new(msg_type::CODEC)
            .uint(1, 1)
            .uint(2, 14)
            .uint(3, 0)
            .uint(4, 0)
            .uint(5, 1)
            .uint(6, 1)
            .bytes(7, &[1])
            .finish();
        assert_eq!(DisplayMessage::decode(&ten), Err(DecodeError::InvalidValue));
    }

    #[test]
    fn swp_bitmap_codec_roundtrips_with_its_header() {
        assert_eq!(codec_name(CODEC_BITMAP), Some("bitmap"));
        let header = BitmapHeader {
            width: 64,
            height: 3,
            bpp: 24,
            compressed: true,
        };
        let payload = header.payload(&[9, 8, 7]);
        assert_eq!(payload, [64, 0, 3, 0, 24, 1, 9, 8, 7]);
        assert_eq!(
            BitmapHeader::parse(&payload),
            Some((header, &[9u8, 8, 7][..]))
        );
        let m = DisplayMessage::Codec(Codec {
            surface: 1,
            codec: CODEC_BITMAP,
            x: 3,
            y: 4,
            width: 60,
            height: 3,
            payload,
        });
        assert_eq!(DisplayMessage::decode(&m.encode()), Ok(m));
        // A depth, flag or side the header doesn't take, or a short one.
        for bad in [
            &[64, 0, 3, 0, 8, 0][..],
            &[64, 0, 3, 0, 32, 2],
            &[0, 0, 3, 0, 32, 0],
            &[1, 0x20, 3, 0, 32, 0],
            &[64, 0, 3, 0, 32],
        ] {
            assert_eq!(BitmapHeader::parse(bad), None, "{bad:?}");
        }
        let header = BitmapHeader {
            width: 3,
            height: 2,
            bpp: 15,
            compressed: false,
        };
        assert_eq!(header.uncompressed_len(), 12);
    }

    #[test]
    fn swp_remotefx_and_nscodec_roundtrip() {
        assert_eq!(codec_name(CODEC_REMOTEFX), Some("remotefx"));
        assert_eq!(codec_name(CODEC_NSCODEC), Some("nscodec"));
        let header = NscodecHeader {
            width: 300,
            height: 2,
        };
        let payload = header.payload(&[9, 8]);
        assert_eq!(payload, [44, 1, 2, 0, 9, 8]);
        assert_eq!(
            NscodecHeader::parse(&payload),
            Some((header, &[9u8, 8][..]))
        );
        for bad in [&[0, 0, 2, 0][..], &[1, 0x20, 2, 0], &[1, 0, 2]] {
            assert_eq!(NscodecHeader::parse(bad), None, "{bad:?}");
        }
        for (codec, payload) in [(CODEC_REMOTEFX, vec![0xC4, 0xCC]), (CODEC_NSCODEC, payload)] {
            let m = DisplayMessage::Codec(Codec {
                surface: 1,
                codec,
                x: 3,
                y: 4,
                width: 60,
                height: 2,
                payload,
            });
            assert_eq!(DisplayMessage::decode(&m.encode()), Ok(m));
        }
    }

    /// A JPEG's start: SOI, an APP0 and a DQT of `table` bytes, then a frame header.
    fn jpeg_start(sof: u8, precision: u8, width: u16, height: u16, components: u8) -> Vec<u8> {
        let mut j = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, b'J', b'F'];
        j.extend([0xFF, 0xFF, 0xDB, 0, 3, 0]);
        j.extend([0xFF, sof]);
        j.extend((8 + 3 * u16::from(components)).to_be_bytes());
        j.push(precision);
        j.extend(height.to_be_bytes());
        j.extend(width.to_be_bytes());
        j.push(components);
        for c in 1..=components {
            j.extend([c, 0x11, 0]);
        }
        j.extend([0xFF, 0xDA]);
        j
    }

    #[test]
    fn swp_jpeg_roundtrips_and_its_header_is_checked() {
        assert_eq!(codec_name(CODEC_JPEG), Some("jpeg"));
        for (sof, components) in [(0xC0, 3), (0xC1, 1), (0xC2, 3)] {
            assert_eq!(
                JpegHeader::parse(&jpeg_start(sof, 8, 640, 2, components)),
                Some(JpegHeader {
                    width: 640,
                    height: 2,
                    components
                }),
                "{sof:#x}"
            );
        }
        let ok = jpeg_start(0xC0, 8, 64, 48, 3);
        let mut cut = ok.clone();
        cut.truncate(20);
        let mut no_frame = ok[..14].to_vec();
        no_frame.extend([0xFF, 0xDA, 0, 2]);
        let mut short_length = ok[..2].to_vec();
        short_length.extend([0xFF, 0xE0, 0, 1, 0]);
        for (what, bad) in [
            ("no SOI", ok[2..].to_vec()),
            ("lossless", jpeg_start(0xC3, 8, 64, 48, 3)),
            ("arithmetic", jpeg_start(0xC9, 8, 64, 48, 3)),
            ("hierarchical", jpeg_start(0xC5, 8, 64, 48, 3)),
            ("12 bits", jpeg_start(0xC1, 12, 64, 48, 3)),
            ("CMYK", jpeg_start(0xC0, 8, 64, 48, 4)),
            ("no components", jpeg_start(0xC0, 8, 64, 48, 0)),
            ("a DNL's height", jpeg_start(0xC0, 8, 64, 0, 3)),
            ("too wide", jpeg_start(0xC0, 8, MAX_SIDE + 1, 48, 3)),
            ("cut short", cut),
            ("a scan before the frame", no_frame),
            ("a length under 2", short_length),
            ("nothing", vec![]),
        ] {
            assert_eq!(JpegHeader::parse(&bad), None, "{what}");
        }
        let m = DisplayMessage::Codec(Codec {
            surface: 1,
            codec: CODEC_JPEG,
            x: 3,
            y: 4,
            width: 64,
            height: 48,
            payload: ok,
        });
        assert_eq!(DisplayMessage::decode(&m.encode()), Ok(m));
    }

    #[test]
    fn debug_hides_the_payload() {
        let c = DisplayMessage::Codec(Codec {
            surface: 1,
            codec: CODEC_ZSTD_RAW,
            x: 0,
            y: 0,
            width: 1,
            height: 1,
            payload: vec![0xAB; 3],
        });
        assert!(format!("{c:?}").contains("payload_len: 3"));
    }
}
