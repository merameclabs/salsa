//! The ack floor (`docs/design/display-and-media.md` §3, "Who paces the acks"): an
//! agent's desktop that no one watches, under `[recording] agent_rate = "paced"`, takes about
//! two of its host's frames a second, so that a screen that animates on its own (a clock, a
//! spinner, a video) costs the host's encoder, the adapter, `salsa frame` and the recording two
//! frames a second, not thirty.
//!
//! - **One frame per [`FLOOR_EVERY`], rdp:** the hub sends the adapter `FramesDone` for the frame after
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
//! - **VNC** has no acks (its adapter ignores `FramesDone`), but its server draws only what is asked
//!   of it: the hub tells the adapter to hold its requests ([`Floor::tell`], `ToAdapter::Paced`), one
//!   update every [`FLOOR_EVERY`], and to ask at once when the floor lifts. What the server had to
//!   show by then comes with one round trip to it, and a call waits for it ([`FullRate::current`],
//!   at most [`CATCH_UP`]): its picture is the one full rate would have shown it, a plain
//!   `observe`'s too. A screen still for that long has nothing to catch up on, and costs no wait.
//! - **A closer look** ([`Floor::look`]): two frames a second can't say how fast something moves, which
//!   an agent is told, so when the edge's record of the screen asks for it, a few frames come as the
//!   host draws them: on rdp [`LOOK_UPDATES`] acks at once, on vnc as many requests with no wait between
//!   them. It is the server's own: no call waits for it.
//! - A person's session has no floor.

use std::sync::Arc;
use std::time::Duration;

use salsa_ipc::ToAdapter;
use tokio::sync::watch;
use tokio::time::Instant;

/// The floor's pace: one frame acked per this long.
pub const FLOOR_EVERY: Duration = salsa_ipc::PACED_EVERY;
/// The longest a call waits for a vnc desktop's picture to catch up once the floor lifts: a server
/// that answers later than this has the call go on with the picture there is, as at full rate.
pub const CATCH_UP: Duration = salsa_ipc::CATCH_UP;
/// The most frames the floor leaves unacked: a host that draws on past its window of
/// unacknowledged frames (11 on Windows, 6 on GNOME; FreeRDP's shadow server only slows down)
/// gets acks for the rest at once, so the adapter's queue of owed acks stays bounded.
pub const FLOOR_BEHIND: u64 = 30;

/// The frames of a closer look.
const LOOK_UPDATES: u64 = salsa_ipc::LOOK_UPDATES as u64;

/// The agent's calls' hold on full rate: the count of holds, which the hub watches, and whether
/// the picture may lack what a vnc server was not asked for ([`Floor::tell`]), which the calls do.
#[derive(Debug, Clone)]
pub struct FullRate {
    holds: Arc<watch::Sender<usize>>,
    behind: Arc<watch::Sender<bool>>,
}

impl Default for FullRate {
    fn default() -> Self {
        Self {
            holds: Arc::new(watch::channel(0).0),
            behind: Arc::new(watch::channel(false).0),
        }
    }
}

impl FullRate {
    /// What the hub watches: the holds now.
    pub fn subscribe(&self) -> watch::Receiver<usize> {
        self.holds.subscribe()
    }

    /// Full rate until the hold is dropped.
    pub fn hold(&self) -> Hold {
        self.holds.send_modify(|n| *n += 1);
        Hold(self.holds.clone())
    }

    /// The picture as full rate would have it: at once, but for a vnc desktop under the floor,
    /// which lifts until the hold returned is dropped, and whose picture is waited for, at most
    /// [`CATCH_UP`].
    pub async fn current(&self) -> Option<Hold> {
        let mut behind = self.behind.subscribe();
        if !*behind.borrow_and_update() {
            return None;
        }
        let hold = self.hold();
        let _ = tokio::time::timeout(CATCH_UP, behind.wait_for(|b| !*b)).await;
        Some(hold)
    }

    /// The holds now.
    #[cfg(any(test, feature = "test-support"))]
    pub fn holds(&self) -> usize {
        *self.holds.borrow()
    }
}

/// One hold on full rate ([`FullRate::hold`]): released when dropped.
#[derive(Debug)]
pub struct Hold(Arc<watch::Sender<usize>>);

impl Hold {
    /// Keeps the hold until `at`, then releases it.
    pub fn until(self, at: Instant) {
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
pub struct Floor {
    /// `[recording] agent_rate = "paced"`.
    pub paced: bool,
    pub holds: watch::Receiver<usize>,
    /// When the last floor ack went.
    last: Option<Instant>,
    /// Acks sent under the floor, for the stats.
    pub acks: u64,
    /// A closer look's frames are still to be asked for ([`Self::look`]).
    look: bool,
    /// A vnc desktop's floor, on its adapter's requests; `None` for rdp's, on its acks.
    pub requests: Option<Requests>,
}

/// A vnc desktop's floor, as its adapter was told it ([`Floor::tell`]).
#[derive(Debug)]
pub struct Requests {
    /// The last `Paced` sent: whether it held the requests, and its `seq`.
    told: Option<(bool, u32)>,
    /// The frame its `CaughtUp` named, once it came.
    caught: Option<u64>,
    behind: Arc<watch::Sender<bool>>,
}

impl Floor {
    pub fn new(paced: bool, holds: watch::Receiver<usize>) -> Self {
        Self {
            paced,
            holds,
            last: None,
            acks: 0,
            look: false,
            requests: None,
        }
    }

    /// A vnc desktop's, whose calls wait on `rate` for its picture.
    pub fn on_requests(paced: bool, rate: &FullRate) -> Self {
        Self {
            requests: Some(Requests {
                told: None,
                caught: None,
                behind: rate.behind.clone(),
            }),
            ..Self::new(paced, rate.subscribe())
        }
    }

    /// The floor applies now, or not (`on`), with `done` the newest frame composed: the `Paced` to
    /// send a vnc desktop's adapter, if that changed. While it applies the picture may be behind,
    /// and until the frame its adapter's `CaughtUp` names is composed.
    pub fn tell(&mut self, on: bool, done: u64) -> Option<ToAdapter> {
        let r = self.requests.as_mut()?;
        let look = std::mem::take(&mut self.look) && on;
        if let Some((was, seq)) = r.told
            && was == on
            && !look
        {
            if !on && r.caught.is_some_and(|frame| done >= frame) {
                r.caught = None;
                tracing::trace!(seq, "the picture caught up");
                r.behind.send_replace(false);
            }
            return None;
        }
        // Full rate is what an adapter begins with.
        if r.told.is_none() && !on {
            return None;
        }
        let seq = r.told.map_or(0, |(_, seq)| seq.wrapping_add(1));
        r.told = Some((on, seq));
        r.caught = None;
        if on {
            r.behind.send_replace(true);
        }
        Some(ToAdapter::Paced { on, seq })
    }

    /// The adapter's `CaughtUp`: an answer to an older `Paced` says nothing.
    pub fn caught_up(&mut self, seq: u32, frame: u64) {
        if let Some(r) = &mut self.requests
            && r.told == Some((false, seq))
        {
            r.caught = Some(frame);
        }
    }

    /// A closer look at what moves begins: the next frames come as the host draws them.
    pub fn look(&mut self) {
        self.look = true;
    }

    /// Whether a call holds full rate now.
    pub fn held(&self) -> bool {
        *self.holds.borrow() > 0
    }

    /// Under the floor, with `acked` the last frame acked and `done` the newest `salsa frame`
    /// composed: the frame to ack at `now`, if one may go (the one after `acked`, every
    /// [`FLOOR_EVERY`]); and at once, whatever the time, those that leave at most
    /// [`FLOOR_BEHIND`] unacked.
    pub fn frame(&mut self, acked: u64, done: u64, now: Instant) -> Option<u64> {
        if done <= acked {
            return None;
        }
        let behind = done.saturating_sub(FLOOR_BEHIND);
        if std::mem::take(&mut self.look) {
            self.last = Some(now);
            self.acks += 1;
            return Some((acked + LOOK_UPDATES).min(done).max(behind));
        }
        if self.next().is_some_and(|at| now < at) {
            return (behind > acked).then_some(behind);
        }
        self.last = Some(now);
        self.acks += 1;
        Some((acked + 1).max(behind))
    }

    /// The floor doesn't apply now: every frame composed is acked, so the first frame after it
    /// applies again goes at once.
    pub fn lifted(&mut self) {
        self.last = None;
        self.look = false;
    }

    /// When the next floor ack may go, if a frame waits for one.
    pub fn due(&self, acked: u64, done: u64) -> Option<Instant> {
        if done <= acked {
            return None;
        }
        if self.look {
            return Some(Instant::now());
        }
        Some(self.next().unwrap_or_else(Instant::now))
    }

    /// The earliest the next floor ack may go: [`FLOOR_EVERY`] after the last.
    fn next(&self) -> Option<Instant> {
        self.last.map(|at| at + FLOOR_EVERY)
    }
}

/// Waits for the holds to change; never, without a floor or once its sender is gone.
pub async fn changed(floor: &mut Option<Floor>) {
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
