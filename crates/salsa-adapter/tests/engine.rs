//! The engine thread's behaviour: input never waits behind more than one feed piece,
//! modes reports, the policy's notices, logs and ZMODEM cancels, synchronized output, and gaps;
//! and echo acknowledgements.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use salsa_adapter::engine::{Engine, EngineMsg, FEED_PIECE, Input, InputLane, Outputs, Pacing};
use salsa_adapter::policy::ZMODEM_CANCEL;
use salsa_ipc::{FromAdapter, Modes, Notice, ViewerDiff};
use salsa_term::{Appearance, KeyEvent, Policy};

const MS: Duration = Duration::from_millis(1);

/// What an engine sent: to the edge, and to the PTY.
#[derive(Default)]
struct Sent {
    edge: Vec<FromAdapter>,
    pty: Vec<Vec<u8>>,
}

impl Sent {
    fn diffs(&self, viewer: &str) -> Vec<ViewerDiff> {
        self.edge
            .iter()
            .filter_map(|m| match m {
                FromAdapter::Diff(d) if d.viewer_id == viewer => Some(d.clone()),
                _ => None,
            })
            .collect()
    }

    fn modes(&self) -> Vec<Modes> {
        self.edge
            .iter()
            .filter_map(|m| match m {
                FromAdapter::Modes(m) => Some(*m),
                _ => None,
            })
            .collect()
    }

    fn notices(&self) -> Vec<Notice> {
        self.edge
            .iter()
            .filter_map(|m| match m {
                FromAdapter::Notice(n) => Some(n.clone()),
                _ => None,
            })
            .collect()
    }

    fn cancels(&self) -> usize {
        self.pty.iter().filter(|w| *w == ZMODEM_CANCEL).count()
    }
}

/// An engine with controller `c`, recording what it sends.
fn engine() -> (Engine, Rc<RefCell<Sent>>) {
    let (e, sent, _) = engine_with_lane();
    (e, sent)
}

/// An engine with controller `c`, recording what it sends, and its input lane.
fn engine_with_lane() -> (Engine, Rc<RefCell<Sent>>, Arc<InputLane>) {
    engine_paced(Pacing::default())
}

/// [`engine`] without stream pacing, for tests of other rules whose output comes a few ms after
/// the last diff with no input: a stream (the engine's `term_stream_pacing`).
fn engine_no_streams() -> (Engine, Rc<RefCell<Sent>>) {
    let (e, sent, _) = engine_paced(Pacing {
        stream_interval: Duration::ZERO,
        ..Pacing::default()
    });
    (e, sent)
}

fn engine_paced(pacing: Pacing) -> (Engine, Rc<RefCell<Sent>>, Arc<InputLane>) {
    let lane = Arc::new(InputLane::default());
    let sent = Rc::new(RefCell::new(Sent::default()));
    let (edge, pty) = (sent.clone(), sent.clone());
    let out = Outputs {
        edge: Box::new(move |m| edge.borrow_mut().edge.push(m)),
        pty: Box::new(move |d| pty.borrow_mut().pty.push(d)),
    };
    let engine = Engine::new(
        (80, 24),
        "c".into(),
        Appearance::default(),
        Policy::default(),
        pacing,
        lane.clone(),
        out,
    )
    .unwrap();
    (engine, sent, lane)
}

fn feed(e: &mut Engine, data: &str, now: Instant) {
    e.handle(EngineMsg::Pty(data.as_bytes().to_vec(), now), now);
}

/// Acks every viewer's newest diff, as fast clients would.
fn ack_all(e: &mut Engine, sent: &Rc<RefCell<Sent>>, now: Instant) {
    for viewer in ["c", "v"] {
        if let Some(d) = sent.borrow().diffs(viewer).last() {
            e.handle(
                EngineMsg::Ack {
                    viewer_id: viewer.into(),
                    seq: d.seq,
                },
                now,
            );
        }
    }
}

#[test]
fn term_input_waits_for_at_most_one_feed() {
    // Output with a cursor-position query in every KiB: each reply marks 1 KiB fed.
    let kib = format!("{}\x1b[6n", "x".repeat(1020));
    assert_eq!(kib.len(), 1024);
    let chunk = kib.repeat(64).into_bytes();
    let lane = Arc::new(InputLane::default());
    let writes = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
    let (tx, rx) = std::sync::mpsc::channel();
    let thread = {
        let (lane, writes) = (lane.clone(), writes.clone());
        std::thread::spawn(move || {
            let out = Outputs {
                edge: Box::new(|_| {}),
                pty: Box::new(move |d| writes.lock().unwrap().push(d)),
            };
            let e = Engine::new(
                (80, 24),
                "c".into(),
                Appearance::default(),
                Policy::default(),
                Pacing::default(),
                lane,
                out,
            )
            .unwrap();
            salsa_adapter::engine::run(e, rx);
        })
    };
    // 4 MiB queued.
    for _ in 0..64 {
        tx.send(EngineMsg::Pty(chunk.clone(), Instant::now()))
            .unwrap();
    }
    let replies = |w: &[Vec<u8>]| -> usize {
        w.iter()
            .map(|d| d.iter().filter(|&&b| b == b'R').count())
            .sum()
    };
    // Once the engine is busy feeding, a key arrives.
    let start = Instant::now();
    while replies(&writes.lock().unwrap()) < 64 {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the engine fed nothing"
        );
        std::thread::yield_now();
    }
    let at_push = {
        let w = writes.lock().unwrap();
        let fed = replies(&w);
        lane.push(Input::Key {
            key: KeyEvent::for_char('q'),
            seq: None,
        });
        (w.len(), fed)
    };
    tx.send(EngineMsg::Input).unwrap();
    drop(tx);
    thread.join().unwrap();
    let w = writes.lock().unwrap();
    let key = w
        .iter()
        .position(|d| d == b"q")
        .expect("the key reached the PTY");
    assert!(key >= at_push.0);
    let fed_before_key = replies(&w[at_push.0..key]);
    let fed_after_key = replies(&w[key..]);
    eprintln!(
        "fed {} KiB before the key, {fed_before_key} KiB while it waited, {fed_after_key} KiB after",
        at_push.1
    );
    assert!(
        fed_before_key <= FEED_PIECE / 1024,
        "the key waited behind {fed_before_key} KiB of output"
    );
    assert!(
        fed_after_key > 1024,
        "the output was mostly fed before the key arrived"
    );
}

#[test]
fn term_modes_reported_on_change() {
    let (mut e, sent) = engine();
    let t0 = Instant::now();
    let m = |mouse, focus, alt_scroll| Modes {
        mouse,
        focus,
        alt_scroll,
        releases: false,
    };
    let releases = |releases| Modes {
        releases,
        ..Modes::default()
    };
    let steps: [(&str, Option<Modes>); 19] = [
        ("hello\r\n", None),
        ("\x1b[?1000h", Some(m(2, false, false))),
        ("text", None),
        ("\x1b[?1002h", Some(m(3, false, false))),
        ("\x1b[?1003h", Some(m(4, false, false))),
        // The latest change wins: resetting it leaves no tracking.
        ("\x1b[?1003l", Some(m(0, false, false))),
        ("\x1b[?1000l\x1b[?1002l", None),
        ("\x1b[?1004h", Some(m(0, true, false))),
        ("\x1b[?1049h", Some(m(0, true, true))),
        ("\x1b[?1000h", Some(m(2, true, false))),
        ("\x1b[?1000l", Some(m(0, true, true))),
        ("\x1b[?1049l", Some(m(0, true, false))),
        ("\x1b[?1004l", Some(m(0, false, false))),
        ("more text\r\n", None),
        // The kitty keyboard flags: releases while the flags in force report event types (2).
        ("\x1b[>3u", Some(releases(true))),
        ("\x1b[>1u", Some(releases(false))),
        ("\x1b[<u", Some(releases(true))),
        ("\x1b[=1;1u", Some(releases(false))),
        ("\x1b[<u", None),
    ];
    for (i, (data, want)) in steps.into_iter().enumerate() {
        let before = sent.borrow().modes().len();
        feed(&mut e, data, t0 + i as u32 * MS);
        let modes = sent.borrow().modes();
        assert_eq!(
            modes[before..].to_vec(),
            want.into_iter().collect::<Vec<_>>(),
            "{data:?}"
        );
    }
    // An appearance change that changes no mode: nothing.
    let before = sent.borrow().modes().len();
    e.handle(EngineMsg::Appearance(Appearance::default()), t0 + 20 * MS);
    assert_eq!(sent.borrow().modes().len(), before);
}

#[test]
fn term_zmodem_cancelled() {
    let (mut e, sent) = engine();
    let t0 = Instant::now();
    // sz's ZRQINIT.
    feed(&mut e, "rz\r**\x18B00000000000000\r\u{8a}\u{11}", t0);
    assert_eq!(sent.borrow().cancels(), 1);
    // Again within a second: no second cancel.
    feed(&mut e, "**\x18B00000000000000\r\u{8a}\u{11}", t0 + 500 * MS);
    assert_eq!(sent.borrow().cancels(), 1);
    // rz's ZRINIT, later.
    feed(
        &mut e,
        "**\x18B0100000023be50\r\u{8a}\u{11}",
        t0 + 1500 * MS,
    );
    assert_eq!(sent.borrow().cancels(), 2);
    // Split across reads.
    feed(&mut e, "*", t0 + 3000 * MS);
    feed(&mut e, "*\x18", t0 + 3001 * MS);
    feed(&mut e, "B0", t0 + 3002 * MS);
    feed(&mut e, "0", t0 + 3003 * MS);
    assert_eq!(sent.borrow().cancels(), 3);
    // Not ZMODEM: no cancel.
    feed(&mut e, "**\x18B2* *\x18B00 B00\r\n", t0 + 5000 * MS);
    assert_eq!(sent.borrow().cancels(), 3);
}

/// A tracing writer into a shared buffer.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn term_notices_rate_limited() {
    let logs = Captured::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .without_time()
        .with_target(false)
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        let (mut e, sent) = engine();
        let t0 = Instant::now();
        // 100 blocked clipboard reads in 100 ms.
        for i in 0..100 {
            feed(&mut e, "\x1b]52;c;?\x07", t0 + i * MS);
            e.send_due(t0 + i * MS);
        }
        assert!(
            sent.borrow().notices().is_empty(),
            "a notice before the second was up"
        );
        assert!(e.next_due().is_some_and(|d| d <= t0 + 1000 * MS));
        e.send_due(t0 + 999 * MS);
        assert!(sent.borrow().notices().is_empty());
        e.send_due(t0 + 1000 * MS);
        let notices = sent.borrow().notices();
        assert_eq!(
            notices,
            [Notice {
                kind: "clipboard_read".into(),
                allowed: false,
                count: 100,
                detail: Some("clipboard".into()),
                controller_only: false,
            }]
        );
        // At most 10 log lines; the next one, a second later, says how many were suppressed.
        let text = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| l.contains("terminal_policy"))
            .collect();
        assert_eq!(lines.len(), 10, "{text}");
        assert!(
            lines.iter().all(|l| l.starts_with(
                " WARN terminal_policy kind=clipboard_read action=blocked detail=clipboard bytes=9"
            )),
            "{text}"
        );
        feed(&mut e, "\x1b]52;c;?\x07", t0 + 1100 * MS);
        let text = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
        let last = text
            .lines()
            .rfind(|l| l.contains("terminal_policy"))
            .unwrap();
        assert!(last.ends_with("suppressed=90"), "{last}");
        // A quiet event later gets its own notice when its second is up, with count 1.
        e.send_due(t0 + 2100 * MS);
        let notices = sent.borrow().notices();
        assert_eq!(notices.len(), 2);
        assert_eq!(notices[1].count, 1);
        // Other kinds have their own limits: a link notice isn't held up.
        feed(&mut e, "\x1b]8;;file:///x\x07F\x1b]8;;\x07", t0 + 2200 * MS);
        e.send_due(t0 + 3200 * MS);
        assert_eq!(sent.borrow().notices()[2].kind, "hyperlink");
    });
}

#[test]
fn term_sync_output_holds_diffs() {
    let (mut e, sent) = engine_no_streams();
    let t0 = Instant::now();
    feed(&mut e, "hello", t0);
    e.send_due(t0 + 2 * MS);
    assert_eq!(sent.borrow().diffs("c").len(), 1);
    // The program holds the screen: no diff, even long after the quiet period.
    let t1 = t0 + 10 * MS;
    feed(&mut e, "\x1b[?2026h\x1b[2Jframe", t1);
    for ms in [2, 8, 50, 500] {
        e.send_due(t1 + ms * MS);
    }
    assert_eq!(sent.borrow().diffs("c").len(), 1, "a diff while held");
    // A joiner waits too.
    e.handle(
        EngineMsg::AddViewer {
            viewer_id: "v".into(),
        },
        t1 + 600 * MS,
    );
    e.send_due(t1 + 600 * MS);
    assert!(
        sent.borrow().diffs("v").is_empty(),
        "a joiner got a held screen"
    );
    // Queries are still answered.
    feed(&mut e, "\x1b[5n", t1 + 700 * MS);
    assert_eq!(sent.borrow().pty.last().unwrap(), b"\x1b[0n");
    // The program lets go: every viewer with changes is due at once, without the quiet period.
    let t2 = t1 + 800 * MS;
    feed(&mut e, " done\x1b[?2026l", t2);
    assert!(e.next_due().is_some_and(|d| d <= t2));
    e.send_due(t2);
    assert_eq!(sent.borrow().diffs("c").len(), 2);
    assert_eq!(sent.borrow().diffs("v").len(), 1);
    ack_all(&mut e, &sent, t2 + MS);
    // Then pacing is normal again.
    feed(&mut e, "x", t2 + 10 * MS);
    e.send_due(t2 + 10 * MS);
    assert_eq!(
        sent.borrow().diffs("c").len(),
        2,
        "sent before the quiet period"
    );
    e.send_due(t2 + 12 * MS);
    assert_eq!(sent.borrow().diffs("c").len(), 3);

    // On and off within one read: the frame goes out at once.
    let t3 = t2 + 100 * MS;
    ack_all(&mut e, &sent, t3 - MS);
    feed(&mut e, "\x1b[?2026hframe\x1b[?2026l", t3);
    assert!(e.next_due().is_some_and(|d| d <= t3));
    e.send_due(t3);
    assert_eq!(sent.borrow().diffs("c").len(), 4);
    // The shell exiting sends what is held.
    let t4 = t3 + 100 * MS;
    feed(&mut e, "\x1b[?2026hlast", t4);
    let before = sent.borrow().diffs("c").len();
    e.handle(
        EngineMsg::Exited {
            status: Some(0),
            signal: None,
        },
        t4 + MS,
    );
    assert_eq!(sent.borrow().diffs("c").len(), before + 1);
}

#[test]
fn term_sync_output_times_out() {
    let (mut e, sent) = engine_no_streams();
    let t0 = Instant::now();
    feed(&mut e, "\x1b[?2026hheld", t0);
    assert_eq!(e.next_due(), Some(t0 + 1000 * MS));
    e.send_due(t0 + 999 * MS);
    assert!(sent.borrow().diffs("c").is_empty());
    // A second later: the held screen goes out.
    e.send_due(t0 + 1000 * MS);
    assert_eq!(sent.borrow().diffs("c").len(), 1);
    ack_all(&mut e, &sent, t0 + 1001 * MS);
    // Then normal pacing until the mode turns off, though it is still on.
    let t1 = t0 + 1100 * MS;
    feed(&mut e, "more", t1);
    e.send_due(t1 + MS / 2);
    assert_eq!(sent.borrow().diffs("c").len(), 1);
    e.send_due(t1 + 2 * MS);
    assert_eq!(sent.borrow().diffs("c").len(), 2);
    ack_all(&mut e, &sent, t1 + 3 * MS);
    // Still on, and more output: still not held.
    feed(&mut e, "even more", t1 + 10 * MS);
    e.send_due(t1 + 12 * MS);
    assert_eq!(sent.borrow().diffs("c").len(), 3);
    // Off, then on again: a new hold.
    ack_all(&mut e, &sent, t1 + 13 * MS);
    feed(&mut e, "\x1b[?2026l", t1 + 20 * MS);
    e.send_due(t1 + 22 * MS);
    ack_all(&mut e, &sent, t1 + 23 * MS);
    let t2 = t1 + 100 * MS;
    feed(&mut e, "\x1b[?2026hnew frame", t2);
    let n = sent.borrow().diffs("c").len();
    e.send_due(t2 + 500 * MS);
    assert_eq!(sent.borrow().diffs("c").len(), n, "a new hold");
    e.send_due(t2 + 1000 * MS);
    assert_eq!(sent.borrow().diffs("c").len(), n + 1);
    ack_all(&mut e, &sent, t2 + 1001 * MS);
    // Off and on again within one read restarts the hold too.
    let t3 = t2 + 1100 * MS;
    feed(&mut e, "a\x1b[?2026lb\x1b[?2026hc", t3);
    e.send_due(t3 + 500 * MS);
    assert_eq!(sent.borrow().diffs("c").len(), n + 1);
}

#[test]
fn term_gap_reported_in_diff() {
    let (mut e, sent) = engine();
    let t0 = Instant::now();
    feed(&mut e, "$\r\n", t0);
    e.send_due(t0 + 2 * MS);
    let first = sent.borrow().diffs("c")[0].clone();
    assert_eq!(first.gap, None);
    e.handle(
        EngineMsg::Ack {
            viewer_id: "c".into(),
            seq: first.seq,
        },
        t0 + 3 * MS,
    );
    // Congested at the edge: a burst beyond the cap skips lines, and the diff says which.
    e.handle(
        EngineMsg::Backpressure {
            viewer_id: "c".into(),
            queued_bytes: 70_000,
        },
        t0 + 4 * MS,
    );
    let burst: String = (1..=300).map(|i| format!("{i}\r\n")).collect();
    feed(&mut e, &burst, t0 + 5 * MS);
    for ms in 6..60 {
        e.send_due(t0 + ms * MS);
    }
    let diffs = sent.borrow().diffs("c");
    assert_eq!(diffs.len(), 2, "one diff for the burst");
    // `$`, 300 numbers and an empty line on 24 rows: 278 lines scrolled off since the old
    // screen (`$`, 1…23). That screen enters the scrollback whole, then a marker for 24…253,
    // then the newest 24 of them (254…277). The first skipped line is the old screen's top
    // line (0, nothing had scrolled off) plus 24.
    let gap = diffs[1].gap.expect("a gap");
    assert_eq!(gap, [24, 278 - 24 - 24]);
    assert!(
        String::from_utf8_lossy(&diffs[1].data)
            .contains(&format!("--- {} lines skipped ---", gap[1]))
    );
}

/// Writes key `c`, numbered `seq` (or not), at `now`.
fn key(e: &mut Engine, lane: &InputLane, c: char, seq: Option<u64>, now: Instant) {
    lane.push(Input::Key {
        key: KeyEvent::for_char(c),
        seq,
    });
    e.handle(EngineMsg::Input, now);
}

/// The `echo_ack`s of viewer `v`'s diffs, in order.
fn acks(sent: &Rc<RefCell<Sent>>, v: &str) -> Vec<Option<u64>> {
    sent.borrow().diffs(v).iter().map(|d| d.echo_ack).collect()
}

/// A controller at a prompt, its first diff sent and acked: returns the time after it.
fn at_prompt(e: &mut Engine, sent: &Rc<RefCell<Sent>>, t0: Instant) -> Instant {
    feed(e, "salsa-test$ ", t0);
    e.send_due(t0 + 10 * MS);
    assert_eq!(acks(sent, "c"), vec![None]);
    ack_all(e, sent, t0 + 11 * MS);
    t0 + 100 * MS
}

#[test]
fn term_echo_ack_after_echo_delay() {
    let (mut e, sent, lane) = engine_with_lane();
    let t1 = at_prompt(&mut e, &sent, Instant::now());
    // Enter: a key the browser doesn't predict, and holds its typeahead for.
    key(&mut e, &lane, '\r', Some(1), t1);
    // Its output arrives 5 ms later and goes out at once, without an ack.
    feed(&mut e, "\r\nsalsa-test$ ", t1 + 5 * MS);
    e.send_due(t1 + 10 * MS);
    assert_eq!(acks(&sent, "c"), vec![None, None]);
    ack_all(&mut e, &sent, t1 + 11 * MS);
    // The ack falls due 50 ms after the input was written, not before.
    assert_eq!(e.next_due(), Some(t1 + 50 * MS));
    e.send_due(t1 + 49 * MS);
    assert_eq!(sent.borrow().diffs("c").len(), 2);
    e.send_due(t1 + 50 * MS);
    assert_eq!(acks(&sent, "c"), vec![None, None, Some(1)]);
    ack_all(&mut e, &sent, t1 + 51 * MS);
    // Several inputs ack in order, each 50 ms after it was written.
    let t2 = t1 + 200 * MS;
    key(&mut e, &lane, '\t', Some(2), t2);
    key(&mut e, &lane, '\x03', Some(3), t2 + 20 * MS);
    feed(&mut e, "bc", t2 + 25 * MS);
    e.send_due(t2 + 30 * MS);
    ack_all(&mut e, &sent, t2 + 31 * MS);
    e.send_due(t2 + 50 * MS);
    ack_all(&mut e, &sent, t2 + 51 * MS);
    e.send_due(t2 + 70 * MS);
    // Later diffs carry the latest ack again; it never goes back.
    let mut got: Vec<u64> = acks(&sent, "c").into_iter().flatten().collect();
    assert!(got.is_sorted(), "{got:?}");
    got.dedup();
    assert_eq!(got, vec![1, 2, 3]);
    assert_eq!(e.next_due(), None);
}

/// A key the browser predicts (a printable one, Backspace) is acknowledged by the next diff that
/// goes anyway, 50 ms or more after it was written: the next key's echo, while a line is typed.
/// No diff goes for the ack alone until a quarter of a second after the key.
#[test]
fn term_echo_ack_of_a_predicted_key_rides_the_next_echo() {
    let (mut e, sent, lane) = engine_with_lane();
    let t1 = at_prompt(&mut e, &sent, Instant::now());
    // A line typed at ten keys a second, each echoed 2 ms after it was written.
    for (i, c) in "echo".chars().enumerate() {
        let t = t1 + (i as u32) * 100 * MS;
        key(&mut e, &lane, c, Some(i as u64 + 1), t);
        feed(&mut e, &c.to_string(), t + 2 * MS);
        e.send_due(t + 10 * MS);
        ack_all(&mut e, &sent, t + 11 * MS);
        // Nothing is due for the ack alone before the next key.
        assert_eq!(e.next_due(), Some(t + 250 * MS));
        e.send_due(t + 99 * MS);
    }
    // Four keys, four diffs: each echo carried the ack of the key before it.
    assert_eq!(
        acks(&sent, "c"),
        vec![None, None, Some(1), Some(2), Some(3)]
    );
    // The last key's ack goes alone, a quarter of a second after the key.
    let t4 = t1 + 300 * MS;
    assert_eq!(e.next_due(), Some(t4 + 250 * MS));
    e.send_due(t4 + 249 * MS);
    assert_eq!(sent.borrow().diffs("c").len(), 5);
    e.send_due(t4 + 250 * MS);
    assert_eq!(acks(&sent, "c").last(), Some(&Some(4)));
    assert_eq!(e.next_due(), None);
}

/// Backspace is held like a printable key; a key with Ctrl or Alt, a named key, composed text
/// and a paste are acknowledged 50 ms after they were written, and take the held acks with them.
#[test]
fn term_echo_ack_is_held_only_for_keys_the_browser_predicts() {
    let (mut e, sent, lane) = engine_with_lane();
    let t1 = at_prompt(&mut e, &sent, Instant::now());
    let mut seq = 0;
    let mut t = t1;
    let mut due_after = |e: &mut Engine, input: Input| {
        seq += 1;
        let input = match input {
            Input::Key { key, .. } => Input::Key {
                key,
                seq: Some(seq),
            },
            Input::Paste { text, .. } => Input::Paste {
                text,
                seq: Some(seq),
            },
            other => other,
        };
        lane.push(input);
        e.handle(EngineMsg::Input, t);
        let due = e.next_due().expect("an ack is owed").duration_since(t);
        // Sent when due, and acked: nothing is owed before the next input.
        e.send_due(t + due);
        assert_eq!(acks(&sent, "c").last(), Some(&Some(seq)));
        ack_all(e, &sent, t + due + MS);
        assert_eq!(e.next_due(), None);
        t += 1000 * MS;
        due
    };
    let key = |key: &str, mods: u8| Input::Key {
        key: KeyEvent::press(key, "", mods),
        seq: None,
    };
    let (held, prompt) = (250 * MS, 50 * MS);
    assert_eq!(due_after(&mut e, key("a", 0)), held);
    assert_eq!(due_after(&mut e, key("A", KeyEvent::SHIFT)), held);
    assert_eq!(due_after(&mut e, key(" ", 0)), held);
    assert_eq!(due_after(&mut e, key("é", 0)), held);
    assert_eq!(due_after(&mut e, key("Backspace", 0)), held);
    assert_eq!(due_after(&mut e, key("Enter", 0)), prompt);
    assert_eq!(due_after(&mut e, key("Tab", 0)), prompt);
    assert_eq!(due_after(&mut e, key("ArrowLeft", 0)), prompt);
    assert_eq!(due_after(&mut e, key("c", KeyEvent::CTRL)), prompt);
    assert_eq!(due_after(&mut e, key("b", KeyEvent::ALT)), prompt);
    assert_eq!(due_after(&mut e, key("€", 0)), prompt);
    let mut composed = KeyEvent::press("Process", "", 0);
    composed.text = Some("に".into());
    assert_eq!(
        due_after(
            &mut e,
            Input::Key {
                key: composed,
                seq: None
            }
        ),
        prompt
    );
    assert_eq!(
        due_after(
            &mut e,
            Input::Paste {
                text: "q".into(),
                seq: None
            }
        ),
        prompt
    );
}

/// Enter after a held key: both are acknowledged 50 ms after Enter, in one diff.
#[test]
fn term_echo_ack_of_an_unpredicted_key_takes_the_held_ones() {
    let (mut e, sent, lane) = engine_with_lane();
    let t1 = at_prompt(&mut e, &sent, Instant::now());
    // At a no-echo prompt, so that no echo carries anything.
    key(&mut e, &lane, 'l', Some(1), t1);
    key(&mut e, &lane, '\r', Some(2), t1 + 30 * MS);
    assert_eq!(e.next_due(), Some(t1 + 80 * MS));
    e.send_due(t1 + 79 * MS);
    assert_eq!(sent.borrow().diffs("c").len(), 1);
    e.send_due(t1 + 80 * MS);
    assert_eq!(acks(&sent, "c"), vec![None, Some(2)]);
    assert_eq!(e.next_due(), None);
}

#[test]
fn term_echo_ack_sent_without_screen_change() {
    let (mut e, sent, lane) = engine_with_lane();
    let t1 = at_prompt(&mut e, &sent, Instant::now());
    // At a no-echo prompt: the key changes nothing on the screen, and no diff carries its ack
    // before it goes alone.
    key(&mut e, &lane, 'x', Some(1), t1);
    e.send_due(t1 + 249 * MS);
    assert_eq!(sent.borrow().diffs("c").len(), 1);
    e.send_due(t1 + 250 * MS);
    let diffs = sent.borrow().diffs("c");
    assert_eq!(diffs.len(), 2);
    assert_eq!(diffs[1].echo_ack, Some(1));
    assert!(!diffs[1].full);
    assert!(
        diffs[1].data.len() <= 32,
        "{:?}",
        String::from_utf8_lossy(&diffs[1].data)
    );
    assert_eq!(e.next_due(), None);
}

#[test]
fn term_echo_ack_controller_only() {
    let (mut e, sent, lane) = engine_with_lane();
    let t0 = Instant::now();
    e.handle(
        EngineMsg::AddViewer {
            viewer_id: "v".into(),
        },
        t0,
    );
    let t1 = at_prompt(&mut e, &sent, t0);
    for (i, c) in "ls".chars().enumerate() {
        let t = t1 + (i as u32) * 100 * MS;
        key(&mut e, &lane, c, Some(i as u64 + 1), t);
        feed(&mut e, &c.to_string(), t + 2 * MS);
        e.send_due(t + 10 * MS);
        ack_all(&mut e, &sent, t + 11 * MS);
        e.send_due(t + 50 * MS);
        ack_all(&mut e, &sent, t + 51 * MS);
    }
    e.send_due(t1 + 400 * MS);
    ack_all(&mut e, &sent, t1 + 401 * MS);
    let mut controller: Vec<u64> = acks(&sent, "c").into_iter().flatten().collect();
    controller.dedup();
    assert_eq!(controller, vec![1, 2]);
    let viewer = acks(&sent, "v");
    assert!(viewer.len() >= 3, "{viewer:?}");
    assert!(viewer.iter().all(Option::is_none), "{viewer:?}");
}

#[test]
fn term_echo_ack_needs_seq() {
    let (mut e, sent, lane) = engine_with_lane();
    let t1 = at_prompt(&mut e, &sent, Instant::now());
    // Unnumbered input (dev tools, agents): no acks, and no diffs it doesn't cause.
    key(&mut e, &lane, 'x', None, t1);
    assert_eq!(e.next_due(), None);
    e.send_due(t1 + 100 * MS);
    assert_eq!(sent.borrow().diffs("c").len(), 1);
    key(&mut e, &lane, 'y', None, t1 + 200 * MS);
    feed(&mut e, "y", t1 + 202 * MS);
    e.send_due(t1 + 300 * MS);
    assert_eq!(acks(&sent, "c"), vec![None, None]);
    assert_eq!(e.next_due(), None);
}

#[test]
fn term_echo_ack_not_on_catch_up_diffs() {
    let (mut e, sent, lane) = engine_with_lane();
    let t1 = at_prompt(&mut e, &sent, Instant::now());
    key(&mut e, &lane, 'a', Some(1), t1);
    // 60 ms later, a burst of 100 lines: catching up takes more than one diff, from history.
    let lines: String = (0..100).map(|i| format!("line {i}\r\n")).collect();
    feed(&mut e, &lines, t1 + 60 * MS);
    let mut t = t1 + 70 * MS;
    while let Some(due) = e.next_due() {
        t = t.max(due);
        e.send_due(t);
        ack_all(&mut e, &sent, t);
        t += MS;
        assert!(t < t1 + 10_000 * MS, "still sending");
    }
    let acks = acks(&sent, "c");
    assert!(acks.len() >= 3, "{acks:?}");
    // Every catch-up diff carries the previous ack (none yet); the last carries the new one.
    assert_eq!(acks.last(), Some(&Some(1)), "{acks:?}");
    assert!(
        acks[..acks.len() - 1].iter().all(Option::is_none),
        "{acks:?}"
    );
}

/// Watching in depth: a watch session's engine acknowledges the lease holder's numbered input
/// (`EngineMsg::Holder`), and only theirs: each new holder's numbers start again, and while no one
/// holds the lease, no viewer gets an ack.
#[test]
fn term_echo_ack_goes_to_a_watch_session_s_holder() {
    let (e, sent, lane) = engine_with_lane();
    let mut e = e.watching();
    let t0 = Instant::now();
    for v in ["v", "w"] {
        e.handle(
            EngineMsg::AddViewer {
                viewer_id: v.into(),
            },
            t0,
        );
    }
    feed(&mut e, "job$ ", t0);
    e.send_due(t0 + 10 * MS);
    let ack = |e: &mut Engine, now: Instant| {
        for v in ["v", "w"] {
            let last = sent.borrow().diffs(v).last().map(|d| d.seq);
            if let Some(seq) = last {
                e.handle(
                    EngineMsg::Ack {
                        viewer_id: v.into(),
                        seq,
                    },
                    now,
                );
            }
        }
    };
    ack(&mut e, t0 + 11 * MS);
    // Types `text`, numbered from `first`, from `t`; the echo follows each key.
    let typed = |e: &mut Engine, text: &str, first: u64, t: Instant| {
        for (i, c) in text.chars().enumerate() {
            let at = t + (i as u32) * 100 * MS;
            key(e, &lane, c, Some(first + i as u64), at);
            feed(e, &c.to_string(), at + 2 * MS);
            e.send_due(at + 10 * MS);
            ack(e, at + 11 * MS);
            e.send_due(at + 50 * MS);
            ack(e, at + 51 * MS);
        }
        // The last key's ack, which no echo carried.
        let last = t + (text.chars().count() as u32 - 1) * 100 * MS + 250 * MS;
        e.send_due(last);
        ack(e, last + MS);
    };
    let held = |v: &str| {
        let mut got: Vec<u64> = acks(&sent, v).into_iter().flatten().collect();
        got.dedup();
        got
    };
    // No holder yet: the phantom controller gets nothing, and neither viewer an ack.
    typed(&mut e, "a", 1, t0 + 100 * MS);
    assert!(sent.borrow().diffs("c").is_empty());
    assert_eq!((held("v"), held("w")), (vec![], vec![]));
    // v holds the lease: its input is acknowledged to it alone.
    e.handle(
        EngineMsg::Holder {
            viewer_id: Some("v".into()),
        },
        t0 + 300 * MS,
    );
    typed(&mut e, "ls", 1, t0 + 400 * MS);
    assert_eq!((held("v"), held("w")), (vec![1, 2], vec![]));
    // w takes it over, numbering from 1 again: v's acks don't carry over.
    e.handle(
        EngineMsg::Holder {
            viewer_id: Some("w".into()),
        },
        t0 + 800 * MS,
    );
    typed(&mut e, "x", 1, t0 + 900 * MS);
    assert_eq!((held("v"), held("w")), (vec![1, 2], vec![1]));
    // Handed back: no one.
    e.handle(EngineMsg::Holder { viewer_id: None }, t0 + 1200 * MS);
    let before = (acks(&sent, "v").len(), acks(&sent, "w").len());
    typed(&mut e, "y", 2, t0 + 1300 * MS);
    let (after_v, after_w) = (
        acks(&sent, "v").split_off(before.0),
        acks(&sent, "w").split_off(before.1),
    );
    assert!(!after_v.is_empty() && !after_w.is_empty());
    assert!(
        after_v.iter().chain(&after_w).all(Option::is_none),
        "{after_v:?} {after_w:?}"
    );
    assert_eq!(held("v"), vec![1, 2]);
}
