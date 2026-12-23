//! The hub's side of a `lean` session's promotion for a joiner (PLAN §5.1,
//! `design/display-and-media.md` §3 and §7.3).
//!
//! - **Who may join:** a lean session admits joiners only when its host makes an `Epoch` when
//!   asked, in-channel or by an ARC reconnect, as the target's stored readiness says (`salsa rdp
//!   probe --epoch`; the session's [`crate::epochs::RdpEpochs::makes_epochs`]) and no `NewEpoch`
//!   of this session has been refused; and whose display stream `salsa frame` could draw (not a
//!   host's H.264 on a server with no decoder for it: `Spawn::frame_draws`). Any other is refused `lean_session`, with
//!   [`LEAN_REFUSED`].
//! - **Promotion:** the first joiner takes a place in the frame budget (none left: `at_capacity`)
//!   and the hub asks the supervisor for the session's display processes. Once they run, it asks
//!   the adapter for an `Epoch` (`NewEpoch`), and relays the display stream to `salsa frame` from
//!   that `Epoch` on: the session is `full` from there. The joiner is a V viewer: it waits for its
//!   rung's key frame, with a still of `salsa frame`'s first picture meanwhile. The
//!   opener stays on passthrough, and keeps a lean primary's rules (its replay bound, no lapse);
//!   its acks also wait for `salsa frame` once it trails by [`FRAME_RING`], as a `full` session's.
//! - **A failed promotion** (the processes didn't start, or the host refused or didn't answer the
//!   `Epoch`), or a display process that dies or breaks while promoted: each joiner hears
//!   `Closed{display_failed}`, and the session is lean again; the opener's goes on.
//! - **A lean launch**: a `full` target's session opened lean because the frame
//!   budget had no place (`[budget] lean_launch`) is promoted as any lean session is; its dev
//!   stats' `promotion.launched` is `at_capacity` (`class` for a lean target's).
//! - **Demotion:** once no joiner is attached for [`HOLD_DOWN`], the joiners' slots go, and the
//!   display processes stop, with no `Epoch`: the opener's stream never paused.
//!
//! [`FRAME_RING`]: super::epochs_hub::FRAME_RING

use super::*;
use crate::session::DisplayAnswer;

/// How long a promoted lean session keeps its display processes after its last joiner left: a
/// watcher's reload, or a dropped connection's resume, finds them still running.
pub(crate) const HOLD_DOWN: Duration = Duration::from_secs(10);

/// Why a lean session refuses a joiner: its host makes no `Epoch` when asked.
pub(crate) const LEAN_REFUSED: &str = "only its opener views this lean session: its host was never \
     asked for an Epoch (by `salsa rdp probe --epoch`), or refused one in this session, or sends \
     H.264 that this server has no decoder for, so no one else can join";

/// A lean session's promotion, as the dev stats' `promotion` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Promotion {
    /// Its adapter alone.
    #[default]
    Lean,
    /// Its display processes asked of the supervisor.
    Spawning,
    /// They run, and `salsa frame` waits for the `Epoch` asked of the adapter.
    Epoch,
    /// `salsa frame` runs from that `Epoch`: the session is `full`.
    Full,
}

impl Promotion {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Lean => "lean",
            Self::Spawning => "spawning",
            Self::Epoch => "epoch",
            Self::Full => "full",
        }
    }
}

/// A joiner's refusal: the `Error`'s code and message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refused {
    pub(crate) code: &'static str,
    pub(crate) message: Option<String>,
}

impl Refused {
    pub(crate) fn code(code: &'static str) -> Self {
        Self {
            code,
            message: None,
        }
    }

    /// `lean_session`, saying why.
    pub(crate) fn lean() -> Self {
        Self {
            code: "lean_session",
            message: Some(LEAN_REFUSED.into()),
        }
    }
}

/// A lean session's promotion state in its hub.
#[derive(Default)]
pub(crate) struct Promote {
    pub(crate) state: Promotion,
    /// The supervisor's answer, while the display processes are asked for.
    answer: Option<DisplayAnswer>,
    /// When the display processes stop, while no joiner is attached.
    pub(crate) hold_down: Option<Instant>,
    /// The frame budget a promotion takes its place in; `None` in tests that have none.
    pub(crate) ledger: Option<Arc<crate::budget::Ledger>>,
    /// Whether the session launched lean for want of a place in the frame budget, its target's
    /// class `full`.
    pub(crate) for_room: bool,
    /// Promotions to `full` and demotions, for the dev stats.
    promotions: u64,
    demotions: u64,
}

impl Promote {
    /// The display's answer, while one is asked for.
    pub(super) fn answer_mut(&mut self) -> &mut Option<DisplayAnswer> {
        &mut self.answer
    }
}

/// Completes with the display's answer, while one is asked for.
pub(super) async fn answered(
    answer: &mut Option<DisplayAnswer>,
) -> Result<crate::display::DisplayLink, String> {
    match answer {
        Some(rx) => rx
            .await
            .unwrap_or_else(|_| Err("the display request ended".into())),
        None => std::future::pending().await,
    }
}

impl HubTask {
    /// Whether a slot other than the opener's is attached.
    fn joiners_attached(&self) -> bool {
        self.slots
            .values()
            .any(|s| s.role != Role::Controller && s.conn.is_some())
    }

    /// Whether a lean session runs its display processes now (any but [`Promotion::Lean`]).
    pub(super) fn promoted(&self) -> bool {
        self.promote.state != Promotion::Lean
    }

    /// Whether the session is `full` now: not lean, or promoted from an `Epoch`.
    pub(super) fn full_now(&self) -> bool {
        !self.hub.lean || self.promote.state == Promotion::Full
    }

    /// A promoted lean session's acks wait for `salsa frame` too: it trails by [`FRAME_RING`] or
    /// more.
    ///
    /// [`FRAME_RING`]: super::epochs_hub::FRAME_RING
    pub(super) fn promoted_behind(&self, now: Instant) -> bool {
        self.promote.state == Promotion::Full
            && self.frame_lag(now) >= super::epochs_hub::FRAME_RING
    }

    /// A `Join` of a lean session: refused, or admitted, its promotion begun if it isn't.
    pub(super) fn promote_for_join(&mut self) -> Result<(), Refused> {
        if !self.hub.promotable || !self.hub.frame_draws || self.epochs.incapable() {
            return Err(Refused::lean());
        }
        self.promote.hold_down = None;
        if self.promoted() {
            return Ok(());
        }
        let place = match self.promote.ledger.as_ref() {
            Some(ledger) => match ledger.admit(self.hub.owner()) {
                Ok(place) => Some(place),
                Err(refused) => {
                    return Err(Refused {
                        code: "at_capacity",
                        message: Some(format!("{}; try again later", refused.message())),
                    });
                }
            },
            None => None,
        };
        self.budget = place;
        tracing::info!("a joiner promotes the lean session: its display processes start");
        self.promote.answer = Some(self.session.request_display(self.broker_may_encode()));
        self.promote.state = Promotion::Spawning;
        Ok(())
    }

    /// The supervisor's answer to a promotion: the display processes run, and the adapter is asked
    /// for the `Epoch` `salsa frame` starts at; or the promotion failed.
    pub(super) async fn display_answered(
        &mut self,
        answer: Result<crate::display::DisplayLink, String>,
    ) {
        self.promote.answer = None;
        let link = match answer {
            Ok(link) => link,
            Err(e) => {
                tracing::warn!(error = %e, "the lean session's display processes didn't start");
                self.promotion_failed().await;
                return;
            }
        };
        if self.promote.state != Promotion::Spawning {
            // Demoted meanwhile.
            drop(link.stop());
            return;
        }
        if let Some(place) = &self.budget {
            place.name(&self.session.id, link.encoder);
        }
        self.session.display = Some(link);
        self.encoder_changed();
        self.promote.state = Promotion::Epoch;
        tracing::info!("the lean session's display processes run; asking for an Epoch");
        self.epochs.asked(Instant::now());
        self.session.send(ToAdapter::NewEpoch).await;
        self.update_hold_down();
        self.update_rungs();
    }

    /// The part of an adapter's batch `salsa frame` gets: all of it but while a promotion waits
    /// for its `Epoch`, when nothing before that `Epoch` goes, and none if the batch has none.
    pub(super) fn frame_from<'a>(&mut self, batch: &'a [DisplayOut]) -> Option<&'a [DisplayOut]> {
        if self.promote.state != Promotion::Epoch {
            return Some(batch);
        }
        let at = batch
            .iter()
            .position(|m| m.channel == DISPLAY && is_epoch(&m.message))?;
        tracing::info!("salsa frame starts at the Epoch: the lean session is full");
        self.promote.state = Promotion::Full;
        self.promote.promotions += 1;
        Some(&batch[at..])
    }

    /// The adapter's answer to the promotion's `NewEpoch`, or its timeout: a refusal fails it.
    pub(super) async fn promotion_epoch(&mut self, started: bool) {
        if started || self.promote.state != Promotion::Epoch {
            return;
        }
        tracing::warn!("the host made no Epoch for the lean session's promotion");
        self.promotion_failed().await;
    }

    /// A promoted lean session's display process died or broke: its promotion fails, and the
    /// opener's session goes on. One of a display stopped before (its last word, sent as it was
    /// stopped) is no one's.
    pub(super) async fn lean_display_failed(&mut self, process: ProcessKind, detail: &str) {
        if !self.promoted() {
            tracing::info!(process = process.name(), %detail, "a stopped display's failure");
            return;
        }
        tracing::warn!(process = process.name(), %detail, "the lean session's display failed");
        self.promotion_failed().await;
    }

    /// Its joiners' slots: every slot but the opener's.
    fn joiner_ids(&self) -> Vec<String> {
        self.slots
            .iter()
            .filter(|(_, s)| s.role != Role::Controller)
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// The promotion failed: each joiner hears `Closed{display_failed}`, and the session is lean
    /// again.
    async fn promotion_failed(&mut self) {
        for id in self.joiner_ids() {
            if let Some(Slot {
                conn: Some((_, link)),
                ..
            }) = self.remove_slot(id).await
            {
                let _ = link
                    .events
                    .send(ConnEvent::Closed(closed_with(CloseReason::DisplayFailed)));
            }
        }
        self.stop_display();
        self.pace_acks().await;
    }

    /// The display processes stop, and the session is lean again: its V state and its place in
    /// the frame budget go.
    fn stop_display(&mut self) {
        if self.promote.state == Promotion::Full {
            self.promote.demotions += 1;
        }
        self.session.stop_display();
        self.promote.state = Promotion::Lean;
        self.promote.hold_down = None;
        self.budget = None;
        self.budget_reported = (None, None);
        self.budget_planned = None;
        self.video = Video::default();
        self.frame_pending.clear();
        self.frame_done = 0;
    }

    /// Starts the hold-down while a promoted lean session has no joiner attached, and stops it
    /// when one is.
    pub(super) fn update_hold_down(&mut self) {
        if !self.hub.lean || !self.promoted() || self.joiners_attached() {
            self.promote.hold_down = None;
        } else if self.promote.hold_down.is_none() {
            tracing::info!("the lean session's last joiner left; demoting in {HOLD_DOWN:?}");
            self.promote.hold_down = Some(Instant::now() + HOLD_DOWN);
        }
    }

    /// The hold-down ran out: the joiners' slots go, and the display processes stop, with no
    /// `Epoch`.
    pub(super) async fn demote(&mut self) {
        self.promote.hold_down = None;
        if !self.promoted() || self.joiners_attached() {
            return;
        }
        tracing::info!("no joiner for {HOLD_DOWN:?}: the lean session's display processes stop");
        for id in self.joiner_ids() {
            self.remove_slot(id).await;
        }
        self.stop_display();
        self.pace_acks().await;
    }

    /// `salsa frame`'s first picture since the promotion: each V joiner waiting for its key frame
    /// is owed a still of it first (join masking).
    pub(super) fn first_picture(&mut self) {
        if !self.hub.lean {
            return;
        }
        let waiting: Vec<String> = self
            .slots
            .iter()
            .filter(|(_, s)| s.v() && s.awaits_key && s.owes_still.is_none() && s.conn.is_some())
            .map(|(id, _)| id.clone())
            .collect();
        for id in waiting {
            self.went_awaiting(&id, salsa_proto::video::StillReason::Join);
        }
        self.update_rungs();
    }

    /// The dev stats' `promotion`: its state, and its counts.
    pub(super) fn promotion_json(&self) -> serde_json::Value {
        if !self.hub.lean {
            return serde_json::Value::Null;
        }
        serde_json::json!({
            "state": self.promote.state.as_str(),
            "promotable": self.hub.promotable,
            // Why it is lean: its target's class, or a full frame budget at its launch.
            "launched": if self.promote.for_room { "at_capacity" } else { "class" },
            "promotions": self.promote.promotions,
            "demotions": self.promote.demotions,
            "hold_down": self.promote.hold_down.is_some(),
        })
    }
}
