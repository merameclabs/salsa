//! The settle tests: the screen record, settles and the drain, with tokio's clock paused.
//! A test plays the hub: each `Done` goes to the record, then wakes the watch.

use std::sync::Arc;
use std::time::Duration;

use salsa_ipc::picture::Rect;
use tokio::sync::watch;
use tokio::time::{Instant, advance};

use super::*;

/// 256 × 128: a grid of 4 × 2 tiles.
const SIZE: (u16, u16) = (256, 128);

struct Hub {
    screen: Arc<Screen>,
    tx: watch::Sender<Option<(u64, Instant)>>,
    rx: watch::Receiver<Option<(u64, Instant)>>,
    frame: u64,
    /// The next `Done`s' pictures are blank.
    blank: bool,
}

impl Hub {
    fn new() -> Self {
        let (tx, rx) = watch::channel(None);
        let mut hub = Self {
            screen: Arc::new(Screen::default()),
            tx,
            rx,
            frame: 0,
            blank: false,
        };
        // The first picture: every tile changed.
        hub.done_sized(SIZE, &(0..8).collect::<Vec<_>>(), 0);
        hub
    }

    /// A `Done` now that changed `tiles`, with `refining` tiles refining.
    fn done_sized(&mut self, size: (u16, u16), tiles: &[usize], refining: u32) {
        self.frame += 1;
        let mut changed = Vec::new();
        for &i in tiles {
            if changed.len() <= i / 8 {
                changed.resize(i / 8 + 1, 0);
            }
            changed[i / 8] |= 1 << (i % 8);
        }
        let now = Instant::now();
        self.screen.done(
            &Done {
                size,
                changed,
                refining,
                blank: self.blank,
            },
            now,
        );
        self.tx.send_replace(Some((self.frame, now)));
    }

    fn done(&mut self, tiles: &[usize]) {
        self.done_sized(SIZE, tiles, 0);
    }

    fn terms(until: Until, min: u64, quiet: u64, timeout: u64) -> Terms {
        Terms {
            until,
            min: Duration::from_millis(min),
            quiet: Duration::from_millis(quiet),
            timeout: Duration::from_millis(timeout),
        }
    }

    /// Starts a settle from now (t_first = t_last = now) leaving out `excluded`; the test plays
    /// `Done`s while it runs.
    fn settle(
        &self,
        terms: Terms,
        excluded: TileSet,
    ) -> tokio::task::JoinHandle<(Settled, Duration)> {
        let screen = self.screen.clone();
        let mut rx = self.rx.clone();
        let t = Instant::now();
        let watcher = screen.watch(t, excluded);
        tokio::spawn(async move {
            let s = settle(&screen, &mut rx, &watcher, terms, t).await;
            (s, t.elapsed())
        })
    }
}

fn none() -> TileSet {
    TileSet::empty(SIZE)
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Lets the spawned settle run, then moves the clock.
async fn after(n: u64) {
    tokio::task::yield_now().await;
    advance(ms(n)).await;
    tokio::task::yield_now().await;
}

#[tokio::test(start_paused = true)]
async fn settle_change_then_quiet_waits_for_a_change_then_quiet() {
    let mut hub = Hub::new();
    let task = hub.settle(Hub::terms(Until::ChangeThenQuiet, 0, 300, 5000), none());
    // No answer before a change, however long the screen is still.
    after(1000).await;
    assert!(!task.is_finished(), "answered before any change");
    // Changes at 1,000 and 1,200 ms; none within 300 ms of the last one answers.
    hub.done(&[1]);
    after(200).await;
    hub.done(&[2]);
    after(299).await;
    assert!(!task.is_finished(), "answered within quiet_ms of a change");
    after(1).await;
    let (s, took) = task.await.unwrap();
    assert_eq!(took, ms(1500));
    assert_eq!(
        s,
        Settled {
            until: Until::ChangeThenQuiet,
            settled: true,
            changed: true,
            waited_ms: 1500,
        }
    );
    assert_eq!(s.json()["until"], "change_then_quiet");
}

#[tokio::test(start_paused = true)]
async fn settle_quiet_honours_min_ms_and_quiet_ms() {
    let hub = Hub::new();
    // A still screen: quiet answers at t_last + max(min_ms, quiet_ms).
    for (min, quiet, want) in [(0, 300, 300), (800, 300, 800), (100, 500, 500)] {
        let task = hub.settle(Hub::terms(Until::Quiet, min, quiet, 5000), none());
        after(want - 1).await;
        assert!(!task.is_finished(), "min {min} quiet {quiet}: early");
        after(1).await;
        let (s, took) = task.await.unwrap();
        assert_eq!(took, ms(want), "min {min} quiet {quiet}");
        assert!(s.settled && !s.changed);
        assert_eq!(s.waited_ms, want);
    }
    // A change holds quiet until quiet_ms after it.
    let mut hub = Hub::new();
    let task = hub.settle(Hub::terms(Until::Quiet, 0, 300, 5000), none());
    after(250).await;
    hub.done(&[0]);
    after(299).await;
    assert!(!task.is_finished());
    after(1).await;
    let (s, took) = task.await.unwrap();
    assert_eq!(took, ms(550));
    assert!(s.settled && s.changed);
}

#[tokio::test(start_paused = true)]
async fn settle_change_returns_at_the_first_change() {
    let mut hub = Hub::new();
    let task = hub.settle(Hub::terms(Until::Change, 0, 300, 5000), none());
    after(400).await;
    assert!(!task.is_finished());
    hub.done(&[3]);
    let (s, took) = task.await.unwrap();
    assert_eq!(took, ms(400));
    assert!(s.settled && s.changed);
    // With min_ms, not before t_last + min_ms.
    let task = hub.settle(Hub::terms(Until::Change, 600, 300, 5000), none());
    after(100).await;
    hub.done(&[3]);
    after(499).await;
    assert!(!task.is_finished(), "before min_ms");
    after(1).await;
    let (s, took) = task.await.unwrap();
    assert_eq!((took, s.settled, s.until), (ms(600), true, Until::Change));
}

#[tokio::test(start_paused = true)]
async fn settle_times_out_unsettled() {
    let mut hub = Hub::new();
    // Nothing changes: change_then_quiet times out, changed false.
    let task = hub.settle(Hub::terms(Until::ChangeThenQuiet, 0, 300, 2000), none());
    after(2000).await;
    let (s, took) = task.await.unwrap();
    assert_eq!(took, ms(2000));
    assert_eq!((s.settled, s.changed, s.waited_ms), (false, false, 2000));
    // Changes every 100 ms: quiet never comes; changed as it was.
    let task = hub.settle(Hub::terms(Until::ChangeThenQuiet, 0, 300, 1000), none());
    for _ in 0..10 {
        after(100).await;
        hub.done(&[0]);
    }
    let (s, took) = task.await.unwrap();
    assert_eq!(took, ms(1000));
    assert_eq!((s.settled, s.changed), (false, true));
    // The clamp to the wait cap: the act's waits come off the cap, and a timeout over what is
    // left is cut to it; never below nothing.
    assert_eq!(act_timeout(ms(2000), ms(25_000), ms(1000)), ms(2000));
    assert_eq!(act_timeout(ms(8000), ms(4000), ms(1500)), ms(2500));
    assert_eq!(act_timeout(ms(2000), ms(4000), ms(4000)), ms(0));
    let task = hub.settle(
        Hub::terms(
            Until::ChangeThenQuiet,
            0,
            300,
            act_timeout(ms(8000), ms(4000), ms(1500)).as_millis() as u64,
        ),
        none(),
    );
    after(2500).await;
    let (s, _) = task.await.unwrap();
    assert_eq!((s.settled, s.waited_ms), (false, 2500));
}

/// Three changes of `tiles` 200 ms apart, outside any act: they become active.
async fn animate(hub: &mut Hub, tiles: &[usize]) {
    for _ in 0..3 {
        hub.done(tiles);
        after(200).await;
    }
}

#[tokio::test(start_paused = true)]
async fn settle_excludes_active_and_ignored_tiles() {
    let mut hub = Hub::new();
    // Tile 7 animates on its own; an act ignores tile 0 (its rect, in screen pixels).
    animate(&mut hub, &[7]).await;
    let now = Instant::now();
    assert!(hub.screen.active(now).contains(7));
    let ignore = [Rect {
        x: 10,
        y: 10,
        width: 20,
        height: 20,
    }];
    let act = hub.screen.excluded(now, &ignore, true);
    assert!(act.contains(0) && act.contains(7) && !act.contains(1));
    // An act's settle: changes of 7 and of 0 are no change; a change the act starts is.
    let window = hub.screen.window(now);
    let task = hub.settle(
        Hub::terms(Until::ChangeThenQuiet, 0, 300, 2000),
        act.clone(),
    );
    for _ in 0..4 {
        hub.done(&[7]);
        after(100).await;
        hub.done(&[0]);
        after(100).await;
    }
    assert!(!task.is_finished(), "an excluded tile's change counted");
    hub.done(&[5, 7]);
    after(300).await;
    // The animation goes on: only tile 5 changed, 300 ms ago.
    let (s, took) = task.await.unwrap();
    assert!(s.settled && s.changed, "{s:?}");
    assert_eq!(took, ms(1100));
    window.close(Instant::now());
    // An observe's settle leaves out only its ignore tiles: the running animation holds it.
    let observe = hub.screen.excluded(Instant::now(), &ignore, false);
    assert!(observe.contains(0) && !observe.contains(7));
    let task = hub.settle(Hub::terms(Until::Quiet, 0, 300, 1000), observe);
    for _ in 0..5 {
        after(200).await;
        hub.done(&[7]);
    }
    let (s, _) = task.await.unwrap();
    assert!(!s.settled && s.changed, "{s:?}");
}

#[tokio::test(start_paused = true)]
async fn settle_waits_while_progressive_tiles_refine() {
    let mut hub = Hub::new();
    // A pass at reduced quality: the newest Done says 4 tiles refine.
    hub.done_sized(SIZE, &[1], 4);
    let task = hub.settle(Hub::terms(Until::Quiet, 0, 300, 5000), none());
    after(1000).await;
    assert!(!task.is_finished(), "settled while tiles refine");
    // The upgrade comes; nothing refines.
    hub.done_sized(SIZE, &[1], 0);
    after(299).await;
    assert!(!task.is_finished());
    after(1).await;
    let (s, took) = task.await.unwrap();
    assert!(s.settled);
    assert_eq!(took, ms(1300));
    // A tile never upgraded holds a settle no longer than 2,000 ms from its Done.
    hub.done_sized(SIZE, &[2], 1);
    after(500).await;
    let task = hub.settle(Hub::terms(Until::Quiet, 0, 300, 5000), none());
    after(1499).await;
    assert!(!task.is_finished());
    after(1).await;
    let (s, took) = task.await.unwrap();
    assert!(s.settled);
    assert_eq!(took, ms(1500), "2,000 ms after the refining Done");
}

/// Windows holds a still black screen for seconds while it logs on or reconnects. A
/// blank picture (`Done.blank`) never settles, in any mode; the first Done that draws on it
/// lets the settle answer by its terms.
#[tokio::test(start_paused = true)]
async fn settle_never_answers_settled_on_a_blank_screen() {
    let mut hub = Hub::new();
    hub.blank = true;
    hub.done(&[0, 1, 2, 3, 4, 5, 6, 7]);
    // Still and blank: quiet times out unsettled, however quiet.
    let task = hub.settle(Hub::terms(Until::Quiet, 0, 300, 2000), none());
    after(1999).await;
    assert!(!task.is_finished(), "settled on a blank screen");
    after(1).await;
    let (s, took) = task.await.unwrap();
    assert_eq!((s.settled, s.changed, took), (false, false, ms(2000)));
    // A change that leaves it blank (a black screen redrawn black on another tile set, or a
    // change to another colour) is a change, but not settled: change and change_then_quiet wait.
    for until in [Until::Change, Until::ChangeThenQuiet] {
        let task = hub.settle(Hub::terms(until, 0, 300, 2000), none());
        after(100).await;
        hub.done(&[3]);
        after(1900).await;
        let (s, _) = task.await.unwrap();
        assert_eq!((s.settled, s.changed), (false, true), "{until:?}");
    }
    // The desktop comes: the settle answers 300 ms after the last change, as on any screen.
    let task = hub.settle(Hub::terms(Until::Quiet, 0, 300, 5000), none());
    after(1000).await;
    assert!(!task.is_finished());
    hub.blank = false;
    hub.done(&[5]);
    after(299).await;
    assert!(!task.is_finished());
    after(1).await;
    let (s, took) = task.await.unwrap();
    assert_eq!((s.settled, s.changed, took), (true, true, ms(1300)));
}

/// Windows draws its logon screens (the user's tile, Welcome, Applying user
/// settings) still, for seconds, before its logon notification. While the adapter says the
/// logon is pending, no settle is settled; the notification lets it answer by its terms, and a
/// server that never sends it holds settles at most [`LOGON_MAX`].
#[tokio::test(start_paused = true)]
async fn settle_waits_for_a_pending_windows_logon() {
    let hub = Hub::new();
    assert!(
        !hub.screen.windows(),
        "a server that doesn't notify its logon"
    );
    hub.screen.logon(false, Instant::now());
    assert!(hub.screen.windows());
    // A still logon screen: quiet times out unsettled.
    let task = hub.settle(Hub::terms(Until::Quiet, 0, 300, 2000), none());
    after(2000).await;
    let (s, _) = task.await.unwrap();
    assert_eq!((s.settled, s.changed), (false, false));
    // The notification comes at 1,000 ms: the settle answers then, once the screen has been
    // quiet for 300 ms (the hub wakes the settle with it).
    let task = hub.settle(Hub::terms(Until::Quiet, 0, 300, 5000), none());
    after(1000).await;
    assert!(!task.is_finished());
    hub.screen.logon(true, Instant::now());
    hub.tx.send_modify(|_| {});
    after(0).await;
    let (s, took) = task.await.unwrap();
    assert_eq!((s.settled, took), (true, ms(1000)));
    assert!(hub.screen.logging_on(Instant::now()).is_none());
    assert!(hub.screen.windows(), "still a Windows server");
    // A pending logon that is never notified holds settles no longer than LOGON_MAX from when it
    // was pending.
    let hub = Hub::new();
    hub.screen.logon(false, Instant::now());
    after(LOGON_MAX.as_millis() as u64 - 1000).await;
    let task = hub.settle(Hub::terms(Until::Quiet, 0, 300, 5000), none());
    after(999).await;
    assert!(!task.is_finished());
    after(1).await;
    let (s, took) = task.await.unwrap();
    assert_eq!((s.settled, took), (true, ms(1000)));
}

#[tokio::test(start_paused = true)]
async fn activity_and_events_count_only_changes_outside_acts() {
    let mut hub = Hub::new();
    // The open's observation takes nothing.
    assert!(hub.screen.take_events(SIZE).is_empty());
    // An act types into tile 1 many times, inside its window: no activity, no event.
    let window = hub.screen.window(Instant::now());
    for _ in 0..6 {
        hub.done(&[1]);
        after(100).await;
    }
    assert!(!hub.screen.active(Instant::now()).contains(1));
    // Its window ends 1 s after its last input when it takes no screen: a change then is its own.
    window.close(Instant::now() + AFTER_INPUT);
    after(900).await;
    hub.done(&[1]);
    assert!(hub.screen.take_events(SIZE).is_empty());
    assert!(hub.screen.active_regions(Instant::now()).is_empty());
    // After it: changes are unsolicited, and three in 3 s make a tile active.
    after(200).await;
    hub.done(&[1]);
    let events = hub.screen.take_events(SIZE);
    assert_eq!(
        events,
        vec![Event::UnsolicitedChange(Rect {
            x: 64,
            y: 0,
            width: 64,
            height: 64,
        })]
    );
    after(100).await;
    hub.done(&[1, 2]);
    after(100).await;
    hub.done(&[1]);
    let regions = hub.screen.active_regions(Instant::now());
    assert_eq!(regions.len(), 1);
    assert_eq!(
        (regions[0].rect, regions[0].hz),
        (
            Rect {
                x: 64,
                y: 0,
                width: 64,
                height: 64
            },
            1.0
        )
    );
    // An active tile's changes are no unsolicited change: only tile 2's first was.
    assert_eq!(
        hub.screen.take_events(SIZE),
        vec![Event::UnsolicitedChange(Rect {
            x: 64,
            y: 0,
            width: 128,
            height: 64,
        })]
    );
    hub.done(&[1]);
    assert!(hub.screen.take_events(SIZE).is_empty());
    // A dropped window (an act stopped early) still ends.
    let window = hub.screen.window(Instant::now());
    drop(window);
    after(AFTER_INPUT.as_millis() as u64 + 1).await;
    hub.done(&[6]);
    assert_eq!(hub.screen.take_events(SIZE).len(), 1);
    // Active regions: runs of active tiles in a row, clipped to the screen.
    let mut hub = Hub::new();
    hub.screen.take_events(SIZE);
    for _ in 0..4 {
        hub.done(&[4, 5, 7]);
        after(100).await;
    }
    let regions: Vec<_> = hub
        .screen
        .active_regions(Instant::now())
        .iter()
        .map(|r| (r.rect.x, r.rect.y, r.rect.width, r.rect.height, r.hz))
        .collect();
    assert_eq!(regions, vec![(0, 64, 128, 64, 1.3), (192, 64, 64, 64, 1.3)]);
}

#[tokio::test(start_paused = true)]
async fn a_caret_is_no_unsolicited_change() {
    let tile = |i: u16| {
        vec![Event::UnsolicitedChange(Rect {
            x: i * 64,
            y: 0,
            width: 64,
            height: 64,
        })]
    };
    // A caret blinks from the last act on; the model thinks for 2.5 s, then acts for 2.5 s.
    let mut hub = Hub::new();
    hub.screen.take_events(SIZE);
    for _ in 0..5 {
        after(500).await;
        hub.done(&[1]);
    }
    let window = hub.screen.window(Instant::now());
    for _ in 0..5 {
        after(500).await;
        hub.done(&[1]);
    }
    assert!(hub.screen.take_events(SIZE).is_empty());
    window.close(Instant::now());
    // The same caret, and a bubble that opened beside it once: the bubble alone.
    for i in 0..5 {
        after(500).await;
        hub.done(if i == 2 { &[1, 3] } else { &[1] });
    }
    drop(hub.screen.window(Instant::now()));
    assert_eq!(hub.screen.take_events(SIZE), tile(3));
    // One tile that changed right after an act (a tick box, a counter's step): told, whether the
    // next act begins at once or later, and beside a caret that goes on.
    for (rest, caret) in [(100, false), (900, false), (2500, false), (2500, true)] {
        let mut hub = Hub::new();
        hub.screen.take_events(SIZE);
        hub.screen.window(Instant::now()).close(Instant::now());
        after(50).await;
        hub.done(&[3]);
        for _ in 0..rest / 500 {
            after(500).await;
            if caret {
                hub.done(&[1]);
            }
        }
        after(rest % 500).await;
        drop(hub.screen.window(Instant::now()));
        assert_eq!(hub.screen.take_events(SIZE), tile(3), "{rest} {caret}");
    }
    // Something that changed three times and stopped (a page that filled in steps) is told.
    let mut hub = Hub::new();
    hub.screen.take_events(SIZE);
    for _ in 0..3 {
        after(200).await;
        hub.done(&[2]);
    }
    after(1100).await;
    drop(hub.screen.window(Instant::now()));
    assert_eq!(hub.screen.take_events(SIZE), tile(2));
    // Text that comes a few letters at a time within one tile is told at once, by an observation
    // and past an act's start: a run's wait that began then would sleep past it.
    for act in [false, true] {
        let mut hub = Hub::new();
        hub.screen.take_events(SIZE);
        for _ in 0..6 {
            after(40).await;
            hub.done(&[2]);
        }
        if act {
            drop(hub.screen.window(Instant::now()));
        }
        assert_eq!(hub.screen.take_events(SIZE), tile(2), "{act}");
    }
    // What comes as slowly as blinks (letters, a counter) looks like a caret while it comes. An
    // observation right after its last change says nothing, and the next, once it has stopped, does.
    // So does text that comes quickly from a desktop that is looked at only every 500 ms.
    for every in [300, 400, 500, 600, 900] {
        let mut hub = Hub::new();
        hub.screen.take_events(SIZE);
        for _ in 0..4 {
            after(every).await;
            hub.done(&[2]);
        }
        assert!(hub.screen.take_events(SIZE).is_empty(), "{every}");
        // It goes on once more after that observation.
        after(every).await;
        hub.done(&[2]);
        after(1100 - every).await;
        assert!(hub.screen.take_events(SIZE).is_empty(), "{every}");
        after(1100).await;
        assert_eq!(hub.screen.take_events(SIZE), tile(2), "{every}");
        assert!(hub.screen.take_events(SIZE).is_empty(), "{every}");
        // An act that begins right after it drops it: the picture that the act returns shows it.
        for _ in 0..4 {
            after(every).await;
            hub.done(&[2]);
        }
        hub.screen.window(Instant::now()).close(Instant::now());
        after(1100).await;
        assert!(hub.screen.take_events(SIZE).is_empty(), "{every}");
    }
    // Too few blinks to know a caret by: told, as any change.
    let mut hub = Hub::new();
    hub.screen.take_events(SIZE);
    for _ in 0..2 {
        after(500).await;
        hub.done(&[1]);
    }
    assert_eq!(hub.screen.take_events(SIZE), tile(1));
}

#[tokio::test(start_paused = true)]
async fn events_are_reported_once() {
    let mut hub = Hub::new();
    // Before the open's observation: the first picture, a change. The open's takes none.
    hub.done(&[3]);
    assert!(hub.screen.take_events(SIZE).is_empty());
    hub.done(&[2]);
    let first = hub.screen.take_events(SIZE);
    assert_eq!(first.len(), 1);
    assert!(hub.screen.take_events(SIZE).is_empty(), "taken once");
    // A new size: display_changed first, then a later change, with the new screen. The resize's
    // own picture is the display change, not an unsolicited one.
    hub.done_sized((128, 64), &[0, 1], 0);
    hub.done_sized((128, 64), &[1], 0);
    let events = hub.screen.take_events((128, 64));
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[0], Event::DisplayChanged((128, 64)));
    assert_eq!(events[0].name(), "display_changed");
    assert_eq!(
        events[1],
        Event::UnsolicitedChange(Rect {
            x: 64,
            y: 0,
            width: 64,
            height: 64
        })
    );
    assert!(hub.screen.take_events((128, 64)).is_empty());
    assert_eq!(hub.screen.size(), (128, 64));
}

#[tokio::test(start_paused = true)]
async fn the_drain_waits_at_most_300_ms() {
    let mut hub = Hub::new();
    let run = |hub: &Hub, excluded: TileSet| {
        let screen = hub.screen.clone();
        let mut rx = hub.rx.clone();
        let turn = Instant::now();
        tokio::spawn(async move {
            drain(&screen, &mut rx, &excluded, turn).await;
            turn.elapsed()
        })
    };
    // A still screen: no change in the 100 ms before the turn, so no wait.
    after(500).await;
    assert_eq!(run(&hub, none()).await.unwrap(), ms(0));
    // A change 60 ms before the turn counts: 40 ms more.
    hub.done(&[1]);
    after(60).await;
    let task = run(&hub, none());
    after(40).await;
    assert_eq!(task.await.unwrap(), ms(40));
    // A change 30 ms before the turn, and one 50 ms into the drain: 100 ms after that.
    after(500).await;
    hub.done(&[1]);
    after(30).await;
    let task = run(&hub, none());
    after(50).await;
    hub.done(&[1]);
    after(99).await;
    assert!(!task.is_finished());
    after(1).await;
    assert_eq!(task.await.unwrap(), ms(150));
    // Changes that go on: at most 300 ms.
    after(500).await;
    hub.done(&[1]);
    let task = run(&hub, none());
    for _ in 0..6 {
        after(60).await;
        hub.done(&[1]);
    }
    assert_eq!(task.await.unwrap(), ms(300));
    // An excluded tile's changes don't hold it.
    after(500).await;
    let excluded = TileSet::of_rects(
        SIZE,
        &[Rect {
            x: 64,
            y: 0,
            width: 1,
            height: 1,
        }],
    );
    // An excluded tile's changes, before the turn and during the drain, don't hold it.
    hub.done(&[1]);
    let task = run(&hub, excluded.clone());
    for _ in 0..4 {
        after(20).await;
        hub.done(&[1]);
    }
    assert_eq!(task.await.unwrap(), ms(0));
    after(500).await;
    hub.done(&[1, 2]);
    let task = run(&hub, excluded);
    for _ in 0..4 {
        after(20).await;
        hub.done(&[1]);
    }
    after(20).await;
    assert_eq!(task.await.unwrap(), ms(100), "tile 2's change, at the turn");
}

#[tokio::test(start_paused = true)]
async fn changed_since_names_the_tiles_of_the_recent_dones() {
    // The first picture changed every tile; over a second later, 2 then 5 change.
    let mut hub = Hub::new();
    after(1100).await;
    hub.done(&[2]);
    after(100).await;
    hub.done(&[5]);
    let now = Instant::now();
    let set = hub.screen.changed_since(now - ms(1000));
    assert!(set.contains(2) && set.contains(5) && !set.contains(0) && !set.contains(7));
    let set = hub.screen.changed_since(now - ms(50));
    assert!(!set.contains(2) && set.contains(5));
    // Another size's Dones say nothing of this grid.
    hub.done_sized((512, 128), &[9], 0);
    assert!(!hub.screen.changed_since(now).contains(1));
}

/// The press case: a button greys at once, nothing moves for a while, then the page comes, whole.
/// However the runner carries out the wait a model sends after its click, the picture shows the
/// new page for every page that waiting it out and then settling would have shown. (A wait that
/// ended once the screen was still lost most of them: `docs/reports/yardstick.md`.)
#[tokio::test(start_paused = true)]
async fn a_page_that_comes_after_a_rest_is_waited_for() {
    /// Whether the picture of a click, a wait of `wait` ms and a settle on `terms` shows a page
    /// that comes `page` ms after the click.
    async fn shows(wait: u64, terms: Terms, page: u64) -> bool {
        let mut hub = Hub::new();
        after(5000).await;
        let clicked = Instant::now();
        let watcher = hub.screen.watch(clicked, none());
        let (screen, mut rx) = (hub.screen.clone(), hub.rx.clone());
        let task = tokio::spawn(async move {
            sleep_until(clicked + ms(wait)).await;
            settle(&screen, &mut rx, &watcher, terms, clicked + ms(wait)).await;
            clicked.elapsed()
        });
        sleep_until(clicked + ms(20)).await;
        hub.done(&[1]);
        sleep_until(clicked + ms(page)).await;
        hub.done(&(0..8).collect::<Vec<_>>());
        task.await.unwrap() > ms(page)
    }
    let waited_out = Hub::terms(Until::ChangeThenQuiet, 0, 300, 2000);
    for wait in [1000, 2000, 3000] {
        let (left, settle) = crate::runner::anthropic::a_press_and_a_wait(wait);
        let terms = settle.map_or(waited_out, |s| {
            let n = |k: &str| s[k].as_u64().unwrap();
            let until = serde_json::from_value(s["until"].clone()).unwrap();
            Hub::terms(until, n("min_ms"), n("quiet_ms"), n("timeout_ms"))
        });
        let mut shown = 0;
        for page in (600..=3500).step_by(50) {
            if shows(wait, waited_out, page).await {
                shown += 1;
                assert!(shows(left, terms, page).await, "{wait} ms, page at {page}");
            }
        }
        assert!(shown >= (wait - 600) / 50, "{wait} ms: {shown}");
    }
}

/// Under the floor two updates a second say at most 2 Hz of a video: its second change begins a
/// closer look at the next two, and its rate is what lay between them. It is measured again every
/// ten seconds, and what an act changes measures nothing.
#[tokio::test(start_paused = true)]
async fn a_closer_look_under_the_floor_says_how_fast_something_moves() {
    let mut hub = Hub::new();
    let look = |hub: &Hub| hub.screen.look_closer(Instant::now());
    let hz = |hub: &Hub| -> Vec<f64> {
        let regions = hub.screen.active_regions(Instant::now());
        regions.iter().map(|r| r.hz).collect()
    };
    hub.done(&[7]);
    assert!(!look(&hub), "one change moves nothing");
    after(500).await;
    hub.done(&[7]);
    assert!(look(&hub));
    for _ in 0..2 {
        after(40).await;
        hub.done(&[7]);
        assert!(!look(&hub), "one look at a time");
    }
    assert_eq!(hz(&hub), [25.0]);
    // Two a second from there: still told as fast as it is, until it is looked at again.
    for i in 1..=19 {
        after(500).await;
        hub.done(&[7]);
        assert!(!look(&hub), "{i}");
        assert_eq!(hz(&hub), [25.0], "{i}");
    }
    after(500).await;
    hub.done(&[7]);
    assert!(look(&hub), "ten seconds later");
    for _ in 0..2 {
        after(100).await;
        hub.done(&[7]);
    }
    assert_eq!(hz(&hub), [10.0]);
    // It stops, and something slow comes there later: told by its own changes.
    after(3000).await;
    assert_eq!(hz(&hub), [] as [f64; 0]);
    for _ in 0..4 {
        after(900).await;
        hub.done(&[7]);
        look(&hub);
    }
    assert!(hz(&hub)[0] < 1.4, "{:?}", hz(&hub));

    // An act ends a look: its own changes say nothing.
    after(10_000).await;
    hub.done(&[7]);
    after(500).await;
    hub.done(&[7]);
    assert!(look(&hub));
    let window = hub.screen.window(Instant::now());
    for _ in 0..3 {
        after(20).await;
        hub.done(&[7]);
    }
    window.close(Instant::now());
    after(1).await;
    hub.done(&[7]);
    assert_eq!(hz(&hub), [1.0]);
}

/// Something that begins to move just after another was looked at is looked at too, and a screen on
/// which something new moves all the time is looked at once in five seconds.
#[tokio::test(start_paused = true)]
async fn closer_looks_are_for_what_is_new_and_are_few() {
    let mut hub = Hub::new();
    let mut looks = Vec::new();
    for i in 0..80_usize {
        after(500).await;
        // A tile for a second and a half, then the next.
        hub.done(&[i / 4 % 8]);
        if hub.screen.look_closer(Instant::now()) {
            looks.push(i);
            for _ in 0..2 {
                after(20).await;
                hub.done(&[i / 4 % 8]);
            }
        }
    }
    assert_eq!(looks[..2], [1, 5], "the second thing at once");
    // Forty seconds: one each five, and the spare one.
    assert!((7..=9).contains(&looks.len()), "{looks:?}");
}

/// What is slow is told as it is, and a caret stays none of the news.
#[tokio::test(start_paused = true)]
async fn a_closer_look_tells_a_slow_change_as_slow() {
    for (every, want) in [(530, 1.9), (900, 1.1)] {
        let mut hub = Hub::new();
        hub.screen.take_events(SIZE);
        let mut looked = 0;
        for _ in 0..8 {
            after(every).await;
            hub.done(&[7]);
            looked += u32::from(hub.screen.look_closer(Instant::now()));
        }
        assert_eq!(looked, 1);
        let hz = hub.screen.active_regions(Instant::now())[0].hz;
        assert!((hz - want).abs() < 0.3, "{hz} Hz each {every} ms");
        assert_eq!(hub.screen.take_events(SIZE), []);
    }
}
