//! A `lean` primary's own `Epoch`s (PLAN §5.1,
//! `design/display-and-media.md` §7.3). A lean session has no `salsa frame` to fall back to V on,
//! so where its page's picture is gone it starts the passthrough stream again at an `Epoch`, asked
//! of the adapter (`NewEpoch`), when its host makes one, in-channel or by an ARC reconnect (the
//! target's stored readiness, as for a joiner's promotion:
//! [`crate::epochs::RdpEpochs::makes_epochs`]) and no `NewEpoch` of this session was refused:
//!
//! - **A lost picture** (`Lost`): the primary's stream starts again, its replay buffer and pacer
//!   new, from that `Epoch` as its message 1; the page counts from it too.
//! - **Past the replay bound, detached:** the primary lapses, as a `full` one does: its replay
//!   buffer goes, and the target is told to stop drawing.
//! - **A resume that can't continue** (it lapsed, or the page has no picture: no `display_seq`):
//!   the resume is answered without a `display_seq`, and the stream starts again in the same
//!   way, the target drawing again.
//! - **Back from away in a Video session:** the page closed its H.264 decoders while away,
//!   and draws again from the next `Epoch`. The stream goes on, numbered as before,
//!   from that `Epoch`.
//!
//! Until the `Epoch` comes, nothing of the display stream reaches the page, and its frames count
//! as delivered for the acks: no one draws them. A host that refuses the `Epoch`, or doesn't
//! answer, ends the session `display_lost`, as a lean primary's lost picture did before; so does
//! a lost picture where the host was never asked for an `Epoch`, and a resume that can't continue
//! is refused `lean_session` there.

use super::*;

impl HubTask {
    /// Whether a lean session's primary can start its stream again at an `Epoch`: its host makes
    /// one (in-channel or by ARC), and no `NewEpoch` of the session was refused.
    pub(super) fn lean_epochs(&self) -> bool {
        self.hub.lean && self.hub.promotable && !self.epochs.incapable()
    }

    /// The lean primary's slot `id` gets nothing of the display stream until the next `Epoch`,
    /// which is asked of the adapter unless a `NewEpoch` already waits for its answer (its
    /// `Epoch` serves both). With `restart`, its stream starts again there: a new replay buffer
    /// and pacer, which keep only whether the target's output is suppressed.
    pub(super) async fn lean_epoch_for(&mut self, id: &str, restart: bool) {
        let Some(slot) = self.slots.get_mut(id) else {
            return;
        };
        if restart {
            let suppressed = slot.primary.as_ref().is_some_and(|p| p.suppressed);
            let mut primary = Primary::new();
            primary.suppressed = suppressed;
            slot.primary = Some(Box::new(primary));
        }
        slot.awaits_epoch = true;
        tracing::info!(viewer = %id, restart, "the lean primary waits for an Epoch of its own");
        self.ask_lean_epoch().await;
    }

    /// Asks the adapter for an `Epoch` while the lean primary waits for one and no `NewEpoch`
    /// waits for its answer: after an answer too, whose `Epoch` came before the primary waited.
    pub(super) async fn ask_lean_epoch(&mut self) {
        let waits = self.hub.lean && self.primary_slot().is_some_and(|s| s.awaits_epoch);
        if !waits || self.epochs.asking() {
            return;
        }
        self.epochs.asked(Instant::now());
        self.session.send(ToAdapter::NewEpoch).await;
    }

    /// The lean primary's slot `id` is back from away (its `Visibility`, or a resume that
    /// continues): in a Video session the page closed its H.264 decoders, and draws again from
    /// an `Epoch`; where none can come, the session ends `display_lost`.
    pub(super) async fn lean_back(&mut self, id: &str) {
        if self.profile != Some(GfxProfile::Video) {
            return;
        }
        if self.lean_epochs() {
            self.lean_epoch_for(id, false).await;
        } else {
            tracing::info!(viewer = %id, "the lean Video primary is back, and its host makes no Epoch");
            self.end_with(Some(closed_with(CloseReason::DisplayLost)), None);
        }
    }

    /// The adapter refused a `NewEpoch`, or didn't answer one: a lean primary that waits for its
    /// `Epoch` never gets one, and the session ends `display_lost`.
    pub(super) fn lean_epoch_refused(&mut self) {
        if !self.hub.lean || !self.primary_slot().is_some_and(|s| s.awaits_epoch) {
            return;
        }
        tracing::warn!("the host made no Epoch for the lean primary; ending the session");
        self.end_with(Some(closed_with(CloseReason::DisplayLost)), None);
    }
}
