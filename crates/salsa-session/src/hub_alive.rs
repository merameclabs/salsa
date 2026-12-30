//! Whether a vnc desktop's server still answers (`docs/design/display-and-media.md` §6, "Whether a
//! desktop still answers"). A desktop that has stopped but keeps its connection (its X server or
//! VNC server hangs, its machine is paused) sends nothing, as a calm one does: only a question
//! left without an answer tells the two apart.
//!
//! - **A look asks** ([`Alive::look`]): the hub sends the adapter `ToAdapter::Alive`, which asks the
//!   server for one pixel, and its next update of any kind answers (`FromAdapter::Alive`). One
//!   question at a time: while one waits for its answer, no other goes.
//! - **It waits only when it must:** a look within [`FRESH`] of the last answer goes on at once, so
//!   an agent at work pays no round trip. One after a longer pause waits for the answer, at most
//!   [`LOOK_WAITS`], and is then taken from what the answer brought.
//! - **What it says** is what is known: for how long the question has had no answer. The look shows
//!   the last picture all the same.
//! - An rdp desktop has nothing its host must answer that proves its picture: nothing is asked, and
//!   nothing is said.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

/// How long an answer counts: a look within it doesn't wait for the next.
pub const FRESH: Duration = Duration::from_secs(10);
/// The longest a look waits for an answer.
pub const LOOK_WAITS: Duration = Duration::from_secs(3);

/// The questions to a desktop's server, which its calls ask and its hub sends.
#[derive(Debug, Clone)]
pub struct Alive(Arc<watch::Sender<Asked>>);

#[derive(Debug, Clone, Copy)]
struct Asked {
    /// A hub sends the questions ([`Alive::questions`]): without one, nothing is asked.
    sent: bool,
    /// The newest question's number.
    seq: u32,
    /// When it was asked, while it has no answer.
    since: Option<Instant>,
    /// When the last answer came: at first, when the session began.
    answered: Instant,
}

impl Default for Alive {
    fn default() -> Self {
        let first = Asked {
            sent: false,
            seq: 0,
            since: None,
            answered: Instant::now(),
        };
        Self(Arc::new(watch::channel(first).0))
    }
}

impl Alive {
    /// Before a look: asks, unless a question waits already, and waits for the answer unless the
    /// last one is fresh. Gives how long the server has left a question unanswered, when a look
    /// that waited had no answer.
    pub async fn look(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut fresh = true;
        self.0.send_modify(|a| {
            if a.sent && a.since.is_none() {
                a.seq = a.seq.wrapping_add(1);
                a.since = Some(now);
            }
            fresh = !a.sent || now.saturating_duration_since(a.answered) < FRESH;
        });
        if fresh {
            return None;
        }
        let mut asked = self.0.subscribe();
        let _ = tokio::time::timeout(LOOK_WAITS, asked.wait_for(|a| a.since.is_none())).await;
        let since = asked.borrow().since;
        since.map(|since| since.elapsed())
    }

    /// The hub's side: the questions to send.
    pub fn questions(&self) -> Questions {
        self.0.send_modify(|a| a.sent = true);
        Questions {
            asked: self.0.subscribe(),
            alive: self.clone(),
            sent: 0,
        }
    }
}

/// The hub's side of [`Alive`].
#[derive(Debug)]
pub struct Questions {
    asked: watch::Receiver<Asked>,
    alive: Alive,
    sent: u32,
}

impl Questions {
    /// The question to send the adapter now, if there is one it hasn't had.
    pub fn to_ask(&mut self) -> Option<u32> {
        let Asked { seq, since, .. } = *self.asked.borrow_and_update();
        (since.is_some() && seq != self.sent).then(|| {
            self.sent = seq;
            seq
        })
    }

    /// The server answered question `seq`.
    pub fn answered(&self, seq: u32) {
        self.alive.0.send_modify(|a| {
            if a.seq == seq {
                a.since = None;
                a.answered = Instant::now();
            }
        });
    }
}

/// Waits for a question; never, without any to wait for.
pub async fn asked(questions: &mut Option<Questions>) {
    let Some(q) = questions else {
        return std::future::pending().await;
    };
    if q.asked.changed().await.is_err() {
        std::future::pending().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server that answers each question `after`, or never: gives what a look says, and how long
    /// it took.
    async fn looks(
        alive: &Alive,
        q: &mut Questions,
        after: Option<Duration>,
    ) -> (Option<u64>, u64) {
        let start = Instant::now();
        let look = alive.look();
        tokio::pin!(look);
        let mut answer: Option<(Instant, u32)> = None;
        loop {
            if let Some(seq) = q.to_ask() {
                answer = after.map(|d| (Instant::now() + d, seq));
            }
            let due = answer.map_or(start + Duration::from_secs(3600), |a| a.0);
            tokio::select! {
                biased;
                said = &mut look => {
                    return (said.map(|d| d.as_secs()), start.elapsed().as_millis() as u64);
                }
                () = tokio::time::sleep_until(due) => {
                    q.answered(answer.take().unwrap().1);
                }
                _ = q.asked.changed() => {}
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_look_waits_only_after_a_pause_and_says_what_has_no_answer() {
        let alive = Alive::default();
        let mut q = alive.questions();
        let near = Some(Duration::from_millis(30));
        // At work: each look asks, and none waits.
        assert_eq!(looks(&alive, &mut q, near).await, (None, 0));
        q.answered(1);
        tokio::time::advance(Duration::from_secs(5)).await;
        assert_eq!(looks(&alive, &mut q, near).await, (None, 0));
        q.answered(2);
        // After a pause it waits one round trip.
        tokio::time::advance(Duration::from_secs(60)).await;
        assert_eq!(looks(&alive, &mut q, near).await, (None, 30));
        // A server that has stopped: said once the last answer is old, with the question's age,
        // and no second question goes meanwhile.
        assert_eq!(looks(&alive, &mut q, None).await, (None, 0));
        tokio::time::advance(Duration::from_secs(20)).await;
        assert_eq!(looks(&alive, &mut q, None).await, (Some(23), 3000));
        assert_eq!(q.to_ask(), None);
        assert_eq!(looks(&alive, &mut q, None).await, (Some(26), 3000));
        // An answer to an older question says nothing; its own, however late, does.
        q.answered(3);
        assert_eq!(looks(&alive, &mut q, None).await, (Some(29), 3000));
        q.answered(4);
        assert_eq!(looks(&alive, &mut q, near).await, (None, 0));
    }
}
