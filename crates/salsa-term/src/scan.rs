//! The scanner: a DEC ANSI parser that runs over PTY output in lockstep with
//! the engine.
//!
//! It ports the 14 states and the transition table of Ghostty's `src/terminal/Parser.zig` and
//! `parse_table.zig`, and `stream.zig`'s rule that ground-state bytes are UTF-8 text: there only
//! ESC leaves the ground state, so raw C1 bytes are text, not controls. Its ground state skips
//! to the next ESC or CAN (CAN only matters for spotting ZMODEM).
//!
//! It never changes the bytes the engine sees. [`Scanner::scan`] says where a feed must split:
//! right after a query Salsa answers, and right after anything that may set a pinned mode. It
//! also records what it saw: the window title (to check it agrees with the engine), side effects
//! for the policy ([`Detected`]), and synchronized output starting.

use memchr::memchr2;

/// Ghostty's `Parser.MAX_PARAMS`.
const MAX_PARAMS: usize = 24;
/// Ghostty's `Parser.MAX_INTERMEDIATE`.
const MAX_INTERMEDIATE: usize = 4;
/// Ghostty's OSC buffer (`osc.Parser.MAX_BUF`): a title or a link longer than this, less one
/// byte, is dropped.
const OSC_MAX_BUF: usize = 2048;
/// Ghostty's limit on a title, in bytes (`stream_terminal.zig`).
const MAX_TITLE: usize = 1024;
/// The most OSC or DCS payload bytes kept. Longer payloads are counted, not kept.
const MAX_CAPTURE: usize = 4096;
/// The longest XTGETTCAP request answered.
const MAX_XTGETTCAP: usize = MAX_CAPTURE;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    Escape,
    EscapeIntermediate,
    CsiEntry,
    CsiParam,
    CsiIntermediate,
    CsiIgnore,
    DcsEntry,
    DcsParam,
    DcsIntermediate,
    DcsPassthrough,
    DcsIgnore,
    OscString,
    SosPmApcString,
}

/// A query Salsa answers itself, rather than the engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Query {
    /// ANSI-mode DECRQM, `CSI Ps $ p`: the mode.
    AnsiDecrqm(u16),
    /// DECRQSS, `DCS $ q Pt ST`: `Pt`.
    Decrqss(Vec<u8>),
    /// XTGETTCAP, `DCS + q Pt ST`: `Pt`, the hex names separated by `;`, uppercased.
    Xtgettcap(Vec<u8>),
    /// DECRQCRA, `CSI Pi ; Pp ; Pt ; Pl ; Pb ; Pr * y`: the parameters as given (0 if empty).
    Decrqcra(Vec<u16>),
}

/// Where a feed must split, right after the byte that completed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Split {
    /// A query Salsa answers, once the engine has seen everything before it.
    Query(Query),
    /// A DECSET, DECRST or XTRESTORE naming a pinned mode: reset the pinned modes now.
    Pinned,
    /// RIS: reset the pinned modes now, and start counting scrolled lines afresh (the engine
    /// dropped its history; no line scrolled).
    Reset,
}

/// A side effect the remote program tried, as the scanner saw it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detected {
    pub kind: Kind,
    /// Such as `zmodem`, a link's scheme, or `invalid`.
    pub detail: String,
    /// The sequence's length.
    pub bytes: usize,
}

/// The kinds of side effect the policy covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    ClipboardWrite,
    ClipboardRead,
    Hyperlink,
    FileTransfer,
    Graphics,
}

impl Kind {
    pub const ALL: [Kind; 5] = [
        Kind::ClipboardWrite,
        Kind::ClipboardRead,
        Kind::Hyperlink,
        Kind::FileTransfer,
        Kind::Graphics,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::ClipboardWrite => "clipboard_write",
            Kind::ClipboardRead => "clipboard_read",
            Kind::Hyperlink => "hyperlink",
            Kind::FileTransfer => "file_transfer",
            Kind::Graphics => "graphics",
        }
    }
}

/// What a DCS is, from its hook.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Dcs {
    Decrqss,
    Xtgettcap,
    Sixel,
    #[default]
    Other,
}

/// The parser, and what it saw.
#[derive(Debug, Default)]
pub struct Scanner {
    state: State,
    intermediates: [u8; MAX_INTERMEDIATE],
    intermediates_len: usize,
    params: [u16; MAX_PARAMS],
    params_len: usize,
    acc: u16,
    acc_digits: bool,
    colon: bool,
    dcs: Dcs,
    /// The OSC or DCS payload, up to [`MAX_CAPTURE`] bytes, and its whole length.
    payload: Vec<u8>,
    payload_len: usize,
    /// The string started with APC (not SOS or PM), and its first byte.
    apc: bool,
    apc_first: Option<u8>,
    /// Bytes since the sequence's introducer.
    seq_len: usize,
    /// The last two ground-state bytes, for ZMODEM's `**` before CAN.
    last2: [u8; 2],
    /// How much of ZMODEM's `B0` and `0`/`1` has followed `** CAN`.
    zmodem: Option<u8>,
    /// The window title the engine should have: the last valid OSC 0/2, or empty after RIS.
    pub title: String,
    /// Side effects seen since the last [`Scanner::take_detected`].
    detected: Vec<Detected>,
    /// `CSI ? 2026 h` was seen since the last [`Scanner::take_sync_on`].
    sync_on: bool,
    /// The link schemes the policy forwards: a link with another is detected as blocked.
    pub(crate) link_schemes: Vec<String>,
}

impl Scanner {
    /// Scans `data` until it must split. Returns how many bytes to feed the engine (all of them
    /// unless it split), and why it split.
    pub fn scan(&mut self, data: &[u8]) -> (usize, Option<Split>) {
        let mut i = 0;
        while i < data.len() {
            if self.state == State::Ground {
                i += self.ground(&data[i..]);
                continue;
            }
            // Payload bytes of a string, in bulk.
            match self.state {
                State::OscString => {
                    let run = data[i..].iter().take_while(|&&b| b >= 0x20).count();
                    self.capture(&data[i..i + run]);
                    i += run;
                    if i == data.len() {
                        break;
                    }
                }
                State::SosPmApcString | State::DcsPassthrough => {
                    let run = data[i..]
                        .iter()
                        .take_while(|&&b| (0x20..0x7f).contains(&b))
                        .count();
                    if self.state == State::SosPmApcString && run > 0 {
                        self.apc_first.get_or_insert(data[i]);
                    }
                    if self.state == State::DcsPassthrough {
                        self.capture(&data[i..i + run]);
                    } else {
                        self.seq_len += run;
                    }
                    i += run;
                    if i == data.len() {
                        break;
                    }
                }
                _ => {}
            }
            let c = data[i];
            i += 1;
            if let Some(split) = self.byte(c) {
                return (i, Some(split));
            }
        }
        (data.len(), None)
    }

    /// Side effects seen since the last call.
    pub fn take_detected(&mut self) -> Vec<Detected> {
        std::mem::take(&mut self.detected)
    }

    /// Whether `CSI ? 2026 h` was seen since the last call.
    pub fn take_sync_on(&mut self) -> bool {
        std::mem::take(&mut self.sync_on)
    }

    /// The ground state: UTF-8 text until ESC. Returns the bytes consumed.
    fn ground(&mut self, data: &[u8]) -> usize {
        if let Some(n) = self.zmodem {
            // `** CAN` was seen: `B`, `0`, then `0` (sz's ZRQINIT) or `1` (rz's ZRINIT).
            let c = data[0];
            let ok = match n {
                0 => c == b'B',
                1 => c == b'0',
                _ => c == b'0' || c == b'1',
            };
            self.zmodem = (ok && n < 2).then_some(n + 1);
            if ok && n == 2 {
                self.detect(Kind::FileTransfer, "zmodem", 6);
            }
            if c == 0x1b {
                self.enter_escape();
            } else {
                self.push_ground(&data[..1]);
            }
            return 1;
        }
        match memchr2(0x1b, 0x18, data) {
            None => {
                self.push_ground(data);
                data.len()
            }
            Some(j) => {
                if data[j] == 0x18 {
                    self.push_ground(&data[..j]);
                    if self.last2 == *b"**" {
                        self.zmodem = Some(0);
                    }
                    self.push_ground(&data[j..=j]);
                } else {
                    self.enter_escape();
                }
                j + 1
            }
        }
    }

    fn push_ground(&mut self, run: &[u8]) {
        match run {
            [] => {}
            [one] => self.last2 = [self.last2[1], *one],
            [.., a, b] => self.last2 = [*a, *b],
        }
    }

    fn enter_escape(&mut self) {
        self.state = State::Escape;
        self.clear();
        self.seq_len = 1;
        self.last2 = [0; 2];
        self.zmodem = None;
    }

    fn clear(&mut self) {
        self.intermediates_len = 0;
        self.params_len = 0;
        self.acc = 0;
        self.acc_digits = false;
        self.colon = false;
    }

    fn collect(&mut self, c: u8) {
        if self.intermediates_len < MAX_INTERMEDIATE {
            self.intermediates[self.intermediates_len] = c;
            self.intermediates_len += 1;
        }
    }

    fn intermediates(&self) -> &[u8] {
        &self.intermediates[..self.intermediates_len]
    }

    fn param(&mut self, c: u8) {
        if c == b';' || c == b':' {
            if self.params_len >= MAX_PARAMS {
                return;
            }
            self.params[self.params_len] = self.acc;
            self.params_len += 1;
            if c == b':' {
                self.colon = true;
            }
            self.acc = 0;
            self.acc_digits = false;
            return;
        }
        if self.params_len < MAX_PARAMS {
            self.acc = self
                .acc
                .saturating_mul(10)
                .saturating_add(u16::from(c - b'0'));
            self.acc_digits = true;
        }
    }

    /// Finalizes the parameters; false if there were too many (the sequence is dropped).
    fn finish_params(&mut self) -> bool {
        if self.params_len >= MAX_PARAMS {
            return false;
        }
        if self.acc_digits {
            self.params[self.params_len] = self.acc;
            self.params_len += 1;
        }
        true
    }

    fn capture(&mut self, bytes: &[u8]) {
        let room = MAX_CAPTURE.saturating_sub(self.payload.len());
        self.payload
            .extend_from_slice(&bytes[..bytes.len().min(room)]);
        self.payload_len += bytes.len();
        self.seq_len += bytes.len();
    }

    fn detect(&mut self, kind: Kind, detail: &str, bytes: usize) {
        self.detected.push(Detected {
            kind,
            detail: detail.to_owned(),
            bytes,
        });
    }

    /// One byte outside the ground state's fast path.
    fn byte(&mut self, c: u8) -> Option<Split> {
        self.seq_len += 1;
        // Anywhere transitions, unless the state overrides them: an OSC takes 0x80–0xFF as
        // payload.
        let anywhere = match c {
            0x18 | 0x1a => Some(State::Ground),
            0x80..=0x8f | 0x91..=0x97 | 0x99 | 0x9a | 0x9c => Some(State::Ground),
            0x1b => Some(State::Escape),
            0x98 | 0x9e | 0x9f => Some(State::SosPmApcString),
            0x9b => Some(State::CsiEntry),
            0x90 => Some(State::DcsEntry),
            0x9d => Some(State::OscString),
            _ => None,
        };
        let osc_payload = self.state == State::OscString && c >= 0x20;
        if let (Some(next), false) = (anywhere, osc_payload) {
            // Like Ghostty's parser, a transition to the state it is already in runs no exit or
            // entry action: `ESC _ … 0x9F …` is one string.
            if next == self.state {
                return None;
            }
            let split = self.exit(c);
            self.enter(next, c);
            return split;
        }
        let c0 = c < 0x20;
        match self.state {
            State::Ground => unreachable!("the ground state is handled in bulk"),
            State::Escape => match c {
                _ if c0 => {}
                0x7f => {}
                0x20..=0x2f => {
                    self.collect(c);
                    self.state = State::EscapeIntermediate;
                }
                b'P' => self.enter(State::DcsEntry, c),
                b'[' => self.enter(State::CsiEntry, c),
                b']' => self.enter(State::OscString, c),
                b'X' | b'^' | b'_' => self.enter(State::SosPmApcString, c),
                0x30..=0x7e => return self.esc_dispatch(c),
                _ => {}
            },
            State::EscapeIntermediate => match c {
                _ if c0 => {}
                0x20..=0x2f => self.collect(c),
                0x30..=0x7e => return self.esc_dispatch(c),
                _ => {}
            },
            State::CsiEntry => match c {
                _ if c0 => {}
                0x40..=0x7e => return self.csi_dispatch(c),
                b':' => self.state = State::CsiIgnore,
                0x20..=0x2f => {
                    self.collect(c);
                    self.state = State::CsiIntermediate;
                }
                b'0'..=b'9' | b';' => {
                    self.param(c);
                    self.state = State::CsiParam;
                }
                0x3c..=0x3f => {
                    self.collect(c);
                    self.state = State::CsiParam;
                }
                _ => {}
            },
            State::CsiParam => match c {
                _ if c0 => {}
                b'0'..=b'9' | b':' | b';' => self.param(c),
                0x40..=0x7e => return self.csi_dispatch(c),
                0x3c..=0x3f => self.state = State::CsiIgnore,
                0x20..=0x2f => {
                    self.collect(c);
                    self.state = State::CsiIntermediate;
                }
                _ => {}
            },
            State::CsiIntermediate => match c {
                _ if c0 => {}
                0x20..=0x2f => self.collect(c),
                0x40..=0x7e => return self.csi_dispatch(c),
                0x30..=0x3f => self.state = State::CsiIgnore,
                _ => {}
            },
            State::CsiIgnore => {
                if (0x40..=0x7e).contains(&c) {
                    self.state = State::Ground;
                }
            }
            State::DcsEntry => match c {
                _ if c0 => {}
                0x20..=0x2f => {
                    self.collect(c);
                    self.state = State::DcsIntermediate;
                }
                b':' => self.state = State::DcsIgnore,
                b'0'..=b'9' | b';' => {
                    self.param(c);
                    self.state = State::DcsParam;
                }
                0x3c..=0x3f => {
                    self.collect(c);
                    self.state = State::DcsParam;
                }
                0x40..=0x7e => self.dcs_hook(c),
                _ => {}
            },
            State::DcsIntermediate => match c {
                _ if c0 => {}
                0x20..=0x2f => self.collect(c),
                0x30..=0x3f => self.state = State::DcsIgnore,
                0x40..=0x7e => self.dcs_hook(c),
                _ => {}
            },
            State::DcsParam => match c {
                _ if c0 => {}
                b'0'..=b'9' | b';' => self.param(c),
                b':' | 0x3c..=0x3f => self.state = State::DcsIgnore,
                0x20..=0x2f => {
                    self.collect(c);
                    self.state = State::DcsIntermediate;
                }
                0x40..=0x7e => self.dcs_hook(c),
                _ => {}
            },
            State::DcsIgnore => {}
            State::DcsPassthrough => {
                // C0 controls and 0x20–0x7E are payload; DEL and 0xA0–0xFF are ignored.
                if c < 0x7f {
                    self.capture(&[c]);
                    self.seq_len -= 1;
                }
            }
            State::OscString => match c {
                0x07 => {
                    let split = self.exit(c);
                    self.state = State::Ground;
                    return split;
                }
                0x20.. => {
                    self.capture(&[c]);
                    self.seq_len -= 1;
                }
                _ => {}
            },
            State::SosPmApcString => {
                if c < 0x80 {
                    self.apc_first.get_or_insert(c);
                }
            }
        }
        None
    }

    /// Enters `next` through an anywhere transition or an escape's introducer.
    fn enter(&mut self, next: State, c: u8) {
        self.state = next;
        match next {
            State::Escape => {
                self.clear();
                self.seq_len = 1;
            }
            State::CsiEntry | State::DcsEntry => {
                self.clear();
                if c >= 0x80 {
                    self.seq_len = 1;
                }
            }
            State::OscString => {
                self.payload.clear();
                self.payload_len = 0;
                if c >= 0x80 {
                    self.seq_len = 1;
                }
            }
            State::SosPmApcString => {
                self.apc = c == b'_' || c == 0x9f;
                self.apc_first = None;
                if c >= 0x80 {
                    self.seq_len = 1;
                }
            }
            State::Ground => {
                self.last2 = [0; 2];
                self.zmodem = None;
            }
            _ => {}
        }
    }

    /// The exit action of the current state, on leaving it because of `c`.
    fn exit(&mut self, c: u8) -> Option<Split> {
        // An ESC that ends a string is the start of ST (`ESC \`): count its backslash too.
        let len = self.seq_len + usize::from(c == 0x1b);
        match self.state {
            State::OscString => {
                self.osc_dispatch(len);
                None
            }
            State::DcsPassthrough => self.dcs_unhook(len),
            State::SosPmApcString => {
                if self.apc && self.apc_first == Some(b'G') {
                    self.detect(Kind::Graphics, "kitty", len);
                }
                None
            }
            _ => None,
        }
    }

    fn esc_dispatch(&mut self, c: u8) -> Option<Split> {
        self.state = State::Ground;
        self.last2 = [0; 2];
        if c == b'c' && self.intermediates_len == 0 {
            // RIS: the engine's title clears, and its modes reset.
            self.title.clear();
            return Some(Split::Reset);
        }
        None
    }

    fn csi_dispatch(&mut self, c: u8) -> Option<Split> {
        self.state = State::Ground;
        self.last2 = [0; 2];
        if !self.finish_params() || (self.colon && c != b'm') {
            return None;
        }
        let params = &self.params[..self.params_len];
        match (self.intermediates(), c) {
            (b"?", b'h' | b'l' | b'r') => {
                if c == b'h' && params.contains(&2026) {
                    self.sync_on = true;
                }
                params
                    .iter()
                    .any(|p| crate::PINNED.iter().any(|m| m.value() == *p))
                    .then_some(Split::Pinned)
            }
            (b"$", b'p') => Some(Split::Query(Query::AnsiDecrqm(
                params.first().copied().unwrap_or(0),
            ))),
            (b"*", b'y') => Some(Split::Query(Query::Decrqcra(params.to_vec()))),
            _ => None,
        }
    }

    fn dcs_hook(&mut self, c: u8) {
        self.state = State::DcsPassthrough;
        self.payload.clear();
        self.payload_len = 0;
        if !self.finish_params() {
            self.dcs = Dcs::Other;
            return;
        }
        self.dcs = match (self.intermediates(), c) {
            (b"$", b'q') => Dcs::Decrqss,
            (b"+", b'q') => Dcs::Xtgettcap,
            (b"", b'q') => Dcs::Sixel,
            _ => Dcs::Other,
        };
    }

    fn dcs_unhook(&mut self, len: usize) -> Option<Split> {
        match self.dcs {
            Dcs::Decrqss => Some(Split::Query(Query::Decrqss(self.payload.clone()))),
            Dcs::Xtgettcap if self.payload_len <= MAX_XTGETTCAP => {
                let request = self.payload.to_ascii_uppercase();
                Some(Split::Query(Query::Xtgettcap(request)))
            }
            Dcs::Sixel => {
                self.detect(Kind::Graphics, "sixel", len);
                None
            }
            Dcs::Xtgettcap | Dcs::Other => None,
        }
    }

    /// An OSC ended (`len` bytes long): the title, and the side effects it may carry.
    fn osc_dispatch(&mut self, len: usize) {
        let payload = &self.payload[..];
        let Some(semi) = payload.iter().position(|&b| b == b';') else {
            return;
        };
        let (number, rest) = (&payload[..semi], &payload[semi + 1..]);
        // The payload after `N;`, if Ghostty's fixed buffer holds it whole.
        let rest_len = self.payload_len - semi - 1;
        let fits = rest_len < OSC_MAX_BUF;
        match number {
            b"0" | b"2" if fits => {
                // Ghostty ignores a title that isn't UTF-8, and cuts a long one to its first
                // 1024 bytes, which the engine then reads as empty if that split a character.
                if std::str::from_utf8(rest).is_ok() {
                    let cut = &rest[..rest.len().min(MAX_TITLE)];
                    self.title = std::str::from_utf8(cut).unwrap_or_default().to_owned();
                }
            }
            b"8" if fits => {
                // `params;uri`; an empty URI ends a link.
                if let Some(s) = rest.iter().position(|&b| b == b';') {
                    let uri = &rest[s + 1..];
                    if !uri.is_empty() {
                        let uri = String::from_utf8_lossy(uri);
                        if let Err(detail) = crate::link_verdict(&uri, &self.link_schemes) {
                            self.detect(Kind::Hyperlink, &detail, len);
                        }
                    }
                }
            }
            b"52" => {
                // `Pc;?`, with Pc one byte or empty: a read.
                let data = match rest {
                    [b';', data @ ..] => Some(data),
                    [_, b';', data @ ..] => Some(data),
                    _ => None,
                };
                if data == Some(b"?") && self.payload_len == self.payload.len() {
                    self.detect(Kind::ClipboardRead, "clipboard", len);
                }
            }
            b"1337" => {
                let key = rest.split(|&b| b == b'=').next().unwrap_or_default();
                const FILE_KEYS: [&[u8]; 4] = [b"File", b"MultipartFile", b"FilePart", b"FileEnd"];
                if FILE_KEYS.iter().any(|k| k.eq_ignore_ascii_case(key)) {
                    self.detect(Kind::FileTransfer, "osc1337", len);
                }
            }
            _ => {}
        }
    }
}
