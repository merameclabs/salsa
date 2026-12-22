//! Input redaction: which of the controller's input is recorded, and which
//! is withheld because the target didn't echo it (a no-echo prompt, such as a password's).
//!
//! - **Text input** (a key's text with no control character, pressed or repeated with no Ctrl,
//!   Alt or Meta; or a paste) is held until it is judged. It is **echoed** if its text's printable
//!   bytes appear, in order, in the PTY output that arrives after it was written: other bytes may
//!   come between them, as a line editor's redraws do. Then it is recorded as `input`, with the
//!   time it was written. If it isn't echoed within [`ECHO_WINDOW`], or the session ends first, it
//!   is recorded as `redacted`, which holds only its length.
//! - **Held inputs echo in order:** an input's echo is looked for only after the echo of the one
//!   before it. So a secret's characters, typed one key at a time, count as echoed only if the
//!   output that follows holds all of them in order, not if some letters of a later message match
//!   some of them.
//! - **An unechoed burst is redacted whole:** when an input is redacted, so is every held input
//!   written after it with no output in between (the rest of a secret typed at the same prompt).
//!   Those written after some output are judged again from where they were written: the output
//!   since the oldest held input is kept for that, up to [`MAX_HISTORY`]. Text written after a
//!   redacted burst, still with no output since, is redacted at once (the secret's tail).
//! - **Fenced input echoes at once:** once any other input is written (Enter above all), or a
//!   paste that holds a line end, every input held then is fenced: in the output after the fence,
//!   the rest of its echo must be the next text, outside escape sequences and control bytes, and
//!   must come before a line feed. Otherwise it is redacted then. A shell echoes typeahead that
//!   way, while what follows a no-echo prompt's Enter (`sudo`'s line feed, a MOTD, the next
//!   prompt) is not the secret's echo, even if it holds its letters in order.
//! - **Every other input** (Enter, Backspace, arrows, Ctrl-keys, mouse reports, focus) is recorded
//!   when it is written.
//! - **A key's release follows its press** (the kitty keyboard protocol reports releases, and
//!   their bytes name the key): recorded if the press was, redacted if it was redacted or isn't
//!   known, and held with the press while that is held. A release fences nothing.
//!
//! It is a heuristic: output that happens to contain the typed text in order counts as an echo.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use salsa_term::{KeyAction, KeyEvent};

/// How long held text input waits for its echo.
pub const ECHO_WINDOW: Duration = Duration::from_secs(1);
/// The most output kept for judging held input again; older output is dropped, and input written
/// before it can then only be redacted.
pub const MAX_HISTORY: usize = 1024 * 1024;
/// The most keys whose last press is remembered for their release; a release of a key forgotten
/// is redacted.
const MAX_KEYS: usize = 256;

/// What becomes of one input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Recorded: the bytes written, at the time they were written.
    Input { t_us: u64, bytes: Vec<u8> },
    /// Withheld: how many bytes were written, at that time.
    Redacted { t_us: u64, count: u32 },
}

/// What became of a key's last press, which its release follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    /// Held, as the input with this id.
    Held(u64),
    Recorded,
    Redacted,
}

/// An input held until its echo is judged.
struct Held {
    id: u64,
    t_us: u64,
    at: Instant,
    bytes: Vec<u8>,
    /// The printable bytes its echo must hold, in order.
    text: Vec<u8>,
    /// Where the output after it starts, in the output stream.
    written_pos: u64,
    /// Where it was fenced: from there, the rest of its echo must come at once.
    fence: Option<u64>,
    /// Key releases written while it was held, which share its verdict: `(t_us, bytes)`.
    releases: Vec<(u64, Vec<u8>)>,
}

/// Where the output stands in an escape sequence, so a fenced echo looks only at text.
#[derive(Default, Clone, Copy)]
enum Escape {
    #[default]
    Ground,
    Esc,
    Csi,
    /// An OSC, DCS, SOS, PM or APC string, up to BEL or ST.
    Str,
    StrEsc,
}

impl Escape {
    /// Takes one output byte: whether it is text (not a control byte, nor in an escape sequence).
    fn text(&mut self, b: u8) -> bool {
        let (next, text) = match (*self, b) {
            (Escape::Ground, 0x1b) => (Escape::Esc, false),
            (Escape::Ground, b) => (Escape::Ground, b >= 0x20 && b != 0x7f),
            (Escape::Esc, b'[') => (Escape::Csi, false),
            (Escape::Esc, b']' | b'P' | b'X' | b'^' | b'_') => (Escape::Str, false),
            (Escape::Esc, 0x20..=0x2f) => (Escape::Esc, false),
            (Escape::Esc, _) => (Escape::Ground, false),
            (Escape::Csi, 0x40..=0x7e) => (Escape::Ground, false),
            (Escape::Csi, _) => (Escape::Csi, false),
            (Escape::Str, 0x07) => (Escape::Ground, false),
            (Escape::Str, 0x1b) => (Escape::StrEsc, false),
            (Escape::Str, _) => (Escape::Str, false),
            (Escape::StrEsc, b'\\') => (Escape::Ground, false),
            (Escape::StrEsc, _) => (Escape::Str, false),
        };
        *self = next;
        text
    }
}

/// The judge of the controller's input, fed what is written and what the target sends back.
#[derive(Default)]
pub struct Judge {
    held: VecDeque<Held>,
    /// The front input's progress: bytes of its text found, and where to look next.
    matched: usize,
    cursor: u64,
    /// Output kept since the oldest held input was written; `base` is its first byte's position.
    history: VecDeque<u8>,
    base: u64,
    /// Output bytes seen so far.
    end: u64,
    /// The escape state of the output at `cursor`.
    escape: Escape,
    /// Where the last burst redacted for want of an echo was written.
    redacted_at: Option<u64>,
    /// The id of the next held input.
    next_id: u64,
    /// Each key's last press, by its `code` (else its `key`), oldest first.
    keys: VecDeque<(String, Fate)>,
}

impl Judge {
    /// A key's bytes to match, if it is text input: its text as the encoder takes it (`text`, else
    /// a `key` of one character, as browsers send printable keys), with no control character,
    /// and no Ctrl, Alt or Meta. None when it isn't text input.
    fn text_of_key(text: Option<&str>, key: &str, mods: u8) -> Option<Vec<u8>> {
        const ALT_CTRL_META: u8 = KeyEvent::ALT | KeyEvent::CTRL | KeyEvent::META;
        let one_char = || (key.chars().count() == 1).then_some(key);
        let text = text.filter(|t| !t.is_empty()).or_else(one_char)?;
        if mods & ALT_CTRL_META != 0 {
            return None;
        }
        if text.chars().any(char::is_control) {
            return None;
        }
        Some(text.as_bytes().to_vec())
    }

    /// A key's `bytes` were written to the target at `at` (`t_us`). A press or repeat is judged
    /// as [`Judge::written`] judges it; a release follows its press.
    pub fn key(&mut self, at: Instant, t_us: u64, bytes: Vec<u8>, key: &KeyEvent) -> Vec<Verdict> {
        if key.action == KeyAction::Release {
            return match self.fate(key) {
                Some(Fate::Recorded) => vec![Verdict::Input { t_us, bytes }],
                Some(Fate::Held(id)) => match self.held.iter_mut().find(|h| h.id == id) {
                    Some(h) => {
                        h.releases.push((t_us, bytes));
                        Vec::new()
                    }
                    None => vec![redact(t_us, &bytes)],
                },
                Some(Fate::Redacted) | None => vec![redact(t_us, &bytes)],
            };
        }
        let text = Self::text_of_key(key.text.as_deref(), &key.key, key.mods);
        let (verdicts, fate) = self.hold(at, t_us, bytes, text);
        self.remember(key, fate);
        verdicts
    }

    /// A key press was dropped, never written (input frozen): its release is redacted.
    pub fn dropped(&mut self, key: &KeyEvent) {
        if key.action != KeyAction::Release {
            self.remember(key, Fate::Redacted);
        }
    }

    fn key_name(key: &KeyEvent) -> &str {
        if key.code.is_empty() {
            &key.key
        } else {
            &key.code
        }
    }

    fn fate(&self, key: &KeyEvent) -> Option<Fate> {
        let name = Self::key_name(key);
        self.keys.iter().find(|(k, _)| k == name).map(|&(_, f)| f)
    }

    fn remember(&mut self, key: &KeyEvent, fate: Fate) {
        let name = Self::key_name(key);
        self.keys.retain(|(k, _)| k != name);
        if self.keys.len() == MAX_KEYS {
            self.keys.pop_front();
        }
        self.keys.push_back((name.to_owned(), fate));
    }

    /// The held input `h` is judged: it and the releases held with it are recorded if it was
    /// echoed, and redacted if not, and so are later releases of its key.
    fn settle(&mut self, h: Held, echoed: bool, out: &mut Vec<Verdict>) {
        let fate = if echoed {
            Fate::Recorded
        } else {
            Fate::Redacted
        };
        for (_, f) in self.keys.iter_mut().filter(|(_, f)| *f == Fate::Held(h.id)) {
            *f = fate;
        }
        let verdict = |t_us, bytes: Vec<u8>| {
            if echoed {
                Verdict::Input { t_us, bytes }
            } else {
                redact(t_us, &bytes)
            }
        };
        out.push(verdict(h.t_us, h.bytes));
        out.extend(h.releases.into_iter().map(|(t, b)| verdict(t, b)));
    }

    /// A paste's `bytes` were written to the target at `at` (`t_us`), held until its `text` is
    /// judged as [`Judge::written`] judges it.
    pub fn paste(&mut self, at: Instant, t_us: u64, bytes: Vec<u8>, text: &str) -> Vec<Verdict> {
        self.written(at, t_us, bytes, Self::text_of_paste(text))
    }

    /// A paste's bytes to match: its text without control characters (line ends, the brackets).
    fn text_of_paste(text: &str) -> Option<Vec<u8>> {
        let printable: Vec<u8> = text
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>()
            .into_bytes();
        (!printable.is_empty()).then_some(printable)
    }

    /// `bytes` were written to the target at `at` (`t_us`). With `text`, it is held until judged;
    /// without, it is recorded now, and fences what is held.
    pub fn written(
        &mut self,
        at: Instant,
        t_us: u64,
        bytes: Vec<u8>,
        text: Option<Vec<u8>>,
    ) -> Vec<Verdict> {
        self.hold(at, t_us, bytes, text).0
    }

    /// [`Judge::written`], and what became of the input: held, recorded or redacted at once.
    fn hold(
        &mut self,
        at: Instant,
        t_us: u64,
        bytes: Vec<u8>,
        text: Option<Vec<u8>>,
    ) -> (Vec<Verdict>, Fate) {
        let ends_line = text.is_none() || bytes.iter().any(|b| matches!(b, b'\r' | b'\n'));
        if ends_line {
            for h in self.held.iter_mut().filter(|h| h.fence.is_none()) {
                h.fence = Some(self.end);
            }
        }
        let Some(text) = text else {
            return (vec![Verdict::Input { t_us, bytes }], Fate::Recorded);
        };
        if self.held.is_empty() {
            // The rest of a redacted secret: nothing came back since it was written.
            if self.redacted_at == Some(self.end) {
                return (vec![redact(t_us, &bytes)], Fate::Redacted);
            }
            self.restart();
        }
        let id = self.next_id;
        self.held.push_back(Held {
            id,
            t_us,
            at,
            bytes,
            text,
            written_pos: self.end,
            fence: ends_line.then_some(self.end),
            releases: Vec::new(),
        });
        self.next_id += 1;
        (Vec::new(), Fate::Held(id))
    }

    /// PTY output at `now`: held input whose echo it completes is recorded. Input whose window
    /// ended before it came is redacted first, as it can't be echoed by it.
    pub fn output(&mut self, now: Instant, data: &[u8]) -> Vec<Verdict> {
        let mut out = self.tick(now);
        self.end += data.len() as u64;
        if self.held.is_empty() {
            return out;
        }
        self.history.extend(data);
        // Keep at most MAX_HISTORY: input written before what is dropped can't be judged again.
        if self.history.len() > MAX_HISTORY {
            let drop = self.history.len() - MAX_HISTORY;
            self.history.drain(..drop);
            self.base += drop as u64;
        }
        self.advance(&mut out);
        out
    }

    /// Redacts held input that has waited [`ECHO_WINDOW`] by `now`.
    pub fn tick(&mut self, now: Instant) -> Vec<Verdict> {
        let mut out = Vec::new();
        while self
            .held
            .front()
            .is_some_and(|front| now.saturating_duration_since(front.at) >= ECHO_WINDOW)
        {
            self.redact_burst(&mut out);
        }
        out
    }

    /// The session ended: what is held and unechoed is redacted. Input held behind it whose echo
    /// already came is still recorded.
    pub fn finish(&mut self) -> Vec<Verdict> {
        let mut out = Vec::new();
        while !self.held.is_empty() {
            self.redact_burst(&mut out);
        }
        out
    }

    /// Redacts the front input and the rest of its burst (those written before any output
    /// followed it), then judges what is left from where each was written.
    fn redact_burst(&mut self, out: &mut Vec<Verdict>) {
        self.drop_burst(out);
        self.advance(out);
    }

    /// Redacts the front input and the rest of its burst, and starts the next one over.
    fn drop_burst(&mut self, out: &mut Vec<Verdict>) {
        let Some(burst) = self.held.front().map(|h| h.written_pos) else {
            return;
        };
        while self.held.front().is_some_and(|h| h.written_pos == burst) {
            let h = self.held.pop_front().expect("something is held");
            self.settle(h, false, out);
        }
        self.redacted_at = Some(burst);
        self.restart();
    }

    /// When the oldest held input is due to be redacted.
    pub fn next_due(&self) -> Option<Instant> {
        self.held.front().map(|h| h.at + ECHO_WINDOW)
    }

    /// The front input starts over, from where it was written.
    fn restart(&mut self) {
        self.matched = 0;
        self.escape = Escape::Ground;
        match self.held.front() {
            Some(h) => {
                // Nothing before the oldest held input is needed again.
                let keep_from = h.written_pos.max(self.base);
                self.cursor = keep_from;
                let drop = (keep_from - self.base) as usize;
                self.history.drain(..drop.min(self.history.len()));
                self.base = keep_from;
            }
            None => {
                self.history.clear();
                self.base = self.end;
                self.cursor = self.end;
            }
        }
    }

    /// Scans the kept output from the cursor for the front input's echo, recording each input
    /// whose echo completes, and redacting the burst of one whose fenced echo fails; the next
    /// one's echo is looked for after it.
    fn advance(&mut self, out: &mut Vec<Verdict>) {
        while let Some(front) = self.held.front() {
            let start = self.cursor.max(self.base);
            if start != self.cursor {
                self.escape = Escape::Ground;
            }
            let mut pos = start;
            let mut found = None;
            let mut failed = false;
            for &b in self.history.iter().skip((start - self.base) as usize) {
                let fenced = front.fence.is_some_and(|f| pos >= f);
                let text = self.escape.text(b);
                pos += 1;
                if fenced {
                    if b == b'\n' || (text && b != front.text[self.matched]) {
                        failed = true;
                        break;
                    }
                    if !text {
                        continue;
                    }
                }
                if b == front.text[self.matched] {
                    self.matched += 1;
                    if self.matched == front.text.len() {
                        found = Some(pos);
                        break;
                    }
                }
            }
            if failed {
                self.drop_burst(out);
                continue;
            }
            match found {
                Some(after) => {
                    let h = self.held.pop_front().expect("the front");
                    self.settle(h, true, out);
                    match self.held.front() {
                        // The next one's echo comes after this one's, and after it was written.
                        Some(next) => {
                            self.matched = 0;
                            self.cursor = after.max(next.written_pos);
                            if self.cursor != after {
                                self.escape = Escape::Ground;
                            }
                        }
                        None => self.restart(),
                    }
                }
                None => {
                    self.cursor = pos;
                    return;
                }
            }
        }
    }
}

/// A withheld input: only its length.
fn redact(t_us: u64, bytes: &[u8]) -> Verdict {
    Verdict::Redacted {
        t_us,
        count: u32::try_from(bytes.len()).unwrap_or(u32::MAX),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// What the judge records for a story of inputs, output and time: each step at `t` ms.
    #[derive(Clone)]
    enum Step<'a> {
        /// Text input: its bytes, and the text to echo.
        Text(u64, &'a str),
        /// Other input.
        Other(u64, &'a [u8]),
        Paste(u64, &'a str),
        Output(u64, &'a [u8]),
        Tick(u64),
        Finish,
    }

    fn run(steps: &[Step<'_>]) -> Vec<Verdict> {
        let start = Instant::now();
        let at = |t: u64| start + MS * t as u32;
        let mut judge = Judge::default();
        let mut out = Vec::new();
        for step in steps {
            match *step {
                Step::Text(t, text) => out.extend(judge.written(
                    at(t),
                    t,
                    text.as_bytes().to_vec(),
                    Judge::text_of_key(None, text, 0),
                )),
                Step::Other(t, bytes) => out.extend(judge.written(at(t), t, bytes.to_vec(), None)),
                Step::Paste(t, text) => {
                    let mut bytes = b"\x1b[200~".to_vec();
                    bytes.extend_from_slice(text.as_bytes());
                    bytes.extend_from_slice(b"\x1b[201~");
                    out.extend(judge.paste(at(t), t, bytes, text))
                }
                Step::Output(t, data) => out.extend(judge.output(at(t), data)),
                Step::Tick(t) => out.extend(judge.tick(at(t))),
                Step::Finish => out.extend(judge.finish()),
            }
        }
        out
    }

    fn input(t_us: u64, bytes: &[u8]) -> Verdict {
        Verdict::Input {
            t_us,
            bytes: bytes.to_vec(),
        }
    }

    fn redacted(t_us: u64, count: u32) -> Verdict {
        Verdict::Redacted { t_us, count }
    }

    #[test]
    fn input_is_redacted_unless_echoed() {
        use Step::*;
        // Typed text echoed by a shell: recorded, in order, with the time it was written. Enter
        // is recorded when written.
        let typed = run(&[
            Text(0, "l"),
            Output(2, b"l"),
            Text(10, "s"),
            Output(12, b"s"),
            Other(20, b"\r"),
            Output(22, b"\r\nfile\r\n$ "),
        ]);
        assert_eq!(typed, [input(0, b"l"), input(10, b"s"), input(20, b"\r")]);

        // An echo with a redraw between its bytes, as a line editor inserting mid-line does; and
        // echoes that arrive together.
        let redraw = run(&[
            Text(0, "x"),
            Text(1, "y"),
            Output(5, b"\x1b[1@x\x1b[1@\x1b[Cy\x08"),
        ]);
        assert_eq!(redraw, [input(0, b"x"), input(1, b"y")]);

        // Text unechoed after 1 s is redacted, as at `read -s`: the typed characters are withheld
        // and the Enter is recorded. Output after the Enter that holds some of the secret's
        // letters, but not all in order, echoes none of them.
        let secret = run(&[
            Text(0, "h"),
            Text(10, "u"),
            Text(20, "n"),
            Other(30, b"\r"),
            Output(32, b"\r\nSorry, try again.\r\n[sudo] password for dev: "),
            Tick(999),
            Tick(1000),
            Tick(1031),
        ]);
        assert_eq!(
            secret,
            [
                input(30, b"\r"),
                redacted(0, 1),
                redacted(10, 1),
                redacted(20, 1)
            ]
        );

        // Ordinary typing just after a password, before its window ends, is judged again once the
        // password is redacted: it isn't redacted with it.
        let after = run(&[
            Text(0, "p"),
            Other(10, b"\r"),
            Output(12, b"\r\n$ "),
            Text(100, "l"),
            Output(102, b"l"),
            Text(110, "s"),
            Output(112, b"s"),
            Tick(1000),
        ]);
        assert_eq!(
            after,
            [
                input(10, b"\r"),
                redacted(0, 1),
                input(100, b"l"),
                input(110, b"s")
            ]
        );

        // Echo comes only from output after the input was written.
        let before = run(&[Output(0, b"zz"), Text(5, "z"), Tick(1005)]);
        assert_eq!(before, [redacted(5, 1)]);

        // Text still held at the end is redacted; text held behind it whose echo came is
        // recorded.
        let end = run(&[Text(0, "q"), Output(1, b"w"), Finish]);
        assert_eq!(end, [redacted(0, 1)]);
        let behind = run(&[
            Text(0, "S"),
            Text(1, "K"),
            Output(3, b"*"),
            Text(4, "e"),
            Output(5, b"e"),
            Finish,
        ]);
        assert_eq!(behind, [redacted(0, 1), redacted(1, 1), input(4, b"e")]);
        // A secret's Enter fences it: the line feed after it ends its chance, so `exit`, typed
        // within a second of it, is judged on its own.
        let quick = run(&[
            Text(0, "S"),
            Text(1, "K"),
            Other(2, b"\r"),
            Output(3, b"\r\nlen=2\r\n$ "),
            Text(4, "e"),
            Output(5, b"e"),
            Text(6, "x"),
            Output(7, b"x"),
            Other(8, b"\r"),
            Output(9, b"\r\nexit\r\n"),
            Finish,
        ]);
        assert_eq!(
            quick,
            [
                input(2, b"\r"),
                redacted(0, 1),
                redacted(1, 1),
                input(4, b"e"),
                input(6, b"x"),
                input(8, b"\r"),
            ]
        );

        // Control keys are always recorded, even with nothing echoed.
        let control = run(&[
            Other(0, b"\x03"),
            Other(1, b"\x1b[A"),
            Other(2, b"\x7f"),
            Tick(5000),
        ]);
        assert_eq!(
            control,
            [input(0, b"\x03"), input(1, b"\x1b[A"), input(2, b"\x7f")]
        );

        // A paste echoed inside bracketed-paste markers is recorded with its markers; one not
        // echoed is redacted, counting them.
        let paste = run(&[
            Paste(0, "echo hi\n"),
            Output(3, b"\x1b[?2004l\x1b[7mecho hi\x1b[27m\r\n"),
        ]);
        assert_eq!(paste, [input(0, b"\x1b[200~echo hi\n\x1b[201~")]);
        let hidden = run(&[Paste(0, "hunter2"), Tick(1000)]);
        assert_eq!(hidden, [redacted(0, 7 + 12)]);

        // Which keys are text input.
        // Browsers send a printable key's character as its key; IME input comes as text.
        assert_eq!(Judge::text_of_key(None, "A", 1), Some(b"A".to_vec()));
        assert_eq!(Judge::text_of_key(None, " ", 0), Some(b" ".to_vec()));
        assert_eq!(
            Judge::text_of_key(Some("é"), "Process", 0),
            Some("é".as_bytes().to_vec())
        );
        for (text, key, mods) in [
            (None, "a", 4),
            (None, "a", 2),
            (None, "a", 8),
            (None, "Enter", 0),
            (None, "ArrowUp", 0),
            (Some("\r"), "Enter", 0),
            (Some("\u{7f}"), "Backspace", 0),
            (None, "\u{7f}", 0),
        ] {
            assert_eq!(Judge::text_of_key(text, key, mods), None, "{key:?} {mods}");
        }
        assert_eq!(Judge::text_of_paste("\n\r\t"), None);
    }

    #[test]
    fn a_fence_ends_the_echo() {
        use Step::*;
        // What follows a no-echo prompt's Enter isn't the secret's echo, though it holds the
        // secret's letters in order: sudo's line feed, then a MOTD (ssh, su), or straight away
        // the next prompt or a program's output (`read -s`).
        let motd: &[u8] =
            b"Welcome to Ubuntu 24.04 LTS\r\n\r\n * Documentation: https://help.ubuntu.com\r\n\
            Last login: Thu Nov  5 2026 from 10.0.0.2\r\nhunter2@db1:~$ ";
        let typed: Vec<Step> = "hunter2"
            .char_indices()
            .map(|(i, c)| Text(100 * i as u64, &"hunter2"[i..i + c.len_utf8()]))
            .collect();
        let sevens = || (0..7).map(|i| redacted(100 * i, 1));
        for after in [&b"\r\n"[..], b"", b"\x1b]0;dev@host: ~\x07"] {
            let mut story = typed.clone();
            story.extend([
                Other(700, b"\r"),
                Output(701, after),
                Output(950, motd),
                Tick(5000),
            ]);
            let want: Vec<Verdict> = [input(700, b"\r")].into_iter().chain(sevens()).collect();
            assert_eq!(run(&story), want, "after {after:?}");
        }
        // Typed slower than the window, as at `read -s -n 7`: the tail, written after the burst
        // was redacted with no output since, goes with it, though the output then holds it.
        let mut story: Vec<Step> = "hunte"
            .char_indices()
            .map(|(i, c)| Text(200 * i as u64, &"hunte"[i..i + c.len_utf8()]))
            .collect();
        story.extend([
            Tick(1000),
            Text(1000, "r"),
            Text(1200, "2"),
            Output(1300, motd),
            Tick(5000),
        ]);
        let want: Vec<Verdict> = (0..7).map(|i| redacted(200 * i, 1)).collect();
        assert_eq!(run(&story), want);
        // A pasted secret, Enter, then the MOTD.
        let pasted = run(&[
            Paste(0, "hunter2"),
            Other(50, b"\r"),
            Output(51, b"\r\n"),
            Output(300, motd),
        ]);
        assert_eq!(pasted, [input(50, b"\r"), redacted(0, 7 + 12)]);
        // A paste that ends a line fences itself.
        let line = run(&[Paste(0, "hunter2\n"), Output(250, motd), Tick(5000)]);
        assert_eq!(line, [redacted(0, 8 + 12)]);
        // A shell's echo of typeahead, after the Enter, before its line feed and between its
        // escape sequences, still counts.
        let typeahead = run(&[
            Text(0, "l"),
            Text(5, "s"),
            Other(10, b"\r"),
            Output(60, b"\x1b[?2004l\rl\x1b[1@s\r\nfile\r\n$ "),
        ]);
        assert_eq!(
            typeahead,
            [input(10, b"\r"), input(0, b"l"), input(5, b"s")]
        );
    }

    #[test]
    fn a_release_follows_its_press() {
        // Keys as a browser sends them, with the kitty keyboard protocol reporting releases
        // (`CSI 3 > u`): a release's bytes name its key.
        fn key(key: &str, mods: u8, action: KeyAction) -> KeyEvent {
            let code = match key {
                "Enter" => "Enter".to_owned(),
                k => format!("Key{}", k.to_uppercase()),
            };
            KeyEvent {
                key: key.into(),
                code,
                mods,
                text: None,
                action,
            }
        }
        fn release_bytes(key: &str) -> Vec<u8> {
            let code = if key == "Enter" {
                13
            } else {
                u32::from(key.as_bytes()[0])
            };
            format!("\x1b[{code};1:3u").into_bytes()
        }
        let gone = |t: u64, k: &str| redacted(t, release_bytes(k).len() as u32);
        let start = Instant::now();
        let at = |t: u64| start + MS * t as u32;
        let mut judge = Judge::default();
        let mut out = Vec::new();
        let press = |judge: &mut Judge, t: u64, k: &str| {
            let bytes = if k == "Enter" {
                b"\r".to_vec()
            } else {
                k.as_bytes().to_vec()
            };
            judge.key(at(t), t, bytes, &key(k, 0, KeyAction::Press))
        };
        let release = |judge: &mut Judge, t: u64, k: &str| {
            judge.key(at(t), t, release_bytes(k), &key(k, 0, KeyAction::Release))
        };

        // Typed at a shell: a release written before its press's echo waits for it, and one
        // written after is recorded at once. Releases fence nothing.
        out.extend(press(&mut judge, 0, "l"));
        out.extend(release(&mut judge, 5, "l"));
        out.extend(press(&mut judge, 6, "s"));
        out.extend(judge.output(at(7), b"l"));
        out.extend(judge.output(at(8), b"s"));
        out.extend(release(&mut judge, 9, "s"));
        assert_eq!(
            out,
            [
                input(0, b"l"),
                input(5, &release_bytes("l")),
                input(6, b"s"),
                input(9, &release_bytes("s")),
            ]
        );

        // At `read -rs`: the secret's presses are redacted, and so are their releases, held with
        // them or written after; the Enter and its release are recorded.
        out.clear();
        for (i, k) in ["k", "q", "7"].into_iter().enumerate() {
            let t = 100 + 10 * i as u64;
            out.extend(press(&mut judge, t, k));
            out.extend(release(&mut judge, t + 5, k));
        }
        out.extend(press(&mut judge, 140, "z"));
        out.extend(press(&mut judge, 150, "Enter"));
        out.extend(judge.output(at(151), b"\r\n3\r\n$ "));
        out.extend(release(&mut judge, 155, "z"));
        out.extend(release(&mut judge, 160, "Enter"));
        out.extend(judge.tick(at(2000)));
        assert_eq!(
            out,
            [
                input(150, b"\r"),
                redacted(100, 1),
                gone(105, "k"),
                redacted(110, 1),
                gone(115, "q"),
                redacted(120, 1),
                gone(125, "7"),
                redacted(140, 1),
                gone(155, "z"),
                input(160, &release_bytes("Enter")),
            ]
        );

        // A release whose press the judge doesn't know (forgotten, or dropped while input was
        // frozen) is redacted; a control key's release is recorded.
        out.clear();
        out.extend(release(&mut judge, 3000, "x"));
        judge.dropped(&key("l", 0, KeyAction::Press));
        out.extend(release(&mut judge, 3001, "l"));
        out.extend(judge.key(
            at(3002),
            3002,
            b"\x03".to_vec(),
            &key("c", 4, KeyAction::Press),
        ));
        out.extend(release(&mut judge, 3003, "c"));
        assert_eq!(
            out,
            [
                gone(3000, "x"),
                gone(3001, "l"),
                input(3002, b"\x03"),
                input(3003, &release_bytes("c")),
            ]
        );

        // The tail of a slow secret, redacted when written: its release goes with it.
        out.clear();
        out.extend(press(&mut judge, 4000, "a"));
        out.extend(judge.tick(at(5000)));
        out.extend(press(&mut judge, 5000, "b"));
        out.extend(release(&mut judge, 5001, "b"));
        assert_eq!(out, [redacted(4000, 1), redacted(5000, 1), gone(5001, "b")]);
    }

    #[test]
    fn history_is_bounded() {
        let start = Instant::now();
        let mut judge = Judge::default();
        judge.written(start, 0, b"a".to_vec(), Some(b"a".to_vec()));
        judge.written(start, 1, b"b".to_vec(), Some(b"b".to_vec()));
        // A flood that echoes neither.
        for _ in 0..40 {
            assert!(judge.output(start, &[b'x'; 64 * 1024]).is_empty());
        }
        assert!(judge.history.len() <= MAX_HISTORY);
        assert_eq!(judge.output(start, b"ab"), [input(0, b"a"), input(1, b"b")]);
        assert!(judge.history.is_empty());
    }
}
