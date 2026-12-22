//! The engine wrapper: snapshots, scroll counting, input encoding and query responses.

use salsa_term::{Color, CursorShape, KeyEvent, Terminal};

#[test]
fn snapshot_reads_coloured_text() {
    let mut t = Terminal::new(20, 4, 100).unwrap();
    t.feed(b"\x1b[1;31mred\x1b[0m \x1b[38;2;1;2;3;48;5;200mrgb\x1b[0m\r\n\x1b[4:3;3mx")
        .unwrap();
    let s = t.snapshot().unwrap();
    let row = s.row(0);
    assert_eq!(&*row[0].text, "r");
    assert_eq!(row[0].style.fg, Color::Palette(1));
    assert!(row[2].style.bold);
    assert!(!row[3].style.bold && row[3].style.fg == Color::Default);
    assert_eq!(row[4].style.fg, Color::Rgb(1, 2, 3));
    assert_eq!(row[4].style.bg, Color::Palette(200));
    let x = &s.row(1)[0];
    assert!(x.style.italic);
    assert_eq!(x.style.underline, salsa_term::Underline::Curly);
    assert_eq!(s.lines()[0], "red rgb");
    assert_eq!((s.cursor.x, s.cursor.y), (1, 1));
}

#[test]
fn snapshot_reads_wide_and_combined_graphemes() {
    let mut t = Terminal::new(10, 2, 100).unwrap();
    t.feed("中e\u{301}\x1b]2;my title\x07\x1b[5 q\x1b[?25l".as_bytes())
        .unwrap();
    let s = t.snapshot().unwrap();
    assert_eq!((&*s.row(0)[0].text, s.row(0)[0].width), ("中", 2));
    assert_eq!(s.row(0)[1].width, 0);
    assert_eq!(&*s.row(0)[2].text, "e\u{301}");
    assert_eq!(s.title, "my title");
    assert_eq!(s.cursor.shape, CursorShape::Bar);
    assert!(s.cursor.blinking && !s.cursor.visible);
}

#[test]
fn scrolled_counts_lines_off_the_primary_screen() {
    let mut t = Terminal::new(10, 4, 100).unwrap();
    let text: String = (1..=5000).map(|i| format!("{i}\r\n")).collect();
    t.feed(text.as_bytes()).unwrap();
    // 5001 lines (the last one empty) on a 4-row screen.
    assert_eq!(t.snapshot().unwrap().scrolled, 4997);
    t.feed(b"\x1b[?1049h\r\n\r\n\r\n\r\n\r\n\x1b[?1049l")
        .unwrap();
    assert_eq!(
        t.snapshot().unwrap().scrolled,
        4997,
        "the alternate screen doesn't count"
    );
    t.feed(b"\x1b[2;4r\x1b[4;1H\n\n\x1b[r").unwrap();
    assert_eq!(
        t.snapshot().unwrap().scrolled,
        4997,
        "a region below the top doesn't count"
    );
}

#[test]
fn keys_follow_the_engine_modes() {
    let mut t = Terminal::new(10, 4, 100).unwrap();
    assert_eq!(
        t.encode_key(&KeyEvent::press("c", "KeyC", KeyEvent::CTRL)),
        b"\x03"
    );
    assert_eq!(t.encode_key(&KeyEvent::for_char('A')), b"A");
    assert_eq!(t.encode_key(&KeyEvent::for_char('\r')), b"\r");
    assert_eq!(
        t.encode_key(&KeyEvent::press("ArrowUp", "ArrowUp", 0)),
        b"\x1b[A"
    );
    assert_eq!(
        t.encode_key(&KeyEvent::press("x", "KeyX", KeyEvent::ALT)),
        b"\x1bx"
    );
    let ime = KeyEvent {
        key: "Process".into(),
        code: "".into(),
        text: Some("日本".into()),
        ..KeyEvent::default()
    };
    assert_eq!(t.encode_key(&ime), "日本".as_bytes());
    let release = KeyEvent {
        action: salsa_term::KeyAction::Release,
        ..KeyEvent::for_char('a')
    };
    assert!(t.encode_key(&release).is_empty());
    // Unbracketed pastes send newlines as Enter.
    assert_eq!(t.encode_paste("a\nb"), b"a\rb");
    t.feed(b"\x1b[?1h\x1b[?2004h").unwrap();
    assert_eq!(
        t.encode_key(&KeyEvent::press("ArrowUp", "ArrowUp", 0)),
        b"\x1bOA"
    );
    assert_eq!(t.encode_paste("a\nb"), b"\x1b[200~a\nb\x1b[201~");
}

#[test]
fn queries_are_answered_through_responses() {
    let mut t = Terminal::new(10, 4, 100).unwrap();
    t.feed(b"ab\x1b[6n").unwrap();
    assert_eq!(t.take_responses(), b"\x1b[1;3R");
    assert!(t.take_responses().is_empty());
}

#[test]
fn title_reports_never_echo_the_title() {
    let mut t = Terminal::new(10, 4, 100).unwrap();
    t.feed(b"\x1b]2;rm -rf ~ #\x1b\\\x1b[21t").unwrap();
    assert_eq!(t.take_responses(), b"\x1b]l\x1b\\");
    assert_eq!(t.snapshot().unwrap().title, "rm -rf ~ #");
}
