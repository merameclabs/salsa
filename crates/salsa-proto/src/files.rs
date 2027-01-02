//! The control channel's messages about files (types 21–26), all server → client and for the
//! person in control alone. They carry no file's bytes, which go over HTTPS: they say what there
//! is to move, and where a transfer stands.

use crate::DecodeError;
use crate::message::{self, Fields, MessageWriter, put, required};

/// Their message type numbers, among the control channel's.
pub mod msg_type {
    pub const FILES_COPIED: u64 = 21;
    pub const FILES_GONE: u64 = 22;
    pub const FILES_WANTED: u64 = 23;
    pub const TRANSFER_CHANGED: u64 = 24;
    pub const FILES_CHANGED: u64 = 25;
    pub const FILE_NOTICE: u64 = 26;
}

/// The longest transfer's or offer's id, way, state or code, in bytes.
pub const MAX_WORD: usize = 64;
/// The most names a `FilesCopied` gives.
pub const MAX_NAMES: usize = 3;
/// The longest name or notice, in bytes.
pub const MAX_TEXT: usize = 1024;
/// The largest number: what a page's numbers hold exactly (2⁵³−1).
pub const MAX_NUMBER: u64 = (1 << 53) - 1;

/// A message about files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilesMessage {
    /// Files copied on the target, or written to the session's drive, which the page may download.
    Copied {
        offer: String,
        /// `clipboard` or `drive`.
        way: String,
        /// How many there are, at least 1.
        count: u64,
        /// The first ones' names, 1 to [`MAX_NAMES`].
        names: Vec<String>,
        /// Their sizes in all, when the host says them.
        bytes: Option<u64>,
    },
    /// `offer` can no longer be downloaded.
    Gone { offer: String },
    /// The remote reads file `file` of the upload `transfer`: send its bytes from `offset` up to
    /// `until`, and drop what was being sent of it from elsewhere.
    Wanted {
        transfer: String,
        file: u64,
        offset: u64,
        until: u64,
    },
    /// Where a transfer stands: at each change of its state, and now and then as it goes.
    Transfer {
        transfer: String,
        state: String,
        bytes: u64,
        size: Option<u64>,
        /// Why it failed.
        code: Option<String>,
    },
    /// What the session can do with files changed: ask again.
    Changed,
    /// What the target's side of a way refused or put off, in words: of the file `name`, if it is
    /// about one.
    Notice { name: Option<String>, text: String },
}

/// `text` as a message carries it: one line, at most [`MAX_TEXT`] bytes. `None` when nothing is
/// left of it.
pub fn line(text: &str) -> Option<String> {
    let mut out: String = text.chars().filter(|c| !c.is_control()).collect();
    let mut at = out.len().min(MAX_TEXT);
    while !out.is_char_boundary(at) {
        at -= 1;
    }
    out.truncate(at);
    (!out.is_empty()).then_some(out)
}

/// A size someone else gave, if it is one a page can hold.
pub fn size(size: Option<u64>) -> Option<u64> {
    size.filter(|size| *size <= MAX_NUMBER)
}

/// `sizes` in all: `None` when one isn't known, or they are past any [`size`].
pub fn size_of_all(sizes: impl IntoIterator<Item = Option<u64>>) -> Option<u64> {
    let all = (sizes.into_iter()).try_fold(0u64, |all, size| all.checked_add(size?));
    size(all)
}

fn word(raw: &[u8]) -> Result<String, DecodeError> {
    bounded(raw, MAX_WORD)
}

fn text(raw: &[u8]) -> Result<String, DecodeError> {
    bounded(raw, MAX_TEXT)
}

fn bounded(raw: &[u8], max: usize) -> Result<String, DecodeError> {
    if raw.is_empty() || raw.len() > max {
        return Err(DecodeError::InvalidValue);
    }
    message::string(raw)
}

fn number(raw: &[u8]) -> Result<u64, DecodeError> {
    match message::uint(raw)? {
        n if n <= MAX_NUMBER => Ok(n),
        _ => Err(DecodeError::InvalidValue),
    }
}

fn count(raw: &[u8]) -> Result<u64, DecodeError> {
    match number(raw)? {
        0 => Err(DecodeError::InvalidValue),
        n => Ok(n),
    }
}

fn names(raw: &[u8]) -> Result<Vec<String>, DecodeError> {
    let names = message::strings(raw)?;
    let fits = |n: &String| !n.is_empty() && n.len() <= MAX_TEXT;
    if !(1..=MAX_NAMES).contains(&names.len()) || !names.iter().all(fits) {
        return Err(DecodeError::InvalidValue);
    }
    Ok(names.to_vec())
}

impl FilesMessage {
    /// The message as its reader takes it, whatever the target's side put in: names and texts made
    /// one line and cut, what can be absent left out when it doesn't fit, a count or the bytes
    /// moved at most [`MAX_NUMBER`]. `None` when nothing can be made of it. A page drops its
    /// connection at a message it can't read, and the encoder panics at a number past a varint's:
    /// nothing goes to a page but through this.
    pub fn fitted(self) -> Option<Self> {
        let word = |w: &String| (1..=MAX_WORD).contains(&w.len());
        Some(match self {
            Self::Copied {
                offer,
                way,
                count,
                names,
                bytes,
            } => {
                let mut names: Vec<_> = (names.iter())
                    .filter_map(|n| line(n))
                    .take(MAX_NAMES)
                    .collect();
                if names.is_empty() {
                    names.push("?".into());
                }
                (word(&offer) && word(&way)).then_some(Self::Copied {
                    offer,
                    way,
                    count: count.clamp(1, MAX_NUMBER),
                    names,
                    bytes: size(bytes),
                })?
            }
            Self::Gone { offer } => word(&offer).then_some(Self::Gone { offer })?,
            Self::Wanted {
                transfer,
                file,
                offset,
                until,
            } => {
                let fits = [file, offset, until].iter().all(|n| *n <= MAX_NUMBER);
                (word(&transfer) && fits).then_some(Self::Wanted {
                    transfer,
                    file,
                    offset,
                    until,
                })?
            }
            Self::Transfer {
                transfer,
                state,
                bytes,
                size: all,
                code,
            } => (word(&transfer) && word(&state)).then_some(Self::Transfer {
                transfer,
                state,
                bytes: bytes.min(MAX_NUMBER),
                size: size(all),
                code: code.filter(word),
            })?,
            Self::Changed => Self::Changed,
            Self::Notice { name, text } => Self::Notice {
                name: name.as_deref().and_then(line),
                text: line(&text)?,
            },
        })
    }

    pub fn msg_type(&self) -> u64 {
        match self {
            Self::Copied { .. } => msg_type::FILES_COPIED,
            Self::Gone { .. } => msg_type::FILES_GONE,
            Self::Wanted { .. } => msg_type::FILES_WANTED,
            Self::Transfer { .. } => msg_type::TRANSFER_CHANGED,
            Self::Changed => msg_type::FILES_CHANGED,
            Self::Notice { .. } => msg_type::FILE_NOTICE,
        }
    }

    /// The message's name, as in the spec and the golden vectors.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Copied { .. } => "FilesCopied",
            Self::Gone { .. } => "FilesGone",
            Self::Wanted { .. } => "FilesWanted",
            Self::Transfer { .. } => "TransferChanged",
            Self::Changed => "FilesChanged",
            Self::Notice { .. } => "FileNotice",
        }
    }

    pub(crate) fn write(&self, w: &mut MessageWriter) {
        match self {
            Self::Copied {
                offer,
                way,
                count,
                names,
                bytes,
            } => {
                w.string(1, offer)
                    .string(2, way)
                    .uint(3, *count)
                    .strings(4, names);
                if let Some(bytes) = bytes {
                    w.uint(5, *bytes);
                }
            }
            Self::Gone { offer } => {
                w.string(1, offer);
            }
            Self::Wanted {
                transfer,
                file,
                offset,
                until,
            } => {
                w.string(1, transfer)
                    .uint(2, *file)
                    .uint(3, *offset)
                    .uint(4, *until);
            }
            Self::Transfer {
                transfer,
                state,
                bytes,
                size,
                code,
            } => {
                w.string(1, transfer).string(2, state).uint(3, *bytes);
                if let Some(size) = size {
                    w.uint(4, *size);
                }
                if let Some(code) = code {
                    w.string(5, code);
                }
            }
            Self::Changed => {}
            Self::Notice { name, text } => {
                if let Some(name) = name {
                    w.string(1, name);
                }
                w.string(2, text);
            }
        }
    }

    /// The message of type `ty`, one of [`msg_type`]'s, with `fields`.
    pub(crate) fn read(ty: u64, fields: Fields<'_>) -> Result<Self, DecodeError> {
        // Every field of these messages, by its tag; each message says which it has, and how.
        let (mut s1, mut s2, mut s5) = (None, None, None);
        let (mut n2, mut n3, mut n4, mut n5) = (None, None, None, None);
        let mut list = None;
        for field in fields {
            let (tag, raw) = field?;
            match (ty, tag) {
                (msg_type::FILE_NOTICE, 1 | 2) => {
                    put(if tag == 1 { &mut s1 } else { &mut s2 }, raw, text)?;
                }
                (msg_type::FILES_CHANGED, _) => {}
                (_, 1) => put(&mut s1, raw, word)?,
                (msg_type::FILES_COPIED | msg_type::TRANSFER_CHANGED, 2) => {
                    put(&mut s2, raw, word)?;
                }
                (msg_type::FILES_WANTED, 2) => put(&mut n2, raw, number)?,
                (msg_type::FILES_COPIED, 3) => put(&mut n3, raw, count)?,
                (msg_type::FILES_WANTED | msg_type::TRANSFER_CHANGED, 3) => {
                    put(&mut n3, raw, number)?;
                }
                (msg_type::FILES_COPIED, 4) => put(&mut list, raw, names)?,
                (msg_type::FILES_WANTED | msg_type::TRANSFER_CHANGED, 4) => {
                    put(&mut n4, raw, number)?;
                }
                (msg_type::FILES_COPIED, 5) => put(&mut n5, raw, number)?,
                (msg_type::TRANSFER_CHANGED, 5) => put(&mut s5, raw, word)?,
                _ => {}
            }
        }
        Ok(match ty {
            msg_type::FILES_COPIED => Self::Copied {
                offer: required(s1)?,
                way: required(s2)?,
                count: required(n3)?,
                names: required(list)?,
                bytes: n5,
            },
            msg_type::FILES_GONE => Self::Gone {
                offer: required(s1)?,
            },
            msg_type::FILES_WANTED => Self::Wanted {
                transfer: required(s1)?,
                file: required(n2)?,
                offset: required(n3)?,
                until: required(n4)?,
            },
            msg_type::TRANSFER_CHANGED => Self::Transfer {
                transfer: required(s1)?,
                state: required(s2)?,
                bytes: required(n3)?,
                size: n4,
                code: s5,
            },
            msg_type::FILES_CHANGED => Self::Changed,
            msg_type::FILE_NOTICE => Self::Notice {
                name: s1,
                text: required(s2)?,
            },
            _ => return Err(DecodeError::UnknownMessageType),
        })
    }
}
