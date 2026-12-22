//! Audio-channel messages (channel 7): a desktop session's sound, server → client only.
//! `OpusFrame` is what the gateway encodes; `AacFrame` is AAC-LC a Windows host sent, passed
//! through to a viewer that asked for `audio: aac`.

use crate::DecodeError;
use crate::message::{self, MessageWriter, put, read_message, required};

/// Audio message type numbers.
pub mod msg_type {
    pub const OPUS_FRAME: u64 = 1;
    pub const AAC_FRAME: u64 = 2;
}

/// The largest Opus packet (RFC 6716 §3.4, R5): `OpusFrame.opus` and `.red` are 1 to this many
/// bytes.
pub const MAX_OPUS_PACKET: usize = 1275;

/// The largest AAC access unit: 6,144 bits a channel (ISO/IEC 14496-3 4.5.3.2), two channels.
/// `AacFrame.aac` is 1 to this many bytes.
pub const MAX_AAC_FRAME: usize = 1536;

/// `AacFrame.config`'s length: an AudioSpecificConfig of 2 to this many bytes.
pub const MAX_AAC_CONFIG: usize = 16;

/// The largest channel-7 message a client reassembles.
pub const MAX_AUDIO_MESSAGE: usize = 4096;

/// One 20 ms Opus frame of the session's sound, 48 kHz and two channels.
#[derive(Clone, PartialEq, Eq)]
pub struct OpusFrame {
    /// Tag 1, required, at least 1: the session's frames are numbered from 1, one more for each
    /// 20 ms frame the gateway encodes, so a missing number is a lost frame.
    pub seq: u64,
    /// Tag 2, required: one Opus packet, 1–[`MAX_OPUS_PACKET`] bytes.
    pub opus: Vec<u8>,
    /// Tag 3, optional: the packet of frame `seq − 1` (RED at distance 1), on datagrams only.
    pub red: Option<Vec<u8>>,
}

impl std::fmt::Debug for OpusFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpusFrame")
            .field("seq", &self.seq)
            .field("opus", &self.opus.len())
            .field("red", &self.red.as_ref().map(Vec::len))
            .finish()
    }
}

/// One AAC-LC access unit of the session's sound, as the host sent it: what WebCodecs decodes as
/// `{codec: 'mp4a.40.2', description: config}` at the config's rate and channels.
#[derive(Clone, PartialEq, Eq)]
pub struct AacFrame {
    /// Tag 1, required, at least 1: numbered as `OpusFrame.seq`, on the same count.
    pub seq: u64,
    /// Tag 2, required: one raw access unit (no ADTS header), 1–[`MAX_AAC_FRAME`] bytes.
    pub aac: Vec<u8>,
    /// Tag 3, required: the stream's AudioSpecificConfig (ISO/IEC 14496-3 1.6.2.1), 2 to
    /// [`MAX_AAC_CONFIG`] bytes, in every frame: a viewer that joins, or a recording that seeks,
    /// decodes from any frame.
    pub config: Vec<u8>,
}

impl std::fmt::Debug for AacFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AacFrame")
            .field("seq", &self.seq)
            .field("aac", &self.aac.len())
            .field("config", &self.config)
            .finish()
    }
}

/// An audio message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioMessage {
    /// Server → client.
    OpusFrame(OpusFrame),
    /// Server → client, to a viewer that asked for `audio: aac`.
    AacFrame(AacFrame),
}

impl AudioMessage {
    pub fn msg_type(&self) -> u64 {
        match self {
            Self::OpusFrame(_) => msg_type::OPUS_FRAME,
            Self::AacFrame(_) => msg_type::AAC_FRAME,
        }
    }

    /// The message's name, as in the spec and the golden vectors.
    pub fn name(&self) -> &'static str {
        match self {
            Self::OpusFrame(_) => "OpusFrame",
            Self::AacFrame(_) => "AacFrame",
        }
    }

    /// The canonical payload.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = MessageWriter::new(self.msg_type());
        match self {
            Self::OpusFrame(f) => {
                w.uint(1, f.seq).bytes(2, &f.opus);
                if let Some(red) = &f.red {
                    w.bytes(3, red);
                }
            }
            Self::AacFrame(f) => {
                w.uint(1, f.seq).bytes(2, &f.aac).bytes(3, &f.config);
            }
        }
        w.finish()
    }

    pub fn decode(payload: &[u8]) -> Result<Self, DecodeError> {
        let (ty, fields) = read_message(payload)?;
        match ty {
            msg_type::OPUS_FRAME => {
                let (mut seq, mut opus, mut red) = (None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut seq, raw, message::positive)?,
                        2 => put(&mut opus, raw, opus_packet)?,
                        3 => put(&mut red, raw, opus_packet)?,
                        _ => {}
                    }
                }
                Ok(Self::OpusFrame(OpusFrame {
                    seq: required(seq)?,
                    opus: required(opus)?,
                    red,
                }))
            }
            msg_type::AAC_FRAME => {
                let (mut seq, mut aac, mut config) = (None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut seq, raw, message::positive)?,
                        2 => put(&mut aac, raw, |r| sized(r, 1, MAX_AAC_FRAME))?,
                        3 => put(&mut config, raw, |r| sized(r, 2, MAX_AAC_CONFIG))?,
                        _ => {}
                    }
                }
                Ok(Self::AacFrame(AacFrame {
                    seq: required(seq)?,
                    aac: required(aac)?,
                    config: required(config)?,
                }))
            }
            _ => Err(DecodeError::UnknownMessageType),
        }
    }
}

/// An Opus packet: *bytes*, 1–[`MAX_OPUS_PACKET`].
fn opus_packet(raw: &[u8]) -> Result<Vec<u8>, DecodeError> {
    sized(raw, 1, MAX_OPUS_PACKET)
}

/// *bytes* of `min` to `max`.
fn sized(raw: &[u8], min: usize, max: usize) -> Result<Vec<u8>, DecodeError> {
    match message::bytes(raw)? {
        b if (min..=max).contains(&b.len()) => Ok(b),
        _ => Err(DecodeError::InvalidValue),
    }
}

/// The AudioSpecificConfig of AAC-LC at `rate` Hz with `channels` (1 or 2), as `AacFrame.config`
/// carries it: object type 2, the rate's index, the channel configuration, 1,024-sample frames.
/// `None` for a rate AAC has no index for, or another channel count.
pub fn aac_lc_config(rate: u32, channels: u16) -> Option<[u8; 2]> {
    const RATES: [u32; 12] = [
        96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
        8_000,
    ];
    let index = RATES.iter().position(|r| *r == rate)? as u16;
    if !matches!(channels, 1 | 2) {
        return None;
    }
    Some(((2 << 11) | (index << 7) | (channels << 3)).to_be_bytes())
}
