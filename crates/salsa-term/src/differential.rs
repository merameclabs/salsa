//! Differential testing support: replay PTY output through engine → diff → client model and
//! count the cells that differ, generate seeded random VT streams, and check that diffs stay in
//! the restricted subset. Used by this crate's tests and by `salsa-dev bench term`.

use crate::encode::{MAX_TITLE_CHARS, parse_gap_marker, sanitize_title};
use std::sync::Arc;

use crate::{Screen, Terminal, divergent_in_row, encode_diff, row_text};

/// A small deterministic PRNG (xorshift64*), so streams are reproducible from a seed.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    #[must_use]
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A number in `lo..=hi`.
    pub fn range(&mut self, lo: usize, hi: usize) -> usize {
        lo + (self.next_u64() % (hi - lo + 1) as u64) as usize
    }

    pub fn chance(&mut self, percent: u64) -> bool {
        self.next_u64() % 100 < percent
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.range(0, items.len() - 1)]
    }
}

/// The outcome of a replay.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Replay {
    pub diffs: usize,
    pub bytes: usize,
    /// Cells that differed between engine and client, summed over every diff.
    pub divergent_cells: usize,
    /// Diffs after which the cursor, alternate screen or title differed.
    pub divergent_state: usize,
    /// The first divergence, described, for test failures.
    pub first_divergence: Option<String>,
    /// Diff data outside the restricted subset, described.
    pub violations: Vec<String>,
}

/// A replay in progress: the engine, the client model, and the screen the client was sent.
pub struct Session {
    pub engine: Terminal,
    pub client: Terminal,
    pub sent: Option<Screen>,
    pub result: Replay,
    /// Check every diff against the restricted subset (costs time).
    pub check_subset: bool,
    /// The engine's and the client's screens at the last sync, and the cells of each row that
    /// differed then.
    last: Option<Compared>,
}

impl Session {
    pub fn new(cols: u16, rows: u16, scrollback: usize) -> crate::Result<Session> {
        Ok(Session {
            engine: Terminal::new(cols, rows, scrollback)?,
            client: Terminal::new(cols, rows, scrollback)?,
            sent: None,
            result: Replay::default(),
            check_subset: true,
            last: None,
        })
    }

    /// Feeds `chunk` to the engine, without sending a diff.
    pub fn feed(&mut self, chunk: &[u8]) -> crate::Result<()> {
        self.engine.feed(chunk)?;
        self.engine.take_responses();
        Ok(())
    }

    /// Sends the client a diff and compares the two screens. Returns the diff's data.
    pub fn sync(&mut self) -> crate::Result<Vec<u8>> {
        let cur = self.engine.snapshot()?;
        let encoded = encode_diff(self.sent.as_ref(), &cur, &self.engine);
        self.client.feed(&encoded.data)?;
        self.client.take_responses();
        let seen = self.client.snapshot()?;
        let r = &mut self.result;
        r.diffs += 1;
        r.bytes += encoded.data.len();
        let counts = divergent_cells(self.last.take(), &cur, &seen);
        let cells: usize = counts.iter().sum();
        self.last = Some(Compared {
            engine: cur.clone(),
            client: seen.clone(),
            counts,
        });
        r.divergent_cells += cells;
        let state = cur.cursor.x != seen.cursor.x
            || cur.cursor.y != seen.cursor.y
            || cur.cursor.visible != seen.cursor.visible
            || cur.cursor.shape != seen.cursor.shape
            || cur.alt_screen != seen.alt_screen
            || sanitize_title(&cur.title) != seen.title;
        r.divergent_state += usize::from(state);
        if (cells > 0 || state) && r.first_divergence.is_none() {
            r.first_divergence = Some(describe(&cur, &seen, &encoded.data));
        }
        if self.check_subset
            && let Err(e) = check_restricted(&encoded.data)
        {
            r.violations.push(e);
        }
        self.sent = Some(cur);
        Ok(encoded.data)
    }

    /// Lines of history that differ between engine and client, comparing the newest `n` lines
    /// of the engine's. A gap marker in the client's stands in for the lines it counts.
    #[must_use]
    pub fn scrollback_mismatches(&self, n: usize) -> Vec<String> {
        let mut out = Vec::new();
        let (engine, client) = (self.engine.history_lines(), self.client.history_lines());
        let (mut i, mut j) = (1, 1);
        while i <= n {
            let b = client(j).map(|l| row_text(&l));
            if let Some(skipped) = b.as_deref().and_then(parse_gap_marker) {
                i += usize::try_from(skipped).unwrap_or(usize::MAX);
                j += 1;
                continue;
            }
            let a = engine(i).map(|l| row_text(&l));
            if a != b {
                out.push(format!("history line {i}: engine {a:?}, client {b:?}"));
            }
            i += 1;
            j += 1;
        }
        out
    }
}

/// Two screens compared at a sync, and the cells of each row that differed.
struct Compared {
    engine: Screen,
    client: Screen,
    counts: Vec<usize>,
}

/// [`Screen::divergent_cells`] row by row, counting again only the rows that changed on either
/// side since `last`. A row that is still the same allocation holds the same cells.
fn divergent_cells(last: Option<Compared>, cur: &Screen, seen: &Screen) -> Vec<usize> {
    let rows = usize::from(cur.rows);
    if (cur.cols, cur.rows) != (seen.cols, seen.rows) {
        let mut counts = vec![0; rows];
        counts[0] = cur.divergent_cells(seen);
        return counts;
    }
    let last = last.filter(|l| {
        (l.engine.cols, l.engine.rows, l.client.cols, l.client.rows)
            == (cur.cols, cur.rows, seen.cols, seen.rows)
    });
    (0..rows)
        .map(|y| match &last {
            Some(l)
                if Arc::ptr_eq(&l.engine.lines[y], &cur.lines[y])
                    && Arc::ptr_eq(&l.client.lines[y], &seen.lines[y]) =>
            {
                l.counts[y]
            }
            _ => divergent_in_row(&cur.lines[y], &seen.lines[y]),
        })
        .collect()
}

fn describe(cur: &Screen, seen: &Screen, data: &[u8]) -> String {
    let mut s = String::new();
    for y in 0..cur.rows.min(seen.rows) {
        for x in 0..usize::from(cur.cols.min(seen.cols)) {
            let (a, b) = (&cur.row(y)[x], &seen.row(y)[x]);
            if !a.same_as(b) {
                s += &format!("first cell ({x},{y}): engine {a:?}\n  client {b:?}\n");
                s += &format!(
                    "  engine row: {:?}\n  client row: {:?}\n",
                    row_text(cur.row(y)),
                    row_text(seen.row(y))
                );
                break;
            }
        }
        if !s.is_empty() {
            break;
        }
    }
    format!(
        "{s}cursor engine {:?} client {:?}; alt {} {}; title {:?} {:?}\ndiff: {:?}",
        cur.cursor,
        seen.cursor,
        cur.alt_screen,
        seen.alt_screen,
        cur.title,
        seen.title,
        String::from_utf8_lossy(&data[..data.len().min(2000)])
    )
}

/// Replays `data` in chunks of `min_chunk..=max_chunk` bytes (seeded), with a diff after each.
pub fn replay(
    data: &[u8],
    cols: u16,
    rows: u16,
    seed: u64,
    max_chunk: usize,
) -> crate::Result<Session> {
    let mut session = Session::new(cols, rows, crate::DEFAULT_SCROLLBACK)?;
    let mut rng = Rng::new(seed);
    let mut rest = data;
    while !rest.is_empty() {
        let n = rng.range(1, max_chunk).min(rest.len());
        session.feed(&rest[..n])?;
        session.sync()?;
        rest = &rest[n..];
    }
    Ok(session)
}

/// The text [`random_stream`] writes.
const TEXT: &[&str] = &[
    "hello",
    "a",
    "word ",
    "x",
    "    ",
    "中文",
    "漢",
    "かな",
    "é",
    "e\u{301}",
    "ñ",
    "👍",
    "👩\u{200d}💻",
    "🇯🇵",
    "❤\u{fe0f}",
    "☺",
    "│",
    "█",
    "\u{ff21}",
    "a\u{308}\u{301}",
    "Σ",
    "~",
    "{}",
    "0123456789",
];

/// A seeded random stream of terminal output, about `len` bytes: text in several scripts,
/// controls, cursor movement, erases, scroll regions, SGR, the alternate screen, titles, links
/// and sequences that must never reach a browser.
#[must_use]
pub fn random_stream(seed: u64, len: usize, cols: u16, rows: u16) -> Vec<u8> {
    let mut rng = Rng::new(seed);
    let mut out = Vec::with_capacity(len + 64);
    while out.len() < len {
        out.extend_from_slice(random_item(&mut rng, cols, rows).as_bytes());
    }
    out
}

/// One item of [`random_stream`].
fn random_item(rng: &mut Rng, cols: u16, rows: u16) -> String {
    let (c, r) = (usize::from(cols), usize::from(rows));
    match rng.range(0, 40) {
        0..=11 => (*rng.pick(TEXT)).to_owned(),
        12..=14 => "\r\n".into(),
        15 => "\n".into(),
        16 => "\r".into(),
        17 => "\x08".into(),
        18 => "\t".into(),
        19 => format!("\x1b[{};{}H", rng.range(1, r), rng.range(1, c)),
        20 => format!(
            "\x1b[{}{}",
            rng.range(0, 5),
            rng.pick(&["A", "B", "C", "D", "G", "d", "E", "F"])
        ),
        21 => format!("\x1b[{}{}", rng.range(0, 2), rng.pick(&["K", "J"])),
        22 => format!(
            "\x1b[{}{}",
            rng.range(1, 3),
            rng.pick(&["L", "M", "@", "P", "X", "S", "T"])
        ),
        23 => {
            let top = rng.range(1, r);
            let bottom = rng.range(top, r);
            if rng.chance(50) {
                format!("\x1b[{top};{bottom}r")
            } else {
                "\x1b[r".into()
            }
        }
        24 | 25 => sgr(rng),
        26 => "\x1b[0m".into(),
        27 => (*rng.pick(&[
            "\x1b[?1049h",
            "\x1b[?1049l",
            "\x1b[?47h",
            "\x1b[?47l",
            "\x1b[?1047h",
            "\x1b[?1047l",
        ]))
        .into(),
        28 => format!(
            "\x1b]{};title {}\x07",
            rng.pick(&["0", "2"]),
            rng.range(0, 999)
        ),
        29 => (*rng.pick(&[
            "\x1b]8;;https://example.com/a\x1b\\",
            "\x1b]8;;\x1b\\",
            "\x1b]8;;file:///etc/passwd\x07",
        ]))
        .into(),
        30 => (*rng.pick(&[
            "\x1b[?25l",
            "\x1b[?25h",
            "\x1b[2 q",
            "\x1b[5 q",
            "\x1b[0 q",
            "\x1b[4 q",
        ]))
        .into(),
        31 => (*rng.pick(&[
            "\x1bM", "\x1bD", "\x1bE", "\x1b7", "\x1b8", "\x1b[s", "\x1b[u", "\x1bc",
        ]))
        .into(),
        32 => (*rng.pick(&[
            "\x1b]52;c;aGk=\x07",
            "\x1bP+q544e\x1b\\",
            "\x1b_Gi=1;AAAA\x1b\\",
            "\x1b]1337;File=:AA\x07",
            "\x1b^pm\x1b\\",
            "\x1b[6n",
            "\x1b[c",
            "\x07",
        ]))
        .into(),
        33 => (*rng.pick(&[
            "\x1b[?7l", "\x1b[?7h", "\x1b[4h", "\x1b[4l", "\x1b[?6h", "\x1b[?6l", "\x1b[20h",
            "\x1b[20l",
        ]))
        .into(),
        34 => (*rng.pick(&[
            "\x1b(0lqk\x1b(B",
            "\x1b#8",
            "\x1b[?1h",
            "\x1b=",
            "\x1b>",
            "\x1b[?2004h",
        ]))
        .into(),
        35 => {
            let n = rng.range(1, c * 2);
            (0..n).map(|i| char::from(b'a' + (i % 26) as u8)).collect()
        }
        36 => format!("{}\r\n", "z".repeat(rng.range(0, c))),
        37 => String::from_utf8_lossy(&[rng.range(0x80, 0xff) as u8]).into_owned(),
        38 => format!("\x1b[{}b", rng.range(1, 4)),
        _ => format!("\x1b[{}m{}\x1b[0m", rng.range(30, 47), rng.pick(TEXT)),
    }
}

/// A seeded random stream for the differential fuzz, about `len` bytes:
/// everything [`random_stream`] emits, plus colour OSCs (4, 10, 11 and 12, set and query, and
/// their resets), VS15 and VS16 after narrow and wide bases (in the last column too), ZWJ
/// sequences, regional indicators and combining marks, wide characters at and across the right
/// margin with autowrap on and off, DEC special graphics, tab stops, insert mode and the
/// insert/delete/erase/repeat/scroll controls, margins (DECSTBM with DECSLRM), origin mode,
/// DECALN, RIS, the three alternate screens, cursor save and restore, and mode 2027.
#[must_use]
pub fn fuzz_stream(seed: u64, len: usize, cols: u16, rows: u16) -> Vec<u8> {
    let mut rng = Rng::new(seed);
    let mut out = Vec::with_capacity(len + 64);
    while out.len() < len {
        let item = if rng.chance(40) {
            fuzz_item(&mut rng, cols, rows)
        } else {
            random_item(&mut rng, cols, rows)
        };
        out.extend_from_slice(item.as_bytes());
    }
    out
}

/// A colour in an OSC: `rgb:` with 2 or 4 hex digits per channel, or `#rrggbb`.
fn osc_color(rng: &mut Rng) -> String {
    let [r, g, b] = [0; 3].map(|_| rng.range(0, 255));
    match rng.range(0, 2) {
        0 => format!("rgb:{r:02x}/{g:02x}/{b:02x}"),
        1 => format!("rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}"),
        _ => format!("#{r:02x}{g:02x}{b:02x}"),
    }
}

/// An OSC terminator: BEL or ST.
fn osc_end(rng: &mut Rng) -> &'static str {
    if rng.chance(50) { "\x07" } else { "\x1b\\" }
}

/// A palette index: often 0–15, sometimes any.
fn palette_index(rng: &mut Rng) -> usize {
    if rng.chance(70) {
        rng.range(0, 15)
    } else {
        rng.range(0, 255)
    }
}

/// One of [`fuzz_stream`]'s own items.
fn fuzz_item(rng: &mut Rng, cols: u16, rows: u16) -> String {
    const NARROW: &[&str] = &["a", "#", "☺", "❤", "✌", "↔", "Ⓜ"];
    const WIDE: &[&str] = &["中", "😀", "👍", "가", "\u{ff21}"];
    const CLUSTERS: &[&str] = &[
        "👩\u{200d}💻",
        "👨\u{200d}👩\u{200d}👧",
        "🏳\u{fe0f}\u{200d}🌈",
        "a\u{200d}b",
        "🇯🇵",
        "🇺🇸🇫🇷",
        "🇩",
        "🇦🇧🇨",
        "e\u{301}",
        "a\u{308}\u{301}",
        "\u{301}",
        "x\u{20dd}",
        "\u{915}\u{94d}\u{937}",
    ];
    let (c, r) = (usize::from(cols), usize::from(rows));
    match rng.range(0, 19) {
        0 => {
            let n = rng.range(1, 3);
            let pairs: Vec<String> = (0..n)
                .map(|_| format!("{};{}", palette_index(rng), osc_color(rng)))
                .collect();
            format!("\x1b]4;{}{}", pairs.join(";"), osc_end(rng))
        }
        1 => format!("\x1b]4;{};?{}", palette_index(rng), osc_end(rng)),
        2 => format!(
            "\x1b]{};{}{}",
            rng.pick(&[10, 11, 12]),
            osc_color(rng),
            osc_end(rng)
        ),
        3 => format!("\x1b]{};?{}", rng.pick(&[10, 11, 12]), osc_end(rng)),
        4 => match rng.range(0, 4) {
            0 => format!("\x1b]104{}", osc_end(rng)),
            1 => format!("\x1b]104;{}{}", palette_index(rng), osc_end(rng)),
            n => format!("\x1b]1{}{}", 8 + n, osc_end(rng)),
        },
        5 => {
            let base = if rng.chance(50) {
                *rng.pick(NARROW)
            } else {
                *rng.pick(WIDE)
            };
            let vs = if rng.chance(50) {
                "\u{fe0e}"
            } else {
                "\u{fe0f}"
            };
            if rng.chance(50) {
                // In the last column, or the one before it.
                let x = c - rng.range(0, 1.min(c - 1));
                format!("\x1b[{};{x}H{base}{vs}", rng.range(1, r))
            } else {
                format!("{base}{vs}")
            }
        }
        6 => (*rng.pick(CLUSTERS)).to_owned(),
        7 => {
            let x = c - rng.range(0, 2.min(c - 1));
            format!(
                "\x1b[?7{}\x1b[{};{x}H{}{}",
                rng.pick(&["h", "l"]),
                rng.range(1, r),
                rng.pick(WIDE),
                rng.pick(&["", "z", "中"])
            )
        }
        8 => {
            let n = rng.range(1, 8);
            let line: String = (0..n)
                .map(|_| {
                    *rng.pick(&[
                        'j', 'k', 'l', 'm', 'n', 'q', 't', 'u', 'v', 'w', 'x', '`', 'a', '~',
                    ])
                })
                .collect();
            format!("\x1b(0{line}\x1b(B")
        }
        9 => (*rng.pick(&["\x1bH", "\x1b[0g", "\x1b[3g", "\x1b[g", "\t\t"])).to_owned(),
        10 => format!("\x1b[{}{}", rng.range(0, 3), rng.pick(&["I", "Z"])),
        11 => format!("\x1b[4h{}\x1b[4l", rng.pick(TEXT)),
        12 => format!(
            "\x1b[{}{}",
            rng.range(0, c),
            rng.pick(&["@", "P", "L", "M", "X", "b", "S", "T"])
        ),
        13 => {
            let left = rng.range(1, c);
            let right = rng.range(left, c);
            let top = rng.range(1, r);
            let bottom = rng.range(top, r);
            match rng.range(0, 2) {
                0 => format!("\x1b[?69h\x1b[{left};{right}s"),
                1 => format!("\x1b[?69h\x1b[{left};{right}s\x1b[{top};{bottom}r\x1b[?6h"),
                _ => "\x1b[s\x1b[?69l\x1b[?6l\x1b[r".into(),
            }
        }
        14 => (*rng.pick(&["\x1b#8", "\x1bc", "\x1b[?6h", "\x1b[?6l"])).to_owned(),
        15 => (*rng.pick(&[
            "\x1b[?47h",
            "\x1b[?47l",
            "\x1b[?1047h",
            "\x1b[?1047l",
            "\x1b[?1049h",
            "\x1b[?1049l",
            "\x1b[?1048h",
            "\x1b[?1048l",
        ]))
        .to_owned(),
        16 => (*rng.pick(&["\x1b7", "\x1b8", "\x1b[s", "\x1b[u"])).to_owned(),
        17 => (*rng.pick(&["\x1b[?2027h", "\x1b[?2027l"])).to_owned(),
        _ => format!(
            "\x1b[{}m{}{}\x1b[0m",
            rng.pick(&["31", "41", "38;5;196", "48;5;21", "7", "4", "39;49"]),
            rng.pick(NARROW),
            rng.pick(CLUSTERS)
        ),
    }
}

fn sgr(rng: &mut Rng) -> String {
    let mut params = Vec::new();
    for _ in 0..rng.range(1, 3) {
        params.push(match rng.range(0, 12) {
            0 => format!(
                "{}",
                rng.pick(&[
                    1, 2, 3, 4, 5, 7, 8, 9, 53, 21, 22, 23, 24, 25, 27, 28, 29, 55
                ])
            ),
            1 => format!("4:{}", rng.range(0, 5)),
            2 => format!("{}", rng.range(30, 37)),
            3 => format!("{}", rng.range(40, 47)),
            4 => format!("{}", rng.range(90, 97)),
            5 => format!("{}", rng.range(100, 107)),
            6 => format!("38;5;{}", rng.range(0, 255)),
            7 => format!("48;5;{}", rng.range(0, 255)),
            8 => format!(
                "38;2;{};{};{}",
                rng.range(0, 255),
                rng.range(0, 255),
                rng.range(0, 255)
            ),
            9 => format!(
                "48;2;{};{};{}",
                rng.range(0, 255),
                rng.range(0, 255),
                rng.range(0, 255)
            ),
            10 => format!(
                "58;2;{};{};{}",
                rng.range(0, 255),
                rng.range(0, 255),
                rng.range(0, 255)
            ),
            11 => "39;49".into(),
            _ => "0".into(),
        });
    }
    format!("\x1b[{}m", params.join(";"))
}

/// Checks that `data` contains only the restricted VT subset. Mirrors the gate's
/// black-box parser.
pub fn check_restricted(data: &[u8]) -> Result<(), String> {
    let text = std::str::from_utf8(data).map_err(|e| format!("not UTF-8: {e}"))?;
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            0x1b => {
                let Some(&kind) = b.get(i + 1) else {
                    return Err("a dangling ESC".into());
                };
                match kind {
                    b'[' => {
                        let mut j = i + 2;
                        while j < b.len() && (0x30..=0x3f).contains(&b[j]) {
                            j += 1;
                        }
                        let mut k = j;
                        while k < b.len() && (0x20..=0x2f).contains(&b[k]) {
                            k += 1;
                        }
                        let Some(&fin) = b.get(k) else {
                            return Err("an unterminated CSI".into());
                        };
                        let (params, inter) = (&text[i + 2..j], &text[j..k]);
                        if !csi_allowed(params, inter, fin) {
                            return Err(format!("CSI {params}{inter}{}", fin as char));
                        }
                        i = k + 1;
                    }
                    b']' => {
                        let Some(end) = text[i..].find("\x1b\\") else {
                            return Err("an OSC not ended by ST".into());
                        };
                        let body = &text[i + 2..i + end];
                        if !osc_allowed(body) {
                            return Err(format!("OSC {:?}", &body[..body.len().min(40)]));
                        }
                        i += end + 2;
                    }
                    other => return Err(format!("ESC {:?}", other as char)),
                }
            }
            b'\r' | b'\n' => i += 1,
            c if c < 0x20 || c == 0x7f => return Err(format!("control byte {c:#04x}")),
            _ => {
                let ch = text[i..].chars().next().unwrap_or('\0');
                if ('\u{80}'..='\u{9f}').contains(&ch) {
                    return Err("a C1 control".into());
                }
                i += ch.len_utf8();
            }
        }
    }
    Ok(())
}

fn csi_allowed(params: &str, inter: &str, fin: u8) -> bool {
    let digits = |s: &str| s.bytes().all(|c| c.is_ascii_digit());
    match (fin, inter) {
        (b'q', " ") => digits(params),
        (_, "") => match fin {
            b'H' => params.split(';').count() <= 2 && params.split(';').all(digits),
            b'K' | b'J' => matches!(params, "" | "0" | "2"),
            b'm' => params
                .bytes()
                .all(|c| c.is_ascii_digit() || c == b';' || c == b':'),
            b'r' => params.is_empty(),
            b'h' | b'l' => matches!(params, "?25" | "?1049"),
            _ => false,
        },
        _ => false,
    }
}

fn osc_allowed(body: &str) -> bool {
    if let Some(title) = body.strip_prefix("2;") {
        return title.chars().count() <= MAX_TITLE_CHARS && !title.chars().any(char::is_control);
    }
    if let Some(rest) = body.strip_prefix("8;") {
        let Some((params, uri)) = rest.split_once(';') else {
            return false;
        };
        return !params.contains(';')
            && (uri.is_empty()
                || ((uri.starts_with("https://") || uri.starts_with("http://"))
                    && !uri.chars().any(char::is_whitespace)));
    }
    false
}
