//! The side-effect policy: detection, links and clipboard writes.

use salsa_term::differential::check_restricted;
use salsa_term::{Appearance, Kind, Policy, PolicyEvent, Terminal, encode_diff};

fn with(policy: Policy) -> Terminal {
    Terminal::with(80, 24, 100, Appearance::default(), policy).unwrap()
}

fn blocked(kind: Kind, detail: &str, bytes: usize) -> PolicyEvent {
    PolicyEvent {
        kind,
        allowed: false,
        detail: detail.into(),
        bytes,
    }
}

/// Base64, for OSC 52 payloads.
fn b64(data: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(A[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[test]
fn term_policy_detects_side_effects() {
    let osc52 = format!("\x1b]52;c;{}\x07", b64(b"secret"));
    let copy = format!("\x1b]1337;Copy=:{}\x07", b64(b"secret"));
    // (input, kind, detail, the side effect's own sequence: its length is `bytes`).
    let zm = "**\x18B0".to_owned() + "0";
    let cases: Vec<(String, Kind, &str, String)> = vec![
        (
            osc52.clone(),
            Kind::ClipboardWrite,
            "clipboard",
            "secret".into(),
        ),
        (copy, Kind::ClipboardWrite, "clipboard", "secret".into()),
        (
            "\x1b]52;c;?\x1b\\".into(),
            Kind::ClipboardRead,
            "clipboard",
            "\x1b]52;c;?\x1b\\".into(),
        ),
        (
            "\x1b]52;;?\x07".into(),
            Kind::ClipboardRead,
            "clipboard",
            "\x1b]52;;?\x07".into(),
        ),
        (
            "\x1b]8;;file:///etc/passwd\x1b\\F\x1b]8;;\x1b\\".into(),
            Kind::Hyperlink,
            "file",
            "\x1b]8;;file:///etc/passwd\x1b\\".into(),
        ),
        (
            "\x1b]8;id=x;JavaScript:alert(1)\x07J\x1b]8;;\x07".into(),
            Kind::Hyperlink,
            "javascript",
            "\x1b]8;id=x;JavaScript:alert(1)\x07".into(),
        ),
        (
            "\x1b]8;;not a link\x07N\x1b]8;;\x07".into(),
            Kind::Hyperlink,
            "invalid",
            "\x1b]8;;not a link\x07".into(),
        ),
        (
            "\x1b]1337;File=name=eA==;size=3:AAAA\x07".into(),
            Kind::FileTransfer,
            "osc1337",
            "\x1b]1337;File=name=eA==;size=3:AAAA\x07".into(),
        ),
        (
            "\x1b]1337;file=inline=1:AAAA\x1b\\".into(),
            Kind::FileTransfer,
            "osc1337",
            "\x1b]1337;file=inline=1:AAAA\x1b\\".into(),
        ),
        (
            "rz\r**\x18B00000000000000\r\u{8a}\x11".into(),
            Kind::FileTransfer,
            "zmodem",
            zm.clone(),
        ),
        (
            "**\x18B0100000023be50\r\n".into(),
            Kind::FileTransfer,
            "zmodem",
            zm,
        ),
        (
            "\x1b_Gi=1,a=q;AAAA\x1b\\".into(),
            Kind::Graphics,
            "kitty",
            "\x1b_Gi=1,a=q;AAAA\x1b\\".into(),
        ),
        (
            "\x1bPq#0;2;0;0;0#0~~@@vv@@~~$\x1b\\".into(),
            Kind::Graphics,
            "sixel",
            "\x1bPq#0;2;0;0;0#0~~@@vv@@~~$\x1b\\".into(),
        ),
        (
            "\x1bP0;0;0q#0~\x1b\\".into(),
            Kind::Graphics,
            "sixel",
            "\x1bP0;0;0q#0~\x1b\\".into(),
        ),
    ];
    let cases: Vec<(String, PolicyEvent)> = cases
        .into_iter()
        .map(|(input, kind, detail, seq)| (input, blocked(kind, detail, seq.len())))
        .collect();
    for (input, want) in cases {
        let mut t = Terminal::new(80, 24, 100).unwrap();
        t.feed(input.as_bytes()).unwrap();
        assert_eq!(t.take_policy_events(), [want], "{input:?}");
        // Nothing answers: no reply reaches the program.
        assert_eq!(t.take_responses(), b"", "{input:?}");
        assert!(t.take_clipboard().is_empty());
        // The client gets only the restricted subset.
        let cur = t.snapshot().unwrap();
        let diff = encode_diff(None, &cur, &t);
        check_restricted(&diff.data).unwrap_or_else(|e| panic!("{input:?}: {e}"));
        assert!(!String::from_utf8_lossy(&diff.data).contains("secret"));
    }

    // Split across feeds, each still once.
    let mut t = Terminal::new(80, 24, 100).unwrap();
    for piece in [
        "\x1b]52;c",
        ";?\x1b",
        "\\**",
        "\x18B",
        "00\x1b_G",
        "a=q\x1b\\",
    ] {
        t.feed(piece.as_bytes()).unwrap();
    }
    let kinds: Vec<Kind> = t.take_policy_events().iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        [Kind::ClipboardRead, Kind::FileTransfer, Kind::Graphics]
    );

    // No events for what the policy allows or what isn't a side effect.
    let mut t = Terminal::new(80, 24, 100).unwrap();
    let benign = "\x1b]8;;https://example.com\x1b\\L\x1b]8;;\x1b\\\x1b]2;title\x07\x1bP$qm\x1b\\\
                  \x1bP+q544E\x1b\\\x1b]1337;CurrentDir=/tmp\x07** B00 *\x18B2\x1b^G\x1b\\";
    t.feed(benign.as_bytes()).unwrap();
    assert_eq!(t.take_policy_events(), []);
    // In the ground state a raw C1 byte is text: `0x9F G` is no APC.
    t.feed("\u{9f}G".as_bytes()).unwrap();
    t.feed(&[0x9f, b'G', 0x9c]).unwrap();
    assert_eq!(t.take_policy_events(), []);
}

#[test]
fn term_hyperlink_scheme_allowlist() {
    let link = |uri: &str| format!("\x1b]8;;{uri}\x1b\\T\x1b]8;;\x1b\\\r\n");
    let check = |policy: Policy, uri: &str, allowed: bool| {
        let mut t = with(policy);
        t.feed(link(uri).as_bytes()).unwrap();
        let events = t.take_policy_events();
        let cell = t.snapshot().unwrap().row(0)[0].clone();
        assert_eq!(&*cell.text, "T");
        if allowed {
            assert_eq!(cell.link.as_deref(), Some(uri), "{uri}");
            assert_eq!(events, [], "{uri}");
        } else {
            assert_eq!(cell.link, None, "{uri}");
            assert_eq!(events.len(), 1, "{uri}");
            assert_eq!(events[0].kind, Kind::Hyperlink);
        }
        events
    };
    // The default: http and https, case-insensitively.
    for uri in [
        "https://example.com/a",
        "http://x",
        "HTTPS://EXAMPLE.COM",
        "Http://x",
    ] {
        check(Policy::default(), uri, true);
    }
    for (uri, detail) in [
        ("ssh://host", "ssh"),
        ("mailto:me@example.com", "mailto"),
        ("FILE:///etc", "file"),
        ("javascript:x", "javascript"),
        ("https://a b", "invalid"),
        ("//no-scheme", "invalid"),
    ] {
        let events = check(Policy::default(), uri, false);
        assert_eq!(events[0].detail, detail, "{uri}");
    }
    // A configured list replaces the default.
    let ssh = Policy {
        clipboard_write: false,
        hyperlink_schemes: vec!["ssh".into(), "mailto".into()],
    };
    check(ssh.clone(), "ssh://host/x", true);
    check(ssh.clone(), "SSH://host/x", true);
    check(ssh.clone(), "mailto:me@example.com", true);
    let events = check(ssh.clone(), "https://example.com", false);
    assert_eq!(events[0].detail, "https");
    // Too long for the engine's OSC buffer: the engine drops it, so there is neither a link nor
    // anything to report.
    let long = format!("ssh://{}", "a".repeat(2050));
    let mut t = with(ssh.clone());
    t.feed(link(&long).as_bytes()).unwrap();
    assert_eq!(t.snapshot().unwrap().row(0)[0].link, None);
    assert_eq!(t.take_policy_events(), []);
    let none = Policy {
        clipboard_write: false,
        hyperlink_schemes: vec![],
    };
    check(none, "https://example.com", false);
    // The detail is the scheme, lowercased, cut to 32 characters.
    let scheme = format!("X{}", "y".repeat(40));
    let events = check(Policy::default(), &format!("{scheme}:z"), false);
    assert_eq!(events[0].detail, format!("x{}", "y".repeat(31)));
}

#[test]
fn term_clipboard_write_policy() {
    let allow = Policy {
        clipboard_write: true,
        ..Policy::default()
    };
    let write = |t: &mut Terminal, pc: &str, data: &[u8]| {
        t.feed(format!("\x1b]52;{pc};{}\x07", b64(data)).as_bytes())
            .unwrap();
        (t.take_policy_events(), t.take_clipboard())
    };
    // Deny (the default): blocked, nothing reaches the controller.
    let mut t = with(Policy::default());
    let (events, clip) = write(&mut t, "c", "héllo".as_bytes());
    assert_eq!(events, [blocked(Kind::ClipboardWrite, "clipboard", 6)]);
    assert!(clip.is_empty());

    // Allow-write: allowed, and the text goes to the controller.
    let mut t = with(allow.clone());
    let (events, clip) = write(&mut t, "c", "héllo".as_bytes());
    assert_eq!(
        events,
        [PolicyEvent {
            kind: Kind::ClipboardWrite,
            allowed: true,
            detail: "clipboard".into(),
            bytes: 6,
        }]
    );
    assert_eq!(clip, ["héllo"]);
    // OSC 1337 Copy too.
    t.feed(format!("\x1b]1337;Copy=:{}\x07", b64(b"two")).as_bytes())
        .unwrap();
    assert_eq!(t.take_clipboard(), ["two"]);
    assert!(t.take_policy_events()[0].allowed);

    // Only the standard clipboard: primary and selection are blocked, even with allow-write.
    for (pc, detail) in [("p", "primary"), ("s", "selection")] {
        let (events, clip) = write(&mut t, pc, b"x");
        assert_eq!(events, [blocked(Kind::ClipboardWrite, detail, 1)], "{pc}");
        assert!(clip.is_empty());
    }

    // At most 1 MiB.
    let max = vec![b'a'; 1024 * 1024];
    let (events, clip) = write(&mut t, "c", &max);
    assert!(events[0].allowed, "exactly 1 MiB is allowed");
    assert_eq!(clip[0].len(), max.len());
    let over = vec![b'a'; 1024 * 1024 + 1];
    let (events, clip) = write(&mut t, "c", &over);
    assert_eq!(
        events,
        [blocked(Kind::ClipboardWrite, "too_large", over.len())]
    );
    assert!(clip.is_empty());

    // Text only: contents that aren't UTF-8 are blocked.
    let (events, clip) = write(&mut t, "c", &[0xff, 0xfe, 0x00, 0x80]);
    assert_eq!(events, [blocked(Kind::ClipboardWrite, "not_text", 0)]);
    assert!(clip.is_empty());

    // An empty write (clearing the clipboard) is a write of no text.
    t.feed(b"\x1b]52;c;\x07").unwrap();
    assert_eq!(t.take_clipboard(), [""]);
    // A read is never a write, under any policy.
    t.feed(b"\x1b]52;c;?\x07").unwrap();
    assert!(t.take_clipboard().is_empty());
    assert_eq!(
        t.take_policy_events(),
        [
            PolicyEvent {
                kind: Kind::ClipboardWrite,
                allowed: true,
                detail: "clipboard".into(),
                bytes: 0,
            },
            blocked(Kind::ClipboardRead, "clipboard", 9),
        ]
    );
}
