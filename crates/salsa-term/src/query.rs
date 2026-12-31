//! Queries: the gateway answers every query the engine parses, locally.
//!
//! - **The engine** answers DSR, CPR, DEC-mode DECRQM, kitty `CSI ? u`, the colour queries and
//!   `CSI 21 t` on its own. The callbacks installed here answer DA1–3, `CSI 14/16/18 t`,
//!   `CSI ? 996 n` and XTVERSION, from the session's [`Appearance`].
//! - **Salsa** answers what the engine parses but drops (DECRQSS, XTGETTCAP, ANSI-mode DECRQM)
//!   or doesn't implement (DECRQCRA): the scanner splits the feed right after each one, and
//!   [`Terminal::answer`] appends the reply to the engine's responses, in stream order.
//!
//! The callbacks also carry the clipboard half of the side-effect policy: OSC 52 writes reach
//! [`Shared::clipboard`] only if the policy allows them.

use std::cell::RefCell;
use std::io::Write as _;
use std::rc::Rc;

use libghostty_vt::fmt::{Format, Formatter, FormatterOptions};
use libghostty_vt::style::{RgbColor, StyleColor, Underline};
use libghostty_vt::terminal::{
    ClipboardLocation, ClipboardWrite, ClipboardWriteError, ColorScheme, ConformanceLevel,
    DeviceAttributeFeature, DeviceAttributes, DeviceType, Mode, ModeKind, PrimaryDeviceAttributes,
    SecondaryDeviceAttributes, SizeReportSize, TertiaryDeviceAttributes,
};

use crate::policy::{MAX_CLIPBOARD, Policy, PolicyEvent};
use crate::scan::{Kind, Query};
use crate::{Appearance, Cursor, Engine, Terminal, terminfo};

/// XTVERSION's reply: never the substring `ghostty`.
const XTVERSION: &str = concat!("salsa ", env!("CARGO_PKG_VERSION"));

/// What the engine's callbacks read and write, shared with the [`Terminal`].
#[derive(Debug, Default)]
pub(crate) struct Shared {
    /// Bytes for the PTY: query replies, in stream order.
    pub(crate) responses: Vec<u8>,
    pub(crate) appearance: Appearance,
    pub(crate) policy: Policy,
    /// Policy decisions made in callbacks (clipboard writes).
    pub(crate) events: Vec<PolicyEvent>,
    /// Clipboard writes the policy allowed, for the controller.
    pub(crate) clipboard: Vec<String>,
}

/// How the engine's reply to `CSI 21 t` starts: `OSC l title ST`.
const TITLE_REPORT: &[u8] = b"\x1b]l";
/// How the engine's replies to kitty graphics commands start: `APC G … ST`.
const KITTY_GRAPHICS_REPLY: &[u8] = b"\x1b_G";

/// Whether a background is dark: (0.2126 R + 0.7152 G + 0.0722 B) / 255 below 0.5.
pub(crate) fn is_dark(rgb: u32) -> bool {
    let [_, r, g, b] = rgb.to_be_bytes();
    0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b) < 0.5 * 255.0
}

fn rgb(c: u32) -> RgbColor {
    let [_, r, g, b] = c.to_be_bytes();
    RgbColor { r, g, b }
}

/// Installs the callbacks that answer queries and decide clipboard writes.
pub(crate) fn install(engine: &mut Engine, shared: &Rc<RefCell<Shared>>) -> crate::Result<()> {
    let sink = Rc::clone(shared);
    engine.on_pty_write(move |_, data| {
        // Each callback carries one whole response.
        let data: &[u8] = if data.starts_with(TITLE_REPORT) {
            // A title report (`CSI 21 t`) would type the title, which any program can set, into
            // the shell's input. Like xterm and Ghostty by default, report an empty title.
            b"\x1b]l\x1b\\"
        } else if data.starts_with(KITTY_GRAPHICS_REPLY) {
            // Inline graphics are blocked: nothing answers for them. (libghostty-vt built
            // without kitty graphics still replies with an error, which a shell would read as
            // typed input.)
            return;
        } else {
            data
        };
        sink.borrow_mut().responses.extend_from_slice(data);
    })?;
    engine.on_device_attributes(|_| {
        Some(DeviceAttributes {
            // VT220 with ANSI colour; never sixel (4) or clipboard (52).
            primary: PrimaryDeviceAttributes::new(
                ConformanceLevel::VT220,
                &[DeviceAttributeFeature::ANSI_COLOR],
            ),
            secondary: SecondaryDeviceAttributes {
                device_type: DeviceType::VT220,
                firmware_version: 10,
                rom_cartridge: 0,
            },
            tertiary: TertiaryDeviceAttributes { unit_id: 0 },
        })
    })?;
    engine.on_xtversion(|_| Some(XTVERSION))?;
    let size = Rc::clone(shared);
    engine.on_size(move |t| {
        let [cell_width, cell_height] = size.borrow().appearance.cell_px.map(u32::from);
        Some(SizeReportSize {
            rows: t.rows().ok()?,
            columns: t.cols().ok()?,
            cell_width,
            cell_height,
        })
    })?;
    let scheme = Rc::clone(shared);
    engine.on_color_scheme(move |_| {
        Some(if is_dark(scheme.borrow().appearance.theme[1]) {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        })
    })?;
    let clipboard = Rc::clone(shared);
    engine.on_clipboard_write(move |_, write| clipboard.borrow_mut().clipboard_write(&write))?;
    Ok(())
}

impl Shared {
    /// Decides an OSC 52 (or OSC 1337 `Copy`) write: allowed only under `allow-write`, to the
    /// standard clipboard, as UTF-8 text of at most 1 MiB.
    fn clipboard_write(&mut self, write: &ClipboardWrite<'_>) -> Result<(), ClipboardWriteError> {
        let text = write.contents().next();
        let (detail, bytes) = match (write.location(), text) {
            (ClipboardLocation::Primary, _) => ("primary", text.map_or(0, |t| t.data.len())),
            (ClipboardLocation::Selection, _) => ("selection", text.map_or(0, |t| t.data.len())),
            // An empty write clears the clipboard.
            (ClipboardLocation::Standard, None) => ("clipboard", 0),
            // The binding hands over non-UTF-8 data as an empty string.
            (ClipboardLocation::Standard, Some(t))
                if t.data.is_empty() || !t.mime.starts_with("text/") =>
            {
                ("not_text", 0)
            }
            (ClipboardLocation::Standard, Some(t)) if t.data.len() > MAX_CLIPBOARD => {
                ("too_large", t.data.len())
            }
            (ClipboardLocation::Standard, Some(t)) => ("clipboard", t.data.len()),
        };
        let allowed = detail == "clipboard" && self.policy.clipboard_write;
        self.events.push(PolicyEvent {
            kind: Kind::ClipboardWrite,
            allowed,
            detail: detail.into(),
            bytes,
        });
        if !allowed {
            return Err(ClipboardWriteError::Denied);
        }
        self.clipboard
            .push(text.map(|t| t.data.to_owned()).unwrap_or_default());
        Ok(())
    }
}

/// Sets the engine's default colours from a theme: foreground, background, cursor, then palette
/// entries 0–15 (16–255 keep the engine's defaults).
pub(crate) fn apply_theme(engine: &mut Engine, theme: &[u32; 19]) -> crate::Result<()> {
    engine.set_default_fg_color(Some(rgb(theme[0])))?;
    engine.set_default_bg_color(Some(rgb(theme[1])))?;
    engine.set_default_cursor_color(Some(rgb(theme[2])))?;
    let mut palette = engine.default_color_palette()?;
    for (slot, &c) in palette.0.iter_mut().zip(&theme[3..]) {
        *slot = rgb(c);
    }
    engine.set_default_color_palette(Some(palette))?;
    Ok(())
}

/// The scrolling region, 1-based and inclusive: `(top, bottom, left, right)`.
type Margins = (u16, u16, u16, u16);

impl Terminal {
    /// Appends Salsa's reply to `query` to the responses.
    pub(crate) fn answer(&mut self, query: &Query) {
        let mut out = Vec::new();
        match query {
            Query::AnsiDecrqm(mode) => {
                let value = match mode {
                    // KAM, IRM, SRM and LNM: the ANSI modes the engine knows.
                    2 | 4 | 12 | 20 => {
                        if self.mode(Mode::new(*mode, ModeKind::Ansi)) {
                            1
                        } else {
                            2
                        }
                    }
                    _ => 0,
                };
                let _ = write!(out, "\x1b[{mode};{value}$y");
            }
            Query::Decrqss(request) => self.decrqss(request, &mut out),
            Query::Xtgettcap(request) => {
                let allow = self.shared.borrow().policy.clipboard_write;
                terminfo::replies(request, allow, &mut out);
            }
            Query::Decrqcra(params) => self.decrqcra(params, &mut out),
        }
        self.shared.borrow_mut().responses.extend_from_slice(&out);
    }

    /// DECRQSS, as the Ghostty app replies: `DCS 1 $ r <value><Pt> ST`, or `DCS 0 $ r ST`.
    fn decrqss(&mut self, request: &[u8], out: &mut Vec<u8>) {
        let value = match request {
            b"m" => Some(self.sgr_report()),
            b" q" => self.decscusr().map(|n| n.to_string()),
            b"r" => self.margins().map(|(t, b, _, _)| format!("{t};{b}")),
            b"s" if self.mode(Mode::LEFT_RIGHT_MARGIN) => {
                self.margins().map(|(_, _, l, r)| format!("{l};{r}"))
            }
            _ => None,
        };
        match value {
            Some(v) => {
                out.extend_from_slice(b"\x1bP1$r");
                out.extend_from_slice(v.as_bytes());
                out.extend_from_slice(request);
            }
            None => out.extend_from_slice(b"\x1bP0$r"),
        }
        out.extend_from_slice(b"\x1b\\");
    }

    /// Ghostty's `printAttributes`: `0`, the attributes, then the foreground and background.
    fn sgr_report(&self) -> String {
        let mut s = String::from("0");
        let Ok(pen) = self.engine.cursor_style() else {
            return s;
        };
        for (on, code) in [
            (pen.bold, '1'),
            (pen.faint, '2'),
            (pen.italic, '3'),
            (pen.underline != Underline::None, '4'),
            (pen.blink, '5'),
            (pen.inverse, '7'),
            (pen.invisible, '8'),
            (pen.strikethrough, '9'),
        ] {
            if on {
                s.push(';');
                s.push(code);
            }
        }
        for (color, base, bright, extended) in [(pen.fg_color, 3, 9, 38), (pen.bg_color, 4, 10, 48)]
        {
            match color {
                StyleColor::None => {}
                StyleColor::Palette(i) if i.0 >= 16 => s += &format!(";{extended}:5:{}", i.0),
                StyleColor::Palette(i) if i.0 >= 8 => s += &format!(";{bright}{}", i.0 - 8),
                StyleColor::Palette(i) => s += &format!(";{base}{}", i.0),
                StyleColor::Rgb(c) => s += &format!(";{extended}:2::{}:{}:{}", c.r, c.g, c.b),
            }
        }
        s
    }

    /// The cursor's DECSCUSR value: 1/2 block, 3/4 underline, 5/6 bar; odd blinks.
    fn decscusr(&mut self) -> Option<u8> {
        let snap = self.render.update(&self.engine).ok()?;
        let (shape, blinking) = crate::cursor_style(&snap).ok()?;
        let cursor = Cursor {
            shape,
            blinking,
            ..Cursor::default()
        };
        Some(cursor.decscusr())
    }

    /// The scrolling region, from the formatter: it emits `CSI t;b r` and `CSI l;r s` when the
    /// margins differ from their defaults (`1;rows`, `1;cols`).
    pub(crate) fn margins(&self) -> Option<Margins> {
        let (cols, rows) = (self.cols(), self.rows());
        let opts = FormatterOptions::new()
            .with_format(Format::Vt)
            .with_scrolling_region(true);
        let mut formatter = Formatter::new(&self.engine, opts).ok()?;
        let mut margins = (1, rows, 1, cols);
        let len = match formatter.format_len() {
            Ok(len) => len,
            // Nothing to format: a blank screen with the default margins.
            Err(libghostty_vt::Error::InvalidValue) => return Some(margins),
            Err(_) => return None,
        };
        let mut buf = vec![0; len];
        let n = formatter.format_buf(&mut buf).ok()?;
        let text = &buf[..n];
        let mut i = 0;
        while let Some(at) = memchr::memmem::find(&text[i..], b"\x1b[") {
            let start = i + at + 2;
            let digits = text[start..]
                .iter()
                .take_while(|b| b.is_ascii_digit() || **b == b';')
                .count();
            let params = &text[start..start + digits];
            let fin = text.get(start + digits).copied();
            let pair = || -> Option<(u16, u16)> {
                let s = std::str::from_utf8(params).ok()?;
                let (a, b) = s.split_once(';')?;
                Some((a.parse().ok()?, b.parse().ok()?))
            };
            match (fin, pair()) {
                (Some(b'r'), Some((t, b))) => (margins.0, margins.1) = (t, b),
                (Some(b's'), Some((l, r))) => (margins.2, margins.3) = (l, r),
                _ => {}
            }
            i = start;
        }
        Some(margins)
    }

    /// DECRQCRA: the sum of the base codepoints in a rectangle, modulo 0x10000, with empty
    /// cells and wide-character spacers counted as spaces (xterm patch #334).
    fn decrqcra(&mut self, params: &[u16], out: &mut Vec<u8>) {
        let p = |i: usize| params.get(i).copied().unwrap_or(0);
        let id = p(0);
        let sum = self.checksum(p(2), p(3), p(4), p(5)).unwrap_or(0);
        let _ = write!(out, "\x1bP{id}!~{sum:04X}\x1b\\");
    }

    /// The checksum of rows `top..=bottom` and columns `left..=right`, 1-based, 0 meaning the
    /// default. With DECOM set they are relative to the margins and clipped to them.
    fn checksum(&mut self, top: u16, left: u16, bottom: u16, right: u16) -> Option<u32> {
        let screen = self.snapshot().ok()?;
        let (rows, cols) = (screen.rows, screen.cols);
        let (mt, mb, ml, mr) = if self.mode(Mode::ORIGIN) {
            let (t, b, l, r) = self.margins()?;
            let (l, r) = if self.mode(Mode::LEFT_RIGHT_MARGIN) {
                (l, r)
            } else {
                (1, cols)
            };
            (t, b, l, r)
        } else {
            (1, rows, 1, cols)
        };
        let or = |v: u16, default: u16| if v == 0 { default } else { v };
        // Relative to the region's top-left, then clipped to it.
        let top = or(top, 1).saturating_add(mt - 1).max(mt);
        let left = or(left, 1).saturating_add(ml - 1).max(ml);
        let bottom = or(bottom, mb - mt + 1).saturating_add(mt - 1).min(mb);
        let right = or(right, mr - ml + 1).saturating_add(ml - 1).min(mr);
        let mut sum = 0u32;
        for y in top..=bottom {
            for x in left..=right {
                let cell = &screen.row(y - 1)[usize::from(x - 1)];
                sum += cell.text.chars().next().map_or(0x20, |c| c as u32);
            }
        }
        Some(sum & 0xffff)
    }
}
