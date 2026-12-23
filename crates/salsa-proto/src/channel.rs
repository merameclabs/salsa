//! Channel ids, and the message registry each channel uses.

use crate::DecodeError;
use crate::audio::AudioMessage;
use crate::clipboard::ClipboardMessage;
use crate::control::ControlMessage;
use crate::cursor::CursorMessage;
use crate::display::DisplayMessage;
use crate::feedback::FeedbackMessage;
use crate::input::InputMessage;
use crate::terminal::TerminalMessage;
use crate::video::VideoMessage;

/// Handshake, capabilities, layout, stats and resume. Reliable, both ways.
pub const CONTROL: u64 = 0;
pub const INPUT: u64 = 1;
pub const FEEDBACK: u64 = 2;
pub const TERMINAL: u64 = 3;
pub const CURSOR: u64 = 4;
pub const STILLS: u64 = 5;
pub const CLIPBOARD: u64 = 6;
pub const AUDIO: u64 = 7;
/// Ids 8–15 are reserved. Ids from 16 up are dynamic channels (display/{output}, video/{rung},
/// file/{id}), opened by control messages.
pub const FIRST_DYNAMIC: u64 = 16;
/// `display/0`: the display channel of output 0, a desktop session's main channel.
pub const DISPLAY: u64 = 16;
/// `video/0`: the gateway's video stream of a desktop session. Server → client only.
pub const VIDEO: u64 = 17;

/// The name of a fixed channel, `"reserved"` for 8–15, or `"dynamic"` from 16 up.
pub fn name(channel: u64) -> &'static str {
    match channel {
        CONTROL => "control",
        INPUT => "input",
        FEEDBACK => "feedback",
        TERMINAL => "terminal",
        CURSOR => "cursor",
        STILLS => "stills",
        CLIPBOARD => "clipboard",
        AUDIO => "audio",
        8..=15 => "reserved",
        _ => "dynamic",
    }
}

/// A decoded message, tagged with the registry that decoded it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Control(ControlMessage),
    Input(InputMessage),
    Feedback(FeedbackMessage),
    Terminal(TerminalMessage),
    Cursor(CursorMessage),
    Clipboard(ClipboardMessage),
    Display(DisplayMessage),
    Video(VideoMessage),
    Audio(AudioMessage),
}

/// Decodes a whole message received on `channel` with that channel's registry. A channel that
/// has no messages yet reports every message as `unknown_message_type`.
pub fn decode_message(channel: u64, payload: &[u8]) -> Result<Message, DecodeError> {
    match channel {
        CONTROL => ControlMessage::decode(payload).map(Message::Control),
        INPUT => InputMessage::decode(payload).map(Message::Input),
        FEEDBACK => FeedbackMessage::decode(payload).map(Message::Feedback),
        TERMINAL => TerminalMessage::decode(payload).map(Message::Terminal),
        CURSOR => CursorMessage::decode(payload).map(Message::Cursor),
        CLIPBOARD => ClipboardMessage::decode(payload).map(Message::Clipboard),
        DISPLAY => DisplayMessage::decode(payload).map(Message::Display),
        VIDEO => VideoMessage::decode(payload).map(Message::Video),
        AUDIO => AudioMessage::decode(payload).map(Message::Audio),
        _ => {
            crate::message::read_message(payload)?;
            Err(DecodeError::UnknownMessageType)
        }
    }
}

impl Message {
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::Control(m) => m.encode(),
            Self::Input(m) => m.encode(),
            Self::Feedback(m) => m.encode(),
            Self::Terminal(m) => m.encode(),
            Self::Cursor(m) => m.encode(),
            Self::Clipboard(m) => m.encode(),
            Self::Display(m) => m.encode(),
            Self::Video(m) => m.encode(),
            Self::Audio(m) => m.encode(),
        }
    }
}
