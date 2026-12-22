//! A passthrough primary's state in its hub: the replay buffer of its display stream,
//! its feedback (`Received`, `Presented`, the transport's `Taken`), the egress pacer that acks the
//! target's frames ahead of the presents, and its part of the dev stats. The hub decides what
//! the state means for the session ([`crate::hub`]); nothing here sends anything.
//!
//! - **The stream** is every channel-16 message since the session's first `Epoch`,
//!   numbered from 1 (`seq`). The buffer holds each message the primary hasn't confirmed with a
//!   `Received`, sent or held while the slot is detached.
//! - **The bound** is [`REPLAY_BYTES`], or the oldest message's age reaching [`REPLAY_AGE`].
//! - **The egress pacer**: its frame is the newest frame the transport has taken
//!   (`S`) while the primary is clear, else its newest `Presented` (`P`). Clear means a decode
//!   backlog (`R − P`) of at most [`MAX_BACKLOG`] frames, and no frame overdue: taken more than
//!   `min_rtt + OVERDUE_INTERVALS × interval` ago ([`FIRST_OVERDUE`] before any `min_rtt`) with no
//!   `Received` covering it, and the link holding no more than its window (below). It never falls.
//! - **The link's window** (display-and-media §3's "ack while
//!   the egress queue … is below target"): the bytes the transport took and no `Received` covers
//!   yet stay within the delivery rate × `min_rtt`. `min_rtt` counts a frame's own transfer, so
//!   the window is the path's pipe plus about a frame.
//!   - **The rate** is the most the link has delivered: the bytes the `Received`s confirm over at
//!     least [`RATE_SPAN`], the largest such sample of [`RATE_WINDOW`]. A sample can't exceed
//!     what the link carries, so the rate never holds the source below what the path has shown
//!     it carries (a sample from the transport's slow start, say).
//!   - **The window applies** only for [`QUEUED_HOLD`] after a frame queued behind the one before
//!     it: taken before its `Received`, and later than `min_rtt` by more than half a frame interval
//!     (at least [`QUEUED_MIN`]), a queue that matters against S3's target of two. A link that
//!     shows only jitter has no window, so a long, fast path still acks at `Taken`.
//! - **The link for autodetect** (`display-and-media.md` §2.3): the smoothed RTT of
//!   the taken-to-`Received` times ([`SRTT_GAIN`]), and the link's **capacity**: while frames
//!   queue (the window applies) it is the delivery rate, which a link that queues can't exceed;
//!   otherwise the most the link has delivered, which a sample above it raises. A still screen's
//!   few bytes (app-limited samples) never lower it.
//! - **A deficit after ack shaping**: the link is short
//!   while it holds the acks, not the page's decoder: a frame the transport took is overdue, one
//!   sent waits untaken as long (the edge's own queue, behind a link that takes no more: a host
//!   that keeps drawing with its acks held fills it), or the link holds more than its window,
//!   while the host has a frame the pacer hasn't let go.
//!   Shaping holds the host until each frame's `Received`, so a link far short of the host's
//!   stream is clear for a moment at each one: the deficit is the share of the last
//!   [`crate::degraded::DEFICIT`] the link was short, looked at while the primary paced
//!   ([`Primary::note_link`]). A `full` primary whose link was short for
//!   [`crate::degraded::DEFICIT_SHARE`] of it goes to V.
//! - **The decode and render time** (RDP QoE frame acks' `timeDiffEDR`): from a frame's `FrameEnd`
//!   reaching the page to its present, the time from its `Received` (less `held_ms`) to its
//!   `Presented`. The page holds a `Received` back to send it with its frame's `Presented` in one
//!   message, so the link's delay cancels; for one sent alone, only its jitter is in it.

use std::collections::VecDeque;
use std::time::Duration;

use tokio::time::Instant;

use crate::degraded::{DEFICIT, DEFICIT_SHARE};

/// The replay bound: 1 MiB of buffered messages, or the oldest's age.
pub(crate) const REPLAY_BYTES: u64 = 1_048_576;
pub(crate) const REPLAY_AGE: Duration = Duration::from_secs(30);
/// A `lean` session's buffer that reaches this ends the session (`replay_overflow`): a safety
/// valve that the target's slowdown and Suppress Output keep far off. A `full` primary's lapses.
pub(crate) const REPLAY_CAP: u64 = 16_777_216;
/// The most frames between the primary's newest `Received` and `Presented` while it is clear.
pub(crate) const MAX_BACKLOG: u64 = 2;
/// A frame is overdue `min_rtt` plus this many frame intervals after the transport took it.
pub(crate) const OVERDUE_INTERVALS: u32 = 2;
/// The overdue limit before any `min_rtt`.
pub(crate) const FIRST_OVERDUE: Duration = Duration::from_millis(250);
/// `min_rtt`'s window.
pub(crate) const MIN_RTT_WINDOW: Duration = Duration::from_secs(10);
/// `interval`: the median of this many gaps between `FrameEnd`s, clamped, and its value before
/// two frames.
const INTERVAL_GAPS: usize = 30;
const MIN_INTERVAL: Duration = Duration::from_millis(16);
const MAX_INTERVAL: Duration = Duration::from_millis(100);
const FIRST_INTERVAL: Duration = Duration::from_millis(33);
/// The link's delivery rate is the largest sample of this window: long enough to span many
/// round trips, short enough that a sample from the session's start doesn't size it for long.
pub(crate) const RATE_WINDOW: Duration = Duration::from_secs(2);
/// A rate sample spans at least this much of the `Received`s, so that two arriving together, or
/// a few ms of jitter in when one comes, don't make a link look faster than it is. It spans at
/// least as long as the transport took its frames over, too: `Received`s that bunch after the
/// client stalled don't read faster than the frames were sent.
pub(crate) const RATE_SPAN: Duration = Duration::from_millis(150);
/// A frame queued when its taken-to-`Received` time passed `min_rtt` by half a frame interval,
/// and by at least this.
pub(crate) const QUEUED_MIN: Duration = Duration::from_millis(8);
/// The window applies this long after the newest frame that queued.
pub(crate) const QUEUED_HOLD: Duration = Duration::from_secs(2);
/// The weight of a new taken-to-`Received` time in the smoothed RTT (RFC 6298's 1/8).
pub(crate) const SRTT_GAIN: f64 = 0.125;
/// How many frames the stats list.
pub(crate) const FRAMES_KEPT: usize = 1000;

/// A page's visibility, as its `Visibility` says.
pub(crate) use salsa_proto::feedback::Visibility;

/// One message of the stream, held until the primary confirms it.
struct Held {
    seq: u64,
    message: Vec<u8>,
    /// The frame it ends, for a `FrameEnd`.
    frame_end: Option<u64>,
    at: Instant,
}

/// One passthrough frame, for the pacer and the stats.
struct FrameNote {
    frame: u64,
    /// Channel 16's bytes since the previous `FrameEnd`, through this one.
    bytes: u64,
    read_at: Instant,
    taken_at: Option<Instant>,
    received_at: Option<Instant>,
}

/// A feedback message that breaks its checks: the connection closes with 4000.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct BadFeedback;

/// What a continuing resume sends: the messages after `display_seq`, in order, and the newest
/// frame they end.
pub(crate) struct Replay {
    pub(crate) messages: Vec<Vec<u8>>,
    pub(crate) newest: Option<u64>,
}

/// A passthrough primary's state.
pub(crate) struct Primary {
    /// The next message's `seq`.
    next_seq: u64,
    buffer: VecDeque<Held>,
    buffer_bytes: u64,
    /// The slot lapsed (`full`, or `lean` where its host resets in-channel): no buffer, and no
    /// more channel 16.
    pub(crate) lapsed: bool,
    /// The newest `FrameEnd` sent to the primary (the check frame), its newest `Received` (`R`),
    /// `Presented` (`P`), and the transport's newest taken frame (`S`).
    pub(crate) sent: u64,
    pub(crate) received: u64,
    pub(crate) presented: u64,
    pub(crate) taken: u64,
    /// The egress pacer's frame, which never falls.
    egress: u64,
    /// The newest frame acked while buffered, detached (`lean`'s `replay` pacing).
    pub(crate) replayed: u64,
    frames: VecDeque<FrameNote>,
    /// Bytes of channel 16 since the last `FrameEnd`.
    open_bytes: u64,
    gaps: VecDeque<Duration>,
    /// Taken-to-`Received` times, and when each was measured: `min_rtt`'s window.
    rtts: VecDeque<(Instant, Duration)>,
    /// The last `Received`'s time; each `Received` of the last second with the bytes confirmed
    /// through it and when the newest frame it covers was taken; the link's delivery-rate samples (bytes a second) of the last
    /// [`RATE_WINDOW`]; and the newest `Received` that showed a frame queued.
    last_received_at: Option<Instant>,
    deliveries: VecDeque<(Instant, (u64, Option<Instant>))>,
    rates: VecDeque<(Instant, f64)>,
    queued_at: Option<Instant>,
    /// The smoothed taken-to-`Received` time, and the link's capacity (bytes a second): the
    /// link for autodetect.
    srtt: Option<Duration>,
    capacity: Option<f64>,
    /// The newest presented frame's decode and render time.
    pub(crate) render: Option<Duration>,
    /// Frames acked before their `Presented`.
    pub(crate) acked_ahead: u64,
    /// Continuing resumes.
    pub(crate) resumes: u64,
    /// When the slot detached, while it is.
    pub(crate) detached_at: Option<Instant>,
    /// What the session asked the target of its output (`lean`): suppressed.
    pub(crate) suppressed: bool,
    /// The link's looks while the primary paces the acks: since when without a break, since
    /// when the link has been short if it is, and its short spans that ended within the last
    /// [`crate::degraded::DEFICIT`].
    looked_since: Option<Instant>,
    short_since: Option<Instant>,
    short_spans: VecDeque<(Instant, Instant)>,
}

impl Primary {
    pub(crate) fn new() -> Self {
        Self {
            next_seq: 1,
            buffer: VecDeque::new(),
            buffer_bytes: 0,
            lapsed: false,
            sent: 0,
            received: 0,
            presented: 0,
            taken: 0,
            egress: 0,
            replayed: 0,
            frames: VecDeque::new(),
            open_bytes: 0,
            gaps: VecDeque::new(),
            rtts: VecDeque::new(),
            last_received_at: None,
            deliveries: VecDeque::new(),
            rates: VecDeque::new(),
            queued_at: None,
            srtt: None,
            capacity: None,
            render: None,
            acked_ahead: 0,
            resumes: 0,
            detached_at: None,
            suppressed: false,
            looked_since: None,
            short_since: None,
            short_spans: VecDeque::new(),
        }
    }

    /// The stream's next message, read from the adapter at `now`: numbered, and held unless the
    /// slot lapsed. A `FrameEnd`'s frame is noted for the pacer and the stats.
    pub(crate) fn push(&mut self, message: &[u8], frame_end: Option<u64>, now: Instant) {
        let seq = self.next_seq;
        self.next_seq += 1;
        if self.lapsed {
            return;
        }
        let len = message.len() as u64;
        self.open_bytes += len;
        self.buffer_bytes += len;
        self.buffer.push_back(Held {
            seq,
            message: message.to_vec(),
            frame_end,
            at: now,
        });
        if let Some(frame) = frame_end {
            if let Some(last) = self.frames.back() {
                if self.gaps.len() == INTERVAL_GAPS {
                    self.gaps.pop_front();
                }
                self.gaps.push_back(now.duration_since(last.read_at));
            }
            if self.frames.len() == FRAMES_KEPT {
                self.frames.pop_front();
            }
            self.frames.push_back(FrameNote {
                frame,
                bytes: std::mem::take(&mut self.open_bytes),
                read_at: now,
                taken_at: None,
                received_at: None,
            });
        }
    }

    /// The buffer's first `seq`: the next message's when it is empty.
    fn first_seq(&self) -> u64 {
        self.buffer.front().map_or(self.next_seq, |h| h.seq)
    }

    pub(crate) fn buffer_bytes(&self) -> u64 {
        self.buffer_bytes
    }

    /// The buffer is within the bound at `now`.
    pub(crate) fn within_bound(&self, now: Instant) -> bool {
        self.buffer_bytes <= REPLAY_BYTES
            && self
                .buffer
                .front()
                .is_none_or(|h| now.duration_since(h.at) < REPLAY_AGE)
    }

    /// When the oldest message's age reaches the bound, if the buffer holds one.
    pub(crate) fn ages_out_at(&self) -> Option<Instant> {
        self.buffer.front().map(|h| h.at + REPLAY_AGE)
    }

    /// The slot lapses (`full`, or a detached `lean` one): its buffer is dropped, and it gets no
    /// more channel 16.
    pub(crate) fn lapse(&mut self) {
        self.lapsed = true;
        self.buffer.clear();
        self.buffer_bytes = 0;
    }

    /// The `seq` of the newest buffered `FrameEnd` of `frame` or before.
    fn end_seq(&self, frame: u64) -> Option<u64> {
        self.buffer
            .iter()
            .rev()
            .find(|h| h.frame_end.is_some_and(|f| f <= frame))
            .map(|h| h.seq)
    }

    /// Drops the buffered messages through the `FrameEnd` of `frame`.
    fn confirm(&mut self, frame: u64) {
        let Some(end) = self.end_seq(frame) else {
            return;
        };
        while self.buffer.front().is_some_and(|h| h.seq <= end) {
            let h = self.buffer.pop_front().expect("checked");
            self.buffer_bytes -= h.message.len() as u64;
        }
    }

    /// A frame that ended while the slot waited for an `Epoch`: it
    /// never reaches the page, so the pacers may ack it, attached or not.
    pub(crate) fn passed(&mut self, frame: u64) {
        self.egress = self.egress.max(frame);
        self.replayed = self.replayed.max(frame);
    }

    /// A batch holding `FrameEnd`s up to `frame` went to the primary's connection.
    pub(crate) fn sent_through(&mut self, frame: u64) {
        self.sent = self.sent.max(frame);
    }

    /// `Received{frame}`: it must grow, and name a frame sent this client. The buffer drops what
    /// it confirms, and the frames it covers give `min_rtt` its samples. `now` is when it came,
    /// less what the page held it back (`held_ms`): never before the last one's, nor before the
    /// transport took the frame.
    pub(crate) fn on_received(&mut self, frame: u64, now: Instant) -> Result<(), BadFeedback> {
        if frame <= self.received || frame > self.sent {
            return Err(BadFeedback);
        }
        let taken = self
            .frames
            .iter()
            .rev()
            .take_while(|n| n.frame > self.received)
            .filter(|n| n.frame <= frame)
            .filter_map(|n| n.taken_at)
            .max();
        let now = [self.last_received_at, taken]
            .into_iter()
            .flatten()
            .fold(now, Instant::max);
        let from = self.received;
        self.received = frame;
        // A frame queued behind the one before it when it was taken before that one's `Received`
        // and took longer than `min_rtt` by half a frame interval (at least [`QUEUED_MIN`]):
        // jitter below that is no queue worth shaping.
        let queued_after = self
            .min_rtt(now)
            .map(|rtt| rtt + (self.interval() / 2).max(QUEUED_MIN));
        let previous = self.last_received_at.replace(now);
        let mut bytes = 0;
        let mut queued = false;
        let mut newest_taken = None;
        for note in self
            .frames
            .iter_mut()
            .rev()
            .take_while(|n| n.frame > from)
            .filter(|n| n.frame <= frame)
        {
            note.received_at = Some(now);
            bytes += note.bytes;
            if let Some(taken) = note.taken_at {
                newest_taken = newest_taken.max(Some(taken));
                let rtt = now.duration_since(taken);
                self.rtts.push_back((now, rtt));
                self.srtt = Some(match self.srtt {
                    Some(s) => s.mul_f64(1.0 - SRTT_GAIN) + rtt.mul_f64(SRTT_GAIN),
                    None => rtt,
                });
                queued |= previous.is_some_and(|p| taken < p)
                    && queued_after.is_some_and(|limit| rtt > limit);
            }
        }
        if queued {
            self.queued_at = Some(now);
        }
        // Every `Received` samples the rate, over at least [`RATE_SPAN`] of the deliveries, and
        // over no less than the time the transport took those bytes over.
        let delivered = self.deliveries.back().map_or(0, |(_, (d, _))| *d) + bytes;
        prune(&mut self.deliveries, now, Duration::from_secs(1));
        if let Some((at, (before, taken_before))) = self
            .deliveries
            .iter()
            .rev()
            .find(|(at, _)| now.duration_since(*at) >= RATE_SPAN)
        {
            let sent_over = match (newest_taken, taken_before) {
                (Some(newest), Some(before)) => newest.saturating_duration_since(*before),
                _ => Duration::ZERO,
            };
            let secs = now.duration_since(*at).max(sent_over).as_secs_f64();
            let sample = (delivered - before) as f64 / secs;
            self.rates.push_back((now, sample));
            prune(&mut self.rates, now, RATE_WINDOW);
            // A link that queues delivers what it can: its rate is the capacity. Otherwise a
            // sample is what the link can at least carry.
            let queuing = self
                .queued_at
                .is_some_and(|at| now.duration_since(at) <= QUEUED_HOLD);
            self.capacity = Some(match (queuing, self.capacity) {
                (true, _) => self.delivery_rate(now).unwrap_or(sample),
                (false, Some(c)) => c.max(sample),
                (false, None) => sample,
            });
        }
        self.deliveries.push_back((now, (delivered, newest_taken)));
        self.confirm(frame);
        Ok(())
    }

    /// `Presented{frame}`, which came at `now`: it must grow, and name a frame sent this client.
    /// A frame whose `Received` came first gives the decode and render time.
    pub(crate) fn on_presented(&mut self, frame: u64, now: Instant) -> Result<(), BadFeedback> {
        if frame <= self.presented || frame > self.sent {
            return Err(BadFeedback);
        }
        self.presented = frame;
        let received = self
            .frames_after(frame - 1)
            .find(|n| n.frame == frame)
            .and_then(|n| n.received_at);
        if let Some(received) = received {
            self.render = Some(now.saturating_duration_since(received));
        }
        Ok(())
    }

    /// The transport took the batch that ends `frame` (`Taken`). A frame not sent
    /// this attachment is ignored: it is a superseded connection's.
    pub(crate) fn on_taken(&mut self, frame: u64, now: Instant) {
        if frame > self.sent || frame <= self.taken {
            return;
        }
        self.taken = frame;
        for note in self
            .frames
            .iter_mut()
            .rev()
            .take_while(|n| n.taken_at.is_none())
            .filter(|n| n.frame <= frame)
        {
            note.taken_at = Some(now);
        }
    }

    /// The noted frames after `frame`, newest first: they are noted in order (frame numbers
    /// grow), so only the tail is read.
    fn frames_after(&self, frame: u64) -> impl Iterator<Item = &FrameNote> {
        self.frames
            .iter()
            .rev()
            .take_while(move |n| n.frame > frame)
    }

    /// `min_rtt`: the smallest taken-to-`Received` time of the last [`MIN_RTT_WINDOW`].
    pub(crate) fn min_rtt(&mut self, now: Instant) -> Option<Duration> {
        prune(&mut self.rtts, now, MIN_RTT_WINDOW);
        self.rtts.iter().map(|(_, rtt)| *rtt).min()
    }

    /// `interval`: the median gap between the hub's reads of consecutive `FrameEnd`s, of the last
    /// 30, clamped to 16–100 ms; 33 ms before two frames.
    pub(crate) fn interval(&self) -> Duration {
        if self.gaps.is_empty() {
            return FIRST_INTERVAL;
        }
        let mut gaps: Vec<Duration> = self.gaps.iter().copied().collect();
        gaps.sort();
        gaps[gaps.len() / 2].clamp(MIN_INTERVAL, MAX_INTERVAL)
    }

    /// The decode backlog: `R − P`, never below 0.
    pub(crate) fn backlog(&self) -> u64 {
        self.received.saturating_sub(self.presented)
    }

    /// Whether a frame the transport took is overdue at `now`: no `Received` covers it, and it
    /// was taken longer ago than `min_rtt + 2 × interval` (250 ms before any `min_rtt`).
    pub(crate) fn overdue(&mut self, now: Instant) -> bool {
        let limit = self.overdue_limit(now);
        // The oldest such frame's.
        self.frames_after(self.received)
            .filter_map(|n| n.taken_at)
            .last()
            .is_some_and(|taken| now.duration_since(taken) > limit)
    }

    /// How long after the transport took it a frame with no `Received` is overdue.
    fn overdue_limit(&self, now: Instant) -> Duration {
        let min_rtt = self
            .rtts
            .iter()
            .filter(|(at, _)| now.saturating_duration_since(*at) <= MIN_RTT_WINDOW)
            .map(|(_, rtt)| *rtt)
            .min();
        match min_rtt {
            Some(rtt) => rtt + OVERDUE_INTERVALS * self.interval(),
            None => FIRST_OVERDUE,
        }
    }

    /// The link's delivery rate, bytes a second: the largest sample of the last [`RATE_WINDOW`],
    /// and `None` without one.
    pub(crate) fn delivery_rate(&mut self, now: Instant) -> Option<f64> {
        prune(&mut self.rates, now, RATE_WINDOW);
        self.rates.iter().map(|(_, r)| *r).reduce(f64::max)
    }

    /// The smoothed taken-to-`Received` time: what an autodetect RTT answer waits.
    pub(crate) fn srtt(&self) -> Option<Duration> {
        self.srtt
    }

    /// The link's capacity, bytes a second, for autodetect: `None` before a sample.
    pub(crate) fn capacity(&self) -> Option<f64> {
        self.capacity
    }

    /// The link's window, bytes: the delivery rate × `min_rtt`; `None` without
    /// both, or when no frame queued in the last [`QUEUED_HOLD`].
    pub(crate) fn window(&mut self, now: Instant) -> Option<u64> {
        if self
            .queued_at
            .is_none_or(|at| now.duration_since(at) > QUEUED_HOLD)
        {
            return None;
        }
        let rtt = self.min_rtt(now)?;
        let rate = self.delivery_rate(now)?;
        Some((rate * rtt.as_secs_f64()) as u64)
    }

    /// The bytes the transport took that no `Received` covers yet.
    pub(crate) fn unreceived_bytes(&self) -> u64 {
        self.frames_after(self.received)
            .filter(|n| n.taken_at.is_some())
            .map(|n| n.bytes)
            .sum()
    }

    /// The primary is clear: a backlog of at most [`MAX_BACKLOG`] frames, nothing overdue, and
    /// the link within its window.
    pub(crate) fn clear(&mut self, now: Instant) -> bool {
        self.backlog() <= MAX_BACKLOG
            && !self.overdue(now)
            && self
                .window(now)
                .is_none_or(|w| self.unreceived_bytes() <= w)
    }

    /// Whether the link holds the acks at `now`: the host has a frame the pacer hasn't let go,
    /// and a frame the transport took is overdue or the link holds more than its window. A decode
    /// backlog alone isn't the link's.
    fn link_short(&mut self, now: Instant) -> bool {
        let newest = self.frames.back().map_or(0, |n| n.frame);
        newest > self.egress
            && (self.overdue(now)
                || self
                    .untaken_at()
                    .is_some_and(|at| now.saturating_duration_since(at) > self.overdue_limit(now))
                || self
                    .window(now)
                    .is_some_and(|w| self.unreceived_bytes() > w))
    }

    /// When the hub read the oldest frame it sent the primary that the transport hasn't taken:
    /// the edge's own queue, behind a link that takes no more.
    fn untaken_at(&self) -> Option<Instant> {
        self.frames_after(self.taken)
            .filter(|n| n.frame <= self.sent && n.taken_at.is_none())
            .last()
            .map(|n| n.read_at)
    }

    /// The link's look at `now`, while this primary paces the acks: a short span starts or ends.
    pub(crate) fn note_link(&mut self, now: Instant) {
        self.looked_since.get_or_insert(now);
        match (self.link_short(now), self.short_since) {
            (true, None) => self.short_since = Some(now),
            (false, Some(from)) => {
                self.short_since = None;
                self.short_spans.push_back((from, now));
            }
            _ => {}
        }
        let from = now.checked_sub(DEFICIT).unwrap_or(now);
        while self.short_spans.front().is_some_and(|&(_, to)| to <= from) {
            self.short_spans.pop_front();
        }
    }

    /// The primary doesn't pace the acks (hidden, detached, or another pacer's turn): the looks
    /// start again.
    pub(crate) fn no_deficit(&mut self) {
        self.looked_since = None;
        self.short_since = None;
        self.short_spans.clear();
    }

    /// How long the link was short over the last [`DEFICIT`] at `now`, as of the last look.
    pub(crate) fn short_for(&self, now: Instant) -> Duration {
        let from = now.checked_sub(DEFICIT).unwrap_or(now);
        let span = |a: Instant, b: Instant| b.saturating_duration_since(a.max(from));
        self.short_spans
            .iter()
            .map(|&(a, b)| span(a, b))
            .chain(self.short_since.map(|a| span(a, now)))
            .sum()
    }

    /// The deficit at `now`: looked at for [`DEFICIT`], the link short for
    /// [`DEFICIT_SHARE`] of it.
    pub(crate) fn deficit(&self, now: Instant) -> bool {
        self.looked_since
            .is_some_and(|t| now.saturating_duration_since(t) >= DEFICIT)
            && self.short_for(now) >= DEFICIT.mul_f64(DEFICIT_SHARE)
    }

    /// When the deficit next needs a look without an event: while the link is short, when it
    /// would reach [`Self::deficit`] if it stays so; otherwise when a frame the transport took
    /// or one sent and not taken, becomes overdue, if it hasn't yet.
    pub(crate) fn deficit_due(&self, now: Instant) -> Option<Instant> {
        let looked = self.looked_since?;
        if self.short_since.is_some() {
            let need = DEFICIT.mul_f64(DEFICIT_SHARE);
            let left = need.saturating_sub(self.short_for(now));
            return Some((now + left).max(looked + DEFICIT));
        }
        let limit = self.overdue_limit(now);
        let taken = self
            .frames_after(self.received)
            .filter_map(|n| n.taken_at)
            .last();
        taken
            .into_iter()
            .chain(self.untaken_at())
            .map(|at| at + limit)
            .filter(|&at| at > now)
            .min()
    }

    /// The egress pacer's frame: `S` while clear, else `P`; it never falls. A presented frame
    /// was taken, so a clear primary's is never below `P` either. With `bounded` (`lean`), it
    /// advances only while the buffer is within the bound.
    pub(crate) fn egress_frame(&mut self, now: Instant, bounded: bool) -> u64 {
        if !bounded || self.within_bound(now) {
            let frame = if self.clear(now) {
                self.taken.max(self.presented)
            } else {
                self.presented
            };
            self.egress = self.egress.max(frame);
        }
        self.egress
    }

    /// `lean`'s `replay` pacing, detached: the newest buffered `FrameEnd`, while the buffer is
    /// within the bound; it never falls.
    pub(crate) fn replay_frame(&mut self, now: Instant) -> u64 {
        if self.within_bound(now)
            && let Some(frame) = self.buffer.iter().rev().find_map(|h| h.frame_end)
        {
            self.replayed = self.replayed.max(frame);
        }
        self.replayed
    }

    /// The acks went from `from` to `to` while this primary paced them: the frames in between
    /// that it hadn't presented were acked ahead.
    pub(crate) fn acked(&mut self, from: u64, to: u64) {
        let base = from.max(self.presented);
        if to > base {
            self.acked_ahead += to - base;
        }
    }

    /// `queue_bytes` in `both` and `primary`: the display bytes of the frames acked
    /// and not yet presented.
    pub(crate) fn unpresented_bytes(&self, acked: u64) -> u64 {
        self.frames_after(self.presented)
            .filter(|n| n.frame <= acked)
            .map(|n| n.bytes)
            .sum()
    }

    /// `queue_bytes` in `replay`: the bytes of acked frames in the buffer.
    pub(crate) fn buffered_acked_bytes(&self, acked: u64) -> u64 {
        let Some(end) = self.end_seq(acked) else {
            return 0;
        };
        self.buffer
            .iter()
            .take_while(|h| h.seq <= end)
            .map(|h| h.message.len() as u64)
            .sum()
    }

    /// Whether a resume from `display_seq` can continue the stream: the slot hasn't
    /// lapsed, and the buffer holds every message after it (its first `seq` <= N + 1 <= the
    /// newest + 1).
    pub(crate) fn can_continue(&self, display_seq: u64) -> bool {
        display_seq
            .checked_add(1)
            .is_some_and(|next| !self.lapsed && self.first_seq() <= next && next <= self.next_seq)
    }

    /// A continuing resume from `display_seq`: when the slot hasn't lapsed and the
    /// buffer holds every message after it, those messages, and the primary's `R` and check frame
    /// move to the newest `FrameEnd` at or before it. `None` when it can't continue.
    pub(crate) fn continue_from(&mut self, display_seq: u64) -> Option<Replay> {
        if !self.can_continue(display_seq) {
            return None;
        }
        let held = self
            .buffer
            .iter()
            .filter(|h| h.seq <= display_seq)
            .filter_map(|h| h.frame_end)
            .max();
        if let Some(frame) = held {
            self.received = self.received.max(frame);
        }
        self.confirm(self.received);
        self.sent = self.received;
        let after: Vec<&Held> = self.buffer.iter().filter(|h| h.seq > display_seq).collect();
        let newest = after.iter().filter_map(|h| h.frame_end).max();
        self.resumes += 1;
        Some(Replay {
            messages: after.iter().map(|h| h.message.clone()).collect(),
            newest,
        })
    }

    /// The dev stats' `video.primary`, less what the hub adds; times in ms since
    /// `opened`.
    pub(crate) fn json(&mut self, now: Instant, opened: Instant) -> serde_json::Value {
        // Milliseconds since `opened`, to a tenth.
        let ms = |at: Instant| tenth_ms(at.saturating_duration_since(opened));
        let frames: Vec<serde_json::Value> = self
            .frames
            .iter()
            .map(|n| {
                serde_json::json!({
                    "frame": n.frame,
                    "bytes": n.bytes,
                    "read_ms": ms(n.read_at),
                    "taken_ms": n.taken_at.map(ms),
                    "received_ms": n.received_at.map(ms),
                })
            })
            .collect();
        let nonzero = |n: u64| (n > 0).then_some(n);
        let min_rtt = self.min_rtt(now).map(tenth_ms);
        let interval = tenth_ms(self.interval());
        let overdue = self.overdue(now);
        let window = self.window(now);
        let rate = self
            .delivery_rate(now)
            .map(|r| (r * 8.0 / 100.0).round() / 10.0);
        serde_json::json!({
            "lapsed": self.lapsed,
            "sent": nonzero(self.sent),
            "taken": nonzero(self.taken),
            "received": nonzero(self.received),
            "presented": nonzero(self.presented),
            "backlog": self.backlog(),
            "min_rtt_ms": min_rtt,
            "srtt_ms": self.srtt.map(tenth_ms),
            "render_ms": self.render.map(tenth_ms),
            "capacity_kbps": self.capacity.map(|r| (r * 8.0 / 100.0).round() / 10.0),
            "interval_ms": interval,
            "overdue": overdue,
            "window": {"bytes": window, "rate_kbps": rate, "unreceived": self.unreceived_bytes()},
            "acked_ahead": self.acked_ahead,
            "buffer": {
                "messages": self.buffer.len(),
                "bytes": self.buffer_bytes,
                "oldest_ms": self.buffer.front().map(|h| ms(h.at)),
            },
            "suppressed": self.suppressed,
            "short_ms": tenth_ms(self.short_for(now)),
            "resumes": self.resumes,
            "frames": frames,
        })
    }
}

/// Drops the samples older than `window` at `now` from the front of `samples`, oldest first.
fn prune<T>(samples: &mut VecDeque<(Instant, T)>, now: Instant, window: Duration) {
    while samples
        .front()
        .is_some_and(|(at, _)| now.duration_since(*at) > window)
    {
        samples.pop_front();
    }
}

/// `d` in milliseconds, to a tenth.
pub(crate) fn tenth_ms(d: Duration) -> f64 {
    (d.as_secs_f64() * 10_000.0).round() / 10.0
}
