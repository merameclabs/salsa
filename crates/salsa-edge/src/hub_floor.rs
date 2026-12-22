//! The ack floor (`docs/design/display-and-media.md` §3, "Who paces the acks"): an
//! agent's rdp desktop that no one watches, under `[recording] agent_rate = "paced"`, acks about
//! two of its host's frames a second, so that a screen that animates on its own (a clock, a
//! spinner, a video) costs the host's encoder, the adapter, `salsa frame` and the recording two
//! frames a second, not thirty.
//!
//! - **One frame per [`FLOOR_EVERY`]:** the hub sends the adapter `FramesDone` for the frame after
//!   the last it acked, at most every 500 ms ([`Floor::frame`]). The host keeps its window of
//!   unacknowledged frames (11 on Windows) full, so it draws the next frame only when an
//!   ack frees room, from what its screen holds then: `salsa frame` has every frame the host sent,
//!   and the picture is at most about 500 ms old. A host that draws on past its window has the
//!   frames beyond [`FLOOR_BEHIND`] acked at once.
//! - **Full rate** while any of the agent's calls is in progress (an act from its turn to the end
//!   of its settle, and 1 s after its last input when it takes no screen; an observe's settle;
//!   the open, to its first picture and through its settle: [`FullRate::hold`]), while anyone
//!   watches (a slot connected), and under `agent_rate = "full_rate"`. The hub acks every frame `salsa frame` has composed as soon as the floor lifts:
//!   an act's acks go before its drain.
//! - A VNC desktop has no acks (its adapter ignores `FramesDone`), nor does a person's session have
//!   a floor.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

/// The floor's pace: one frame acked per this long.
pub(crate) const FLOOR_EVERY: Duration = Duration::from_millis(500);
/// The most frames the floor leaves unacked: a host that draws on past its window of
/// unacknowledged frames (11 on Windows, 6 on GNOME; FreeRDP's shadow server only slows down)
/// gets acks for the rest at once, so the adapter's queue of owed acks stays bounded.
pub(crate) const FLOOR_BEHIND: u64 = 30;

/// The agent's calls' hold on full rate: the count of holds, which the hub watches.
#[derive(Debug, Clone)]
pub(crate) struct FullRate(Arc<watch::Sender<usize>>);

impl Default for FullRate {
    fn default() -> Self {
        Self(Arc::new(watch::channel(0).0))
    }
}

impl FullRate {
    /// What the hub watches: the holds now.
    pub(crate) fn subscribe(&self) -> watch::Receiver<usize> {
        self.0.subscribe()
    }

    /// Full rate until the hold is dropped.
    pub(crate) fn hold(&self) -> Hold {
        self.0.send_modify(|n| *n += 1);
        Hold(self.0.clone())
    }

    /// The holds now.
    #[cfg(test)]
    pub(crate) fn holds(&self) -> usize {
        *self.0.borrow()
    }
}

/// One hold on full rate ([`FullRate::hold`]): released when dropped.
#[derive(Debug)]
pub(crate) struct Hold(Arc<watch::Sender<usize>>);

impl Hold {
    /// Keeps the hold until `at`, then releases it.
    pub(crate) fn until(self, at: Instant) {
        tokio::spawn(async move {
            tokio::time::sleep_until(at).await;
            drop(self);
        });
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1);
    }
}

/// The hub's side of the floor: whether the session may be paced, the holds it watches, and when
/// the next floor ack may go.
#[derive(Debug)]
pub(crate) struct Floor {
    /// `[recording] agent_rate = "paced"`.
    pub(crate) paced: bool,
    pub(crate) holds: watch::Receiver<usize>,
    /// When the last floor ack went.
    last: Option<Instant>,
    /// Acks sent under the floor, for the stats.
    pub(crate) acks: u64,
}

impl Floor {
    pub(crate) fn new(paced: bool, holds: watch::Receiver<usize>) -> Self {
        Self {
            paced,
            holds,
            last: None,
            acks: 0,
        }
    }

    /// Whether a call holds full rate now.
    pub(crate) fn held(&self) -> bool {
        *self.holds.borrow() > 0
    }

    /// Under the floor, with `acked` the last frame acked and `done` the newest `salsa frame`
    /// composed: the frame to ack at `now`, if one may go (the one after `acked`, every
    /// [`FLOOR_EVERY`]); and at once, whatever the time, those that leave at most
    /// [`FLOOR_BEHIND`] unacked.
    pub(crate) fn frame(&mut self, acked: u64, done: u64, now: Instant) -> Option<u64> {
        if done <= acked {
            return None;
        }
        let behind = done.saturating_sub(FLOOR_BEHIND);
        if self.next().is_some_and(|at| now < at) {
            return (behind > acked).then_some(behind);
        }
        self.last = Some(now);
        self.acks += 1;
        Some((acked + 1).max(behind))
    }

    /// The floor doesn't apply now: every frame composed is acked, so the first frame after it
    /// applies again goes at once.
    pub(crate) fn lifted(&mut self) {
        self.last = None;
    }

    /// When the next floor ack may go, if a frame waits for one.
    pub(crate) fn due(&self, acked: u64, done: u64) -> Option<Instant> {
        if done <= acked {
            return None;
        }
        Some(self.next().unwrap_or_else(Instant::now))
    }

    /// The earliest the next floor ack may go: [`FLOOR_EVERY`] after the last.
    fn next(&self) -> Option<Instant> {
        self.last.map(|at| at + FLOOR_EVERY)
    }
}

/// Waits for the holds to change; never, without a floor or once its sender is gone.
pub(crate) async fn changed(floor: &mut Option<Floor>) {
    let Some(f) = floor else {
        return std::future::pending().await;
    };
    if f.holds.changed().await.is_err() {
        std::future::pending().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One frame per 500 ms, the one after the last acked; nothing while nothing waits.
    #[tokio::test(start_paused = true)]
    async fn the_floor_acks_one_frame_every_500_ms() {
        let rate = FullRate::default();
        let mut floor = Floor::new(true, rate.subscribe());
        let t0 = Instant::now();
        assert_eq!(floor.due(4, 4), None, "nothing waits");
        assert_eq!(floor.frame(4, 4, t0), None);
        assert_eq!(floor.frame(4, 9, t0), Some(5), "the first goes at once");
        assert_eq!(floor.frame(5, 9, t0), None);
        assert_eq!(floor.due(5, 9), Some(t0 + FLOOR_EVERY));
        let t1 = t0 + Duration::from_millis(499);
        assert_eq!(floor.frame(5, 9, t1), None);
        assert_eq!(floor.frame(5, 9, t0 + FLOOR_EVERY), Some(6));
        assert_eq!(floor.acks, 2);
        // A host that draws past its window: never more than FLOOR_BEHIND unacked.
        let t2 = t0 + FLOOR_EVERY + Duration::from_millis(1);
        assert_eq!(floor.frame(6, 6 + FLOOR_BEHIND, t2), None);
        assert_eq!(floor.frame(6, 7 + FLOOR_BEHIND, t2), Some(7));
        assert_eq!(floor.frame(7, 40 + FLOOR_BEHIND, t2), Some(40));
        assert_eq!(floor.acks, 2, "those aren't the floor's own");
        assert_eq!(
            floor.frame(40, 41 + FLOOR_BEHIND, t0 + FLOOR_EVERY * 2),
            Some(41)
        );
    }

    /// A hold lifts the floor until it is dropped, or until its time.
    #[tokio::test(start_paused = true)]
    async fn holds_count_until_dropped_or_their_time() {
        let rate = FullRate::default();
        let mut floor = Some(Floor::new(true, rate.subscribe()));
        assert!(!floor.as_ref().unwrap().held());
        let a = rate.hold();
        let b = rate.hold();
        changed(&mut floor).await;
        assert!(floor.as_ref().unwrap().held());
        assert_eq!(rate.holds(), 2);
        drop(a);
        assert_eq!(rate.holds(), 1);
        b.until(Instant::now() + Duration::from_secs(1));
        tokio::time::sleep(Duration::from_millis(999)).await;
        assert_eq!(rate.holds(), 1, "held until its time");
        tokio::time::sleep(Duration::from_millis(2)).await;
        assert_eq!(rate.holds(), 0);
        assert!(!floor.as_ref().unwrap().held());
        // No floor: never changes.
        let mut none = None;
        assert!(
            tokio::time::timeout(Duration::from_secs(5), changed(&mut none))
                .await
                .is_err()
        );
    }
}
