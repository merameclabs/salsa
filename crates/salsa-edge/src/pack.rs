//! Packed display messages (README §6b, `Packed`): an
//! attachment that asked for `pack: zstd` gets each codec payload a target encoded without an
//! entropy coder of its own, or with one that repeats itself (RDP's uncompressed, Planar,
//! ClearCodec, Progressive and Alpha), as the next bytes of one zstd stream of its own, flushed at
//! each message.
//!
//! RDP's graphics channel came ZGFX-compressed, with a history of about 2.5 MB; the adapter
//! decompresses it to check every command, so without this the browser got about twice the bytes
//! the target sent (Windows Server 2025's Text fixtures: 2.1 times). The stream keeps what ZGFX
//! kept: ClearCodec's glyphs and bands, a strip of wallpaper drawn again, a cached tile's
//! neighbours. H.264, `zstd-raw` and Tight's `jpeg` payloads, and every message that isn't a `Codec`, go as they
//! are: the net worker reads `FrameEnd` and `Epoch` as they come.
//!
//! The stream lives as long as the attachment: the edge's for its `Opened`, `Joined` or
//! `Resumed`, the browser's from its `begin`. Both see every channel-16 message of the attachment
//! in order (WebSocket messages and the display stream keep their order), so they agree.
//!
//! **Many in one** ([`Packer::many`], for a client whose `Hello` said `packed_many`): the
//! payloads of a batch that stand one after another go into one `Packed`, each after its
//! length, and the stream's window is 2 MiB. xrdp draws a frame as 64 × 64 tiles, a PDU each: a
//! window dragged is 900 tiles a second that changed anything, and a `Packed` each was 20 bytes
//! of every 110 (the message's own, and a block of the stream with its headers); and a window
//! that comes back to where it was a second ago draws the tiles it drew there, which a
//! 256 KiB window, half a second of that stream, has forgotten. The same five seconds of a
//! drag: 799 kbit/s a message each and 256 KiB, 394 so.

use std::io::Write as _;

use salsa_proto::display::{
    CODEC_ALPHA, CODEC_CLEARCODEC, CODEC_PLANAR, CODEC_PROGRESSIVE, CODEC_UNCOMPRESSED,
    DisplayMessage, msg_type,
};
use salsa_proto::message;

/// zstd's level: its default, which packs a desktop's stream about as well as 6 does for half
/// the time (the fixtures: 334 against 330 KB of 709).
const LEVEL: i32 = 3;
/// The stream's window, 256 KiB: what the browser keeps of it, in its codecs' memory. The
/// fixtures pack within 0.3 % of a 4 MiB window's size, so a larger one buys nothing. (The
/// browser's decoder, `salsa-codecs`'s `unpack.rs`, moves its window once per window written,
/// not at each message as the JavaScript one before it did: a larger window would no longer cost
/// it time, only memory, up to the 1 MiB it accepts.)
pub(crate) const WINDOW_LOG: u32 = 18;
/// And the window of a stream whose `Packed`s carry many messages: 2 MiB, the most such a
/// client's decoder takes.
pub(crate) const MANY_WINDOW_LOG: u32 = 21;
/// The most bytes of payloads in one `Packed` of many, their lengths too: a quarter of the
/// 1 MiB a client unpacks one to. A payload that is more by itself goes by itself.
pub(crate) const MANY_BYTES: usize = 256 * 1024;

/// The fewest bytes the stream's first `Packed` carries: 18, a frame header's most. A page built
/// before the browser unpacked in its codecs' WebAssembly reads a frame's header only once it
/// holds that many (its JavaScript decoder's rule) and gives nothing before; today's reads the
/// header and the blocks of whatever a `Packed` holds.
pub(crate) const FIRST_DATA: usize = 18;

/// One attachment's zstd stream.
pub(crate) struct Packer {
    encoder: zstd::stream::write::Encoder<'static, Vec<u8>>,
    /// A `Packed` has been sent: the stream's frame has begun.
    started: bool,
    /// Its client unpacks a `Packed` of many messages (`Hello.packed_many`).
    many: bool,
}

fn encoder(many: bool) -> std::io::Result<zstd::stream::write::Encoder<'static, Vec<u8>>> {
    let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), LEVEL)?;
    encoder.window_log(if many { MANY_WINDOW_LOG } else { WINDOW_LOG })?;
    encoder.include_checksum(false)?;
    Ok(encoder)
}

impl Packer {
    pub(crate) fn new() -> std::io::Result<Self> {
        Ok(Self {
            encoder: encoder(false)?,
            started: false,
            many: false,
        })
    }

    /// A stream for a client that unpacks many messages from one `Packed`.
    pub(crate) fn many() -> std::io::Result<Self> {
        Ok(Self {
            encoder: encoder(true)?,
            started: false,
            many: true,
        })
    }

    /// Whether [`Self::pack_many`] is this stream's way.
    pub(crate) fn takes_many(&self) -> bool {
        self.many
    }

    /// Whether `payload` is one this packs ([`packs`]).
    pub(crate) fn packs(payload: &[u8]) -> bool {
        packs(payload)
    }

    /// The `Packed` that carries `payloads`, two or more display messages that [`Self::packs`]
    /// and are no more than [`MANY_BYTES`] together: each one's length, a u32 little-endian,
    /// and its bytes, as the next bytes of the stream. As [`Self::pack`], what is packed is in
    /// the stream for good.
    pub(crate) fn pack_many(&mut self, payloads: &[&[u8]]) -> std::io::Result<Vec<u8>> {
        for payload in payloads {
            self.encoder
                .write_all(&(payload.len() as u32).to_le_bytes())?;
            self.encoder.write_all(payload)?;
        }
        self.encoder.flush()?;
        let data = std::mem::take(self.encoder.get_mut());
        self.started = true;
        let count = Some(payloads.len() as u32);
        Ok(DisplayMessage::Packed { data, count }.encode())
    }

    /// The `Packed` message that carries `payload`, a display message, if it is one to pack;
    /// `None` leaves it as it is. A message packed is in the stream for good: the caller sends
    /// what this returns, and ends the connection on an error (zstd's own, which writing into
    /// memory has no reason to meet), after which the stream is no use.
    pub(crate) fn pack(&mut self, payload: &[u8]) -> std::io::Result<Option<Vec<u8>>> {
        if !packs(payload) {
            return Ok(None);
        }
        self.encoder.write_all(payload)?;
        self.encoder.flush()?;
        let data = std::mem::take(self.encoder.get_mut());
        if !self.started && data.len() < FIRST_DATA {
            // Too short to start the stream: sent as it is, and the stream starts again.
            self.encoder = encoder(self.many)?;
            return Ok(None);
        }
        self.started = true;
        Ok(Some(DisplayMessage::Packed { data, count: None }.encode()))
    }
}

/// Whether `payload` is a `Codec` or a `CodecPart` whose codec is one [`Packer`] packs. The fields
/// are read in place: the payload is up to 1 MiB.
fn packs(payload: &[u8]) -> bool {
    let Ok((ty, fields)) = message::read_message(payload) else {
        return false;
    };
    let codec_tag = match ty {
        msg_type::CODEC => 2,
        msg_type::CODEC_PART => 1,
        _ => return false,
    };
    for field in fields {
        let Ok((tag, raw)) = field else {
            return false;
        };
        if tag == codec_tag {
            return matches!(
                message::uint(raw),
                Ok(CODEC_UNCOMPRESSED
                    | CODEC_PLANAR
                    | CODEC_CLEARCODEC
                    | CODEC_PROGRESSIVE
                    | CODEC_ALPHA)
            );
        }
    }
    false
}

#[cfg(test)]
#[path = "pack_tests.rs"]
mod tests;
