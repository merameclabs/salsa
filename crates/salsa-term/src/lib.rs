//! Salsa's authoritative terminal: a safe wrapper over libghostty-vt (`docs/design/terminal.md`).
//!
//! The adapter feeds raw PTY output into a [`Terminal`], takes [`Screen`] snapshots, and sends
//! each viewer a diff in the restricted VT subset ([`encode`]) against the screen it was last
//! sent. Around the engine:
//! - a scanner ([`scan`]) runs over every byte in lockstep with it, splitting feeds so that
//!   Salsa answers the queries the engine drops ([`query`]), in stream order, and keeps the
//!   pinned modes off;
//! - the side-effect policy ([`policy`]) decides clipboard writes and links, and reports what
//!   the program tried;
//! - keys, mouse events, focus changes and pastes are encoded from the engine's live state
//!   ([`input`]);
//! - the program's colour changes (OSC 4, 10 and 11) are resolved into the cells of every
//!   snapshot and history line, as RGB, because the browser's emulator can't apply them
//!   ([`Terminal::snapshot`]).
//!
//! libghostty-vt's handles are `!Send`, so a [`Terminal`] lives on one thread.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use smol_str::SmolStr;

use libghostty_vt::TerminalOptions;
use libghostty_vt::render::{
    CellIterator, CursorVisualStyle, Dirty, RenderState, RowIterator, Snapshot,
};
use libghostty_vt::screen::{CellContentTag, CellWide, TrackedGridRef};
use libghostty_vt::style::{RgbColor, StyleColor, Underline as GhosttyUnderline};
use libghostty_vt::terminal::{Mode, Point, PointCoordinate, PointSpace};

pub mod differential;
pub mod encode;
mod input;
pub mod policy;
mod query;
pub mod scan;
pub mod terminfo;

pub use encode::{Encoded, encode_diff};
pub use input::{KeyAction, KeyEvent, MouseEvent, sanitize_paste};
pub use policy::{Policy, PolicyEvent, link_verdict};
pub use salsa_proto::terminal::{Appearance, DEFAULT_THEME, Modes, MouseAction, MouseButton};
pub use scan::Kind;

/// The default number of scrollback lines the engine keeps.
pub const DEFAULT_SCROLLBACK: usize = 1000;

/// Errors from the engine. libghostty-vt reports few, and none that a caller can fix.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("terminal engine: {0}")]
    Engine(#[from] libghostty_vt::Error),
    #[error("invalid terminal size {0}x{1}")]
    Size(u16, u16),
}

pub type Result<T> = std::result::Result<T, Error>;

/// A colour as SGR can express it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Color {
    #[default]
    Default,
    Palette(u8),
    Rgb(u8, u8, u8),
}

/// Underline styles (`SGR 4:x`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

/// A cell's rendition: colours and attributes.
#[expect(
    clippy::struct_excessive_bools,
    reason = "SGR attributes are independent flags"
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub underline_color: Color,
    pub underline: Underline,
    pub bold: bool,
    pub faint: bool,
    pub italic: bool,
    pub blink: bool,
    pub inverse: bool,
    pub invisible: bool,
    pub strikethrough: bool,
    pub overline: bool,
}

impl Style {
    /// The style an erase (`EL`, `ED`) leaves behind: only the background survives.
    #[must_use]
    pub fn erased(self) -> Style {
        Style {
            bg: self.bg,
            ..Style::default()
        }
    }
}

/// One cell of a [`Screen`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    /// The grapheme; empty for a blank cell or the spacer half of a wide character. Inline up to
    /// 23 bytes, so reading a cell allocates nothing.
    pub text: SmolStr,
    /// 1, 2 for a wide character, or 0 for the spacer that follows one.
    pub width: u8,
    pub style: Style,
    /// The OSC 8 hyperlink (http or https only), if any.
    pub link: Option<Box<str>>,
}

impl Cell {
    /// A blank cell with the given background.
    #[must_use]
    pub fn blank(bg: Color) -> Cell {
        Cell {
            text: "".into(),
            width: 1,
            style: Style {
                bg,
                ..Style::default()
            },
            link: None,
        }
    }

    /// True for a narrow cell without text, attributes other than the background, or a link.
    /// An erase produces exactly these.
    #[must_use]
    pub fn is_blank(&self) -> bool {
        self.width == 1
            && self.text.is_empty()
            && self.link.is_none()
            && self.style.erased() == self.style
    }

    /// Whether the cell shows the same thing as `other`. A blank cell and a space with the same
    /// style look alike, so they compare equal here.
    #[must_use]
    pub fn same_as(&self, other: &Cell) -> bool {
        fn text(c: &Cell) -> &str {
            if &*c.text == " " { "" } else { &c.text }
        }
        self.width == other.width
            && self.style == other.style
            && self.link == other.link
            && text(self) == text(other)
    }
}

/// The cursor's shape (`DECSCUSR`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Bar,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub x: u16,
    pub y: u16,
    pub visible: bool,
    pub shape: CursorShape,
    pub blinking: bool,
}

impl Cursor {
    /// The `DECSCUSR` parameter for this shape and blink state.
    #[must_use]
    pub fn decscusr(&self) -> u8 {
        let base = match self.shape {
            CursorShape::Block => 1,
            CursorShape::Underline => 3,
            CursorShape::Bar => 5,
        };
        if self.blinking { base } else { base + 1 }
    }
}

/// The cursor's shape and blink state in a render snapshot.
pub(crate) fn cursor_style(snap: &Snapshot<'_, '_>) -> Result<(CursorShape, bool)> {
    let shape = match snap.cursor_visual_style()? {
        CursorVisualStyle::Bar => CursorShape::Bar,
        CursorVisualStyle::Underline => CursorShape::Underline,
        _ => CursorShape::Block,
    };
    Ok((shape, snap.cursor_blinking()?))
}

/// A snapshot of the active screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Screen {
    pub cols: u16,
    pub rows: u16,
    /// `rows` rows of `cols` cells. A row that didn't change between two snapshots of a terminal
    /// is shared by them: a snapshot copies only the rows that changed, and comparing a shared
    /// row is one pointer comparison ([`Screen::same_row`]).
    pub(crate) lines: Vec<Arc<[Cell]>>,
    pub cursor: Cursor,
    pub alt_screen: bool,
    pub title: String,
    /// Lines that have scrolled off the top of the primary screen, ever. Monotonic.
    pub scrolled: u64,
    /// The current foreground, background and cursor colours, `0xRRGGBB`: the session's theme,
    /// or what the program set with OSC 10, 11 and 12.
    pub colors: [u32; 3],
}

impl Screen {
    /// An empty screen: what a client has before its first diff.
    #[must_use]
    pub fn empty(cols: u16, rows: u16) -> Screen {
        Screen {
            cols,
            rows,
            lines: vec![blank_row(cols); usize::from(rows)],
            cursor: Cursor {
                visible: true,
                ..Cursor::default()
            },
            alt_screen: false,
            title: String::new(),
            scrolled: 0,
            colors: [DEFAULT_THEME[0], DEFAULT_THEME[1], DEFAULT_THEME[2]],
        }
    }

    #[must_use]
    pub fn row(&self, y: u16) -> &[Cell] {
        &self.lines[usize::from(y)]
    }

    /// Row `y`, to change: a row shared with another screen is copied first.
    pub fn row_mut(&mut self, y: u16) -> &mut [Cell] {
        Arc::make_mut(&mut self.lines[usize::from(y)])
    }

    /// Every cell, row by row.
    pub fn cells(&self) -> impl Iterator<Item = &Cell> {
        self.lines.iter().flat_map(|row| row.iter())
    }

    /// Whether row `y` holds the same cells here and in `other` (whose size must be this one's).
    /// A row the two share answers without reading its cells.
    #[must_use]
    pub fn same_row(&self, other: &Screen, y: u16) -> bool {
        let (a, b) = (&self.lines[usize::from(y)], &other.lines[usize::from(y)]);
        Arc::ptr_eq(a, b) || a == b
    }

    /// Whether the two screens are the same size and hold the same cells.
    #[must_use]
    pub fn same_cells(&self, other: &Screen) -> bool {
        (self.cols, self.rows) == (other.cols, other.rows)
            && (0..self.rows).all(|y| self.same_row(other, y))
    }

    /// The text of each row, right-trimmed (the dev snapshot endpoint's `lines`).
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        (0..self.rows).map(|y| row_text(self.row(y))).collect()
    }

    /// The number of cells whose content or style differs from `other`'s (both must have the
    /// same size; otherwise every cell counts).
    #[must_use]
    pub fn divergent_cells(&self, other: &Screen) -> usize {
        if self.cols != other.cols || self.rows != other.rows {
            let len = |s: &Screen| usize::from(s.cols) * usize::from(s.rows);
            return len(self).max(len(other));
        }
        self.lines
            .iter()
            .zip(&other.lines)
            .filter(|(a, b)| !Arc::ptr_eq(a, b))
            .map(|(a, b)| divergent_in_row(a, b))
            .sum()
    }
}

/// A row of `cols` blank cells.
pub(crate) fn blank_row(cols: u16) -> Arc<[Cell]> {
    vec![Cell::blank(Color::Default); usize::from(cols)].into()
}

/// The cells of a row whose content or style differs from the other's, cell by cell.
pub(crate) fn divergent_in_row(a: &[Cell], b: &[Cell]) -> usize {
    a.iter().zip(b).filter(|(a, b)| !a.same_as(b)).count()
}

/// A row's text, right-trimmed. Blank cells read as spaces and wide-character spacers as nothing.
#[must_use]
pub fn row_text(cells: &[Cell]) -> String {
    let mut line = String::new();
    for cell in cells {
        match (cell.width, cell.text.is_empty()) {
            (0, _) => {}
            (_, true) => line.push(' '),
            (_, false) => line.push_str(&cell.text),
        }
    }
    line.truncate(line.trim_end_matches(' ').len());
    line
}

type Engine = libghostty_vt::Terminal<'static, 'static>;

/// The authoritative terminal engine.
pub struct Terminal {
    engine: Engine,
    render: RenderState<'static>,
    row_iter: RowIterator<'static>,
    cell_iter: CellIterator<'static>,
    /// What the engine's callbacks share with us: responses, appearance, policy decisions.
    shared: Rc<RefCell<query::Shared>>,
    /// Pins the primary screen's top active row, so that feeding can count lines scrolled off.
    anchor: Option<TrackedGridRef>,
    scrolled: u64,
    scanner: scan::Scanner,
    encoders: input::Encoders,
    /// The session's geometry. A program can't change it (DECCOLM is pinned off).
    size: (u16, u16),
    /// Policy decisions since the last [`Terminal::take_policy_events`].
    events: Vec<PolicyEvent>,
    /// Times the engine's size had to be put back.
    pub resized_back: u64,
    /// Grapheme clustering (mode 2027) is held off; see [`Terminal::set_grapheme_clustering_pinned`].
    clustering_pinned: bool,
    /// The active screen's rows as the last snapshot read them, before the colour overrides;
    /// empty until the first snapshot.
    read_lines: Vec<Arc<[Cell]>>,
    /// The last snapshot's rows with the colour overrides resolved, when it had any.
    resolved: Option<Resolved>,
}

/// Rows with the colour overrides resolved: `rows[y]` is `from[y]` under `overrides`. A snapshot
/// whose overrides are the same reuses `rows[y]` while its row `y` is still `from[y]`.
struct Resolved {
    overrides: Overrides,
    from: Vec<Arc<[Cell]>>,
    rows: Vec<Arc<[Cell]>>,
}

impl std::fmt::Debug for Terminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Terminal")
            .field("scrolled", &self.scrolled)
            .finish_non_exhaustive()
    }
}

/// The modes Salsa keeps off: allow 80⇄132 (40) and grapheme clustering (2027).
pub(crate) const PINNED: [Mode; 2] = [Mode::ENABLE_MODE3, Mode::GRAPHEME_CLUSTER];

/// The most line-moving bytes (LF, VT, FF, ESC) fed between scroll counts. Scrollback holds
/// more lines than this, so the anchor row can't be pruned between two counts by line feeds.
const FEED_SPLIT: usize = 256;

impl Terminal {
    /// A terminal of `cols × rows` that keeps `scrollback_lines` of history, with the default
    /// appearance and policy.
    pub fn new(cols: u16, rows: u16, scrollback_lines: usize) -> Result<Terminal> {
        Terminal::with(
            cols,
            rows,
            scrollback_lines,
            Appearance::default(),
            Policy::default(),
        )
    }

    /// A terminal with the browser's appearance and the session's side-effect policy.
    pub fn with(
        cols: u16,
        rows: u16,
        scrollback_lines: usize,
        appearance: Appearance,
        policy: Policy,
    ) -> Result<Terminal> {
        if cols == 0 || rows == 0 {
            return Err(Error::Size(cols, rows));
        }
        let mut engine = Engine::new(TerminalOptions {
            cols,
            rows,
            max_scrollback: scrollback_lines,
        })?;
        let shared = Rc::new(RefCell::new(query::Shared {
            appearance,
            policy,
            ..query::Shared::default()
        }));
        query::install(&mut engine, &shared)?;
        query::apply_theme(&mut engine, &appearance.theme)?;
        // The browser has no glyph glossary, and APC payloads (kitty graphics, compiled out)
        // are bounded.
        engine.set_glyph_protocol_enabled(false)?;
        engine.set_apc_max_bytes(Some(65536))?;
        for mode in PINNED {
            engine.set_mode(mode, false)?;
        }
        let mut scanner = scan::Scanner::default();
        scanner.link_schemes = shared.borrow().policy.hyperlink_schemes.clone();
        let mut term = Terminal {
            engine,
            render: RenderState::new()?,
            row_iter: RowIterator::new()?,
            cell_iter: CellIterator::new()?,
            shared,
            anchor: None,
            scrolled: 0,
            scanner,
            encoders: input::Encoders::new()?,
            size: (cols, rows),
            events: Vec::new(),
            resized_back: 0,
            clustering_pinned: true,
            read_lines: Vec::new(),
            resolved: None,
        };
        term.reanchor()?;
        Ok(term)
    }

    /// Interprets PTY output. The scanner splits it after each query Salsa answers (which is
    /// answered there, after the engine's own replies to what came before) and after anything
    /// that may set a pinned mode (which is reset there).
    pub fn feed(&mut self, data: &[u8]) -> Result<()> {
        let mut rest = data;
        while !rest.is_empty() {
            let mut moves = 0;
            let mut end = rest.len();
            for (i, b) in rest.iter().enumerate() {
                if matches!(b, b'\n' | 0x0b | 0x0c | 0x1b) {
                    moves += 1;
                    if moves == FEED_SPLIT {
                        end = i + 1;
                        break;
                    }
                }
            }
            let mut piece = &rest[..end];
            while !piece.is_empty() {
                let (n, split) = self.scanner.scan(piece);
                self.engine.vt_write(&piece[..n]);
                match split {
                    Some(scan::Split::Query(query)) => self.answer(&query),
                    Some(scan::Split::Pinned) => self.reset_pinned()?,
                    Some(scan::Split::Reset) => {
                        self.reset_pinned()?;
                        // RIS dropped the history and the anchor's row with it: that isn't
                        // lines scrolling off.
                        self.reanchor()?;
                    }
                    None => {}
                }
                piece = &piece[n..];
            }
            self.reset_pinned()?;
            self.count_scrolled()?;
            rest = &rest[end..];
        }
        // A safety net: the engine stays at the session's geometry.
        if (self.cols(), self.rows()) != self.size {
            self.resized_back += 1;
            let (cols, rows) = self.size;
            self.resize(cols, rows)?;
        }
        self.collect_detections();
        Ok(())
    }

    /// Turns the pinned modes off if the engine has turned one on.
    ///
    /// Grapheme clustering (mode 2027) stays off, here and in the browser (which turns it off
    /// in its own emulator), so both lay out ZWJ sequences, flags and VS16 emoji the same way:
    /// with it on, a cluster written out of order can't be reproduced in the restricted subset.
    /// Mode 40 (allow 80⇄132) stays off, so DECCOLM never resizes or clears the screen, as in
    /// xterm with `c132` off and the Ghostty app's defaults.
    fn reset_pinned(&mut self) -> Result<()> {
        for mode in PINNED {
            if mode == Mode::GRAPHEME_CLUSTER && !self.clustering_pinned {
                continue;
            }
            if self.engine.mode(mode)? {
                self.engine.set_mode(mode, false)?;
            }
        }
        Ok(())
    }

    /// Whether grapheme clustering (mode 2027) stays pinned off: `true` by default, and in every
    /// session. Unpinning it lets a program turn it on; it exists only for the differential
    /// fuzz's measurement of the alternative.
    pub fn set_grapheme_clustering_pinned(&mut self, pinned: bool) -> Result<()> {
        self.clustering_pinned = pinned;
        self.reset_pinned()
    }

    /// Turns what the scanner saw into policy events: always blocked.
    fn collect_detections(&mut self) {
        for d in self.scanner.take_detected() {
            self.events.push(PolicyEvent {
                kind: d.kind,
                allowed: false,
                detail: d.detail,
                bytes: d.bytes,
            });
        }
    }

    /// Policy decisions since the last call: clipboard writes, and the side effects the
    /// scanner saw (always blocked).
    pub fn take_policy_events(&mut self) -> Vec<PolicyEvent> {
        let mut events = std::mem::take(&mut self.shared.borrow_mut().events);
        events.append(&mut self.events);
        events
    }

    /// Clipboard writes the policy allowed since the last call, for the controller.
    pub fn take_clipboard(&mut self) -> Vec<String> {
        std::mem::take(&mut self.shared.borrow_mut().clipboard)
    }

    /// Whether `CSI ? 2026 h` (synchronized output) was seen since the last call.
    pub fn take_sync_started(&mut self) -> bool {
        self.scanner.take_sync_on()
    }

    /// Whether synchronized output (mode 2026) is on.
    #[must_use]
    pub fn sync_output(&self) -> bool {
        self.mode(Mode::SYNC_OUTPUT)
    }

    /// The window title, as the engine has it.
    #[must_use]
    pub fn title(&self) -> String {
        self.engine.title().unwrap_or_default().to_owned()
    }

    /// The title the scanner expects the engine to have.
    #[must_use]
    pub fn scanned_title(&self) -> &str {
        &self.scanner.title
    }

    /// The session's appearance.
    #[must_use]
    pub fn appearance(&self) -> Appearance {
        self.shared.borrow().appearance
    }

    /// Applies a new appearance at once. If it changes the colour scheme while the program set
    /// mode 2031, the new scheme is reported to it (`CSI ? 997 ; 1|2 n`).
    pub fn set_appearance(&mut self, appearance: Appearance) -> Result<()> {
        let old = self.appearance();
        query::apply_theme(&mut self.engine, &appearance.theme)?;
        self.shared.borrow_mut().appearance = appearance;
        let dark = query::is_dark(appearance.theme[1]);
        if dark != query::is_dark(old.theme[1]) && self.mode(Mode::COLOR_SCHEME_REPORT) {
            let report: &[u8] = if dark {
                b"\x1b[?997;1n"
            } else {
                b"\x1b[?997;2n"
            };
            self.shared.borrow_mut().responses.extend_from_slice(report);
        }
        Ok(())
    }

    /// Whether a mode is set (false if the engine doesn't know it).
    #[must_use]
    pub fn mode(&self, mode: Mode) -> bool {
        self.engine.mode(mode).unwrap_or(false)
    }

    /// Whether DEC mode `n` is set.
    #[must_use]
    pub fn dec_mode(&self, n: u16) -> bool {
        self.mode(Mode::new(n, libghostty_vt::terminal::ModeKind::Dec))
    }

    /// The modes the browser's input depends on: only a hint for how much
    /// input to send, as the engine's encoders decide the bytes. `mouse` is 0 if the program
    /// tracks no mouse as the engine's mouse encoder sees it, else the highest set of 1003 (4),
    /// 1002 (3), 1000 (2) and 9 (1). `releases` is the kitty keyboard flags' report-event-types:
    /// only then does a key's release produce bytes, so only then does the browser send one.
    pub fn modes(&mut self) -> Modes {
        let level = [
            (Mode::ANY_MOUSE, 4),
            (Mode::BUTTON_MOUSE, 3),
            (Mode::NORMAL_MOUSE, 2),
            (Mode::X10_MOUSE, 1),
        ]
        .into_iter()
        .find(|(m, _)| self.mode(*m))
        .map_or(0, |(_, level)| level);
        let mouse = if level > 0 && self.mouse_tracking() {
            level
        } else {
            0
        };
        Modes {
            mouse,
            focus: self.mode(Mode::FOCUS_EVENT),
            alt_scroll: self.alt_screen() && self.mode(Mode::ALT_SCROLL) && mouse == 0,
            releases: self.releases(),
        }
    }

    /// Whether the program asked for key releases (the kitty keyboard protocol's event types).
    fn releases(&self) -> bool {
        self.engine
            .kitty_keyboard_flags()
            .is_ok_and(|f| f.contains(libghostty_vt::key::KittyKeyFlags::REPORT_EVENTS))
    }

    /// Resizes the screen: the session's new geometry. The primary screen reflows.
    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<()> {
        if cols == 0 || rows == 0 {
            return Err(Error::Size(cols, rows));
        }
        self.count_scrolled()?;
        self.engine.resize(cols, rows, 0, 0)?;
        self.size = (cols, rows);
        self.reanchor()
    }

    #[must_use]
    pub fn cols(&self) -> u16 {
        self.engine.cols().unwrap_or(1)
    }

    #[must_use]
    pub fn rows(&self) -> u16 {
        self.engine.rows().unwrap_or(1)
    }

    /// Bytes for the PTY (query replies, the engine's and Salsa's, in stream order), since the
    /// last call.
    pub fn take_responses(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.shared.borrow_mut().responses)
    }

    /// Whether the alternate screen is active.
    #[must_use]
    pub fn alt_screen(&self) -> bool {
        self.engine
            .active_screen()
            .is_ok_and(|s| s == libghostty_vt::screen::Screen::Alternate)
    }

    /// Whether active row `y` ends where the terminal wrapped its line: the next row goes on
    /// with it. False for a row that isn't there.
    #[must_use]
    pub fn wrapped(&self, y: u16) -> bool {
        let point = Point::Active(PointCoordinate {
            x: 0,
            y: u32::from(y),
        });
        (self.engine.grid_ref(point))
            .and_then(|grid| grid.row())
            .and_then(|row| row.is_wrapped())
            .unwrap_or(false)
    }

    /// A snapshot of the active screen. Only the rows the render state marks dirty are read
    /// from the engine; the others are the previous snapshot's.
    pub fn snapshot(&mut self) -> Result<Screen> {
        self.count_scrolled()?;
        let cols = self.engine.cols()?;
        let rows = self.engine.rows()?;
        let width = usize::from(cols);
        let alt_screen = self.alt_screen();
        // Taken out while it is rebuilt: if reading fails, the next snapshot reads every row.
        let mut lines = std::mem::take(&mut self.read_lines);
        // The rows read anew: (y, cells, whether the row has a hyperlink).
        let mut fresh = Vec::new();
        let (cursor_shape, blinking) = {
            let snap = self.render.update(&self.engine)?;
            let (shape, blinking) = cursor_style(&snap)?;
            let reuse = lines.len() == usize::from(rows)
                && lines.iter().all(|line| line.len() == width)
                && snap.dirty()? != Dirty::Full;
            if !reuse {
                lines.clear();
                lines.resize(usize::from(rows), blank_row(cols));
            }
            let mut row_it = self.row_iter.update(&snap)?;
            let mut y = 0u16;
            while let Some(row) = row_it.next() {
                if y == rows {
                    break;
                }
                if reuse && !row.dirty()? {
                    y += 1;
                    continue;
                }
                let has_link = row.raw_row()?.has_hyperlink()?;
                let mut line = Vec::with_capacity(width);
                let mut cell_it = self.cell_iter.update(row)?;
                while let Some(c) = cell_it.next() {
                    let raw = c.raw_cell()?;
                    line.push(convert_cell(
                        raw,
                        || c.style(),
                        |tag| {
                            Ok(match tag {
                                CellContentTag::CodepointGrapheme => grapheme(c.graphemes()?),
                                _ => grapheme(char::from_u32(raw.codepoint()?)),
                            })
                        },
                    )?);
                }
                line.resize(width, Cell::blank(Color::Default));
                normalize_row(&mut line);
                fresh.push((y, line, has_link));
                row.set_dirty(false)?;
                y += 1;
            }
            snap.set_dirty(Dirty::Clean)?;
            (shape, blinking)
        };
        for (y, mut line, has_link) in fresh {
            if has_link {
                self.read_links(&mut line, y)?;
            }
            lines[usize::from(y)] = line.into();
        }
        self.read_lines.clone_from(&lines);
        let overrides = self.overrides()?;
        if overrides.is_empty() {
            self.resolved = None;
        } else {
            let prev = self
                .resolved
                .take()
                .filter(|r| r.overrides == overrides && r.from.len() == lines.len());
            let rows: Vec<Arc<[Cell]>> = lines
                .iter()
                .enumerate()
                .map(|(y, line)| match &prev {
                    Some(p) if Arc::ptr_eq(&p.from[y], line) => Arc::clone(&p.rows[y]),
                    _ => {
                        let mut cells = line.to_vec();
                        for cell in &mut cells {
                            overrides.resolve(cell);
                        }
                        cells.into()
                    }
                })
                .collect();
            self.resolved = Some(Resolved {
                overrides,
                from: std::mem::replace(&mut lines, rows.clone()),
                rows,
            });
        }
        Ok(Screen {
            cols,
            rows,
            lines,
            cursor: Cursor {
                x: self.engine.cursor_x()?.min(cols - 1),
                y: self.engine.cursor_y()?.min(rows - 1),
                visible: self.engine.is_cursor_visible()?,
                shape: cursor_shape,
                blinking,
            },
            alt_screen,
            title: self.engine.title().unwrap_or_default().to_owned(),
            scrolled: self.scrolled,
            colors: self.colors(),
        })
    }

    /// The current foreground, background and cursor colours, `0xRRGGBB` ([`Screen::colors`]).
    /// The cursor is the theme's when the engine has none.
    #[must_use]
    pub fn colors(&self) -> [u32; 3] {
        let theme = self.appearance().theme;
        let pick = |c: libghostty_vt::error::Result<Option<RgbColor>>, default: u32| {
            c.ok().flatten().map_or(default, rgb_u32)
        };
        [
            pick(self.engine.fg_color(), theme[0]),
            pick(self.engine.bg_color(), theme[1]),
            pick(self.engine.cursor_color(), theme[2]),
        ]
    }

    /// The current 256-colour palette, each `0xRRGGBB`: the theme's 0–15 and the engine's
    /// defaults above, with the program's OSC 4 changes.
    #[must_use]
    pub fn palette(&self) -> [u32; 256] {
        let mut out = [0; 256];
        if let Ok(palette) = self.engine.color_palette() {
            for (slot, c) in out.iter_mut().zip(palette.0) {
                *slot = rgb_u32(c);
            }
        }
        out
    }

    /// What the program changed of the session's colours: the palette entries (OSC 4) and the
    /// default foreground (OSC 10) and background (OSC 11) that differ from the defaults.
    fn overrides(&self) -> Result<Overrides> {
        let rgb = |c: RgbColor| Color::Rgb(c.r, c.g, c.b);
        let changed = |cur: Option<RgbColor>, default: Option<RgbColor>| {
            cur.filter(|&c| Some(c) != default).map(rgb)
        };
        let (cur, default) = (
            self.engine.color_palette()?,
            self.engine.default_color_palette()?,
        );
        // Every snapshot and history line asks, and a program rarely changes the palette: the
        // two are compared whole first, as bytes, and entry by entry only when they differ.
        let bytes = |p: &[RgbColor; 256]| {
            let mut out = [0u8; 768];
            for (rgb, c) in out.as_chunks_mut::<3>().0.iter_mut().zip(p) {
                *rgb = [c.r, c.g, c.b];
            }
            out
        };
        let palette = (bytes(&cur.0) != bytes(&default.0)).then(|| {
            let mut palette = Box::new([None; 256]);
            for ((slot, c), d) in palette.iter_mut().zip(cur.0).zip(default.0) {
                if c != d {
                    *slot = Some(rgb(c));
                }
            }
            palette
        });
        Ok(Overrides {
            fg: changed(self.engine.fg_color()?, self.engine.default_fg_color()?),
            bg: changed(self.engine.bg_color()?, self.engine.default_bg_color()?),
            palette,
        })
    }

    /// Fills in the hyperlinks of active row `y`: only those the policy lets reach a browser.
    fn read_links(&self, row: &mut [Cell], y: u16) -> Result<()> {
        let schemes = self.shared.borrow().policy.hyperlink_schemes.clone();
        let mut buf = vec![0u8; 2048];
        for (x, cell) in row.iter_mut().enumerate() {
            let point = Point::Active(PointCoordinate {
                x: x as u16,
                y: u32::from(y),
            });
            let grid = self.engine.grid_ref(point)?;
            if !grid.cell()?.has_hyperlink()? {
                continue;
            }
            let len = match grid.hyperlink_uri(&mut buf) {
                Ok(len) => len,
                Err(libghostty_vt::Error::OutOfSpace { required }) => {
                    buf.resize(required, 0);
                    grid.hyperlink_uri(&mut buf)?
                }
                Err(e) => return Err(e.into()),
            };
            cell.link = std::str::from_utf8(&buf[..len])
                .ok()
                .filter(|uri| link_verdict(uri, &schemes).is_ok())
                .map(Into::into);
        }
        Ok(())
    }

    /// The number of lines in the active screen's history.
    #[must_use]
    pub fn history_len(&self) -> usize {
        self.engine.scrollback_rows().unwrap_or(0)
    }

    /// Lines that have scrolled off the top of the primary screen so far (`Screen::scrolled` of
    /// a snapshot taken now).
    #[must_use]
    pub fn scrolled(&self) -> u64 {
        self.scrolled
    }

    /// A screen between `sent` and `cur` (a snapshot taken now) for a client that is more lines
    /// behind than one diff delivers (the cap of 2 × rows): the primary screen as it
    /// stood 2 × rows lines after `sent`, rebuilt from history, so that a diff to it skips no
    /// line. `None` if one diff reaches `cur` without skipping, if the two screens don't share
    /// a primary screen and size, or if the history no longer holds every line `sent` hasn't
    /// scrolled into the client's scrollback (a flood: skip them).
    #[must_use]
    pub fn catch_up(&self, sent: &Screen, cur: &Screen) -> Option<Screen> {
        if sent.alt_screen
            || cur.alt_screen
            || self.alt_screen()
            || (sent.cols, sent.rows) != (cur.cols, cur.rows)
        {
            return None;
        }
        let rows = u64::from(cur.rows);
        if cur.scrolled.saturating_sub(sent.scrolled) <= 2 * rows
            || self.scrolled.checked_sub(sent.scrolled)? > self.history_len() as u64
        {
            return None;
        }
        let scrolled = sent.scrolled + 2 * rows;
        let history_line = self.history_lines();
        let mut lines = Vec::with_capacity(usize::from(cur.rows));
        for y in 0..cur.rows {
            let line = scrolled + u64::from(y);
            lines.push(match line.checked_sub(cur.scrolled) {
                Some(cur_y) => Arc::clone(cur.lines.get(usize::try_from(cur_y).ok()?)?),
                None => history_line(usize::try_from(self.scrolled - line).ok()?)?.into(),
            });
        }
        Some(Screen {
            cols: cur.cols,
            rows: cur.rows,
            lines,
            cursor: cur.cursor,
            alt_screen: cur.alt_screen,
            title: cur.title.clone(),
            scrolled,
            colors: cur.colors,
        })
    }

    /// Line `n` of the primary screen's history, counting up from the newest (`n = 1` is the line
    /// just above the top row), padded or clipped to the current width. `None` if the history
    /// doesn't reach that far or the alternate screen is active.
    #[must_use]
    pub fn history_line(&self, n: usize) -> Option<Vec<Cell>> {
        self.history_lines()(n)
    }

    /// Reads lines as [`Terminal::history_line`] does, with the colour overrides read once: for
    /// many lines read with no feed between them.
    pub fn history_lines(&self) -> impl Fn(usize) -> Option<Vec<Cell>> + '_ {
        let overrides = self.overrides().ok();
        move |n| self.read_history_line(n, overrides.as_ref()?)
    }

    fn read_history_line(&self, n: usize, overrides: &Overrides) -> Option<Vec<Cell>> {
        if n == 0 || self.alt_screen() {
            return None;
        }
        let history = self.engine.scrollback_rows().ok()?;
        let y = u32::try_from(history.checked_sub(n)?).ok()?;
        let cols = self.engine.cols().ok()?;
        let mut cells = Vec::with_capacity(usize::from(cols));
        let mut x = 0u16;
        while x < cols {
            let grid = self
                .engine
                .grid_ref(Point::History(PointCoordinate { x, y }))
                .ok()?;
            let cell = convert_cell(
                grid.cell().ok()?,
                || grid.style(),
                |_| {
                    let mut buf = ['\0'; 16];
                    let len = grid.graphemes(&mut buf).unwrap_or(0);
                    Ok(grapheme(buf[..len].iter().copied()))
                },
            );
            let mut cell = cell.ok()?;
            overrides.resolve(&mut cell);
            cells.push(cell);
            x += 1;
        }
        normalize_row(&mut cells);
        Some(cells)
    }

    /// Adds the lines that scrolled off the primary screen since the anchor was set, and moves
    /// the anchor back to the top row.
    fn count_scrolled(&mut self) -> Result<()> {
        if self.alt_screen() {
            // The anchor stays on the primary screen, which doesn't scroll meanwhile.
            return Ok(());
        }
        let history = self.engine.scrollback_rows()? as u64;
        match self
            .anchor
            .as_ref()
            .and_then(|a| a.point(PointSpace::Screen).ok().flatten())
        {
            // Still on the top row: nothing scrolled, and the anchor stays.
            Some(point) if u64::from(point.y) == history => return Ok(()),
            Some(point) => self.scrolled += history.saturating_sub(u64::from(point.y)),
            // The anchor row was pruned: more lines scrolled than the history holds.
            None => self.scrolled += history + u64::from(self.engine.rows()?),
        }
        self.reanchor()
    }

    fn reanchor(&mut self) -> Result<()> {
        if !self.alt_screen() {
            self.anchor = Some(
                self.engine
                    .track_grid_ref(Point::Active(PointCoordinate { x: 0, y: 0 }))?,
            );
        }
        Ok(())
    }
}

/// The program's changes to the session's colours, resolved into cells.
/// ghostty-web can't apply OSC 4, 10 or 11, so a cell whose colour the program changed is sent
/// as RGB; an unchanged colour keeps its indexed or default form, so the diff doesn't grow.
#[derive(PartialEq)]
struct Overrides {
    /// The foreground after OSC 10, if it differs from the theme's.
    fg: Option<Color>,
    /// The background after OSC 11, if it differs from the theme's.
    bg: Option<Color>,
    /// Each palette entry the program changed (OSC 4).
    /// `None` when the program changed none.
    palette: Option<Box<[Option<Color>; 256]>>,
}

impl Overrides {
    fn is_empty(&self) -> bool {
        self.fg.is_none() && self.bg.is_none() && self.palette.is_none()
    }

    /// Resolves a cell's colours: a changed palette entry becomes its RGB, whether foreground,
    /// background or underline colour, and a default foreground or background becomes the
    /// program's. A default underline colour stays default (it follows the foreground). A blank
    /// cell's foreground shows nowhere, so it stays default and the cell stays blank: an erase.
    fn resolve(&self, cell: &mut Cell) {
        let blank = cell.is_blank();
        let style = &mut cell.style;
        style.bg = self.color(style.bg, self.bg);
        style.underline_color = self.color(style.underline_color, None);
        if !blank {
            style.fg = self.color(style.fg, self.fg);
        }
    }

    fn color(&self, color: Color, default: Option<Color>) -> Color {
        match color {
            Color::Default => default.unwrap_or(color),
            Color::Palette(n) => self
                .palette
                .as_ref()
                .and_then(|p| p[usize::from(n)])
                .unwrap_or(color),
            Color::Rgb(..) => color,
        }
    }
}

fn rgb_u32(c: RgbColor) -> u32 {
    u32::from(c.r) << 16 | u32::from(c.g) << 8 | u32::from(c.b)
}

/// An engine cell without its hyperlink. Cells that hold only a background colour have no text;
/// `text` reads the others' codepoints. `style` reads the cell's style, which a cell without
/// styling (most of a screen) doesn't need.
fn convert_cell(
    raw: libghostty_vt::screen::Cell,
    style: impl FnOnce() -> libghostty_vt::error::Result<libghostty_vt::style::Style>,
    text: impl FnOnce(CellContentTag) -> libghostty_vt::error::Result<SmolStr>,
) -> libghostty_vt::error::Result<Cell> {
    let mut style = if raw.has_styling()? {
        convert_style(style()?)
    } else {
        Style::default()
    };
    let text = match raw.content_tag()? {
        CellContentTag::BgColorPalette => {
            style.bg = Color::Palette(raw.bg_color_palette()?.0);
            "".into()
        }
        CellContentTag::BgColorRgb => {
            let rgb = raw.bg_color_rgb()?;
            style.bg = Color::Rgb(rgb.r, rgb.g, rgb.b);
            "".into()
        }
        tag => text(tag)?,
    };
    Ok(Cell {
        text,
        width: cell_width(raw.wide()?),
        style,
        link: None,
    })
}

/// The snapshot's one normalization: a narrow cell in the last column keeps only its
/// first code point. A program can leave a combining mark, a ZWJ or a variation selector there
/// (after the base, the cursor waits to wrap), and the gateway's engine keeps it with the base;
/// but the browser's emulator (ghostty-web 0.4.0) can't put anything after a base in the last
/// column: it drops a variation selector, and attaches a mark to the cell before. So the screen
/// a viewer is sent, and an agent reads, is what the browser can show.
fn normalize_row(row: &mut [Cell]) {
    if let Some(last) = row.last_mut()
        && last.width == 1
        && let Some(first) = last.text.chars().next()
        && first.len_utf8() < last.text.len()
    {
        last.text = first.to_string().into();
    }
}

/// A cell's width in columns: 2 for a wide character, 0 for the spacer that follows one.
fn cell_width(wide: CellWide) -> u8 {
    match wide {
        CellWide::Wide => 2,
        CellWide::SpacerTail => 0,
        CellWide::Narrow | CellWide::SpacerHead => 1,
    }
}

/// A cell's text from its codepoints. Control characters (C0, DEL, C1) that the engine stored as
/// text become U+FFFD, so they never reach a browser.
fn grapheme(chars: impl IntoIterator<Item = char>) -> SmolStr {
    chars
        .into_iter()
        .filter(|c| *c != '\0')
        .map(|c| {
            if c.is_control() {
                char::REPLACEMENT_CHARACTER
            } else {
                c
            }
        })
        .collect()
}

fn convert_color(color: StyleColor) -> Color {
    match color {
        StyleColor::None => Color::Default,
        StyleColor::Palette(i) => Color::Palette(i.0),
        StyleColor::Rgb(c) => Color::Rgb(c.r, c.g, c.b),
    }
}

fn convert_style(s: libghostty_vt::style::Style) -> Style {
    Style {
        fg: convert_color(s.fg_color),
        bg: convert_color(s.bg_color),
        underline_color: convert_color(s.underline_color),
        underline: match s.underline {
            GhosttyUnderline::Single => Underline::Single,
            GhosttyUnderline::Double => Underline::Double,
            GhosttyUnderline::Curly => Underline::Curly,
            GhosttyUnderline::Dotted => Underline::Dotted,
            GhosttyUnderline::Dashed => Underline::Dashed,
            _ => Underline::None,
        },
        bold: s.bold,
        faint: s.faint,
        italic: s.italic,
        blink: s.blink,
        inverse: s.inverse,
        invisible: s.invisible,
        strikethrough: s.strikethrough,
        overline: s.overline,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::differential::{Rng, fuzz_stream};

    /// A snapshot that reuses clean rows equals one that reads every row, through the fuzz's
    /// streams (scrolling, the alternate screen, palette changes, hyperlinks, queries) and
    /// resizes.
    #[test]
    fn incremental_snapshot_matches_a_full_read() {
        for seed in 0..200 {
            let (mut cols, mut rows) = (40, 10);
            let mut t = Terminal::new(cols, rows, 100).unwrap();
            let stream = fuzz_stream(seed, 4096, cols, rows);
            let mut rng = Rng::new(seed);
            let mut rest = &stream[..];
            while !rest.is_empty() {
                let n = rng.range(1, 128).min(rest.len());
                t.feed(&rest[..n]).unwrap();
                t.take_responses();
                rest = &rest[n..];
                if rng.chance(3) {
                    (cols, rows) = (rng.range(20, 60) as u16, rng.range(5, 15) as u16);
                    t.resize(cols, rows).unwrap();
                }
                let incremental = t.snapshot().unwrap();
                t.read_lines.clear();
                t.resolved = None;
                assert_eq!(incremental, t.snapshot().unwrap(), "seed {seed}");
            }
        }
    }
}
