//! Scroll emission: lines that scroll off the engine's primary screen reach
//! the client's scrollback in order, with no blank lines, up to the cap.

use salsa_term::differential::Session;
use salsa_term::{Terminal, row_text};

const COLS: u16 = 20;
const ROWS: u16 = 5;

/// The client's whole scrollback, oldest first.
fn scrollback(t: &Terminal) -> Vec<String> {
    (1..=t.history_len())
        .rev()
        .map(|n| row_text(&t.history_line(n).unwrap()))
        .collect()
}

fn lines(prefix: &str, range: std::ops::RangeInclusive<usize>) -> Vec<String> {
    range.map(|i| format!("{prefix}{i}")).collect()
}

/// A session whose client was sent a full screen of `a1`…`a5`, cursor on the bottom row.
fn filled() -> Session {
    filled_with(COLS)
}

/// Like [`filled`], `cols` wide: wide enough for a whole gap marker at 30.
fn filled_with(cols: u16) -> Session {
    let mut s = Session::new(cols, ROWS, 1000).unwrap();
    s.feed(lines("a", 1..=5).join("\r\n").as_bytes()).unwrap();
    s.sync().unwrap();
    assert!(scrollback(&s.client).is_empty());
    s
}

/// Prints `n` more lines `prefix1`…, each after a newline, then syncs. Returns the diff.
fn print(s: &mut Session, prefix: &str, n: usize) -> Vec<u8> {
    let text: String = lines(prefix, 1..=n)
        .iter()
        .map(|l| format!("\r\n{l}"))
        .collect();
    s.feed(text.as_bytes()).unwrap();
    let diff = s.sync().unwrap();
    assert_eq!(
        s.result.divergent_cells, 0,
        "{:?}",
        s.result.first_divergence
    );
    diff
}

fn line_feeds(diff: &[u8]) -> usize {
    diff.iter().filter(|b| **b == b'\n').count()
}

#[test]
fn term_scroll_fills_client_scrollback() {
    // 0 < k < rows: the old screen's top k lines scroll into the client's scrollback.
    let mut s = filled();
    let diff = print(&mut s, "b", 3);
    assert_eq!(line_feeds(&diff), 3);
    assert_eq!(scrollback(&s.client), lines("a", 1..=3));
    assert_eq!(
        s.client.snapshot().unwrap().lines(),
        [lines("a", 4..=5), lines("b", 1..=3)].concat()
    );

    // k ≥ rows: the whole old screen, then the lines the client never saw, in order.
    let mut s = filled();
    let diff = print(&mut s, "b", 8);
    assert!(line_feeds(&diff) <= 2 * usize::from(ROWS));
    let expected = [lines("a", 1..=5), lines("b", 1..=3)].concat();
    assert_eq!(scrollback(&s.client), expected);
    assert_eq!(scrollback(&s.engine), expected);
    assert!(
        scrollback(&s.client).iter().all(|l| !l.is_empty()),
        "a blank line reached the scrollback"
    );
    assert_eq!(s.client.snapshot().unwrap().lines(), lines("b", 4..=8));

    // Exactly k = rows, and a run of syncs, keep it contiguous.
    let mut s = filled();
    print(&mut s, "c", 5);
    print(&mut s, "d", 2);
    print(&mut s, "e", 7);
    assert_eq!(scrollback(&s.client), scrollback(&s.engine));
}

#[test]
fn term_scroll_skips_beyond_cap() {
    // k = 20 > 2 × rows: the client gets the old screen, a marker for the skipped c1…c10, then
    // the newest `rows` unseen lines (c11…c15), with 2 × rows + 1 line feeds.
    let mut s = filled_with(30);
    let diff = print(&mut s, "c", 20);
    assert_eq!(line_feeds(&diff), 2 * usize::from(ROWS) + 1);
    assert_eq!(
        scrollback(&s.client),
        [
            lines("a", 1..=5),
            vec!["--- 10 lines skipped ---".to_owned()],
            lines("c", 11..=15)
        ]
        .concat()
    );
    assert_eq!(s.client.snapshot().unwrap().lines(), lines("c", 16..=20));

    // Far beyond the engine's own history: still capped, still the newest lines, and the
    // marker counts every line skipped.
    let mut s = filled_with(30);
    let diff = print(&mut s, "d", 3000);
    assert_eq!(line_feeds(&diff), 2 * usize::from(ROWS) + 1);
    let back = scrollback(&s.client);
    assert_eq!(back[..5], lines("a", 1..=5));
    assert_eq!(back[5], "--- 2990 lines skipped ---");
    assert_eq!(back[6..], lines("d", 2991..=2995));
    assert_eq!(
        s.client.snapshot().unwrap().lines(),
        lines("d", 2996..=3000)
    );
}

/// The client's scrollback rows with their cells, oldest first.
fn scrollback_cells(t: &Terminal) -> Vec<Vec<salsa_term::Cell>> {
    (1..=t.history_len())
        .rev()
        .map(|n| t.history_line(n).unwrap())
        .collect()
}

#[test]
fn term_gap_marker_marks_skipped_lines() {
    // The marker's text and style: faint, the rest of the row blank and plain.
    let mut s = filled_with(30);
    let sent_scrolled = s.sent.as_ref().unwrap().scrolled;
    s.feed(lines("\r\nc", 1..=20).concat().as_bytes()).unwrap();
    let cur = s.engine.snapshot().unwrap();
    let encoded = salsa_term::encode_diff(s.sent.as_ref(), &cur, &s.engine);
    // The gap: the first skipped line is the one after the old screen, and 10 were skipped.
    assert_eq!(encoded.gap, Some((sent_scrolled + u64::from(ROWS), 10)));
    salsa_term::differential::check_restricted(&encoded.data).unwrap();
    s.client.feed(&encoded.data).unwrap();
    let back = scrollback_cells(&s.client);
    let marker = &back[5];
    assert_eq!(row_text(marker), "--- 10 lines skipped ---");
    let n = "--- 10 lines skipped ---".len();
    assert!(marker[..n].iter().all(|c| c.style.faint && !c.style.bold));
    assert!(marker[n..].iter().all(|c| c.is_blank() && !c.style.faint));
    // Its place: after the old screen, before the newest unseen lines.
    assert_eq!(row_text(&back[4]), "a5");
    assert_eq!(row_text(&back[6]), "c11");
    // The harness counts a marker as the lines it stands for.
    s.sent = Some(cur);
    let engine_back = scrollback(&s.engine).len();
    let kept = engine_back.min(5 + 10 + 5);
    assert!(
        s.scrollback_mismatches(kept).is_empty(),
        "{:?}",
        s.scrollback_mismatches(kept)
    );

    // Singular: rows + rows + 1 lines.
    let mut s = filled_with(30);
    let diff = print(&mut s, "e", 11);
    assert!(diff.windows(4).any(|w| w == b"\x1b[0;"), "a faint pen");
    assert_eq!(scrollback(&s.client)[5], "--- 1 line skipped ---");

    // No marker, and no gap, when nothing is skipped (k = 2 × rows exactly).
    let mut s = filled();
    s.feed(lines("\r\nf", 1..=10).concat().as_bytes()).unwrap();
    let cur = s.engine.snapshot().unwrap();
    let encoded = salsa_term::encode_diff(s.sent.as_ref(), &cur, &s.engine);
    assert_eq!(encoded.gap, None);
    assert_eq!(line_feeds(&encoded.data), 2 * usize::from(ROWS));

    // Cut to a narrow row: the marker keeps the row's width.
    let mut s = Session::new(8, 3, 1000).unwrap();
    s.feed(lines("a", 1..=3).join("\r\n").as_bytes()).unwrap();
    s.sync().unwrap();
    s.feed(lines("\r\nb", 1..=40).concat().as_bytes()).unwrap();
    let cur = s.engine.snapshot().unwrap();
    let encoded = salsa_term::encode_diff(s.sent.as_ref(), &cur, &s.engine);
    assert_eq!(encoded.gap.map(|g| g.1), Some(40 - 6));
    s.client.feed(&encoded.data).unwrap();
    let back = scrollback_cells(&s.client);
    assert_eq!(row_text(&back[3]), "--- 34 l");
    assert_eq!(back[3].len(), 8);
    assert!(back[3].iter().all(|c| c.style.faint));
}

/// Syncs as the adapter does for an uncongested viewer: through `Terminal::catch_up`'s screens
/// until one diff reaches the engine's screen. Returns each diff.
fn sync_catching_up(s: &mut Session) -> Vec<Vec<u8>> {
    let mut diffs = Vec::new();
    loop {
        let cur = s.engine.snapshot().unwrap();
        let sent = s.sent.as_ref().unwrap();
        let Some(mid) = s.engine.catch_up(sent, &cur) else {
            diffs.push(s.sync().unwrap());
            assert_eq!(
                s.result.divergent_cells, 0,
                "{:?}",
                s.result.first_divergence
            );
            return diffs;
        };
        assert!(mid.scrolled < cur.scrolled);
        let diff = salsa_term::encode_diff(Some(sent), &mid, &s.engine).data;
        salsa_term::differential::check_restricted(&diff).unwrap();
        s.client.feed(&diff).unwrap();
        assert_eq!(s.client.snapshot().unwrap().lines(), mid.lines());
        s.sent = Some(mid);
        diffs.push(diff);
    }
}

#[test]
fn term_scroll_catches_up_from_history() {
    // k = 23 > 2 × rows, all in history: capped diffs through history deliver every line.
    let mut s = filled();
    s.feed(lines("\r\nc", 1..=23).concat().as_bytes()).unwrap();
    let diffs = sync_catching_up(&mut s);
    assert_eq!(diffs.len(), 3);
    assert!(diffs.iter().all(|d| line_feeds(d) <= 2 * usize::from(ROWS)));
    assert_eq!(
        scrollback(&s.client),
        [lines("a", 1..=5), lines("c", 1..=18)].concat()
    );
    assert_eq!(scrollback(&s.client), scrollback(&s.engine));
    assert_eq!(s.client.snapshot().unwrap().lines(), lines("c", 19..=23));

    // Within one diff's reach: no intermediate screen.
    let mut s = filled();
    s.feed(lines("\r\nd", 1..=10).concat().as_bytes()).unwrap();
    let cur = s.engine.snapshot().unwrap();
    assert!(s.engine.catch_up(s.sent.as_ref().unwrap(), &cur).is_none());

    // Lines the history no longer holds are skipped, as before (a flood).
    let mut s = filled();
    s.feed(lines("\r\ne", 1..=50_000).concat().as_bytes())
        .unwrap();
    let cur = s.engine.snapshot().unwrap();
    assert!(s.engine.catch_up(s.sent.as_ref().unwrap(), &cur).is_none());

    // Not on the alternate screen.
    let mut s = filled();
    s.feed(lines("\r\nf", 1..=20).concat().as_bytes()).unwrap();
    s.feed(b"\x1b[?1049h").unwrap();
    let cur = s.engine.snapshot().unwrap();
    assert!(s.engine.catch_up(s.sent.as_ref().unwrap(), &cur).is_none());
}

#[test]
fn differential_harness_detects_divergence() {
    let mut s = filled();
    s.feed(b"\r\nhello").unwrap();
    let cur = s.engine.snapshot().unwrap();
    let mut diff = salsa_term::encode_diff(s.sent.as_ref(), &cur, &s.engine).data;
    let at = diff.windows(5).position(|w| w == b"hello").unwrap();
    diff[at] = b'j';
    s.client.feed(&diff).unwrap();
    assert_eq!(cur.divergent_cells(&s.client.snapshot().unwrap()), 1);
}

#[test]
fn term_scroll_diff_carries_only_what_changed() {
    // A scrolled line is the line feed, the line and the cursor's place: the client has the
    // cursor's visibility and shape already, so a stream of lines doesn't resend them.
    let mut s = filled();
    let diff = String::from_utf8(print(&mut s, "b", 1)).unwrap();
    assert_eq!(diff, "\x1b[r\x1b[5H\n\x1b[5Hb1\x1b[5;3H");
    // They go when they change.
    s.feed(b"\x1b[?25l\x1b[5 q").unwrap();
    let diff = String::from_utf8(s.sync().unwrap()).unwrap();
    assert_eq!(diff, "\x1b[5;3H\x1b[?25l\x1b[5 q");
    s.feed(b"\x1b[?25h").unwrap();
    let diff = String::from_utf8(s.sync().unwrap()).unwrap();
    assert_eq!(diff, "\x1b[5;3H\x1b[?25h");
    assert_eq!(s.result.divergent_state, 0);
}
