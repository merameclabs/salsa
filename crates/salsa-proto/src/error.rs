//! Decode errors. Their codes are part of the protocol: they appear in the golden vectors and in
//! `Error` messages.

/// Why a frame or a message failed to decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    /// The input ended inside a varint, a frame or a field.
    #[error("truncated")]
    Truncated,
    /// A frame set one of the reserved flag bits 1–7.
    #[error("reserved_flags")]
    ReservedFlags,
    /// A frame's `len` exceeds [`crate::frame::MAX_FRAME_PAYLOAD`].
    #[error("frame_too_large")]
    FrameTooLarge,
    /// A reassembled message exceeds its channel's limit.
    #[error("message_too_large")]
    MessageTooLarge,
    /// The receiver doesn't know this message type on this channel.
    #[error("unknown_message_type")]
    UnknownMessageType,
    /// A required field is absent.
    #[error("missing_field")]
    MissingField,
    /// A known field appears more than once.
    #[error("duplicate_field")]
    DuplicateField,
    /// A string field isn't UTF-8.
    #[error("invalid_utf8")]
    InvalidUtf8,
    /// A field's value is malformed or out of range.
    #[error("invalid_value")]
    InvalidValue,
}

impl DecodeError {
    /// Every error, in the order the spec lists them.
    pub const ALL: [DecodeError; 9] = [
        Self::Truncated,
        Self::ReservedFlags,
        Self::FrameTooLarge,
        Self::MessageTooLarge,
        Self::UnknownMessageType,
        Self::MissingField,
        Self::DuplicateField,
        Self::InvalidUtf8,
        Self::InvalidValue,
    ];

    /// The wire code, such as `"reserved_flags"`.
    pub fn code(self) -> &'static str {
        match self {
            Self::Truncated => "truncated",
            Self::ReservedFlags => "reserved_flags",
            Self::FrameTooLarge => "frame_too_large",
            Self::MessageTooLarge => "message_too_large",
            Self::UnknownMessageType => "unknown_message_type",
            Self::MissingField => "missing_field",
            Self::DuplicateField => "duplicate_field",
            Self::InvalidUtf8 => "invalid_utf8",
            Self::InvalidValue => "invalid_value",
        }
    }

    /// The error with this wire code, if there is one.
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.code() == code)
    }
}
