//! Queries: every query the engine parses is answered, by the engine or by
//! Salsa, in stream order; the pinned modes stay off; the appearance drives the answers; and the
//! scanner agrees with the engine.

use salsa_term::differential::Rng;
use salsa_term::{Appearance, Policy, Terminal};

const E: &str = "\x1b";
const ST: &str = "\x1b\\";

/// `checks/03-terminal-fidelity/queries.sh`'s theme: fg, bg, cursor, then palette 0–15.
const THEME: [u32; 19] = [
    0x112233, 0xF0E0D0, 0x445566, 0x000000, 0xAA0011, 0x0DBC79, 0xE5E510, 0x2472C8, 0xBC3FBC,
    0x11A8CD, 0xE5E5E5, 0x666666, 0xF14C4C, 0x23D18B, 0xF5F543, 0x3B8EEA, 0xD670D6, 0x29B8DB,
    0xFFFFFF,
];

fn terminal() -> Terminal {
    let appearance = Appearance {
        theme: THEME,
        cell_px: [9, 18],
    };
    Terminal::with(80, 24, 100, appearance, Policy::default()).unwrap()
}

fn reply(t: &mut Terminal, sent: &str) -> String {
    t.feed(sent.as_bytes()).unwrap();
    String::from_utf8(t.take_responses()).unwrap()
}

/// `checks/03-terminal-fidelity/queries.sh`'s table: (name, what the program sends, the reply).
/// The XTVERSION reply is checked separately.
fn table() -> Vec<(&'static str, String, String)> {
    let s = |x: &str| x.to_owned();
    vec![
        ("da1", s("\x1b[c"), s("\x1b[?62;22c")),
        ("da1_0", s("\x1b[0c"), s("\x1b[?62;22c")),
        ("da2", s("\x1b[>c"), s("\x1b[>1;10;0c")),
        ("da3", s("\x1b[=c"), format!("{E}P!|00000000{ST}")),
        ("dsr", s("\x1b[5n"), s("\x1b[0n")),
        ("cpr", s("\x1b[5;10H\x1b[6n"), s("\x1b[5;10R")),
        ("decrqm_dec_set", s("\x1b[?7$p"), s("\x1b[?7;1$y")),
        ("decrqm_dec_reset", s("\x1b[?1049$p"), s("\x1b[?1049;2$y")),
        ("decrqm_dec_unknown", s("\x1b[?9999$p"), s("\x1b[?9999;0$y")),
        ("decrqm_pinned", s("\x1b[?40h\x1b[?40$p"), s("\x1b[?40;2$y")),
        ("decrqm_ansi_irm", s("\x1b[4$p"), s("\x1b[4;2$y")),
        (
            "decrqm_ansi_irm_set",
            s("\x1b[4h\x1b[4$p\x1b[4l"),
            s("\x1b[4;1$y"),
        ),
        ("decrqm_ansi_unknown", s("\x1b[99$p"), s("\x1b[99;0$y")),
        (
            "decrqss_sgr",
            format!("{E}[0;1;31m{E}P$qm{ST}{E}[0m"),
            format!("{E}P1$r0;1;31m{ST}"),
        ),
        (
            "decrqss_sgr_rgb",
            format!("{E}[48;2;1;2;3m{E}P$qm{ST}{E}[0m"),
            format!("{E}P1$r0;48:2::1:2:3m{ST}"),
        ),
        (
            "decrqss_decscusr",
            format!("{E}[4 q{E}P$q q{ST}{E}[0 q"),
            format!("{E}P1$r4 q{ST}"),
        ),
        (
            "decrqss_decstbm",
            format!("{E}[5;20r{E}P$qr{ST}{E}[r"),
            format!("{E}P1$r5;20r{ST}"),
        ),
        (
            "decrqss_decslrm",
            format!("{E}[?69h{E}[3;40s{E}P$qs{ST}{E}[?69l"),
            format!("{E}P1$r3;40s{ST}"),
        ),
        (
            "decrqss_decslrm_off",
            format!("{E}P$qs{ST}"),
            format!("{E}P0$r{ST}"),
        ),
        (
            "decrqss_unknown",
            format!("{E}P$q\"p{ST}"),
            format!("{E}P0$r{ST}"),
        ),
        (
            "xtgettcap_tn",
            format!("{E}P+q544E{ST}"),
            format!("{E}P1+r544E=787465726D2D323536636F6C6F72{ST}"),
        ),
        (
            "xtgettcap_two",
            format!("{E}P+q436f;524742{ST}"),
            format!("{E}P1+r436F=323536{ST}{E}P1+r524742=38{ST}"),
        ),
        (
            "xtgettcap_smulx",
            format!("{E}P+q536D756C78{ST}"),
            format!("{E}P1+r536D756C78=5C455B343A25703125646D{ST}"),
        ),
        (
            "xtgettcap_bool",
            format!("{E}P+q616D{ST}"),
            format!("{E}P1+r616D{ST}"),
        ),
        (
            "xtgettcap_ms",
            format!("{E}P+q4D73{ST}"),
            format!("{E}P0+r4D73{ST}"),
        ),
        (
            "xtgettcap_unknown",
            format!("{E}P+q78787878{ST}"),
            format!("{E}P0+r78787878{ST}"),
        ),
        ("kitty_flags", s("\x1b[?u"), s("\x1b[?0u")),
        (
            "kitty_flags_pushed",
            s("\x1b[>5u\x1b[?u\x1b[<u"),
            s("\x1b[?5u"),
        ),
        (
            "osc10",
            format!("{E}]10;?{ST}"),
            format!("{E}]10;rgb:1111/2222/3333{ST}"),
        ),
        (
            "osc11_bel",
            s("\x1b]11;?\x07"),
            s("\x1b]11;rgb:f0f0/e0e0/d0d0\x07"),
        ),
        (
            "osc12",
            format!("{E}]12;?{ST}"),
            format!("{E}]12;rgb:4444/5555/6666{ST}"),
        ),
        (
            "osc4",
            format!("{E}]4;1;?{ST}"),
            format!("{E}]4;1;rgb:aaaa/0000/1111{ST}"),
        ),
        (
            "osc4_256",
            format!("{E}]4;196;?{ST}"),
            format!("{E}]4;196;rgb:ffff/0000/0000{ST}"),
        ),
        ("color_scheme", s("\x1b[?996n"), s("\x1b[?997;2n")),
        ("size_px", s("\x1b[14t"), s("\x1b[4;432;720t")),
        ("cell_px", s("\x1b[16t"), s("\x1b[6;18;9t")),
        ("size_chars", s("\x1b[18t"), s("\x1b[8;24;80t")),
        (
            "title",
            format!("{E}]2;secret-title{ST}{E}[21t"),
            format!("{E}]l{ST}"),
        ),
        (
            "decrqcra",
            s("\x1b[2J\x1b[1;1HABC\x1b[7;0;1;1;1;3*y"),
            format!("{E}P7!~00C6{ST}"),
        ),
        (
            "decrqcra_origin",
            s(
                "\x1b[2J\x1b[5;5HX\x1b[5;7r\x1b[?69h\x1b[5;7s\x1b[?6h\x1b[9;0;1;1;1;1*y\x1b[?6l\x1b[r\x1b[?69l",
            ),
            format!("{E}P9!~0058{ST}"),
        ),
        ("osc52_read", format!("{E}]52;c;?{ST}"), String::new()),
    ]
}

#[test]
fn term_queries_answered() {
    let mut t = terminal();
    for (name, sent, want) in table() {
        assert_eq!(reply(&mut t, &sent), want, "{name}");
    }
    let version = reply(&mut t, "\x1b[>q");
    assert_eq!(
        version,
        format!("{E}P>|salsa {}{ST}", env!("CARGO_PKG_VERSION")),
        "xtversion"
    );
    assert!(!version.to_lowercase().contains("ghostty"));
    assert_eq!(reply(&mut t, "\x1b[>0q"), version, "xtversion with 0");
    // ENQ gets an empty answerback.
    assert_eq!(reply(&mut t, "\x05"), "");
    // A long DECRQSS request is unknown too, and every terminator ends a DCS.
    assert_eq!(
        reply(&mut t, &format!("{E}P$qabc{ST}")),
        format!("{E}P0$r{ST}")
    );
    assert_eq!(reply(&mut t, "\x1bP$qr\x18"), format!("{E}P1$r1;24r{ST}"));
    // A raw C1 byte in the ground state is text, not a DCS.
    assert_eq!(reply(&mut t, "\u{90}$qr\u{9c}"), "");
    // Several queries in one feed are answered in stream order, Salsa's between the engine's.
    let all = "\x1b[H\x1b[5n\x1b[4$p\x1b[6n\x1bP+q544E\x1b\\\x1b[c";
    assert_eq!(
        reply(&mut t, all),
        format!("{E}[0n{E}[4;2$y{E}[1;1R{E}P1+r544E=787465726D2D323536636F6C6F72{ST}{E}[?62;22c")
    );
}

/// The queries Salsa answers itself, with the replies they get on a fresh terminal.
fn salsa_queries() -> Vec<(String, String)> {
    vec![
        ("\x1b[4$p".into(), "\x1b[4;2$y".into()),
        ("\x1b[12$p".into(), "\x1b[12;1$y".into()),
        (format!("{E}P$qm{ST}"), format!("{E}P1$r0m{ST}")),
        // The default cursor is a steady block.
        (format!("{E}P$q q{ST}"), format!("{E}P1$r2 q{ST}")),
        (format!("{E}P$qr{ST}"), format!("{E}P1$r1;24r{ST}")),
        (format!("{E}P$qz{ST}"), format!("{E}P0$r{ST}")),
        (
            format!("{E}P+q544e;636F6C73{ST}"),
            format!("{E}P1+r544E=787465726D2D323536636F6C6F72{ST}{E}P1+r636F6C73=3830{ST}"),
        ),
        ("\x1b[3;0;1;1;1;2*y".into(), format!("{E}P3!~0040{ST}")),
    ]
}

#[test]
fn term_query_split_across_feeds() {
    for (query, want) in salsa_queries() {
        let bytes = query.as_bytes();
        for at in 0..=bytes.len() {
            let mut t = Terminal::new(80, 24, 100).unwrap();
            t.feed(b"\x1b[3;5H").unwrap();
            t.feed(&bytes[..at]).unwrap();
            let mut got = t.take_responses();
            t.feed(&bytes[at..]).unwrap();
            got.extend(t.take_responses());
            assert_eq!(
                String::from_utf8_lossy(&got),
                want,
                "{query:?} split at {at}"
            );
        }
    }
}

/// Ghostty's terminfo, read straight from `ghostty.zig` (not through the build script), and
/// encoded by Ghostty's `xtgettcapMap` rules.
fn ghostty_terminfo() -> Vec<(String, Option<String>)> {
    let dir =
        std::env::var("GHOSTTY_SOURCE_DIR").expect("GHOSTTY_SOURCE_DIR (the dev shell sets it)");
    let text = std::fs::read_to_string(format!("{dir}/src/terminfo/ghostty.zig")).unwrap();
    let mut caps = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("//") {
            continue;
        }
        let Some(rest) = line.strip_prefix(".{ .name = \"") else {
            continue;
        };
        let (name, rest) = rest.split_once('"').unwrap();
        let rest = rest.strip_prefix(", .value = .{ .").unwrap();
        let value = if rest.starts_with("boolean") {
            None
        } else if let Some(n) = rest.strip_prefix("numeric = ") {
            Some(n.split(' ').next().unwrap().to_owned())
        } else {
            let lit = rest.strip_prefix("string = \"").unwrap();
            let lit = &lit[..lit.rfind("\" } },").unwrap()];
            // Zig escapes in this file: \\ and \" only.
            let raw = lit
                .replace("\\\\", "\u{0}")
                .replace("\\\"", "\"")
                .replace('\u{0}', "\\");
            Some(if raw.contains('%') {
                raw
            } else {
                let mut v = raw.replace("\\E", "\x1b");
                if let Some(c) = v.strip_prefix('^').and_then(|r| r.chars().next()) {
                    let ctl = if c == '?' { 0x7f } else { c as u8 - 64 };
                    v = format!("{}{}", char::from(ctl), &v[2..]);
                }
                v
            })
        };
        caps.push((name.to_owned(), value));
    }
    caps
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02X}")).collect()
}

#[test]
fn term_xtgettcap_matches_ghostty_terminfo() {
    let caps = ghostty_terminfo();
    assert_eq!(caps.len(), 268, "ghostty.zig's capabilities");
    assert_eq!(salsa_term::terminfo::capability_names().count(), 268);
    let mut t = Terminal::new(80, 24, 100).unwrap();
    for (name, value) in &caps {
        let h = hex(name);
        let want = match value {
            None => format!("{E}P1+r{h}{ST}"),
            Some(v) if name == "Ms" => {
                assert!(v.contains('%'));
                format!("{E}P0+r{h}{ST}")
            }
            Some(v) => format!("{E}P1+r{h}={}{ST}", hex(v)),
        };
        assert_eq!(reply(&mut t, &format!("{E}P+q{h}{ST}")), want, "{name}");
        // Request hex is case-insensitive.
        let lower = h.to_lowercase();
        assert_eq!(reply(&mut t, &format!("{E}P+q{lower}{ST}")), want, "{name}");
    }
    assert_eq!(
        reply(
            &mut t,
            &format!("{E}P+q{};{};{}{ST}", hex("TN"), hex("Co"), hex("RGB"))
        ),
        format!(
            "{E}P1+r{}={}{ST}{E}P1+r{}={}{ST}{E}P1+r{}={}{ST}",
            hex("TN"),
            hex("xterm-256color"),
            hex("Co"),
            hex("256"),
            hex("RGB"),
            hex("8")
        )
    );
    // Ms follows the policy.
    let policy = Policy {
        clipboard_write: true,
        ..Policy::default()
    };
    let mut allowed = Terminal::with(80, 24, 100, Appearance::default(), policy).unwrap();
    let ms = caps
        .iter()
        .find(|(n, _)| n == "Ms")
        .unwrap()
        .1
        .clone()
        .unwrap();
    assert_eq!(
        reply(&mut allowed, &format!("{E}P+q4D73{ST}")),
        format!("{E}P1+r4D73={}{ST}", hex(&ms))
    );
}

/// A name that isn't hex is never echoed: its bytes would reach the shell as typed input.
#[test]
fn term_xtgettcap_echoes_only_hex() {
    let mut t = Terminal::new(80, 24, 100).unwrap();
    let request = format!("{E}P+q\x15ID>X\r;78787878;7;ZZ;54 4E;\x07{ST}");
    assert_eq!(reply(&mut t, &request), format!("{E}P0+r78787878{ST}"));
}

fn checksum(t: &mut Terminal, rect: &str) -> String {
    let r = reply(t, &format!("\x1b[1;0;{rect}*y"));
    r.strip_prefix("\x1bP1!~")
        .and_then(|r| r.strip_suffix("\x1b\\"))
        .unwrap_or_else(|| panic!("a bad reply {r:?}"))
        .to_owned()
}

#[test]
fn term_decrqcra_checksums() {
    let mut t = Terminal::new(10, 5, 100).unwrap();
    t.feed(b"AB\r\n  C").unwrap();
    // Plain rectangles: rows 1-2, columns 1-3. Empty cells count as spaces.
    assert_eq!(checksum(&mut t, "1;1;1;1"), "0041");
    assert_eq!(
        checksum(&mut t, "1;1;1;3"),
        format!("{:04X}", 0x41 + 0x42 + 0x20)
    );
    assert_eq!(checksum(&mut t, "2;3;2;3"), "0043");
    assert_eq!(
        checksum(&mut t, "1;1;2;3"),
        format!("{:04X}", 0x41 + 0x42 + 0x20 + 0x20 + 0x20 + 0x43)
    );
    // Defaults: the whole screen, 50 cells of which 3 hold text.
    let whole = 0x41 + 0x42 + 0x43 + 47 * 0x20;
    assert_eq!(checksum(&mut t, ""), format!("{whole:04X}"));
    assert_eq!(checksum(&mut t, "0;0;0;0"), format!("{whole:04X}"));
    assert_eq!(reply(&mut t, "\x1b[*y"), format!("{E}P0!~{whole:04X}{ST}"));
    // Clipped to the screen; an empty rectangle sums to 0.
    // Rows 2–5, columns 3–10: 32 cells, one of them C.
    assert_eq!(
        checksum(&mut t, "2;3;99;99"),
        format!("{:04X}", 0x43 + 31 * 0x20)
    );
    assert_eq!(checksum(&mut t, "3;1;2;1"), "0000");
    assert_eq!(checksum(&mut t, "9;9;9;9"), "0000");
    // The largest a parameter gets, as the top and the left: past the screen, so empty.
    assert_eq!(checksum(&mut t, "65535;1;65535;1"), "0000");
    assert_eq!(checksum(&mut t, "1;65535;1;65535"), "0000");
    t.feed(b"\x1b[2;4r\x1b[?6h").unwrap();
    assert_eq!(checksum(&mut t, "65535;65535;65535;65535"), "0000");
    t.feed(b"\x1b[?6l\x1b[r").unwrap();
    // Wide characters: the base codepoint, and the spacer counts as a space.
    t.feed("\x1b[2J\x1b[H中x".as_bytes()).unwrap();
    assert_eq!(
        checksum(&mut t, "1;1;1;1"),
        format!("{:04X}", '中' as u32 & 0xffff)
    );
    assert_eq!(checksum(&mut t, "1;2;1;2"), "0020");
    assert_eq!(checksum(&mut t, "1;3;1;3"), "0078");
    // Combining marks: only the base codepoint.
    t.feed("\x1b[2J\x1b[He\u{301}".as_bytes()).unwrap();
    assert_eq!(checksum(&mut t, "1;1;1;1"), "0065");
    // The sum wraps at 0x10000.
    let mut big = Terminal::new(100, 10, 100).unwrap();
    big.feed("\x1b[H".as_bytes()).unwrap();
    big.feed("\u{ffff}".repeat(2).as_bytes()).unwrap();
    assert_eq!(
        checksum(&mut big, "1;1;1;2"),
        format!("{:04X}", (0xffff_u32 * 2) & 0xffff)
    );

    // DECOM: relative to the margins, and clipped to them (esctest's DECOM DECRQCRA).
    let mut t = Terminal::new(20, 10, 100).unwrap();
    t.feed(b"\x1b[5;5HX\x1b[6;6HY\x1b[5;7r\x1b[?69h\x1b[5;7s\x1b[?6h")
        .unwrap();
    assert_eq!(checksum(&mut t, "1;1;1;1"), "0058");
    assert_eq!(checksum(&mut t, "2;2;2;2"), "0059");
    // The defaults are the margins: 3 × 3 cells.
    assert_eq!(
        checksum(&mut t, ""),
        format!("{:04X}", 0x58 + 0x59 + 7 * 0x20)
    );
    // Clipped to the margins.
    assert_eq!(
        checksum(&mut t, "1;1;9;9"),
        format!("{:04X}", 0x58 + 0x59 + 7 * 0x20)
    );
    assert_eq!(checksum(&mut t, "4;1;4;1"), "0000");
    // Without DECLRMM, only the top and bottom margins apply.
    t.feed(b"\x1b[?6l\x1b[?69l\x1b[5;7r\x1b[?6h").unwrap();
    assert_eq!(checksum(&mut t, "1;5;1;5"), "0058");
}

#[test]
fn term_pinned_modes_stay_off() {
    let mut t = Terminal::new(80, 24, 100).unwrap();
    t.feed(b"hello\x1b[3;5Hworld").unwrap();
    let before = t.snapshot().unwrap();
    // In one feed: allow 80⇄132, then DECCOLM. Nothing resizes or clears.
    t.feed(b"\x1b[?40h\x1b[?3h").unwrap();
    let after = t.snapshot().unwrap();
    assert_eq!((after.cols, after.rows), (80, 24));
    assert_eq!(after.lines(), before.lines());
    assert_eq!(t.resized_back, 0, "the engine never resized");
    // Grapheme clustering stays off, set alone, in a list, or restored.
    t.feed(b"\x1b[?2027h").unwrap();
    assert!(!t.dec_mode(2027));
    t.feed(b"\x1b[?25;2027;40h").unwrap();
    assert!(!t.dec_mode(2027) && !t.dec_mode(40));
    t.feed(b"\x1b[?2027;40s\x1b[?2027;40r\x1bc").unwrap();
    assert!(!t.dec_mode(2027) && !t.dec_mode(40));
    // Split across feeds.
    t.feed(b"\x1b[?4").unwrap();
    t.feed(b"0h\x1b[?3h").unwrap();
    assert_eq!((t.cols(), t.rows()), (80, 24));
    // DECRQM reports both reset.
    assert_eq!(
        reply(&mut t, "\x1b[?40h\x1b[?2027h\x1b[?40$p\x1b[?2027$p"),
        "\x1b[?40;2$y\x1b[?2027;2$y"
    );
}

#[test]
fn term_appearance_drives_answers() {
    let mut t = terminal();
    let queries =
        "\x1b]4;1;?\x1b\\\x1b]10;?\x1b\\\x1b]11;?\x1b\\\x1b]12;?\x1b\\\x1b[?996n\x1b[14t\x1b[16t";
    assert_eq!(
        reply(&mut t, queries),
        "\x1b]4;1;rgb:aaaa/0000/1111\x1b\\\x1b]10;rgb:1111/2222/3333\x1b\\\
         \x1b]11;rgb:f0f0/e0e0/d0d0\x1b\\\x1b]12;rgb:4444/5555/6666\x1b\\\
         \x1b[?997;2n\x1b[4;432;720t\x1b[6;18;9t"
    );
    // A new theme and cell size: every answer follows, at once.
    let mut theme = THEME;
    theme[0] = 0xABCDEF;
    theme[1] = 0x101010;
    theme[2] = 0x00FF00;
    theme[4] = 0x123456;
    t.set_appearance(Appearance {
        theme,
        cell_px: [10, 20],
    })
    .unwrap();
    assert_eq!(t.take_responses(), b"", "no report without mode 2031");
    assert_eq!(
        reply(&mut t, queries),
        "\x1b]4;1;rgb:1212/3434/5656\x1b\\\x1b]10;rgb:abab/cdcd/efef\x1b\\\
         \x1b]11;rgb:1010/1010/1010\x1b\\\x1b]12;rgb:0000/ffff/0000\x1b\\\
         \x1b[?997;1n\x1b[4;480;800t\x1b[6;20;10t"
    );
    // With mode 2031, a scheme flip is reported, and the same scheme isn't.
    t.feed(b"\x1b[?2031h").unwrap();
    t.set_appearance(Appearance {
        theme: THEME,
        cell_px: [10, 20],
    })
    .unwrap();
    assert_eq!(t.take_responses(), b"\x1b[?997;2n");
    let mut lighter = THEME;
    lighter[1] = 0xFFFFFF;
    t.set_appearance(Appearance {
        theme: lighter,
        cell_px: [9, 18],
    })
    .unwrap();
    assert_eq!(t.take_responses(), b"", "still light");
    t.set_appearance(Appearance::default()).unwrap();
    assert_eq!(t.take_responses(), b"\x1b[?997;1n");
    // Off again: no report.
    t.feed(b"\x1b[?2031l").unwrap();
    t.set_appearance(Appearance {
        theme: THEME,
        cell_px: [9, 18],
    })
    .unwrap();
    assert_eq!(t.take_responses(), b"");
}

/// An escape-heavy random stream, as pieces that are each whole: text, controls, and every kind
/// of sequence, including titles with odd terminators, C1 bytes and invalid UTF-8.
fn escape_heavy(rng: &mut Rng, pieces: usize) -> Vec<Vec<u8>> {
    const TEXT: &[&str] = &[
        "a", "hello ", "中", "é", "\r\n", "\t", "\x08", "*", "**", "\u{9c}",
    ];
    let mut out = Vec::new();
    for _ in 0..pieces {
        let title = |rng: &mut Rng| -> Vec<u8> {
            let n = match rng.range(0, 9) {
                0 => rng.range(1000, 1100),
                1 => rng.range(2040, 2060),
                _ => rng.range(0, 12),
            };
            let mut t: Vec<u8> = (0..n).map(|i| b'a' + (i % 26) as u8).collect();
            match rng.range(0, 7) {
                0 => t.extend_from_slice(&[0xff, 0xfe]),
                1 => t.extend_from_slice("ü\u{9c}x".as_bytes()),
                2 => t.insert(t.len() / 2, 0x07 + rng.range(1, 3) as u8),
                3 => t.extend_from_slice(&[0x9c]),
                _ => {}
            }
            t
        };
        let piece: Vec<u8> = match rng.range(0, 24) {
            0..=5 => rng.pick(TEXT).as_bytes().to_vec(),
            6 | 7 => {
                let cmd = rng.pick(&["0", "2", "1", "02", "2", "0"]).to_string();
                let term: &[u8] = rng.pick(&[&b"\x07"[..], b"\x1b\\", b"\x18", b"\x1a", b"\x1b[m"]);
                [
                    b"\x1b]".to_vec(),
                    cmd.into_bytes(),
                    b";".to_vec(),
                    title(rng),
                    term.to_vec(),
                ]
                .concat()
            }
            8 => [b"\x9d2;".to_vec(), title(rng), b"\x07".to_vec()].concat(),
            9 => b"\x1bc".to_vec(),
            10 => format!("\x1b[{};{}H", rng.range(1, 30), rng.range(1, 90)).into_bytes(),
            11 => format!("\x1b[{}m", rng.range(0, 107)).into_bytes(),
            12 => rng
                .pick(&[
                    &b"\x1bP$qm\x1b\\"[..],
                    b"\x1bP+q544e\x1b\\",
                    b"\x1bPq#0~~\x1b\\",
                    b"\x90+q78\x9c",
                ])
                .to_vec(),
            13 => rng
                .pick(&[
                    &b"\x1b_Gi=1;AAAA\x1b\\"[..],
                    b"\x1b^pm\x9c",
                    b"\x1bXsos\x18",
                    b"\x9fG\x07x\x9c",
                ])
                .to_vec(),
            14 => rng
                .pick(&[
                    &b"\x1b[?25l"[..],
                    b"\x1b[?25h",
                    b"\x1b[?1049h",
                    b"\x1b[?1049l",
                    b"\x1b[?2026h",
                    b"\x1b[?2026l",
                    b"\x1b[?2027h",
                    b"\x1b[?40h\x1b[?3h",
                ])
                .to_vec(),
            15 => rng
                .pick(&[
                    &b"\x1b]8;;https://e.x/a\x1b\\L\x1b]8;;\x1b\\"[..],
                    b"\x1b]8;;file:///x\x07F\x1b]8;;\x07",
                    b"\x1b]52;c;aGk=\x07",
                    b"\x1b]52;c;?\x07",
                    b"\x1b]1337;File=:AA\x07",
                ])
                .to_vec(),
            16 => rng
                .pick(&[
                    &b"\x1b[1;2;3;4;5;6;7;8;9;10;11;12;13;14;15;16;17;18;19;20;21;22;23;24;25m"[..],
                    b"\x1b[38:2::1:2:3m",
                    b"\x1b[1:2H",
                    b"\x1b[?1;2$p",
                    b"\x1b[>c",
                    b"\x1b[6n",
                ])
                .to_vec(),
            17 => rng
                .pick(&[
                    &b"\x1b(0lq\x1b(B"[..],
                    b"\x1b#8",
                    b"\x1b7\x1b8",
                    b"\x1bD\x1bM",
                    b"\x1b\x1b[m",
                    b"\x1b[\x1b]2;x\x07",
                ])
                .to_vec(),
            18 => rng
                .pick(&[
                    &b"\x1b[!p"[..],
                    b"\x1b[4h",
                    b"\x1b[4l",
                    b"\x1b[5;10r",
                    b"\x1b[r",
                    b"\x1b[?6h",
                    b"\x1b[?6l",
                ])
                .to_vec(),
            19 => vec![rng.range(0x80, 0xff) as u8],
            20 => rng
                .pick(&[
                    &b"**\x18B00"[..],
                    b"**\x18B01",
                    b"\x1b[2J",
                    b"\x1b[K",
                    b"\x7f",
                ])
                .to_vec(),
            21 => rng
                .pick(&[
                    &b"\x1b]2;a\x1b\\"[..],
                    b"\x1b]0;\x07",
                    b"\x1b]2\x07",
                    b"\x1b]22;x\x07",
                    b"\x1b]21;?\x07",
                ])
                .to_vec(),
            22 => rng.pick(&[&b"\x9b31m"[..], b"\x9bH", b"\x9b?25h"]).to_vec(),
            _ => "x".repeat(rng.range(1, 120)).into_bytes(),
        };
        out.push(piece);
    }
    out
}

/// Feeds `data` in random chunks, checking after each feed that the scanner's title is the
/// engine's.
fn feed_checking_title(t: &mut Terminal, data: &[u8], rng: &mut Rng, what: &str) -> Vec<u8> {
    let mut replies = Vec::new();
    let mut rest = data;
    while !rest.is_empty() {
        let n = rng.range(1, 300).min(rest.len());
        t.feed(&rest[..n]).unwrap();
        replies.extend(t.take_responses());
        assert_eq!(t.scanned_title(), t.title(), "{what}: the titles disagree");
        rest = &rest[n..];
    }
    replies
}

#[test]
fn term_scanner_agrees_with_engine() {
    // The fixtures.
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/term");
    let mut fixtures = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "bin") {
            let data = std::fs::read(&path).unwrap();
            let mut t = Terminal::new(80, 24, 1000).unwrap();
            let mut rng = Rng::new(data.len() as u64);
            feed_checking_title(&mut t, &data, &mut rng, &path.display().to_string());
            fixtures += 1;
        }
    }
    assert!(fixtures >= 9);

    // 10,000 seeded escape-heavy streams, with queries Salsa or the engine answer embedded
    // between their pieces, each tagged with a number of its own.
    let mut asked = 0;
    for seed in 0..10_000u64 {
        let mut rng = Rng::new(seed);
        let mut t = Terminal::new(80, 24, 100).unwrap();
        let mut data = Vec::new();
        let mut ids = Vec::new();
        for (i, piece) in escape_heavy(&mut rng, 24).into_iter().enumerate() {
            data.extend(piece);
            if rng.chance(15) {
                let id = 30_000 + i as u16;
                let q = match rng.range(0, 2) {
                    0 => format!("\x1b[{id}$p"),
                    1 => format!("\x1b[{id};0;1;1;1;1*y"),
                    _ => format!("\x1b[?{id}$p"),
                };
                data.extend(q.as_bytes());
                ids.push(id);
            }
        }
        let replies = feed_checking_title(&mut t, &data, &mut rng, &format!("stream {seed}"));
        let text = String::from_utf8_lossy(&replies);
        for id in &ids {
            let count = text.matches(&format!("[{id};0$y")).count()
                + text.matches(&format!("P{id}!~")).count()
                + text.matches(&format!("[?{id};0$y")).count();
            assert_eq!(
                count, 1,
                "stream {seed}: query {id} got {count} replies: {text:?}"
            );
            asked += 1;
        }
    }
    assert!(asked > 10_000, "only {asked} queries");
}
