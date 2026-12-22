//! Colour state at the gateway: the program's OSC 4/10/11/12 are
//! resolved into the cells of snapshots and history lines as RGB, `Screen.colors` follows them,
//! the resets bring back the indexed and default forms, and the encoder sends the colours only
//! when the client needs them.

use salsa_term::differential::check_restricted;
use salsa_term::{Appearance, Cell, Color, DEFAULT_THEME, Screen, Terminal, encode_diff};

fn feed(t: &mut Terminal, s: &str) {
    t.feed(s.as_bytes()).unwrap();
    t.take_responses();
}

/// The cell at `(x, y)` of the active screen.
fn cell(t: &mut Terminal, x: u16, y: u16) -> Cell {
    t.snapshot().unwrap().row(y)[usize::from(x)].clone()
}

/// The first cell of history line `n` (1 is the newest).
fn history(t: &Terminal, n: usize) -> Cell {
    t.history_line(n).unwrap()[0].clone()
}

const THEME_COLORS: [u32; 3] = [DEFAULT_THEME[0], DEFAULT_THEME[1], DEFAULT_THEME[2]];

/// Writes `red` (SGR 31), a default-coloured `x`, a 256-colour `y` (index 100) with a palette
/// background (SGR 42), and an RGB `z`, on the cursor's row.
const SAMPLE: &str = "\x1b[31mr\x1b[0mx\x1b[38;5;100;42my\x1b[0m\x1b[38;2;1;2;3mz\x1b[0m";

#[test]
fn term_osc_colors_resolved_in_snapshot() {
    let mut t = Terminal::new(20, 3, 100).unwrap();
    feed(&mut t, SAMPLE);
    let before = t.snapshot().unwrap();
    assert_eq!(before.colors, THEME_COLORS);
    assert_eq!(before.row(0)[0].style.fg, Color::Palette(1));
    assert_eq!(before.row(0)[1].style.fg, Color::Default);
    assert_eq!(before.row(0)[2].style.fg, Color::Palette(100));
    assert_eq!(before.row(0)[2].style.bg, Color::Palette(2));
    assert_eq!(t.palette()[1], DEFAULT_THEME[4]);

    // OSC 4, one entry then several (rgb: and # forms, BEL and ST).
    feed(&mut t, "\x1b]4;1;rgb:d3/36/82\x07");
    assert_eq!(cell(&mut t, 0, 0).style.fg, Color::Rgb(0xd3, 0x36, 0x82));
    assert_eq!(t.palette()[1], 0xd33682);
    feed(&mut t, "\x1b]4;100;#102030;2;rgb:aaaa/bbbb/cccc\x1b\\");
    let c = cell(&mut t, 2, 0);
    assert_eq!(c.style.fg, Color::Rgb(0x10, 0x20, 0x30));
    assert_eq!(c.style.bg, Color::Rgb(0xaa, 0xbb, 0xcc));
    // Unchanged colours keep their form.
    assert_eq!(cell(&mut t, 1, 0).style.fg, Color::Default);
    assert_eq!(cell(&mut t, 3, 0).style.fg, Color::Rgb(1, 2, 3));
    assert_eq!(cell(&mut t, 4, 0).style.bg, Color::Default);

    // OSC 10, 11 and 12: default colours become RGB, blank cells stay blank (an erase), and
    // `Screen.colors` follows.
    feed(
        &mut t,
        "\x1b]10;#93a1a1\x07\x1b]11;rgb:00/2b/36\x1b\\\x1b]12;#dc322f\x07",
    );
    let s = t.snapshot().unwrap();
    assert_eq!(s.colors, [0x93a1a1, 0x002b36, 0xdc322f]);
    assert_eq!(s.row(0)[1].style.fg, Color::Rgb(0x93, 0xa1, 0xa1));
    assert_eq!(s.row(0)[1].style.bg, Color::Rgb(0x00, 0x2b, 0x36));
    let blank = &s.row(2)[5];
    assert!(blank.is_blank(), "{blank:?}");
    assert_eq!(blank.style.bg, Color::Rgb(0x00, 0x2b, 0x36));
    assert_eq!(blank.style.fg, Color::Default);
    // A default underline colour stays default; a palette one resolves.
    feed(&mut t, "\r\n\x1b[4mu\x1b[58;5;1mv\x1b[0m");
    let s = t.snapshot().unwrap();
    assert_eq!(s.row(1)[0].style.underline_color, Color::Default);
    assert_eq!(
        s.row(1)[1].style.underline_color,
        Color::Rgb(0xd3, 0x36, 0x82)
    );

    // The same in history lines.
    feed(&mut t, "\r\n\r\n\r\n");
    let h = t.history_line(2).unwrap();
    assert_eq!(h[0].style.fg, Color::Rgb(0xd3, 0x36, 0x82));
    assert_eq!(h[1].style.fg, Color::Rgb(0x93, 0xa1, 0xa1));
    assert_eq!(h[2].style.bg, Color::Rgb(0xaa, 0xbb, 0xcc));
    assert_eq!(h[3].style.fg, Color::Rgb(1, 2, 3));

    // The encoder's output stays within the restricted subset.
    feed(&mut t, &format!("\x1b[H{SAMPLE}"));
    let cur = t.snapshot().unwrap();
    let full = encode_diff(None, &cur, &t);
    check_restricted(&full.data).unwrap();
    let text = String::from_utf8_lossy(&full.data);
    assert!(text.contains("38;2;211;54;130"), "{text:?}");
    assert!(
        !text.contains("\x1b]4") && !text.contains("\x1b]1"),
        "{text:?}"
    );

    // Each reset restores the indexed and default forms.
    feed(&mut t, "\x1b]104;1\x07");
    assert_eq!(cell(&mut t, 0, 0).style.fg, Color::Palette(1));
    assert_eq!(cell(&mut t, 2, 0).style.fg, Color::Rgb(0x10, 0x20, 0x30));
    feed(&mut t, "\x1b]104\x07");
    assert_eq!(cell(&mut t, 2, 0).style.fg, Color::Palette(100));
    assert_eq!(cell(&mut t, 2, 0).style.bg, Color::Palette(2));
    assert_eq!(t.palette()[1], DEFAULT_THEME[4]);
    feed(&mut t, "\x1b]110\x07");
    assert_eq!(cell(&mut t, 1, 0).style.fg, Color::Default);
    assert_eq!(cell(&mut t, 1, 0).style.bg, Color::Rgb(0x00, 0x2b, 0x36));
    feed(&mut t, "\x1b]111\x07");
    assert_eq!(cell(&mut t, 1, 0).style.bg, Color::Default);
    assert_eq!(
        t.snapshot().unwrap().colors,
        [DEFAULT_THEME[0], DEFAULT_THEME[1], 0xdc322f]
    );
    feed(&mut t, "\x1b]112\x07");
    let back = t.snapshot().unwrap();
    assert_eq!(back.colors, THEME_COLORS);
    let incremental = encode_diff(Some(&cur), &back, &t);
    check_restricted(&incremental.data).unwrap();
    // History lines resolve with the current colours, so after the resets they read as indexed.
    assert_eq!(history(&t, 2).style.fg, Color::Palette(1));
}

#[test]
fn term_colors_sent_on_change() {
    let mut t = Terminal::new(20, 3, 100).unwrap();
    feed(&mut t, "hello");
    let a = t.snapshot().unwrap();
    // A full diff always carries the colours.
    assert_eq!(encode_diff(None, &a, &t).colors, Some(THEME_COLORS));
    let resized = Screen::empty(10, 3);
    assert_eq!(
        encode_diff(Some(&resized), &a, &t).colors,
        Some(THEME_COLORS)
    );
    // An incremental diff carries them only when they change.
    feed(&mut t, " world");
    let b = t.snapshot().unwrap();
    assert_eq!(encode_diff(Some(&a), &b, &t).colors, None);
    feed(&mut t, "\x1b]4;5;#123456\x07");
    let c = t.snapshot().unwrap();
    assert_eq!(c.colors, b.colors);
    assert_eq!(encode_diff(Some(&b), &c, &t).colors, None);
    feed(&mut t, "\x1b]12;#dc322f\x07");
    let d = t.snapshot().unwrap();
    assert_ne!(d, c, "a cursor-colour change alone is a change");
    let e = encode_diff(Some(&c), &d, &t);
    assert_eq!(
        e.colors,
        Some([DEFAULT_THEME[0], DEFAULT_THEME[1], 0xdc322f])
    );
    check_restricted(&e.data).unwrap();
    feed(&mut t, "\x1b]11;#002b36\x07");
    let f = t.snapshot().unwrap();
    let e = encode_diff(Some(&d), &f, &t);
    assert_eq!(e.colors, Some([DEFAULT_THEME[0], 0x002b36, 0xdc322f]));
    // The screen's cells repaint with the new background.
    assert!(String::from_utf8_lossy(&e.data).contains("48;2;0;43;54"));
    assert_eq!(encode_diff(Some(&f), &f, &t).colors, None);
}

#[test]
fn term_theme_change_diff_writes_no_cell() {
    // A new theme changes the default colours and no cell drawn in them, or in the palette: its
    // diff carries the colours and only the cursor's place, visibility and shape, which the
    // client's `writesNoCell` (web/packages/client/src/emulator.ts) knows by that shape, to keep
    // a view back in the scrollback where it is.
    let mut t = Terminal::new(20, 3, 100).unwrap();
    feed(&mut t, "a\r\n\x1b[31mred\x1b[0m\r\nb\r\nhello");
    let a = t.snapshot().unwrap();
    let mut theme = DEFAULT_THEME;
    theme[0] = 0x10_2030;
    theme[1] = 0xf0_e0d0;
    theme[3 + 1] = 0x96_1414;
    t.set_appearance(Appearance {
        theme,
        ..Appearance::default()
    })
    .unwrap();
    let b = t.snapshot().unwrap();
    let e = encode_diff(Some(&a), &b, &t);
    assert_eq!(e.colors, Some([0x10_2030, 0xf0_e0d0, DEFAULT_THEME[2]]));
    // Only the cursor's place: its visibility and shape are the client's already. The page keeps a
    // view in the scrollback where it is through such a diff only if emulator.ts's `writesNoCell`
    // reads it as one (emulator.test.ts holds this shape and the encoder's others).
    assert_eq!(String::from_utf8_lossy(&e.data), "\x1b[3;6H");
}
