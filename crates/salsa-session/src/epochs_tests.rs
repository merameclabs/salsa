//! The forced-`Epoch` budget on its own clock.

use std::time::Duration;

use tokio::time::Instant;

use super::*;

/// An `Epoch` of `cost` bytes through its first `FrameEnd`, at `at`: the `Epoch`, a draw, and
/// the `FrameEnd`.
fn epoch(e: &mut Epochs, at: Instant, cost: u64) {
    e.message(at, 10, true, false);
    e.message(at, cost - 20, false, false);
    e.message(at, 10, false, true);
}

/// A forced `Epoch` of `cost` bytes at `at`: the `NewEpoch`, the `Epoch`'s batch, the answer.
fn forced(e: &mut Epochs, at: Instant, cost: u64) {
    e.asked(at);
    epoch(e, at, cost);
    e.answer(true);
}

/// `bytes` of drawing at `at`, in one frame.
fn drawing(e: &mut Epochs, at: Instant, bytes: u64) {
    e.message(at, bytes - 10, false, false);
    e.message(at, 10, false, true);
}

/// One forced `Epoch` per 600 s; the 5% rule over a sliding hour, sparing the first of the
/// hour; the estimate is the latest `Epoch`'s cost, natural or forced; `next_forced_ms` is right.
#[test]
fn forced_epochs_keep_the_budget() {
    let t0 = Instant::now();
    let s = |n: u64| t0 + Duration::from_secs(n);
    let mut e = Epochs::new(t0, RdpEpochs::InChannel);
    // The session's first Epoch: 100,000 bytes. No returning primary: nothing forced.
    epoch(&mut e, t0, 100_000);
    assert!(!e.may_force(s(1), true));
    assert_eq!(e.due(s(1)), None);
    e.set_returning(s(1), true);
    // A quiet session: the first forced Epoch of the hour is spared the bytes rule.
    assert!(e.may_force(s(1), true), "the first of the hour");
    assert!(!e.may_force(s(1), false), "not before the V key frame");
    forced(&mut e, s(1), 80_000);
    let json = e.json(s(2));
    assert_eq!(json["count"], 2);
    assert_eq!(json["forced"], 1);
    assert_eq!(json["capable"], true);
    assert_eq!(json["last_cost"], 80_000, "the latest Epoch's cost");
    assert_eq!(json["forced_hour_bytes"], 80_000);
    assert_eq!(json["hour_bytes"], 180_000);
    let last = json["last_forced_ms"].as_f64().unwrap();
    assert_eq!(last, 1000.0);
    assert_eq!(json["next_forced_ms"].as_f64().unwrap(), last + 600_000.0);
    assert_eq!(e.next_forced(), Some(s(601)));

    // The time rule: nothing for 600 s, however many bytes.
    e.set_returning(s(2), false);
    e.set_returning(s(2), true);
    drawing(&mut e, s(10), 50_000_000);
    assert!(!e.may_force(s(600), true));
    assert_eq!(
        e.due(s(12)),
        Some(s(601)),
        "the run loop wakes at the time rule"
    );
    // At 601 s: the 5% rule applies now. 80,000 + 80,000 ≤ 5% of 50,180,000.
    assert!(e.may_force(s(601), true));

    // A busy hour no more: a session whose hour holds too few bytes waits for the bytes rule.
    let mut q = Epochs::new(t0, RdpEpochs::InChannel);
    epoch(&mut q, t0, 100_000);
    q.set_returning(t0, true);
    forced(&mut q, s(1), 100_000);
    drawing(&mut q, s(30), 1_000_000);
    // 100,000 spent + 100,000 estimated > 5% of 1,200,000.
    assert!(!q.may_force(s(700), true), "the 5% rule");
    let due = q.due(s(700)).expect("a recheck");
    assert!(due > s(700) && due <= s(760), "{due:?}");
    // 4,000,000 bytes more: 200,000 ≤ 5% of 5,200,000.
    drawing(&mut q, s(710), 4_000_000);
    assert!(q.may_force(s(711), true));
    // The estimate follows the latest Epoch: a natural one of 500,000 makes it too big.
    epoch(&mut q, s(712), 500_000);
    assert!(!q.may_force(s(713), true), "600,000 > 5% of 5,700,000");
    assert_eq!(q.json(s(713))["last_cost"], 500_000);
    // An hour after the forced Epoch it leaves the hour: the next is the first of its hour.
    assert!(
        q.may_force(s(1 + 3600), true),
        "sparing the first of the hour"
    );
    assert_eq!(q.json(s(1 + 3600))["forced_hour_bytes"], 0);

    // The sliding hour: bytes older than an hour leave it.
    let mut h = Epochs::new(t0, RdpEpochs::InChannel);
    drawing(&mut h, s(0), 1_000);
    drawing(&mut h, s(1800), 2_000);
    assert_eq!(h.hour_bytes(s(1800)), 3_000);
    assert_eq!(
        h.hour_bytes(s(3600)),
        2_000,
        "the first minute left the hour"
    );
    assert_eq!(h.hour_bytes(s(5460)), 0);

    // A forced Epoch whose repaint hasn't ended yet counts the estimate, then its cost.
    let mut p = Epochs::new(t0, RdpEpochs::InChannel);
    epoch(&mut p, t0, 40_000);
    p.set_returning(t0, true);
    p.asked(s(1));
    p.message(s(1), 10, true, false);
    p.answer(true);
    assert_eq!(p.forced_hour_bytes(s(1)), 40_000, "the estimate");
    p.message(s(1), 59_990, false, true);
    assert_eq!(p.forced_hour_bytes(s(1)), 60_000, "its cost");
    assert_eq!(p.json(s(2))["last_reset_ms"], 0.0);
}

/// The answer: `false` or none in 10 s makes the host not capable for good; a `NewEpoch` waits
/// for its answer; the idle rule's times.
#[test]
fn forced_epochs_answers_and_idle() {
    let t0 = Instant::now();
    let s = |n: u64| t0 + Duration::from_secs(n);
    let mut e = Epochs::new(t0, RdpEpochs::InChannel);
    epoch(&mut e, t0, 1_000);
    e.set_returning(s(1), true);
    e.input(s(1));
    assert!(!e.may_force(s(1), true), "input within 1 s");
    assert_eq!(e.due(s(1)), Some(s(2)));
    assert!(e.may_force(s(2), true));
    e.asked(s(2));
    assert!(!e.may_force(s(3), true), "one waits for its answer");
    assert_eq!(e.due(s(3)), None);
    assert_eq!(e.answer_due(), Some(s(12)));
    assert!(!e.answer_timed_out(s(11)));
    assert!(e.answer_timed_out(s(12)));
    let json = e.json(s(12));
    assert_eq!(json["capable"], false);
    assert_eq!(json["refused"], 1);
    assert_eq!(json["forced"], 0);
    assert!(!e.may_force(s(5000), true), "never again in the session");
    assert_eq!(e.due(s(5000)), None);

    let mut r = Epochs::new(t0, RdpEpochs::InChannel);
    r.set_returning(t0, true);
    r.asked(t0);
    r.answer(false);
    assert_eq!(r.json(t0)["capable"], false);
    assert_eq!(r.json(t0)["asking"], false);

    // Constant input: 10 s of returning sends it anyway.
    let mut i = Epochs::new(t0, RdpEpochs::InChannel);
    i.set_returning(t0, true);
    for n in 0..10 {
        i.input(s(n));
        assert!(!i.may_force(s(n), true));
    }
    i.input(s(10));
    assert!(i.may_force(s(10), true));
}

/// With `[rdp] epochs = "off"` (the default) no `Epoch` is ever forced, not
/// for a primary returning for an hour with no input, keyed, and every budget free; the stats say
/// `mode` "off" with `capable` null and `forced` 0. A host's own `Epoch` still counts. The same
/// session under "in-channel" forces one at once.
#[test]
fn no_epoch_is_forced_when_epochs_are_off() {
    let t0 = Instant::now();
    let s = |n: u64| t0 + Duration::from_secs(n);
    let mut off = Epochs::new(t0, RdpEpochs::Off);
    let mut on = Epochs::new(t0, RdpEpochs::InChannel);
    for e in [&mut off, &mut on] {
        epoch(e, t0, 100_000);
        drawing(e, s(1), 5_000_000);
        e.set_returning(s(1), true);
    }
    assert!(on.may_force(s(1), true), "in-channel: forced at once");
    for n in [1, 2, 11, 60, 601, 3600] {
        assert!(!off.may_force(s(n), true), "off: forced at {n} s");
        assert_eq!(off.due(s(n)), None, "off: a wake at {n} s");
    }
    // The host's own Epoch (a ResetGraphics after a resize) is counted as before.
    epoch(&mut off, s(3601), 90_000);
    assert!(!off.may_force(s(3602), true));
    let json = off.json(s(3602));
    assert_eq!(json["mode"], "off");
    assert_eq!(json["count"], 2);
    assert_eq!(json["forced"], 0);
    assert_eq!(json["refused"], 0);
    assert_eq!(json["capable"], serde_json::Value::Null);
    assert_eq!(json["asking"], false);
    assert_eq!(json["returning"], true);
    assert_eq!(json["last_forced_ms"], serde_json::Value::Null);
    assert_eq!(on.json(s(1))["mode"], "in-channel");
}
