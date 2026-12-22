//! Timeouts that a pause of this process doesn't spend.
//!
//! The reference machine's host stops the whole VM, often for about 15 s, and the monotonic clock
//! goes on over it (`tools/vm-pauses`). The target stops with the process, so a handshake under
//! way when the VM stops would time out as soon as it runs again, with the target's answer about
//! to come. A [`Deadline`] counts time in ticks of [`TICK`]: a
//! tick that ends [`PAUSED_PAST`] or more late means this process didn't run around it, and counts
//! as its own length only, as the edge counts a pause as no one's silence (swp.rs, `drive`) and
//! the VNC handshake does on its blocking socket (`vnc::rfb`, `Deadline`). A target that really
//! doesn't answer still fails when the limit ends, a tick late at most.
//!
//! [`timeout`] is `tokio::time::timeout` so counted. A [`Deadline`] is the same count kept in a
//! value, for a limit that several waits share (an RDP open's connection, then its GFX wait): the
//! tick under way is the deadline's, not the wait's, so a wait dropped by a `select!` and begun
//! again loses none of it.
//!
//! A deadline polled only after its tick ended (its task held elsewhere for over [`PAUSED_PAST`])
//! counts that tick as a pause too: a wait is then longer, never shorter, than its limit.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use tokio::time::{Instant, Sleep};

/// The time since boot, suspended time included (`CLOCK_BOOTTIME`): the clock for what a pause
/// must count against, where this module's timeouts are for what it mustn't. A node that slept
/// through an hour of revocations knows its view of them is an hour old (the outage model).
pub fn boottime() -> Duration {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Boottime);
    Duration::new(
        t.tv_sec.max(0) as u64,
        t.tv_nsec.clamp(0, 999_999_999) as u32,
    )
}

/// A wait that ended this much after its deadline means the process didn't run around it.
pub const PAUSED_PAST: Duration = Duration::from_secs(1);

/// How often the time spent is counted: a pause shorter than this and [`PAUSED_PAST`] together is
/// counted as the target's.
pub const TICK: Duration = Duration::from_millis(500);

/// The limit ran out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elapsed;

/// Runs `future` for at most `limit` of the time this process ran: `tokio::time::timeout`, less
/// the pauses.
pub async fn timeout<F: Future>(limit: Duration, future: F) -> Result<F::Output, Elapsed> {
    Deadline::after(limit).within(future).await
}

/// `limit` of the time this process ran, from when it was made: a limit that a pause doesn't
/// bring nearer, and that several waits can share.
#[derive(Debug)]
pub struct Deadline {
    /// What is left, less the tick under way.
    left: Duration,
    /// The tick under way: when it began, and its length. `None` once the limit is spent.
    tick: Option<(Instant, Duration)>,
    sleep: Pin<Box<Sleep>>,
}

impl Deadline {
    /// A deadline `limit` of running time from now.
    pub fn after(limit: Duration) -> Self {
        let asked = limit.min(TICK);
        let began = Instant::now();
        Self {
            left: limit - asked,
            tick: Some((began, asked)),
            sleep: Box::pin(tokio::time::sleep_until(began + asked)),
        }
    }

    /// Ready once the limit is spent. A poll that ends a tick counts it, so the count is kept
    /// across waits that are dropped.
    pub fn poll_expired(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        loop {
            let Some((began, asked)) = self.tick else {
                return Poll::Ready(());
            };
            ready!(self.sleep.as_mut().poll(cx));
            // A tick counted longer than it asked (a busy machine) takes from what is left.
            let over = counted(began, asked).saturating_sub(asked);
            self.left = self.left.saturating_sub(over);
            if self.left.is_zero() {
                self.tick = None;
                return Poll::Ready(());
            }
            let asked = self.left.min(TICK);
            let began = Instant::now();
            self.left -= asked;
            self.tick = Some((began, asked));
            self.sleep.as_mut().reset(began + asked);
        }
    }

    /// Ends once the limit is spent. Dropping it loses nothing: the deadline keeps its count.
    pub async fn expired(&mut self) {
        std::future::poll_fn(|cx| self.poll_expired(cx)).await;
    }

    /// Runs `future` until this deadline: `tokio::time::timeout_at`, less the pauses.
    pub async fn within<F: Future>(&mut self, future: F) -> Result<F::Output, Elapsed> {
        let mut future = std::pin::pin!(future);
        tokio::select! {
            biased;
            output = &mut future => Ok(output),
            () = self.expired() => Err(Elapsed),
        }
    }
}

/// What a wait of `asked` that began at `began` and has just ended counts: its time, or only
/// `asked` when it ended [`PAUSED_PAST`] late, the process paused.
fn counted(began: Instant, asked: Duration) -> Duration {
    let took = began.elapsed();
    if took < asked + PAUSED_PAST {
        return took;
    }
    tracing::info!(
        late_ms = (took - asked).as_millis() as u64,
        "a wait for a peer ended late: this process was paused, not the peer silent"
    );
    asked
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    #[test]
    fn boottime_runs_forward_and_never_behind_the_monotonic_clock() {
        let a = boottime();
        std::thread::sleep(Duration::from_millis(5));
        let b = boottime();
        assert!(b >= a + Duration::from_millis(5), "{a:?} then {b:?}");
        // The plain monotonic clock stops while the machine is suspended; this one doesn't.
        let mono = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
        assert!(boottime().as_secs() + 1 >= mono.tv_sec as u64);
    }

    /// A target that never answers fails at the limit, to the tick, on a paused clock.
    #[tokio::test(start_paused = true)]
    async fn silence_ends_at_the_limit() {
        let started = Instant::now();
        let ended = timeout(Duration::from_secs(10), std::future::pending::<()>()).await;
        assert_eq!(ended, Err(Elapsed));
        assert_eq!(started.elapsed(), Duration::from_secs(10));
    }

    /// An answer in time is the future's output.
    #[tokio::test(start_paused = true)]
    async fn an_answer_in_time_is_returned() {
        let answer = async {
            tokio::time::sleep(Duration::from_millis(9_900)).await;
            7
        };
        assert_eq!(timeout(Duration::from_secs(10), answer).await, Ok(7));
    }

    /// The clock jumps 15 s at once (`advance`), as it does over a VM's pause, while it runs
    /// tick by tick otherwise (`sleep`, the paused clock's auto-advance): the 2 s before the pause
    /// and the 2 s after are all the target is counted, so its answer at 19 s still comes in time.
    #[tokio::test(start_paused = true)]
    async fn a_pause_of_the_process_is_not_the_targets_silence() {
        let (answer, answered) = oneshot::channel();
        let waiting = tokio::spawn(timeout(Duration::from_secs(10), answered));
        tokio::time::sleep(Duration::from_secs(2)).await;
        tokio::time::advance(Duration::from_secs(15)).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(!waiting.is_finished());
        answer.send(1).unwrap();
        assert_eq!(waiting.await.unwrap().map(Result::ok), Ok(Some(1)));
    }

    /// After a pause the target still has only what was left: silence ends 10 s of running time
    /// after it began, the pause added.
    #[tokio::test(start_paused = true)]
    async fn after_a_pause_silence_still_ends() {
        let started = Instant::now();
        let waiting = tokio::spawn(timeout(
            Duration::from_secs(10),
            std::future::pending::<()>(),
        ));
        tokio::time::sleep(Duration::from_secs(3)).await;
        tokio::time::advance(Duration::from_secs(15)).await;
        assert_eq!(waiting.await.unwrap(), Err(Elapsed));
        let took = started.elapsed();
        assert!(
            took >= Duration::from_secs(25) && took <= Duration::from_secs(25) + TICK,
            "{took:?}"
        );
    }

    /// A tick a little late (a busy machine) is counted whole; one a second late, not.
    #[tokio::test(start_paused = true)]
    async fn only_a_second_late_is_a_pause() {
        let began = Instant::now();
        tokio::time::advance(TICK + Duration::from_millis(900)).await;
        assert_eq!(counted(began, TICK), TICK + Duration::from_millis(900));
        let began = Instant::now();
        tokio::time::advance(TICK + PAUSED_PAST).await;
        assert_eq!(counted(began, TICK), TICK);
    }

    /// One deadline shared by two waits, as an RDP open's connection and then its GFX wait share
    /// it: the second has what the first left, and a pause in either isn't counted.
    #[tokio::test(start_paused = true)]
    async fn a_shared_deadline_carries_what_is_left() {
        let started = Instant::now();
        let mut deadline = Deadline::after(Duration::from_secs(15));
        let first = deadline
            .within(tokio::time::sleep(Duration::from_secs(4)))
            .await;
        assert_eq!(first, Ok(()));
        let (_answer, answered) = oneshot::channel::<()>();
        let second = tokio::spawn(async move { deadline.within(answered).await.map(|_| ()) });
        tokio::time::sleep(Duration::from_secs(1)).await;
        tokio::time::advance(Duration::from_secs(15)).await;
        assert_eq!(second.await.unwrap(), Err(Elapsed));
        // 15 s of running time, the 15 s pause added, a tick late at most.
        let took = started.elapsed();
        assert!(
            took >= Duration::from_secs(30) && took <= Duration::from_secs(30) + TICK,
            "{took:?}"
        );
    }

    /// A wait on the deadline that a `select!` drops and begins again, as a session's loop does
    /// at each frame, keeps the tick under way: a pause that ends inside a dropped wait is still
    /// seen as one.
    #[tokio::test(start_paused = true)]
    async fn a_dropped_wait_keeps_the_count() {
        let mut deadline = Deadline::after(Duration::from_secs(10));
        // A frame every 100 ms for 2 s: the wait is dropped twenty times.
        for _ in 0..20 {
            tokio::select! {
                () = deadline.expired() => panic!("expired early"),
                () = tokio::time::sleep(Duration::from_millis(100)) => {}
            }
        }
        // The pause, and a frame as soon as the process runs again: the wait is dropped again,
        // the late tick not yet seen.
        tokio::time::advance(Duration::from_secs(15)).await;
        tokio::select! {
            biased;
            () = std::future::ready(()) => {}
            () = deadline.expired() => panic!("expired at once"),
        }
        // 2 s spent before, a tick at most counted for the pause: 7.5 s or more still left.
        let left = Instant::now();
        deadline.expired().await;
        let took = left.elapsed();
        assert!(
            took >= Duration::from_millis(7_500) && took <= Duration::from_secs(8),
            "{took:?}"
        );
    }

    /// A deadline nobody polls (a wait not begun) still counts the running time from when it was
    /// made.
    #[tokio::test(start_paused = true)]
    async fn the_count_begins_when_it_is_made() {
        let mut deadline = Deadline::after(Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(400)).await;
        let started = Instant::now();
        deadline.expired().await;
        assert_eq!(started.elapsed(), Duration::from_millis(9_600));
    }
}
