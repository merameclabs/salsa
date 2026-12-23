//! The hub's side of a display process restart (`design/display-and-media.md` §3, "Overload and
//! failure"): a `full` desktop's `salsa frame` or `salsa encode` that dies or breaks (or the GPU
//! broker that encodes it) no longer ends its session. Both display processes start again, and
//! `salsa frame` runs from the next `Epoch`.
//!
//! - **Who restarts:** a person's or an agent's `full` desktop, once opened, whose host makes an
//!   `Epoch` when asked: a VNC desktop (its `Epoch` is a full update request's refresh), or an rdp
//!   one whose target makes one, in-channel or by an ARC reconnect (every Windows Server)
//!   ([`crate::epochs::RdpEpochs::makes_epochs`], and no `NewEpoch` of the session refused). Any
//!   other (an rdp host never asked for an `Epoch`) ends `Closed{display_failed}`, as before. A
//!   lean session's promotion fails instead (`promote_hub`).
//! - **The restart:** the display's other process is killed at once (their picture socket is
//!   broken), and once both are reaped the supervisor starts a new pair (the GPU broker's encoder
//!   if it takes it, else its own `salsa encode`). The adapter is asked for an `Epoch`
//!   (`NewEpoch`), and the display stream goes to the new `salsa frame` from that `Epoch` on.
//! - **Meanwhile the adapter paces by egress:** the frames no `salsa frame` takes count as
//!   composed for the acks ([`Restart::skipped`]), and the frame queue's backpressure is cleared.
//!   Each V slot waits for its rung's next key frame, which the new `salsa encode` makes after its
//!   `Config`; its access units are numbered on from the last one sent ([`Restart::base`]), so a
//!   viewer's stream keeps rule 3 (increasing numbers). An agent's observations and tile queries
//!   wait, and go to the new `salsa frame` with those it never answered once it has composed its
//!   first picture.
//! - **A display that keeps failing** ends the session `display_failed`: more than
//!   [`MAX_RESTARTS`] failures in [`RESTART_WINDOW`] (a `salsa frame` that its input kills, or one
//!   over its cgroup's memory), new processes that don't start, or a host that refuses the
//!   `Epoch` or doesn't answer it in 10 s.
//! - **Detaching `salsa frame`** (D6, `design/display-and-media.md` §3): in a session that may
//!   restart, a `salsa frame` a second behind a visible passthrough primary ([`FRAME_RING`]) is
//!   detached rather than let it pace the acks again: its display stops as a failed one's does,
//!   and a new pair waits for the next `Epoch` the forced `Epoch`s' budget allows (or the host's
//!   own), or asks for one at once when no visible passthrough primary drives any more
//!   (`epoch_rules`). Meanwhile the primary alone paces, the V viewers keep their last picture, and an
//!   agent's queries wait. A detach isn't a failure: it doesn't count towards [`MAX_RESTARTS`].
//!   Where no `Epoch` can come, `salsa frame` paces the acks again instead (`Pacing::Both`).
//!
//! [`FRAME_RING`]: super::epochs_hub::FRAME_RING

use std::collections::VecDeque;

use super::primary_hub::Pacing;
use super::*;

/// At most this many restarts in [`RESTART_WINDOW`]: the next failure ends the session.
pub(crate) const MAX_RESTARTS: usize = 3;
/// The window [`MAX_RESTARTS`] counts in.
pub(crate) const RESTART_WINDOW: Duration = Duration::from_secs(60);

/// Where a restart is, as the dev stats' `restart.state` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Restarting {
    /// No restart: the display runs, or none ever failed.
    #[default]
    No,
    /// New display processes are asked of the supervisor.
    Spawning,
    /// They run, and `salsa frame` waits for the `Epoch` asked of the adapter.
    Epoch,
    /// `salsa frame` runs from that `Epoch`, and hasn't composed a picture yet: the agent's
    /// queries wait.
    Composing,
}

impl Restarting {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::No => "none",
            Self::Spawning => "spawning",
            Self::Epoch => "epoch",
            Self::Composing => "composing",
        }
    }
}

/// A full desktop's display restarts in its hub.
#[derive(Default)]
pub(crate) struct Restart {
    pub(crate) state: Restarting,
    /// The supervisor's answer, while new display processes are asked for.
    answer: Option<crate::session::DisplayAnswer>,
    /// When they may be asked for, while the node's resyncs hold the restart back.
    pub(crate) due: Option<Instant>,
    /// When each restart of the last [`RESTART_WINDOW`] began.
    recent: VecDeque<Instant>,
    /// Restarts in the session, for the dev stats.
    pub(crate) restarts: u64,
    /// The newest `FrameEnd` the adapter sent that no `salsa frame` took: the acks count it as
    /// composed (the adapter paces by egress meanwhile).
    pub(crate) skipped: u64,
    /// What the new `salsa encode`'s access unit numbers are added to: the last one the viewers
    /// had when the display failed.
    pub(crate) base: u64,
    /// This one is a detach: its `Epoch` is a forced one, within their budget, or the host's own.
    pub(crate) detached: bool,
    /// Detaches in the session, for the dev stats.
    pub(crate) detaches: u64,
}

impl Restart {
    /// The display's answer, while one is asked for.
    pub(super) fn answer_mut(&mut self) -> &mut Option<crate::session::DisplayAnswer> {
        &mut self.answer
    }

    /// Whether a restart is under way: no `salsa frame` composes the stream yet.
    pub(crate) fn going(&self) -> bool {
        self.state != Restarting::No
    }

    /// Whether `salsa frame` gets nothing yet: no display, or one waiting for its `Epoch`.
    pub(crate) fn before_epoch(&self) -> bool {
        matches!(self.state, Restarting::Spawning | Restarting::Epoch)
    }

    /// A detached `salsa frame`'s new display waits for an `Epoch` it may ask for.
    pub(crate) fn detached_waits(&self) -> bool {
        self.detached && self.state == Restarting::Epoch
    }

    /// One more restart at `now`, if the bound allows it.
    pub(super) fn admit(&mut self, now: Instant) -> bool {
        while self
            .recent
            .front()
            .is_some_and(|&t| now.saturating_duration_since(t) >= RESTART_WINDOW)
        {
            self.recent.pop_front();
        }
        if self.recent.len() >= MAX_RESTARTS {
            return false;
        }
        self.recent.push_back(now);
        self.restarts += 1;
        true
    }
}

impl HubTask {
    /// Whether this session's display may restart: a full desktop, opened, whose host makes an
    /// `Epoch` when asked.
    pub(super) fn restartable(&self) -> bool {
        if !self.desktop || self.hub.lean || !self.session.opened {
            return false;
        }
        if !self.hub.rdp {
            return true;
        }
        !self.legacy && self.epochs_mode.makes_epochs() && !self.epochs.incapable()
    }

    /// A full desktop's display process died or broke: its display restarts if it may, and
    /// `false` if the session must end `display_failed`.
    pub(super) async fn display_restart(&mut self, process: ProcessKind, detail: &str) -> bool {
        if !self.restartable() {
            return false;
        }
        if !self.restart.admit(Instant::now()) {
            tracing::error!(
                process = process.name(),
                %detail,
                "the session's display failed {MAX_RESTARTS} times in {RESTART_WINDOW:?}; it \
                 isn't restarted again"
            );
            return false;
        }
        tracing::warn!(
            process = process.name(),
            %detail,
            restarts = self.restart.restarts,
            "the session's display restarts"
        );
        // A failure while a detach waits asks for its `Epoch` at once.
        self.restart.detached = false;
        self.display_starts_again().await;
        true
    }

    /// Detaches `salsa frame` while it is a second or more behind a visible passthrough primary,
    /// in a session whose display may restart (D6): a new display waits for the next budgeted
    /// `Epoch`, and the primary alone paces the acks meanwhile.
    pub(super) async fn detach_behind(&mut self) {
        if self.pacing() != Pacing::Both || self.restart.going() || !self.restartable() {
            return;
        }
        tracing::warn!(
            lag = ?self.frame_lag(Instant::now()),
            "salsa frame is a second behind the passthrough primary: it detaches until the next Epoch"
        );
        self.audit_sample(AuditSample::Stopped).await;
        self.restart.detached = true;
        self.restart.detaches += 1;
        self.display_starts_again().await;
    }

    /// When [`Self::detach_behind`] would next detach `salsa frame` with no event before it: the
    /// moment its oldest uncomposed frame is a second old, while the primary alone paces.
    pub(super) fn detach_due(&self) -> Option<Instant> {
        if self.pacing() != Pacing::Primary || self.restart.going() || !self.restartable() {
            return None;
        }
        let &(_, at) = self.frame_pending.front()?;
        Some(at + super::epochs_hub::FRAME_RING)
    }

    /// Tells each pictured page (V or stills) whose picture paused or came back since it was
    /// last told: a `Notice` of kind `picture`, `blocked` while no `salsa frame` composes (it is
    /// detached, or restarts) and `allowed` once one does. A page that attaches meanwhile is told
    /// at its attach; a passthrough primary's picture never pauses.
    pub(super) async fn tell_picture(&mut self) {
        if !self.desktop {
            return;
        }
        let paused = self.restart.going();
        let due: Vec<(String, bool)> = self
            .slots
            .iter()
            .filter_map(|(id, s)| {
                let now = paused && s.conn.is_some() && s.pictured();
                (now != s.picture_paused).then(|| (id.clone(), now))
            })
            .collect();
        for (id, now) in due {
            let slot = self.slots.get_mut(&id).expect("listed");
            slot.picture_paused = now;
            // A page that left was told nothing it keeps.
            if slot.conn.is_none() {
                continue;
            }
            let action = if now {
                NoticeAction::Blocked
            } else {
                NoticeAction::Allowed
            };
            let payload = InputMessage::Notice(terminal::Notice {
                kind: "picture".into(),
                action,
                count: 1,
                detail: None,
            })
            .encode();
            self.send_desktop(&id, vec![(INPUT, payload)]).await;
        }
    }

    /// The display stops, and new processes are asked for; the adapter paces by egress until the
    /// new `salsa frame` composes: nothing waits for it.
    async fn display_starts_again(&mut self) {
        let congested = self
            .session
            .display
            .as_ref()
            .is_some_and(|d| d.frame_queue.congested());
        self.session.kill_display();
        if congested {
            self.frame_backpressure(0).await;
        }
        self.frame_pending.clear();
        self.video_restarts();
        self.restart.state = Restarting::Spawning;
        self.ask_display();
        self.pace_acks().await;
    }

    /// Asks the supervisor for the display's new processes once the node's resyncs allow it
    /// (storm control: the `Epoch` they start at, and their rungs' key frames, are a resync);
    /// until then, the restart waits for the moment the bucket says ([`Restart::due`]).
    pub(super) fn ask_display(&mut self) {
        let held = self.resyncs().and_then(|b| b.take(Instant::now()).err());
        self.restart.due = held;
        if held.is_none() {
            self.restart.answer = Some(self.session.request_display(self.broker_may_encode()));
        }
    }

    /// The node's resyncs' bucket: a desktop's with a place in the frame budget.
    pub(super) fn resyncs(&self) -> Option<&crate::resync::Bucket> {
        self.budget.as_ref().map(|p| &p.ledger.resyncs)
    }

    /// An adopted desktop's display (edge-restart survival, [`super::kept`]): the dead edge's
    /// went with it, so new processes are asked for as at a restart, and `salsa frame` starts at
    /// the `Epoch` asked once they run: each V viewer resumes from a key frame. Whatever the dead
    /// edge held the adapter back by (its frame queue) holds it no more.
    pub(crate) async fn display_adopted(&mut self) {
        self.frame_backpressure(0).await;
        self.video_restarts();
        self.restart.state = Restarting::Spawning;
        self.ask_display();
        self.pace_acks().await;
    }

    /// The V state a new `salsa encode` starts from: its rungs unstarted, its numbers on from the
    /// last access unit sent, and every V slot waiting for its rung's next key frame (no masking
    /// still: its picture stays on the page meanwhile).
    fn video_restarts(&mut self) {
        self.restart.base = self.video.last_frame;
        self.video.rungs = Default::default();
        self.video.notes.clear();
        self.video.stills.in_flight = None;
        for slot in self.slots.values_mut() {
            if slot.v() {
                slot.awaits_key = true;
                slot.behind = false;
                slot.owes_still = None;
            }
        }
    }

    /// The supervisor's answer to a restart: the adapter is asked for the `Epoch` the new `salsa
    /// frame` starts at; or the session ends `display_failed`.
    pub(super) async fn restart_answered(
        &mut self,
        answer: Result<crate::display::DisplayLink, String>,
    ) {
        self.restart.answer = None;
        let link = match answer {
            Ok(link) => link,
            Err(e) => {
                tracing::error!(error = %e, "the session's display processes didn't start again");
                self.restart_failed();
                return;
            }
        };
        if let Some(place) = &self.budget {
            place.name(&self.session.id, link.encoder);
        }
        tracing::info!(
            encoder = link.encoder.name(),
            detached = self.restart.detached,
            "the session's display processes run again; they wait for an Epoch"
        );
        self.session.display = Some(link);
        self.encoder_changed();
        self.frame_records_start();
        self.restart.state = Restarting::Epoch;
        // A detach's `Epoch` waits for the forced `Epoch`s' rules (`epoch_rules`).
        if !self.restart.detached {
            self.epochs.asked(Instant::now());
            self.session.send(ToAdapter::NewEpoch).await;
        }
        self.update_rungs();
    }

    /// The adapter's answer to the restart's `NewEpoch`, or its timeout: a refusal ends the
    /// session.
    pub(super) fn restart_epoch(&mut self, started: bool) {
        if started || self.restart.state != Restarting::Epoch {
            return;
        }
        tracing::error!("the host made no Epoch for the session's display restart");
        self.restart_failed();
    }

    /// The restart failed: the run loop ends the session `display_failed`, as a display failure
    /// did before.
    fn restart_failed(&mut self) {
        self.restart.state = Restarting::No;
        self.restart.detached = false;
        if self.end.is_none() {
            self.end = Some(Some(closed_with(CloseReason::DisplayFailed)));
        }
    }

    /// A batch while the restart waits for its `Epoch`: the part from the `Epoch` on goes to the
    /// new `salsa frame` (`None` if the batch has none).
    pub(super) fn restart_from<'a>(&mut self, batch: &'a [DisplayOut]) -> Option<&'a [DisplayOut]> {
        if self.restart.state != Restarting::Epoch {
            return None;
        }
        let at = batch
            .iter()
            .position(|m| m.channel == DISPLAY && is_epoch(&m.message))?;
        tracing::info!("the restarted salsa frame starts at the Epoch");
        self.restart.state = Restarting::Composing;
        Some(&batch[at..])
    }

    /// Frames no `salsa frame` takes, while a restart waits: the acks count them composed.
    pub(super) async fn restart_skipped(&mut self, frame_ends: &[u64]) {
        let Some(&newest) = frame_ends.iter().max() else {
            return;
        };
        if newest > self.restart.skipped {
            self.restart.skipped = newest;
            self.pace_acks().await;
        }
    }

    /// The restarted `salsa frame` composed its first picture: the restart is done, and the
    /// agent's queries it never answered, and those that waited, go to it.
    pub(super) fn restart_composed(&mut self) {
        if self.restart.state != Restarting::Composing {
            return;
        }
        tracing::info!("the restarted salsa frame composed its first picture");
        self.restart.state = Restarting::No;
        self.restart.detached = false;
        let Some(display) = &self.session.display else {
            return;
        };
        let mut asked: Vec<_> = self.frame_asked.iter().collect();
        asked.sort_by_key(|(id, _)| **id);
        for (_, m) in asked {
            display.frame(m.clone());
        }
    }

    /// An access unit's number for the viewers: on from the last one before the restarts.
    pub(super) fn renumbered(&self, frame: u64) -> u64 {
        self.restart.base.saturating_add(frame)
    }

    /// The dev stats' `restart`: its state, and the session's restarts.
    pub(super) fn restart_json(&self) -> serde_json::Value {
        if !self.desktop || self.hub.lean {
            return serde_json::Value::Null;
        }
        serde_json::json!({
            "state": self.restart.state.as_str(),
            "restarts": self.restart.restarts,
            "restartable": self.restartable(),
            "detached": self.restart.detached,
            "detaches": self.restart.detaches,
        })
    }
}
