//! Feedback-channel messages (channel 2): what the client tells the server about
//! its own rendering. Client → server only.

use crate::DecodeError;
use crate::message::{self, MessageWriter, put, read_message, required};

/// Feedback message type numbers.
pub mod msg_type {
    pub const PRESENTED: u64 = 1;
    pub const RECEIVED: u64 = 2;
    pub const VISIBILITY: u64 = 3;
    pub const LOST: u64 = 4;
    pub const AUDIO_DELAY: u64 = 5;
    pub const VIDEO_RECEIVED: u64 = 6;
    pub const FOLLOW_ALONG: u64 = 7;
    pub const VIDEO_LATE: u64 = 8;
}

/// `Received.held_ms`'s largest value: the most a client holds a `Received` back.
pub const MAX_RECEIVED_HELD_MS: u16 = 250;

/// `AudioDelay.ms`'s largest value.
pub const MAX_AUDIO_DELAY_MS: u16 = 2000;

/// `VideoLate.ms`'s largest value: a client says no more, however late it is.
pub const MAX_VIDEO_LATE_MS: u16 = 10_000;

/// A page's visibility (`Visibility.state`): `visible`, `hidden` by the document's
/// visibility, or `away`, hidden for its whole grace (60 s).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Visible,
    Hidden,
    Away,
}

impl Visibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Visible => "visible",
            Self::Hidden => "hidden",
            Self::Away => "away",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "visible" => Some(Self::Visible),
            "hidden" => Some(Self::Hidden),
            "away" => Some(Self::Away),
            _ => None,
        }
    }
}

/// A feedback message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedbackMessage {
    /// The client has presented the frame that display `FrameEnd.frame` names. Tag 1, `frame`, a
    /// uint of at least 1, required. Only a passthrough attachment's `Presented` counts; the server
    /// checks that it grows and never names a frame it hasn't sent that attachment.
    Presented { frame: u64 },
    /// Every message of the display frame that `FrameEnd.frame` names has arrived. Tag
    /// 1, `frame`, a uint of at least 1, required. Sent as the `FrameEnd` arrives, or held back
    /// to go with that frame's `Presented` in one message; checked as `Presented` is. Tag 2,
    /// `held_ms`, optional, 1–[`MAX_RECEIVED_HELD_MS`]: how long the client held it after the
    /// `FrameEnd` arrived, which the server takes off the time it came.
    Received { frame: u64, held_ms: Option<u16> },
    /// The page's visibility. Tag 1, `state`, required: `visible`, `hidden` or `away`.
    Visibility { state: Visibility },
    /// The page lost its picture (a reclaimed video decoder, or a lost WebGL context).
    /// No fields.
    Lost,
    /// How long a sample that reaches the page now waits before the speaker, in ms.
    /// Tag 1, `ms`, required, 0–[`MAX_AUDIO_DELAY_MS`]. The edge passes the controller's on to the
    /// adapter, whose Wave Confirms add it.
    AudioDelay { ms: u16 },
    /// The V access unit that `VideoFrame.frame` names has arrived, at `at_us`. Tag 1,
    /// `frame`, a uint of at least 1, required. Tag 2, `at_us`, a uint, required: when it arrived
    /// whole, in µs on a clock of the client's own that never goes back (`performance.now()`'s),
    /// which only its differences mean. Sent as each `VideoFrame` arrives, by a V attachment; the
    /// server's rate control reads the native rung's slot's, and ignores the rest.
    VideoReceived { frame: u64, at_us: u64 },
    /// Follow along: whether this watcher wants the agent slowed to a pace
    /// a person can follow. Tag 1, `on`, a bool, required. A watcher of an agent's desktop sends
    /// it at each change, and again after each `Resumed` while it is on; any other slot's is
    /// ignored.
    FollowAlong { on: bool },
    /// The client showed the V access unit that `VideoFrame.frame` names `ms` after it
    /// arrived, and has been that late with every one for a while: its decoder, or its page,
    /// doesn't keep up with the stream. Tag 1, `frame`, a uint of at least 1, required. Tag 2,
    /// `ms`, required, 1–[`MAX_VIDEO_LATE_MS`]. A V attachment sends it while it is behind,
    /// and none while its pictures are shown as they come; the server makes the native rung's
    /// slot fewer pictures a second for it, and ignores anyone else's.
    VideoLate { frame: u64, ms: u16 },
}

impl FeedbackMessage {
    pub fn msg_type(&self) -> u64 {
        match self {
            Self::Presented { .. } => msg_type::PRESENTED,
            Self::Received { .. } => msg_type::RECEIVED,
            Self::Visibility { .. } => msg_type::VISIBILITY,
            Self::Lost => msg_type::LOST,
            Self::AudioDelay { .. } => msg_type::AUDIO_DELAY,
            Self::VideoReceived { .. } => msg_type::VIDEO_RECEIVED,
            Self::FollowAlong { .. } => msg_type::FOLLOW_ALONG,
            Self::VideoLate { .. } => msg_type::VIDEO_LATE,
        }
    }

    /// The message's name, as in the spec and the golden vectors.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Presented { .. } => "Presented",
            Self::Received { .. } => "Received",
            Self::Visibility { .. } => "Visibility",
            Self::Lost => "Lost",
            Self::AudioDelay { .. } => "AudioDelay",
            Self::VideoReceived { .. } => "VideoReceived",
            Self::FollowAlong { .. } => "FollowAlong",
            Self::VideoLate { .. } => "VideoLate",
        }
    }

    /// The canonical payload.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = MessageWriter::new(self.msg_type());
        match self {
            Self::Presented { frame } => {
                w.uint(1, *frame);
            }
            Self::Received { frame, held_ms } => {
                w.uint(1, *frame);
                if let Some(ms) = held_ms {
                    w.uint(2, (*ms).into());
                }
            }
            Self::Visibility { state } => {
                w.string(1, state.as_str());
            }
            Self::Lost => {}
            Self::AudioDelay { ms } => {
                w.uint(1, (*ms).into());
            }
            Self::VideoReceived { frame, at_us } => {
                w.uint(1, *frame);
                w.uint(2, *at_us);
            }
            Self::FollowAlong { on } => {
                w.bool(1, *on);
            }
            Self::VideoLate { frame, ms } => {
                w.uint(1, *frame);
                w.uint(2, (*ms).into());
            }
        }
        w.finish()
    }

    pub fn decode(payload: &[u8]) -> Result<Self, DecodeError> {
        let (ty, fields) = read_message(payload)?;
        match ty {
            msg_type::PRESENTED | msg_type::RECEIVED => {
                let (mut frame, mut held_ms) = (None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut frame, raw, message::positive)?,
                        // Presented has no tag 2: it is ignored there, as any unknown tag.
                        2 if ty == msg_type::RECEIVED => put(&mut held_ms, raw, |raw| {
                            const MAX_HELD: u64 = MAX_RECEIVED_HELD_MS as u64;
                            match message::uint(raw)? {
                                ms @ 1..=MAX_HELD => Ok(ms as u16),
                                _ => Err(DecodeError::InvalidValue),
                            }
                        })?,
                        _ => {}
                    }
                }
                let frame = required(frame)?;
                Ok(if ty == msg_type::PRESENTED {
                    Self::Presented { frame }
                } else {
                    Self::Received { frame, held_ms }
                })
            }
            msg_type::VISIBILITY => {
                let mut state = None;
                for field in fields {
                    let (tag, raw) = field?;
                    if tag == 1 {
                        put(&mut state, raw, visibility_value)?;
                    }
                }
                Ok(Self::Visibility {
                    state: required(state)?,
                })
            }
            msg_type::LOST => {
                for field in fields {
                    field?;
                }
                Ok(Self::Lost)
            }
            msg_type::AUDIO_DELAY => {
                let mut ms = None;
                for field in fields {
                    let (tag, raw) = field?;
                    if tag == 1 {
                        put(&mut ms, raw, |raw| match message::uint(raw)? {
                            n if n <= u64::from(MAX_AUDIO_DELAY_MS) => Ok(n as u16),
                            _ => Err(DecodeError::InvalidValue),
                        })?;
                    }
                }
                Ok(Self::AudioDelay { ms: required(ms)? })
            }
            msg_type::VIDEO_RECEIVED => {
                let (mut frame, mut at_us) = (None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut frame, raw, message::positive)?,
                        2 => put(&mut at_us, raw, message::uint)?,
                        _ => {}
                    }
                }
                Ok(Self::VideoReceived {
                    frame: required(frame)?,
                    at_us: required(at_us)?,
                })
            }
            msg_type::FOLLOW_ALONG => {
                let mut on = None;
                for field in fields {
                    let (tag, raw) = field?;
                    if tag == 1 {
                        put(&mut on, raw, message::bool)?;
                    }
                }
                Ok(Self::FollowAlong { on: required(on)? })
            }
            msg_type::VIDEO_LATE => {
                let (mut frame, mut ms) = (None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut frame, raw, message::positive)?,
                        2 => put(&mut ms, raw, |raw| {
                            const MAX_LATE: u64 = MAX_VIDEO_LATE_MS as u64;
                            match message::uint(raw)? {
                                ms @ 1..=MAX_LATE => Ok(ms as u16),
                                _ => Err(DecodeError::InvalidValue),
                            }
                        })?,
                        _ => {}
                    }
                }
                Ok(Self::VideoLate {
                    frame: required(frame)?,
                    ms: required(ms)?,
                })
            }
            _ => Err(DecodeError::UnknownMessageType),
        }
    }
}

fn visibility_value(raw: &[u8]) -> Result<Visibility, DecodeError> {
    Visibility::parse(&message::string(raw)?).ok_or(DecodeError::InvalidValue)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presented_rules() {
        let m = FeedbackMessage::Presented { frame: 42 };
        assert_eq!(FeedbackMessage::decode(&m.encode()), Ok(m));
        let zero = MessageWriter::new(1).uint(1, 0).finish();
        assert_eq!(
            FeedbackMessage::decode(&zero),
            Err(DecodeError::InvalidValue)
        );
        let missing = MessageWriter::new(1).finish();
        assert_eq!(
            FeedbackMessage::decode(&missing),
            Err(DecodeError::MissingField)
        );
        let unknown = MessageWriter::new(63).finish();
        assert_eq!(
            FeedbackMessage::decode(&unknown),
            Err(DecodeError::UnknownMessageType)
        );
    }

    #[test]
    fn video_late_rules() {
        let m = FeedbackMessage::VideoLate { frame: 300, ms: 85 };
        assert_eq!(m.encode(), [8, 1, 2, 0x41, 0x2c, 2, 2, 0x40, 0x55]);
        assert_eq!(FeedbackMessage::decode(&m.encode()), Ok(m));
        let most = FeedbackMessage::VideoLate {
            frame: 1,
            ms: MAX_VIDEO_LATE_MS,
        };
        assert_eq!(FeedbackMessage::decode(&most.encode()), Ok(most));
        for (frame, ms) in [(0, 85), (300, 0), (300, u64::from(MAX_VIDEO_LATE_MS) + 1)] {
            let bad = MessageWriter::new(8).uint(1, frame).uint(2, ms).finish();
            assert_eq!(
                FeedbackMessage::decode(&bad),
                Err(DecodeError::InvalidValue),
                "frame {frame}, {ms} ms"
            );
        }
        let missing = MessageWriter::new(8).uint(1, 300).finish();
        assert_eq!(
            FeedbackMessage::decode(&missing),
            Err(DecodeError::MissingField)
        );
    }
}
