//! Storm control (`docs/design/reliability-and-scale.md` §1, "Resync storms"): one token bucket
//! per node for the resyncs its desktops' viewers are owed, so that a thousand desktops resuming at
//! once (an edge restart's adoptions) don't burst a picture each.
//!
//! - **What it covers:** each `Epoch` and V key frame a hub asks for to resync its viewers: an
//!   adopted desktop's display, started again at an `Epoch` (whose rungs start at a key frame),
//!   another display restart's, and a rung's join key frame (a viewer that joined or resumed).
//!   Each is one event, taken before it is asked for ([`Bucket::take`]); the key frames' bytes
//!   are charged as they are sent ([`Bucket::charge`]), since no one knows them before.
//! - **The rates:** `[resync] events_per_s` (50) and `bytes_per_s` (50 MB), each bucket holding a
//!   second's worth. An event is taken only while the bytes' bucket isn't in debt, so a burst of
//!   large key frames holds the next resyncs back until the bytes have drained at their rate.
//! - **A resync held back** waits for the moment the bucket answers ([`Bucket::take`]'s `Err`):
//!   its viewers keep their last picture (a V slot waits for its key frame) meanwhile.
//! - **The dev stats** (`GET /api/dev/resyncs`): what was taken and held back, and the most
//!   events and bytes any second saw, which a bench compares with the rates.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use tokio::time::Instant;

/// `[resync]`'s defaults: about 50 resyncs a second, and 50 MB of them.
pub const EVENTS_PER_S: u32 = 50;
pub const BYTES_PER_S: u64 = 50_000_000;

/// The node's resyncs' bucket.
#[derive(Debug)]
pub(crate) struct Bucket {
    events_per_s: f64,
    bytes_per_s: f64,
    inner: Mutex<Inner>,
}

#[derive(Debug)]
struct Inner {
    /// The events' tokens, at most a second's.
    events: f64,
    /// The bytes' tokens, at most a second's; below zero while in debt.
    bytes: f64,
    at: Instant,
    /// The last second's events and charges, for the peaks.
    recent: VecDeque<(Instant, u64)>,
    taken: u64,
    held: u64,
    charged: u64,
    peak_events: u64,
    peak_bytes: u64,
}

/// The window the peaks are counted in.
const WINDOW: Duration = Duration::from_secs(1);

impl Bucket {
    pub(crate) fn new(events_per_s: u32, bytes_per_s: u64) -> Self {
        Self::new_at(events_per_s, bytes_per_s, Instant::now())
    }

    fn new_at(events_per_s: u32, bytes_per_s: u64, now: Instant) -> Self {
        let (events_per_s, bytes_per_s) = (f64::from(events_per_s), bytes_per_s as f64);
        Self {
            events_per_s,
            bytes_per_s,
            inner: Mutex::new(Inner {
                events: events_per_s,
                bytes: bytes_per_s,
                at: now,
                recent: VecDeque::new(),
                taken: 0,
                held: 0,
                charged: 0,
                peak_events: 0,
                peak_bytes: 0,
            }),
        }
    }

    fn inner(&self, now: Instant) -> std::sync::MutexGuard<'_, Inner> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let secs = now.saturating_duration_since(inner.at).as_secs_f64();
        inner.at = inner.at.max(now);
        inner.events = (inner.events + secs * self.events_per_s).min(self.events_per_s);
        inner.bytes = (inner.bytes + secs * self.bytes_per_s).min(self.bytes_per_s);
        while inner
            .recent
            .front()
            .is_some_and(|&(t, _)| now.saturating_duration_since(t) >= WINDOW)
        {
            inner.recent.pop_front();
        }
        inner
    }

    /// One resync at `now`, if the bucket allows it; else the moment to ask again.
    pub(crate) fn take(&self, now: Instant) -> Result<(), Instant> {
        let mut inner = self.inner(now);
        if inner.events >= 1.0 && inner.bytes >= 0.0 {
            inner.events -= 1.0;
            inner.taken += 1;
            inner.recent.push_back((now, 0));
            let events = inner.recent.iter().filter(|(_, b)| *b == 0).count() as u64;
            inner.peak_events = inner.peak_events.max(events);
            return Ok(());
        }
        inner.held += 1;
        let events_wait = (1.0 - inner.events).max(0.0) / self.events_per_s;
        let bytes_wait = (-inner.bytes).max(0.0) / self.bytes_per_s;
        // At least a millisecond: a wait rounded to nothing would ask again at once.
        let wait =
            Duration::from_secs_f64(events_wait.max(bytes_wait)).max(Duration::from_millis(1));
        Err(now + wait)
    }

    /// A resync's `bytes`, sent at `now`: the next ones wait while they are owed.
    pub(crate) fn charge(&self, bytes: u64, now: Instant) {
        if bytes == 0 {
            return;
        }
        let mut inner = self.inner(now);
        inner.bytes -= bytes as f64;
        inner.charged += bytes;
        inner.recent.push_back((now, bytes));
        let sum: u64 = inner.recent.iter().map(|(_, b)| b).sum();
        inner.peak_bytes = inner.peak_bytes.max(sum);
    }

    /// The dev stats: the rates, what was taken, held back and charged, and the most events and
    /// bytes any second saw.
    pub(crate) fn json(&self) -> serde_json::Value {
        let inner = self.inner(Instant::now());
        serde_json::json!({
            "events_per_s": self.events_per_s as u64,
            "bytes_per_s": self.bytes_per_s as u64,
            "taken": inner.taken,
            "held": inner.held,
            "charged_bytes": inner.charged,
            "peak_events_per_s": inner.peak_events,
            "peak_bytes_per_s": inner.peak_bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A storm of resyncs is let through at the events' rate after the first second's burst, and
    /// any second sees at most a second's worth of them.
    #[test]
    fn a_storm_is_let_through_at_the_events_rate() {
        let start = Instant::now();
        let bucket = Bucket::new_at(50, BYTES_PER_S, start);
        // 1,000 resyncs asked at once: each that is held back asks again when told.
        let mut due: Vec<Instant> = vec![start; 1000];
        let mut granted = Vec::new();
        while let Some(i) = (0..due.len()).min_by_key(|&i| due[i]) {
            let now = due[i];
            match bucket.take(now) {
                Ok(()) => {
                    granted.push(now);
                    due.swap_remove(i);
                }
                Err(again) => {
                    assert!(again > now, "a wait of nothing");
                    due[i] = again;
                }
            }
        }
        assert_eq!(granted.len(), 1000);
        granted.sort();
        // The first second's 50, then 50 a second: the last near 19 s after the first.
        let last = granted[999].duration_since(start).as_secs_f64();
        assert!((18.9..19.2).contains(&last), "the last went at {last} s");
        for (i, &t) in granted.iter().enumerate() {
            let in_second = granted[i..]
                .iter()
                .take_while(|&&u| u.duration_since(t) < WINDOW)
                .count();
            assert!(in_second <= 101, "{in_second} in the second from {t:?}");
        }
        let json = bucket.json();
        assert_eq!(json["taken"], 1000);
        assert!(json["peak_events_per_s"].as_u64().unwrap() <= 101, "{json}");
    }

    /// Key frames' bytes past the bytes' bucket hold the next resync back until the debt has
    /// drained at the bytes' rate.
    #[test]
    fn bytes_in_debt_hold_the_next_resync_back() {
        let start = Instant::now();
        let bucket = Bucket::new_at(EVENTS_PER_S, 1_000_000, start);
        assert!(bucket.take(start).is_ok());
        // 3 MB of key frames: 2 MB past the second's worth.
        bucket.charge(3_000_000, start);
        let again = bucket.take(start).unwrap_err();
        let wait = again.duration_since(start).as_secs_f64();
        assert!((1.99..2.01).contains(&wait), "it waits {wait} s");
        assert!(bucket.take(again - Duration::from_millis(10)).is_err());
        assert!(bucket.take(again).is_ok());
        let json = bucket.json();
        assert_eq!(json["held"], 2);
        assert_eq!(json["peak_bytes_per_s"], 3_000_000);
    }
}
