//! The GFX relay: the adapter's own processor for the
//! graphics pipeline's dynamic channel, and the translation of its commands into SWP's display
//! model.
//!
//! - **The channel:** [`Relay`] is the DVC processor IronRDP's DRDYNVC client hands each
//!   reassembled message of `Microsoft::Windows::RDS::Graphics`. It advertises its session's
//!   profile (Text or Video) when the channel starts, decompresses ZGFX with a history that
//!   lives as long as the channel, and decodes the GFX PDUs, which it queues for the session
//!   ([`Inbox`]). It never uses ironrdp-egfx's `GraphicsPipelineClient`, whose compositor would
//!   decode in the adapter (D1).
//! - **The translation** ([`Translator`]) checks every command before anything of it is
//!   forwarded or recorded, and turns it into display messages. What it can't forward ends the
//!   session with a code ([`Broken`]).
//! - **What it never does is decode.** A ClearCodec, Progressive or Alpha payload isn't looked
//!   into: its decoder keeps state, and `salsa frame` checks it by decoding it (D1).
//! - **RemoteFX inside GFX** (`RDPGFX_CODECID_CAVIDEO`; RemoteFX and NSCodec), which a host
//!   sends only because Salsa advertises the RemoteFX bitmap codec: its message is parsed, not
//!   decoded, and forwarded as SWP's `remotefx`. Only `salsa frame` draws it, so the first one
//!   comes after [`Out::FramedOnly`], and the session is served as V from there.
//! - **H.264 under the Video profile**: an AVC payload is forwarded only
//!   when the session's profile is Video and the latest confirm allows AVC. Its structure, region
//!   rects and SPS limits are checked with `salsa-h264` before anything of it is forwarded or
//!   recorded; each surface's first view is an IDR with its SPS and PPS; and every SPS is
//!   rewritten for low-latency decoding in the right colours. Slices aren't decoded.
//! - **The cache is mirrored,** slot by slot, as sizes only: no pixel. It changes exactly when
//!   `salsa frame`'s cache will.
//! - **Repaints that change nothing are dropped:** per surface, the pixels that Uncompressed
//!   and Planar payloads drew and nothing has drawn over since ([`Shown`]). Those codecs keep
//!   no state between payloads, so one that decodes to what its rect shows draws the same
//!   pixels again. The other codecs keep state, or carry a frame index, and are never dropped;
//!   anything else that draws on the surface makes it forget what the surface shows. (It was
//!   the last `Codec` alone, by its payload's hash. xrdp draws a moved window as 64 × 64
//!   tiles of the box around where it was and where it is, 150 a frame, laid from the box's
//!   own corner, so no tile is at the rect it was at the frame before; and three in four of
//!   them, the terminal's black and the wallpaper beside it, are pixels the screen has: 12 of
//!   the 17 Mbit/s a drag's stream was before it was packed.)
//! - **A drawing command outside a GFX frame** gets an SWP frame of its own, with no ack owed.
//! - **Acks** wait in order, one per GFX frame: a forwarded frame for `salsa frame`'s
//!   `FramesDone` and the recorder, a dropped one for the frames before it.
//! - **QoE frame acks** (MS-RDPEGFX 2.2.2.21) follow each ack once the confirmed version takes
//!   them (10 on, [`takes_qoe`]): `timeDiffSE` is the time from the frame's `StartFrame` to its
//!   `EndFrame` here, `timestamp` its `StartFrame`'s, and `timeDiffEDR` the edge's `render_ms`,
//!   the decode and render time of the screen that paces the acks. A frame that isn't acked has
//!   none.
//! - **`Epoch`s by re-advertise**: [`Translator::readvertise`] makes the
//!   `CapabilitiesAdvertise` the edge's `NewEpoch` asks for. Any `CapabilitiesConfirm` after the
//!   first, asked for or not, is checked as the first is, and then **the next PDU decides**: a
//!   `ResetGraphics` means the host reset its pipeline, and starts an `Epoch` (reason `reset`) that
//!   drops the surfaces, the cache mirror and every ack owed to the old pipeline; anything else
//!   means it didn't, and is handled in the current epoch. A confirm with no reset still
//!   restarts what Windows Server 2025 restarts: `totalFramesDecoded` counts from
//!   it, and the next ClearCodec payload is forwarded with `FLAG_CACHE_RESET`, since the host
//!   starts its V-bar storage again without setting it. The GFX frames that end between a
//!   re-advertise and its confirm are never acked (MS-RDPEGFX's rule, which Windows enforces);
//!   without a confirm in [`EPOCH_CONFIRM_TIMEOUT`] they are acked as usual.
//! - **A re-opened graphics channel** (MS-RDPEGFX's re-opened pipeline): the server closes the
//!   channel and opens it again. The DRDYNVC client makes a new relay for it ([`Relay::factory`]),
//!   which advertises again with a fresh ZGFX history; [`Translator::closed`] forgets what the old
//!   channel owed, and the new channel's confirm starts an `Epoch` (reason `reset`) as a reset
//!   does. An ARC reconnect's new connection is taken the same way ([`Translator::reconnected`]),
//!   its confirm answering the `NewEpoch` that asked for it.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ironrdp_core::{Decode as _, ReadCursor};
use ironrdp_dvc::{DvcClientProcessor, DvcMessage, DvcProcessor};
use ironrdp_egfx::pdu::{
    CacheToSurfacePdu, CapabilitiesAdvertisePdu, CapabilitiesV10Flags, CapabilitiesV103Flags,
    CapabilitiesV104Flags, CapabilitiesV107Flags, CapabilitySet, CapabilityVersion, Codec1Type,
    CreateSurfacePdu, FrameAcknowledgePdu, GfxPdu, Point, QoeFrameAcknowledgePdu, QueueDepth,
    RawCapabilitySet, ResetGraphicsPdu, SolidFillPdu, SurfaceToCachePdu, SurfaceToSurfacePdu,
    WireToSurface1Pdu, WireToSurface2Pdu,
};
use ironrdp_graphics::zgfx;
use ironrdp_pdu::PduResult;
use ironrdp_pdu::codecs::clearcodec::FLAG_CACHE_RESET;
use ironrdp_pdu::geometry::ExclusiveRectangle;
use salsa_h264::AvcCodec;
use salsa_ipc::FailCode;
pub use salsa_ipc::GfxProfile;
use salsa_proto::display::{
    CODEC_ALPHA, CODEC_AVC420, CODEC_AVC444, CODEC_AVC444V2, CODEC_CLEARCODEC, CODEC_PLANAR,
    CODEC_PROGRESSIVE, CODEC_REMOTEFX, CODEC_UNCOMPRESSED, Codec, DisplayMessage, EpochReason,
    MAX_COORD, MAX_JOINED, MAX_POINT_VALUES, MAX_RECT_VALUES, MAX_SIDE, codec_name, codec_parts,
};

use crate::recorder::lock;

// `salsa-h264` numbers the AVC codecs as SWP does.
const _: () = assert!(
    AvcCodec::Avc420.swp() == CODEC_AVC420
        && AvcCodec::Avc444.swp() == CODEC_AVC444
        && AvcCodec::Avc444v2.swp() == CODEC_AVC444V2
);

/// The graphics pipeline's dynamic channel.
pub const CHANNEL_NAME: &str = ironrdp_egfx::CHANNEL_NAME;
/// The largest codec payload forwarded: 16 MiB. One over
/// [`MAX_PART`](salsa_proto::display::MAX_PART) goes as `CodecPart`s and its `Codec`, so that each
/// message stays within one recording record and SWP's 1 MiB display message.
pub const MAX_PAYLOAD: usize = MAX_JOINED;
/// The cache's largest slot, and the most bytes its bitmaps hold together (rule 7).
pub use salsa_proto::display::{MAX_CACHE_BYTES, MAX_CACHE_SLOT};
/// The most surfaces at once, and their summed area (rule 2's budgets).
pub use salsa_proto::display::{MAX_SURFACE_PIXELS, MAX_SURFACES};
/// The most monitors a `ResetGraphics` may name.
pub const MAX_MONITORS: usize = 16;
/// The GFX header's size: cmdId, flags and pduLength.
const GFX_HEADER: usize = 8;
/// How long a re-advertise waits for its confirm before the frames it holds
/// are acked as usual and the edge is told the `Epoch` didn't start.
pub const EPOCH_CONFIRM_TIMEOUT: Duration = Duration::from_secs(5);

/// Why the relay ends the session: the code, and what came (never pixels).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Broken {
    pub code: FailCode,
    pub detail: String,
}

fn unsupported(detail: impl Into<String>) -> Broken {
    Broken {
        code: FailCode::TargetUnsupported,
        detail: detail.into(),
    }
}

fn protocol(detail: impl Into<String>) -> Broken {
    Broken {
        code: FailCode::TargetProtocol,
        detail: detail.into(),
    }
}

/// The capability sets advertised, in order: the Text profile. V10.7 to V10.2 with
/// `AVC_DISABLED`, V10.7 also with `SCALEDMAP_DISABLE`; never V10.1 (no flags field), V10, V8.1
/// or V8, never `SMALL_CACHE` (but in an agent's session, [`advertised_with`]), and never
/// `CacheImportOffer`.
pub fn advertised() -> Vec<CapabilitySet> {
    advertised_for(GfxProfile::Text)
}

/// The cache's slots and bytes under `SMALL_CACHE` (MS-RDPEGFX 2.2.3.1): what an agent's session
/// advertises, and holds its server to.
pub const SMALL_CACHE_SLOTS: u16 = 4_096;
pub const SMALL_CACHE_BYTES: u64 = 16 * 1024 * 1024;

/// Whether a capability set of `version` can carry `SMALL_CACHE`: every version advertised but
/// V10.3, whose flags have no such bit.
pub fn carries_small_cache(version: CapabilityVersion) -> bool {
    version != CapabilityVersion::V10_3
}

/// [`advertised_for`]'s sets, with `SMALL_CACHE` in each that can carry it when `small_cache`
/// (an agent's session, whose cache is 16 MB and 4,096 slots).
pub fn advertised_with(profile: GfxProfile, small_cache: bool) -> Vec<CapabilitySet> {
    let mut sets = advertised_for(profile);
    if small_cache {
        for set in &mut sets {
            match set {
                CapabilitySet::V10_7 { flags } => *flags |= CapabilitiesV107Flags::SMALL_CACHE,
                CapabilitySet::V10_4 { flags }
                | CapabilitySet::V10_5 { flags }
                | CapabilitySet::V10_6 { flags } => *flags |= CapabilitiesV104Flags::SMALL_CACHE,
                CapabilitySet::V10_2 { flags } => *flags |= CapabilitiesV10Flags::SMALL_CACHE,
                _ => {}
            }
        }
    }
    sets
}

/// A profile's capability sets, in order. Text's are [`advertised`]'s. Video's
/// are the same sets in the same order with `AVC_DISABLED` cleared: V10.7 keeps
/// `SCALEDMAP_DISABLE`, and neither ever sends `SMALL_CACHE`, `AVC_THIN_CLIENT`, V10.1 or below.
pub fn advertised_for(profile: GfxProfile) -> Vec<CapabilitySet> {
    use CapabilitiesV10Flags as V10;
    use CapabilitiesV103Flags as V103;
    use CapabilitiesV104Flags as V104;
    use CapabilitiesV107Flags as V107;
    let (v107, v104, v103, v10) = match profile {
        GfxProfile::Text => (
            V107::AVC_DISABLED,
            V104::AVC_DISABLED,
            V103::AVC_DISABLED,
            V10::AVC_DISABLED,
        ),
        GfxProfile::Video => (V107::empty(), V104::empty(), V103::empty(), V10::empty()),
    };
    vec![
        CapabilitySet::V10_7 {
            flags: v107 | V107::SCALEDMAP_DISABLE,
        },
        CapabilitySet::V10_6 { flags: v104 },
        CapabilitySet::V10_5 { flags: v104 },
        CapabilitySet::V10_4 { flags: v104 },
        CapabilitySet::V10_3 { flags: v103 },
        CapabilitySet::V10_2 { flags: v10 },
    ]
}

/// The Text profile's `CapabilitiesAdvertise`.
pub fn caps_advertise() -> GfxPdu {
    caps_advertise_for(GfxProfile::Text)
}

/// The `CapabilitiesAdvertise` the relay sends when the channel starts, and a re-advertise sends:
/// the session's profile's sets.
pub fn caps_advertise_for(profile: GfxProfile) -> GfxPdu {
    caps_advertise_with(profile, false)
}

/// [`caps_advertise_for`], with `SMALL_CACHE` when `small_cache` ([`advertised_with`]).
pub fn caps_advertise_with(profile: GfxProfile, small_cache: bool) -> GfxPdu {
    GfxPdu::CapabilitiesAdvertise(CapabilitiesAdvertisePdu(
        advertised_with(profile, small_cache)
            .iter()
            .map(RawCapabilitySet::from)
            .collect(),
    ))
}

/// A capability version as the stats name it, such as `"10.7"`.
pub fn version_name(version: CapabilityVersion) -> &'static str {
    match version {
        CapabilityVersion::V8 => "8",
        CapabilityVersion::V8_1 => "8.1",
        CapabilityVersion::V10 => "10",
        CapabilityVersion::V10_1 => "10.1",
        CapabilityVersion::V10_2 => "10.2",
        CapabilityVersion::V10_3 => "10.3",
        CapabilityVersion::V10_4 => "10.4",
        CapabilityVersion::V10_5 => "10.5",
        CapabilityVersion::V10_6 => "10.6",
        CapabilityVersion::V10_6_ERR => "10.6err",
        CapabilityVersion::V10_7 => "10.7",
        _ => "unknown",
    }
}

/// Whether a confirmed capability set has `AVC_DISABLED`.
fn avc_disabled(caps: &CapabilitySet) -> bool {
    match caps {
        CapabilitySet::V10_2 { flags } => flags.contains(CapabilitiesV10Flags::AVC_DISABLED),
        CapabilitySet::V10_3 { flags } => flags.contains(CapabilitiesV103Flags::AVC_DISABLED),
        CapabilitySet::V10_4 { flags }
        | CapabilitySet::V10_5 { flags }
        | CapabilitySet::V10_6 { flags } => flags.contains(CapabilitiesV104Flags::AVC_DISABLED),
        CapabilitySet::V10_7 { flags } => flags.contains(CapabilitiesV107Flags::AVC_DISABLED),
        _ => false,
    }
}

/// One DVC message of the channel: its ZGFX segments decompressed, then its GFX PDUs decoded,
/// each from exactly its declared length. `out` is scratch for the decompressed bytes.
pub fn decode_message(
    zgfx: &mut zgfx::Decompressor,
    payload: &[u8],
    out: &mut Vec<u8>,
) -> Result<Vec<GfxPdu>, Broken> {
    out.clear();
    zgfx.decompress(payload, out)
        .map_err(|e| protocol(format!("a ZGFX segment that doesn't decompress: {e:?}")))?;
    let mut pdus = Vec::new();
    let mut rest = out.as_slice();
    while !rest.is_empty() {
        if rest.len() < GFX_HEADER {
            return Err(protocol(format!(
                "{} bytes after the last GFX PDU",
                rest.len()
            )));
        }
        let length = u32::from_le_bytes([rest[4], rest[5], rest[6], rest[7]]) as usize;
        if length < GFX_HEADER || length > rest.len() {
            return Err(protocol(format!(
                "a GFX PDU of {length} bytes with {} left",
                rest.len()
            )));
        }
        let (pdu, after) = rest.split_at(length);
        let decoded = GfxPdu::decode(&mut ReadCursor::new(pdu))
            .map_err(|e| protocol(format!("a GFX PDU that doesn't decode: {e}")))?;
        pdus.push(decoded);
        rest = after;
    }
    Ok(pdus)
}

/// What the relay hands the session, in the order it came.
#[derive(Debug)]
pub enum Incoming {
    /// One DVC message's PDUs, and its bytes before ZGFX.
    Pdus {
        pdus: Vec<GfxPdu>,
        wire_bytes: usize,
    },
    /// A message that broke the relay's checks: nothing after it is decoded.
    Broken(Broken),
    /// The server closed the channel.
    Closed,
}

/// The relay's queue for the session, and the channel's id once it starts.
#[derive(Debug, Default)]
pub struct Inbox {
    pub channel_id: Option<u32>,
    pub items: VecDeque<Incoming>,
}

/// What the relay hands each message of the channel to, as the server sent it, before ZGFX:
/// the probe's recording.
pub type Tap = Box<dyn FnMut(&[u8]) + Send>;

/// The graphics pipeline's DVC processor.
pub struct Relay {
    inbox: Arc<Mutex<Inbox>>,
    zgfx: zgfx::Decompressor,
    scratch: Vec<u8>,
    broken: bool,
    /// Set only by `salsa rdp probe --record`: a session never records the channel's raw bytes.
    tap: Option<Tap>,
    /// The capability sets it advertises.
    profile: GfxProfile,
    /// With `SMALL_CACHE`: an agent's session.
    small_cache: bool,
}

impl Relay {
    /// A session's relay: no tap.
    pub fn new(inbox: Arc<Mutex<Inbox>>) -> Self {
        Self {
            inbox,
            zgfx: zgfx::Decompressor::new(),
            scratch: Vec::new(),
            broken: false,
            tap: None,
            profile: GfxProfile::Text,
            small_cache: false,
        }
    }

    /// The relay with `profile`'s capability sets.
    pub fn with_profile(self, profile: GfxProfile) -> Self {
        Self { profile, ..self }
    }

    /// The relay's sets with `SMALL_CACHE` when `small_cache`.
    pub fn with_small_cache(self, small_cache: bool) -> Self {
        Self {
            small_cache,
            ..self
        }
    }

    /// The probe's relay: each message the relay decodes goes to `tap` first, the broken one
    /// that ends the stream included, and nothing after it.
    pub fn tapped(inbox: Arc<Mutex<Inbox>>, tap: Tap) -> Self {
        Self {
            tap: Some(tap),
            ..Self::new(inbox)
        }
    }

    fn push(&self, item: Incoming) {
        lock(&self.inbox).items.push_back(item);
    }

    /// What the DRDYNVC client makes the channel's processor with ([`super::drdynvc`]): this
    /// relay when the server first opens the channel, and a new one each time it opens it again
    /// after closing it (a re-opened graphics pipeline): a fresh ZGFX history, the same inbox,
    /// profile and cache, and no tap, so a probe's recording holds the first channel alone.
    pub fn factory(self) -> impl FnMut() -> Self + Send + 'static {
        let (inbox, profile, small_cache) = (self.inbox.clone(), self.profile, self.small_cache);
        let mut first = Some(self);
        move || {
            first.take().unwrap_or_else(|| {
                Self::new(inbox.clone())
                    .with_profile(profile)
                    .with_small_cache(small_cache)
            })
        }
    }
}

ironrdp_core::impl_as_any!(Relay);

impl DvcProcessor for Relay {
    fn channel_name(&self) -> &str {
        CHANNEL_NAME
    }

    fn start(&mut self, channel_id: u32) -> PduResult<Vec<DvcMessage>> {
        // One graphics channel at a time: a second while one is open is refused (NO_LISTENER).
        let mut inbox = lock(&self.inbox);
        if inbox.channel_id.is_some() {
            return Err(ironrdp_pdu::pdu_other_err!(
                "Relay::start",
                "a second graphics channel while one is open"
            ));
        }
        inbox.channel_id = Some(channel_id);
        drop(inbox);
        Ok(vec![Box::new(caps_advertise_with(
            self.profile,
            self.small_cache,
        ))])
    }

    fn process(&mut self, _channel_id: u32, payload: &[u8]) -> PduResult<Vec<DvcMessage>> {
        // After a broken message the ZGFX history may be out of step: nothing more is decoded,
        // and the session ends at the broken one.
        if self.broken {
            return Ok(Vec::new());
        }
        if let Some(tap) = &mut self.tap {
            tap(payload);
        }
        match decode_message(&mut self.zgfx, payload, &mut self.scratch) {
            Ok(pdus) => self.push(Incoming::Pdus {
                pdus,
                wire_bytes: payload.len(),
            }),
            Err(broken) => {
                self.broken = true;
                self.push(Incoming::Broken(broken));
            }
        }
        Ok(Vec::new())
    }

    /// The server closed the channel (or the session ended): nothing more goes on it, and the
    /// translator waits for the channel to open again.
    fn close(&mut self, channel_id: u32) {
        let mut inbox = lock(&self.inbox);
        if inbox.channel_id == Some(channel_id) {
            inbox.channel_id = None;
        }
        inbox.items.push_back(Incoming::Closed);
    }
}

impl DvcClientProcessor for Relay {}

/// Translates what the relay queued, in order, into `out`: a session's and the probe's one way
/// from the channel to display messages. What was translated before an item that breaks stays
/// in `out`, and nothing after it is translated.
pub fn drain(
    inbox: &Mutex<Inbox>,
    translator: &mut Translator,
    out: &mut Vec<Out>,
) -> Result<(), Broken> {
    let items = std::mem::take(&mut lock(inbox).items);
    items.into_iter().try_for_each(|item| match item {
        Incoming::Pdus { pdus, wire_bytes } => {
            translator.counts.wire_bytes += wire_bytes as u64;
            pdus.into_iter()
                .try_for_each(|pdu| translator.translate(pdu, out))
        }
        Incoming::Broken(broken) => Err(broken),
        Incoming::Closed => {
            translator.closed(out);
            Ok(())
        }
    })
}

/// What a translated PDU produced, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Out {
    /// The first `CapabilitiesConfirm`: the session is open.
    Opened {
        caps: CapabilityVersion,
    },
    Display(DisplayMessage),
    /// A `CapabilitiesConfirm` after the first passed its checks; the next PDU decides
    /// whether the host reset. The probe times it; a session has nothing to do.
    Confirmed {
        caps: CapabilityVersion,
    },
    /// The answer to the re-advertise [`Translator::readvertise`] made, after the
    /// messages of the `Epoch` it started (`started`), or once the confirm's next PDU showed no
    /// reset.
    EpochAnswer {
        started: bool,
    },
    /// RemoteFX inside GFX (RemoteFX and NSCodec): just before the session's first RemoteFX
    /// payload. Only `salsa frame` draws one: the session is served as V from here.
    FramedOnly,
}

/// A surface the server made, by its GFX id.
#[derive(Debug)]
struct Surface {
    width: u16,
    height: u16,
    /// What Uncompressed and Planar payloads drew on it and nothing has drawn over since.
    shown: Shown,
    /// Its H.264 stream has started (rule 8): its first view, an IDR with its SPS and
    /// PPS, was forwarded. A new surface (after its `CreateSurface`, and so after every `Epoch`)
    /// starts without.
    h264: bool,
}

/// What a surface shows where stateless payloads (Uncompressed, Planar) drew it and nothing
/// else has drawn since: its pixels there, R, G and B with a fourth byte that is 255 where the
/// pixel is known and 0 where it isn't. Made at the surface's first such payload.
///
/// Forgetting everything (anything else drew on the surface) is one step: each 64 × 64 cell
/// has the count of forgets at which it was last written, and is unknown, whatever its bytes
/// say, while that isn't the surface's count.
#[derive(Debug, Default)]
struct Shown {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
    /// Each cell's count of forgets when it was last written, row by row.
    cells: Vec<u32>,
    forgets: u32,
}

impl Shown {
    /// A cell's side.
    const CELL: usize = 64;

    /// Something else drew on the surface: nothing is known of what it shows.
    fn forget(&mut self) {
        if self.pixels.is_empty() {
            return;
        }
        match self.forgets.checked_add(1) {
            Some(n) => self.forgets = n,
            // (Every cell's count is some older one's: start again.)
            None => *self = Self::default(),
        }
    }

    /// The cells a rect touches: their columns and rows.
    fn cells_of(&self, rect: [u16; 4]) -> (std::ops::Range<usize>, std::ops::Range<usize>) {
        let [x, y, w, h] = rect.map(usize::from);
        (
            x / Self::CELL..(x + w).div_ceil(Self::CELL),
            y / Self::CELL..(y + h).div_ceil(Self::CELL),
        )
    }

    /// A payload that decodes to `tile` (R, G, B and 255, rows top to bottom) is to draw
    /// `rect` of a surface of `size`: whether that is what the surface shows there already. If
    /// not, it is what the rect shows from now on.
    fn again(&mut self, size: (u16, u16), rect: [u16; 4], tile: &[u8]) -> bool {
        let [x, y, w, h] = rect.map(usize::from);
        if tile.len() != w * h * 4 {
            self.forget();
            return false;
        }
        if self.pixels.is_empty() {
            (self.width, self.height) = (usize::from(size.0), usize::from(size.1));
            self.pixels = vec![0; self.width * self.height * 4];
            let across = self.width.div_ceil(Self::CELL);
            // (No cell is written yet: none has the count.)
            self.cells = vec![u32::MAX; across * self.height.div_ceil(Self::CELL)];
            self.forgets = 0;
        }
        let across = self.width.div_ceil(Self::CELL);
        let (columns, rows) = self.cells_of(rect);
        let cells = |rows: &std::ops::Range<usize>, columns: &std::ops::Range<usize>| {
            let (rows, columns) = (rows.clone(), columns.clone());
            rows.flat_map(move |cy| columns.clone().map(move |cx| cy * across + cx))
        };
        let row = |j: usize| ((y + j) * self.width + x) * 4..((y + j) * self.width + x + w) * 4;
        let known = cells(&rows, &columns).all(|c| self.cells[c] == self.forgets);
        if known && (0..h).all(|j| self.pixels[row(j)] == tile[j * w * 4..(j + 1) * w * 4]) {
            return true;
        }
        // A cell written for the first time since the last forget: its other pixels are
        // unknown from now on by their own fourth byte.
        for (cy, cx) in rows
            .clone()
            .flat_map(|cy| columns.clone().map(move |cx| (cy, cx)))
        {
            let cell = cy * across + cx;
            if self.cells[cell] == self.forgets {
                continue;
            }
            self.cells[cell] = self.forgets;
            let right = ((cx + 1) * Self::CELL).min(self.width);
            for line in cy * Self::CELL..((cy + 1) * Self::CELL).min(self.height) {
                self.pixels
                    [(line * self.width + cx * Self::CELL) * 4..(line * self.width + right) * 4]
                    .fill(0);
            }
        }
        for j in 0..h {
            let at = row(j);
            self.pixels[at].copy_from_slice(&tile[j * w * 4..(j + 1) * w * 4]);
        }
        false
    }
}

/// The GFX frame open, if any.
#[derive(Debug)]
struct Frame {
    gfx: u32,
    /// The SWP frame, once something of it is forwarded.
    swp: Option<u64>,
    /// When its `StartFrame` came.
    started: Instant,
}

/// The counters the dev stats and the probe's report show.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GfxCounts {
    pub caps: Option<&'static str>,
    /// The session's profile (`"text"` or `"video"`), and whether the latest
    /// confirm allows AVC (it has no `AVC_DISABLED`).
    pub profile: &'static str,
    pub avc: bool,
    /// The H.264 views forwarded, those holding an IDR, the SPSs rewritten,
    /// and the newest SPS's codec string.
    pub h264: H264Counts,
    /// `FrameEnd`s forwarded.
    pub forwarded: u64,
    /// GFX `EndFrame`s received.
    pub frames: u64,
    /// GFX frames forwarded as nothing.
    pub dropped: u64,
    pub acked: u64,
    pub unacked_max: u64,
    /// By codec name, for the codecs seen: the `Codec` messages forwarded, and their payloads'
    /// bytes.
    pub codecs: BTreeMap<&'static str, (u64, u64)>,
    /// The largest codec payload forwarded, in bytes.
    pub payload_max: u64,
    /// By name, for those seen: the fills, copies, cache commands and `DeleteEncodingContext`s
    /// that passed their checks.
    pub commands: BTreeMap<&'static str, u64>,
    /// What the cache's mirror holds now: filled slots, and their bitmaps' bytes.
    pub cache_slots: u64,
    pub cache_bytes: u64,
    /// The server is held to `SMALL_CACHE`'s 4,096 slots and 16 MB.
    pub small_cache: bool,
    /// Drawing commands that came outside a GFX frame, and got an SWP frame of their own.
    pub unframed: u64,
    /// Surfaces replaced by a `CreateSurface` for an id that existed.
    pub replaced: u64,
    pub wire_bytes: u64,
    /// `Epoch`s emitted, the first included.
    pub epochs: u64,
    /// Re-advertises sent, in-channel resets followed (asked for or not),
    /// and confirms after the first that no reset followed.
    pub readvertises: u64,
    pub resets: u64,
    pub unreset: u64,
    /// Times the server closed the graphics channel after it opened; each re-open's confirm
    /// counts in `resets`.
    pub closed: u64,
    /// ARC reconnects ([`super::reconnect`]); each new pipeline's confirm counts in `resets`.
    pub reconnects: u64,
    /// ClearCodec payloads forwarded with `FLAG_CACHE_RESET` set after a confirm with no reset.
    pub clear_resets: u64,
    /// The last ack's `queueDepth` in bytes (0 for unavailable), and the
    /// largest.
    pub queue_depth_last: u32,
    pub queue_depth_max: u32,
    /// QoE frame acks sent, and the last one's `timeDiffSE` and `timeDiffEDR`.
    pub qoe: u64,
    pub qoe_se_ms: u16,
    pub qoe_edr_ms: u16,
    /// The target's output is suppressed now, and the Suppress Output PDUs
    /// sent. The session keeps them ([`super::suppress::Suppression`]).
    pub suppressed: bool,
    pub suppress_outputs: u64,
}

/// `gfx.h264`: zeros and null when no H.264 came.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct H264Counts {
    pub views: u64,
    pub idr: u64,
    pub sps: u64,
    pub codec: Option<String>,
    /// The AVC444 and AVC444v2 payloads forwarded by their `LC` (both views,
    /// the main only, the auxiliary only), and the SPSs seen by `pic_order_cnt_type` (0, 1, 2),
    /// which sum to `sps`.
    pub lc: [u64; 3],
    pub poc_types: [u64; 3],
}

impl GfxCounts {
    /// The `Codec` messages forwarded with the codec of this name.
    pub fn codec(&self, name: &str) -> u64 {
        self.codecs.get(name).map_or(0, |&(n, _)| n)
    }

    /// The commands of this name that passed their checks.
    pub fn command(&self, name: &str) -> u64 {
        self.commands.get(name).copied().unwrap_or(0)
    }

    /// The dev stats' `gfx` object, which is also the probe's.
    pub fn json(&self) -> serde_json::Value {
        let by_codec =
            |pick: fn(&(u64, u64)) -> u64| -> serde_json::Map<String, serde_json::Value> {
                self.codecs
                    .iter()
                    .map(|(name, counts)| ((*name).to_owned(), pick(counts).into()))
                    .collect()
            };
        let commands: serde_json::Map<String, serde_json::Value> = self
            .commands
            .iter()
            .map(|(name, n)| ((*name).to_owned(), (*n).into()))
            .collect();
        serde_json::json!({
            "caps": self.caps,
            "profile": self.profile,
            "avc": self.avc,
            "h264": {
                "views": self.h264.views,
                "idr": self.h264.idr,
                "sps": self.h264.sps,
                "codec": self.h264.codec,
                "lc": {
                    "both": self.h264.lc[0],
                    "main": self.h264.lc[1],
                    "aux": self.h264.lc[2],
                },
                "poc_types": {
                    "0": self.h264.poc_types[0],
                    "1": self.h264.poc_types[1],
                    "2": self.h264.poc_types[2],
                },
            },
            "frames": self.frames,
            "dropped": self.dropped,
            "acked": self.acked,
            "unacked_max": self.unacked_max,
            "codecs": by_codec(|c| c.0),
            "codec_bytes": by_codec(|c| c.1),
            "payload_max": self.payload_max,
            "commands": commands,
            "cache": {"slots": self.cache_slots, "bytes": self.cache_bytes},
            "small_cache": self.small_cache,
            "unframed": self.unframed,
            "replaced": self.replaced,
            "wire_bytes": self.wire_bytes,
            "epochs": self.epochs,
            "readvertises": self.readvertises,
            "resets": self.resets,
            "unreset": self.unreset,
            "closed": self.closed,
            "reconnects": self.reconnects,
            "clear_resets": self.clear_resets,
            "queue_depth": {"last": self.queue_depth_last, "max": self.queue_depth_max},
            "qoe": {"acks": self.qoe, "se_ms": self.qoe_se_ms, "edr_ms": self.qoe_edr_ms},
            "suppressed": self.suppressed,
            "suppress_outputs": self.suppress_outputs,
        })
    }
}

/// Where the translation is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Before the first `CapabilitiesConfirm`.
    Caps,
    /// After it, before the first `ResetGraphics`.
    Reset,
    Running,
    /// The server closed the channel after it opened: until the re-opened channel's
    /// `CapabilitiesConfirm`, which starts an `Epoch`.
    Closed,
}

/// GFX commands to display messages, with their checks. Every message it emits passes
/// `salsa frame`'s rules, except that rule 6 may fail for a `Codec` of clearcodec, progressive or
/// alpha, whose payloads only their decoders can check.
pub struct Translator {
    phase: Phase,
    surfaces: HashMap<u16, Surface>,
    /// The summed area of the surfaces.
    pixels: u64,
    /// The cache's mirror: each filled slot's width and height. Their bytes are in the counts.
    cache: HashMap<u16, (u16, u16)>,
    frame: Option<Frame>,
    /// The last SWP frame's number: frames count from 1 per session.
    swp_frame: u64,
    /// GFX frames waiting for their acks, oldest first.
    acks: VecDeque<Owed>,
    /// Acks sent since the latest `CapabilitiesConfirm`, reset or not: `totalFramesDecoded`.
    decoded: u32,
    /// When the re-advertise that waits for its confirm went. The frames that end
    /// meanwhile are held.
    readvertised: Option<Instant>,
    /// A `CapabilitiesConfirm` after the first, whose next PDU decides whether the host
    /// reset: its version, and whether our re-advertise asked for it.
    confirmed: Option<(CapabilityVersion, bool)>,
    /// A confirm came that no `ResetGraphics` followed: the next ClearCodec payload is forwarded
    /// with `FLAG_CACHE_RESET`, since the host started its V-bar storage again without saying so.
    clear_reset: bool,
    /// The session's profile: what it advertises, and what its confirms may say.
    profile: GfxProfile,
    /// It advertises `SMALL_CACHE`: an agent's session.
    small_cache: bool,
    /// The cache's most slots and bytes, from the latest confirm: `SMALL_CACHE`'s when the
    /// confirmed set carried it as advertised, else the full cache's.
    cache_limit: (u16, u64),
    /// The latest confirmed version takes QoE frame acks ([`takes_qoe`]).
    qoe: bool,
    /// RemoteFX inside GFX (RemoteFX and NSCodec): whether the session advertised the RemoteFX
    /// bitmap codec (a lean one doesn't: [`super::connect::lean`]), its messages parsed as `salsa
    /// frame` will, and whether one was forwarded ([`Out::FramedOnly`] went).
    remotefx_advertised: bool,
    remotefx: ironrdp_graphics::rfx::MessageDecoder,
    framed_only: bool,
    /// A payload's planes and its pixels, kept from payload to payload ([`Shown::again`]),
    /// and the decoder of the Planar kinds that aren't run-length planes of R, G and B.
    planes: Vec<u8>,
    tile: Vec<u8>,
    planar: ironrdp_graphics::rdp6::BitmapStreamDecoder,
    /// What QoE frame acks' `timestamp`s count from.
    epoch: Instant,
    /// An ARC reconnect the edge's `NewEpoch` asked for ([`Self::reconnected`]): the new
    /// pipeline's confirm answers it.
    reconnect_asked: bool,
    /// The latest [`Broken`] was a surface's first H.264 frame that isn't an IDR: what an ARC
    /// reconnect may take the session past ([`super::reconnect`]).
    not_idr: bool,
    pub counts: GfxCounts,
}

/// A GFX frame that waits for its ack.
#[derive(Debug, Clone, Copy)]
struct Owed {
    gfx: u32,
    /// The SWP frame, if it was forwarded.
    swp: Option<u64>,
    /// It ended between a re-advertise and its confirm: never acked once the confirm
    /// comes, acked as usual if none comes in time.
    held: bool,
    /// Its QoE frame ack's `timestamp` (its `StartFrame`'s, in ms since the translator began)
    /// and `timeDiffSE`.
    started_ms: u32,
    se_ms: u16,
}

impl Default for Translator {
    fn default() -> Self {
        Self::new()
    }
}

impl Translator {
    /// The Text profile's translator.
    pub fn new() -> Self {
        Self::with_profile(GfxProfile::Text)
    }

    /// A translator for a session of `profile`.
    pub fn with_profile(profile: GfxProfile) -> Self {
        Self {
            phase: Phase::Caps,
            surfaces: HashMap::new(),
            pixels: 0,
            cache: HashMap::new(),
            frame: None,
            swp_frame: 0,
            acks: VecDeque::new(),
            decoded: 0,
            readvertised: None,
            confirmed: None,
            clear_reset: false,
            profile,
            small_cache: false,
            cache_limit: (MAX_CACHE_SLOT, MAX_CACHE_BYTES),
            qoe: false,
            remotefx_advertised: true,
            remotefx: ironrdp_graphics::rfx::MessageDecoder::new(),
            framed_only: false,
            planes: Vec::new(),
            tile: Vec::new(),
            planar: ironrdp_graphics::rdp6::BitmapStreamDecoder::default(),
            epoch: Instant::now(),
            reconnect_asked: false,
            not_idr: false,
            counts: GfxCounts {
                profile: profile.name(),
                ..GfxCounts::default()
            },
        }
    }

    /// The translator of a session that advertises `SMALL_CACHE` when `small_cache`:
    /// from a confirm of a set that carries it, the server is held to 4,096 slots and 16 MB.
    pub fn with_small_cache(self, small_cache: bool) -> Self {
        Self {
            small_cache,
            ..self
        }
    }

    /// The translator of a session that advertised the RemoteFX bitmap codec when `remotefx`:
    /// without it, RemoteFX inside GFX ends the session `target_unsupported`, as a codec never
    /// asked for does.
    pub fn with_remotefx(self, remotefx: bool) -> Self {
        Self {
            remotefx_advertised: remotefx,
            ..self
        }
    }

    /// The cache's most slots and bytes, now.
    pub fn cache_limit(&self) -> (u16, u64) {
        self.cache_limit
    }

    /// The cache's limits from a confirmed set.
    fn confirm_cache(&mut self, version: CapabilityVersion) {
        let small = self.small_cache && carries_small_cache(version);
        self.cache_limit = if small {
            (SMALL_CACHE_SLOTS, SMALL_CACHE_BYTES)
        } else {
            (MAX_CACHE_SLOT, MAX_CACHE_BYTES)
        };
        self.counts.small_cache = small;
    }

    /// The profile its confirms are checked by (`readvertise_as` changes it).
    pub fn profile(&self) -> GfxProfile {
        self.profile
    }

    /// GFX frames waiting for their acks.
    pub fn unacked(&self) -> usize {
        self.acks.len()
    }

    /// The `CapabilitiesAdvertise` that asks the host for an in-channel
    /// reset, with the capability sets the session advertised at its start. `None` (the edge is
    /// answered `started: false` at once) before the pipeline opens, or while a re-advertise of
    /// ours waits for its answer.
    pub fn readvertise(&mut self, now: Instant) -> Option<GfxPdu> {
        self.readvertise_as(self.profile, now)
    }

    /// [`Self::readvertise`] with `profile`'s capability sets, for `salsa
    /// rdp probe --epoch-profile` (does a re-advertise take changed flags?). The confirm that
    /// answers, and everything after it, is checked as `profile`'s. Sessions never ask for another
    /// profile.
    pub fn readvertise_as(&mut self, profile: GfxProfile, now: Instant) -> Option<GfxPdu> {
        if self.phase == Phase::Caps || self.asking() {
            return None;
        }
        self.readvertised = Some(now);
        self.counts.readvertises += 1;
        self.profile = profile;
        self.counts.profile = profile.name();
        Some(caps_advertise_with(profile, self.small_cache))
    }

    /// A re-advertise of ours waits for its answer: for its confirm, or for the PDU after it.
    pub fn asking(&self) -> bool {
        self.readvertised.is_some() || matches!(self.confirmed, Some((_, true)))
    }

    /// When the re-advertise that waits for its confirm times out.
    pub fn confirm_deadline(&self) -> Option<Instant> {
        self.readvertised.map(|at| at + EPOCH_CONFIRM_TIMEOUT)
    }

    /// No confirm came in [`EPOCH_CONFIRM_TIMEOUT`]: the held frames are acked as usual, a confirm
    /// that comes later is unasked, and the caller answers `started: false` when this is true.
    pub fn confirm_expired(&mut self, now: Instant) -> bool {
        if self.confirm_deadline().is_none_or(|at| now < at) {
            return false;
        }
        self.readvertised = None;
        for owed in &mut self.acks {
            owed.held = false;
        }
        true
    }

    /// Checks and translates one PDU. Nothing of a PDU that fails a check is in `out`.
    pub fn translate(&mut self, pdu: GfxPdu, out: &mut Vec<Out>) -> Result<(), Broken> {
        // The PDU after a later confirm decides whether the host reset. A
        // `ResetGraphics` starts the `Epoch` ([`Self::running`]); any other PDU belongs to the
        // current epoch, as if no confirm had come.
        if !matches!(pdu, GfxPdu::ResetGraphics(_))
            && let Some((_, asked)) = self.confirmed.take()
        {
            self.counts.unreset += 1;
            self.clear_reset = true;
            if asked {
                out.push(Out::EpochAnswer { started: false });
            }
        }
        match self.phase {
            Phase::Caps => {
                let GfxPdu::CapabilitiesConfirm(confirm) = pdu else {
                    return Err(protocol(format!(
                        "{} before the CapabilitiesConfirm",
                        pdu_name(&pdu)
                    )));
                };
                let version = self.take_confirm(&confirm)?;
                self.phase = Phase::Reset;
                self.counts.caps = Some(version_name(version));
                self.counts.epochs = 1;
                out.push(Out::Opened { caps: version });
                out.push(Out::Display(DisplayMessage::Epoch {
                    epoch: 1,
                    reason: EpochReason::Start,
                }));
                Ok(())
            }
            Phase::Reset => match pdu {
                GfxPdu::ResetGraphics(_) => {
                    self.phase = Phase::Running;
                    self.running(pdu, out)
                }
                GfxPdu::CapabilitiesConfirm(confirm) => self.reconfirm(&confirm, out),
                other => Err(protocol(format!(
                    "{} before the first ResetGraphics",
                    pdu_name(&other)
                ))),
            },
            Phase::Running => self.running(pdu, out),
            // A re-opened pipeline starts as the first did, with a confirm, and is a new epoch.
            Phase::Closed => {
                let GfxPdu::CapabilitiesConfirm(confirm) = pdu else {
                    return Err(protocol(format!(
                        "{} before the re-opened channel's CapabilitiesConfirm",
                        pdu_name(&pdu)
                    )));
                };
                let version = self.take_confirm(&confirm)?;
                self.phase = Phase::Reset;
                self.reset(version, out);
                out.push(Out::Confirmed { caps: version });
                if std::mem::take(&mut self.reconnect_asked) {
                    out.push(Out::EpochAnswer { started: true });
                }
                Ok(())
            }
        }
    }

    /// A `CapabilitiesConfirm`'s checks, as the session's profile asks, and what it sets: whether
    /// AVC is allowed, the cache's limits and QoE acks. Its version.
    fn take_confirm(
        &mut self,
        confirm: &ironrdp_egfx::pdu::CapabilitiesConfirmPdu,
    ) -> Result<CapabilityVersion, Broken> {
        let parsed = checked_confirm(confirm, self.profile)?;
        self.counts.avc = !avc_disabled(&parsed);
        self.confirm_cache(parsed.version());
        self.qoe = takes_qoe(parsed.version());
        Ok(parsed.version())
    }

    /// The server closed the graphics channel (MS-RDPEGFX: a re-opened graphics pipeline). What
    /// the old channel owed goes with it: its acks, a re-advertise's wait, which is answered
    /// `started: false`, and the frame open, whose SWP frame, if it began, ends with what it drew.
    /// The re-opened channel's confirm starts an `Epoch` ([`Self::translate`]). Before the first
    /// confirm there is nothing to forget.
    pub fn closed(&mut self, out: &mut Vec<Out>) {
        if self.phase == Phase::Caps {
            return;
        }
        self.forget(out);
        self.counts.closed += 1;
    }

    /// An ARC reconnect ([`super::reconnect`]): the old connection's pipeline goes as a closed
    /// channel's does, and the new connection's confirm starts an `Epoch`, which answers the
    /// edge's `NewEpoch` `started: true` when `asked`. Its QoE `totalFramesDecoded` counts
    /// from that confirm.
    pub fn reconnected(&mut self, asked: bool, out: &mut Vec<Out>) {
        self.forget(out);
        self.reconnect_asked = asked;
        self.not_idr = false;
        self.counts.reconnects += 1;
    }

    /// A `NewEpoch` while a reconnect's new pipeline hasn't confirmed: that confirm answers it.
    /// False when no such confirm waits.
    pub fn ask_at_confirm(&mut self) -> bool {
        if self.phase != Phase::Closed {
            return false;
        }
        self.reconnect_asked = true;
        true
    }

    /// Whether the latest [`Broken`] was a surface's first H.264 frame that isn't an IDR.
    pub fn not_idr(&self) -> bool {
        self.not_idr
    }

    /// What the old pipeline owed goes: its acks, a re-advertise's wait (answered `started:
    /// false`), and the frame open, whose SWP frame, if it began, ends with what it drew. The
    /// next confirm starts an `Epoch`.
    fn forget(&mut self, out: &mut Vec<Out>) {
        if self.asking() {
            out.push(Out::EpochAnswer { started: false });
        }
        self.readvertised = None;
        self.confirmed = None;
        if let Some(Frame { swp: Some(n), .. }) = self.frame.take() {
            self.counts.forwarded += 1;
            out.push(Out::Display(DisplayMessage::FrameEnd { frame: n }));
        }
        self.acks.clear();
        self.phase = Phase::Closed;
    }

    /// A `CapabilitiesConfirm` after the first: checked as the first is,
    /// outside any frame. The frames our re-advertise held are dropped from the ack queue, never
    /// to be acked, and the next PDU decides whether the host reset.
    fn reconfirm(
        &mut self,
        confirm: &ironrdp_egfx::pdu::CapabilitiesConfirmPdu,
        out: &mut Vec<Out>,
    ) -> Result<(), Broken> {
        if self.frame.is_some() {
            return Err(protocol("a CapabilitiesConfirm inside a frame"));
        }
        let version = self.take_confirm(confirm)?;
        let asked = self.readvertised.take().is_some();
        if asked {
            self.acks.retain(|owed| !owed.held);
        }
        // `totalFramesDecoded` counts from this confirm (MS-RDPEGFX 2.2.2.13), reset or not:
        // Windows Server 2025 drops the connection when it doesn't.
        self.decoded = 0;
        self.confirmed = Some((version, asked));
        out.push(Out::Confirmed { caps: version });
        Ok(())
    }

    /// The host reset its graphics pipeline in-channel: everything of the
    /// old pipeline goes (its surfaces, the cache's mirror, each surface's last payload, and the
    /// acks still owed to it), `totalFramesDecoded` counts from 0, and an `Epoch` starts.
    fn reset(&mut self, version: CapabilityVersion, out: &mut Vec<Out>) {
        self.surfaces.clear();
        self.pixels = 0;
        self.cache.clear();
        self.counts.cache_slots = 0;
        self.counts.cache_bytes = 0;
        self.acks.clear();
        self.decoded = 0;
        // An `Epoch` starts every decoder afresh.
        self.clear_reset = false;
        self.counts.epochs += 1;
        self.counts.resets += 1;
        self.counts.caps = Some(version_name(version));
        out.push(Out::Display(DisplayMessage::Epoch {
            epoch: self.counts.epochs,
            reason: EpochReason::Reset,
        }));
    }

    /// A `ResetGraphics`'s checks: outside a frame, its size within SWP's, at most 16 monitors.
    fn check_reset(&self, reset: &ResetGraphicsPdu) -> Result<(), Broken> {
        if self.frame.is_some() {
            return Err(protocol("a ResetGraphics inside a frame"));
        }
        let side = |n: u32| (1..=u32::from(MAX_SIDE)).contains(&n);
        if !side(reset.width) || !side(reset.height) {
            return Err(protocol(format!(
                "a ResetGraphics of {} × {}",
                reset.width, reset.height
            )));
        }
        if reset.monitors.len() > MAX_MONITORS {
            return Err(protocol(format!(
                "a ResetGraphics with {} monitors",
                reset.monitors.len()
            )));
        }
        Ok(())
    }

    fn running(&mut self, pdu: GfxPdu, out: &mut Vec<Out>) -> Result<(), Broken> {
        match pdu {
            GfxPdu::ResetGraphics(reset) => {
                // Right after a later confirm, the host reset its pipeline: after the
                // reset's own checks, so that nothing of a PDU that fails is in `out`.
                let confirmed = self.confirmed.take();
                self.check_reset(&reset)?;
                if let Some((version, _)) = confirmed {
                    self.reset(version, out);
                }
                out.push(Out::Display(DisplayMessage::Layout {
                    width: reset.width as u16,
                    height: reset.height as u16,
                }));
                if let Some((_, true)) = confirmed {
                    out.push(Out::EpochAnswer { started: true });
                }
                Ok(())
            }
            GfxPdu::CreateSurface(create) => self.create_surface(&create, out),
            GfxPdu::DeleteSurface(delete) => {
                let id = delete.surface_id;
                let Some(surface) = self.surfaces.remove(&id) else {
                    return Err(missing("DeleteSurface", id));
                };
                self.pixels -= u64::from(surface.width) * u64::from(surface.height);
                self.forward(out, DisplayMessage::DeleteSurface { surface: id + 1 });
                Ok(())
            }
            GfxPdu::MapSurfaceToOutput(map) => self.map_surface(
                "MapSurfaceToOutput",
                map.surface_id,
                (map.output_origin_x, map.output_origin_y),
                None,
                out,
            ),
            // Windows Server 2019 and 2022 (GFX 10.6) map their surfaces
            // this way, at the surface's own size. That is a map; another size is a scale,
            // which Salsa doesn't do.
            GfxPdu::MapSurfaceToScaledOutput(map) => self.map_surface(
                "MapSurfaceToScaledOutput",
                map.surface_id,
                (map.output_origin_x, map.output_origin_y),
                Some((map.target_width, map.target_height)),
                out,
            ),
            GfxPdu::StartFrame(start) => {
                if self.frame.is_some() {
                    return Err(protocol("a StartFrame inside a frame"));
                }
                self.frame = Some(Frame {
                    gfx: start.frame_id,
                    swp: None,
                    started: Instant::now(),
                });
                Ok(())
            }
            GfxPdu::EndFrame(end) => {
                let Some(frame) = self.frame.take_if(|open| open.gfx == end.frame_id) else {
                    return Err(protocol(match &self.frame {
                        Some(open) => format!(
                            "an EndFrame for frame {} inside frame {}",
                            end.frame_id, open.gfx
                        ),
                        None => format!("an EndFrame for frame {} outside a frame", end.frame_id),
                    }));
                };
                self.counts.frames += 1;
                match frame.swp {
                    Some(n) => {
                        self.counts.forwarded += 1;
                        out.push(Out::Display(DisplayMessage::FrameEnd { frame: n }));
                    }
                    None => self.counts.dropped += 1,
                }
                self.acks.push_back(Owed {
                    gfx: frame.gfx,
                    swp: frame.swp,
                    held: self.readvertised.is_some(),
                    // A timestamp wraps, as a tick count does; a longer frame reads as the most.
                    started_ms: frame
                        .started
                        .saturating_duration_since(self.epoch)
                        .as_millis() as u32,
                    se_ms: u16::try_from(frame.started.elapsed().as_millis()).unwrap_or(u16::MAX),
                });
                self.counts.unacked_max = self.counts.unacked_max.max(self.acks.len() as u64);
                Ok(())
            }
            GfxPdu::WireToSurface1(w) => self.wire_to_surface(w, out),
            GfxPdu::WireToSurface2(w) => self.progressive(w, out),
            GfxPdu::SolidFill(fill) => self.solid_fill(&fill, out),
            GfxPdu::SurfaceToSurface(copy) => self.surface_to_surface(&copy, out),
            GfxPdu::SurfaceToCache(store) => self.surface_to_cache(&store, out),
            GfxPdu::CacheToSurface(paste) => self.cache_to_surface(&paste, out),
            GfxPdu::EvictCacheEntry(evict) => {
                let slot = cache_slot("EvictCacheEntry", evict.cache_slot, self.cache_limit.0)?;
                self.count("evict_cache");
                // An empty slot: both clients do nothing, and salsa frame would refuse it.
                if let Some((w, h)) = self.cache.remove(&slot) {
                    self.counts.cache_slots -= 1;
                    self.counts.cache_bytes -= bitmap_bytes(w, h);
                    self.forward(out, DisplayMessage::EvictCache { slot });
                }
                Ok(())
            }
            // Codec context ids aren't modelled: a surface's Progressive state is
            // its surface's, whatever context a payload names.
            GfxPdu::DeleteEncodingContext(_) => {
                self.count("delete_encoding_context");
                Ok(())
            }
            GfxPdu::CapabilitiesConfirm(confirm) => self.reconfirm(&confirm, out),
            other @ (GfxPdu::CacheImportReply(_)
            | GfxPdu::MapSurfaceToWindow(_)
            | GfxPdu::MapSurfaceToScaledWindow(_)) => Err(unsupported(format!(
                "{}, which this profile never asks for",
                pdu_name(&other)
            ))),
            other @ (GfxPdu::FrameAcknowledge(_)
            | GfxPdu::QoeFrameAcknowledge(_)
            | GfxPdu::CapabilitiesAdvertise(_)
            | GfxPdu::CacheImportOffer(_)) => Err(protocol(format!(
                "{}, a client's PDU, from the server",
                pdu_name(&other)
            ))),
            _ => Err(unsupported("a GFX PDU Salsa doesn't know")),
        }
    }

    /// A `MapSurfaceToOutput`, or a `MapSurfaceToScaledOutput` with its `target` size:
    /// a known surface, its origin within `MAX_COORD`, and a target, if any, of the
    /// surface's own size. A scaled map counts `map_surface_to_scaled_output`.
    fn map_surface(
        &mut self,
        what: &'static str,
        id: u16,
        (x, y): (u32, u32),
        target: Option<(u32, u32)>,
        out: &mut Vec<Out>,
    ) -> Result<(), Broken> {
        let Some(surface) = self.surfaces.get(&id) else {
            return Err(missing(what, id));
        };
        let coord = |n: u32| n <= u32::from(MAX_COORD);
        if !coord(x) || !coord(y) {
            return Err(protocol(format!("a {what} to ({x}, {y})")));
        }
        if let Some((tw, th)) = target {
            let (w, h) = (surface.width, surface.height);
            if (tw, th) != (u32::from(w), u32::from(h)) {
                return Err(unsupported(format!(
                    "{what} of a {w}x{h} surface to {tw}x{th}: Salsa doesn't scale surfaces"
                )));
            }
            self.count("map_surface_to_scaled_output");
        }
        self.forward(
            out,
            DisplayMessage::MapSurfaceToOutput {
                surface: id + 1,
                x: x as u16,
                y: y as u16,
            },
        );
        Ok(())
    }

    /// A `CreateSurface`. For an id that exists it replaces the surface, as FreeRDP's and IronRDP's
    /// clients do: the old one is deleted first, and the new one starts black.
    fn create_surface(
        &mut self,
        create: &CreateSurfacePdu,
        out: &mut Vec<Out>,
    ) -> Result<(), Broken> {
        let id = create.surface_id;
        if id == u16::MAX {
            return Err(protocol("a CreateSurface with id 65535"));
        }
        let (w, h) = (create.width, create.height);
        if !(1..=MAX_SIDE).contains(&w) || !(1..=MAX_SIDE).contains(&h) {
            return Err(protocol(format!("a CreateSurface of {w} × {h}")));
        }
        // The budgets count the new size: a replaced surface's area is given back first.
        let old = self
            .surfaces
            .get(&id)
            .map(|s| u64::from(s.width) * u64::from(s.height));
        let others = self.surfaces.len() - usize::from(old.is_some());
        let pixels = self.pixels - old.unwrap_or(0);
        let area = u64::from(w) * u64::from(h);
        if others >= MAX_SURFACES || pixels + area > MAX_SURFACE_PIXELS {
            return Err(protocol(format!(
                "a CreateSurface beyond the budgets: {others} surfaces of {pixels} pixels, and {w} × {h}"
            )));
        }
        if old.is_some() {
            self.counts.replaced += 1;
            self.forward(out, DisplayMessage::DeleteSurface { surface: id + 1 });
        }
        // Its remembered repaint goes with the old surface.
        self.surfaces.insert(
            id,
            Surface {
                width: w,
                height: h,
                shown: Shown::default(),
                h264: false,
            },
        );
        self.pixels = pixels + area;
        self.forward(
            out,
            DisplayMessage::CreateSurface {
                surface: id + 1,
                width: w,
                height: h,
            },
        );
        Ok(())
    }

    fn wire_to_surface(
        &mut self,
        mut w: WireToSurface1Pdu,
        out: &mut Vec<Out>,
    ) -> Result<(), Broken> {
        // AVC only under Video, while the latest confirm allows it.
        let avc = match w.codec_id {
            Codec1Type::Avc420 => Some(AvcCodec::Avc420),
            Codec1Type::Avc444 => Some(AvcCodec::Avc444),
            Codec1Type::Avc444v2 => Some(AvcCodec::Avc444v2),
            _ => None,
        };
        if let Some(avc) = avc
            && self.profile == GfxProfile::Video
            && self.counts.avc
        {
            return self.avc(avc, w, out);
        }
        let codec = match w.codec_id {
            Codec1Type::Planar => CODEC_PLANAR,
            Codec1Type::Uncompressed => CODEC_UNCOMPRESSED,
            Codec1Type::ClearCodec => CODEC_CLEARCODEC,
            Codec1Type::Alpha => CODEC_ALPHA,
            Codec1Type::RemoteFx if self.remotefx_advertised => CODEC_REMOTEFX,
            other => {
                return Err(unsupported(format!(
                    "a WireToSurface1 with codec {other:?}, which this profile never asks for"
                )));
            }
        };
        let id = w.surface_id;
        let Some(surface) = self.surfaces.get_mut(&id) else {
            return Err(missing("WireToSurface1", id));
        };
        let rect = rect_within("WireToSurface1", &w.destination_rectangle, id, surface)?;
        let [_, _, width, height] = rect;
        payload_fits("WireToSurface1", &w.bitmap_data)?;
        let want = usize::from(width) * usize::from(height) * 4;
        if codec == CODEC_UNCOMPRESSED && w.bitmap_data.len() != want {
            return Err(protocol(format!(
                "an Uncompressed payload of {} bytes for {width} × {height}",
                w.bitmap_data.len()
            )));
        }
        if codec == CODEC_PLANAR && !planar_fits(&w.bitmap_data, width, height) {
            return Err(protocol(format!(
                "a Planar payload of {} bytes that isn't a {width} × {height} bitmap stream",
                w.bitmap_data.len()
            )));
        }
        if codec == CODEC_REMOTEFX {
            if let Err(e) = self.remotefx.parse(&w.bitmap_data) {
                return Err(protocol(format!(
                    "a RemoteFX payload on surface {id} that doesn't parse: {e}"
                )));
            }
            if !std::mem::replace(&mut self.framed_only, true) {
                out.push(Out::FramedOnly);
            }
        }
        let decoded = match codec {
            // B, G, R and a byte that isn't looked at.
            CODEC_UNCOMPRESSED => {
                self.tile.clear();
                self.tile.extend(
                    (w.bitmap_data.as_chunks::<4>().0.iter()).flat_map(|p| [p[2], p[1], p[0], 255]),
                );
                true
            }
            // As `salsa frame` decodes it: run-length planes straight to pixels, and any other
            // kind with IronRDP's decoder. (One that doesn't decode is the model's to refuse.)
            CODEC_PLANAR => {
                let (width, height) = (usize::from(width), usize::from(height));
                salsa_frame::planar::rle(
                    &w.bitmap_data,
                    width,
                    height,
                    &mut self.planes,
                    &mut self.tile,
                ) || {
                    self.planes.clear();
                    let decoded = self.planar.decode_bitmap_stream_to_rgb24(
                        &w.bitmap_data,
                        &mut self.planes,
                        width,
                        height,
                    );
                    self.tile.clear();
                    self.tile.extend(
                        (self.planes.as_chunks::<3>().0.iter())
                            .flat_map(|p| [p[0], p[1], p[2], 255]),
                    );
                    decoded.is_ok() && self.planes.len() == width * height * 3
                }
            }
            _ => false,
        };
        if decoded {
            if surface
                .shown
                .again((surface.width, surface.height), rect, &self.tile)
            {
                // The same pixels again: neither recorded nor forwarded.
                return Ok(());
            }
        } else {
            // ClearCodec keeps state and Alpha isn't looked into: never dropped, and what the
            // surface shows is no longer what its repaints drew.
            surface.shown.forget();
        }
        if codec == CODEC_CLEARCODEC && std::mem::take(&mut self.clear_reset) {
            w.bitmap_data[0] |= FLAG_CACHE_RESET;
            self.counts.clear_resets += 1;
        }
        self.forward_codec(id, codec, rect, w.bitmap_data, out);
        Ok(())
    }

    /// Counts a checked payload for `codec`, then draws it as SWP's `Codec` at `rect` on surface
    /// `id`, after the `CodecPart`s of its first bytes when it is over
    /// [`MAX_PART`](salsa_proto::display::MAX_PART).
    fn forward_codec(
        &mut self,
        id: u16,
        codec: u64,
        rect: [u16; 4],
        payload: Vec<u8>,
        out: &mut Vec<Out>,
    ) {
        self.count_codec(codec, payload.len());
        let [x, y, width, height] = rect;
        self.draw(
            out,
            codec_parts(Codec {
                surface: id + 1,
                codec,
                x,
                y,
                width,
                height,
                payload,
            }),
        );
    }

    /// An AVC payload under the Video profile: its surface exists and its
    /// `destRect` lies within it; its bitmap stream parses and every view keeps rule 6's limits for
    /// the surface; the surface's first view is an IDR with its SPS and PPS; every SPS is
    /// rewritten and the payload rebuilt; and the rebuilt payload fits. It is never dropped as a
    /// repaint.
    fn avc(
        &mut self,
        avc: AvcCodec,
        w: WireToSurface1Pdu,
        out: &mut Vec<Out>,
    ) -> Result<(), Broken> {
        let id = w.surface_id;
        let Some(surface) = self.surfaces.get_mut(&id) else {
            return Err(missing("WireToSurface1", id));
        };
        let rect = rect_within("WireToSurface1", &w.destination_rectangle, id, surface)?;
        if w.bitmap_data.is_empty() {
            return Err(protocol("a WireToSurface1 with an empty payload"));
        }
        let (payload, views) =
            salsa_h264::avc::checked(avc, surface.width, surface.height, &w.bitmap_data)
                .map_err(|e| protocol(format!("an {avc:?} payload on surface {id}: {e}")))?;
        if !surface.h264 && !views.first().is_some_and(|v| v.starts_stream()) {
            self.not_idr = true;
            return Err(protocol(format!(
                "the first H.264 frame on surface {id} isn't an IDR with its SPS and PPS"
            )));
        }
        // Only a view with an SPS changes in the rewrite; without one, the payload is forwarded
        // as it came.
        let lc = payload.lc;
        let (rebuilt, rewritten) = if views.iter().any(|v| v.sps) {
            salsa_h264::avc::rewrite_payload(&payload)
                .map_err(|e| protocol(format!("an {avc:?} payload on surface {id}: {e}")))?
        } else {
            (w.bitmap_data, 0)
        };
        payload_fits("WireToSurface1", &rebuilt)?;
        surface.h264 = true;
        surface.shown.forget();
        let h264 = &mut self.counts.h264;
        h264.views += views.len() as u64;
        h264.idr += views.iter().filter(|v| v.idr).count() as u64;
        h264.sps += rewritten;
        for v in &views {
            for (n, more) in h264.poc_types.iter_mut().zip(v.poc_types) {
                *n += more;
            }
        }
        if let Some(lc) = lc.filter(|&lc| lc < 3) {
            h264.lc[usize::from(lc)] += 1;
        }
        if let Some(codec) = views.iter().rev().find_map(|v| v.codec.clone()) {
            h264.codec = Some(codec);
        }
        self.forward_codec(id, avc.swp(), rect, rebuilt, out);
        Ok(())
    }

    /// A `WireToSurface2`: one Progressive stream for its surface. It has no rect, so SWP's is
    /// its surface's size; its codec context id isn't forwarded.
    fn progressive(&mut self, w: WireToSurface2Pdu, out: &mut Vec<Out>) -> Result<(), Broken> {
        let id = w.surface_id;
        let Some(surface) = self.surfaces.get_mut(&id) else {
            return Err(missing("WireToSurface2", id));
        };
        payload_fits("WireToSurface2", &w.bitmap_data)?;
        // Never dropped as a repaint: each stream carries a frame index, and leaving one out
        // would leave its tiles out of step.
        surface.shown.forget();
        let (width, height) = (surface.width, surface.height);
        self.forward_codec(
            id,
            CODEC_PROGRESSIVE,
            [0, 0, width, height],
            w.bitmap_data,
            out,
        );
        Ok(())
    }

    fn solid_fill(&mut self, fill: &SolidFillPdu, out: &mut Vec<Out>) -> Result<(), Broken> {
        let id = fill.surface_id;
        let Some(surface) = self.surfaces.get_mut(&id) else {
            return Err(missing("SolidFill", id));
        };
        let mut rects = Vec::with_capacity(fill.rectangles.len() * 4);
        for r in &fill.rectangles {
            rects.extend(rect_within("SolidFill", r, id, surface)?);
        }
        if !rects.is_empty() {
            surface.shown.forget();
        }
        self.count("solid_fill");
        // fillPixel is B, G, R and a fourth byte, which is dropped: the output is opaque.
        let color = [fill.fill_pixel.r, fill.fill_pixel.g, fill.fill_pixel.b];
        let messages = rects
            .chunks(MAX_RECT_VALUES)
            .map(|rects| DisplayMessage::SolidFill {
                surface: id + 1,
                color,
                rects: rects.to_vec(),
            });
        self.draw(out, messages);
        Ok(())
    }

    fn surface_to_surface(
        &mut self,
        copy: &SurfaceToSurfacePdu,
        out: &mut Vec<Out>,
    ) -> Result<(), Broken> {
        let (src, dst) = (copy.source_surface_id, copy.destination_surface_id);
        let Some(source) = self.surfaces.get(&src) else {
            return Err(missing("SurfaceToSurface", src));
        };
        let rect = rect_within("SurfaceToSurface", &copy.source_rectangle, src, source)?;
        let Some(destination) = self.surfaces.get_mut(&dst) else {
            return Err(missing("SurfaceToSurface", dst));
        };
        let points = points_within(
            "SurfaceToSurface",
            &copy.destination_points,
            (rect[2], rect[3]),
            dst,
            destination,
        )?;
        if !points.is_empty() {
            destination.shown.forget();
        }
        self.count("surface_to_surface");
        // Within one surface each point reads the surface as the points before it left it, as
        // FreeRDP copies, while one SWP message reads its source once: a message a point.
        let a_message = if src == dst { 2 } else { MAX_POINT_VALUES };
        let messages = points
            .chunks(a_message)
            .map(|points| DisplayMessage::SurfaceToSurface {
                source: src + 1,
                rect,
                destination: dst + 1,
                points: points.to_vec(),
            });
        self.draw(out, messages);
        Ok(())
    }

    fn surface_to_cache(
        &mut self,
        store: &SurfaceToCachePdu,
        out: &mut Vec<Out>,
    ) -> Result<(), Broken> {
        let id = store.surface_id;
        let Some(surface) = self.surfaces.get(&id) else {
            return Err(missing("SurfaceToCache", id));
        };
        let slot = cache_slot("SurfaceToCache", store.cache_slot, self.cache_limit.0)?;
        let rect = rect_within("SurfaceToCache", &store.source_rectangle, id, surface)?;
        let [_, _, width, height] = rect;
        // The slot's old bitmap is gone before the new one is counted, as salsa frame counts.
        let old = self.cache.get(&slot).map(|&(w, h)| bitmap_bytes(w, h));
        let bytes = self.counts.cache_bytes - old.unwrap_or(0) + bitmap_bytes(width, height);
        let max_bytes = self.cache_limit.1;
        if bytes > max_bytes {
            return Err(protocol(format!(
                "a SurfaceToCache of {width} × {height} into slot {slot}, which takes the cache \
                 to {bytes} bytes, over {max_bytes}"
            )));
        }
        self.cache.insert(slot, (width, height));
        self.counts.cache_slots = self.cache.len() as u64;
        self.counts.cache_bytes = bytes;
        self.count("surface_to_cache");
        // cacheKey belongs to the persistent cache, which is never offered: not forwarded.
        self.forward(
            out,
            DisplayMessage::SurfaceToCache {
                surface: id + 1,
                slot,
                rect,
            },
        );
        Ok(())
    }

    fn cache_to_surface(
        &mut self,
        paste: &CacheToSurfacePdu,
        out: &mut Vec<Out>,
    ) -> Result<(), Broken> {
        let slot = cache_slot("CacheToSurface", paste.cache_slot, self.cache_limit.0)?;
        let Some(&bitmap) = self.cache.get(&slot) else {
            return Err(protocol(format!(
                "a CacheToSurface from slot {slot}, which is empty"
            )));
        };
        let id = paste.surface_id;
        let Some(surface) = self.surfaces.get_mut(&id) else {
            return Err(missing("CacheToSurface", id));
        };
        let points = points_within(
            "CacheToSurface",
            &paste.destination_points,
            bitmap,
            id,
            surface,
        )?;
        if !points.is_empty() {
            surface.shown.forget();
        }
        self.count("cache_to_surface");
        let messages =
            points
                .chunks(MAX_POINT_VALUES)
                .map(|points| DisplayMessage::CacheToSurface {
                    slot,
                    surface: id + 1,
                    points: points.to_vec(),
                });
        self.draw(out, messages);
        Ok(())
    }

    /// Counts a command that passed its checks.
    fn count(&mut self, command: &'static str) {
        *self.counts.commands.entry(command).or_default() += 1;
    }

    /// Counts a codec payload that is forwarded.
    fn count_codec(&mut self, codec: u64, bytes: usize) {
        let name = codec_name(codec).expect("a codec the translator forwards");
        let counts = self.counts.codecs.entry(name).or_default();
        counts.0 += 1;
        counts.1 += bytes as u64;
        self.counts.payload_max = self.counts.payload_max.max(bytes as u64);
    }

    /// Forwards a drawing command's messages: inside the GFX frame open, or, outside any, in an
    /// SWP frame of their own, as FreeRDP's client draws them. No GFX frame is behind that
    /// one, so no ack follows it.
    fn draw(&mut self, out: &mut Vec<Out>, messages: impl IntoIterator<Item = DisplayMessage>) {
        let mut messages = messages.into_iter().peekable();
        if messages.peek().is_none() {
            return;
        }
        if self.frame.is_some() {
            for m in messages {
                self.forward(out, m);
            }
            return;
        }
        self.swp_frame += 1;
        let frame = self.swp_frame;
        self.counts.unframed += 1;
        self.counts.forwarded += 1;
        out.push(Out::Display(DisplayMessage::FrameBegin { frame }));
        out.extend(messages.map(Out::Display));
        out.push(Out::Display(DisplayMessage::FrameEnd { frame }));
    }

    /// Forwards `m`: inside a GFX frame, after the SWP frame's `FrameBegin`, opened at the frame's
    /// first forwarded message.
    fn forward(&mut self, out: &mut Vec<Out>, m: DisplayMessage) {
        if let Some(frame) = &mut self.frame
            && frame.swp.is_none()
        {
            self.swp_frame += 1;
            frame.swp = Some(self.swp_frame);
            out.push(Out::Display(DisplayMessage::FrameBegin {
                frame: self.swp_frame,
            }));
        }
        out.push(Out::Display(m));
    }

    /// The acks that may go now, in order: each forwarded frame once `frames_done` covers it and
    /// `recorder_ok`, each dropped frame once every frame before it is acked. Each
    /// `FrameAcknowledge` is followed by its frame's `QoeFrameAcknowledge` when the confirmed
    /// version takes them.
    ///
    /// Every ack of a call carries `queue_bytes` as its `queueDepth` ([`queue_depth`]):
    /// the edge's latest count of the display bytes between it and the screen; and
    /// every QoE ack `render_ms` as its `timeDiffEDR`.
    pub fn take_acks(
        &mut self,
        frames_done: u64,
        queue_bytes: u32,
        render_ms: u16,
        recorder_ok: bool,
    ) -> Vec<GfxPdu> {
        let mut acks = Vec::new();
        while let Some(&Owed {
            gfx,
            swp,
            held,
            started_ms,
            se_ms,
        }) = self.acks.front()
        {
            // A held frame waits for its re-advertise's confirm, or its timeout.
            let ready = !held
                && match swp {
                    Some(n) => recorder_ok && frames_done >= n,
                    None => true,
                };
            if !ready {
                break;
            }
            self.acks.pop_front();
            self.decoded = self.decoded.wrapping_add(1);
            self.counts.acked += 1;
            self.counts.queue_depth_last = queue_bytes;
            self.counts.queue_depth_max = self.counts.queue_depth_max.max(queue_bytes);
            acks.push(GfxPdu::FrameAcknowledge(FrameAcknowledgePdu {
                queue_depth: queue_depth(queue_bytes),
                frame_id: gfx,
                total_frames_decoded: self.decoded,
            }));
            if self.qoe {
                self.counts.qoe += 1;
                self.counts.qoe_se_ms = se_ms;
                self.counts.qoe_edr_ms = render_ms;
                acks.push(GfxPdu::QoeFrameAcknowledge(QoeFrameAcknowledgePdu {
                    frame_id: gfx,
                    timestamp: started_ms,
                    time_diff_se: se_ms,
                    time_diff_dr: render_ms,
                }));
            }
        }
        acks
    }
}

/// A `CapabilitiesConfirm`'s checks, the first's and every later one's: a version that was
/// advertised; under Text, with `AVC_DISABLED`. Under Video the host may confirm with it or
/// without it: it declines AVC with it.
fn checked_confirm(
    confirm: &ironrdp_egfx::pdu::CapabilitiesConfirmPdu,
    profile: GfxProfile,
) -> Result<CapabilitySet, Broken> {
    let caps = &confirm.0;
    let parsed = caps.parsed().ok().flatten().filter(|parsed| {
        advertised_for(profile)
            .iter()
            .any(|a| a.version() == parsed.version())
    });
    let Some(parsed) = parsed else {
        return Err(protocol(format!(
            "a CapabilitiesConfirm of version {:#x}, which wasn't advertised",
            caps.version.0
        )));
    };
    if profile == GfxProfile::Text && !avc_disabled(&parsed) {
        return Err(protocol("a CapabilitiesConfirm without AVC_DISABLED"));
    }
    Ok(parsed)
}

/// Whether a server that confirmed `version` takes QoE frame acks: MS-RDPEGFX defines them from
/// version 10 (FreeRDP's client sends them from 10 on). Every version a session advertises is.
pub fn takes_qoe(version: CapabilityVersion) -> bool {
    version.0 >= CapabilityVersion::V10.0
}

/// An ack's `queueDepth` from the edge's `queue_bytes`: 0 is
/// `Unavailable` (an empty queue reads the same), any other count `AvailableBytes`, capped below
/// `SUSPEND_FRAME_ACKNOWLEDGEMENT` (0xFFFFFFFF), which turns the server's flow control off and is
/// never sent.
pub fn queue_depth(queue_bytes: u32) -> QueueDepth {
    match queue_bytes {
        0 => QueueDepth::Unavailable,
        n => QueueDepth::AvailableBytes(n.min(0xFFFF_FFFE)),
    }
}

/// Whether `payload` is an RDP 6.0 bitmap stream (MS-RDPEGDI 2.2.2.5.1) of exactly `width` ×
/// `height` pixels, as `salsa frame`'s decoder (ironrdp-graphics') accepts it: its header, and
/// each plane's RLE segments filling its scanlines. It reads the structure only, and makes no
/// pixel: the adapter decodes no codec payload (D1), yet forwards none that `salsa frame` would
/// refuse for its rect.
pub fn planar_fits(payload: &[u8], width: u16, height: u16) -> bool {
    /// The most values one RLE segment decodes to.
    const MAX_SEGMENT: usize = 47;
    let Some((&header, rest)) = payload.split_first() else {
        return false;
    };
    let (w, h) = (usize::from(width), usize::from(height));
    let loss = header & 0x07;
    let subsampled = loss != 0 && header & 0x08 != 0;
    let rle = header & 0x10 != 0;
    let alpha = header & 0x20 == 0;
    let (cw, ch) = if subsampled {
        (w.div_ceil(2), h.div_ceil(2))
    } else {
        (w, h)
    };
    if !rle {
        // The planes, then one byte of padding; anything more is ignored.
        let Some((_, planes)) = rest.split_last() else {
            return false;
        };
        let alpha_plane = if alpha { w * h } else { 0 };
        return planes.len() >= alpha_plane + w * h + 2 * cw * ch;
    }
    let min = |pw: usize, ph: usize| ph * pw.div_ceil(MAX_SEGMENT);
    if rest.len() < min(w, h) * (1 + usize::from(alpha)) + 2 * min(cw, ch) {
        return false;
    }
    // Walks one plane's scanlines: the bytes it takes, if its segments fill each one exactly.
    let plane = |src: &[u8], pw: usize, ph: usize| -> Option<usize> {
        let mut at = 0;
        for _ in 0..ph {
            let mut columns = 0;
            while columns < pw {
                let control = *src.get(at)?;
                if control == 0 {
                    return None;
                }
                let (run, raw) = match control & 0x0F {
                    1 => (16 + usize::from(control >> 4), 0),
                    2 => (32 + usize::from(control >> 4), 0),
                    run => (usize::from(run), usize::from(control >> 4)),
                };
                if at + 1 + raw > src.len() || columns + raw + run > pw {
                    return None;
                }
                at += 1 + raw;
                columns += raw + run;
            }
        }
        Some(at)
    };
    let mut at = 0;
    let planes = [(alpha, w, h), (true, w, h), (true, cw, ch), (true, cw, ch)];
    for (present, pw, ph) in planes {
        if present {
            match plane(&rest[at..], pw, ph) {
                Some(n) => at += n,
                None => return false,
            }
        }
    }
    true
}

fn missing(what: &str, id: u16) -> Broken {
    protocol(format!("a {what} on surface {id}, which doesn't exist"))
}

/// A GFX rect (exclusive) as SWP's x, y, width and height, if it isn't empty and lies within
/// the surface.
fn rect_within(
    what: &str,
    r: &ExclusiveRectangle,
    id: u16,
    surface: &Surface,
) -> Result<[u16; 4], Broken> {
    if r.left >= r.right
        || r.top >= r.bottom
        || r.right > surface.width
        || r.bottom > surface.height
    {
        return Err(protocol(format!(
            "a {what} with the rect ({}, {})–({}, {}) of the {} × {} surface {id}",
            r.left, r.top, r.right, r.bottom, surface.width, surface.height
        )));
    }
    Ok([r.left, r.top, r.right - r.left, r.bottom - r.top])
}

/// Points as SWP's x and y values, if a `width` × `height` bitmap placed at each lies within the
/// surface.
fn points_within(
    what: &str,
    points: &[Point],
    (width, height): (u16, u16),
    id: u16,
    surface: &Surface,
) -> Result<Vec<u16>, Broken> {
    let mut values = Vec::with_capacity(points.len() * 2);
    for p in points {
        if u32::from(p.x) + u32::from(width) > u32::from(surface.width)
            || u32::from(p.y) + u32::from(height) > u32::from(surface.height)
        {
            return Err(protocol(format!(
                "a {what} of {width} × {height} to ({}, {}) of the {} × {} surface {id}",
                p.x, p.y, surface.width, surface.height
            )));
        }
        values.extend([p.x, p.y]);
    }
    Ok(values)
}

/// A cache slot, if it is one: 1–25,600, as FreeRDP's client holds them, or 1–4,096 under
/// `SMALL_CACHE`: 1–`max`.
fn cache_slot(what: &str, slot: u16, max: u16) -> Result<u16, Broken> {
    if (1..=max).contains(&slot) {
        Ok(slot)
    } else {
        Err(protocol(format!("a {what} with slot {slot}")))
    }
}

/// A cached bitmap's bytes, as rule 7 counts them.
fn bitmap_bytes(width: u16, height: u16) -> u64 {
    u64::from(width) * u64::from(height) * 4
}

/// A codec payload that may be forwarded: not empty, and within one display message.
fn payload_fits(what: &str, payload: &[u8]) -> Result<(), Broken> {
    if payload.is_empty() {
        return Err(protocol(format!("a {what} with an empty payload")));
    }
    if payload.len() > MAX_PAYLOAD {
        return Err(unsupported(format!(
            "a codec payload of {} bytes, over {MAX_PAYLOAD}",
            payload.len()
        )));
    }
    Ok(())
}

/// A PDU's name for the log: never its content.
pub fn pdu_name(pdu: &GfxPdu) -> &'static str {
    match pdu {
        GfxPdu::WireToSurface1(_) => "WireToSurface1",
        GfxPdu::WireToSurface2(_) => "WireToSurface2 (Progressive)",
        GfxPdu::DeleteEncodingContext(_) => "DeleteEncodingContext",
        GfxPdu::SolidFill(_) => "SolidFill",
        GfxPdu::SurfaceToSurface(_) => "SurfaceToSurface",
        GfxPdu::SurfaceToCache(_) => "SurfaceToCache",
        GfxPdu::CacheToSurface(_) => "CacheToSurface",
        GfxPdu::EvictCacheEntry(_) => "EvictCacheEntry",
        GfxPdu::CreateSurface(_) => "CreateSurface",
        GfxPdu::DeleteSurface(_) => "DeleteSurface",
        GfxPdu::StartFrame(_) => "StartFrame",
        GfxPdu::EndFrame(_) => "EndFrame",
        GfxPdu::FrameAcknowledge(_) => "FrameAcknowledge",
        GfxPdu::ResetGraphics(_) => "ResetGraphics",
        GfxPdu::MapSurfaceToOutput(_) => "MapSurfaceToOutput",
        GfxPdu::CacheImportOffer(_) => "CacheImportOffer",
        GfxPdu::CacheImportReply(_) => "CacheImportReply",
        GfxPdu::CapabilitiesAdvertise(_) => "CapabilitiesAdvertise",
        GfxPdu::CapabilitiesConfirm(_) => "CapabilitiesConfirm",
        GfxPdu::MapSurfaceToWindow(_) => "MapSurfaceToWindow",
        GfxPdu::QoeFrameAcknowledge(_) => "QoeFrameAcknowledge",
        GfxPdu::MapSurfaceToScaledOutput(_) => "MapSurfaceToScaledOutput",
        GfxPdu::MapSurfaceToScaledWindow(_) => "MapSurfaceToScaledWindow",
        _ => "an unknown PDU",
    }
}

/// The `gfx` fuzz target's way in: one ZGFX history and one translator
/// across a channel's messages, as [`Relay::process`] and [`drain`] run them. It adds no
/// behaviour: it only calls the code a session runs, and no session reaches it. `crates/salsa-fuzz`
/// is its one caller.
#[doc(hidden)]
pub mod fuzzing {
    use super::{Broken, GfxProfile, Out, Translator, decode_message, zgfx};
    use salsa_proto::display::DisplayMessage;

    /// A graphics channel's receiving end, under the Video profile: it takes a host's confirm
    /// with or without `AVC_DISABLED`, and so every recorded stream, and its
    /// AVC payloads reach the translator's checks.
    pub struct Channel {
        zgfx: zgfx::Decompressor,
        scratch: Vec<u8>,
        translator: Translator,
    }

    impl Default for Channel {
        fn default() -> Self {
            Self {
                zgfx: zgfx::Decompressor::new(),
                scratch: Vec::new(),
                translator: Translator::with_profile(GfxProfile::Video),
            }
        }
    }

    impl Channel {
        /// One message of the channel, as the server sent it: decoded, then each of its PDUs
        /// translated. The display messages of each PDU that translated whole are appended to
        /// `out`; the first fault ends the message, as it ends a session.
        pub fn message(
            &mut self,
            payload: &[u8],
            out: &mut Vec<DisplayMessage>,
        ) -> Result<(), Broken> {
            let pdus = decode_message(&mut self.zgfx, payload, &mut self.scratch)?;
            for pdu in pdus {
                let mut outs = Vec::new();
                self.translator.translate(pdu, &mut outs)?;
                out.extend(outs.into_iter().filter_map(|o| match o {
                    Out::Display(m) => Some(m),
                    Out::Opened { .. }
                    | Out::Confirmed { .. }
                    | Out::EpochAnswer { .. }
                    | Out::FramedOnly => None,
                }));
            }
            Ok(())
        }
    }

    /// ZGFX decompresses what its compressor made of them, byte for byte: text, noise, runs,
    /// and what repeats from far back; in pieces of every size, through one history.
    /// (`vendor/ironrdp-graphics` looks its tokens up by their bits: `SALSA.md`.)
    #[test]
    fn zgfx_decompresses_what_its_compressor_made() {
        let mut seed = 0x9e37_79b9u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as u8
        };
        let mut compressor = zgfx::Compressor::new();
        let mut decompressor = zgfx::Decompressor::new();
        let mut earlier: Vec<u8> = Vec::new();
        for round in 0..200usize {
            let len = 1 + (round * 37) % 3000;
            let data: Vec<u8> = match round % 4 {
                0 => (0..len).map(|_| next()).collect(),
                1 => (0..len).map(|i| b"the quick brown fox "[i % 20]).collect(),
                2 => (0..len).map(|i| (i / 97) as u8).collect(),
                _ => (earlier.iter().rev().take(len).copied().collect::<Vec<u8>>())
                    .into_iter()
                    .rev()
                    .collect(),
            };
            let wrapped = zgfx::wrap_compressed(&compressor.compress(&data).unwrap());
            let mut out = Vec::new();
            decompressor.decompress(&wrapped, &mut out).unwrap();
            assert_eq!(out, data, "round {round}, {len} bytes");
            earlier.extend_from_slice(&data);
        }
    }
}
