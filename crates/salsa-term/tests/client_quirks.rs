//! What the gateway does so that ghostty-web 0.4.0 shows exactly its screen:
//! the snapshot's last-column normalization, the encoder's repair of a wide
//! character that ends the row above an overwrite in column 0 or 1, and the scrollback a client
//! gets when the primary screen scrolled while it was on the alternate one.

use salsa_term::differential::{Session, check_restricted};
use salsa_term::{Terminal, encode_diff};

#[test]
fn snapshot_keeps_one_code_point_in_the_last_column() {
    let mut t = Terminal::new(5, 3, 100).unwrap();
    // A combining mark and a variation selector after a base in the last column, and the same
    // elsewhere in a row.
    t.feed("abcde\u{301}\r\nabcd\u{2764}\u{fe0f}\r\nab\u{2764}\u{fe0f}e\u{301}x".as_bytes())
        .unwrap();
    let s = t.snapshot().unwrap();
    assert_eq!(&*s.row(0)[4].text, "e");
    assert_eq!(&*s.row(1)[4].text, "\u{2764}");
    assert_eq!(&*s.row(2)[2].text, "\u{2764}\u{fe0f}");
    assert_eq!(&*s.row(2)[3].text, "e\u{301}");
    // A wide character in the last two columns keeps its whole grapheme.
    t.feed("\r\nabc\u{1f600}\u{fe0f}".as_bytes()).unwrap();
    let s = t.snapshot().unwrap();
    assert_eq!(&*s.row(2)[3].text, "\u{1f600}\u{fe0f}");
    // History lines read the same way.
    let line = t.history_line(1).unwrap();
    assert_eq!(&*line[4].text, "e");
}

#[test]
fn encoder_repairs_a_wide_end_after_a_column_0_overwrite() {
    let mut t = Terminal::new(6, 3, 100).unwrap();
    // Row 0 ends with a wide character; row 1 starts with one.
    t.feed("EEEE\u{ff21}\x1b[2;1H\u{4e2d}".as_bytes()).unwrap();
    let sent = t.snapshot().unwrap();
    // A narrow character over row 1's wide one, in column 0.
    t.feed(b"\x1b[2;1Hx").unwrap();
    let cur = t.snapshot().unwrap();
    let diff = encode_diff(Some(&sent), &cur, &t);
    check_restricted(&diff.data).unwrap();
    let text = String::from_utf8(diff.data).unwrap();
    let overwrite = text.find("\x1b[2Hx").expect(&text);
    let repair = text.find("\x1b[1;5H\u{ff21}").expect(&text);
    assert!(repair > overwrite, "{text:?}");
    // Nothing to repair where the row above doesn't end with a wide character.
    let mut t = Terminal::new(6, 3, 100).unwrap();
    t.feed("EEEEEE\x1b[2;1H\u{4e2d}".as_bytes()).unwrap();
    let sent = t.snapshot().unwrap();
    t.feed(b"\x1b[2;1Hx").unwrap();
    let text =
        String::from_utf8(encode_diff(Some(&sent), &t.snapshot().unwrap(), &t).data).unwrap();
    assert!(!text.contains("\x1b[1;"), "{text:?}");
}

#[test]
fn leaving_the_alternate_screen_keeps_lines_scrolled_meanwhile() {
    let mut s = Session::new(10, 4, 100).unwrap();
    s.feed(b"one\r\ntwo\r\nthree\r\n\x1b[?1049h").unwrap();
    s.sync().unwrap();
    // Back on the primary screen, which then scrolls, all in one feed.
    s.feed(b"\x1b[?1049lfour\r\nfive\r\nsix\r\nseven\r\neight")
        .unwrap();
    s.sync().unwrap();
    assert_eq!(
        s.result.divergent_cells, 0,
        "{:?}",
        s.result.first_divergence
    );
    assert!(s.engine.history_len() >= 4);
    assert_eq!(
        s.scrollback_mismatches(s.engine.history_len()),
        Vec::<String>::new()
    );
}

#[test]
fn ris_scrolls_no_line_off() {
    let mut s = Session::new(10, 3, 100).unwrap();
    s.feed(b"one\r\ntwo\r\nthree\r\nfour\r\n").unwrap();
    s.sync().unwrap();
    let before = s.engine.scrolled();
    // RIS drops the engine's history: no line scrolled, so the diff skips none (no gap marker).
    s.feed(b"\x1bcfive").unwrap();
    let diff = s.sync().unwrap();
    assert_eq!(s.engine.scrolled(), before);
    assert!(!String::from_utf8_lossy(&diff).contains("skipped"));
    // Lines scroll as usual afterwards.
    s.feed(b"\r\nsix\r\nseven\r\neight").unwrap();
    s.sync().unwrap();
    assert_eq!(s.engine.scrolled(), before + 1);
    assert_eq!(
        s.result.divergent_cells, 0,
        "{:?}",
        s.result.first_divergence
    );
}
