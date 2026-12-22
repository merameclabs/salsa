//! The hub's side of the clipboard's DLP webhook ([`crate::dlp`]): a transfer the
//! gate let through waits for the webhook's decision, and what came after it waits too.
//!
//! - **One decision at a time.** While the webhook decides a transfer, the controller's next
//!   pastes and the target's next copies wait behind it ([`Deferred`]), in the order they came,
//!   and go on once it is decided. The wait lasts at most `[dlp] timeout_ms`.
//! - **Input waits behind a paste only.** Behind a paste being decided, or one waiting its turn,
//!   the controller's input (each viewer's: on an agent's desktop only the lease holder's goes
//!   on) waits too, so a paste's keystroke never reaches the target before its text, as it waits
//!   behind CLIPRDR's format list. A copy from the target goes to the person's browser, which
//!   their keys don't race: behind one, input goes on at once, and a copy of each selection
//!   never stalls the person's typing.
//! - **Allowed,** the transfer goes on as the gate decided it, its audit entries and notice
//!   with it; a paste on an agent's desktop whose holder left the lease meanwhile is dropped, as
//!   its keys are, and a copy whose controller left is dropped.
//! - **Refused** (the webhook said no, or failed: it fails closed), the gate refuses the transfer
//!   as `dlp`: a `clipboard.blocked` entry and a notice. A format the gate had left out for its
//!   size keeps its own entry.
//! - **At most [`DEFERRED_MAX`] messages wait, and [`DEFERRED_CLIP_BYTES`] of clipboard
//!   content;** beyond either, one is dropped, with a warning: a paste each moment while the
//!   webhook is slow would otherwise hold gigabytes ([`Queue`]).

use super::*;
use crate::dlp::{About, Decision, Webhook};
use salsa_ipc::{MAX_CLIPBOARD_IMAGE, MAX_CLIPBOARD_TEXT};

/// The most messages that wait behind a decision: more than a person types and points in the
/// longest wait (`[dlp] timeout_ms`, 10 s).
pub(crate) const DEFERRED_MAX: usize = 4096;

/// The most clipboard content that waits behind a decision, its formats' bytes in all: two of the
/// largest transfers (a text, its HTML and an image, each at its most).
pub(crate) const DEFERRED_CLIP_BYTES: usize =
    2 * (2 * MAX_CLIPBOARD_TEXT as usize + MAX_CLIPBOARD_IMAGE as usize);

/// A transfer the webhook is deciding.
pub(super) struct Pending {
    direction: ClipDirection,
    clip: RichClip,
    /// The gate's, which let it through.
    verdict: Verdict,
    /// Whose clipboard it is: its slot, and its audit entries' actor.
    slot: String,
    actor: String,
    answer: oneshot::Receiver<Decision>,
}

/// What waits behind a decision, in the order it came.
pub(super) enum Deferred {
    /// A viewer's clipboard, on its way to the target.
    ToRemote { viewer_id: String, clip: RichClip },
    /// A viewer's input.
    Input {
        viewer_id: String,
        message: Box<ToAdapter>,
    },
    /// The target's copy.
    FromRemote(RichClip),
}

impl Deferred {
    /// The clipboard content it holds, its formats' bytes in all.
    fn clip_bytes(&self) -> usize {
        match self {
            Self::ToRemote { clip, .. } | Self::FromRemote(clip) => clip.len(),
            Self::Input { .. } => 0,
        }
    }
}

/// What waits behind a decision, in order: at most [`DEFERRED_MAX`] messages and
/// [`DEFERRED_CLIP_BYTES`] of clipboard content.
#[derive(Default)]
pub(super) struct Queue {
    waiting: VecDeque<Deferred>,
    clip_bytes: usize,
    /// How many of `waiting` are pastes ([`Deferred::ToRemote`]).
    pastes: usize,
}

impl Queue {
    /// Puts `deferred` at the end; `false`, and it is dropped, when it would go past a bound.
    fn push(&mut self, deferred: Deferred) -> bool {
        let bytes = deferred.clip_bytes();
        if self.waiting.len() >= DEFERRED_MAX || self.clip_bytes + bytes > DEFERRED_CLIP_BYTES {
            return false;
        }
        self.clip_bytes += bytes;
        self.pastes += usize::from(matches!(deferred, Deferred::ToRemote { .. }));
        self.waiting.push_back(deferred);
        true
    }

    fn pop(&mut self) -> Option<Deferred> {
        let next = self.waiting.pop_front()?;
        self.taken(&next);
        Some(next)
    }

    /// The first input with no paste before it, taken out: what may go on while a copy is
    /// decided. Copies waiting before it stay, in their order.
    fn take_input(&mut self) -> Option<Deferred> {
        let at = self
            .waiting
            .iter()
            .take_while(|d| !matches!(d, Deferred::ToRemote { .. }))
            .position(|d| matches!(d, Deferred::Input { .. }))?;
        let next = self.waiting.remove(at)?;
        self.taken(&next);
        Some(next)
    }

    fn taken(&mut self, deferred: &Deferred) {
        self.clip_bytes -= deferred.clip_bytes();
        self.pastes -= usize::from(matches!(deferred, Deferred::ToRemote { .. }));
    }

    /// Whether a paste waits its turn.
    fn holds_paste(&self) -> bool {
        self.pastes > 0
    }

    fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }
}

/// The webhook's answer to the pending decision; never, with none pending.
pub(super) async fn answered(pending: &mut Option<Pending>) -> Decision {
    match pending {
        Some(p) => (&mut p.answer)
            .await
            .unwrap_or_else(|_| Decision::Failed("the decision's task ended".into())),
        None => std::future::pending().await,
    }
}

impl HubTask {
    /// Whether a transfer that comes now waits behind a decision.
    pub(super) fn dlp_waiting(&self) -> bool {
        self.dlp_pending.is_some() || !self.dlp_deferred.is_empty()
    }

    /// Whether a viewer's input that comes now waits: behind a paste being decided, or one
    /// waiting its turn. Behind a copy, it goes on ([`Self::dlp_drain`] keeps that so: no input
    /// waits but behind a paste).
    pub(super) fn dlp_input_waits(&self) -> bool {
        self.dlp_pending
            .as_ref()
            .is_some_and(|p| p.direction == ClipDirection::ToRemote)
            || self.dlp_deferred.holds_paste()
    }

    /// Puts `deferred` behind the pending decision.
    pub(super) fn dlp_defer(&mut self, deferred: Deferred) {
        if !self.dlp_deferred.push(deferred) {
            tracing::warn!("dropping a message: too many wait behind the DLP webhook's decision");
        }
    }

    /// Asks `dlp` about `clip`, which the gate let through (`verdict`) going `direction`, the
    /// clipboard of slot `slot` and the person `actor`.
    pub(super) fn dlp_ask(
        &mut self,
        dlp: Arc<Webhook>,
        direction: ClipDirection,
        clip: RichClip,
        verdict: Verdict,
        slot: String,
        actor: String,
    ) {
        let body = dlp.body(
            &About {
                direction,
                session: &self.session.id,
                target: &self.audited.target,
                person: &actor,
            },
            &clip,
        );
        let (tx, answer) = oneshot::channel();
        tokio::spawn(async move {
            let _ = tx.send(dlp.decide(&body).await);
        });
        self.dlp_pending = Some(Pending {
            direction,
            clip,
            verdict,
            slot,
            actor,
            answer,
        });
    }

    /// The webhook decided the pending transfer: it goes on, or is refused as `dlp`.
    pub(super) async fn dlp_decided(&mut self, decision: Decision, controller: &str) {
        let Some(Pending {
            direction,
            clip,
            verdict,
            slot,
            actor,
            ..
        }) = self.dlp_pending.take()
        else {
            return;
        };
        match &decision {
            Decision::Allow => {}
            Decision::Deny(why) => {
                tracing::info!(
                    direction = direction.as_str(),
                    why,
                    "the DLP webhook refused a clipboard transfer"
                );
            }
            Decision::Failed(why) => {
                tracing::warn!(
                    direction = direction.as_str(),
                    why,
                    "the DLP webhook didn't answer; refusing the clipboard transfer"
                );
            }
        }
        if !decision.allows() {
            let Some(gate) = self.clipboard.as_mut() else {
                return;
            };
            let refused = gate.refuse_rich(direction, ClipReason::Dlp, &clip, Instant::now());
            let refused = Verdict {
                left_out: verdict.left_out,
                ..refused
            };
            self.clipboard_decided(direction, clip.len(), refused, &slot, &actor)
                .await;
            return;
        }
        // Still that person's clipboard: the same lease holder, a controller still attached.
        if self.clip_person(controller).map(|(s, _)| s).as_deref() != Some(slot.as_str()) {
            tracing::debug!("dropping a clipboard transfer: its person no longer holds the lease");
            return;
        }
        match direction {
            ClipDirection::ToRemote => self.clipboard_send(clip, verdict, &slot, &actor).await,
            ClipDirection::FromRemote => {
                self.clipboard_deliver(clip, verdict, &slot, &actor).await;
            }
        }
    }

    /// What waited behind the decisions, in order, until one waits again: behind a copy being
    /// decided, the input that came before the next paste still goes on.
    pub(super) async fn dlp_drain(&mut self, controller: &str) {
        loop {
            let next = match self.dlp_pending.as_ref().map(|p| p.direction) {
                None => self.dlp_deferred.pop(),
                Some(ClipDirection::FromRemote) => self.dlp_deferred.take_input(),
                Some(ClipDirection::ToRemote) => None,
            };
            let Some(next) = next else {
                return;
            };
            match next {
                Deferred::ToRemote { viewer_id, clip } => {
                    self.clipboard_to_remote(&viewer_id, clip, controller).await;
                }
                Deferred::Input { viewer_id, message } => {
                    self.viewer_input(viewer_id, *message).await;
                }
                Deferred::FromRemote(clip) => self.clipboard_from_remote(clip, controller).await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paste(bytes: usize) -> Deferred {
        Deferred::ToRemote {
            viewer_id: "v".into(),
            clip: RichClip {
                text: None,
                html: None,
                png: Some(salsa_ipc::ClipBytes::new(vec![0; bytes])),
            },
        }
    }

    fn key() -> Deferred {
        Deferred::Input {
            viewer_id: "v".into(),
            message: Box::new(ToAdapter::Key(salsa_ipc::KeyInput {
                key: "a".into(),
                code: "KeyA".into(),
                mods: 0,
                text: Some("a".into()),
                action: salsa_ipc::KeyAction::Press,
                seq: None,
            })),
        }
    }

    fn copy() -> Deferred {
        Deferred::FromRemote(RichClip {
            text: Some(salsa_ipc::ClipText::from("c")),
            html: None,
            png: None,
        })
    }

    /// Behind a copy being decided, the input before the next paste goes on, the copies waiting
    /// stay in their order, and the input behind a paste waits for it.
    #[test]
    fn behind_a_copy_only_the_input_before_a_paste_goes_on() {
        let mut q = Queue::default();
        for d in [copy(), key(), copy(), key(), paste(3), key(), copy()] {
            assert!(q.push(d));
        }
        assert!(q.holds_paste());
        let kind = |d: &Deferred| match d {
            Deferred::ToRemote { .. } => 'p',
            Deferred::Input { .. } => 'k',
            Deferred::FromRemote(_) => 'c',
        };
        assert_eq!(q.take_input().map(|d| kind(&d)), Some('k'));
        assert_eq!(q.take_input().map(|d| kind(&d)), Some('k'));
        // The key behind the paste waits.
        assert!(q.take_input().is_none());
        let rest: Vec<char> = std::iter::from_fn(|| q.pop()).map(|d| kind(&d)).collect();
        assert_eq!(rest, ['c', 'c', 'p', 'k', 'c']);
        assert!(!q.holds_paste() && q.is_empty());
        // No paste in the queue: every key goes on.
        assert!(q.push(copy()) && q.push(key()));
        assert!(!q.holds_paste());
        assert!(q.take_input().is_some() && q.take_input().is_none());
    }

    /// What waits behind a decision is bounded by its clipboard bytes as well as its count: the
    /// pastes of a person who keeps pasting while the webhook is slow don't pile up without end.
    #[test]
    fn the_queue_behind_a_decision_holds_a_bounded_content() {
        let big = MAX_CLIPBOARD_IMAGE as usize;
        let mut q = Queue::default();
        let mut taken = 0;
        while q.push(paste(big)) {
            taken += 1;
            assert!(taken <= DEFERRED_CLIP_BYTES / big, "past the byte bound");
        }
        assert_eq!(taken, DEFERRED_CLIP_BYTES / big);
        // Keys still wait (they hold no content), and a small paste in the room that is left.
        assert!(q.push(key()));
        assert!(q.push(paste(DEFERRED_CLIP_BYTES - taken * big)));
        assert!(!q.push(paste(1)));
        // Taking the first out makes its room again.
        assert!(matches!(q.pop(), Some(Deferred::ToRemote { .. })));
        assert!(q.push(paste(big)));
        assert!(!q.push(paste(1)));

        // The count's bound.
        let mut q = Queue::default();
        for _ in 0..DEFERRED_MAX {
            assert!(q.push(key()));
        }
        assert!(!q.push(key()));
        while q.pop().is_some() {}
        assert!(q.is_empty() && q.push(paste(big)));
    }
}
