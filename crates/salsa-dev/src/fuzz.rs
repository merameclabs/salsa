//! `salsa-dev fuzz term`: the differential fuzz's generator.
//!
//! Each case is fixed by its seed: a geometry (cols 8–120, rows 2–50, scrollback 1000) and a
//! [`fuzz_stream`] of 2048 bytes (65,536 when `seed % 100 == 99`), fed to a gateway [`Terminal`]
//! with the default theme and policy in chunks of 1–256 bytes. After each chunk the generator
//! takes a snapshot, encodes the diff from the screen last sent, and checks it stays in the
//! restricted subset. Like the adapter, it first catches a client that is more lines behind than
//! one diff scrolls up through the engine's history (`Terminal::catch_up`), a diff at a time. It writes the diffs, and at every fourth diff and after the last one the
//! screen the client must show, to stdout for `web/tests/fuzz/ghostty-web.ts`, which replays
//! them into ghostty-web's own WASM terminal and compares.
//!
//! # The stream
//!
//! Binary, little-endian. It starts with the magic `SFZ1`. Then each case is `len: u32` and
//! `len` bytes, and a `len` of 0 ends the stream. A case is a sequence of records, each a tag byte
//! and a body:
//!
//! - `C` a case starts: `seed: u64`, `cols: u16`, `rows: u16`, `flags: u8` (bit 0: mode 2027
//!   on, so the client is written `CSI ? 2027 h` instead of `EMULATOR_INIT`; bit 1: a long
//!   case).
//! - `D` a diff: `len: u32`, `data: [u8; len]`, `subset_ok: u8` (0: the diff failed
//!   `check_restricted`).
//! - `S` the screen after the preceding diff: `cursor_x: u16`, `cursor_y: u16`,
//!   `cursor_visible: u8`, `alt_screen: u8`, then one record per row:
//!   - `0`: the row is the same as in the case's previous `S`;
//!   - `1`: `runs: u16`, then each run of cells sharing their attributes: `count: u16`,
//!     `width: u8` (2 wide, 0 the spacer tail, 1 otherwise), `fg: u32`, `bg: u32` (each
//!     `0xRRGGBB`), `flags: u8` (bold 1, italic 2, underline of any style 4, strikethrough 8,
//!     inverse 16, invisible 32, blink 64, faint 128), `link: u8`, then each cell's text as
//!     `len: u8` and that many bytes of UTF-8 (empty for a blank cell).
//! - `H` after the last diff, on the primary screen: the text of the gateway's newest scrollback
//!   lines (at most 200), newest first: `count: u16`, then each line as `len: u16` and UTF-8.
//! - `X` the gateway's engine crashed on this case (it is then the case's only record).
//! - `E` the case ends.
//!
//! Colours are what the client must show: `Default` is the theme's foreground or background,
//! `Palette(n)` is [`Terminal::palette`]'s entry n, and `Rgb` itself.
//!
//! With `--self-test`, the screen at each case's last compared step has one cell corrupted, of
//! the kind `seed % 6` (text, width, fg, bg, flags, link): the first cell where that corruption
//! is a change the comparator sees. The harness must flag every such case.
//!
//! Reproduce one case with `salsa-dev fuzz term --seed-base S --cases 1 | node
//! web/tests/fuzz/ghostty-web.ts --explain`.

use std::io::{self, Read, Write};

use anyhow::{Context, Result, bail};
use salsa_term::differential::{Rng, check_restricted, fuzz_stream};
use salsa_term::{Cell, Color, DEFAULT_THEME, Screen, Terminal, Underline, encode_diff, row_text};

/// The engine's scrollback in every case.
pub const SCROLLBACK: usize = 1000;
/// The newest scrollback lines compared after the last diff.
pub const SCROLLBACK_COMPARED: usize = 200;
/// A case's stream, and a long case's (`seed % 100 == 99`).
pub const STREAM_BYTES: usize = 2048;
pub const LONG_STREAM_BYTES: usize = 65_536;
/// Screens are compared at every this many diffs, and after the last.
pub const COMPARE_EVERY: usize = 4;

/// `salsa-dev fuzz term`'s options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub cases: u64,
    pub seed_base: u64,
    /// `(i, n)`: only the seeds with `seed % n == i`.
    pub shard: (u64, u64),
    pub mode2027: bool,
    pub self_test: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            cases: 100_000,
            seed_base: 0,
            shard: (0, 1),
            mode2027: false,
            self_test: false,
        }
    }
}

/// What the self-test corrupts, by `seed % 6`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Width,
    Fg,
    Bg,
    Flags,
    Link,
}

impl Kind {
    pub const ALL: [Kind; 6] = [
        Kind::Text,
        Kind::Width,
        Kind::Fg,
        Kind::Bg,
        Kind::Flags,
        Kind::Link,
    ];

    #[must_use]
    pub fn for_seed(seed: u64) -> Kind {
        Kind::ALL[(seed % 6) as usize]
    }
}

/// `CellFlags` bits, as ghostty-web reports them.
pub mod flags {
    pub const BOLD: u8 = 1;
    pub const ITALIC: u8 = 2;
    pub const UNDERLINE: u8 = 4;
    pub const STRIKETHROUGH: u8 = 8;
    pub const INVERSE: u8 = 16;
    pub const INVISIBLE: u8 = 32;
    pub const BLINK: u8 = 64;
    pub const FAINT: u8 = 128;
}

/// A cell as the client must show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expected {
    pub text: Box<str>,
    pub width: u8,
    pub fg: u32,
    pub bg: u32,
    pub flags: u8,
    pub link: bool,
}

impl Expected {
    fn new(cell: &Cell, palette: &[u32; 256]) -> Expected {
        let s = &cell.style;
        let colour = |c: Color, default: u32| match c {
            Color::Default => default,
            Color::Palette(n) => palette[usize::from(n)],
            Color::Rgb(r, g, b) => u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b),
        };
        let mut f = 0;
        for (on, bit) in [
            (s.bold, flags::BOLD),
            (s.italic, flags::ITALIC),
            (s.underline != Underline::None, flags::UNDERLINE),
            (s.strikethrough, flags::STRIKETHROUGH),
            (s.inverse, flags::INVERSE),
            (s.invisible, flags::INVISIBLE),
            (s.blink, flags::BLINK),
            (s.faint, flags::FAINT),
        ] {
            if on {
                f |= bit;
            }
        }
        Expected {
            text: cell.text.as_str().into(),
            width: cell.width,
            fg: colour(s.fg, DEFAULT_THEME[0]),
            bg: colour(s.bg, DEFAULT_THEME[1]),
            flags: f,
            link: cell.link.is_some(),
        }
    }

    /// The text as compared: a blank cell equals a space.
    fn shown_text(&self) -> &str {
        if &*self.text == " " { "" } else { &self.text }
    }

    /// Whether the foreground shows: the cell has text, or a flag drawn in it.
    fn fg_shows(&self) -> bool {
        !self.shown_text().is_empty()
            || self.flags & (flags::INVERSE | flags::UNDERLINE | flags::STRIKETHROUGH) != 0
    }

    fn attributes(&self) -> (u8, u32, u32, u8, bool) {
        (self.width, self.fg, self.bg, self.flags, self.link)
    }
}

/// A screen as the client must show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedScreen {
    pub cols: u16,
    pub rows: u16,
    pub cells: Vec<Expected>,
    pub cursor: (u16, u16, bool),
    pub alt_screen: bool,
}

impl ExpectedScreen {
    #[must_use]
    pub fn new(screen: &Screen, palette: &[u32; 256]) -> ExpectedScreen {
        ExpectedScreen {
            cols: screen.cols,
            rows: screen.rows,
            cells: screen.cells().map(|c| Expected::new(c, palette)).collect(),
            cursor: (screen.cursor.x, screen.cursor.y, screen.cursor.visible),
            alt_screen: screen.alt_screen,
        }
    }

    fn row(&self, y: u16) -> &[Expected] {
        let cols = usize::from(self.cols);
        &self.cells[usize::from(y) * cols..(usize::from(y) + 1) * cols]
    }

    /// Corrupts one cell with `kind`: the first where the comparator sees the change. False if
    /// no cell can show it: a foreground, on a screen without text or a flag drawn in a cell
    /// (the harness then has nothing to catch, and the gate's self-test metric fails).
    pub fn corrupt(&mut self, kind: Kind) -> bool {
        let Some(cell) = self
            .cells
            .iter_mut()
            .find(|c| c.width != 0 && (kind != Kind::Fg || c.fg_shows()))
        else {
            return false;
        };
        match kind {
            Kind::Text => cell.text = if &*cell.text == "X" { "Y" } else { "X" }.into(),
            Kind::Width => cell.width = if cell.width == 1 { 2 } else { 1 },
            Kind::Fg => cell.fg ^= 0x01_0101,
            Kind::Bg => cell.bg ^= 0x01_0101,
            Kind::Flags => cell.flags ^= flags::BOLD,
            Kind::Link => cell.link = !cell.link,
        }
        true
    }
}

/// A case's geometry (columns, rows), from its seed.
fn case_geometry(seed: u64) -> (u16, u16) {
    let mut rng = Rng::new(seed ^ 0x5A15_A000_F022);
    (rng.range(8, 120) as u16, rng.range(2, 50) as u16)
}

/// Whether case `seed` is a long one ([`LONG_STREAM_BYTES`]).
fn is_long(seed: u64) -> bool {
    seed % 100 == 99
}

/// A case's geometry and stream, from its seed.
#[must_use]
pub fn case_input(seed: u64, mode2027: bool) -> (u16, u16, Vec<u8>) {
    let (cols, rows) = case_geometry(seed);
    let len = if is_long(seed) {
        LONG_STREAM_BYTES
    } else {
        STREAM_BYTES
    };
    let mut stream = Vec::with_capacity(len + 64);
    if mode2027 {
        stream.extend_from_slice(b"\x1b[?2027h");
    }
    stream.extend_from_slice(&fuzz_stream(seed, len, cols, rows));
    (cols, rows, stream)
}

/// The stream's writer.
struct Out<W: Write> {
    w: W,
}

impl<W: Write> Out<W> {
    fn u8(&mut self, v: u8) -> io::Result<()> {
        self.w.write_all(&[v])
    }
    fn u16(&mut self, v: u16) -> io::Result<()> {
        self.w.write_all(&v.to_le_bytes())
    }
    fn u32(&mut self, v: u32) -> io::Result<()> {
        self.w.write_all(&v.to_le_bytes())
    }
    fn u64(&mut self, v: u64) -> io::Result<()> {
        self.w.write_all(&v.to_le_bytes())
    }

    /// A case's `C` header.
    fn case_header(&mut self, seed: u64, mode2027: bool) -> io::Result<()> {
        let (cols, rows) = case_geometry(seed);
        self.u8(b'C')?;
        self.u64(seed)?;
        self.u16(cols)?;
        self.u16(rows)?;
        self.u8(u8::from(mode2027) | u8::from(is_long(seed)) << 1)
    }

    fn screen(&mut self, s: &ExpectedScreen, last: Option<&ExpectedScreen>) -> io::Result<()> {
        self.u8(b'S')?;
        self.u16(s.cursor.0)?;
        self.u16(s.cursor.1)?;
        self.u8(u8::from(s.cursor.2))?;
        self.u8(u8::from(s.alt_screen))?;
        for y in 0..s.rows {
            let row = s.row(y);
            if last.is_some_and(|l| l.row(y) == row) {
                self.u8(0)?;
                continue;
            }
            self.u8(1)?;
            let runs: Vec<&[Expected]> = row
                .chunk_by(|a, b| a.attributes() == b.attributes())
                .collect();
            self.u16(runs.len() as u16)?;
            for run in runs {
                let c = &run[0];
                self.u16(run.len() as u16)?;
                self.u8(c.width)?;
                self.u32(c.fg)?;
                self.u32(c.bg)?;
                self.u8(c.flags)?;
                self.u8(u8::from(c.link))?;
                for cell in run {
                    let text = cell.text.as_bytes();
                    let text = &text[..cell.text.floor_char_boundary(255)];
                    self.u8(text.len() as u8)?;
                    self.w.write_all(text)?;
                }
            }
        }
        Ok(())
    }
}

/// Writes case `seed` to `out`.
fn write_case<W: Write>(out: &mut Out<W>, seed: u64, o: &Options) -> Result<()> {
    let (cols, rows, stream) = case_input(seed, o.mode2027);
    let mut term = Terminal::new(cols, rows, SCROLLBACK)?;
    if o.mode2027 {
        term.set_grapheme_clustering_pinned(false)?;
    }
    out.case_header(seed, o.mode2027)?;
    let mut chunks = Vec::new();
    let mut rng = Rng::new(seed ^ 0xC4C4);
    let mut rest = &stream[..];
    while !rest.is_empty() {
        let n = rng.range(1, 256).min(rest.len());
        chunks.push(&rest[..n]);
        rest = &rest[n..];
    }
    let mut sent: Option<Screen> = None;
    let mut last: Option<ExpectedScreen> = None;
    let mut step = 0;
    for (i, chunk) in chunks.iter().enumerate() {
        term.feed(chunk)?;
        term.take_responses();
        let cur = term.snapshot()?;
        // As the adapter does: a client more lines behind than one diff scrolls catches up
        // through the engine's history, a diff at a time, so that its scrollback misses no line.
        loop {
            let catch_up = sent.as_ref().and_then(|s| term.catch_up(s, &cur));
            let screen = catch_up.as_ref().unwrap_or(&cur);
            let encoded = encode_diff(sent.as_ref(), screen, &term);
            step += 1;
            out.u8(b'D')?;
            out.u32(u32::try_from(encoded.data.len()).context("a diff over 4 GiB")?)?;
            out.w.write_all(&encoded.data)?;
            out.u8(u8::from(check_restricted(&encoded.data).is_ok()))?;
            let final_step = i + 1 == chunks.len() && catch_up.is_none();
            if step % COMPARE_EVERY == 0 || final_step {
                let mut expected = ExpectedScreen::new(screen, &term.palette());
                if final_step && o.self_test {
                    expected.corrupt(Kind::for_seed(seed));
                }
                out.screen(&expected, last.as_ref())?;
                last = Some(expected);
            }
            if final_step && !cur.alt_screen {
                let n = term.history_len().min(SCROLLBACK_COMPARED);
                out.u8(b'H')?;
                out.u16(n as u16)?;
                let history_line = term.history_lines();
                for k in 1..=n {
                    let text = history_line(k).map(|l| row_text(&l)).unwrap_or_default();
                    out.u16(text.len() as u16)?;
                    out.w.write_all(text.as_bytes())?;
                }
            }
            match catch_up {
                Some(s) => sent = Some(s),
                None => {
                    sent = Some(cur);
                    break;
                }
            }
        }
    }
    out.u8(b'E')?;
    Ok(())
}

/// The seeds `o` selects, in order.
pub fn seeds(o: &Options) -> impl Iterator<Item = u64> + use<> {
    let (i, n) = o.shard;
    (o.seed_base..o.seed_base.saturating_add(o.cases)).filter(move |s| s % n == i)
}

fn check_shard(o: &Options) -> Result<()> {
    if o.shard.1 == 0 || o.shard.0 >= o.shard.1 {
        bail!("--shard I/N needs 0 ≤ I < N");
    }
    Ok(())
}

fn write_framed<W: Write>(w: &mut W, case: &[u8]) -> Result<()> {
    w.write_all(&u32::try_from(case.len())?.to_le_bytes())?;
    w.write_all(case)?;
    Ok(())
}

/// Writes the stream for `o` to `w`, in this process: a crash in the engine kills it. `run`
/// runs this in a worker process.
pub fn run_worker<W: Write>(o: &Options, w: W) -> Result<()> {
    check_shard(o)?;
    let mut w = w;
    w.write_all(MAGIC)?;
    for seed in seeds(o) {
        let case = case_bytes(seed, o).with_context(|| format!("case {seed}"))?;
        write_framed(&mut w, &case)?;
        // Whole cases only: if the engine crashes on the next one, `run` knows which it was.
        w.flush()?;
    }
    w.write_all(&0u32.to_le_bytes())?;
    w.flush()?;
    Ok(())
}

const MAGIC: &[u8; 4] = b"SFZ1";

/// Writes the stream for `o` to `w`. The cases are made by worker processes (`salsa-dev`'s own
/// executable, `fuzz term --worker`), so that a crash of the gateway's engine on one case (a
/// segfault in libghostty-vt) loses only that case: it is written as a `C`, `X`, `E` case and a
/// new worker carries on from the next seed.
pub fn run<W: Write>(o: &Options, w: W) -> Result<()> {
    check_shard(o)?;
    let exe = std::env::current_exe().context("finding salsa-dev's executable")?;
    let all: Vec<u64> = seeds(o).collect();
    let mut w = w;
    w.write_all(MAGIC)?;
    let mut next = 0;
    while next < all.len() {
        let base = all[next];
        let end = o.seed_base.saturating_add(o.cases);
        let mut child = std::process::Command::new(&exe)
            .args(["fuzz", "term", "--worker", "--seed-base", &base.to_string()])
            .args(["--cases", &(end - base).to_string()])
            .args(["--shard", &format!("{}/{}", o.shard.0, o.shard.1)])
            .args(["--mode2027", if o.mode2027 { "on" } else { "off" }])
            .args(o.self_test.then_some("--self-test"))
            .stdout(std::process::Stdio::piped())
            .spawn()
            .context("starting a fuzz worker")?;
        let mut out = io::BufReader::with_capacity(1 << 20, child.stdout.take().context("stdout")?);
        let mut magic = [0u8; 4];
        let mut complete = out.read_exact(&mut magic).is_ok() && &magic == MAGIC;
        while complete {
            let mut len = [0u8; 4];
            if out.read_exact(&mut len).is_err() {
                complete = false;
                break;
            }
            let len = u32::from_le_bytes(len) as usize;
            if len == 0 {
                break;
            }
            let mut case = vec![0u8; len];
            if out.read_exact(&mut case).is_err() {
                complete = false;
                break;
            }
            write_framed(&mut w, &case)?;
            next += 1;
        }
        let status = child.wait()?;
        if complete && status.success() {
            break;
        }
        // The worker died on case `all[next]`.
        let Some(&seed) = all.get(next) else {
            bail!("a fuzz worker failed after its last case ({status})");
        };
        if status.code().is_some() {
            bail!("a fuzz worker failed on case {seed} ({status})");
        }
        eprintln!("salsa-dev fuzz term: the gateway's engine crashed on case {seed} ({status})");
        write_framed(&mut w, &crash_case(seed, o.mode2027))?;
        next += 1;
    }
    w.write_all(&0u32.to_le_bytes())?;
    w.flush()?;
    Ok(())
}

/// The record of a case the gateway's engine crashed on.
fn crash_case(seed: u64, mode2027: bool) -> Vec<u8> {
    let mut out = Out { w: Vec::new() };
    let header = (|| -> io::Result<()> {
        out.case_header(seed, mode2027)?;
        out.u8(b'X')?;
        out.u8(b'E')
    })();
    header.expect("writing to a Vec");
    out.w
}

/// One case's bytes, as `run` writes them.
pub fn case_bytes(seed: u64, o: &Options) -> Result<Vec<u8>> {
    let mut out = Out { w: Vec::new() };
    write_case(&mut out, seed, o)?;
    Ok(out.w)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kinds in which two cells differ, as the harness compares them: text (a blank equals a
    /// space), width, background, flags, link, and the foreground where either side shows it.
    fn differences(a: &Expected, b: &Expected) -> Vec<Kind> {
        let mut out = Vec::new();
        if a.shown_text() != b.shown_text() {
            out.push(Kind::Text);
        }
        if a.width != b.width {
            out.push(Kind::Width);
        }
        if a.fg != b.fg && (a.fg_shows() || b.fg_shows()) {
            out.push(Kind::Fg);
        }
        if a.bg != b.bg {
            out.push(Kind::Bg);
        }
        if a.flags != b.flags {
            out.push(Kind::Flags);
        }
        if a.link != b.link {
            out.push(Kind::Link);
        }
        out
    }

    #[test]
    fn fuzz_case_is_deterministic() {
        let o = Options::default();
        for seed in [0, 1, 99, 12_345] {
            let a = case_bytes(seed, &o).unwrap();
            assert_eq!(a, case_bytes(seed, &o).unwrap(), "seed {seed}");
            assert_eq!(a[0], b'C');
            assert_eq!(u64::from_le_bytes(a[1..9].try_into().unwrap()), seed);
        }
        assert_ne!(case_bytes(5, &o).unwrap(), case_bytes(6, &o).unwrap());
        let long = case_bytes(99, &o).unwrap();
        assert!(
            long.len() > LONG_STREAM_BYTES,
            "a long case writes its long stream"
        );
        let on = Options {
            mode2027: true,
            ..Options::default()
        };
        assert_ne!(case_bytes(5, &on).unwrap(), case_bytes(5, &o).unwrap());
    }

    /// The screen after a case's last chunk.
    fn final_screen(seed: u64) -> ExpectedScreen {
        let (cols, rows, stream) = case_input(seed, false);
        let mut term = Terminal::new(cols, rows, SCROLLBACK).unwrap();
        term.feed(&stream).unwrap();
        ExpectedScreen::new(&term.snapshot().unwrap(), &term.palette())
    }

    #[test]
    fn fuzz_self_test_corrupts_each_kind() {
        for kind in Kind::ALL {
            for seed in 0..50 {
                let original = final_screen(seed);
                let mut corrupted = original.clone();
                if !corrupted.corrupt(kind) {
                    // Only a foreground needs a cell that shows it; some screens end blank.
                    assert_eq!(kind, Kind::Fg, "{kind:?} on seed {seed}");
                    assert!(original.cells.iter().all(|c| !c.fg_shows()));
                    continue;
                }
                let changed: Vec<Vec<Kind>> = original
                    .cells
                    .iter()
                    .zip(&corrupted.cells)
                    .map(|(a, b)| differences(a, b))
                    .filter(|d| !d.is_empty())
                    .collect();
                assert_eq!(changed, vec![vec![kind]], "{kind:?} on seed {seed}");
            }
        }
        // The gate's self-test (seeds 0–199) can show each corruption; a foreground needs a
        // cell with text or a flag drawn in it.
        for seed in (0..200).filter(|s| Kind::for_seed(*s) == Kind::Fg) {
            assert!(final_screen(seed).corrupt(Kind::Fg), "seed {seed}");
        }
        let mut term = Terminal::new(10, 2, 10).unwrap();
        let mut blank = ExpectedScreen::new(&term.snapshot().unwrap(), &term.palette());
        assert!(!blank.corrupt(Kind::Fg));
        assert!(blank.corrupt(Kind::Bg));
        let opts = Options {
            self_test: true,
            ..Options::default()
        };
        assert_ne!(
            case_bytes(2, &opts).unwrap(),
            case_bytes(2, &Options::default()).unwrap()
        );
    }

    #[test]
    fn shards_partition_the_seeds() {
        let all: Vec<u64> = seeds(&Options {
            cases: 20,
            seed_base: 7,
            ..Options::default()
        })
        .collect();
        assert_eq!(all, (7..27).collect::<Vec<_>>());
        let mut merged: Vec<u64> = (0..3)
            .flat_map(|i| {
                seeds(&Options {
                    cases: 20,
                    seed_base: 7,
                    shard: (i, 3),
                    ..Options::default()
                })
            })
            .collect();
        merged.sort_unstable();
        assert_eq!(merged, all);
    }
}
