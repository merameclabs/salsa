//! The native rung's rate control (`docs/design/display-and-media.md` §7.2): V paced to
//! its viewer's link. It is delay-based, and reads one signal on both transports: the page's
//! `VideoReceived{frame, at_us}` for each access unit, sent as it arrives whole, with the arrival
//! time on the page's own clock. Nothing here sends anything: the hub tells `salsa encode` the
//! target ([`salsa_ipc::encode::ToEncode::Rate`]), and the rung's encoder retargets as it goes.
//!
//! - **The delay** of an access unit is its arrival on the page's clock less when the hub queued
//!   it for the slot's connection, on the edge's: the edge's own queue, the transport's buffers
//!   and the path, plus the two clocks' offset, which the base delay takes away. The base delay
//!   is the least of the last [`BASE_WINDOW`] of the access unit's layer (the native rung has
//!   one; the watch rung's base layer's carry the most bytes, and would always look queued
//!   behind the top layer's, whose few bytes cross a slow link sooner); the **queue delay** is a
//!   delay less the base, and
//!   its smoothed value weighs each new one by [`SMOOTHING`]. The arrival time is the page's, not
//!   when its feedback reached the edge: so the way back, and a WebSocket's delayed TCP acks,
//!   don't count (the design's arrival times on WSS, which serve WebTransport as well, so that
//!   the two transports are paced alike).
//! - **The incoming rate** is the bytes of the access units that arrived over the last
//!   [`RATE_WINDOW`] of the page's clock, measured once that much has passed since the first.
//! - **Overuse:** the smoothed queue delay over [`OVERUSE`] and still growing (over its value at
//!   the last sample) brings the target down to [`DECREASE`] × the incoming rate (or × the target,
//!   before there is a rate), never up, and at most once per [`DECREASE_GAP`] or twice the least
//!   round trip (the edge's own: the base delay holds the clocks' offset): the queue built before
//!   the cut drains after it, and isn't counted twice. The incoming rate alone can't say what
//!   a link carries when the screen was still before it queued: its window then holds a
//!   trickle, or nothing (and the rate is that of the last time the screen moved), and a 1
//!   Mbit/s link's target fell to the least, 150 kbit/s, at each key frame and each window
//!   uncovered. So the cut is from **what the link showed** when that is more: an access unit
//!   that waited `q` in the queue crossed the bottleneck with everything the viewer was sent in
//!   the time `w` before it (the link keeps their order), so the link carried those bytes in
//!   `w + q` at most, for any `w` up to [`RATE_WINDOW`]; the most of those rates, kept for
//!   [`RATE_WINDOW`]. Everything counts there: the access units, and the parts of the picture
//!   sent as they are ([`RateControl::also`]), which no `VideoReceived` answers and which
//!   queue the access units behind them.
//! - **Underuse:** a smoothed queue delay under [`NORMAL`] lets the target grow by [`GROWTH`] a
//!   second, to no more than [`HEADROOM`] × the incoming rate × the encoder's pace (a still
//!   screen's few bytes don't raise it without bound), nor [`MAX_BPS`]. Between the two it holds.
//!   The **pace** is how far under [`FULL_FPS`] the edge sent the window's access units, from 1
//!   to [`MAX_PACE`]: `salsa encode` makes each picture of its target at 30 a second, but sends
//!   at most 15 a second of text nobody is typing at (`OUTPUT_PACE`; a video keeps every
//!   picture), and so makes half its target while a person watches text scroll. Without it a
//!   target cut on a slow link never grew back unless the person moved the mouse.
//!   Fewer than 15 a second is the screen's own stillness, which doesn't count.
//! - **The window** drops the encoder's input while a queue the delays showed drains: for
//!   [`QUEUED_HOLD`] after the last overuse, the bytes sent and not yet received (whose
//!   `VideoReceived` hasn't reached the hub) stay within the incoming rate times the least round
//!   trip and [`SLACK`], and the hub holds the rung while they don't. The delays lag the link by the
//!   queue they measure; the bytes in flight don't, so a stream far over its link (a path's
//!   bloated buffer, which TCP or QUIC fill before the edge's own queue grows) stops at once,
//!   and the queue drains at the link's whole rate rather than at its last 15%. The round trip is
//!   the edge's own, from queuing an access unit to its `VideoReceived`, the least of
//!   [`BASE_WINDOW`], kept while the smoothed queue delay is over [`OVERUSE`]: none measures the
//!   path's own until the queue drains (`RateControl::trim_trips`). (The passthrough
//!   pacer keeps the same window.) The hold ends when the bytes drain or [`QUEUED_HOLD`]
//!   passes, whichever is first: the hub wakes at
//!   [`RateControl::hold_until`] for the second, with nothing in flight to say so.
//! - **A link's start**: the target starts at the
//!   rule's bitrate, and nothing is known of the link until its first `VideoReceived`, which on a
//!   page that reads 300 kbit/s came after ~1 s, behind 28–33 pictures (~8 s of the link). So on
//!   a link whose page said it answers (`Hello.video_received`) the window applies from its first
//!   access unit, as after an overuse: [`START_WINDOW`] in flight until the incoming rate is
//!   measured, each arrival meanwhile holding it on for [`QUEUED_HOLD`], then the rate's window.
//!   A page that didn't say so (a probe that sends none) is never held for an answer that won't
//!   come.
//! - **Bounds:** from [`MIN_BPS`] to [`MAX_BPS`], the top of the bitrate rule, which `salsa
//!   encode` also applies. A target starts at [`MAX_BPS`]: the rule's bitrate, until the link says
//!   otherwise (and the window holds what goes meanwhile). The hub tells the encoder when the
//!   target moved by [`REPORT_STEP`] or more from what it last told it.
//! - **A new attachment** (a resume, perhaps on the other transport) is a new link: the samples go
//!   and the target stays.
//! - **WebTransport's own signals**: the arrival times
//!   are the page's, so a busy main thread (a long task, a garbage collection) makes them late
//!   with no queue on the link, and a WebSocket can't tell. Over WebTransport the edge reads
//!   quinn's path as well ([`QuicPath`]: its smoothed RTT, and its congestion events, each a cut
//!   of its congestion window), whose acks the browser's network stack sends whatever the page's
//!   thread does. An overuse there counts only when the path shows it too: quinn's smoothed RTT
//!   over the least of its last [`BASE_WINDOW`] by [`PATH_SHARE`] of the smoothed queue delay (a
//!   bloated buffer delays the acks as it delays the access units), or a congestion event within
//!   [`PATH_EVENT`] (a short buffer drops, and the queue waits in quinn's); or when the smoothed
//!   queue delay has been over [`OVERUSE`] for [`PAGE_STALL`]: a page that reads slower than the
//!   stream comes queues it in its own receive buffer, which QUIC acks as it comes, and that
//!   queue grows for as long as it lasts, where a stalled thread's seeming queue drains within a
//!   few hundred ms of the stall's end. (The arrivals' spread can't tell the two apart: the first
//!   access units after a stall were sent as it began and stamped as it ended.) One that shows
//!   none of it is the page's clock: no cut, and the stats count it (`page_late`). The window
//!   holds what is in flight all the same, from the first overuse: a stalled page's late arrivals
//!   come all at once and empty it at once, and a slow reader's queue at open stays as short as
//!   over WSS (without it, the second before its queue counted was ~9 s of queue
//!   at 300 kbit/s).
//!
//! The window, and before it the hub's hold (the native rung makes nothing while its
//! slot's queue is over 64 KiB), drop the encoder's input: the first step under constraint. Fewer
//! pictures a second, then a smaller picture, come after it, in `salsa encode`, which alone knows
//! what the target buys the picture (its CBR's QP: `salsa-encode`'s `constraint.rs`); the edge
//! hears of a smaller picture as of any new stream, by its `Config` and IDR.
//!
//! **A watcher's link**: the watch rung is shared, so
//! a watcher's link sets which of its layers that watcher takes, never the rung's bitrate, which
//! stays the frame budget's (one slow watcher would otherwise lower every other watcher's
//! picture). Each watcher's arrivals feed a [`RateControl`] of its own, as the native rung's
//! viewer's do, and its target is what the link has shown it carries. [`WatchLink`] weighs it
//! against the rung's rates, measured over its access units of the last [`LAYER_WINDOW`]
//! ([`LayerRates`]): of the base layer, with the middle one, and of all three.
//! - **Fewer:** an overuse (a cut of the target) takes the top layer it takes away, and more if
//!   the cut target covers fewer still (never the base), if the link spread the access units'
//!   arrivals out by [`SPREAD`] or more than their sending ([`RateControl::spread`], as the next
//!   access unit goes): a page that stalls a moment, or a path's delay that comes and goes, makes
//!   arrivals late without spreading them, and costs no layer. After that an overuse counts only
//!   once the queue the layers before built has drained (the smoothed queue delay under
//!   [`OVERUSE`]), or [`PROBE`] after: the access units in flight behind it measure that queue,
//!   not the layers left.
//! - **More:** one more layer, once the target covers it and [`MORE_WAIT`] has passed since it
//!   last took fewer. A layer added and overused within [`PROBE`] goes again, alone, and doubles
//!   the wait, to at most [`MORE_WAIT_MAX`]; one that holds that long brings it back to
//!   [`MORE_WAIT`]. A try's overuse counts whether or not quinn's path shows it (a page that
//!   reads slower than the layer it added queues where the path doesn't see), so a link just
//!   under the next layer is tried less and less often, each try a short queue, over either
//!   transport.
//!
//! The edge's queue still drops what the link hasn't (64 KiB and on, `hub_video.rs`), for a
//! watcher whose page sends no `VideoReceived` and a link that falls faster than this follows.

use std::collections::VecDeque;
use std::time::Duration;

use tokio::time::Instant;

/// The least target.
pub(crate) const MIN_BPS: u32 = 150_000;
/// The most: the top of the bitrate rule.
pub(crate) const MAX_BPS: u32 = 16_000_000;
/// The base delay is the least of this window.
pub(crate) const BASE_WINDOW: Duration = Duration::from_secs(10);
/// The incoming rate's window, on the page's clock.
pub(crate) const RATE_WINDOW: Duration = Duration::from_millis(500);
/// The weight of a new queue delay in the smoothed one.
pub(crate) const SMOOTHING: f64 = 0.25;
/// A smoothed queue delay over this, and growing, is overuse.
pub(crate) const OVERUSE: Duration = Duration::from_millis(40);
/// Under this the target may grow.
pub(crate) const NORMAL: Duration = Duration::from_millis(15);
/// Overuse brings the target to this share of the incoming rate.
pub(crate) const DECREASE: f64 = 0.85;
/// At most one decrease this often (or twice the least round trip, if longer).
pub(crate) const DECREASE_GAP: Duration = Duration::from_millis(300);
/// The target grows by this factor a second while the queue is empty.
pub(crate) const GROWTH: f64 = 1.25;
/// It grows to no more than this share of the incoming rate.
pub(crate) const HEADROOM: f64 = 1.5;
/// The encoder hears of a target this much (as a share) from what it was last told.
pub(crate) const REPORT_STEP: f64 = 0.05;
/// The window applies this long after the last overuse (or a link's start, on a page that
/// answers).
pub(crate) const QUEUED_HOLD: Duration = Duration::from_secs(2);
/// The window before a link that answers has shown its rate: the bytes in flight from its first
/// access unit until its incoming rate is measured.
pub(crate) const START_WINDOW: u64 = 16 * 1024;
/// The window is the incoming rate × (the least round trip + this): S3's target of a queue of
/// two frame intervals at 30 a second.
pub(crate) const SLACK: Duration = Duration::from_millis(66);
/// The native rung's frames a second, at which `salsa encode` spends its target.
pub(crate) const FULL_FPS: u32 = salsa_ipc::encode::Level::Full.fps();
/// The most the pace scales the growth's ceiling: 30 over the 15 a second `salsa encode` sends
/// of text with no input.
pub(crate) const MAX_PACE: f64 = FULL_FPS as f64 / salsa_ipc::encode::Level::HalfRate.fps() as f64;
/// The incoming rate is measured once its arrivals span this much.
pub(crate) const RATE_SPAN: Duration = Duration::from_millis(100);
/// The stats' queue delays are of the arrivals of this window.
pub(crate) const STATS_WINDOW: Duration = Duration::from_secs(5);
/// The watch rung's layer rates are of its access units of this window.
pub(crate) const LAYER_WINDOW: Duration = Duration::from_secs(1);
/// A watcher takes one more layer at least this long after it last took fewer.
pub(crate) const MORE_WAIT: Duration = Duration::from_secs(2);
/// The longest that wait doubles to.
pub(crate) const MORE_WAIT_MAX: Duration = Duration::from_secs(16);
/// A layer taken back within this of being added was one the link couldn't carry.
pub(crate) const PROBE: Duration = Duration::from_secs(2);
/// An overuse takes a watcher's layers away only when its link spread the access units out this
/// much ([`RateControl::spread`]): a page that stalled, or a delay on the path that came and
/// went, delays arrivals without spreading them, and its link carries every layer. A queue that
/// grew by [`OVERUSE`] within the rate's [`RATE_WINDOW`] spreads them by 8%.
pub(crate) const SPREAD: f64 = 1.05;
/// The watch rung's layers: the base, the middle (L1T3's layer 1) and the top (droppable) one.
pub(crate) const LAYERS: usize = 3;
/// What the link delivered while it was the limit is remembered this long
/// ([`RateControl::delivered`]).
pub(crate) const DELIVERED_FOR: Duration = Duration::from_secs(300);
/// The access units kept for their arrival: more are dropped, oldest first.
const MAX_SENT: usize = 512;
/// Over WebTransport an overuse counts when quinn's smoothed RTT is over its least by this share
/// of the smoothed queue delay: it lags the delays (it is smoothed, and read every 250 ms).
pub(crate) const PATH_SHARE: f64 = 0.25;
/// Or when quinn had a congestion event within this.
pub(crate) const PATH_EVENT: Duration = Duration::from_secs(1);
/// Or when the smoothed queue delay has been over [`OVERUSE`] this long: longer than a page's
/// thread stalls without its page being too slow for the stream.
pub(crate) const PAGE_STALL: Duration = Duration::from_secs(1);

/// A WebTransport connection's QUIC path, as the edge last read it from quinn
/// ([`crate::quic::QuicPath`]): its smoothed RTT, and the congestion events it has had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct QuicPath {
    pub(crate) srtt: Duration,
    pub(crate) congestion_events: u64,
}

/// An access unit the slot was sent: its number, its layer, its bytes, and when the hub queued
/// it.
#[derive(Debug, Clone, Copy)]
struct Sent {
    frame: u64,
    layer: usize,
    bytes: u64,
    at: Instant,
}

/// The rate control of one rung's one viewer.
#[derive(Debug)]
pub(crate) struct RateControl {
    /// The target, in bits a second.
    target: u32,
    /// What the encoder was last told, if anything.
    told: Option<u32>,
    /// The slot's attachment the samples are of.
    generation: u64,
    /// Its page said it answers each access unit with a `VideoReceived` (`Hello.video_received`).
    answers: bool,
    /// When the edge's clock starts, for the delays' sums.
    origin: Instant,
    sent: VecDeque<Sent>,
    /// The bytes of `sent`: in flight.
    in_flight: u64,
    /// (edge time, the edge's round trip) of the last [`BASE_WINDOW`].
    trips: VecDeque<(Instant, Duration)>,
    /// When the delays last showed overuse.
    last_overuse: Option<Instant>,
    /// The window applies for [`QUEUED_HOLD`] after this: the last overuse, or on a link that
    /// answers, its first access unit and each arrival until its rate is measured.
    hold_from: Option<Instant>,
    /// (edge time, (layer, delay in µs)) of the last [`BASE_WINDOW`].
    delays: VecDeque<(Instant, (usize, i64))>,
    /// (page µs, bytes, when the edge sent it) of the last [`RATE_WINDOW`].
    arrivals: VecDeque<(u64, u64, Instant)>,
    /// The page's clock at the newest arrival: arrivals that go back are ignored.
    last_at: Option<u64>,
    /// The smoothed queue delay, in µs.
    queue_us: Option<f64>,
    last_decrease: Option<Instant>,
    /// When the target last grew, or was judged.
    last_update: Option<Instant>,
    /// What the stats count: decreases, and the newest queue delay and incoming rate.
    pub(crate) decreases: u64,
    incoming: Option<u32>,
    /// The encoder's pace over the rate's window: [`FULL_FPS`] over the access units a second
    /// the edge sent, from 1 to [`MAX_PACE`].
    pace: f64,
    /// The queue delays (ms) of the arrivals of the last [`STATS_WINDOW`]: the stats'
    /// percentiles.
    queue_ms: VecDeque<(Instant, u32)>,
    /// Over WebTransport, quinn's smoothed RTTs of the last [`BASE_WINDOW`].
    path_rtts: VecDeque<(Instant, Duration)>,
    /// Its congestion events at the last reading, and when they last rose.
    congestion_events: Option<u64>,
    congested_at: Option<Instant>,
    /// The overuses the path didn't show: the page's clock was late.
    page_late: u64,
    /// When the smoothed queue delay went over [`OVERUSE`], while it is.
    over_since: Option<Instant>,
    /// (edge time, the most the incoming rate was in that second) while the smoothed queue delay
    /// was over [`OVERUSE`], of the last [`DELIVERED_FOR`]: what the link carried when it was
    /// the limit.
    delivered: VecDeque<(Instant, u32)>,
    /// (edge time, bits a second) of what a queued access unit last showed the link carries
    /// ([`RateControl::shows`]), for [`RATE_WINDOW`].
    shown: Option<(Instant, u32)>,
    /// (edge time, bytes) of everything the viewer was sent on the link, access units and the
    /// rest ([`RateControl::also`]), the newest [`MAX_SENT`] of the last [`BASE_WINDOW`].
    sends: VecDeque<(Instant, u64)>,
}

impl RateControl {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            target: MAX_BPS,
            told: None,
            generation: 0,
            answers: false,
            origin: now,
            sent: VecDeque::new(),
            in_flight: 0,
            trips: VecDeque::new(),
            last_overuse: None,
            hold_from: None,
            delays: VecDeque::new(),
            arrivals: VecDeque::new(),
            last_at: None,
            queue_us: None,
            last_decrease: None,
            last_update: None,
            decreases: 0,
            incoming: None,
            pace: 1.0,
            queue_ms: VecDeque::new(),
            path_rtts: VecDeque::new(),
            congestion_events: None,
            congested_at: None,
            page_late: 0,
            over_since: None,
            delivered: VecDeque::new(),
            shown: None,
            sends: VecDeque::new(),
        }
    }

    /// The viewer was sent `bytes` at `now`: an access unit's ([`RateControl::sent`]), or
    /// bytes that are none (a part of the picture as it is), which cross the same link and
    /// which no `VideoReceived` answers.
    pub(crate) fn also(&mut self, bytes: u64, now: Instant) {
        trim(&mut self.sends, now, BASE_WINDOW);
        if self.sends.len() == MAX_SENT {
            self.sends.pop_front();
        }
        self.sends.push_back((now, bytes));
    }

    /// What an access unit sent at `at`, which waited `queue` µs in the link's queue, shows the
    /// link carries: the most, over each stretch before it of [`RATE_WINDOW`] at most, of the
    /// bytes the viewer was sent in the stretch (the access unit's own with them) over the
    /// stretch and the wait.
    fn shows(&self, at: Instant, queue: u64) -> Option<u32> {
        let mut bytes = 0u64;
        let mut most = None;
        for &(t, b) in self.sends.iter().rev().skip_while(|&&(t, _)| t > at) {
            let stretch = at.duration_since(t);
            if stretch > RATE_WINDOW {
                break;
            }
            bytes += b;
            let us = stretch.as_micros() as u64 + queue;
            most = most.max(Some(bytes.saturating_mul(8_000_000) / us.max(1)));
        }
        most.map(|rate| rate.min(u64::from(MAX_BPS)) as u32)
    }

    /// The target, if the encoder should hear it: it moved [`REPORT_STEP`] or more from what it
    /// was last told (anything but [`MAX_BPS`] when it was told nothing). It is then told.
    pub(crate) fn report(&mut self) -> Option<u32> {
        let due = match self.told {
            None => self.target < MAX_BPS,
            Some(told) => {
                (f64::from(self.target) - f64::from(told)).abs() >= REPORT_STEP * f64::from(told)
            }
        };
        if due {
            self.told = Some(self.target);
        }
        due.then_some(self.target)
    }

    /// The target, bits a second: what autodetect's bound is made of without a visible
    /// passthrough primary.
    pub(crate) fn target(&self) -> u32 {
        self.target
    }

    /// The encoder forgot its rate (its rung started again): the next [`Self::report`] tells it
    /// again.
    pub(crate) fn forgotten(&mut self) {
        self.told = None;
    }

    /// The access unit `frame` of `layer` and `bytes` was queued for the slot's attachment
    /// `generation`, whose page `answers` each with a `VideoReceived`, at `now`. Another attachment
    /// than the samples' is a new link: they go, and the window holds one that answers from its
    /// first access unit.
    pub(crate) fn sent(
        &mut self,
        (generation, answers): (u64, bool),
        frame: u64,
        layer: usize,
        bytes: u64,
        now: Instant,
    ) {
        if generation != self.generation {
            self.new_link(generation, answers, now);
        }
        if self.sent.len() == MAX_SENT {
            let old = self.sent.pop_front().expect("full");
            self.in_flight -= old.bytes;
        }
        self.in_flight += bytes;
        self.also(bytes, now);
        self.sent.push_back(Sent {
            frame,
            layer,
            bytes,
            at: now,
        });
    }

    fn new_link(&mut self, generation: u64, answers: bool, now: Instant) {
        *self = Self {
            target: self.target,
            told: self.told,
            generation,
            answers,
            hold_from: answers.then_some(now),
            origin: self.origin,
            decreases: self.decreases,
            page_late: self.page_late,
            ..Self::new(self.origin)
        };
    }

    /// The page's `VideoReceived{frame, at_us}` of attachment `generation`, which reached the hub
    /// at `now`; `at_us` none when its arrival time doesn't count (a hidden page's): the access
    /// unit is no longer in flight, and that is all. One of another attachment, or of a frame not
    /// sent it (or already received), is ignored, and so is an `at_us` that goes back. `path` is
    /// the attachment's QUIC path, over WebTransport.
    pub(crate) fn received(
        &mut self,
        generation: u64,
        frame: u64,
        at_us: Option<u64>,
        path: Option<QuicPath>,
        now: Instant,
    ) {
        if generation != self.generation {
            return;
        }
        if let Some(path) = path {
            self.path_read(path, now);
        }
        if !self.sent.iter().any(|s| s.frame == frame) {
            return;
        }
        // It arrived, and so did every access unit before it: the transports keep their order.
        let sent = loop {
            let s = self.sent.pop_front().expect("found above");
            self.in_flight -= s.bytes;
            if s.frame == frame {
                break s;
            }
        };
        self.trim_trips(now);
        self.trips.push_back((now, now.duration_since(sent.at)));
        let Some(at_us) = at_us.filter(|&t| self.last_at.is_none_or(|last| t >= last)) else {
            return;
        };
        self.last_at = Some(at_us);

        // The delay, plus the clocks' offset, which the base delay takes away.
        let sent_us = sent.at.duration_since(self.origin).as_micros() as i64;
        let delay = at_us as i64 - sent_us;
        trim(&mut self.delays, now, BASE_WINDOW);
        self.delays.push_back((now, (sent.layer, delay)));
        let base = self
            .delays
            .iter()
            .filter(|&&(_, (layer, _))| layer == sent.layer)
            .map(|&(_, (_, d))| d)
            .min()
            .expect("pushed");
        let queue = delay - base;
        let before = self.queue_us;
        if queue >= OVERUSE.as_micros() as i64
            && let Some(rate) = self.shows(sent.at, queue as u64)
        {
            self.shown = Some((now, rate));
        } else if self.shown.is_some_and(|(at, _)| now >= at + RATE_WINDOW) {
            self.shown = None;
        }
        let smoothed = before.map_or(queue as f64, |q| q + SMOOTHING * (queue as f64 - q));
        self.queue_us = Some(smoothed);
        trim(&mut self.queue_ms, now, STATS_WINDOW);
        self.queue_ms.push_back((now, (queue / 1000) as u32));

        // Until a link that answers has shown its rate, each arrival holds the window on.
        if self.answers && self.incoming.is_none() {
            self.hold_from = Some(now);
        }

        // The incoming rate, over the window of the page's clock.
        // The bytes that arrived after the window's first arrival, over the time from it.
        self.arrivals.push_back((at_us, sent.bytes, sent.at));
        let window = RATE_WINDOW.as_micros() as u64;
        while self
            .arrivals
            .front()
            .is_some_and(|&(t, ..)| at_us.saturating_sub(t) > window)
        {
            self.arrivals.pop_front();
        }
        let &(first, _, first_sent) = self.arrivals.front().expect("pushed");
        let span = at_us - first;
        if span >= RATE_SPAN.as_micros() as u64 {
            let bytes: u64 = self.arrivals.iter().skip(1).map(|&(_, b, _)| b).sum();
            self.incoming = Some((bytes * 8 * 1_000_000 / span).min(u64::from(u32::MAX)) as u32);
            // The pace: on the edge's clock, as it sent them (the link's queue bunches
            // arrivals).
            let sent_span = sent.at.duration_since(first_sent).as_secs_f64();
            let units = (self.arrivals.len() - 1) as f64;
            self.pace = if sent_span > 0.0 {
                (f64::from(FULL_FPS) * sent_span / units).clamp(1.0, MAX_PACE)
            } else {
                1.0
            };
        }

        // Judge.
        let over = Duration::from_micros(smoothed as u64) > OVERUSE;
        self.over_since = over.then(|| self.over_since.unwrap_or(now));
        // What arrives while the link queues is what the link carries.
        trim(&mut self.delivered, now, DELIVERED_FOR);
        if over && let Some(rate) = self.carried() {
            match self.delivered.back_mut() {
                Some((at, most)) if now < *at + Duration::from_secs(1) => *most = rate.max(*most),
                _ => self.delivered.push_back((now, rate)),
            }
        }
        let overuse = over && before.is_some_and(|b| smoothed > b);
        if overuse {
            // The window holds what is in flight whether or not the path shows the queue: a
            // stalled page's late arrivals come all at once, and empty it as they come.
            self.last_overuse = Some(now);
            self.hold_from = Some(now);
        }
        if overuse && self.path_shows(smoothed, now) {
            // The base delay holds the clocks' offset: the round trip is the edge's own.
            let trip = self.min_trip().expect("pushed above");
            let gap = DECREASE_GAP.max(2 * trip.min(Duration::from_secs(1)));
            if self.last_decrease.is_none_or(|t| now >= t + gap) {
                let from = self.carried().unwrap_or(self.target);
                let cut = (DECREASE * f64::from(from)) as u32;
                self.target = cut.min(self.target).clamp(MIN_BPS, MAX_BPS);
                self.last_decrease = Some(now);
                self.decreases += 1;
            }
        } else if Duration::from_micros(smoothed as u64) < NORMAL
            && let Some(last) = self.last_update
        {
            let dt = now.duration_since(last).as_secs_f64().min(1.0);
            let grown = f64::from(self.target) * GROWTH.powf(dt);
            let ceiling = self
                .incoming
                .map_or(f64::from(MAX_BPS), |r| HEADROOM * self.pace * f64::from(r))
                .max(f64::from(self.target));
            self.target = (grown.min(ceiling) as u32).clamp(MIN_BPS, MAX_BPS);
        }
        self.last_update = Some(now);
    }

    /// What the link is seen to carry while it queues: the incoming rate, or what a queued
    /// access unit just showed, whichever is more.
    fn carried(&self) -> Option<u32> {
        self.incoming.max(self.shown.map(|(_, rate)| rate))
    }

    /// The link's measured rate: the median of what arrived a second while its queue was
    /// over [`OVERUSE`] (the link was the limit then, so that is what it carries), over the last
    /// [`DELIVERED_FOR`]. None on a link that never queued: its rate is at least the target.
    /// The median, not the most: arrivals that a stalled page stamps together read as a rate
    /// no link has.
    pub(crate) fn delivered(&self) -> Option<u32> {
        let mut rates: Vec<u32> = self.delivered.iter().map(|&(_, rate)| rate).collect();
        rates.sort_unstable();
        rates.get(rates.len() / 2).copied()
    }

    /// Trims the round trips to [`BASE_WINDOW`], keeping the least while the smoothed queue
    /// delay is over [`OVERUSE`]: no round trip measures the path's own until the queue drains,
    /// and a window sized from the queue's would let it stay (a queue of the
    /// open's first second, ~9 s at 300 kbit/s, held the encoder for 10 s, then drained only at
    /// the link less the target).
    fn trim_trips(&mut self, now: Instant) {
        let least = self
            .over_since
            .and(self.trips.iter().copied().min_by_key(|&(_, d)| d));
        trim(&mut self.trips, now, BASE_WINDOW);
        if let Some(least) = least
            && self.trips.iter().all(|&(_, d)| d > least.1)
        {
            self.trips.push_front(least);
        }
    }

    /// quinn's path, read at `now`.
    fn path_read(&mut self, path: QuicPath, now: Instant) {
        trim(&mut self.path_rtts, now, BASE_WINDOW);
        self.path_rtts.push_back((now, path.srtt));
        if self
            .congestion_events
            .is_some_and(|c| path.congestion_events > c)
        {
            self.congested_at = Some(now);
        }
        self.congestion_events = Some(path.congestion_events);
    }

    /// Whether a smoothed queue delay of `queue_us` at `now` is a queue, not the page's clock:
    /// quinn's RTT grew by [`PATH_SHARE`] of it, or it had a congestion event within
    /// [`PATH_EVENT`], or the delay has been over [`OVERUSE`] for [`PAGE_STALL`] (a page that
    /// reads slower than the stream comes). Always, without a path (over WSS). One that isn't is
    /// counted.
    fn path_shows(&mut self, queue_us: f64, now: Instant) -> bool {
        let Some(&(_, srtt)) = self.path_rtts.back() else {
            return true;
        };
        let least = self.path_rtts.iter().map(|&(_, d)| d).min().expect("one");
        let grown = srtt.saturating_sub(least).as_micros() as f64;
        let shows = grown >= PATH_SHARE * queue_us
            || self.congested_at.is_some_and(|t| now < t + PATH_EVENT)
            || self.over_since.is_some_and(|t| now >= t + PAGE_STALL);
        if !shows {
            self.page_late += 1;
        }
        shows
    }

    /// How much more time the rate's window's access units took to arrive than to be sent: the
    /// span of their arrivals, on the page's clock, over the span of their sending, on the
    /// edge's. Over 1 the link spread them out (it carries less than was sent); about 1 they
    /// came as sent, however late. None before two have arrived apart.
    pub(crate) fn spread(&self) -> Option<f64> {
        let (&(first_at, _, first_sent), &(last_at, _, last_sent)) =
            (self.arrivals.front()?, self.arrivals.back()?);
        let sent = last_sent.duration_since(first_sent).as_micros() as f64;
        (sent > 0.0).then(|| (last_at - first_at) as f64 / sent)
    }

    /// The least round trip of the last [`BASE_WINDOW`] (or before, while queued), if any.
    pub(crate) fn min_trip(&self) -> Option<Duration> {
        self.trips.iter().map(|&(_, d)| d).min()
    }

    /// Whether the hub should hold the encoder for attachment `generation`: within
    /// [`QUEUED_HOLD`] of an overuse (or of a link's start, on a page that answers), more bytes in
    /// flight than the incoming rate × (the least round trip + [`SLACK`]), or [`START_WINDOW`]
    /// before the rate is measured. Never for another attachment than the samples': a new one
    /// starts unheld, and its first access unit starts its samples.
    pub(crate) fn congested(&self, generation: u64, now: Instant) -> bool {
        let Some(from) = self.hold_from else {
            return false;
        };
        if generation != self.generation || now >= from + QUEUED_HOLD {
            return false;
        }
        let window = match (self.incoming, self.min_trip()) {
            (Some(rate), Some(trip)) => f64::from(rate) / 8.0 * (trip + SLACK).as_secs_f64(),
            _ => START_WINDOW as f64,
        };
        self.in_flight as f64 > window
    }

    /// Whether the link showed a queue within [`QUEUED_HOLD`] of `now`: a hold of the window is
    /// then of a full link, not of a link's start.
    pub(crate) fn queued(&self, now: Instant) -> bool {
        self.last_overuse.is_some_and(|t| now < t + QUEUED_HOLD)
    }

    /// When the window's hold ends by time, if an overuse or a link's start began one: the hub
    /// looks again then, since nothing need arrive to say so (a picture frozen
    /// for good).
    pub(crate) fn hold_until(&self) -> Option<Instant> {
        self.hold_from.map(|t| t + QUEUED_HOLD)
    }

    /// The dev stats' `video.rate`: the target, what the encoder was told, the incoming rate,
    /// the decreases, the bytes in flight, the least round trip, and the queue delay's
    /// percentiles (ms) over the arrivals of the last [`STATS_WINDOW`]; and whether the link's
    /// page said it answers.
    pub(crate) fn json(&self) -> serde_json::Value {
        let mut q: Vec<u32> = self.queue_ms.iter().map(|&(_, ms)| ms).collect();
        q.sort_unstable();
        let pct = |p: usize| (!q.is_empty()).then(|| q[(q.len() - 1) * p / 100]);
        serde_json::json!({
            "target_bps": self.target,
            "told_bps": self.told,
            "incoming_bps": self.incoming,
            "delivered_bps": self.delivered(),
            "pace": self.pace,
            "decreases": self.decreases,
            "in_flight": self.in_flight,
            "min_trip_ms": self.min_trip().map(|d| d.as_millis() as u64),
            "queue_ms": {"n": q.len(), "p50": pct(50), "p95": pct(95)},
            "path": self.path_rtts.back().map(|&(_, srtt)| serde_json::json!({
                "srtt_ms": srtt.as_millis() as u64,
                "least_ms": self.path_rtts.iter().map(|&(_, d)| d).min().map(|d| d.as_millis() as u64),
            })),
            "page_late": self.page_late,
            "answers": self.answers,
        })
    }

    /// The queue delays kept, for tests: forgets them.
    #[cfg(test)]
    pub(crate) fn take_queue_ms(&mut self) -> Vec<u32> {
        self.queue_ms.drain(..).map(|(_, ms)| ms).collect()
    }
}

/// The watch rung's bytes by layer (0 the base, 1 the middle, 2 the top), over [`LAYER_WINDOW`].
#[derive(Debug, Default)]
pub(crate) struct LayerRates {
    /// (when it came, (layer, bytes)) of the window's access units.
    units: VecDeque<(Instant, (usize, u64))>,
}

impl LayerRates {
    /// The rung made an access unit of `layer` and `bytes` at `now`.
    pub(crate) fn push(&mut self, now: Instant, layer: usize, bytes: u64) {
        trim(&mut self.units, now, LAYER_WINDOW);
        self.units.push_back((now, (layer, bytes)));
    }

    /// Bits a second over the window at `now` of the base layer, then with the middle one, then
    /// of every layer.
    pub(crate) fn bps(&self, now: Instant) -> [u32; LAYERS] {
        let mut bytes = [0u64; LAYERS];
        for &(_, (layer, b)) in self
            .units
            .iter()
            .filter(|&&(t, _)| now.duration_since(t) <= LAYER_WINDOW)
        {
            for total in &mut bytes[layer..] {
                *total += b;
            }
        }
        bytes.map(|b| (b * 8 / LAYER_WINDOW.as_secs()).min(u64::from(u32::MAX)) as u32)
    }
}

/// A watcher's link on the watch rung: what it has shown it carries, and the layers it takes.
#[derive(Debug)]
pub(crate) struct WatchLink {
    rate: RateControl,
    /// The layers it takes, from the base: [`LAYERS`] is every one.
    layers: usize,
    /// Its queue delay has fallen under [`OVERUSE`] since it last took fewer: the queue the
    /// layers before built has drained.
    drained: bool,
    /// Its rate control cut the target since the queue drained (or [`PROBE`] after it last took
    /// fewer): the layers it takes are more than its link carries, if it spread the access units
    /// out by [`SPREAD`].
    overused: bool,
    /// When it last took fewer.
    fewer_at: Option<Instant>,
    /// When it last took one more, until that holds [`PROBE`].
    more_at: Option<Instant>,
    /// How long after taking fewer it waits to take more.
    more_wait: Duration,
    /// The access units it missed for it.
    pub(crate) dropped: u64,
}

impl WatchLink {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            rate: RateControl::new(now),
            layers: LAYERS,
            drained: true,
            overused: false,
            fewer_at: None,
            more_at: None,
            more_wait: MORE_WAIT,
            dropped: 0,
        }
    }

    /// The slot's attachment `generation` was sent access unit `frame` of `layer` (0 the base,
    /// 1 the middle, 2 the top) and `bytes` at `now`.
    pub(crate) fn sent(
        &mut self,
        generation: u64,
        frame: u64,
        layer: usize,
        bytes: u64,
        now: Instant,
    ) {
        // The watch rung is never held for a watcher's link: its window counts for nothing.
        self.rate
            .sent((generation, false), frame, layer, bytes, now);
    }

    /// Its `VideoReceived`, as [`RateControl::received`].
    pub(crate) fn received(
        &mut self,
        generation: u64,
        frame: u64,
        at_us: Option<u64>,
        path: Option<QuicPath>,
        now: Instant,
    ) {
        let (decreases, overuse) = (self.rate.decreases, self.rate.last_overuse);
        self.rate.received(generation, frame, at_us, path, now);
        if self
            .rate
            .queue_us
            .is_some_and(|q| q < OVERUSE.as_micros() as f64)
        {
            self.drained = true;
        }
        let draining = !self.drained && self.fewer_at.is_some_and(|t| now < t + PROBE);
        // A try's overuse counts whether or not quinn's path shows it: a page that reads slower
        // than the layer it added queues in its own receive buffer, which the path shows only
        // after PAGE_STALL. Its spread still tells that from a stalled page.
        let tried = self.more_at.is_some() && self.rate.last_overuse != overuse;
        if (self.rate.decreases > decreases || tried) && !draining {
            self.overused = true;
        }
    }

    /// The layers it takes at `now`, against the rung's `rates` ([`LayerRates::bps`]). An
    /// overuse takes one away, or as many more as the target falls short of; a probe's, the one
    /// it added. One more comes back once the target covers it and the wait has passed.
    pub(crate) fn layers(&mut self, now: Instant, rates: [u32; LAYERS]) -> usize {
        let target = self.rate.target();
        let fit = 1 + rates[1..].iter().filter(|&&r| r <= target).count();
        if self.more_at.is_some_and(|t| now >= t + PROBE) {
            self.more_at = None;
            self.more_wait = MORE_WAIT;
        }
        // Spread out as the next access unit goes, not at the cut: a stalled page's first late
        // arrival is a long span alone, until the rest come together behind it.
        let overused =
            std::mem::take(&mut self.overused) && self.rate.spread().is_some_and(|s| s >= SPREAD);
        let layers = if overused {
            let fewer = if self.more_at.take().is_some() {
                self.more_wait = (2 * self.more_wait).min(MORE_WAIT_MAX);
                self.layers - 1
            } else {
                fit.min(self.layers - 1)
            };
            self.fewer_at = Some(now);
            self.drained = false;
            fewer.max(1)
        } else if fit > self.layers
            && self.more_at.is_none()
            && self.fewer_at.is_none_or(|t| now >= t + self.more_wait)
        {
            self.more_at = Some(now);
            self.layers + 1
        } else {
            self.layers
        };
        self.layers = layers;
        layers
    }

    /// The dev stats' `video.slots[].link`: its rate control's ([`RateControl::json`], whose
    /// target is the link's rate), the layers it takes, the wait for one more, and what it
    /// missed for them.
    pub(crate) fn json(&self) -> serde_json::Value {
        let mut json = self.rate.json();
        json["layers"] = self.layers.into();
        json["more_wait_ms"] = (self.more_wait.as_millis() as u64).into();
        json["dropped"] = self.dropped.into();
        json
    }
}

/// Drops the front of `q` older than `window` at `now`.
fn trim<T>(q: &mut VecDeque<(Instant, T)>, now: Instant, window: Duration) {
    while q
        .front()
        .is_some_and(|&(t, _)| now.duration_since(t) > window)
    {
        q.pop_front();
    }
}

#[cfg(test)]
#[path = "hub_rate_tests.rs"]
mod tests;
