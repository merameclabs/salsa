//! The display model: the display rules (README §6b),
//! checked on every message before it changes anything; the epoch's surfaces, as RGBA bytes; the
//! output, which is the picture; and the damage since the last picture.
//!
//! - **A single-surface epoch** (VNC): its one surface is the output.
//! - **A layout epoch** (RDP): a `Layout` makes the output, opaque black; surfaces are placed on
//!   it, and it shows black where none covers it, and the one placed last where they overlap. It
//!   is recomposed only where something changed.
//! - **The codecs:** zstd-raw (RGBA), uncompressed (B, G, R and an ignored byte), and RDP's
//!   planar, clearcodec, progressive and alpha streams, decoded with ironrdp-graphics within the
//!   rect the rules checked. The output is opaque, so alpha changes no pixel.
//! - **Codec state**: ClearCodec's caches and every surface's Progressive
//!   tiles belong to the epoch. A `Layout` keeps them; a `DeleteSurface` drops that surface's
//!   Progressive tiles. A tile keeps its coefficients only until its final pass (T5f): then only
//!   its sub-band reference stays, which a difference tile reads.
//! - **The cache** (rule 7): bitmaps by slot, which survive `Layout` and `DeleteSurface`.
//! - **H.264** (rules 6 and 8): each surface's views form one stream, decoded
//!   by that surface's OpenH264 decoder, made at its first view and dropped at an `Epoch`, its
//!   `DeleteSurface` or a new `CreateSurface`. Its first view is an IDR with its SPS and PPS. A
//!   main view's region rects are converted with FreeRDP's matrix; an auxiliary view's picture is
//!   decoded and dropped. That is a build with the `h264-decoder` feature: the builds Salsa ships
//!   have no decoder, and fail at a view or only count it ([`crate::h264`]).
//! - **Damage is what changed,** in output pixels: each rect a codec, a fill or a paste draws adds
//!   the bounding box of the pixels it actually changed, moved by its surface's place and clipped
//!   to the output.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use ironrdp_graphics::clearcodec::ClearCodecDecoder;
use ironrdp_graphics::progressive::{ProgressiveDecoder, TILE_DIM, context_stream};

use crate::standing::Standing;
use crate::tiles::{Refining, Tiles};
use ironrdp_graphics::rdp6::BitmapStreamDecoder;
use ironrdp_graphics::rfx::{MessageDecoder, TILE_RGBA_LEN, TILE_SIZE, TileDecoder};
use nix::time::{ClockId, clock_gettime};
use salsa_h264::{AvcCodec, ViewKind};
use salsa_ipc::picture::{MAX_DAMAGE_RECTS, Rect};
use salsa_proto::display::{
    BitmapHeader, CODEC_ALPHA, CODEC_AVC420, CODEC_AVC444, CODEC_AVC444V2, CODEC_BITMAP,
    CODEC_CLEARCODEC, CODEC_JPEG, CODEC_NSCODEC, CODEC_PLANAR, CODEC_PROGRESSIVE, CODEC_REMOTEFX,
    CODEC_UNCOMPRESSED, CODEC_ZSTD_RAW, DisplayMessage, Joiner, JpegHeader, NscodecHeader,
    codec_name,
};

use crate::h264::Stream;

/// A legacy bitmap's pixels as decoded (codec 10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pixel {
    /// RGB555, u16 LE.
    Rgb555,
    /// RGB565, u16 LE.
    Rgb565,
    /// B, G, R.
    Bgr,
    /// B, G, R and an ignored byte.
    Bgrx,
    /// R, G, B: the RDP 6.0 decoder's.
    Rgb,
}

impl Pixel {
    fn bytes(self) -> usize {
        match self {
            Self::Rgb555 | Self::Rgb565 => 2,
            Self::Bgr | Self::Rgb => 3,
            Self::Bgrx => 4,
        }
    }

    /// One pixel as RGBA, opaque: 5 and 6 bits widened by their top bits, as FreeRDP does.
    fn rgba(self, px: &[u8]) -> [u8; 4] {
        let five = |v: u16| {
            let v = (v & 0x1f) as u8;
            (v << 3) | (v >> 2)
        };
        match self {
            Self::Rgb555 => {
                let v = u16::from_le_bytes([px[0], px[1]]);
                [five(v >> 10), five(v >> 5), five(v), 255]
            }
            Self::Rgb565 => {
                let v = u16::from_le_bytes([px[0], px[1]]);
                let g = ((v >> 5) & 0x3f) as u8;
                [five(v >> 11), (g << 2) | (g >> 4), five(v), 255]
            }
            Self::Bgr | Self::Bgrx => [px[2], px[1], px[0], 255],
            Self::Rgb => [px[0], px[1], px[2], 255],
        }
    }
}

/// The most bytes the cache's bitmaps hold together (rule 7).
pub use salsa_proto::display::MAX_CACHE_BYTES;
/// The most surfaces a layout epoch holds at once, and the most pixels they hold together.
pub use salsa_proto::display::{MAX_SURFACE_PIXELS, MAX_SURFACES};
/// The decode times kept for the stats, for each codec.
const DECODE_TIMES: usize = 1000;

/// A message broke display rule `rule` (1–8). `detail` names sizes and ids, never pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleError {
    pub rule: u8,
    pub detail: String,
}

impl std::fmt::Display for RuleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "display rule {}: {}", self.rule, self.detail)
    }
}

fn broke(rule: u8, detail: impl Into<String>) -> RuleError {
    RuleError {
        rule,
        detail: detail.into(),
    }
}

/// A surface, or the output: RGBA, rows top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Surface {
    pub id: u16,
    pub width: u16,
    pub height: u16,
    pub pixels: Vec<u8>,
}

impl Surface {
    /// An opaque black surface.
    fn black(id: u16, width: u16, height: u16) -> Self {
        let mut pixels = vec![0u8; usize::from(width) * usize::from(height) * 4];
        for alpha in pixels.iter_mut().skip(3).step_by(4) {
            *alpha = 255;
        }
        Self {
            id,
            width,
            height,
            pixels,
        }
    }

    /// The pixels as R, G, B, rows top to bottom.
    pub fn rgb(&self) -> Vec<u8> {
        self.pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|px| [px[0], px[1], px[2]])
            .collect()
    }

    /// The whole surface, as a rect.
    pub fn rect(&self) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        }
    }
}

/// What a `FrameEnd` made ready: a picture of the output, with `frame` the newest display frame
/// in it. `whole` after an epoch's first `FrameEnd`. `size` is the output's, which the damage's
/// rects lie in: a `Layout` may have resized it since the last picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ready {
    pub frame: u64,
    pub whole: bool,
    pub size: (u16, u16),
}

/// A layout epoch's surface: its pixels, and where it is placed, if it is.
#[derive(Debug)]
struct Placed {
    surface: Surface,
    /// Its top left on the output, and when it was placed: the one placed last shows on top.
    place: Option<(u16, u16, u64)>,
}

impl Placed {
    /// Its rect on the output, if placed: not clipped.
    fn on_output(&self) -> Option<(i64, i64, i64, i64)> {
        self.place.map(|(x, y, _)| {
            (
                i64::from(x),
                i64::from(y),
                i64::from(x) + i64::from(self.surface.width),
                i64::from(y) + i64::from(self.surface.height),
            )
        })
    }
}

/// A layout epoch: the output and the surfaces placed on it.
#[derive(Debug)]
struct Layout {
    output: Surface,
    surfaces: HashMap<u16, Placed>,
    /// Their summed area.
    pixels: u64,
    /// The last placing's number.
    placed: u64,
}

impl Layout {
    /// `(x0, y0, x1, y1)` clipped to the output, if anything of it is left.
    fn clip(&self, (x0, y0, x1, y1): (i64, i64, i64, i64)) -> Option<Rect> {
        let (w, h) = (i64::from(self.output.width), i64::from(self.output.height));
        let (x0, y0, x1, y1) = (x0.max(0), y0.max(0), x1.min(w), y1.min(h));
        (x0 < x1 && y0 < y1).then(|| Rect {
            x: x0 as u16,
            y: y0 as u16,
            width: (x1 - x0) as u16,
            height: (y1 - y0) as u16,
        })
    }

    /// Recomposes `rect` of the output: black, then each placed surface in the order placed.
    fn compose(&mut self, rect: Rect) {
        let stride = usize::from(self.output.width) * 4;
        let (x0, x1) = (usize::from(rect.x), rect.right() as usize);
        let mut order: Vec<&Placed> = self
            .surfaces
            .values()
            .filter(|p| p.place.is_some())
            .collect();
        order.sort_by_key(|p| p.place.map(|(_, _, n)| n));
        // Nothing under the last surface that covers all of `rect` shows: not the black, and not
        // the surfaces placed before it.
        let covers = |p: &&Placed| {
            p.on_output().is_some_and(|(sx0, sy0, sx1, sy1)| {
                sx0 <= i64::from(rect.x)
                    && sy0 <= i64::from(rect.y)
                    && i64::from(rect.right()) <= sx1
                    && i64::from(rect.bottom()) <= sy1
            })
        };
        let covering = order.iter().rposition(covers);
        if covering.is_none() {
            for y in usize::from(rect.y)..rect.bottom() as usize {
                for px in self.output.pixels[y * stride + x0 * 4..y * stride + x1 * 4]
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                {
                    px.copy_from_slice(&[0, 0, 0, 255]);
                }
            }
        }
        for p in &order[covering.unwrap_or(0)..] {
            let (px, py, _) = p.place.expect("placed");
            let s = &p.surface;
            // The part of `rect` this surface covers, in output pixels.
            let cx0 = x0.max(usize::from(px));
            let cx1 = x1.min(usize::from(px) + usize::from(s.width));
            let cy0 = usize::from(rect.y).max(usize::from(py));
            let cy1 = (rect.bottom() as usize).min(usize::from(py) + usize::from(s.height));
            if cx0 >= cx1 || cy0 >= cy1 {
                continue;
            }
            let sstride = usize::from(s.width) * 4;
            for y in cy0..cy1 {
                let from = (y - usize::from(py)) * sstride + (cx0 - usize::from(px)) * 4;
                let to = y * stride + cx0 * 4;
                let n = (cx1 - cx0) * 4;
                self.output.pixels[to..to + n].copy_from_slice(&s.pixels[from..from + n]);
            }
        }
    }
}

/// The epoch's shape, decided by its first message after the `Epoch` (rule 2).
#[derive(Debug, Default)]
enum Shape {
    #[default]
    Undecided,
    Single(Surface),
    Layout(Layout),
}

/// A cache slot's bitmap: RGBA, rows top to bottom.
struct Cached {
    width: u16,
    height: u16,
    pixels: Vec<u8>,
}

/// One codec's decode times, for the stats: the decoder's time alone, over its last
/// [`DECODE_TIMES`] `Codec` messages. Planar's, ClearCodec's and Progressive's are the decoding
/// thread's CPU time ([`CpuClock`]): their target is a share of a core (T5f), which a busy machine
/// doesn't change, where it stretches the wall clock's by the time the thread waited for a CPU.
/// H.264's is the wall clock's: its target is the decoder's lag (T7).
#[derive(Debug, Default)]
pub struct DecodeTimes(VecDeque<f64>);

impl DecodeTimes {
    fn add(&mut self, started: Instant) {
        self.push(started.elapsed());
    }

    fn add_cpu(&mut self, started: CpuClock) {
        self.push(started.elapsed());
    }

    fn push(&mut self, took: Duration) {
        if self.0.len() == DECODE_TIMES {
            self.0.pop_front();
        }
        self.0.push_back(took.as_secs_f64() * 1000.0);
    }

    /// No decode was timed.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `{"n", "p50", "p95"}`, in milliseconds.
    pub fn json(&self) -> serde_json::Value {
        let mut sorted: Vec<f64> = self.0.iter().copied().collect();
        sorted.sort_by(f64::total_cmp);
        let at = |q: f64| {
            if sorted.is_empty() {
                return serde_json::Value::Null;
            }
            let i = ((sorted.len() as f64 * q).ceil() as usize).clamp(1, sorted.len()) - 1;
            serde_json::json!((sorted[i] * 1000.0).round() / 1000.0)
        };
        serde_json::json!({"n": sorted.len(), "p50": at(0.5), "p95": at(0.95)})
    }
}

/// The calling thread's CPU time (`CLOCK_THREAD_CPUTIME_ID`) when a decode began. The decoders
/// run on the calling thread alone.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CpuClock(Duration);

impl CpuClock {
    pub(crate) fn now() -> Self {
        Self(thread_cpu())
    }

    /// The thread's CPU time since [`CpuClock::now`].
    pub(crate) fn elapsed(self) -> Duration {
        thread_cpu().saturating_sub(self.0)
    }
}

/// The calling thread's CPU time; zero if the clock can't be read (it always can on Linux).
fn thread_cpu() -> Duration {
    clock_gettime(ClockId::CLOCK_THREAD_CPUTIME_ID).map_or(Duration::ZERO, Duration::from)
}

/// The display model.
#[derive(Default)]
pub struct Model {
    /// Joins each `Codec`'s `CodecPart`s to it (rule 9).
    joiner: Joiner,
    /// Whether the epoch's picture stands on one frame (standing.rs).
    standing: Standing,
    last_epoch: u64,
    last_frame: u64,
    shape: Shape,
    /// The frame open, if any.
    open: Option<u64>,
    /// The epoch's first `FrameEnd` hasn't come yet: nothing may be offered.
    fresh: bool,
    /// What changed since the last [`Model::take_damage`].
    damage: Damage,
    /// zstd's decompression context, kept across messages.
    zstd: Option<zstd::bulk::Decompressor<'static>>,
    /// Planar's decoder, kept across messages.
    planar: BitmapStreamDecoder,
    /// ClearCodec's decoder: its V-bar and glyph caches are the epoch's, whatever the surface.
    /// Made at the epoch's first ClearCodec payload: the caches are over a megabyte, and most
    /// epochs never see one.
    clearcodec: Option<ClearCodecDecoder>,
    /// Progressive's decoder, for the epoch: it keeps each surface's tiles by the surface's id.
    progressive: ProgressiveDecoder,
    /// RemoteFX's (RemoteFX and NSCodec): the stream's entropy, and one tile's buffers.
    remotefx: MessageDecoder,
    rfx_tiles: TileDecoder,
    /// NSCodec's planes, kept across messages.
    nsc_planes: [Vec<u8>; 4],
    /// Each surface's H.264 stream (rule 8), by the surface's id.
    h264: HashMap<u16, Stream>,
    /// Set by `salsa rdp probe` in a build with no H.264 decoder ([`crate::h264::DECODES`]): an avc
    /// payload is checked (rules 6 and 8) and its views counted, and nothing of it is drawn,
    /// where it would break rule 6 as a view that doesn't decode. The probe then says what a
    /// host sends, for a lean session, whose H.264 only the browser decodes.
    pub count_h264: bool,
    /// The surfaces whose H.264 stream has started, while its views are only counted.
    h264_counted: std::collections::HashSet<u16>,
    /// The epoch's cache (rule 7): bitmaps by slot, and their summed bytes.
    cache: HashMap<u16, Cached>,
    cache_bytes: u64,
    /// A rect's pixels, decoded: RGBA.
    scratch: Vec<u8>,
    /// A Planar rect's RGB.
    rgb: Vec<u8>,
    /// Counts, for the stats.
    pub frames: u64,
    pub epochs: u64,
    /// Planar's decode times.
    pub decode_ms: DecodeTimes,
    pub clearcodec_ms: DecodeTimes,
    pub progressive_ms: DecodeTimes,
    pub remotefx_ms: DecodeTimes,
    pub nscodec_ms: DecodeTimes,
    pub jpeg_ms: DecodeTimes,
    /// The H.264 views decoded, and each view's decode and conversion time.
    pub h264_views: u64,
    pub h264_ms: DecodeTimes,
    /// The picture's tile hashes, kept current at each picture made ready, and the
    /// tiles changed since a `Done` took them.
    pub tiles: Tiles,
    /// Progressive's tiles still being refined, and the passes decoded.
    pub refining: Refining,
}

impl Model {
    /// The picture: a single-surface epoch's surface, or a layout epoch's output.
    pub fn picture(&self) -> Option<&Surface> {
        picture_of(&self.shape)
    }

    /// Every surface that exists, in order of id: a single-surface epoch's one, or a layout
    /// epoch's, placed or not.
    pub fn surfaces(&self) -> Vec<&Surface> {
        match &self.shape {
            Shape::Undecided => Vec::new(),
            Shape::Single(s) => vec![s],
            Shape::Layout(l) => {
                let mut all: Vec<&Surface> = l.surfaces.values().map(|p| &p.surface).collect();
                all.sort_by_key(|s| s.id);
                all
            }
        }
    }

    /// The cache's filled slots, and their bitmaps' summed bytes.
    pub fn cache(&self) -> (usize, u64) {
        (self.cache.len(), self.cache_bytes)
    }

    /// The decode times by codec name, `{"n", "p50", "p95"}` each, for the codecs seen.
    pub fn decode_json(&self) -> serde_json::Value {
        let times = [
            ("planar", &self.decode_ms),
            ("clearcodec", &self.clearcodec_ms),
            ("progressive", &self.progressive_ms),
            ("remotefx", &self.remotefx_ms),
            ("nscodec", &self.nscodec_ms),
            ("jpeg", &self.jpeg_ms),
            ("h264", &self.h264_ms),
        ];
        times
            .into_iter()
            .filter(|(_, t)| !t.is_empty())
            .map(|(name, t)| (name.to_owned(), t.json()))
            .collect::<serde_json::Map<_, _>>()
            .into()
    }

    /// Progressive's state (T5f): the tiles that hold their coefficients and signs, those whose
    /// newest pass isn't final (about 36 KB each), and the sub-band references, one a tile that
    /// has taken data (24 KB each), which a difference tile reads.
    pub fn progressive_state(&self) -> (usize, usize) {
        (
            self.progressive.tile_states(),
            self.progressive.tile_references(),
        )
    }

    /// The H.264 decoders open now: one a surface whose stream has started.
    pub fn h264_decoders(&self) -> usize {
        self.h264.len()
    }

    /// Between an `Epoch` and that epoch's first `FrameEnd`: the output is half-drawn.
    pub fn half_drawn(&self) -> bool {
        self.fresh
    }

    /// Inside a frame, between its `FrameBegin` and its `FrameEnd`: the output holds what the
    /// frame has drawn so far.
    pub fn frame_open(&self) -> bool {
        self.open.is_some()
    }

    /// Hashes again the tiles a change outside a frame touched, as a `FrameEnd` would: a
    /// `DeleteSurface` or a `MapSurfaceToOutput` between frames changes the picture an
    /// observation takes (Windows deletes its logon screen's surface and makes the desktop's
    /// seconds later, the output black meanwhile), and the edge's record hears of it from the
    /// `Done` this makes. Nothing while a frame is open, before the epoch's first `FrameEnd`, or
    /// after a `Layout` that resized the output (its `FrameEnd` makes the new grid). The damage
    /// stays for the next picture `salsa encode` is offered. Whether a tile's hash changed.
    pub fn recompose(&mut self) -> bool {
        if self.open.is_some() || self.fresh || self.damage.0.is_empty() {
            return false;
        }
        match picture_of(&self.shape) {
            Some(p) if (p.width, p.height) == self.tiles.size() => {
                self.tiles
                    .update(&p.pixels, p.width, p.height, &self.damage.0, false)
            }
            _ => false,
        }
    }

    /// Applies one message. A `FrameEnd` that left damage, or the epoch's first, makes a picture
    /// ready. A message that breaks a rule changes nothing.
    pub fn apply(&mut self, m: &DisplayMessage) -> Result<Option<Ready>, RuleError> {
        if self.last_epoch == 0 && !matches!(m, DisplayMessage::Epoch { .. }) {
            return Err(broke(1, format!("a {} before the first Epoch", m.name())));
        }
        // Rule 9: a `CodecPart` waits, inside a frame, for its `Codec`, which comes joined.
        if matches!(m, DisplayMessage::CodecPart(_)) && self.open.is_none() {
            return Err(broke(3, "a CodecPart outside a frame"));
        }
        match self.joiner.join(m) {
            Ok(Some(joined)) => self.apply_joined(&joined),
            Ok(None) => Ok(None),
            Err(e) => Err(broke(9, e.0)),
        }
    }

    /// [`Model::apply`] of a message whose parts are joined.
    fn apply_joined(&mut self, m: &DisplayMessage) -> Result<Option<Ready>, RuleError> {
        let applied = self.apply_one(m);
        // What the message leaves behind, once it is applied (standing.rs). One that broke a
        // rule ends the stream.
        if applied.is_ok() {
            self.stand(m);
        }
        applied
    }

    /// Tells [`Standing`] of `m`, which was applied. A Progressive `Codec` told it as it was
    /// decoded ([`Model::progressive`]).
    fn stand(&mut self, m: &DisplayMessage) {
        match m {
            DisplayMessage::Epoch { .. } => self.standing.epoch(),
            DisplayMessage::FrameBegin { .. } => self.standing.frame_begin(),
            DisplayMessage::FrameEnd { frame } => {
                // The one surface there is, at the output's top left and of its size.
                let only = match &self.shape {
                    Shape::Layout(l) if l.surfaces.len() == 1 => {
                        l.surfaces.iter().next().and_then(|(id, p)| {
                            let s = &p.surface;
                            let whole = p.place.is_some_and(|(x, y, _)| (x, y) == (0, 0))
                                && (s.width, s.height) == (l.output.width, l.output.height);
                            let tiles = usize::from(s.width.div_ceil(TILE_DIM))
                                * usize::from(s.height.div_ceil(TILE_DIM));
                            whole.then_some((*id, tiles))
                        })
                    }
                    _ => None,
                };
                self.standing.frame_end(*frame, only);
            }
            DisplayMessage::Layout { .. }
            | DisplayMessage::CreateSurface { .. }
            | DisplayMessage::MapSurfaceToOutput { .. } => self.standing.structure(m.name()),
            DisplayMessage::SolidFill { surface, rects, .. } => {
                if let Some(size) = self.surface_ref(*surface).map(|s| (s.width, s.height)) {
                    let rects = rects.as_chunks::<4>().0.iter().copied();
                    self.standing.draw(*surface, size, rects);
                }
            }
            DisplayMessage::Codec(c) => match c.codec {
                CODEC_PROGRESSIVE => {}
                CODEC_UNCOMPRESSED | CODEC_PLANAR => {
                    if let Some(size) = self.surface_ref(c.surface).map(|s| (s.width, s.height)) {
                        let rect = [c.x, c.y, c.width, c.height];
                        self.standing.draw(c.surface, size, std::iter::once(rect));
                    }
                }
                other => self.standing.other(&format!("Codec of codec {other}")),
            },
            _ => self.standing.other(m.name()),
        }
    }

    /// The newest frame the picture stands on, if the epoch has one, and the messages that go
    /// in the place of everything drawn before it: a decoder that takes the epoch's structure,
    /// then that frame with these at its start, then what follows, draws what one that took the
    /// whole stream does (standing.rs). None while a frame is open.
    pub fn stands_on(&self) -> Option<(u64, Vec<DisplayMessage>)> {
        let alone = self.standing.alone().filter(|_| self.open.is_none())?;
        let mut lead = Vec::new();
        if alone.needs_context {
            let s = self.surface_ref(alone.surface)?;
            let layout = self.progressive.band_layout(alone.surface)?;
            lead.push(DisplayMessage::Codec(salsa_proto::display::Codec {
                surface: alone.surface,
                codec: CODEC_PROGRESSIVE,
                x: 0,
                y: 0,
                width: s.width,
                height: s.height,
                payload: context_stream(layout).to_vec(),
            }));
        }
        Some((alone.frame, lead))
    }

    /// Why the newest frame isn't one the picture stands on, when it isn't: for the log.
    pub fn stands_on_none(&self) -> Option<&str> {
        self.standing.why_not()
    }

    fn apply_one(&mut self, m: &DisplayMessage) -> Result<Option<Ready>, RuleError> {
        match m {
            DisplayMessage::Epoch { epoch, .. } => {
                if *epoch <= self.last_epoch {
                    return Err(broke(1, format!("epoch {epoch} after {}", self.last_epoch)));
                }
                if self.open.is_some() {
                    return Err(broke(3, "an Epoch inside a frame"));
                }
                self.last_epoch = *epoch;
                // Everything goes: the surfaces, the cache and the codecs' state.
                self.shape = Shape::Undecided;
                self.clearcodec = None;
                self.progressive = ProgressiveDecoder::new();
                self.refining.clear();
                self.h264.clear();
                self.h264_counted.clear();
                self.cache.clear();
                self.cache_bytes = 0;
                self.fresh = true;
                self.epochs += 1;
                Ok(None)
            }
            DisplayMessage::CreateSurface {
                surface,
                width,
                height,
            } => self.create_surface(*surface, *width, *height),
            DisplayMessage::Layout { width, height } => self.layout(*width, *height),
            DisplayMessage::DeleteSurface { surface } => {
                let l = layout_of(&mut self.shape, "DeleteSurface")?;
                let Some(p) = l.surfaces.remove(surface) else {
                    return Err(missing("DeleteSurface", *surface));
                };
                l.pixels -= u64::from(p.surface.width) * u64::from(p.surface.height);
                // Its Progressive tiles and its H.264 stream go with it: a surface made again
                // starts from none.
                self.progressive.delete_surface(*surface);
                self.refining.delete_surface(*surface);
                self.h264.remove(surface);
                self.h264_counted.remove(surface);
                if let Some(area) = p.on_output().and_then(|r| l.clip(r)) {
                    l.compose(area);
                    self.damage.add(area);
                }
                Ok(None)
            }
            DisplayMessage::MapSurfaceToOutput { surface, x, y } => {
                let l = layout_of(&mut self.shape, "MapSurfaceToOutput")?;
                let Some(p) = l.surfaces.get_mut(surface) else {
                    return Err(missing("MapSurfaceToOutput", *surface));
                };
                l.placed += 1;
                let old = p.on_output();
                p.place = Some((*x, *y, l.placed));
                let new = p.on_output().expect("placed");
                let areas: Vec<Rect> = [old, Some(new)]
                    .into_iter()
                    .flatten()
                    .filter_map(|r| l.clip(r))
                    .collect();
                for area in areas {
                    l.compose(area);
                    self.damage.add(area);
                }
                Ok(None)
            }
            DisplayMessage::FrameBegin { frame } => {
                if self.open.is_some() {
                    return Err(broke(4, "a FrameBegin inside a frame"));
                }
                if *frame <= self.last_frame {
                    return Err(broke(4, format!("frame {frame} after {}", self.last_frame)));
                }
                self.open = Some(*frame);
                self.last_frame = *frame;
                // A Progressive stream may reuse tiles an earlier payload of its frame sent.
                self.progressive.begin_frame();
                Ok(None)
            }
            DisplayMessage::FrameEnd { frame } => {
                if self.open != Some(*frame) {
                    return Err(broke(
                        4,
                        format!("FrameEnd {frame} for frame {:?}", self.open),
                    ));
                }
                let Some(all) = self.picture().map(Surface::rect) else {
                    return Err(broke(5, "a frame with no output"));
                };
                self.open = None;
                self.progressive.end_frame();
                self.frames += 1;
                let whole = self.fresh;
                if whole {
                    self.fresh = false;
                    self.damage.whole(all);
                } else if self.damage.0.is_empty() {
                    // Nothing changed: no picture, so the encoder's refinement goes on.
                    return Ok(None);
                }
                // The tiles its damage touches are hashed again.
                let picture = picture_of(&self.shape).expect("a frame has an output");
                self.tiles.update(
                    &picture.pixels,
                    picture.width,
                    picture.height,
                    &self.damage.0,
                    whole,
                );
                if !whole {
                    // What was drawn again as it was is no change.
                    let changed: Vec<Rect> = (self.damage.0.iter())
                        .flat_map(|r| self.tiles.trim(*r))
                        .collect();
                    self.damage = Damage::default();
                    self.damage.merge(changed);
                    if self.damage.0.is_empty() {
                        return Ok(None);
                    }
                }
                Ok(Some(Ready {
                    frame: *frame,
                    whole,
                    size: (all.width, all.height),
                }))
            }
            DisplayMessage::Codec(c) => {
                let s = self.drawing(c.surface, "Codec")?;
                let (x, y, w, h) = (c.x, c.y, c.width, c.height);
                within(s, [x, y, w, h], "rect")?;
                let want = usize::from(w) * usize::from(h) * 4;
                match c.codec {
                    CODEC_ZSTD_RAW => self.decompress(&c.payload, want)?,
                    CODEC_UNCOMPRESSED => {
                        if c.payload.len() != want {
                            return Err(broke(
                                6,
                                format!(
                                    "an uncompressed payload of {} bytes for {w}x{h}",
                                    c.payload.len()
                                ),
                            ));
                        }
                        self.scratch.resize(want, 0);
                        let rgba = self.scratch.as_chunks_mut::<4>().0;
                        for (out, px) in rgba.iter_mut().zip(c.payload.as_chunks::<4>().0) {
                            *out = [px[2], px[1], px[0], 255];
                        }
                    }
                    CODEC_PLANAR => self.decode_planar(&c.payload, w, h)?,
                    CODEC_BITMAP => self.decode_bitmap(&c.payload, w, h)?,
                    CODEC_NSCODEC => self.decode_nscodec(&c.payload, w, h)?,
                    CODEC_JPEG => self.decode_jpeg(&c.payload, w, h)?,
                    CODEC_REMOTEFX => {
                        let rect = Rect {
                            x,
                            y,
                            width: w,
                            height: h,
                        };
                        self.remotefx(c.surface, rect, &c.payload)?;
                        return Ok(None);
                    }
                    CODEC_CLEARCODEC => self.decode_clearcodec(&c.payload, w, h)?,
                    CODEC_PROGRESSIVE => {
                        let whole = (s.width, s.height);
                        if (x, y) != (0, 0) || (w, h) != whole {
                            return Err(broke(
                                6,
                                format!(
                                    "a progressive rect of {w}x{h} at ({x}, {y}), not its whole \
                                     {}x{} surface",
                                    whole.0, whole.1
                                ),
                            ));
                        }
                        return self.progressive(c.surface, &c.payload);
                    }
                    CODEC_AVC420 | CODEC_AVC444 | CODEC_AVC444V2 => {
                        return self.avc(c.surface, c.codec, &c.payload);
                    }
                    CODEC_ALPHA => {
                        // Opacity only, and the output is opaque: checked, and nothing drawn.
                        return match ironrdp_graphics::alpha::decode(&c.payload, w, h, |_, _| {}) {
                            Ok(()) => Ok(None),
                            Err(e) => Err(broke(
                                6,
                                format!("an alpha payload that doesn't decode for {w}x{h}: {e}"),
                            )),
                        };
                    }
                    other => return Err(broke(5, format!("codec {other}"))),
                }
                let rect = Rect {
                    x,
                    y,
                    width: w,
                    height: h,
                };
                if let Some(changed) = self.draw(c.surface, rect) {
                    self.surface_damage(c.surface, changed);
                }
                Ok(None)
            }
            DisplayMessage::SolidFill {
                surface,
                color,
                rects,
            } => {
                layout_of(&mut self.shape, "SolidFill")?;
                let s = self.drawing(*surface, "SolidFill")?;
                for r in rects.as_chunks::<4>().0 {
                    within(s, *r, "fill")?;
                }
                let rgba = [color[0], color[1], color[2], 255];
                let mut line = std::mem::take(&mut self.scratch);
                for &[x, y, width, height] in rects.as_chunks::<4>().0 {
                    line.clear();
                    line.extend(std::iter::repeat_n(rgba, usize::from(width)).flatten());
                    let rect = Rect {
                        x,
                        y,
                        width,
                        height,
                    };
                    let s = find_mut(&mut self.shape, *surface).expect("checked above");
                    if let Some(changed) = blit_changes(s, rect, |_| &line[..]) {
                        self.surface_damage(*surface, changed);
                    }
                }
                self.scratch = line;
                Ok(None)
            }
            DisplayMessage::SurfaceToCache {
                surface,
                slot,
                rect,
            } => {
                layout_of(&mut self.shape, "SurfaceToCache")?;
                let Some(s) = self.surface_ref(*surface) else {
                    return Err(missing("SurfaceToCache", *surface));
                };
                within(s, *rect, "cache store")?;
                let [x, y, width, height] = *rect;
                let bytes = u64::from(width) * u64::from(height) * 4;
                // The slot's old bitmap is gone before the new one is counted.
                let old = self.cache.get(slot).map_or(0, |c| c.pixels.len() as u64);
                if self.cache_bytes - old + bytes > MAX_CACHE_BYTES {
                    return Err(broke(
                        7,
                        format!(
                            "a {width}x{height} bitmap for slot {slot} beyond the cache's budget: \
                             {} slots of {} bytes",
                            self.cache.len(),
                            self.cache_bytes
                        ),
                    ));
                }
                let row = usize::from(width) * 4;
                let mut pixels = Vec::with_capacity(bytes as usize);
                for r in 0..usize::from(height) {
                    let at = ((usize::from(y) + r) * usize::from(s.width) + usize::from(x)) * 4;
                    pixels.extend_from_slice(&s.pixels[at..at + row]);
                }
                self.cache_bytes = self.cache_bytes - old + bytes;
                self.cache.insert(
                    *slot,
                    Cached {
                        width,
                        height,
                        pixels,
                    },
                );
                Ok(None)
            }
            DisplayMessage::CacheToSurface {
                slot,
                surface,
                points,
            } => {
                layout_of(&mut self.shape, "CacheToSurface")?;
                let s = self.drawing(*surface, "CacheToSurface")?;
                let Some(bitmap) = self.cache.get(slot) else {
                    return Err(broke(
                        5,
                        format!("a CacheToSurface from slot {slot}, which is empty"),
                    ));
                };
                let (width, height) = (bitmap.width, bitmap.height);
                for p in points.as_chunks::<2>().0 {
                    within(s, [p[0], p[1], width, height], "paste")?;
                }
                let row = usize::from(width) * 4;
                for &[x, y] in points.as_chunks::<2>().0 {
                    let rect = Rect {
                        x,
                        y,
                        width,
                        height,
                    };
                    let bitmap = &self.cache[slot];
                    let s = find_mut(&mut self.shape, *surface).expect("checked above");
                    let changed = blit_changes(s, rect, |r| &bitmap.pixels[r * row..(r + 1) * row]);
                    if let Some(changed) = changed {
                        self.surface_damage(*surface, changed);
                    }
                }
                Ok(None)
            }
            // The stream a model takes is unpacked: only a viewer that asked gets `Packed`, and
            // unpacks it before the rules.
            DisplayMessage::Packed { .. } => {
                Err(broke(2, "a Packed message, which comes unpacked here"))
            }
            // `apply` joins every part into its `Codec`.
            DisplayMessage::CodecPart(_) => Err(broke(9, "a CodecPart that wasn't joined")),
            DisplayMessage::EvictCache { slot } => {
                layout_of(&mut self.shape, "EvictCache")?;
                let Some(old) = self.cache.remove(slot) else {
                    return Err(broke(
                        5,
                        format!("an EvictCache for slot {slot}, which is empty"),
                    ));
                };
                self.cache_bytes -= old.pixels.len() as u64;
                Ok(None)
            }
            DisplayMessage::SurfaceToSurface {
                source,
                rect,
                destination,
                points,
            } => {
                let src = self.drawing(*source, "SurfaceToSurface")?;
                let (sw, sh) = (u32::from(src.width), u32::from(src.height));
                let dst = self.drawing(*destination, "SurfaceToSurface")?;
                let (dw, dh) = (u32::from(dst.width), u32::from(dst.height));
                let [sx, sy, w, h] = *rect;
                if u32::from(sx) + u32::from(w) > sw || u32::from(sy) + u32::from(h) > sh {
                    return Err(broke(
                        5,
                        format!("a source rect at ({sx}, {sy}) outside its surface"),
                    ));
                }
                for p in points.as_chunks::<2>().0 {
                    if u32::from(p[0]) + u32::from(w) > dw || u32::from(p[1]) + u32::from(h) > dh {
                        return Err(broke(
                            5,
                            format!("a copy to ({}, {}) outside its surface", p[0], p[1]),
                        ));
                    }
                }
                // Through a temporary buffer: the source as it was before any of the copy.
                let mut copy = std::mem::take(&mut self.scratch);
                let src = self.surface_ref(*source).expect("checked above");
                let row = usize::from(w) * 4;
                copy.clear();
                for r in 0..usize::from(h) {
                    let at = ((usize::from(sy) + r) * usize::from(src.width) + usize::from(sx)) * 4;
                    copy.extend_from_slice(&src.pixels[at..at + row]);
                }
                for p in points.as_chunks::<2>().0 {
                    let to = Rect {
                        x: p[0],
                        y: p[1],
                        width: w,
                        height: h,
                    };
                    let s = self.surface_mut(*destination).expect("checked above");
                    blit(&copy, usize::from(w), s, to);
                    self.surface_damage(*destination, to);
                }
                self.scratch = copy;
                Ok(None)
            }
        }
    }

    fn create_surface(
        &mut self,
        id: u16,
        width: u16,
        height: u16,
    ) -> Result<Option<Ready>, RuleError> {
        // A new surface starts a new H.264 stream (rule 8).
        self.h264.remove(&id);
        self.h264_counted.remove(&id);
        match &mut self.shape {
            Shape::Undecided => {
                if self.open.is_some() {
                    return Err(broke(
                        3,
                        "a single-surface epoch's CreateSurface inside a frame",
                    ));
                }
                // The codec bounds each side to 8192.
                self.shape = Shape::Single(Surface::black(id, width, height));
                Ok(None)
            }
            Shape::Single(_) => Err(broke(2, "a second surface in a single-surface epoch")),
            Shape::Layout(l) => {
                if l.surfaces.contains_key(&id) {
                    return Err(broke(
                        2,
                        format!("a CreateSurface for surface {id}, which exists"),
                    ));
                }
                let area = u64::from(width) * u64::from(height);
                if l.surfaces.len() >= MAX_SURFACES || l.pixels + area > MAX_SURFACE_PIXELS {
                    return Err(broke(
                        2,
                        format!(
                            "a {width}x{height} surface beyond the budgets: {} surfaces of {} \
                             pixels",
                            l.surfaces.len(),
                            l.pixels
                        ),
                    ));
                }
                l.pixels += area;
                l.surfaces.insert(
                    id,
                    Placed {
                        surface: Surface::black(id, width, height),
                        place: None,
                    },
                );
                Ok(None)
            }
        }
    }

    fn layout(&mut self, width: u16, height: u16) -> Result<Option<Ready>, RuleError> {
        if self.open.is_some() {
            return Err(broke(3, "a Layout inside a frame"));
        }
        match &mut self.shape {
            Shape::Single(_) => Err(broke(2, "a Layout in a single-surface epoch")),
            Shape::Undecided => {
                self.shape = Shape::Layout(Layout {
                    output: Surface::black(0, width, height),
                    surfaces: HashMap::new(),
                    pixels: 0,
                    placed: 0,
                });
                Ok(None)
            }
            Shape::Layout(l) => {
                // The output resized and black; the surfaces, their pixels and places survive.
                l.output = Surface::black(0, width, height);
                let all = l.output.rect();
                l.compose(all);
                self.damage.whole(all);
                Ok(None)
            }
        }
    }

    fn surface_ref(&self, id: u16) -> Option<&Surface> {
        match &self.shape {
            Shape::Single(s) if s.id == id => Some(s),
            Shape::Layout(l) => l.surfaces.get(&id).map(|p| &p.surface),
            _ => None,
        }
    }

    fn surface_mut(&mut self, id: u16) -> Option<&mut Surface> {
        find_mut(&mut self.shape, id)
    }

    /// The surface `id` names, inside a frame.
    fn drawing(&self, id: u16, what: &str) -> Result<&Surface, RuleError> {
        if self.open.is_none() {
            return Err(broke(3, format!("a {what} outside a frame")));
        }
        self.surface_ref(id).ok_or_else(|| missing(what, id))
    }

    /// Draws `scratch` (RGBA, `rect`'s size) into `rect` of surface `id`: the bounding box of
    /// the pixels that changed, if any did.
    fn draw(&mut self, id: u16, rect: Rect) -> Option<Rect> {
        let pixels = std::mem::take(&mut self.scratch);
        let s = self.surface_mut(id).expect("checked by the caller");
        let row = usize::from(rect.width) * 4;
        let changed = blit_changes(s, rect, |r| &pixels[r * row..(r + 1) * row]);
        self.scratch = pixels;
        changed
    }

    /// Adds `rect` of surface `id` to the damage: the surface's own for a single-surface epoch;
    /// moved by its place, clipped to the output and recomposed for a layout epoch.
    fn surface_damage(&mut self, id: u16, rect: Rect) {
        match &mut self.shape {
            Shape::Single(_) => self.damage.add(rect),
            Shape::Layout(l) => {
                let Some((px, py, _)) = l.surfaces.get(&id).and_then(|p| p.place) else {
                    return;
                };
                let moved = (
                    i64::from(px) + i64::from(rect.x),
                    i64::from(py) + i64::from(rect.y),
                    i64::from(px) + i64::from(rect.right()),
                    i64::from(py) + i64::from(rect.bottom()),
                );
                if let Some(area) = l.clip(moved) {
                    l.compose(area);
                    self.damage.add(area);
                }
            }
            Shape::Undecided => {}
        }
    }

    /// Decompresses a zstd-raw payload into `scratch`: exactly `want` bytes, or rule 6.
    fn decompress(&mut self, payload: &[u8], want: usize) -> Result<(), RuleError> {
        let bad = || broke(6, format!("a payload that isn't {want} bytes of pixels"));
        if self.zstd.is_none() {
            self.zstd = Some(zstd::bulk::Decompressor::new().map_err(|_| bad())?);
        }
        let zstd = self.zstd.as_mut().expect("made above");
        // One byte more than the rect: a payload that fills it is too long.
        self.scratch.clear();
        self.scratch.resize(want + 1, 0);
        match zstd.decompress_to_buffer(payload, &mut self.scratch[..]) {
            Ok(n) if n == want => {
                self.scratch.truncate(want);
                Ok(())
            }
            _ => Err(bad()),
        }
    }

    /// Decodes a Planar payload for a `w` × `h` rect into `scratch` (RGBA, opaque), or rule 6.
    fn decode_planar(&mut self, payload: &[u8], w: u16, h: u16) -> Result<(), RuleError> {
        let (w, h) = (usize::from(w), usize::from(h));
        let started = CpuClock::now();
        // A desktop's pixels come as run-length planes: straight to RGBA ([`crate::planar`]).
        if crate::planar::rle(payload, w, h, &mut self.rgb, &mut self.scratch) {
            self.decode_ms.add_cpu(started);
            return Ok(());
        }
        self.rgb.clear();
        let decoded = self
            .planar
            .decode_bitmap_stream_to_rgb24(payload, &mut self.rgb, w, h);
        if decoded.is_err() || self.rgb.len() != w * h * 3 {
            return Err(broke(
                6,
                format!("a planar payload that doesn't decode to {w}x{h}"),
            ));
        }
        self.scratch.resize(w * h * 4, 0);
        let rgba = self.scratch.as_chunks_mut::<4>().0;
        for (out, px) in rgba.iter_mut().zip(self.rgb.as_chunks::<3>().0) {
            *out = [px[0], px[1], px[2], 255];
        }
        self.decode_ms.add_cpu(started);
        Ok(())
    }

    /// Decodes a legacy host's bitmap (codec 10) for a `w` × `h` rect into `scratch` (RGBA,
    /// opaque, rows top to bottom): the bitmap's top-left `w` × `h`, its rows bottom to top as the
    /// host sent them; or rule 6.
    fn decode_bitmap(&mut self, payload: &[u8], w: u16, h: u16) -> Result<(), RuleError> {
        let bad = |why: String| broke(6, format!("a bitmap payload {why} for {w}x{h}"));
        let Some((head, data)) = BitmapHeader::parse(payload) else {
            return Err(bad("whose header isn't one".into()));
        };
        if head.width < w || head.height < h {
            return Err(bad(format!(
                "of a {}x{} bitmap, smaller than its rect",
                head.width, head.height
            )));
        }
        let started = CpuClock::now();
        let (bw, bh) = (usize::from(head.width), usize::from(head.height));
        let pixel = if !head.compressed {
            if data.len() != head.uncompressed_len() {
                return Err(bad(format!(
                    "of {} bytes, not an uncompressed {bw}x{bh} bitmap at {} bpp",
                    data.len(),
                    head.bpp
                )));
            }
            match head.bpp {
                15 => Pixel::Rgb555,
                16 => Pixel::Rgb565,
                24 => Pixel::Bgr,
                _ => Pixel::Bgrx,
            }
        } else if head.bpp == 32 {
            self.rgb.clear();
            let decoded = self
                .planar
                .decode_bitmap_stream_to_rgb24(data, &mut self.rgb, bw, bh);
            if decoded.is_err() || self.rgb.len() != bw * bh * 3 {
                return Err(bad(format!(
                    "whose RDP 6.0 stream doesn't decode to {bw}x{bh}"
                )));
            }
            Pixel::Rgb
        } else {
            use ironrdp_graphics::rle::{RlePixelFormat, decompress};
            self.rgb.clear();
            let format = decompress(data, &mut self.rgb, bw, bh, usize::from(head.bpp));
            let pixel = match format {
                Ok(RlePixelFormat::Rgb24) => Pixel::Bgr,
                Ok(RlePixelFormat::Rgb16) => Pixel::Rgb565,
                Ok(RlePixelFormat::Rgb15) => Pixel::Rgb555,
                _ => {
                    return Err(bad(format!(
                        "whose Interleaved RLE doesn't decode to {bw}x{bh} at {} bpp",
                        head.bpp
                    )));
                }
            };
            if self.rgb.len() != bw * bh * pixel.bytes() {
                return Err(bad(format!(
                    "whose Interleaved RLE doesn't decode to {bw}x{bh}"
                )));
            }
            pixel
        };
        // An uncompressed bitmap is read where it is.
        let pixels = if head.compressed { &self.rgb[..] } else { data };
        let (w, h) = (usize::from(w), usize::from(h));
        let stride = bw * pixel.bytes();
        self.scratch.resize(w * h * 4, 0);
        let rgba = self.scratch.as_chunks_mut::<4>().0;
        // The rect's top row is the bitmap's top row: the last the host sent.
        for (row, out) in rgba.chunks_exact_mut(w).enumerate() {
            let at = (bh - 1 - row) * stride;
            let line = &pixels[at..at + w * pixel.bytes()];
            for (o, px) in out.iter_mut().zip(line.chunks_exact(pixel.bytes())) {
                *o = pixel.rgba(px);
            }
        }
        self.decode_ms.add_cpu(started);
        Ok(())
    }

    /// Decodes an NSCodec payload (codec 12) for a `w` × `h` rect into `scratch` (RGBA, opaque,
    /// rows top to bottom): its bitmap's top-left `w` × `h`, its rows bottom to top as the host
    /// sent them; or rule 6.
    fn decode_nscodec(&mut self, payload: &[u8], w: u16, h: u16) -> Result<(), RuleError> {
        let bad = |why: String| broke(6, format!("an nscodec payload {why} for {w}x{h}"));
        let Some((head, stream)) = NscodecHeader::parse(payload) else {
            return Err(bad("whose header isn't one".into()));
        };
        if head.width < w || head.height < h {
            return Err(bad(format!(
                "of a {}x{} bitmap, smaller than its rect",
                head.width, head.height
            )));
        }
        let started = CpuClock::now();
        let mut rgba = std::mem::take(&mut self.rgb);
        let decoded = crate::nscodec::decode(
            stream,
            head.width,
            head.height,
            &mut self.nsc_planes,
            &mut rgba,
        );
        if let Err(e) = decoded {
            self.rgb = rgba;
            return Err(bad(format!(
                "whose stream doesn't decode to {}x{}: {e}",
                head.width, head.height
            )));
        }
        // Its rows run bottom to top, as FreeRDP's client draws them (`FREERDP_FLIP_VERTICAL`):
        // the rect's top row is the bitmap's last.
        let (bw, row) = (usize::from(head.width) * 4, usize::from(w) * 4);
        self.scratch.clear();
        for line in rgba.chunks_exact(bw).rev().take(usize::from(h)) {
            self.scratch.extend_from_slice(&line[..row]);
        }
        self.rgb = rgba;
        self.nscodec_ms.add_cpu(started);
        Ok(())
    }

    /// Decodes a JPEG payload (codec 13, Tight's JPEG) of exactly the rect's size into
    /// `self.scratch`: greyscale or YCbCr, as RGBA.
    fn decode_jpeg(&mut self, payload: &[u8], w: u16, h: u16) -> Result<(), RuleError> {
        let bad = |why: String| broke(6, format!("a jpeg payload {why} for {w}x{h}"));
        let Some(head) = JpegHeader::parse(payload) else {
            return Err(bad(
                "whose frame isn't SOF0 to SOF2 of 8 bits with 1 or 3 components".into(),
            ));
        };
        if (head.width, head.height) != (w, h) {
            return Err(bad(format!("of {}x{}", head.width, head.height)));
        }
        let started = CpuClock::now();
        let mut decoder = jpeg_decoder::Decoder::new(payload);
        let pixels = decoder
            .decode()
            .map_err(|e| bad(format!("that doesn't decode: {e}")))?;
        let grey = match decoder.info().map(|i| i.pixel_format) {
            Some(jpeg_decoder::PixelFormat::L8) => true,
            Some(jpeg_decoder::PixelFormat::RGB24) => false,
            other => return Err(bad(format!("that decodes to {other:?}"))),
        };
        let pixel = if grey { 1 } else { 3 };
        if pixels.len() != usize::from(w) * usize::from(h) * pixel {
            return Err(bad(format!("that decodes to {} bytes", pixels.len())));
        }
        self.scratch.clear();
        if grey {
            self.scratch
                .extend(pixels.iter().flat_map(|&l| [l, l, l, 255]));
        } else {
            let rgb = pixels.as_chunks::<3>().0;
            self.scratch
                .extend(rgb.iter().flat_map(|&[r, g, b]| [r, g, b, 255]));
        }
        self.jpeg_ms.add_cpu(started);
        Ok(())
    }

    /// Draws a RemoteFX payload (codec 11) into `rect` of surface `id`: each frame's tiles, each
    /// where its region's rects (from the rect's top-left; none for the whole rect) and the rect
    /// cover it; or rule 6, before any pixel changes.
    fn remotefx(&mut self, id: u16, rect: Rect, payload: &[u8]) -> Result<(), RuleError> {
        let bad = |why: String| broke(6, format!("a remotefx payload {why}"));
        let started = CpuClock::now();
        let message = self
            .remotefx
            .parse(payload)
            .map_err(|e| bad(format!("that doesn't parse: {e}")))?;
        let side = u32::from(TILE_SIZE);
        let (rx, ry) = (u32::from(rect.x), u32::from(rect.y));
        let (rx1, ry1) = (rx + u32::from(rect.width), ry + u32::from(rect.height));
        // Every tile is decoded before the first is drawn: a payload breaks the rule whole.
        let mut tiles: Vec<Vec<u8>> = Vec::new();
        let mut parts: Vec<(Rect, usize, (u32, u32))> = Vec::new();
        for frame in &message.frames {
            let regions: Vec<(u32, u32, u32, u32)> = if frame.rectangles.is_empty() {
                vec![(0, 0, rect.width.into(), rect.height.into())]
            } else {
                frame
                    .rectangles
                    .iter()
                    .map(|r| (r.x.into(), r.y.into(), r.width.into(), r.height.into()))
                    .collect()
            };
            let set = &frame.tile_set;
            for tile in &set.tiles {
                let (tx, ty) = (rx + u32::from(tile.x) * side, ry + u32::from(tile.y) * side);
                let before = parts.len();
                for &(x, y, w, h) in &regions {
                    let x0 = (rx + x).max(tx);
                    let y0 = (ry + y).max(ty);
                    let x1 = (rx + x + w).min(rx1).min(tx + side);
                    let y1 = (ry + y + h).min(ry1).min(ty + side);
                    if x0 < x1 && y0 < y1 {
                        let part = Rect {
                            x: x0 as u16,
                            y: y0 as u16,
                            width: (x1 - x0) as u16,
                            height: (y1 - y0) as u16,
                        };
                        parts.push((part, tiles.len(), (x0 - tx, y0 - ty)));
                    }
                }
                // A tile is decoded even where it draws nothing: the rule holds for it all the same.
                let pixels = self
                    .rfx_tiles
                    .decode(tile, &set.quants, set.entropy_algorithm)
                    .map_err(|e| bad(format!("whose tile doesn't decode: {e}")))?;
                if pixels.len() != TILE_RGBA_LEN {
                    return Err(bad("whose tile isn't 64x64".into()));
                }
                if parts.len() > before {
                    let mut pixels = pixels.to_vec();
                    // The output is opaque.
                    for px in pixels.as_chunks_mut::<4>().0 {
                        px[3] = 255;
                    }
                    tiles.push(pixels);
                }
            }
        }
        self.remotefx_ms.add_cpu(started);
        let side = usize::from(TILE_SIZE);
        for (part, tile, (from_x, from_y)) in parts {
            let (from_x, from_y) = (from_x as usize, from_y as usize);
            let row = usize::from(part.width) * 4;
            let pixels = &tiles[tile];
            let s = find_mut(&mut self.shape, id).expect("checked by the caller");
            let changed = blit_changes(s, part, |r| {
                let at = ((from_y + r) * side + from_x) * 4;
                &pixels[at..at + row]
            });
            if let Some(changed) = changed {
                self.surface_damage(id, changed);
            }
        }
        Ok(())
    }

    /// Decodes a ClearCodec payload for a `w` × `h` rect, with the epoch's caches, into `scratch`
    /// (RGBA, opaque), or rule 6.
    fn decode_clearcodec(&mut self, payload: &[u8], w: u16, h: u16) -> Result<(), RuleError> {
        let want = usize::from(w) * usize::from(h) * 4;
        let decoder = self.clearcodec.get_or_insert_with(ClearCodecDecoder::new);
        let started = CpuClock::now();
        let bgra = match decoder.decode(payload, w, h) {
            Ok(bgra) if bgra.len() == want => bgra,
            Ok(_) => {
                return Err(broke(
                    6,
                    format!("a clearcodec payload that doesn't decode to {w}x{h}"),
                ));
            }
            Err(e) => {
                return Err(broke(
                    6,
                    format!("a clearcodec payload that doesn't decode to {w}x{h}: {e}"),
                ));
            }
        };
        self.clearcodec_ms.add_cpu(started);
        self.scratch.resize(want, 0);
        let rgba = self.scratch.as_chunks_mut::<4>().0;
        for (out, px) in rgba.iter_mut().zip(bgra.as_chunks::<4>().0) {
            *out = [px[2], px[1], px[0], 255];
        }
        Ok(())
    }

    /// Decodes a Progressive payload with surface `id`'s tiles, and draws each tile where the
    /// stream says it shows, or rule 6.
    fn progressive(&mut self, id: u16, payload: &[u8]) -> Result<Option<Ready>, RuleError> {
        let s = self.surface_ref(id).expect("checked by the caller");
        let (width, height) = (s.width, s.height);
        let started = CpuClock::now();
        let tiles = self
            .progressive
            .decode_bitmap(id, 0, width, height, payload)
            .map_err(|e| broke(6, format!("a progressive payload that doesn't decode: {e}")))?;
        self.progressive_ms.add_cpu(started);
        // What the stream read of earlier state, and the tiles it drew whole (standing.rs).
        let whole_tiles = tiles.iter().filter_map(|tile| {
            let left = tile.x_idx.checked_mul(TILE_DIM)?;
            let top = tile.y_idx.checked_mul(TILE_DIM)?;
            let right = left.saturating_add(TILE_DIM).min(width);
            let bottom = top.saturating_add(TILE_DIM).min(height);
            let drawn = matches!(
                tile.update_rectangles.as_slice(),
                [r] if (r.left, r.top, r.right, r.bottom) == (left, top, right, bottom)
            );
            let rect = [left, top, right - left, bottom - top];
            drawn.then_some(((tile.x_idx, tile.y_idx), rect))
        });
        self.standing.progressive(
            id,
            (width, height),
            self.progressive.last_reads(),
            whole_tiles,
        );
        let side = usize::from(TILE_DIM);
        let now = Instant::now();
        for tile in &tiles {
            // Whether its newest pass is final, and when it came.
            self.refining
                .pass(id, tile.x_idx, tile.y_idx, tile.final_pass, now);
            // The tile's place on the surface. The decoder clips each rectangle to the tile's
            // region and to the surface; nothing outside either is drawn, whatever it says.
            let (tx, ty) = (
                u32::from(tile.x_idx) * u32::from(TILE_DIM),
                u32::from(tile.y_idx) * u32::from(TILE_DIM),
            );
            if tile.pixels.len() != side * side * 4 {
                continue;
            }
            for r in &tile.update_rectangles {
                let x0 = u32::from(r.left).max(tx);
                let y0 = u32::from(r.top).max(ty);
                let x1 = u32::from(r.right)
                    .min(tx + u32::from(TILE_DIM))
                    .min(width.into());
                let y1 = u32::from(r.bottom)
                    .min(ty + u32::from(TILE_DIM))
                    .min(height.into());
                if x0 >= x1 || y0 >= y1 {
                    continue;
                }
                let rect = Rect {
                    x: x0 as u16,
                    y: y0 as u16,
                    width: (x1 - x0) as u16,
                    height: (y1 - y0) as u16,
                };
                let (from_x, from_y) = ((x0 - tx) as usize, (y0 - ty) as usize);
                let row = usize::from(rect.width) * 4;
                let s = find_mut(&mut self.shape, id).expect("checked by the caller");
                let changed = blit_changes(s, rect, |r| {
                    let at = ((from_y + r) * side + from_x) * 4;
                    &tile.pixels[at..at + row]
                });
                if let Some(changed) = changed {
                    self.surface_damage(id, changed);
                }
            }
        }
        Ok(None)
    }

    /// An avc payload on surface `id`: rule 6's structure and limits with
    /// `salsa-h264`, rule 8's first view, then each view decoded in order by the surface's one
    /// decoder. Each region rect of a main view's picture is converted into the surface at the
    /// same place; an auxiliary view's picture is dropped. A view that doesn't decode, or gives no
    /// picture of its SPS's size, breaks rule 6.
    fn avc(&mut self, id: u16, codec: u64, payload: &[u8]) -> Result<Option<Ready>, RuleError> {
        let s = self.surface_ref(id).expect("checked by the caller");
        let (sw, sh) = (s.width, s.height);
        let name = codec_name(codec).expect("an avc codec");
        let avc = AvcCodec::from_swp(codec).expect("an avc codec");
        let (parsed, views) = salsa_h264::avc::checked(avc, sw, sh, payload)
            .map_err(|e| broke(6, format!("an {name} payload on surface {id}: {e}")))?;
        let counted = self.count_h264;
        let started = if counted {
            self.h264_counted.contains(&id)
        } else {
            self.h264.contains_key(&id)
        };
        if !started {
            let first = &views[0];
            let Some(picture) = first.picture.filter(|_| first.starts_stream()) else {
                return Err(broke(
                    8,
                    format!(
                        "the first H.264 view on surface {id} isn't an IDR with its SPS and PPS"
                    ),
                ));
            };
            if counted {
                self.h264_counted.insert(id);
            } else {
                self.h264
                    .insert(id, Stream::new(picture).map_err(|e| broke(6, e))?);
            }
        }
        if counted {
            self.h264_views += views.len() as u64;
            return Ok(None);
        }
        let mut changes = Vec::new();
        for (view, info) in parsed.views.iter().zip(&views) {
            let started = Instant::now();
            let stream = self.h264.get_mut(&id).expect("made above");
            if let Some(picture) = info.picture {
                stream.picture = picture;
            }
            let picture = stream
                .decode(view.access_unit)
                .map_err(|e| broke(6, format!("an {name} view on surface {id}: {e}")))?;
            self.h264_views += 1;
            if info.kind == ViewKind::Main {
                let s = find_mut(&mut self.shape, id).expect("checked by the caller");
                for r in &view.rects {
                    let (x, y) = (usize::from(r.left), usize::from(r.top));
                    let (w, h) = (usize::from(r.right - r.left), usize::from(r.bottom - r.top));
                    if w == 0 || h == 0 {
                        continue;
                    }
                    // The SPS covers the surface (rule 6), so the rect lies within the picture.
                    if x + w > picture.width || y + h > picture.height {
                        return Err(broke(
                            6,
                            format!(
                                "a region rect beyond its {}x{} picture",
                                picture.width, picture.height
                            ),
                        ));
                    }
                    let mut rows = std::mem::take(&mut self.scratch);
                    rows.clear();
                    for row in y..y + h {
                        picture.rgba_row(x, row, w, &mut rows);
                    }
                    let rect = Rect {
                        x: r.left,
                        y: r.top,
                        width: w as u16,
                        height: h as u16,
                    };
                    let stride = w * 4;
                    if let Some(changed) =
                        blit_changes(s, rect, |i| &rows[i * stride..(i + 1) * stride])
                    {
                        changes.push(changed);
                    }
                    self.scratch = rows;
                }
            }
            self.h264_ms.add(started);
        }
        for changed in changes {
            self.surface_damage(id, changed);
        }
        Ok(None)
    }

    /// The damage since the last call, which starts afresh.
    pub fn take_damage(&mut self) -> Vec<Rect> {
        std::mem::take(&mut self.damage).0
    }
}

/// A shape's picture: [`Model::picture`].
fn picture_of(shape: &Shape) -> Option<&Surface> {
    match shape {
        Shape::Undecided => None,
        Shape::Single(s) => Some(s),
        Shape::Layout(l) => Some(&l.output),
    }
}

/// The layout epoch, for a message only a layout epoch takes.
fn layout_of<'a>(shape: &'a mut Shape, what: &str) -> Result<&'a mut Layout, RuleError> {
    match shape {
        Shape::Layout(l) => Ok(l),
        Shape::Single(_) => Err(broke(2, format!("a {what} in a single-surface epoch"))),
        Shape::Undecided => Err(broke(2, format!("a {what} before the epoch's Layout"))),
    }
}

/// The surface `id` names, if it exists.
fn find_mut(shape: &mut Shape, id: u16) -> Option<&mut Surface> {
    match shape {
        Shape::Single(s) if s.id == id => Some(s),
        Shape::Layout(l) => l.surfaces.get_mut(&id).map(|p| &mut p.surface),
        _ => None,
    }
}

/// Rule 5: the rect (x, y, width, height) lies within the surface.
fn within(s: &Surface, [x, y, w, h]: [u16; 4], what: &str) -> Result<(), RuleError> {
    if u32::from(x) + u32::from(w) > u32::from(s.width)
        || u32::from(y) + u32::from(h) > u32::from(s.height)
    {
        return Err(broke(
            5,
            format!(
                "a {w}x{h} {what} at ({x}, {y}) outside its {}x{} surface",
                s.width, s.height
            ),
        ));
    }
    Ok(())
}

fn missing(what: &str, id: u16) -> RuleError {
    broke(5, format!("a {what} on surface {id}, which doesn't exist"))
}

/// Copies `pixels`, rows of `width` pixels, into `rect` of the surface.
fn blit(pixels: &[u8], width: usize, s: &mut Surface, rect: Rect) {
    let row = width * 4;
    let stride = usize::from(s.width) * 4;
    for r in 0..usize::from(rect.height) {
        let at = (usize::from(rect.y) + r) * stride + usize::from(rect.x) * 4;
        s.pixels[at..at + row].copy_from_slice(&pixels[r * row..(r + 1) * row]);
    }
}

/// Copies rows of RGBA pixels into `rect` of the surface: `row_of(r)` is the rect's row `r`, of
/// the rect's width. Returns the bounding box of the pixels that changed, if any did.
fn blit_changes<'a>(
    s: &mut Surface,
    rect: Rect,
    row_of: impl Fn(usize) -> &'a [u8],
) -> Option<Rect> {
    let row = usize::from(rect.width) * 4;
    let stride = usize::from(s.width) * 4;
    let (mut x0, mut x1, mut y0, mut y1) = (usize::MAX, 0, usize::MAX, 0);
    for r in 0..usize::from(rect.height) {
        let at = (usize::from(rect.y) + r) * stride + usize::from(rect.x) * 4;
        let (old, new) = (&mut s.pixels[at..at + row], &row_of(r)[..row]);
        if old == new {
            continue;
        }
        let (old_px, new_px) = (old.as_chunks::<4>().0, new.as_chunks::<4>().0);
        let differs = |(a, b): (&[u8; 4], &[u8; 4])| a != b;
        let first = old_px
            .iter()
            .zip(new_px)
            .position(differs)
            .expect("the rows differ");
        let last = old_px
            .iter()
            .zip(new_px)
            .rposition(differs)
            .expect("the rows differ");
        x0 = x0.min(first);
        x1 = x1.max(last + 1);
        y0 = y0.min(r);
        y1 = r + 1;
        old.copy_from_slice(new);
    }
    (y0 != usize::MAX).then(|| Rect {
        x: rect.x + x0 as u16,
        y: rect.y + y0 as u16,
        width: (x1 - x0) as u16,
        height: (y1 - y0) as u16,
    })
}

/// Changed rects: at most [`MAX_DAMAGE_RECTS`], and their bounding box beyond that.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Damage(pub Vec<Rect>);

impl Damage {
    /// Adds a changed rect.
    pub fn add(&mut self, rect: Rect) {
        if self.0.contains(&rect) {
            return;
        }
        self.0.push(rect);
        if self.0.len() > MAX_DAMAGE_RECTS {
            let all = self
                .0
                .iter()
                .copied()
                .reduce(Rect::union)
                .expect("not empty");
            self.0 = vec![all];
        }
    }

    /// Adds every rect of `other`.
    pub fn merge(&mut self, other: Vec<Rect>) {
        for rect in other {
            self.add(rect);
        }
    }

    /// Everything changed: the whole output.
    pub fn whole(&mut self, all: Rect) {
        self.0 = vec![all];
    }
}

#[cfg(test)]
mod tests {
    use std::hint::black_box;
    use std::time::{Duration, Instant};

    use super::{CpuClock, DecodeTimes};

    /// A decode's CPU clock counts the thread's work, not the time it waited: a thread that
    /// isn't running (here, asleep; on a busy machine, waiting for a CPU) adds nothing to it.
    #[test]
    fn decode_cpu_times_leave_out_the_time_the_thread_waited() {
        let started = CpuClock::now();
        std::thread::sleep(Duration::from_millis(200));
        let slept = started.elapsed();
        assert!(
            slept < Duration::from_millis(50),
            "200 ms asleep read {slept:?}"
        );

        let started = CpuClock::now();
        let wall = Instant::now();
        let mut x = 0u64;
        while wall.elapsed() < Duration::from_millis(100) {
            x = black_box(x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1));
        }
        let busy = started.elapsed();
        assert!(busy > Duration::ZERO, "{busy:?} for 100 ms of work");

        let mut times = DecodeTimes::default();
        times.add_cpu(started);
        assert_eq!(times.json()["n"], 1);
    }
}
