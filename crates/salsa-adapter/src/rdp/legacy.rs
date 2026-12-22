//! Legacy RDP hosts (`design/display-and-media.md` §2.7): a host that draws without the graphics
//! pipeline, xrdp 0.9 or a Windows host whose policy turns GFX off, sends Bitmap Updates on the
//! fast path. Their bitmaps are relayed as SWP's `bitmap` codec (10), which `salsa frame` decodes:
//! the adapter decodes nothing (D1), and the session is served as V, since no browser draws one.
//!
//! - **What is advertised** is IronRDP's connector's: 32 bpp, no drawing orders, no bitmap
//!   caches, and the RemoteFX and NSCodec bitmap codecs (`connect::bitmap_codecs`) with Surface
//!   Commands and Frame Acknowledge. A host that draws at all sends Bitmap Updates (Interleaved RLE
//!   at most 24 bpp, RDP 6.0 planar at 32, or uncompressed bitmaps) or Set and Stream Surface Bits
//!   of either codec (RemoteFX and NSCodec), which are relayed as SWP's `remotefx` (11) and
//!   `nscodec` (12).
//! - **The session is legacy** from the first Bitmap Update that comes before the graphics
//!   pipeline opened; it opens there. A host that opens the pipeline after that ends the session,
//!   `target_protocol`: the two don't mix.
//! - **The fast path is split** before IronRDP's active stage sees it ([`Splitter`]): the drawing
//!   updates (bitmaps, surface commands, orders) come out, reassembled from their fragments, and
//!   the rest (the pointer, the palette) goes on to IronRDP in a fast-path PDU of its own. IronRDP
//!   would otherwise decode the bitmaps in the adapter.
//! - **The slow path's** Bitmap Updates (xrdp 0.9 sends every bitmap there) come out of the io
//!   channel's Update PDUs the same way ([`slow_path`]); its drawing orders end the session as the
//!   fast path's do, and its palette and synchronize updates go on to IronRDP.
//! - **The display stream** is a layout epoch ([`Legacy`]): `Epoch`, `Layout`, surface 1 of the
//!   desktop's size placed at its origin, and an SWP frame for each fast-path PDU that draws, its
//!   bitmaps clipped to the desktop. A bitmap equal to the last one at its rect is dropped (a bitmap
//!   keeps no state, and FreeRDP's shadow server repaints the whole screen each frame). A
//!   reactivation of another size (the host's resize) deletes the surface and makes it again at
//!   the new size, after a `Layout`.
//! - **Pacing:** the session stops reading the host while more than [`WINDOW`] of its frames wait
//!   for `salsa frame` and the recorder, as a GFX host stops at its unacknowledged frames, and TCP
//!   holds the host back. A host that brackets its surface bits with frame markers (it asks for
//!   Frame Acknowledge) gets each marker's frame acknowledged once the SWP frames up to it are
//!   done ([`Legacy::take_acks`]), as GFX's frames are.

use std::collections::{HashMap, VecDeque};

use ironrdp_core::{Decode as _, Encode as _, ReadCursor, WriteCursor};
use ironrdp_graphics::rfx::MessageDecoder;
use ironrdp_pdu::bitmap::Compression;
use ironrdp_pdu::fast_path::{
    FastPathHeader, FastPathUpdate, FastPathUpdatePdu, Fragmentation, UpdateCode,
};
use ironrdp_pdu::surface_commands::{FrameAction, SurfaceCommand};
use salsa_proto::display::{
    BitmapHeader, CODEC_BITMAP, CODEC_NSCODEC, CODEC_REMOTEFX, Codec, DisplayMessage, EpochReason,
    MAX_SIDE, MAX_SURFACE_PIXELS, NscodecHeader,
};
use sha2::{Digest, Sha256};

use super::connect::{CODEC_ID_NSCODEC, CODEC_ID_REMOTEFX};
use super::gfx::Broken;
use salsa_ipc::FailCode;

/// The one surface of a legacy session's layout epoch.
pub const SURFACE: u16 = 1;

/// The most frames a legacy host gets ahead of `salsa frame` and the recorder before the session
/// stops reading it: as many as Windows' GFX sends unacknowledged.
pub const WINDOW: u64 = 11;

/// The largest drawing update reassembled from its fragments: MultifragmentUpdate's 8 MiB, which
/// IronRDP's connector advertises.
pub const MAX_UPDATE: usize = 8 * 1024 * 1024;

fn protocol(detail: impl Into<String>) -> Broken {
    Broken {
        code: FailCode::TargetProtocol,
        detail: detail.into(),
    }
}

fn unsupported(detail: impl Into<String>) -> Broken {
    Broken {
        code: FailCode::TargetUnsupported,
        detail: detail.into(),
    }
}

/// One bitmap of a Bitmap Update, owned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bitmap {
    /// The destination's left, top, right and bottom, inclusive.
    pub dest: [u16; 4],
    pub width: u16,
    pub height: u16,
    pub bpp: u16,
    pub compressed: bool,
    /// The bitmap's data, without a compression header.
    pub data: Vec<u8>,
}

/// One Set or Stream Surface Bits, owned (RemoteFX and NSCodec).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceBits {
    /// The destination's left, top, right and bottom, right and bottom exclusive.
    pub dest: [u16; 4],
    /// The codec's id, as Salsa advertised it.
    pub codec: u8,
    /// The bitmap's size.
    pub width: u16,
    pub height: u16,
    pub data: Vec<u8>,
}

/// What a drawing update held, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Drawn {
    Bitmap(Bitmap),
    Surface(SurfaceBits),
    /// A frame marker's end: the host's frame, acknowledged once it is drawn.
    FrameEnd(u32),
}

/// What one fast-path PDU held.
#[derive(Debug, Default)]
pub struct Split {
    /// Its drawing updates' bitmaps, surface bits and frame ends, in order, from every update
    /// completed in it.
    pub drawn: Vec<Drawn>,
    /// It held a drawing update (or a fragment of one).
    pub drawing: bool,
    /// What goes on to IronRDP's active stage: `None` for the PDU as it came (it held no drawing
    /// update), an empty frame for nothing.
    pub rest: Option<Vec<u8>>,
}

/// Takes the drawing updates out of the fast path, reassembled from their fragments.
#[derive(Debug, Default)]
pub struct Splitter {
    /// A drawing update's fragments so far, and its code.
    pending: Option<(UpdateCode, Vec<u8>)>,
}

/// Whether an update draws: what IronRDP's active stage must not see.
fn draws(code: UpdateCode) -> bool {
    matches!(
        code,
        UpdateCode::Bitmap | UpdateCode::SurfaceCommands | UpdateCode::Orders
    )
}

impl Splitter {
    /// Splits one fast-path PDU, as the server sent it.
    pub fn split(&mut self, frame: &[u8]) -> Result<Split, Broken> {
        let bad =
            |e: ironrdp_core::DecodeError| protocol(format!("the RDP server's fast path: {e}"));
        let mut cursor = ReadCursor::new(frame);
        let header = FastPathHeader::decode(&mut cursor).map_err(bad)?;
        let mut split = Split::default();
        let mut kept: Vec<&[u8]> = Vec::new();
        while !cursor.is_empty() {
            let start = cursor.pos();
            let pdu = FastPathUpdatePdu::decode(&mut cursor).map_err(bad)?;
            if !draws(pdu.update_code) {
                kept.push(&frame[start..cursor.pos()]);
                continue;
            }
            split.drawing = true;
            if pdu.compression_flags.is_some_and(|f| !f.is_empty()) {
                return Err(protocol(
                    "a compressed fast-path update, though the client asked for no compression",
                ));
            }
            if let Some(data) = self.reassemble(pdu.update_code, pdu.fragmentation, pdu.data)? {
                Self::complete(pdu.update_code, &data, &mut split.drawn)?;
            }
        }
        if split.drawing {
            let body: usize = kept.iter().map(|k| k.len()).sum();
            split.rest = Some(if body == 0 {
                Vec::new()
            } else {
                let header = FastPathHeader::new(header.flags, body);
                let mut out = vec![0; header.size() + body];
                let mut w = WriteCursor::new(&mut out);
                header
                    .encode(&mut w)
                    .map_err(|e| protocol(format!("the fast path's rest: {e}")))?;
                for k in kept {
                    w.write_slice(k);
                }
                out
            });
        }
        Ok(split)
    }

    /// Adds a fragment: the whole update once its last fragment came.
    fn reassemble(
        &mut self,
        code: UpdateCode,
        fragmentation: Fragmentation,
        data: &[u8],
    ) -> Result<Option<Vec<u8>>, Broken> {
        match fragmentation {
            Fragmentation::Single => {
                if self.pending.is_some() {
                    return Err(protocol("a fast-path update inside another's fragments"));
                }
                Ok(Some(data.to_vec()))
            }
            Fragmentation::First => {
                if self.pending.is_some() {
                    return Err(protocol("a fast-path update inside another's fragments"));
                }
                self.pending = Some((code, data.to_vec()));
                Ok(None)
            }
            Fragmentation::Next | Fragmentation::Last => {
                let Some((first, mut so_far)) = self.pending.take() else {
                    return Err(protocol("a fast-path fragment with no first"));
                };
                if first != code {
                    return Err(protocol("a fast-path fragment of another update"));
                }
                if so_far.len() + data.len() > MAX_UPDATE {
                    return Err(protocol(format!(
                        "a fast-path update over {MAX_UPDATE} bytes"
                    )));
                }
                so_far.extend_from_slice(data);
                if fragmentation == Fragmentation::Last {
                    return Ok(Some(so_far));
                }
                self.pending = Some((first, so_far));
                Ok(None)
            }
        }
    }

    /// A whole drawing update: what it draws, or why the session can't take it.
    fn complete(code: UpdateCode, data: &[u8], drawn: &mut Vec<Drawn>) -> Result<(), Broken> {
        let update = FastPathUpdate::decode_with_code(data, code)
            .map_err(|e| protocol(format!("the RDP server's drawing update: {e}")))?;
        match update {
            FastPathUpdate::Bitmap(b) => {
                for r in b.rectangles {
                    let rect = &r.rectangle;
                    drawn.push(Drawn::Bitmap(Bitmap {
                        dest: [rect.left, rect.top, rect.right, rect.bottom],
                        width: r.width,
                        height: r.height,
                        bpp: r.bits_per_pixel,
                        compressed: r
                            .compression_flags
                            .contains(Compression::BITMAP_COMPRESSION),
                        data: r.bitmap_data.to_vec(),
                    }));
                }
                Ok(())
            }
            FastPathUpdate::SurfaceCommands(commands) => {
                for c in commands {
                    match c {
                        SurfaceCommand::FrameMarker(m) => {
                            if let (FrameAction::End, Some(id)) = (m.frame_action, m.frame_id) {
                                drawn.push(Drawn::FrameEnd(id));
                            }
                        }
                        SurfaceCommand::SetSurfaceBits(bits)
                        | SurfaceCommand::StreamSurfaceBits(bits) => {
                            let d = &bits.destination;
                            let b = &bits.extended_bitmap_data;
                            drawn.push(Drawn::Surface(SurfaceBits {
                                dest: [d.left, d.top, d.right, d.bottom],
                                codec: b.codec_id,
                                width: b.width,
                                height: b.height,
                                data: b.data.to_vec(),
                            }));
                        }
                    }
                }
                Ok(())
            }
            _ => Err(unsupported(
                "the RDP server sent drawing orders, which Salsa doesn't advertise",
            )),
        }
    }
}

/// The Bitmap Update a slow-path PDU on the io channel holds (xrdp hosts): its bitmaps, in
/// order, as [`Drawn::Bitmap`]s; `None` for any other PDU, which goes on to IronRDP. Drawing orders, which Salsa doesn't
/// advertise, end the session, as on the fast path; a compressed Update, which it didn't ask for,
/// too.
pub fn slow_path(frame: &[u8], io_channel: u16) -> Result<Option<Vec<Drawn>>, Broken> {
    use ironrdp_pdu::rdp::headers::{
        ShareControlHeader, ShareControlPdu, ShareDataHeader, ShareDataPdu, ShareDataPduType,
    };
    let Ok(ctx) = ironrdp_pdu::mcs::decode_send_data_indication(frame) else {
        return Ok(None);
    };
    if ctx.channel_id != io_channel {
        return Ok(None);
    }
    let Ok(header) = ironrdp_core::decode::<ShareControlHeader>(ctx.user_data) else {
        return Ok(None);
    };
    let data = match header.share_control_pdu {
        ShareControlPdu::Data(ShareDataHeader {
            share_data_pdu: ShareDataPdu::Update(data),
            ..
        }) => data,
        ShareControlPdu::Data(ShareDataHeader {
            share_data_pdu:
                ShareDataPdu::Compressed {
                    pdu_type: ShareDataPduType::Update,
                    ..
                },
            ..
        }) => {
            return Err(protocol(
                "a compressed slow-path update, though the client asked for no compression",
            ));
        }
        _ => return Ok(None),
    };
    // TS_UPDATE_BITMAP_DATA and the rest start with their updateType.
    match data.get(..2).map(|t| u16::from_le_bytes([t[0], t[1]])) {
        Some(UPDATETYPE_BITMAP) => {
            let mut drawn = Vec::new();
            Splitter::complete(UpdateCode::Bitmap, &data, &mut drawn)?;
            Ok(Some(drawn))
        }
        Some(UPDATETYPE_ORDERS) => Err(unsupported(
            "the RDP server sent drawing orders, which Salsa doesn't advertise",
        )),
        _ => Ok(None),
    }
}

/// A slow-path Update PDU's `updateType`s (MS-RDPBCGR 2.2.9.1.1.3.1).
const UPDATETYPE_ORDERS: u16 = 0;
const UPDATETYPE_BITMAP: u16 = 1;

/// A legacy session's counts, for the dev stats.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LegacyCounts {
    /// SWP frames forwarded.
    pub frames: u64,
    /// Bitmaps forwarded, by kind, and their payloads' bytes.
    pub interleaved: u64,
    pub planar: u64,
    pub uncompressed: u64,
    /// Surface bits forwarded, by codec (RemoteFX and NSCodec), in the same bytes.
    pub remotefx: u64,
    pub nscodec: u64,
    pub bytes: u64,
    /// Bitmaps clipped to the desktop, and those wholly outside it (dropped).
    pub clipped: u64,
    pub outside: u64,
    /// Times the session stopped reading the host for `salsa frame` and the recorder.
    pub held: u64,
    /// Bitmaps dropped as repaints of what their rect already shows.
    pub repeats: u64,
    /// The host's frames acknowledged (RemoteFX and NSCodec).
    pub acks: u64,
}

impl LegacyCounts {
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "frames": self.frames,
            "bitmaps": {
                "interleaved": self.interleaved,
                "planar": self.planar,
                "uncompressed": self.uncompressed,
            },
            "surface_bits": {
                "remotefx": self.remotefx,
                "nscodec": self.nscodec,
            },
            "acks": self.acks,
            "bytes": self.bytes,
            "clipped": self.clipped,
            "outside": self.outside,
            "held": self.held,
            "repeats": self.repeats,
        })
    }
}

/// A legacy session's display stream: one layout epoch, its one surface the desktop.
#[derive(Debug)]
pub struct Legacy {
    desktop: (u16, u16),
    /// Each rect's last bitmap forwarded, by its payload's SHA-256: a bitmap keeps no state, so an
    /// equal one there draws the same pixels again. A bitmap that overlaps a rect makes it forget.
    shown: HashMap<[u16; 4], [u8; 32]>,
    /// RemoteFX's stream, parsed as `salsa frame` will parse it: its context's entropy.
    remotefx: MessageDecoder,
    /// The host's frames to acknowledge, each with the SWP frame it waits for.
    acks: VecDeque<(u64, u32)>,
    pub counts: LegacyCounts,
}

/// The most frames [`Legacy`] keeps to acknowledge: past it, the oldest is dropped, unacknowledged
/// (a host acknowledged later counts every frame up to the one it hears).
pub const MAX_ACKS: usize = 1024;

/// The most rects [`Legacy`] remembers: past it, it forgets them all (a host's tiles are a few
/// hundred).
pub const MAX_SHOWN: usize = 4096;

impl Legacy {
    /// The session's start on a `width` × `height` desktop: the legacy state, and its first
    /// messages.
    pub fn start(width: u16, height: u16) -> Result<(Self, Vec<DisplayMessage>), Broken> {
        let legacy = Self {
            desktop: checked_desktop(width, height)?,
            shown: HashMap::new(),
            remotefx: MessageDecoder::new(),
            acks: VecDeque::new(),
            counts: LegacyCounts::default(),
        };
        let mut out = vec![DisplayMessage::Epoch {
            epoch: 1,
            reason: EpochReason::Start,
        }];
        out.extend(legacy.shape());
        Ok((legacy, out))
    }

    /// The output and the surface, at the desktop's size.
    fn shape(&self) -> [DisplayMessage; 3] {
        let (width, height) = self.desktop;
        [
            DisplayMessage::Layout { width, height },
            DisplayMessage::CreateSurface {
                surface: SURFACE,
                width,
                height,
            },
            DisplayMessage::MapSurfaceToOutput {
                surface: SURFACE,
                x: 0,
                y: 0,
            },
        ]
    }

    /// The desktop now.
    pub fn desktop(&self) -> (u16, u16) {
        self.desktop
    }

    /// A reactivation's desktop: nothing when its size didn't change, else the surface made
    /// again at the new size.
    pub fn resize(&mut self, width: u16, height: u16) -> Result<Vec<DisplayMessage>, Broken> {
        let desktop = checked_desktop(width, height)?;
        if desktop == self.desktop {
            return Ok(Vec::new());
        }
        self.desktop = desktop;
        self.shown.clear();
        let mut out = vec![DisplayMessage::DeleteSurface { surface: SURFACE }];
        out.extend(self.shape());
        Ok(out)
    }

    /// The SWP frame for one PDU's bitmaps and surface bits; nothing when none lies on the
    /// desktop. Each is checked as `salsa frame` will, but for whether its compressed data decodes.
    /// Its frame ends wait for that frame, or for the last one when it has none.
    pub fn draw(&mut self, drawn: Vec<Drawn>) -> Result<Vec<DisplayMessage>, Broken> {
        let mut codecs = Vec::new();
        let mut ends = Vec::new();
        for d in drawn {
            let codec = match d {
                Drawn::Bitmap(b) => self.codec(b)?,
                Drawn::Surface(bits) => self.surface_bits(bits)?,
                Drawn::FrameEnd(id) => {
                    ends.push(id);
                    None
                }
            };
            codecs.extend(codec.map(DisplayMessage::Codec));
        }
        let mut out = Vec::new();
        if !codecs.is_empty() {
            self.counts.frames += 1;
            let frame = self.counts.frames;
            out.reserve(codecs.len() + 2);
            out.push(DisplayMessage::FrameBegin { frame });
            out.extend(codecs);
            out.push(DisplayMessage::FrameEnd { frame });
        }
        for id in ends {
            if self.acks.len() >= MAX_ACKS {
                self.acks.pop_front();
            }
            self.acks.push_back((self.counts.frames, id));
        }
        Ok(out)
    }

    /// The host's frames to acknowledge now, in order: each once `frames_done` covers the SWP
    /// frame it waits for and the recorder isn't held.
    pub fn take_acks(&mut self, frames_done: u64, recorder_ok: bool) -> Vec<u32> {
        let mut ids = Vec::new();
        while recorder_ok && let Some(&(frame, id)) = self.acks.front() {
            if frame > frames_done {
                break;
            }
            self.acks.pop_front();
            ids.push(id);
        }
        self.counts.acks += ids.len() as u64;
        ids
    }

    /// One Set or Stream Surface Bits' `Codec`, clipped to the desktop; `None` when none of it is
    /// on the desktop. RemoteFX's message is parsed (not decoded) and NSCodec's stream's header
    /// read, as `salsa frame` will.
    fn surface_bits(&mut self, bits: SurfaceBits) -> Result<Option<Codec>, Broken> {
        let [left, top, right, bottom] = bits.dest;
        if right <= left || bottom <= top {
            return Err(protocol(format!(
                "surface bits whose destination ({left}, {top})-({right}, {bottom}) is empty"
            )));
        }
        let (dw, dh) = (right - left, bottom - top);
        let (codec, payload) = match bits.codec {
            CODEC_ID_REMOTEFX => {
                if let Err(e) = self.remotefx.parse(&bits.data) {
                    return Err(protocol(format!(
                        "a RemoteFX message that doesn't parse: {e}"
                    )));
                }
                self.counts.remotefx += 1;
                (CODEC_REMOTEFX, bits.data)
            }
            CODEC_ID_NSCODEC => {
                let header = NscodecHeader {
                    width: bits.width,
                    height: bits.height,
                };
                let sides = NscodecHeader::parse(&header.payload(&[])).is_some();
                if !sides || bits.width < dw || bits.height < dh {
                    return Err(protocol(format!(
                        "a {}x{} NSCodec bitmap for a {dw}x{dh} destination",
                        bits.width, bits.height
                    )));
                }
                if !nscodec_fits(&bits.data) {
                    return Err(protocol(format!(
                        "a {}x{} NSCodec stream of {} bytes whose header doesn't fit it",
                        bits.width,
                        bits.height,
                        bits.data.len()
                    )));
                }
                self.counts.nscodec += 1;
                (CODEC_NSCODEC, header.payload(&bits.data))
            }
            other => {
                return Err(unsupported(format!(
                    "the RDP server sent surface bits of codec {other}, which Salsa doesn't \
                     advertise"
                )));
            }
        };
        let (w, h) = self.desktop;
        if left >= w || top >= h {
            self.counts.outside += 1;
            return Ok(None);
        }
        let (width, height) = (dw.min(w - left), dh.min(h - top));
        if (width, height) != (dw, dh) {
            self.counts.clipped += 1;
        }
        // What the rect showed is no longer what a bitmap there would repaint.
        let rect = [left, top, width, height];
        self.shown.retain(|r, _| !overlaps(*r, rect));
        self.counts.bytes += payload.len() as u64;
        Ok(Some(Codec {
            surface: SURFACE,
            codec,
            x: left,
            y: top,
            width,
            height,
            payload,
        }))
    }

    /// The last frame forwarded.
    pub fn frame(&self) -> u64 {
        self.counts.frames
    }

    /// One bitmap's `Codec`, clipped to the desktop; `None` when none of it is on the desktop.
    fn codec(&mut self, b: Bitmap) -> Result<Option<Codec>, Broken> {
        let [left, top, right, bottom] = b.dest;
        if right < left || bottom < top {
            return Err(protocol(format!(
                "a bitmap whose destination ({left}, {top})-({right}, {bottom}) is empty"
            )));
        }
        // The rect is drawn from the bitmap's top-left corner (as FreeRDP's client draws it).
        let (dw, dh) = (right - left + 1, bottom - top + 1);
        if b.width < dw || b.height < dh {
            return Err(protocol(format!(
                "a {}x{} bitmap for a {dw}x{dh} destination",
                b.width, b.height
            )));
        }
        let bpp = match b.bpp {
            15 | 16 | 24 | 32 => b.bpp as u8,
            other => {
                return Err(unsupported(format!(
                    "a bitmap of {other} bpp, which Salsa doesn't draw (it asks for 32)"
                )));
            }
        };
        let header = BitmapHeader {
            width: b.width,
            height: b.height,
            bpp,
            compressed: b.compressed,
        };
        if BitmapHeader::parse(&header.payload(&[])).is_none() {
            return Err(protocol(format!("a {}x{} bitmap", b.width, b.height)));
        }
        if !b.compressed && b.data.len() != header.uncompressed_len() {
            return Err(protocol(format!(
                "an uncompressed {}x{} bitmap at {bpp} bpp of {} bytes",
                b.width,
                b.height,
                b.data.len()
            )));
        }
        if b.compressed && bpp == 32 && !super::gfx::planar_fits(&b.data, b.width, b.height) {
            return Err(protocol(format!(
                "a {}x{} RDP 6.0 bitmap stream that doesn't fill it",
                b.width, b.height
            )));
        }
        let (w, h) = self.desktop;
        if left >= w || top >= h {
            self.counts.outside += 1;
            return Ok(None);
        }
        let (width, height) = (dw.min(w - left), dh.min(h - top));
        if (width, height) != (dw, dh) {
            self.counts.clipped += 1;
        }
        let payload = header.payload(&b.data);
        // A repaint of what the rect shows draws nothing.
        let rect = [left, top, width, height];
        let digest: [u8; 32] = Sha256::digest(&payload).into();
        if self.shown.get(&rect) == Some(&digest) {
            self.counts.repeats += 1;
            return Ok(None);
        }
        self.shown.retain(|r, _| !overlaps(*r, rect));
        if self.shown.len() >= MAX_SHOWN {
            self.shown.clear();
        }
        self.shown.insert(rect, digest);
        let kind = match (b.compressed, bpp) {
            (false, _) => &mut self.counts.uncompressed,
            (true, 32) => &mut self.counts.planar,
            (true, _) => &mut self.counts.interleaved,
        };
        *kind += 1;
        self.counts.bytes += payload.len() as u64;
        Ok(Some(Codec {
            surface: SURFACE,
            codec: CODEC_BITMAP,
            x: left,
            y: top,
            width,
            height,
            payload,
        }))
    }
}

/// Whether an NSCodec stream's header (MS-RDPNSC 2.2.1) is one, and its planes fit the stream:
/// a colour loss level of 1–7, a chroma subsampling level of 0 or 1.
fn nscodec_fits(stream: &[u8]) -> bool {
    let Some((head, planes)) = stream.split_first_chunk::<20>() else {
        return false;
    };
    let total: u64 = head[..16]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u64::from(u32::from_le_bytes(*c)))
        .sum();
    (1..=7).contains(&head[16]) && head[17] <= 1 && total <= planes.len() as u64
}

/// Whether two rects (x, y, width, height) share a pixel.
fn overlaps(a: [u16; 4], b: [u16; 4]) -> bool {
    let end = |p: u16, len: u16| u32::from(p) + u32::from(len);
    u32::from(a[0]) < end(b[0], b[2])
        && u32::from(b[0]) < end(a[0], a[2])
        && u32::from(a[1]) < end(b[1], b[3])
        && u32::from(b[1]) < end(a[1], a[3])
}

/// A desktop SWP can carry: each side 1–8192, within an epoch's pixels.
fn checked_desktop(width: u16, height: u16) -> Result<(u16, u16), Broken> {
    let sides = (1..=MAX_SIDE).contains(&width) && (1..=MAX_SIDE).contains(&height);
    if sides && u64::from(width) * u64::from(height) <= MAX_SURFACE_PIXELS {
        Ok((width, height))
    } else {
        Err(protocol(format!("a {width}x{height} desktop")))
    }
}

#[cfg(test)]
#[path = "legacy_tests.rs"]
pub(super) mod tests;
