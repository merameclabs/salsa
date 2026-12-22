//! Clipboard-channel messages (channel 6): a desktop session's clipboard, both ways.
//! Client → server it is the controller's local clipboard, at a paste; server → client it is what
//! was copied on the target, for the controller's connection only. `Text` is text alone; `Rich`
//! (the rich clipboard) carries every format of one copy: text, HTML and a PNG image, each
//! optional.

use crate::DecodeError;
use crate::message::{self, put, read_message, required};

/// Clipboard message type numbers.
pub mod msg_type {
    pub const TEXT: u64 = 1;
    pub const RICH: u64 = 2;
}

/// The most bytes of UTF-8 a `Text` carries, and a `Rich`'s text or HTML.
pub const MAX_TEXT: usize = 1024 * 1024;
/// The most bytes of a `Rich`'s PNG image.
pub const MAX_IMAGE: usize = 8 * 1024 * 1024;
/// The most bytes of a whole `Rich`: its three formats at their largest, and their headers.
pub const MAX_RICH: usize = 2 * MAX_TEXT + MAX_IMAGE + 32;
/// The eight bytes every PNG file starts with.
pub const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// The canonical payload of a `Text` of `text`, built in one allocation: a caller that zeroizes
/// it leaves no copy of the text behind.
pub fn encode_text(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 2 + 8);
    crate::varint::encode(msg_type::TEXT, &mut out);
    crate::varint::encode(1, &mut out);
    crate::varint::encode(text.len() as u64, &mut out);
    out.extend_from_slice(text.as_bytes());
    out
}

/// The canonical payload of a `Rich` of these formats, built in one allocation, as
/// [`encode_text`]'s is.
pub fn encode_rich(text: Option<&str>, html: Option<&str>, png: Option<&[u8]>) -> Vec<u8> {
    let fields = [
        (1, text.map(str::as_bytes)),
        (2, html.map(str::as_bytes)),
        (3, png),
    ];
    let size = 1 + fields
        .iter()
        .filter_map(|(_, v)| v.map(|v| 1 + 10 + v.len()))
        .sum::<usize>();
    let mut out = Vec::with_capacity(size);
    crate::varint::encode(msg_type::RICH, &mut out);
    for (tag, value) in fields {
        if let Some(value) = value {
            crate::varint::encode(tag, &mut out);
            crate::varint::encode(value.len() as u64, &mut out);
            out.extend_from_slice(value);
        }
    }
    out
}

/// A clipboard message.
#[derive(Clone, PartialEq, Eq)]
pub enum ClipboardMessage {
    /// Both ways: tag 1 `text`, required, 1 to [`MAX_TEXT`] bytes.
    Text { text: String },
    /// Both ways, one copy's every format: tag 1 `text` and tag 2 `html`, each 1 to [`MAX_TEXT`]
    /// bytes of UTF-8, and tag 3 `png`, 9 to [`MAX_IMAGE`] bytes starting with the PNG
    /// signature. Each is optional, and `html` or `png` is present: text alone is a `Text`.
    Rich {
        text: Option<String>,
        html: Option<String>,
        png: Option<Vec<u8>>,
    },
}

/// Prints each format's byte count, never its content.
impl std::fmt::Debug for ClipboardMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text { text } => f.debug_struct("Text").field("bytes", &text.len()).finish(),
            Self::Rich { text, html, png } => f
                .debug_struct("Rich")
                .field("text", &text.as_ref().map(String::len))
                .field("html", &html.as_ref().map(String::len))
                .field("png", &png.as_ref().map(Vec::len))
                .finish(),
        }
    }
}

/// A `Rich`'s text or HTML: 1 to [`MAX_TEXT`] bytes of UTF-8.
fn rich_text(raw: &[u8]) -> Result<String, DecodeError> {
    if raw.is_empty() || raw.len() > MAX_TEXT {
        return Err(DecodeError::InvalidValue);
    }
    message::string(raw)
}

/// A `Rich`'s PNG: more than its signature, at most [`MAX_IMAGE`] bytes, and starting with it.
fn rich_png(raw: &[u8]) -> Result<Vec<u8>, DecodeError> {
    if raw.len() <= PNG_SIGNATURE.len() || raw.len() > MAX_IMAGE || !raw.starts_with(&PNG_SIGNATURE)
    {
        return Err(DecodeError::InvalidValue);
    }
    message::bytes(raw)
}

impl ClipboardMessage {
    pub fn msg_type(&self) -> u64 {
        match self {
            Self::Text { .. } => msg_type::TEXT,
            Self::Rich { .. } => msg_type::RICH,
        }
    }

    /// The message's name, as in the spec and the golden vectors.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Text { .. } => "Text",
            Self::Rich { .. } => "Rich",
        }
    }

    /// The canonical payload.
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::Text { text } => encode_text(text),
            Self::Rich { text, html, png } => {
                encode_rich(text.as_deref(), html.as_deref(), png.as_deref())
            }
        }
    }

    pub fn decode(payload: &[u8]) -> Result<Self, DecodeError> {
        let (ty, fields) = read_message(payload)?;
        match ty {
            msg_type::TEXT => {
                let mut text = None;
                for field in fields {
                    let (tag, raw) = field?;
                    if tag == 1 {
                        put(&mut text, raw, |raw| {
                            if raw.is_empty() || raw.len() > MAX_TEXT {
                                return Err(DecodeError::InvalidValue);
                            }
                            message::string(raw)
                        })?;
                    }
                }
                Ok(Self::Text {
                    text: required(text)?,
                })
            }
            msg_type::RICH => {
                let (mut text, mut html, mut png) = (None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut text, raw, rich_text)?,
                        2 => put(&mut html, raw, rich_text)?,
                        3 => put(&mut png, raw, rich_png)?,
                        _ => {}
                    }
                }
                if html.is_none() && png.is_none() {
                    return Err(if text.is_some() {
                        DecodeError::InvalidValue
                    } else {
                        DecodeError::MissingField
                    });
                }
                Ok(Self::Rich { text, html, png })
            }
            _ => Err(DecodeError::UnknownMessageType),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::MessageWriter;

    #[test]
    fn clipboard_text_roundtrip_and_limits() {
        for text in [
            "a".to_owned(),
            "é 日本 😀\n".to_owned(),
            "t".repeat(MAX_TEXT),
        ] {
            let m = ClipboardMessage::Text { text };
            assert_eq!(ClipboardMessage::decode(&m.encode()), Ok(m));
        }
        for text in [String::new(), "t".repeat(MAX_TEXT + 1)] {
            let m = ClipboardMessage::Text { text };
            assert_eq!(
                ClipboardMessage::decode(&m.encode()),
                Err(DecodeError::InvalidValue)
            );
        }
        assert_eq!(
            ClipboardMessage::decode(&MessageWriter::new(msg_type::TEXT).finish()),
            Err(DecodeError::MissingField)
        );
        assert_eq!(
            ClipboardMessage::decode(
                &MessageWriter::new(msg_type::TEXT)
                    .bytes(1, &[0xff])
                    .finish()
            ),
            Err(DecodeError::InvalidUtf8)
        );
        assert_eq!(
            ClipboardMessage::decode(&MessageWriter::new(9).finish()),
            Err(DecodeError::UnknownMessageType)
        );
        // The one-allocation encoder writes what the shared writer does.
        for text in ["a", "é 日本 😀\n"] {
            let encoded = encode_text(text);
            assert_eq!(encoded, MessageWriter::new(1).string(1, text).finish());
            assert!(encoded.capacity() >= encoded.len());
        }
        let big = "t".repeat(MAX_TEXT);
        let encoded = encode_text(&big);
        assert_eq!(encoded.len(), 1 + 1 + 4 + MAX_TEXT);
        assert_eq!(encoded.capacity(), MAX_TEXT + 10, "no reallocation");
        // Debug has the size and nothing of the text.
        let debug = format!(
            "{:?}",
            ClipboardMessage::Text {
                text: "secret-token".into()
            }
        );
        assert_eq!(debug, "Text { bytes: 12 }");
        let wrapped = format!(
            "{:?}",
            crate::channel::Message::Clipboard(ClipboardMessage::Text {
                text: "secret-token".into()
            })
        );
        assert!(!wrapped.contains("secret"), "{wrapped}");
    }

    #[test]
    fn clipboard_rich_roundtrip_and_limits() {
        let png = |len: usize| {
            let mut png = PNG_SIGNATURE.to_vec();
            png.resize(len, 7);
            png
        };
        for m in [
            ClipboardMessage::Rich {
                text: Some("a".into()),
                html: Some("<b>a</b>".into()),
                png: Some(png(9)),
            },
            ClipboardMessage::Rich {
                text: None,
                html: None,
                png: Some(png(MAX_IMAGE)),
            },
            ClipboardMessage::Rich {
                text: Some("t".repeat(MAX_TEXT)),
                html: Some("h".repeat(MAX_TEXT)),
                png: None,
            },
        ] {
            assert_eq!(ClipboardMessage::decode(&m.encode()), Ok(m.clone()));
            assert!(m.encode().len() <= MAX_RICH);
        }
        let rich = |text: Option<String>, html: Option<String>, png: Option<Vec<u8>>| {
            ClipboardMessage::decode(&ClipboardMessage::Rich { text, html, png }.encode())
        };
        let bad = Err(DecodeError::InvalidValue);
        assert_eq!(rich(None, None, Some(png(MAX_IMAGE + 1))), bad);
        assert_eq!(rich(None, None, Some(png(8))), bad, "the signature alone");
        assert_eq!(rich(None, None, Some(vec![0; 64])), bad, "not a PNG");
        assert_eq!(rich(None, Some(String::new()), None), bad);
        assert_eq!(rich(None, Some("h".repeat(MAX_TEXT + 1)), None), bad);
        assert_eq!(rich(Some(String::new()), Some("h".into()), None), bad);
        assert_eq!(
            rich(Some("t".into()), None, None),
            bad,
            "text alone is a Text"
        );
        assert_eq!(rich(None, None, None), Err(DecodeError::MissingField));
        // A field twice (written by hand: the writer keeps tags ascending).
        let mut twice = MessageWriter::new(msg_type::RICH).string(2, "a").finish();
        twice.extend_from_slice(&[2, 1, b'b']);
        assert_eq!(
            ClipboardMessage::decode(&twice),
            Err(DecodeError::DuplicateField)
        );
        // The one-allocation encoder writes what the shared writer does.
        let encoded = encode_rich(Some("t"), None, Some(&png(9)));
        assert_eq!(
            encoded,
            MessageWriter::new(msg_type::RICH)
                .string(1, "t")
                .bytes(3, &png(9))
                .finish()
        );
        let big = png(MAX_IMAGE);
        let encoded = encode_rich(None, Some("h"), Some(&big));
        assert!(encoded.capacity() <= encoded.len() + 32, "no reallocation");
        // Debug has the sizes and nothing of the content.
        let debug = format!(
            "{:?}",
            ClipboardMessage::Rich {
                text: Some("secret".into()),
                html: Some("<i>secret</i>".into()),
                png: None
            }
        );
        assert_eq!(debug, "Rich { text: Some(6), html: Some(13), png: None }");
    }
}
