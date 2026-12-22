//! A `full` primary on a degraded link (PLAN §5.1; `display-and-media.md` §7.3):
//! its way back from V to passthrough. The way there is
//! the primary's own ([`crate::primary::Primary::note_link`]: its link short for [`DEFICIT_SHARE`]
//! of the last [`DEFICIT`], after ack shaping); this keeps what the way back reads.
//!
//! - **The display stream's demand:** the channel-16 bytes the host sent over the last
//!   [`DEMAND_WINDOW`], as the hub reads them from the adapter. On V the target's acks are
//!   `salsa frame`'s, so this is what passthrough would have to carry now.
//! - **A healthy link** for the primary's V: the native rung's rate control showed no queue within
//!   its hold (no overuse), and its target is at or over the demand. A link that carries V at its
//!   rate but not the host's stream isn't healthy: back on passthrough, it would fall short again.
//! - **The hysteresis:** the link healthy for [`HEALTHY`] without a break; only then does the
//!   primary return, at the next `Epoch` (a natural one, or a forced one within its budget where
//!   the target's host resets in-channel).

use std::collections::VecDeque;
use std::time::Duration;

use tokio::time::Instant;

/// The deficit's window: the primary goes to V once its link, after the shaping, held the acks
/// for [`DEFICIT_SHARE`] of the last this long. Shaping holds the host until each frame arrives,
/// so even a link far short of the host's stream is clear for a moment at each `Received`.
pub(crate) const DEFICIT: Duration = Duration::from_secs(3);
pub(crate) const DEFICIT_SHARE: f64 = 0.8;
/// How long the link must be healthy before the primary returns.
pub(crate) const HEALTHY: Duration = Duration::from_secs(30);
/// How often a link that isn't healthy is looked at without an event: the rate control's hold
/// and the demand's window end by time alone, and a still screen sends nothing.
pub(crate) const LOOK: Duration = Duration::from_secs(1);
/// The demand's window, and its buckets' span.
pub(crate) const DEMAND_WINDOW: Duration = Duration::from_secs(5);
const BUCKET: Duration = Duration::from_millis(100);

/// The display stream's bytes over the last [`DEMAND_WINDOW`], in buckets of [`BUCKET`].
#[derive(Debug, Default)]
pub(crate) struct Demand {
    buckets: VecDeque<(Instant, u64)>,
}

impl Demand {
    /// `len` bytes of channel 16, read at `now`.
    pub(crate) fn push(&mut self, now: Instant, len: u64) {
        match self.buckets.back_mut() {
            Some((at, bytes)) if now.saturating_duration_since(*at) < BUCKET => *bytes += len,
            _ => self.buckets.push_back((now, len)),
        }
        self.trim(now);
    }

    fn trim(&mut self, now: Instant) {
        while self
            .buckets
            .front()
            .is_some_and(|(at, _)| now.saturating_duration_since(*at) >= DEMAND_WINDOW)
        {
            self.buckets.pop_front();
        }
    }

    /// The demand at `now`, bits a second.
    pub(crate) fn bps(&self, now: Instant) -> u64 {
        let bytes: u64 = self
            .buckets
            .iter()
            .filter(|(at, _)| now.saturating_duration_since(*at) < DEMAND_WINDOW)
            .map(|(_, b)| b)
            .sum();
        (bytes as f64 * 8.0 / DEMAND_WINDOW.as_secs_f64()) as u64
    }
}

/// The primary went to V for its link: since when, and since when the link has been healthy.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Degraded {
    pub(crate) at: Instant,
    healthy_since: Option<Instant>,
}

impl Degraded {
    pub(crate) fn new(at: Instant) -> Self {
        Self {
            at,
            healthy_since: None,
        }
    }

    /// The link's state at `now`: a look that finds it unhealthy starts the hysteresis again.
    pub(crate) fn look(&mut self, now: Instant, healthy: bool) {
        if !healthy {
            self.healthy_since = None;
        } else if self.healthy_since.is_none() {
            self.healthy_since = Some(now);
        }
    }

    /// Whether the link has been healthy for [`HEALTHY`] at `now`.
    pub(crate) fn recovered(&self, now: Instant) -> bool {
        self.healthy_since
            .is_some_and(|t| now.saturating_duration_since(t) >= HEALTHY)
    }

    /// When the link next needs a look without an event: when the hysteresis ends while it is
    /// healthy, else [`LOOK`] from `now`.
    pub(crate) fn due(&self, now: Instant) -> Instant {
        self.healthy_since.map_or(now + LOOK, |t| t + HEALTHY)
    }

    /// The dev stats' `video.degraded`'s times, ms.
    pub(crate) fn json(&self, now: Instant) -> serde_json::Value {
        let ms = |d: Duration| d.as_millis() as u64;
        serde_json::json!({
            "since_ms": ms(now.saturating_duration_since(self.at)),
            "healthy_ms": self.healthy_since.map(|t| ms(now.saturating_duration_since(t))),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn the_demand_is_the_last_five_seconds_bytes() {
        let mut d = Demand::default();
        let t0 = Instant::now();
        assert_eq!(d.bps(t0), 0);
        for i in 0..50u32 {
            d.push(t0 + i * BUCKET, 1000);
        }
        // 50 kB over 5 s: 80 kbit/s.
        assert_eq!(d.bps(t0 + 49 * BUCKET), 80_000);
        // A second later, the first second's 10 kB have left the window.
        assert_eq!(d.bps(t0 + 59 * BUCKET), 64_000);
        assert_eq!(d.bps(t0 + Duration::from_secs(10)), 0);
        // Many messages within a bucket keep one entry.
        let mut d = Demand::default();
        for _ in 0..1000 {
            d.push(t0, 10);
        }
        assert_eq!(d.buckets.len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn the_link_must_stay_healthy_for_thirty_seconds() {
        let t0 = Instant::now();
        let mut g = Degraded::new(t0);
        assert!(!g.recovered(t0 + HEALTHY));
        g.look(t0, true);
        assert_eq!(g.due(t0), t0 + HEALTHY);
        g.look(t0 + Duration::from_secs(29), true);
        assert!(!g.recovered(t0 + Duration::from_secs(29)));
        // A break starts it again.
        g.look(t0 + Duration::from_secs(29), false);
        assert!(!g.recovered(t0 + HEALTHY));
        assert_eq!(g.due(t0 + HEALTHY), t0 + HEALTHY + LOOK);
        let t1 = t0 + Duration::from_secs(31);
        g.look(t1, true);
        assert!(!g.recovered(t1 + HEALTHY - Duration::from_millis(1)));
        assert!(g.recovered(t1 + HEALTHY));
    }
}
