//! Input encoding: keys, mouse events and focus changes are encoded
//! from the engine's live state, as libghostty-vt's own encoders do, and pastes are sanitized.

use salsa_term::differential::Rng;
use salsa_term::{
    KeyAction, KeyEvent, MouseAction, MouseButton, MouseEvent, Terminal, sanitize_paste,
};

/// Cell (col 10, row 5), 0-based, with 9 × 18 px cells.
const P: (u32, u32) = (94, 99);

fn mouse(action: MouseAction, button: MouseButton, x: u32, mods: u8) -> MouseEvent {
    MouseEvent {
        action,
        button,
        mods,
        x,
        y: P.1,
    }
}

fn key(key: &str, code: &str, mods: u8, action: KeyAction, text: Option<&str>) -> KeyEvent {
    KeyEvent {
        key: key.into(),
        code: code.into(),
        mods,
        text: text.map(Into::into),
        action,
    }
}

enum Ev {
    Mouse(MouseEvent),
    Focus(bool),
    Key(KeyEvent),
    Paste(&'static str),
}

const PASTE: &str = "a\x1b[201~b\x03c\td\r\ne\x7ff\u{85}g";

/// `checks/03-terminal-fidelity/input.sh`'s cases: (name, modes set, events, expected bytes).
fn cases() -> Vec<(&'static str, &'static str, Vec<Ev>, &'static str)> {
    use KeyAction::{Press, Release};
    use MouseAction::{Motion, Press as Down, Release as Up};
    use MouseButton::{Left, None as NoButton, Right, WheelDown, WheelUp};
    let m = |a, b, x, mods| Ev::Mouse(mouse(a, b, x, mods));
    vec![
        (
            "x10",
            "\x1b[?1000h",
            vec![m(Down, Left, P.0, 0), m(Up, Left, P.0, 0)],
            "\x1b[M +&\x1b[M#+&",
        ),
        (
            "sgr",
            "\x1b[?1000h\x1b[?1006h",
            vec![
                m(Down, Left, P.0, 0),
                m(Up, Left, P.0, 0),
                m(Down, Right, P.0, 0),
                m(Down, WheelUp, P.0, 0),
                m(Down, WheelDown, P.0, 0),
                m(Down, Left, P.0, 1 | 4),
            ],
            "\x1b[<0;11;6M\x1b[<0;11;6m\x1b[<2;11;6M\x1b[<64;11;6M\x1b[<65;11;6M\x1b[<20;11;6M",
        ),
        (
            "button",
            "\x1b[?1002h\x1b[?1006h",
            vec![
                m(Down, Left, P.0, 0),
                m(Motion, Left, 103, 0),
                m(Up, Left, 103, 0),
            ],
            "\x1b[<0;11;6M\x1b[<32;12;6M\x1b[<0;12;6m",
        ),
        (
            "any",
            "\x1b[?1003h\x1b[?1006h",
            vec![m(Motion, NoButton, 112, 0)],
            "\x1b[<35;13;6M",
        ),
        (
            "pixels",
            "\x1b[?1000h\x1b[?1016h",
            vec![m(Down, Left, P.0, 0)],
            "\x1b[<0;94;99M",
        ),
        (
            "last_wins",
            "\x1b[?1000h\x1b[?1002h\x1b[?1006h\x1b[?1002l",
            vec![m(Down, Left, P.0, 0)],
            "",
        ),
        ("mouse_off", "", vec![m(Down, Left, P.0, 0)], ""),
        (
            "focus",
            "\x1b[?1004h",
            vec![Ev::Focus(false), Ev::Focus(true)],
            "\x1b[O\x1b[I",
        ),
        ("focus_off", "", vec![Ev::Focus(false)], ""),
        (
            "kitty1",
            "\x1b[>1u",
            vec![
                Ev::Key(key("Escape", "Escape", 0, Press, None)),
                Ev::Key(key("a", "KeyA", 4, Press, None)),
            ],
            "\x1b[27u\x1b[97;5u",
        ),
        (
            "kitty3",
            "\x1b[>3u",
            vec![
                Ev::Key(key("a", "KeyA", 0, Press, Some("a"))),
                Ev::Key(key("a", "KeyA", 0, Release, Some("a"))),
            ],
            "a\x1b[97;1:3u",
        ),
        (
            "kitty11",
            "\x1b[>11u",
            vec![
                Ev::Key(key("Enter", "Enter", 0, Press, None)),
                Ev::Key(key("Shift", "ShiftLeft", 1, Press, None)),
            ],
            "\x1b[13u\x1b[57441;2u",
        ),
        (
            "mok2",
            "\x1b[>4;2m",
            vec![Ev::Key(key("A", "KeyA", 1 | 4, Press, None))],
            "\x1b[27;6;65~",
        ),
        (
            "paste_bracketed",
            "\x1b[?2004h",
            vec![Ev::Paste(PASTE)],
            "\x1b[200~abc\td\nefg\x1b[201~",
        ),
        ("paste_plain", "", vec![Ev::Paste(PASTE)], "abc\td\refg"),
        (
            "app_cursor",
            "\x1b[?1h",
            vec![Ev::Key(key("ArrowUp", "ArrowUp", 0, Press, None))],
            "\x1bOA",
        ),
    ]
}

#[test]
fn term_input_encoding_follows_engine_modes() {
    for (name, modes, events, want) in cases() {
        let mut t = Terminal::new(80, 24, 100).unwrap();
        t.feed(modes.as_bytes()).unwrap();
        let mut got = Vec::new();
        for e in &events {
            got.extend(match e {
                Ev::Mouse(m) => t.encode_mouse(m),
                Ev::Focus(f) => t.encode_focus(*f),
                Ev::Key(k) => t.encode_key(k),
                Ev::Paste(p) => t.encode_paste(p),
            });
        }
        assert_eq!(String::from_utf8_lossy(&got), want, "{name}");
    }

    // The modes report, for the browser: a hint only.
    let mut t = Terminal::new(80, 24, 100).unwrap();
    let level = |t: &mut Terminal, seq: &str| {
        t.feed(seq.as_bytes()).unwrap();
        t.modes()
    };
    assert_eq!(level(&mut t, "").mouse, 0);
    assert_eq!(level(&mut t, "\x1b[?9h").mouse, 1);
    assert_eq!(level(&mut t, "\x1b[?1000h").mouse, 2);
    assert_eq!(level(&mut t, "\x1b[?1002h").mouse, 3);
    assert_eq!(level(&mut t, "\x1b[?1003h").mouse, 4);
    // Resetting the latest leaves no tracking, whatever bits stay set.
    assert_eq!(level(&mut t, "\x1b[?1003l").mouse, 0);
    assert_eq!(level(&mut t, "\x1b[?9l\x1b[?1000l\x1b[?1002l").mouse, 0);
    let m = level(&mut t, "\x1b[?1004h");
    assert!(m.focus && !m.alt_scroll);
    // Alternate scroll: the alternate screen with 1007 (on by default) and no mouse tracking.
    assert!(level(&mut t, "\x1b[?1049h").alt_scroll);
    assert!(!level(&mut t, "\x1b[?1000h").alt_scroll);
    assert!(level(&mut t, "\x1b[?1000l").alt_scroll);
    assert!(!level(&mut t, "\x1b[?1007l").alt_scroll);
    assert!(!level(&mut t, "\x1b[?1007h\x1b[?1049l").alt_scroll);

    // Keys follow the engine: keypad, the alt prefix (mode 1036) and backarrow (67).
    let mut t = Terminal::new(80, 24, 100).unwrap();
    let alt_x = key("x", "KeyX", 2, KeyAction::Press, None);
    assert_eq!(t.encode_key(&alt_x), b"\x1bx");
    let bs = key("Backspace", "Backspace", 0, KeyAction::Press, None);
    assert_eq!(t.encode_key(&bs), b"\x7f");
    t.feed(b"\x1b[?67h").unwrap();
    assert_eq!(t.encode_key(&bs), b"\x08");
    // Releases produce nothing without kitty event types.
    let up = key("a", "KeyA", 0, KeyAction::Release, Some("a"));
    assert!(t.encode_key(&up).is_empty());
    // Mouse positions are clamped to the screen: far right is column 80.
    t.feed(b"\x1b[?1000h\x1b[?1006h").unwrap();
    let far = MouseEvent {
        x: 100_000,
        y: 100_000,
        ..mouse(MouseAction::Press, MouseButton::Left, 0, 0)
    };
    assert_eq!(t.encode_mouse(&far), b"\x1b[<0;80;24M");
}

#[test]
fn term_paste_sanitized() {
    assert_eq!(sanitize_paste(PASTE), "abc\td\nefg");
    let mut t = Terminal::new(80, 24, 100).unwrap();
    assert_eq!(t.encode_paste(PASTE), b"abc\td\refg");
    t.feed(b"\x1b[?2004h").unwrap();
    assert_eq!(t.encode_paste(PASTE), b"\x1b[200~abc\td\nefg\x1b[201~");
    // Each step, in order.
    assert_eq!(sanitize_paste("a\r\nb\rc\nd"), "a\nb\rc\nd");
    assert_eq!(sanitize_paste("x\x1b[200~y\x1b[201~z"), "xyz");
    assert_eq!(
        sanitize_paste("\x1b[2\x1b[201~01~"),
        "[201~",
        "removed once, then ESC goes"
    );
    assert_eq!(
        sanitize_paste("\0\x07\x08\x0b\x0c\x1b\x7f\u{80}\u{9f}\u{a0}é"),
        "\u{a0}é"
    );
    assert_eq!(sanitize_paste("日本語 👍"), "日本語 👍");

    // Property: the result never holds ESC, DEL, C1, or a C0 control but HT, LF and CR.
    let mut rng = Rng::new(7);
    for _ in 0..20_000 {
        let len = rng.range(0, 40);
        let text: String = (0..len)
            .map(|_| match rng.range(0, 5) {
                0 => char::from(rng.range(0, 0x20) as u8),
                1 => char::from_u32(rng.range(0x7f, 0xa0) as u32).unwrap(),
                2 => *rng.pick(&['\x1b', '[', '2', '0', '1', '~', '\r', '\n']),
                3 => char::from(rng.range(0x20, 0x7e) as u8),
                _ => *rng.pick(&['é', '中', '👍', '\u{85}', '\u{9b}']),
            })
            .collect();
        let clean = sanitize_paste(&text);
        assert!(
            clean.chars().all(|c| matches!(c, '\t' | '\n' | '\r')
                || !(c.is_control() || ('\u{80}'..='\u{9f}').contains(&c))),
            "{text:?} → {clean:?}"
        );
        for bracketed in [false, true] {
            let mut t = Terminal::new(10, 2, 10).unwrap();
            if bracketed {
                t.feed(b"\x1b[?2004h").unwrap();
            }
            let out = t.encode_paste(&text);
            let body = if bracketed {
                out.strip_prefix(b"\x1b[200~")
                    .and_then(|b| b.strip_suffix(b"\x1b[201~"))
                    .expect("bracketed")
            } else {
                &out[..]
            };
            assert!(!body.contains(&0x1b), "{text:?} → {out:?}");
            assert!(!body.contains(&0x7f));
        }
    }
}
