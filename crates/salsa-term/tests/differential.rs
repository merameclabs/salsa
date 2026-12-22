//! Differential tests: PTY output through engine → diff → client model, with zero divergence
//! (spec task 3).

use std::path::PathBuf;

use salsa_term::differential::{Rng, Session, check_restricted, random_stream, replay};

const FIXTURES: [&str; 9] = [
    "ls-color",
    "vim",
    "htop",
    "less",
    "unicode-wide",
    "alt-screen",
    "truecolor",
    "long-wrap",
    "scroll-burst",
];

fn fixture(name: &str) -> (Vec<u8>, u16, u16) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/term");
    let data = std::fs::read(dir.join(format!("{name}.bin"))).unwrap();
    let meta: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{name}.json"))).unwrap())
            .unwrap();
    let num = |key: &str| u16::try_from(meta[key].as_u64().unwrap()).unwrap();
    (data, num("cols"), num("rows"))
}

fn assert_clean(what: &str, s: &Session) {
    let r = &s.result;
    assert!(
        r.divergent_cells == 0 && r.divergent_state == 0,
        "{what}: {} divergent cells, {} divergent states over {} diffs\n{}",
        r.divergent_cells,
        r.divergent_state,
        r.diffs,
        r.first_divergence.as_deref().unwrap_or("")
    );
    assert!(
        r.violations.is_empty(),
        "{what}: diffs outside the restricted subset: {:?}",
        &r.violations[..r.violations.len().min(5)]
    );
}

#[test]
fn term_diff_differential_corpus() {
    for name in FIXTURES {
        let (data, cols, rows) = fixture(name);
        // Small chunks keep each diff within the scroll cap, so scrollback must match exactly;
        // large ones exercise the k ≥ rows path and the cap.
        for (seed, max_chunk) in [(1, 64), (2, 200), (3, 4096), (4, 65536)] {
            let s = replay(&data, cols, rows, seed, max_chunk).unwrap();
            assert_clean(&format!("{name} (seed {seed}, chunks ≤ {max_chunk})"), &s);
            if name == "scroll-burst" && max_chunk <= 200 {
                // libghostty-vt prunes history a page at a time, so how much past ~900 lines
                // each side keeps depends on how the rows were written. Compare all both keep.
                let kept = s.engine.history_len().min(s.client.history_len());
                assert!(kept >= 900, "{name}: only {kept} lines of scrollback kept");
                let mismatches = s.scrollback_mismatches(kept);
                assert!(
                    mismatches.is_empty(),
                    "{name}: scrollback differs: {:?}",
                    &mismatches[..mismatches.len().min(5)]
                );
            }
        }
    }
}

#[test]
fn term_diff_differential_random() {
    let mut total = 0;
    for seed in 0..1000u64 {
        let mut rng = Rng::new(seed ^ 0x5a17);
        let cols = rng.range(8, 100) as u16;
        let rows = rng.range(3, 40) as u16;
        let data = random_stream(seed, 2048, cols, rows);
        let s = replay(&data, cols, rows, seed, 256).unwrap();
        assert_clean(&format!("random stream {seed} ({cols}x{rows})"), &s);
        total += s.result.diffs;
    }
    assert!(total > 5000, "only {total} diffs");
}

#[test]
fn term_diff_only_restricted_subset() {
    // Everything the PTY may send, including sequences that must never reach a browser.
    let mut hostile = Vec::new();
    hostile.extend_from_slice(b"\x1b]52;c;aGk=\x07\x1bP+q544e\x1b\\\x1bPq#0;2;0;0;0#0~~@@vv@@~~$\x1b\\\x1b_Gi=1;AAAA\x1b\\");
    hostile.extend_from_slice(b"\x1b]1337;File=name=eA==:AAAA\x07\x1b[31mRED\x1b[0m \x1b]8;;https://example.com\x1b\\LINK\x1b]8;;\x1b\\\r\n");
    hostile.extend_from_slice(b"\x1b]8;;javascript:alert(1)\x1b\\JS\x1b]8;;\x1b\\ \x1b]2;evil\x1b[31m\x07title\x1b]0;t\x9b\x07\r\n");
    hostile.extend_from_slice("\u{9b}31m c1 \u{85} \u{202e}rtl\r\n".as_bytes());
    let mut streams = vec![(hostile, 80, 24)];
    for name in FIXTURES {
        streams.push(fixture(name));
    }
    for seed in 0..200 {
        streams.push((random_stream(seed + 10_000, 4096, 60, 20), 60, 20));
    }
    let mut diffs = 0;
    for (data, cols, rows) in streams {
        let mut s = Session::new(cols, rows, 1000).unwrap();
        s.check_subset = false;
        let mut rng = Rng::new(data.len() as u64);
        let mut rest = &data[..];
        while !rest.is_empty() {
            let n = rng.range(1, 512).min(rest.len());
            s.feed(&rest[..n]).unwrap();
            let diff = s.sync().unwrap();
            if let Err(e) = check_restricted(&diff) {
                panic!(
                    "diff outside the restricted subset ({e}): {:?}",
                    String::from_utf8_lossy(&diff)
                );
            }
            diffs += 1;
            rest = &rest[n..];
        }
    }
    assert!(diffs > 1000);
}

/// A sync recounts only the rows that changed on either side: its count equals a
/// full count of the two screens, divergences included, which stray bytes fed to the client make.
#[test]
fn term_diff_divergence_counted_by_row_matches_a_full_count() {
    let mut divergent = 0;
    for seed in 0..60u64 {
        let mut rng = Rng::new(seed ^ 0xd1f);
        let (cols, rows) = (rng.range(8, 80) as u16, rng.range(2, 30) as u16);
        let data = random_stream(seed, 3000, cols, rows);
        let mut s = Session::new(cols, rows, 200).unwrap();
        let mut rest = &data[..];
        while !rest.is_empty() {
            let n = rng.range(1, 64).min(rest.len());
            s.feed(&rest[..n]).unwrap();
            rest = &rest[n..];
            if rng.chance(10) {
                let stray = format!(
                    "\x1b[{};{}H#",
                    rng.range(1, rows.into()),
                    rng.range(1, cols.into())
                );
                s.client.feed(stray.as_bytes()).unwrap();
            }
            let before = s.result.divergent_cells;
            s.sync().unwrap();
            let cur = s.engine.snapshot().unwrap();
            let seen = s.client.snapshot().unwrap();
            let full = cur.divergent_cells(&seen);
            assert_eq!(
                s.result.divergent_cells - before,
                full,
                "seed {seed} ({cols}x{rows})"
            );
            divergent += full;
        }
    }
    assert!(divergent > 1000, "only {divergent} divergent cells counted");
}
