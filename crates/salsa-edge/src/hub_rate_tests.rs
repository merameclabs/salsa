//! The rate control against a simulated link: a bottleneck of some capacity with an unbounded
//! queue (a bloated buffer, which TCP or QUIC fills before the edge's own queue grows), a one-way
//! delay each way, and an encoder that makes 30 access units a second at the target it was last
//! told, one access unit late (or fewer, each still a 30th of its target: `salsa encode`'s
//! pace with no input, or a screen that changes little). The page's main thread may stall (its
//! arrival times late, with no queue on the link), and over WebTransport the edge reads quinn's
//! smoothed RTT, which the bottleneck's queue lengthens and the page's thread doesn't.

use super::*;

/// What a run of the simulation saw.
struct Run {
    /// Bits a second the encoder made, per second of the run.
    sent_bps: Vec<u32>,
    /// Access units it made, per second of the run (30 unless the hub held it).
    frames: Vec<u32>,
    /// The queue delays (ms) of each second's arrivals, as the rate control measured them.
    queue_ms: Vec<Vec<u32>>,
    /// What each second's arrivals really waited (ms), from the edge's queuing them to their
    /// arrival, less the one-way delay: what the rate control's queue delay estimates.
    waited_ms: Vec<Vec<u32>>,
    /// The targets the encoder was told, with the second each came in.
    told: Vec<(u32, u32)>,
    rate: RateControl,
}

/// One link's capacity in bits a second from `from_s` on.
type Capacity = (u32, u32);

/// Runs `seconds` of 30 access units a second over a link of `capacity` (bits a second, changing
/// at each step's second) and `one_way` delay each way, starting with the encoder at `start_bps`.
/// Access unit numbers in `keys` are six times their size (a key frame).
fn simulate(capacity: &[Capacity], one_way: Duration, seconds: u32, keys: &[u64]) -> Run {
    // The page's clock is 7 s ahead of the edge's: only differences count.
    simulate_at(7_000_000, capacity, one_way, seconds, keys)
}

/// [`simulate`] with the page's clock `page_offset_us` ahead of the edge's.
fn simulate_at(
    page_offset_us: u64,
    capacity: &[Capacity],
    one_way: Duration,
    seconds: u32,
    keys: &[u64],
) -> Run {
    let encoder = Encoder {
        fps: 30,
        fill: 1.0,
        bps: 4_000_000,
    };
    simulate_encoder(page_offset_us, capacity, one_way, seconds, keys, encoder)
}

/// The simulated encoder: `fps` access units a second, each `fill` × a 30th of its target, which
/// starts at `bps` and never goes over it (the bitrate rule for its picture).
#[derive(Clone, Copy)]
struct Encoder {
    fps: u64,
    fill: f64,
    bps: u32,
}

/// [`simulate_at`] with an encoder of its own.
fn simulate_encoder(
    page_offset_us: u64,
    capacity: &[Capacity],
    one_way: Duration,
    seconds: u32,
    keys: &[u64],
    encoder: Encoder,
) -> Run {
    let page = Page {
        stalls: &[],
        quic: false,
        reader: false,
        answers: true,
    };
    simulate_page(
        page_offset_us,
        capacity,
        one_way,
        seconds,
        keys,
        encoder,
        page,
    )
}

/// The page, and its transport.
#[derive(Clone, Copy)]
struct Page<'a> {
    /// (from, to) in edge µs: the page's main thread is busy, and an access unit that arrives
    /// meanwhile is stamped (and its `VideoReceived` sent) at `to`.
    stalls: &'a [(u64, u64)],
    /// WebTransport: the edge reads quinn's smoothed RTT, the two one-way delays and the
    /// bottleneck's queue, every 250 ms.
    quic: bool,
    /// The bottleneck is the page's reading, not the path: its queue is in the page's receive
    /// buffer, which QUIC acks as it comes, and quinn's RTT is the one-way delays alone.
    reader: bool,
    /// Its `Hello` said it answers each access unit with a `VideoReceived` (a page does).
    answers: bool,
}

/// [`simulate_encoder`] with a page of its own.
fn simulate_page(
    page_offset_us: u64,
    capacity: &[Capacity],
    one_way: Duration,
    seconds: u32,
    keys: &[u64],
    encoder: Encoder,
    page: Page,
) -> Run {
    let mut path = None;
    let t0 = Instant::now();
    let mut rate = RateControl::new(t0);
    let mut encoder_bps = encoder.bps;
    let mut link_free_us = 0u64; // when the bottleneck is next free, edge µs
    // (due µs, frame, at_us, waited ms)
    let mut feedback: VecDeque<(u64, u64, u64, u32)> = VecDeque::new();
    let mut sent_bits = vec![0u64; seconds as usize];
    let mut frames = vec![0u32; seconds as usize];
    let mut queue_ms = vec![Vec::new(); seconds as usize];
    let mut waited_ms = vec![Vec::new(); seconds as usize];
    let mut told = Vec::new();
    let frame_us = 1_000_000 / encoder.fps;
    let mut next_frame_us = 0u64;
    let mut frame = 0u64;
    for now_us in (0..u64::from(seconds) * 1_000_000).step_by(500) {
        let now = t0 + Duration::from_micros(now_us);
        let second = (now_us / 1_000_000) as usize;
        let cap = capacity
            .iter()
            .rev()
            .find(|(from, _)| u64::from(*from) * 1_000_000 <= now_us)
            .expect("a capacity from 0")
            .1;
        if page.quic && now_us.is_multiple_of(250_000) {
            let queued = match page.reader {
                true => Duration::ZERO,
                false => Duration::from_micros(link_free_us.saturating_sub(now_us)),
            };
            path = Some(QuicPath {
                srtt: 2 * one_way + queued,
                congestion_events: 0,
            });
        }
        while feedback.front().is_some_and(|&(due, ..)| due <= now_us) {
            let (_, f, at_us, waited) = feedback.pop_front().unwrap();
            waited_ms[second].push(waited);
            rate.received(1, f, Some(at_us), path, now);
            queue_ms[second].extend(rate.take_queue_ms());
            if let Some(bps) = rate.report() {
                told.push((second as u32, bps));
                encoder_bps = bps.min(encoder.bps);
            }
        }
        if now_us >= next_frame_us {
            next_frame_us += frame_us;
            // The hub holds the encoder: this picture isn't encoded.
            if rate.congested(1, now) {
                continue;
            }
            frame += 1;
            let mut bytes = (f64::from(encoder_bps) / 30.0 / 8.0 * encoder.fill) as u64;
            if keys.contains(&frame) {
                bytes *= 6;
            }
            rate.sent((1, page.answers), frame, 0, bytes, now);
            sent_bits[second] += bytes * 8;
            frames[second] += 1;
            let start = link_free_us.max(now_us);
            link_free_us = start + bytes * 8 * 1_000_000 / u64::from(cap);
            let mut arrive = link_free_us + one_way.as_micros() as u64;
            if let Some(&(_, to)) = page
                .stalls
                .iter()
                .find(|&&(from, to)| (from..to).contains(&arrive))
            {
                arrive = to;
            }
            let back = arrive + one_way.as_micros() as u64;
            let waited = (arrive - now_us - one_way.as_micros() as u64) / 1000;
            feedback.push_back((back, frame, arrive + page_offset_us, waited as u32));
        }
    }
    Run {
        sent_bps: sent_bits.iter().map(|&b| b as u32).collect(),
        frames,
        queue_ms,
        waited_ms,
        told,
        rate,
    }
}

fn p95(samples: &[Vec<u32>]) -> u32 {
    let mut all: Vec<u32> = samples.iter().flatten().copied().collect();
    all.sort_unstable();
    all[(all.len() - 1) * 95 / 100]
}

fn mean(xs: &[u32]) -> u32 {
    (xs.iter().map(|&x| u64::from(x)).sum::<u64>() / xs.len() as u64) as u32
}

/// A 4 Mbps encoder on a 1 Mbps link with 30 ms each way: the target falls under the link
/// within two seconds, and from then on the encoder sends 60–100% of it, every picture (none
/// held), with a queue delay at most two frame intervals (S3's target) at the 95th percentile.
#[test]
fn the_target_falls_to_the_link_and_the_queue_stays_short() {
    let run = simulate(&[(0, 1_000_000)], Duration::from_millis(30), 20, &[]);
    let first = run.told.first().expect("told something");
    assert!(first.0 <= 2, "first told at {}s: {:?}", first.0, run.told);
    let settled = mean(&run.sent_bps[5..]);
    assert!(
        (600_000..=1_000_000).contains(&settled),
        "sent {settled} bps on a 1 Mbps link: {:?}",
        run.sent_bps
    );
    let q = p95(&run.queue_ms[5..]);
    assert!(q <= 66, "p95 queue delay {q} ms: {:?}", run.sent_bps);
    assert!(
        run.frames[5..].iter().all(|&n| n >= 29),
        "held: {:?}",
        run.frames
    );
}

/// The link drops from 3 Mbps to 800 kbps at 8 s: the target follows within 2 s, and the queue
/// built meanwhile drains, so the last 6 s queue no more than two frame intervals.
#[test]
fn the_target_follows_a_link_that_slows() {
    let run = simulate(
        &[(0, 3_000_000), (8, 800_000)],
        Duration::from_millis(20),
        20,
        &[],
    );
    let before = mean(&run.sent_bps[4..8]);
    assert!(
        before >= 1_800_000,
        "{before} bps before: {:?}",
        run.sent_bps
    );
    let after = mean(&run.sent_bps[10..]);
    assert!(
        (480_000..=800_000).contains(&after),
        "{after} bps after: {:?}",
        run.sent_bps
    );
    let q = p95(&run.queue_ms[14..]);
    assert!(q <= 66, "p95 queue delay {q} ms: {:?}", run.sent_bps);
}

/// A link that gets faster (1 Mbps, then 3 from 6 s): the target grows back towards it, at most
/// 25% a second, and not over half again what arrives.
#[test]
fn the_target_grows_on_a_faster_link() {
    let run = simulate(
        &[(0, 1_000_000), (6, 3_000_000)],
        Duration::from_millis(20),
        20,
        &[],
    );
    let at_6 = mean(&run.sent_bps[4..6]);
    let late = mean(&run.sent_bps[16..]);
    assert!(at_6 <= 1_000_000, "{at_6}: {:?}", run.sent_bps);
    assert!(
        late >= 2 * at_6 && late <= 3_000_000,
        "{late} late, {at_6} at 6 s: {:?}",
        run.sent_bps
    );
    for pair in run.sent_bps[6..].windows(2) {
        assert!(
            f64::from(pair[1]) <= f64::from(pair[0]) * 1.35,
            "grew too fast: {:?}",
            run.sent_bps
        );
    }
}

/// A key frame now and then (six times an access unit) on a link with room for the stream
/// doesn't take the target far down: it stays over 70% of the link.
#[test]
fn a_key_frame_is_not_a_slow_link() {
    let run = simulate(
        &[(0, 2_000_000)],
        Duration::from_millis(20),
        20,
        &[150, 300, 450],
    );
    let settled = mean(&run.sent_bps[3..]);
    assert!(
        settled >= 1_400_000,
        "{settled} bps on 2 Mbps with key frames: {:?} {:?}",
        run.sent_bps,
        run.told
    );
}

/// A still screen's few bytes, then one large access unit (a new stream's key frame, a window
/// uncovered), on a link of 1 Mbit/s a quarter of a second round: the large one queues behind
/// nothing but itself, and the time it took says what the link carries. The target comes down
/// to that, not to the trickle before it.
#[test]
fn a_burst_after_a_still_screen_cuts_to_what_the_link_carried() {
    let (cap, one_way) = (1_000_000u64, 125_000u64);
    let t0 = Instant::now();
    let mut rate = RateControl::new(t0);
    let mut link_free_us = 0u64;
    // (due µs, frame, at_us)
    let mut feedback: VecDeque<(u64, u64, u64)> = VecDeque::new();
    let mut frame = 0u64;
    for now_us in (0..6_000_000u64).step_by(500) {
        let now = t0 + Duration::from_micros(now_us);
        while feedback.front().is_some_and(|&(due, ..)| due <= now_us) {
            let (_, f, at_us) = feedback.pop_front().unwrap();
            rate.received(1, f, Some(at_us), None, now);
        }
        // 15 a second of 400 bytes; at 3 s, one of 30,000.
        if now_us.is_multiple_of(66_500) && !rate.congested(1, now) {
            frame += 1;
            let bytes = if now_us == 66_500 * 45 { 30_000 } else { 400 };
            rate.sent((1, true), frame, 0, bytes, now);
            link_free_us = link_free_us.max(now_us) + bytes * 8 * 1_000_000 / cap;
            let arrive = link_free_us + one_way;
            feedback.push_back((arrive + one_way, frame, arrive + 7_000_000));
        }
    }
    assert!(rate.decreases >= 1, "the burst queued: {:?}", rate.json());
    let target = rate.target();
    assert!(
        (700_000..=1_000_000).contains(&target),
        "{target} bps on 1 Mbps: {:?}",
        rate.json()
    );
}

/// The same still screen, and 40,000 bytes of its picture sent as they are (exact parts, which
/// no `VideoReceived` answers): the access units queue behind them, and the cut counts them as
/// what the link carried, not the access units alone.
#[test]
fn what_else_the_link_carried_counts_at_a_cut() {
    let (cap, one_way) = (1_000_000u64, 125_000u64);
    let t0 = Instant::now();
    let mut rate = RateControl::new(t0);
    let mut link_free_us = 0u64;
    let mut feedback: VecDeque<(u64, u64, u64)> = VecDeque::new();
    let mut frame = 0u64;
    for now_us in (0..6_000_000u64).step_by(500) {
        let now = t0 + Duration::from_micros(now_us);
        while feedback.front().is_some_and(|&(due, ..)| due <= now_us) {
            let (_, f, at_us) = feedback.pop_front().unwrap();
            rate.received(1, f, Some(at_us), None, now);
        }
        if now_us == 3_000_000 {
            rate.also(40_000, now);
            link_free_us = link_free_us.max(now_us) + 40_000 * 8 * 1_000_000 / cap;
        }
        if now_us.is_multiple_of(66_500) && !rate.congested(1, now) {
            frame += 1;
            rate.sent((1, true), frame, 0, 400, now);
            link_free_us = link_free_us.max(now_us) + 400 * 8 * 1_000_000 / cap;
            let arrive = link_free_us + one_way;
            feedback.push_back((arrive + one_way, frame, arrive + 7_000_000));
        }
    }
    assert!(rate.decreases >= 1, "the parts queued: {:?}", rate.json());
    let target = rate.target();
    assert!(
        (450_000..=1_000_000).contains(&target),
        "{target} bps on 1 Mbps: {:?}",
        rate.json()
    );
}

/// A link with room for the encoder's whole stream never lowers it: the encoder isn't told.
#[test]
fn a_fast_link_leaves_the_rule_alone() {
    let run = simulate(&[(0, 50_000_000)], Duration::from_millis(5), 10, &[]);
    assert!(run.told.is_empty(), "{:?}", run.told);
    assert_eq!(run.rate.target, MAX_BPS);
}

/// What the encoder hears: nothing at the top, then each move of 5% or more; after it forgot,
/// the target again. A new attachment keeps the target and forgets the samples; a
/// `VideoReceived` of another attachment, of a frame never sent, or twice, changes nothing.
#[test]
fn rate_reports_and_attachments() {
    let t0 = Instant::now();
    let mut r = RateControl::new(t0);
    assert_eq!(r.report(), None);
    r.target = 1_000_000;
    assert_eq!(r.report(), Some(1_000_000));
    assert_eq!(r.report(), None);
    r.target = 1_040_000;
    assert_eq!(r.report(), None, "under 5%");
    r.target = 1_060_000;
    assert_eq!(r.report(), Some(1_060_000));
    r.forgotten();
    assert_eq!(r.report(), Some(1_060_000));

    r.sent((1, false), 10, 0, 1000, t0);
    r.received(1, 10, Some(5_000), None, t0 + Duration::from_millis(5));
    assert_eq!(r.delays.len(), 1);
    r.received(1, 10, Some(6_000), None, t0 + Duration::from_millis(6));
    r.received(1, 99, Some(6_000), None, t0 + Duration::from_millis(6));
    r.received(2, 11, Some(6_000), None, t0 + Duration::from_millis(6));
    assert_eq!(r.delays.len(), 1, "ignored");
    r.sent((2, false), 12, 0, 1000, t0 + Duration::from_millis(7));
    assert!(r.delays.is_empty(), "a new attachment, a new link");
    assert_eq!((r.target, r.told), (1_060_000, Some(1_060_000)));
    r.received(1, 12, Some(9_000), None, t0 + Duration::from_millis(9));
    assert!(r.delays.is_empty(), "the old attachment's");
    r.received(2, 12, Some(9_000), None, t0 + Duration::from_millis(9));
    assert_eq!(r.delays.len(), 1);
}

/// Only the clocks' differences count: a page whose clock is 10 ms or 10 minutes ahead of the
/// edge's (`performance.now()` counts from the page's load) is paced alike, decreases and all.
#[test]
fn the_page_s_clock_offset_changes_nothing() {
    let run = |offset_us| {
        let r = simulate_at(
            offset_us,
            &[(0, 1_000_000)],
            Duration::from_millis(30),
            10,
            &[],
        );
        (r.told, r.rate.decreases, r.frames)
    };
    let near = run(10_000);
    assert_eq!(near, run(600_000_000));
    assert_eq!(near, run(7_000_000));
}

/// With no input `salsa encode` sends 15 pictures of text a second, each a 30th
/// of its target, so makes half of it. A link of 800 kbps that then gets fast (from 10 s) brings the
/// target down, then back up to the encoder's rule while the person only watches: it isn't
/// capped at half again the half the encoder makes.
#[test]
fn a_paced_encoder_s_target_grows_back() {
    let run = simulate_encoder(
        7_000_000,
        &[(0, 800_000), (10, 50_000_000)],
        Duration::from_millis(20),
        30,
        &[],
        Encoder {
            fps: 15,
            fill: 1.0,
            bps: 4_000_000,
        },
    );
    let low = run
        .told
        .iter()
        .filter(|&&(s, _)| s < 10)
        .map(|&(_, b)| b)
        .min()
        .expect("told before 10 s");
    assert!(low <= 1_600_000, "{low}: {:?}", run.told);
    let before = mean(&run.sent_bps[5..10]);
    assert!(before <= 800_000, "{before}: {:?}", run.sent_bps);
    assert!(
        run.rate.target >= 4_000_000,
        "the target stayed at {} after the link got fast: {:?}",
        run.rate.target,
        run.told
    );
    let late = mean(&run.sent_bps[25..]);
    assert!(late >= 1_800_000, "{late}: {:?}", run.sent_bps);
    assert!(
        run.frames[12..].iter().all(|&n| n >= 14),
        "held: {:?}",
        run.frames
    );
}

/// A screen that changes little (each picture a tenth of its share of the target, at 15 a
/// second) doesn't raise a target cut on a slow link, once the link gets fast: the pace counts
/// `salsa encode`'s own, and no more.
#[test]
fn a_still_screen_doesn_t_raise_the_target() {
    let run = simulate_encoder(
        7_000_000,
        &[(0, 100_000), (10, 50_000_000)],
        Duration::from_millis(20),
        20,
        &[],
        Encoder {
            fps: 15,
            fill: 0.1,
            bps: 4_000_000,
        },
    );
    let at_10 = run
        .told
        .iter()
        .rfind(|&&(s, _)| s < 10)
        .expect("told before 10 s")
        .1;
    assert!(at_10 < 1_000_000, "{at_10}: {:?}", run.told);
    assert!(
        run.told.iter().all(|&(s, b)| s < 10 || b <= at_10),
        "grew from {at_10}: {:?}",
        run.told
    );
}

/// The window's hold ends by time, [`QUEUED_HOLD`] after the last overuse, with the bytes still
/// in flight: nothing need arrive (a picture frozen for good). `hold_until`
/// says when, for the hub's timer.
#[test]
fn the_window_s_hold_ends_by_time() {
    let t0 = Instant::now();
    let mut r = RateControl::new(t0);
    assert_eq!(r.hold_until(), None);
    // Access units each 33 ms, each arriving 30 ms later than the one before: overuse.
    let mut now = t0;
    for n in 1..=20u64 {
        now = t0 + Duration::from_millis(33 * n);
        r.sent((1, false), n, 0, 4_000, now);
        r.received(
            1,
            n,
            Some(5_000_000 + n * 63_000),
            None,
            now + Duration::from_millis(5),
        );
    }
    let until = r.hold_until().expect("an overuse");
    // Then many in flight, none arriving.
    for n in 21..=60u64 {
        r.sent((1, false), n, 0, 4_000, now);
    }
    assert!(r.congested(1, until - Duration::from_millis(1)));
    assert!(!r.congested(1, until));
    assert!(
        !r.congested(2, until - Duration::from_millis(1)),
        "another attachment"
    );
    assert_eq!(until, r.last_overuse.unwrap() + QUEUED_HOLD);
}

/// WebTransport's own signals: a page whose main
/// thread stalls 300 ms every 2 s, on a link of 8 Mbit/s that carries the stream with room to
/// spare, stamps the access units of each stall late. Over WSS the rate control can't tell that
/// from a queue, and cuts; over WebTransport quinn's RTT didn't grow, the target stays where it
/// was, and the window holds the encoder for no longer than a stall. A real queue (a bloated
/// buffer at 1 Mbit/s) lengthens quinn's RTT as well, and over WebTransport the target still
/// falls to the link with a short queue; so it does for a page that reads no faster than
/// 1 Mbit/s, whose queue quinn's RTT doesn't show, once it has lasted longer than a stall, and
/// the window keeps that queue short meanwhile.
#[test]
fn a_late_page_clock_isn_t_a_queue_over_webtransport() {
    let stalls: Vec<(u64, u64)> = (1..10)
        .map(|n| (n * 2_000_000, n * 2_000_000 + 300_000))
        .collect();
    let encoder = Encoder {
        fps: 30,
        fill: 1.0,
        bps: 4_000_000,
    };
    let run = |quic, capacity: &[Capacity], stalls: &[(u64, u64)]| {
        let page = Page {
            stalls,
            quic,
            reader: false,
            answers: true,
        };
        let ms = Duration::from_millis(10);
        simulate_page(7_000_000, capacity, ms, 20, &[], encoder, page)
    };
    let wss = run(false, &[(0, 8_000_000)], &stalls);
    assert!(wss.rate.decreases > 0, "{:?}", wss.told);
    let mut wt = run(true, &[(0, 8_000_000)], &stalls);
    assert_eq!(wt.rate.decreases, 0, "{:?}", wt.told);
    assert!(wt.rate.page_late > 0);
    assert_eq!(wt.rate.target(), MAX_BPS);
    assert_eq!(wt.rate.report(), None, "{:?}", wt.told);
    // The window may hold the encoder while a stall's access units wait to be stamped (the page
    // shows none of them meanwhile), never much longer: its late arrivals empty it at once.
    assert!(wt.frames.iter().all(|&f| f >= 20), "{:?}", wt.frames);
    // A bloated buffer at 1 Mbit/s: quinn's RTT shows its queue.
    let bloated = run(true, &[(0, 1_000_000)], &[]);
    assert!(bloated.rate.decreases > 0);
    // The target saws about the link (850k to 1.11M, its last value wherever the saw stands):
    // every one told from 10 s within that, and what was sent under the link.
    assert!(
        bloated
            .told
            .iter()
            .all(|&(s, b)| s < 10 || (600_000..=1_150_000).contains(&b)),
        "{:?}",
        bloated.told
    );
    let sent = mean(&bloated.sent_bps[10..]);
    assert!(sent <= 1_000_000, "{sent}: {:?}", bloated.sent_bps);
    assert!(
        p95(&bloated.queue_ms[10..]) <= 100,
        "{:?}",
        &bloated.queue_ms[10..]
    );
    // A page that reads 1 Mbit/s queues the rest in its own receive buffer, which quinn's RTT
    // doesn't show: once its queue has lasted PAGE_STALL the target still falls, and the queue
    // stays within what grows in that time (a stall's never does).
    let page = Page {
        stalls: &[],
        quic: true,
        reader: true,
        answers: true,
    };
    let ms = Duration::from_millis(10);
    let reader = simulate_page(7_000_000, &[(0, 1_000_000)], ms, 20, &[], encoder, page);
    // The window holds its queue short, and the target saws about the link as over WSS (850k to
    // 1.11M): every one told from 10 s within that, and what was sent under the link.
    assert!(reader.rate.decreases > 0, "{:?}", reader.told);
    assert!(
        reader.told.iter().all(|&(s, b)| s < 10 || b <= 1_150_000),
        "{:?}",
        reader.told
    );
    let sent = mean(&reader.sent_bps[10..]);
    assert!(sent <= 1_000_000, "{sent}: {:?}", reader.sent_bps);
    assert!(
        p95(&reader.queue_ms[10..]) <= 200,
        "{:?}",
        &reader.queue_ms[10..]
    );
}

/// A page that reads 300 kbit/s over WebTransport, from the open (a ~9 s queue
/// kept for ~26 s). Its queue is in its own receive buffer, which quinn's RTT doesn't show, so
/// the target falls only once the queue has lasted [`PAGE_STALL`]; but the window holds what is
/// in flight from the first overuse the delays show, as over WSS, and the stream settles as fast
/// as there: no access unit waits longer, the queue is short from 8 s, and pictures come.
#[test]
fn a_slow_reader_over_webtransport_settles_from_the_open() {
    // 1024 × 768's rule.
    let encoder = Encoder {
        fps: 30,
        fill: 1.0,
        bps: 3_000_000,
    };
    let run = |quic| {
        let page = Page {
            stalls: &[],
            quic,
            reader: true,
            answers: true,
        };
        let ms = Duration::from_millis(10);
        simulate_page(7_000_000, &[(0, 300_000)], ms, 18, &[], encoder, page)
    };
    let (wss, wt) = (run(false), run(true));
    let max = |run: &Run| run.waited_ms.iter().flatten().max().copied().unwrap_or(0);
    assert!(
        max(&wt) <= max(&wss) * 11 / 10,
        "the longest wait: {} ms over WebTransport, {} over WSS",
        max(&wt),
        max(&wss)
    );
    assert!(wt.rate.decreases > 0, "{:?}", wt.told);
    assert!(p95(&wt.waited_ms[8..]) <= 150, "{:?}", &wt.waited_ms[8..]);
    assert!(wt.frames[8..].iter().all(|&f| f >= 20), "{:?}", wt.frames);
}

/// A queue that outlasts the base window: a page that reads 200 kbit/s from the
/// open, where the encoder's first second at 1024 × 768's rule takes ~15 s to cross (its `Hello`
/// didn't say it answers, so the window doesn't hold it from its open). The least
/// round trip is kept while the queue lasts, so the window holds the encoder until it has drained
/// at the link's whole rate, and the picture comes back with a short queue; on both transports.
#[test]
fn a_queue_longer_than_the_base_window_still_drains() {
    let encoder = Encoder {
        fps: 30,
        fill: 1.0,
        bps: 3_000_000,
    };
    for quic in [false, true] {
        let page = Page {
            stalls: &[],
            quic,
            reader: true,
            answers: false,
        };
        let ms = Duration::from_millis(10);
        let run = simulate_page(7_000_000, &[(0, 200_000)], ms, 30, &[], encoder, page);
        // Its queue lasted past the base window, and then went.
        let at_11 = run.waited_ms[11].iter().min().copied().unwrap_or(0);
        assert!(at_11 > 1_000, "quic {quic}: {:?}", run.waited_ms[11]);
        assert!(
            p95(&run.waited_ms[22..]) <= 200,
            "quic {quic}: {:?} frames {:?}",
            &run.waited_ms[22..],
            run.frames
        );
        assert!(
            run.frames[22..].iter().all(|&f| f >= 20),
            "quic {quic}: {:?}",
            run.frames
        );
    }
}

/// What a watcher's link did over [`watch_run`]'s 30 s.
struct WatchRun {
    /// Each try of the top layer: when it came back (µs), and how long it stayed.
    tries: Vec<(u64, u64)>,
    /// What each second's arrivals waited (ms) at the bottleneck.
    waited_ms: Vec<Vec<u32>>,
    /// The access units it missed, by layer.
    dropped: [u32; LAYERS],
    link: WatchLink,
}

/// 30 s of the watch rung in L1T3 at 30 access units a second (base, top, middle, top: about
/// 1,050, 770 and 1,070 kbit/s, as testsrc2 at 1024 × 768 makes them) to one watcher, whose page
/// reads the base and middle layers and a third of the top one (desktop.watch-link's watcher L):
/// its queue is in its own receive buffer. Over WebTransport (`quic`) the edge reads quinn's RTT,
/// which that queue doesn't lengthen.
fn watch_run(quic: bool) -> WatchRun {
    let gop = [(0usize, 17_500u64), (2, 8_900), (1, 12_800), (2, 8_900)];
    let cap: u64 = 1_050_000 + 770_000 + 1_070_000 / 3;
    let one_way = 20_000u64;
    let seconds = 30u64;
    let t0 = Instant::now();
    let mut link = WatchLink::new(t0);
    let mut rates = LayerRates::default();
    let path = quic.then_some(QuicPath {
        srtt: Duration::from_micros(2 * one_way),
        congestion_events: 0,
    });
    let mut free_us = 0u64;
    // (due µs, frame, page µs)
    let mut feedback: VecDeque<(u64, u64, u64)> = VecDeque::new();
    let mut waited_ms = vec![Vec::new(); seconds as usize];
    let mut tries: Vec<(u64, u64)> = Vec::new();
    let (mut layers, mut dropped, mut frame) = (LAYERS, [0u32; LAYERS], 0u64);
    for now_us in (0..seconds * 1_000_000).step_by(500) {
        let now = t0 + Duration::from_micros(now_us);
        while feedback.front().is_some_and(|&(due, ..)| due <= now_us) {
            let (_, f, at_us) = feedback.pop_front().unwrap();
            link.received(1, f, Some(at_us), path, now);
        }
        if now_us < frame * 1_000_000 / 30 {
            continue;
        }
        frame += 1;
        let (layer, bytes) = gop[(frame % 4) as usize];
        rates.push(now, layer, bytes);
        let took = link.layers(now, rates.bps(now));
        if took == LAYERS && layers < LAYERS {
            tries.push((now_us, 0));
        } else if took < LAYERS
            && layers == LAYERS
            && let Some(t) = tries.last_mut()
        {
            t.1 = now_us - t.0;
        }
        layers = took;
        if layer >= took {
            dropped[layer] += 1;
            continue;
        }
        link.sent(1, frame, layer, bytes, now);
        free_us = free_us.max(now_us) + bytes * 8 * 1_000_000 / cap;
        let arrive = free_us + one_way;
        waited_ms[(arrive / 1_000_000).min(seconds - 1) as usize]
            .push(((arrive - now_us - one_way) / 1000) as u32);
        // The page's clock is 3 s ahead of the edge's.
        feedback.push_back((arrive + one_way, frame, arrive + 3_000_000));
    }
    WatchRun {
        tries,
        waited_ms,
        dropped,
        link,
    }
}

/// A watcher's link takes the top layer away from a page that reads too slowly for it, and tries
/// it again now and then, and over WebTransport each try is as short as over WSS: the try's
/// overuse takes the layer away again from the arrivals' spread, though quinn's RTT doesn't show
/// the page's queue (before this: tries of 1.6 s after PAGE_STALL, and desktop.watch-link's
/// queue delay's p95 of 348 ms). The base and middle layers always go, and the queue of any 5 s
/// (the dev stats' window) from the first try on is as short as over WSS.
#[test]
fn a_watcher_s_try_of_the_top_layer_is_short_over_webtransport() {
    let (wss, wt) = (watch_run(false), watch_run(true));
    for (name, run) in [("wss", &wss), ("webtransport", &wt)] {
        assert_eq!(
            run.dropped[..2],
            [0, 0],
            "{name}: the base and middle layers all went"
        );
        assert!(
            run.dropped[2] >= 300,
            "{name}: most of the top layer didn't: {:?}",
            run.dropped
        );
        assert_eq!(run.link.layers, 2, "{name}: {}", run.link.json());
        assert!(
            run.tries.len() >= 2,
            "{name}: it tried the top layer again: {:?}",
            run.tries
        );
        assert!(
            run.tries.iter().all(|&(_, lasted)| lasted <= 500_000),
            "{name}: each try lasted at most 500 ms: {:?}",
            run.tries
        );
    }
    // The worst 5 s from the run's first try on.
    let worst = |run: &WatchRun| {
        let first = (run.tries[0].0 / 1_000_000) as usize;
        (first..run.waited_ms.len() - 5)
            .map(|from| p95(&run.waited_ms[from..from + 5]))
            .max()
            .expect("a try before 25 s")
    };
    let (a, b) = (worst(&wss), worst(&wt));
    assert!(
        b <= 200 && b <= a * 11 / 10,
        "the queue delay's worst p95 over 5 s: {b} ms over WebTransport, {a} over WSS: tries {:?} and {:?}",
        wt.tries,
        wss.tries
    );
}

/// A page that reads 300 kbit/s from its open: the
/// encoder starts at 1024 × 768's rule with a key frame (2 s of the link), and nothing has
/// measured the link. Without the hold the first second queued ~8 s of it before the first
/// `VideoReceived` came, and the window then held the encoder while that drained. A page that
/// says it answers is held from its first access unit instead, so over WSS and over WebTransport
/// a fresh picture (made less than 500 ms before it arrives) comes within 3 s, and from 5 s on the
/// queue delay is under 200 ms at the 95th percentile, as the rate control measures it and as the
/// link really kept it. A page that doesn't say so is never held for it: nothing arrives.
#[test]
fn a_slow_page_s_open_queues_little() {
    let encoder = Encoder {
        fps: 30,
        fill: 1.0,
        bps: 3_000_000,
    };
    for quic in [false, true] {
        let page = Page {
            stalls: &[],
            quic,
            reader: true,
            answers: true,
        };
        let ms = Duration::from_millis(10);
        let run = simulate_page(7_000_000, &[(0, 300_000)], ms, 12, &[1], encoder, page);
        let fresh = run.waited_ms[..3].iter().flatten().any(|&w| w < 500);
        assert!(fresh, "quic {quic}: {:?}", &run.waited_ms[..4]);
        let (queue, waited) = (p95(&run.queue_ms[5..]), p95(&run.waited_ms[5..]));
        assert!(
            queue < 200 && waited < 200,
            "quic {quic}: p95 {queue} ms measured, {waited} ms waited; {:?} frames {:?}",
            &run.waited_ms[..6],
            run.frames
        );
        assert!(
            run.frames[5..].iter().all(|&f| f >= 20),
            "quic {quic}: {:?}",
            run.frames
        );
    }
    // A page that sends no `VideoReceived`, and never said it would: 600 access units in flight
    // over 20 s of its link, and the encoder never held.
    let t0 = Instant::now();
    let mut r = RateControl::new(t0);
    for n in 1..=600u64 {
        let now = t0 + Duration::from_millis(33 * n);
        r.sent((1, false), n, 0, 12_500, now);
        assert!(!r.congested(1, now), "held at access unit {n}");
    }
    assert_eq!(r.hold_until(), None);
}
