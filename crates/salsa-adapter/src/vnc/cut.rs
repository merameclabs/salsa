//! RFB's cut text: the clipboard, as text.
//!
//! **Plain cut text** is Latin-1, and every server has it:
//!
//! - **To the target:** a `ClientCutText` with the text in Latin-1, a character outside it as
//!   `?`.
//! - **From the target:** a `ServerCutText`, decoded as Latin-1, goes to the edge whatever the
//!   policy says: the server sends it unasked, and the edge decides. [`Filter`] drops one that is
//!   empty, one that equals the last text this session sent (x11vnc sends a viewer's own text
//!   back), and one that equals the text before it and came within [`REPEAT_WINDOW`] of it
//!   (x11vnc sends a mouse selection twice). One over 1 MiB on the wire is skipped
//!   unread, with a `size` notice.
//!
//! **The Extended Clipboard** (pseudo-encoding `0xC0A1E5CE`) is UTF-8, with the servers that have
//!   it (TigerVNC does, x11vnc doesn't). Its messages are cut texts whose length is negative: a
//!   `u32` of flags (a format's bit and one action's), then the action's data.
//!
//! - **`caps`:** a server that has it says so after SetEncodings, with the actions it takes and
//!   the largest text it takes unasked. The adapter answers with its own ([`client_caps`]): text
//!   alone, every action, and nothing unasked.
//! - **To the target** ([`Caps::way`]): a `notify` that there is text, and the text in a
//!   `provide` when the server sends its `request`: when a program there pastes. A server that
//!   takes no `notify` gets the `provide` at once, if the text is within its caps. A `peek` is
//!   answered with a `notify`.
//! - **From the target:** the server's `notify` is answered with a `request`, and its `provide`
//!   holds the text, which goes to the edge as a plain one does, through the same [`Filter`]. When
//!   the target's policy keeps its text there (`from_remote` off), the adapter asks for none: the
//!   `notify` is answered with nothing, a `provide` that comes unasked is skipped uninflated, and
//!   each is a `policy` notice for the edge, whose refusal is what the controller and the audit
//!   log see. (A plain cut text comes unasked, and still goes to the edge, which decides.)
//! - **A `provide`'s data** is a zlib stream of its own: the text's size, then the text in UTF-8,
//!   its lines ending CR LF, and a NUL. [`Inflater`] bounds it before and while it inflates: a
//!   stream over [`MAX_PROVIDE_WIRE`] isn't inflated at all, a text whose size is over
//!   [`MAX_PROVIDE_TEXT`] isn't either, and nothing past the text's size is. Both are dropped
//!   with a `size` notice.
//!
//! Every copy of a text made here is zeroized as it drops, and none is logged. What zlib's own
//! state keeps of one (its window, 32 KiB) is out of reach, as a transport's buffers are.

use std::time::{Duration, Instant};

use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
use zeroize::Zeroizing;

/// A `ServerCutText` equal to the one before it is dropped within this of it.
pub const REPEAT_WINDOW: Duration = Duration::from_secs(2);

/// The largest text a `provide` may hold for the adapter to inflate it, in bytes with its NUL:
/// 1 MiB of text ([`salsa_ipc::MAX_CLIPBOARD_TEXT`]) whose every character is a line's end, which
/// is two bytes here and one for the edge.
pub const MAX_PROVIDE_TEXT: u32 = 2 * salsa_ipc::MAX_CLIPBOARD_TEXT + 1;
/// The longest zlib stream of a `provide` the adapter inflates: more than any deflater makes of
/// the size and [`MAX_PROVIDE_TEXT`] bytes (zlib's own bound is a thousandth over, and 13 bytes).
pub const MAX_PROVIDE_WIRE: u32 = MAX_PROVIDE_TEXT + MAX_PROVIDE_TEXT / 512 + 64;
/// The longest Extended Clipboard message that isn't a `provide`: the flags, which the reader
/// takes first, and a `caps` with a size for each of the 16 formats.
pub const MAX_ACTION_BODY: u32 = 16 * 4;

/// The Extended Clipboard's flags: the formats (bits 0 to 15) and the actions (24 to 28).
pub mod flag {
    /// UTF-8 text: the one format the adapter has.
    pub const TEXT: u32 = 1;
    pub const FORMATS: u32 = 0xFFFF;
    pub const CAPS: u32 = 1 << 24;
    pub const REQUEST: u32 = 1 << 25;
    pub const PEEK: u32 = 1 << 26;
    pub const NOTIFY: u32 = 1 << 27;
    pub const PROVIDE: u32 = 1 << 28;
    pub const ACTIONS: u32 = 0xFF00_0000;
}

/// `text` in Latin-1: a character outside it as `?`.
pub fn to_latin1(text: &str) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(text.len()));
    out.extend(
        text.chars()
            .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')),
    );
    out
}

/// Latin-1 `bytes` as text, in one allocation.
pub fn from_latin1(bytes: &[u8]) -> String {
    let len = bytes.len() + bytes.iter().filter(|b| **b >= 0x80).count();
    let mut out = String::with_capacity(len);
    out.extend(bytes.iter().map(|&b| char::from(b)));
    out
}

/// A `ClientCutText` (RFB message 6) holding `latin1`: the type, three bytes of padding, the
/// length and the text, in one allocation. An empty text (the edge clearing the server's clipboard
/// at a take-over's end) goes as a lone NUL: libvncserver's servers (x11vnc) ignore a cut text of
/// no bytes, and read it as a C string, so a NUL is their empty clipboard.
pub fn client_cut_text(latin1: &[u8]) -> Zeroizing<Vec<u8>> {
    let latin1 = if latin1.is_empty() { &[0][..] } else { latin1 };
    let mut m = Zeroizing::new(Vec::with_capacity(8 + latin1.len()));
    m.extend_from_slice(&[6, 0, 0, 0]);
    m.extend_from_slice(&(latin1.len() as u32).to_be_bytes());
    m.extend_from_slice(latin1);
    m
}

/// An Extended Clipboard message from the client, but for its data: a `ClientCutText` whose
/// length is minus that of the flags and of `data_len` bytes of data, and the flags.
fn extended_head(flags: u32, data_len: usize) -> [u8; 12] {
    let len = -((4 + data_len) as i32);
    let mut head = [6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    head[4..8].copy_from_slice(&len.to_be_bytes());
    head[8..12].copy_from_slice(&flags.to_be_bytes());
    head
}

/// The adapter's `caps`: it takes text, in every action, and no text unasked (a size of 0), so a
/// server offers its text with a `notify`, as it does to TigerVNC's own viewer and to noVNC.
pub fn client_caps() -> [u8; 16] {
    let flags = flag::CAPS | flag::TEXT | flag::REQUEST | flag::PEEK | flag::NOTIFY | flag::PROVIDE;
    let mut m = [0u8; 16];
    m[..12].copy_from_slice(&extended_head(flags, 4));
    m
}

/// A `notify`: the client has text, or has none.
pub fn notify(text: bool) -> [u8; 12] {
    extended_head(flag::NOTIFY | if text { flag::TEXT } else { 0 }, 0)
}

/// A `request` for the server's text.
pub fn request() -> [u8; 12] {
    extended_head(flag::REQUEST | flag::TEXT, 0)
}

/// How long `text` is in a `provide`: each lone LF is a CR LF there, and a NUL ends it.
pub fn wire_len(text: &str) -> usize {
    let bytes = text.as_bytes();
    let lone = (0..bytes.len())
        .filter(|&i| bytes[i] == b'\n' && (i == 0 || bytes[i - 1] != b'\r'))
        .count();
    bytes.len() + lone + 1
}

/// `text` as a `provide` holds it: UTF-8, a lone LF as CR LF, and a NUL, after its size.
fn wire_text(text: &str) -> Zeroizing<Vec<u8>> {
    let len = wire_len(text);
    let mut out = Zeroizing::new(Vec::with_capacity(4 + len));
    out.extend_from_slice(&(len as u32).to_be_bytes());
    let mut last = 0;
    for &b in text.as_bytes() {
        if b == b'\n' && last != b'\r' {
            out.push(b'\r');
        }
        out.push(b);
        last = b;
    }
    out.push(0);
    out
}

/// A `provide` of `text`: its size and the text ([`wire_text`]), deflated into a zlib stream of
/// the message's own, flushed and not ended, as TigerVNC's is.
pub fn provide(text: &str) -> Zeroizing<Vec<u8>> {
    let plain = wire_text(text);
    // More than miniz makes of bytes that don't compress, so the buffer never grows: a copy left
    // behind by a reallocation wouldn't be zeroized.
    let mut m = Zeroizing::new(Vec::with_capacity(12 + plain.len() + plain.len() / 8 + 256));
    m.extend_from_slice(&[0; 12]);
    let mut deflate = Compress::new(Compression::fast(), true);
    let mut at = 0;
    loop {
        if m.capacity() - m.len() < 64 {
            let mut larger = Zeroizing::new(Vec::with_capacity(m.capacity() * 2));
            larger.extend_from_slice(&m);
            m = larger;
        }
        let (before_in, before_out) = (deflate.total_in(), deflate.total_out());
        let status = deflate.compress_vec(&plain[at..], &mut m, FlushCompress::Sync);
        at += (deflate.total_in() - before_in) as usize;
        let produced = deflate.total_out() - before_out;
        // The flush is whole once a call leaves room in the buffer.
        let flushed = at == plain.len() && m.len() < m.capacity();
        if flushed || status.is_err() || (produced == 0 && at == plain.len()) {
            break;
        }
    }
    let head = extended_head(flag::PROVIDE | flag::TEXT, m.len() - 12);
    m[..12].copy_from_slice(&head);
    m
}

/// A `provide`'s text for the edge: up to its NUL, CR LF as LF. None if it isn't UTF-8.
pub fn provided_text(wire: &[u8]) -> Option<Zeroizing<String>> {
    let end = wire.iter().position(|&b| b == 0).unwrap_or(wire.len());
    let wire = std::str::from_utf8(&wire[..end]).ok()?;
    let mut out = Zeroizing::new(String::with_capacity(wire.len()));
    let mut rest = wire;
    while let Some(i) = rest.find("\r\n") {
        out.push_str(&rest[..i]);
        out.push('\n');
        rest = &rest[i + 2..];
    }
    out.push_str(rest);
    Some(out)
}

/// `text` as [`provided_text`] gives a server's echo of it, for [`Filter::sent`].
pub fn echo_of(text: &str) -> Zeroizing<Vec<u8>> {
    // `text` is UTF-8, so there is always one. Its buffer moves into the result, uncopied.
    let mut echo = provided_text(text.as_bytes()).unwrap_or_default();
    Zeroizing::new(std::mem::take(&mut *echo).into_bytes())
}

/// A server's `caps`: what it takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    /// Its formats and actions.
    pub flags: u32,
    /// The largest text it takes in a `provide` it didn't ask for, in bytes.
    pub text_size: u32,
}

/// How a text goes to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// A plain `ClientCutText`, in Latin-1.
    Plain,
    /// A `notify`, and a `provide` when the server asks.
    Notify,
    /// A `provide` at once.
    Provide,
}

impl Caps {
    /// How a text that is `wire_len` bytes in a `provide` goes to this server.
    pub fn way(&self, wire_len: usize) -> Way {
        let takes = |action: u32| self.flags & flag::TEXT != 0 && self.flags & action != 0;
        if takes(flag::NOTIFY) {
            Way::Notify
        } else if takes(flag::PROVIDE) && wire_len <= self.text_size as usize {
            Way::Provide
        } else {
            Way::Plain
        }
    }
}

/// What the server's Extended Clipboard message asks of the pacer, which writes the answers
/// ([`Asked`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Its `caps`.
    Caps(Caps),
    /// It asks for the controller's text.
    Request,
    /// It asks whether there is text.
    Peek,
    /// It has text, or none any more.
    Notify { text: bool },
}

impl Action {
    /// The action of a message that isn't a `provide`, from its flags and the `body` after them.
    /// `Ok(None)` for one the adapter has no answer to: a format that isn't text, or an action
    /// it doesn't know. `Err` for a `caps` without its sizes.
    pub fn parse(flags: u32, body: &[u8]) -> Result<Option<Self>, String> {
        if flags & flag::CAPS != 0 {
            // A size for each format, in the order of their bits: text's is the first.
            let formats = (flags & flag::FORMATS).count_ones() as usize;
            if body.len() < 4 * formats {
                return Err(format!(
                    "an Extended Clipboard caps of {} bytes for {formats} formats",
                    body.len()
                ));
            }
            let text_size = if flags & flag::TEXT != 0 {
                u32::from_be_bytes([body[0], body[1], body[2], body[3]])
            } else {
                0
            };
            return Ok(Some(Self::Caps(Caps { flags, text_size })));
        }
        let text = flags & flag::TEXT != 0;
        Ok(match flags & flag::ACTIONS {
            flag::REQUEST if text => Some(Self::Request),
            flag::PEEK => Some(Self::Peek),
            flag::NOTIFY => Some(Self::Notify { text }),
            _ => None,
        })
    }
}

/// What the server's Extended Clipboard messages ask of the pacer that it hasn't answered yet:
/// each thing once, however often the server asked. The reader wakes the pacer when the first
/// is added, so a server that sends them faster than it reads the answers grows no queue.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Asked {
    /// Its last `caps`.
    pub caps: Option<Caps>,
    pub request: bool,
    pub peek: bool,
    /// Its last `notify`: whether it has text.
    pub notify: Option<bool>,
}

impl Asked {
    /// Adds `action`. Whether nothing was waiting before it: the pacer needs waking.
    pub fn add(&mut self, action: Action) -> bool {
        let idle = *self == Self::default();
        match action {
            Action::Caps(caps) => self.caps = Some(caps),
            Action::Request => self.request = true,
            Action::Peek => self.peek = true,
            Action::Notify { text } => self.notify = Some(text),
        }
        idle
    }
}

/// How far a `provide`'s stream has inflated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inflated {
    /// The text isn't whole yet.
    More,
    /// The text is whole: [`Inflater::text`] has it.
    Whole,
    /// The text's size is over [`MAX_PROVIDE_TEXT`]: nothing of it was inflated.
    TooLarge,
}

/// Inflates a `provide`'s zlib stream as its bytes arrive: the first format's size, then that
/// many bytes, and nothing after them. The first format is text when the message's flags have
/// it, as its bit is the lowest.
pub struct Inflater {
    inflate: Decompress,
    size: [u8; 4],
    size_len: usize,
    /// The text, at its whole size once the size is known, and how much of it is filled.
    text: Option<Zeroizing<Vec<u8>>>,
    filled: usize,
}

impl Default for Inflater {
    fn default() -> Self {
        Self {
            inflate: Decompress::new(true),
            size: [0; 4],
            size_len: 0,
            text: None,
            filled: 0,
        }
    }
}

impl Inflater {
    /// Inflates `input`, the stream's next bytes. `Err` is a stream that doesn't inflate, or one
    /// that ends before the text does: a violation.
    pub fn feed(&mut self, mut input: &[u8]) -> Result<Inflated, String> {
        while !input.is_empty() {
            let out = match &mut self.text {
                None => &mut self.size[self.size_len..],
                Some(text) => &mut text[self.filled..],
            };
            let (before_in, before_out) = (self.inflate.total_in(), self.inflate.total_out());
            let status = self
                .inflate
                .decompress(input, out, FlushDecompress::Sync)
                .map_err(|e| format!("an Extended Clipboard text doesn't inflate: {e}"))?;
            let consumed = (self.inflate.total_in() - before_in) as usize;
            let produced = (self.inflate.total_out() - before_out) as usize;
            input = &input[consumed..];
            match &self.text {
                None => {
                    self.size_len += produced;
                    if self.size_len == 4 {
                        let size = u32::from_be_bytes(self.size);
                        if size > MAX_PROVIDE_TEXT {
                            return Ok(Inflated::TooLarge);
                        }
                        self.text = Some(Zeroizing::new(vec![0; size as usize]));
                    }
                }
                Some(_) => self.filled += produced,
            }
            if self.text.as_ref().is_some_and(|t| self.filled == t.len()) {
                return Ok(Inflated::Whole);
            }
            if status == Status::StreamEnd {
                return Err("an Extended Clipboard text's stream ended before the text".into());
            }
            if consumed == 0 && produced == 0 {
                return Err("an Extended Clipboard text doesn't inflate".into());
            }
        }
        Ok(Inflated::More)
    }

    /// The text, once it is [`Inflated::Whole`]: as the server sent it.
    pub fn text(&mut self) -> Zeroizing<Vec<u8>> {
        self.text.take().unwrap_or_default()
    }
}

/// What the session remembers of its cut texts: the bytes a plain one has on the wire, and the
/// UTF-8 of an Extended Clipboard's, its lines ending LF.
#[derive(Default)]
pub struct Filter {
    /// The last text this session sent the server.
    sent: Option<Zeroizing<Vec<u8>>>,
    /// The last text the server sent, and when.
    received: Option<(Zeroizing<Vec<u8>>, Instant)>,
}

impl Filter {
    /// The session sent `text` to the server.
    pub fn sent(&mut self, text: Zeroizing<Vec<u8>>) {
        self.sent = Some(text);
    }

    /// Whether the server's `text`, read at `now`, goes on to the edge.
    pub fn passes(&mut self, text: &[u8], now: Instant) -> bool {
        if text.is_empty() {
            return false;
        }
        // The repeat's window runs from the text before it, dropped or not.
        let repeated = self
            .received
            .as_ref()
            .is_some_and(|(last, at)| ***last == *text && now.duration_since(*at) < REPEAT_WINDOW);
        self.received = Some((Zeroizing::new(text.to_vec()), now));
        let echoed = self.sent.as_ref().is_some_and(|sent| ***sent == *text);
        !repeated && !echoed
    }
}
