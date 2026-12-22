//! The diff encoder: turns the screen a viewer was last sent into the current screen, in the
//! restricted VT subset.
//!
//! The encoder keeps a model of the client's screen, starting from the screen it was sent, and
//! emits only:
//! - printable graphemes, `CR`, and `LF` for scroll emission;
//! - a faint `--- N lines skipped ---` marker line where a congested client skips lines;
//! - `CSI r` (no parameters), `CSI row;col H`, `CSI K`, `CSI 2 K`, `CSI J`, `CSI 2 J`;
//! - SGR, `CSI ? 25 h/l`, `CSI n SP q`, `CSI ? 1049 h/l`;
//! - `OSC 8` (http and https links) and `OSC 2` (the title).
//!
//! Every diff leaves the client with the default SGR pen and no open hyperlink, so the next one
//! can assume both.

use std::borrow::Cow;
use std::io::Write as _;

use crate::{Cell, Color, Screen, Style, Terminal, Underline, blank_row};

/// An encoded diff.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Encoded {
    pub data: Vec<u8>,
    /// The diff paints the whole screen onto a cleared client screen.
    pub full: bool,
    /// Lines the diff skipped: (the first, counting lines scrolled off the primary screen like
    /// `Screen::scrolled`, and how many). A marker line stands in for them in the client's
    /// scrollback.
    pub gap: Option<(u64, u64)>,
    /// The screen's foreground, background and cursor colours ([`Screen::colors`]), in a full
    /// diff and whenever they differ from the sent screen's; the client sets its renderer's
    /// default colours from them.
    pub colors: Option<[u32; 3]>,
}

/// The marker line for `n` skipped lines.
#[must_use]
pub fn gap_marker(n: u64) -> String {
    if n == 1 {
        "--- 1 line skipped ---".to_owned()
    } else {
        format!("--- {n} lines skipped ---")
    }
}

/// The skipped-line count a marker line stands for, if `line` is one.
#[must_use]
pub fn parse_gap_marker(line: &str) -> Option<u64> {
    let n = line.strip_prefix("--- ")?;
    let n = n
        .strip_suffix(" lines skipped ---")
        .or_else(|| n.strip_suffix(" line skipped ---"))?;
    n.parse().ok()
}

/// The most cells of unchanged content worth rewriting to avoid a `CUP` between two changes.
const SPAN_GAP: usize = 6;

/// The longest title sent.
pub(crate) const MAX_TITLE_CHARS: usize = 256;

/// A title as the encoder sends it: control characters removed, at most `MAX_TITLE_CHARS` long.
pub(crate) fn sanitize_title(title: &str) -> String {
    title
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_TITLE_CHARS)
        .collect()
}

/// Encodes the diff from `sent` (`None`: the empty state of a new or unknown client) to `cur`.
/// `history` is the engine whose history holds the lines that scrolled off the primary screen
/// since `sent`. `cur` is usually a snapshot of it taken now, but may be an earlier screen of
/// its primary screen (`Terminal::catch_up`).
#[must_use]
pub fn encode_diff(sent: Option<&Screen>, cur: &Screen, history: &Terminal) -> Encoded {
    let mut w = Writer {
        out: Vec::with_capacity(256),
        pen: Style::default(),
        link: None,
    };
    let incremental =
        sent.filter(|s| s.cols == cur.cols && s.rows == cur.rows && s.alt_screen == cur.alt_screen);
    let mut gap = None;
    let model = match incremental {
        Some(sent) => {
            if sent.title != cur.title {
                w.title(&cur.title);
            }
            let k = cur.scrolled.saturating_sub(sent.scrolled);
            if !cur.alt_screen && k > 0 {
                let mut model = sent.clone();
                let skipped = scroll(&mut w, &mut model, k, history_above(history, cur));
                if skipped > 0 {
                    gap = Some((sent.scrolled + u64::from(cur.rows), skipped));
                }
                Cow::Owned(model)
            } else {
                Cow::Borrowed(sent)
            }
        }
        None => {
            w.out.extend_from_slice(if cur.alt_screen {
                b"\x1b[?1049h"
            } else {
                b"\x1b[?1049l"
            });
            w.out.extend_from_slice(b"\x1b[0m\x1b[H\x1b[2J");
            if !cur.title.is_empty() || sent.is_some_and(|s| s.title != cur.title) {
                w.title(&cur.title);
            }
            let mut model = Screen::empty(cur.cols, cur.rows);
            // Back on the primary screen, which scrolled since the client left it (in the same
            // feed): the client's scrollback still needs those lines. Its screen is clear now.
            if let Some(sent) = sent.filter(|s| {
                s.alt_screen && !cur.alt_screen && (s.cols, s.rows) == (cur.cols, cur.rows)
            }) && cur.scrolled > sent.scrolled
            {
                let k = cur.scrolled - sent.scrolled;
                let line = history_above(history, cur);
                let k_lines = usize::try_from(k).unwrap_or(usize::MAX);
                if line(k_lines).is_some() {
                    // Every line is still in the history: push them all, a screenful at a time.
                    let rows = usize::from(cur.rows);
                    let mut left = k_lines;
                    while left > 0 {
                        let batch = left.min(rows);
                        left -= batch;
                        scroll(&mut w, &mut model, batch as u64, |n| line(n + left));
                    }
                } else {
                    let skipped = scroll(&mut w, &mut model, k, line);
                    if skipped > 0 {
                        gap = Some((sent.scrolled + u64::from(cur.rows), skipped));
                    }
                }
            }
            Cow::Owned(model)
        }
    };
    // Only changed rows are copied to be painted. `above` is the client's row y − 1 as painted,
    // if it changed.
    let mut above: Option<Vec<Cell>> = None;
    for y in 0..cur.rows {
        if model.same_row(cur, y) {
            above = None;
            continue;
        }
        let (old, new) = (model.row(y), cur.row(y));
        let mut row = old.to_vec();
        if w.row(y, &mut row, new) && y > 0 {
            w.repair_wide_end(y - 1, above.as_deref().unwrap_or(model.row(y - 1)));
        }
        above = Some(row);
    }
    w.finish(cur, incremental);
    Encoded {
        data: w.out,
        full: incremental.is_none(),
        gap,
        colors: (incremental.is_none() || sent.is_some_and(|s| s.colors != cur.colors))
            .then_some(cur.colors),
    }
}

/// `history`'s lines above `cur`'s top row: line `n` of them is the `n`th up. History lines are
/// counted back from the engine's top row, which may be past `cur`'s.
fn history_above<'a>(
    history: &'a Terminal,
    cur: &Screen,
) -> impl Fn(usize) -> Option<Vec<Cell>> + 'a {
    let skew = history.scrolled().saturating_sub(cur.scrolled);
    let skew = usize::try_from(skew).unwrap_or(usize::MAX);
    let read = history.history_lines();
    move |n| read(n.saturating_add(skew))
}

/// Scroll emission: `k` lines scrolled off the primary screen since `model`.
/// `history(n)` is the `n`th line above the target screen's top row. Returns how many lines it
/// skipped.
fn scroll(
    w: &mut Writer,
    model: &mut Screen,
    k: u64,
    history: impl Fn(usize) -> Option<Vec<Cell>>,
) -> u64 {
    let rows = model.rows;
    let k = usize::try_from(k).unwrap_or(usize::MAX);
    w.out.extend_from_slice(b"\x1b[r");
    // The client's top rows are about to enter its scrollback. Bring them up to date with the
    // engine's history first, in case they changed after they were sent.
    for i in 0..k.min(usize::from(rows)) {
        if let Some(line) = history(k - i) {
            let line = fit(line, model.cols);
            w.paint_row(model, i as u16, &line);
        }
    }
    w.reset_pen();
    w.cup(rows - 1, 0);
    if k < usize::from(rows) {
        w.out.resize(w.out.len() + k, b'\n');
        model.lines.drain(..k);
        model.lines.resize(usize::from(rows), blank_row(model.cols));
        return 0;
    }
    // The client's whole screen scrolls off, plus lines it never saw. Push the newest of those
    // (at most a screenful, oldest first), each after a line feed so that it never pushes a
    // blank line, then push them all off. Lines older than those are skipped, and a marker
    // line stands in for them, before the ones pushed (2 × rows + 1 line feeds).
    let m = (k - usize::from(rows)).min(usize::from(rows));
    let skipped = (k - usize::from(rows) - m) as u64;
    let blank = vec![Cell::blank(Color::Default); usize::from(model.cols)];
    if skipped > 0 {
        w.out.push(b'\n');
        let mut row = blank.clone();
        w.row(rows - 1, &mut row, &marker_cells(skipped, model.cols));
        w.reset_pen();
        w.cup(rows - 1, 0);
    }
    for n in (1..=m).rev() {
        w.out.push(b'\n');
        if let Some(line) = history(n) {
            w.cup(rows - 1, 0);
            let mut row = blank.clone();
            w.row(rows - 1, &mut row, &fit(line, model.cols));
            w.reset_pen();
        }
    }
    w.out.resize(w.out.len() + usize::from(rows), b'\n');
    model.lines.fill(blank_row(model.cols));
    skipped
}

/// The marker line for `n` skipped lines: faint, cut to `cols`, the rest blank.
fn marker_cells(n: u64, cols: u16) -> Vec<Cell> {
    let faint = crate::Style {
        faint: true,
        ..crate::Style::default()
    };
    let mut cells: Vec<Cell> = gap_marker(n)
        .chars()
        .take(usize::from(cols))
        .map(|c| Cell {
            text: c.to_string().into(),
            width: 1,
            style: faint,
            link: None,
        })
        .collect();
    cells.resize(usize::from(cols), Cell::blank(Color::Default));
    cells
}

/// Pads or clips a history line to `cols` cells, never leaving half of a wide character.
fn fit(mut line: Vec<Cell>, cols: u16) -> Vec<Cell> {
    let cols = usize::from(cols);
    line.resize(cols, Cell::blank(Color::Default));
    if line.last().is_some_and(|c| c.width == 2) {
        line[cols - 1] = Cell::blank(Color::Default);
    }
    line
}

struct Writer {
    out: Vec<u8>,
    /// The client's SGR state.
    pen: Style,
    /// The client's open hyperlink.
    link: Option<Box<str>>,
}

impl Writer {
    /// `CSI row;col H`, the column left out when it is the first (as in a scroll's new line).
    fn cup(&mut self, y: u16, x: u16) {
        let _ = match (y, x) {
            (0, 0) => write!(self.out, "\x1b[H"),
            (y, 0) => write!(self.out, "\x1b[{}H", y + 1),
            (y, x) => write!(self.out, "\x1b[{};{}H", y + 1, x + 1),
        };
    }

    fn title(&mut self, title: &str) {
        let clean = sanitize_title(title);
        let _ = write!(self.out, "\x1b]2;{clean}\x1b\\");
    }

    fn reset_pen(&mut self) {
        self.set_link(None);
        if self.pen != Style::default() {
            self.out.extend_from_slice(b"\x1b[0m");
            self.pen = Style::default();
        }
    }

    fn set_link(&mut self, link: Option<&str>) {
        if self.link.as_deref() == link {
            return;
        }
        let _ = write!(self.out, "\x1b]8;;{}\x1b\\", link.unwrap_or(""));
        self.link = link.map(Into::into);
    }

    fn set_pen(&mut self, style: Style) {
        if self.pen == style {
            return;
        }
        self.out.extend_from_slice(b"\x1b[0");
        let o = &mut self.out;
        for (on, code) in [
            (style.bold, "1"),
            (style.faint, "2"),
            (style.italic, "3"),
            (style.blink, "5"),
            (style.inverse, "7"),
            (style.invisible, "8"),
            (style.strikethrough, "9"),
            (style.overline, "53"),
        ] {
            if on {
                let _ = write!(o, ";{code}");
            }
        }
        let underline = match style.underline {
            Underline::None => "",
            Underline::Single => ";4",
            Underline::Double => ";4:2",
            Underline::Curly => ";4:3",
            Underline::Dotted => ";4:4",
            Underline::Dashed => ";4:5",
        };
        o.extend_from_slice(underline.as_bytes());
        sgr_color(o, style.fg, 30, 90, 38);
        sgr_color(o, style.bg, 40, 100, 48);
        sgr_color(o, style.underline_color, 0, 0, 58);
        self.out.push(b'm');
        self.pen = style;
    }

    /// Repaints the client's row `y` (`old`, updated in place) to show `new`. Returns whether it
    /// printed over a wide character (or its tail) in column 0 or 1 with a cell of another
    /// width, a new wide character's tail included: ghostty-web
    /// 0.4.0 then marks the last cell of the row above narrow, as if it were the spacer that
    /// wraps a wide character there, even when it is the tail of a wide character in the last
    /// two columns ([`Writer::repair_wide_end`]).
    fn row(&mut self, y: u16, old: &mut [Cell], new: &[Cell]) -> bool {
        let cols = new.len();
        // The trailing run of blank cells with a single background: one EL clears it.
        let bg = new[cols - 1].style.bg;
        let mut tail = cols;
        while tail > 0 && new[tail - 1].is_blank() && new[tail - 1].style.bg == bg {
            tail -= 1;
        }
        let mut x = 0;
        let mut margin_quirk = false;
        while x < cols {
            if old[x].same_as(&new[x]) {
                x += 1;
                continue;
            }
            // A span of changes, joined across short unchanged gaps.
            let start = if new[x].width == 0 && x > 0 { x - 1 } else { x };
            let mut end = x + 1;
            let mut gap = 0;
            let mut i = end;
            while i < cols && gap <= SPAN_GAP {
                if !old[i].same_as(&new[i]) {
                    end = i + 1;
                    gap = 0;
                } else {
                    gap += 1;
                }
                i += 1;
            }
            if end < cols && new[end - 1].width == 2 {
                end += 1;
            }
            // A cell in column 0 or 1 that was wide (or a wide character's tail) and is printed
            // over with another width, a tail included.
            margin_quirk |= (start..end.min(tail).min(2))
                .any(|i| old[i].width != 1 && old[i].width != new[i].width);
            self.span(y, old, new, start, end, tail);
            x = end;
            if end > tail {
                break;
            }
        }
        margin_quirk
    }

    /// Repaints `model`'s row `y` to show `new`, and repairs the row above if that leaves
    /// ghostty-web's last cell there wrong ([`Writer::row`]).
    fn paint_row(&mut self, model: &mut Screen, y: u16, new: &[Cell]) {
        if self.row(y, model.row_mut(y), new) && y > 0 {
            self.repair_wide_end(y - 1, model.row(y - 1));
        }
    }

    /// Rewrites the wide character that ends row `y` (the client's `row`), if one does, so that
    /// the client's last cell is its tail again (see [`Writer::row`]). Printing a wide character
    /// over a wide one leaves the row above alone.
    fn repair_wide_end(&mut self, y: u16, row: &[Cell]) {
        let cols = row.len();
        if cols < 2 || row[cols - 1].width != 0 || row[cols - 2].width != 2 {
            return;
        }
        let cell = &row[cols - 2];
        self.cup(y, (cols - 2) as u16);
        self.set_link(cell.link.as_deref());
        self.set_pen(cell.style);
        self.out.extend_from_slice(cell.text.as_bytes());
    }

    /// Writes cells `start..end` of row `y`; if the span reaches the blank tail, erases it.
    fn span(
        &mut self,
        y: u16,
        old: &mut [Cell],
        new: &[Cell],
        start: usize,
        end: usize,
        tail: usize,
    ) {
        let cols = new.len();
        let written = end.min(tail).max(start);
        self.cup(y, start as u16);
        let mut uncertain = false;
        for (x, cell) in new.iter().enumerate().take(written).skip(start) {
            if cell.width == 0 {
                continue;
            }
            if uncertain {
                self.cup(y, x as u16);
                uncertain = false;
            }
            self.set_link(cell.link.as_deref());
            self.set_pen(cell.style);
            if cell.text.is_empty() {
                self.out.push(b' ');
            } else {
                self.out.extend_from_slice(cell.text.as_bytes());
                // The client's width table may disagree: put the cursor where it belongs.
                uncertain = !cell.text.is_ascii();
            }
        }
        old[start..written].clone_from_slice(&new[start..written]);
        if end > tail {
            if uncertain {
                self.cup(y, written as u16);
            }
            self.set_link(None);
            self.set_pen(new[cols - 1].style.erased());
            self.out.extend_from_slice(b"\x1b[K");
            old[written..].clone_from_slice(&new[written..]);
        }
        // Writing over half of a wide character clears its other half on the client.
        if start > 0 && old[start - 1].width == 2 && new[start].width != 0 {
            old[start - 1] = Cell::blank(old[start - 1].style.bg);
        }
        if end < cols && old[end].width == 0 && end > 0 && new[end - 1].width != 2 {
            old[end] = Cell::blank(old[end].style.bg);
        }
    }

    /// Ends the diff: the cursor's position, and its visibility and shape unless the client
    /// already has them (`sent`, the screen an incremental diff starts from), and the default
    /// pen. They would be 11 bytes of every diff, a third of a scrolled line's overhead.
    fn finish(&mut self, cur: &Screen, sent: Option<&Screen>) {
        self.reset_pen();
        self.cup(cur.cursor.y, cur.cursor.x);
        if sent.is_none_or(|s| s.cursor.visible != cur.cursor.visible) {
            self.out.extend_from_slice(if cur.cursor.visible {
                b"\x1b[?25h"
            } else {
                b"\x1b[?25l"
            });
        }
        if sent.is_none_or(|s| s.cursor.decscusr() != cur.cursor.decscusr()) {
            let _ = write!(self.out, "\x1b[{} q", cur.cursor.decscusr());
        }
    }
}

fn sgr_color(o: &mut Vec<u8>, color: Color, base: u8, bright: u8, extended: u8) {
    let _ = match color {
        Color::Default => Ok(()),
        Color::Palette(n) if n < 8 && base != 0 => write!(o, ";{}", base + n),
        Color::Palette(n) if n < 16 && base != 0 => write!(o, ";{}", bright + n - 8),
        Color::Palette(n) => write!(o, ";{extended};5;{n}"),
        Color::Rgb(r, g, b) => write!(o, ";{extended};2;{r};{g};{b}"),
    };
}
