//! The differential fuzz's stream: deterministic per seed, and over seeds
//! 0–999 it contains every construct the spec lists.

use salsa_term::differential::{Rng, fuzz_stream};

/// Whether `s` has an OSC that starts with `prefix`, whose body (up to BEL or ST) satisfies
/// `body`, ended by `end`.
fn osc(s: &str, prefix: &str, end: &str, body: impl Fn(&str) -> bool) -> bool {
    s.match_indices(prefix).any(|(i, _)| {
        let rest = &s[i + prefix.len()..];
        let stop = rest.find(['\x07', '\x1b']).unwrap_or(rest.len());
        rest[stop..].starts_with(end) && body(&rest[..stop])
    })
}

/// Whether `s` has `CSI <digits> <fin>`.
fn csi(s: &str, fin: char) -> bool {
    s.match_indices("\x1b[").any(|(i, _)| {
        let rest = &s[i + 2..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        rest[digits..].starts_with(fin)
    })
}

/// Whether a stream for a terminal this many columns wide contains a construct.
type Check = Box<dyn Fn(&str, u16) -> bool>;

#[test]
fn term_fuzz_stream_covers_constructs() {
    assert_eq!(fuzz_stream(7, 2048, 40, 10), fuzz_stream(7, 2048, 40, 10));
    assert_ne!(fuzz_stream(7, 2048, 40, 10), fuzz_stream(8, 2048, 40, 10));

    let mut checks: Vec<(String, Check)> = Vec::new();
    let mut add = |name: &str, f: Check| checks.push((name.into(), f));
    for code in ["4", "10", "11", "12"] {
        let prefix = format!("\x1b]{code};");
        for (end, end_name) in [("\x07", "BEL"), ("\x1b\\", "ST")] {
            for form in ["rgb:", "#"] {
                let p = prefix.clone();
                add(
                    &format!("OSC {code} set {form} {end_name}"),
                    Box::new(move |s, _| osc(s, &p, end, |b| b.contains(form) && !b.contains('?'))),
                );
            }
            let p = prefix.clone();
            add(
                &format!("OSC {code} query {end_name}"),
                Box::new(move |s, _| osc(s, &p, end, |b| b.ends_with('?'))),
            );
        }
    }
    add(
        "OSC 4 with several entries",
        Box::new(|s, _| osc(s, "\x1b]4;", "", |b| b.matches(';').count() >= 3)),
    );
    add(
        "OSC 104",
        Box::new(|s, _| osc(s, "\x1b]104", "", str::is_empty)),
    );
    add(
        "OSC 104;n",
        Box::new(|s, _| osc(s, "\x1b]104;", "", |b| !b.is_empty())),
    );
    for code in ["110", "111", "112"] {
        add(
            &format!("OSC {code}"),
            Box::new(move |s, _| osc(s, &format!("\x1b]{code}"), "", str::is_empty)),
        );
    }
    for (base, kind) in [("a", "narrow"), ("中", "wide")] {
        for (vs, name) in [("\u{fe0e}", "VS15"), ("\u{fe0f}", "VS16")] {
            let needle = format!("{base}{vs}");
            add(
                &format!("{name} after a {kind} base"),
                Box::new(move |s, _| s.contains(&needle)),
            );
        }
    }
    for (base, kind) in [("❤", "narrow"), ("😀", "wide")] {
        add(
            &format!("VS16 after a {kind} base in the last column"),
            Box::new(move |s, cols| s.contains(&format!(";{cols}H{base}\u{fe0f}"))),
        );
    }
    add(
        "a ZWJ sequence",
        Box::new(|s, _| s.contains("👩\u{200d}💻")),
    );
    add(
        "a regional-indicator pair",
        Box::new(|s, _| s.contains("🇯🇵")),
    );
    add(
        "a regional-indicator run",
        Box::new(|s, _| s.contains("🇦🇧🇨")),
    );
    add("a combining mark", Box::new(|s, _| s.contains("e\u{301}")));
    for (mode, name) in [("l", "off"), ("h", "on")] {
        add(
            &format!("a wide character in the last column, autowrap {name}"),
            Box::new(move |s, cols| {
                ["中", "😀", "👍", "가"].iter().any(|w| {
                    s.contains(&format!("\x1b[?7{mode}")) && s.contains(&format!(";{cols}H{w}"))
                })
            }),
        );
    }
    add(
        "DEC special graphics",
        Box::new(|s, _| s.contains("\x1b(0")),
    );
    add("HTS", Box::new(|s, _| s.contains("\x1bH")));
    add("TBC 0", Box::new(|s, _| s.contains("\x1b[0g")));
    add("TBC 3", Box::new(|s, _| s.contains("\x1b[3g")));
    add("insert mode", Box::new(|s, _| s.contains("\x1b[4h")));
    for (fin, name) in [
        ('@', "ICH"),
        ('P', "DCH"),
        ('L', "IL"),
        ('M', "DL"),
        ('X', "ECH"),
        ('b', "REP"),
        ('S', "CSI S"),
        ('T', "CSI T"),
    ] {
        add(name, Box::new(move |s, _| csi(s, fin)));
    }
    add(
        "DECSTBM with DECSLRM",
        Box::new(|s, _| {
            s.match_indices("\x1b[?69h\x1b[").any(|(i, _)| {
                let rest = &s[i..];
                rest.find('s')
                    .is_some_and(|e| rest[e..].starts_with("s\x1b[") && rest[e..].contains('r'))
            })
        }),
    );
    add("origin mode", Box::new(|s, _| s.contains("\x1b[?6h")));
    add("DECALN", Box::new(|s, _| s.contains("\x1b#8")));
    add("RIS", Box::new(|s, _| s.contains("\x1bc")));
    for mode in ["47", "1047", "1049"] {
        for set in ["h", "l"] {
            let needle = format!("\x1b[?{mode}{set}");
            add(
                &format!("mode {mode}{set}"),
                Box::new(move |s, _| s.contains(&needle)),
            );
        }
    }
    for (needle, name) in [
        ("\x1b7", "DECSC"),
        ("\x1b8", "DECRC"),
        ("\x1b[s", "SCOSC"),
        ("\x1b[u", "SCORC"),
        ("\x1b[?1048h", "mode 1048"),
        ("\x1b[?2027h", "a program setting mode 2027"),
    ] {
        add(name, Box::new(move |s, _| s.contains(needle)));
    }

    let mut missing: Vec<&str> = checks.iter().map(|(n, _)| n.as_str()).collect();
    for seed in 0..1000u64 {
        let mut rng = Rng::new(seed);
        let cols = rng.range(8, 120) as u16;
        let rows = rng.range(2, 50) as u16;
        let stream = fuzz_stream(seed, 2048, cols, rows);
        let s = String::from_utf8_lossy(&stream);
        missing.retain(|name| {
            let (_, check) = checks.iter().find(|(n, _)| n == name).unwrap();
            !check(&s, cols)
        });
    }
    assert!(missing.is_empty(), "seeds 0–999 never contain: {missing:?}");
}
