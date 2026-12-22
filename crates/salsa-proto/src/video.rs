//! Video-channel messages (`video/0`, channel 17): the gateway's H.264 stream of a
//! desktop session, which the browser decodes with WebCodecs, and stills (JPEGs, type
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
}

/// The largest `VideoConfig.width` and `height`, as a display surface's.
pub const MAX_VIDEO_SIDE: u16 = crate::display::MAX_SIDE;

/// Starts a stream: the decoder's codec, the surface's size, and the picture's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoConfig {
    /// Tag 1: the WebCodecs codec string, `avc1.` and six lowercase hex digits ([`valid_codec`]).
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
    /// Tag 2: an IDR, which begins with its SPS and PPS.
    pub key: bool,
    /// Tag 3: the same picture encoded again at a higher quality, with no new content.
    pub refine: bool,
    /// Tag 4: one H.264 access unit in Annex B form, non-empty.
    pub data: Vec<u8>,
    /// Tag 5, optional, at least 1: a droppable access unit on a frame stream of its own (README
    /// §3a): the frame it follows, which a client decodes it right after or not at all.
    pub after: Option<u64>,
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
}

impl VideoMessage {
    pub fn msg_type(&self) -> u64 {
        match self {
            Self::VideoConfig(_) => msg_type::VIDEO_CONFIG,
            Self::VideoFrame(_) => msg_type::VIDEO_FRAME,
            Self::Still(_) => msg_type::STILL,
        }
    }

    /// The message's name, as in the spec and the golden vectors.
    pub fn name(&self) -> &'static str {
        match self {
            Self::VideoConfig(_) => "VideoConfig",
            Self::VideoFrame(_) => "VideoFrame",
            Self::Still(_) => "Still",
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
                        _ => {}
                    }
                }
                Ok(Self::VideoFrame(VideoFrame {
                    frame: required(frame)?,
                    key: required(key)?,
                    refine: required(refine)?,
                    data: required(data)?,
                    after,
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
            _ => Err(DecodeError::UnknownMessageType),
        }
    }
}

/// A `VideoConfig.codec`: `avc1.` followed by exactly six lowercase hex digits (the SPS's
/// `profile_idc`, constraint flags and `level_idc`).
pub fn valid_codec(codec: &str) -> bool {
    codec.strip_prefix("avc1.").is_some_and(|hex| {
        hex.len() == 6 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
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
    fn config_rules() {
        assert!(VideoMessage::decode(&config("avc1.42c028", (8192, 1), (8192, 1))).is_ok());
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
    fn debug_hides_the_data() {
        let f = VideoMessage::VideoFrame(VideoFrame {
            frame: 1,
            key: true,
            refine: false,
            data: vec![0xAB; 3],
            after: None,
        });
        assert!(format!("{f:?}").contains("data_len: 3"));
    }
}
