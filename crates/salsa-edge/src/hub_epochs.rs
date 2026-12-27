//! The hub's side of `Epoch`s: a `full` primary's return to passthrough at an `Epoch`,
//! forced `Epoch`s within their budget ([`crate::epochs`] keeps the rules), and
//! `salsa frame`'s lag, past a second of which it is detached, or paces the acks again where it
//! can't be (`hub_restart`). A primary on V for its link returns only once the link
//! has been healthy for 30 s ([`crate::degraded`]).

use super::*;

/// `salsa frame` may trail a visible passthrough primary's egress by this much before it is
/// detached, or paces the acks again where it can't be (D6).
pub(crate) const FRAME_RING: Duration = Duration::from_millis(1000);

/// The most `FrameEnd`s relayed to `salsa frame` and not yet composed that the lag remembers. The
/// target's flow control stops it long before: the acks wait once the lag reaches a second.
const MAX_PENDING: usize = 65_536;

impl HubTask {
    /// The *returning primary*: in a `full` rdp session, the full primary's slot
    /// (a person's opener, or the lease holder of an agent's desktop) while its last `Open`,
    /// `Join` or `Resume` asked for passthrough, it is attached and visible, and it is on V; never
    /// a legacy host's or one that sent RemoteFX (`framed_only`), nor one on V for its link until the link recovered ([`crate::degraded`]).
    /// Joiners, other watchers and slots that asked for `v` or `rects` never return. In a
    /// person's vnc session, the opener alike, while its V link is a LAN's (Tight's JPEG,
    /// [`super::hub_link`]).
    pub(super) fn returning_id(&self) -> Option<String> {
        if self.degraded.is_some_and(|d| !d.recovered(Instant::now())) {
            return None;
        }
        self.would_return()
    }

    /// [`Self::returning_id`] but for the link's hysteresis: the slot whose link's health counts.
    fn would_return(&self) -> Option<String> {
        // A legacy host's opener stays on V, as does one whose host sent RemoteFX: no browser
        // draws them.
        if !self.desktop || self.hub.lean || self.framed_only {
            return None;
        }
        if !self.hub.rdp && (self.agent.is_some() || !self.lan_on_v()) {
            return None;
        }
        self.session.display.as_ref()?;
        self.slots
            .iter()
            .find(|(_, s)| {
                self.full_primary(s)
                    && s.asked == Egress::Passthrough
                    // One whose link wasn't near at its open stays on V until it is a LAN's.
                    && (!s.far || self.lan_on_v())
                    && s.conn.is_some()
                    && s.visibility == Visibility::Visible
                    && s.v()
            })
            .map(|(id, _)| id.clone())
    }

    /// A lease hand-over on an agent's rdp desktop (agent → person, person → person, person →
    /// agent), as the hub's `LeaseChanged` finds it: a V → passthrough transition
    /// (`display-and-media.md` §7.3). `holder`'s slot is
    /// the desktop's full primary from here: on the native rung while it is on V, and returning to
    /// passthrough at the hand-over's `Epoch` if its page asked for it. The slot that held the
    /// lease before is a watcher again: over V, on the watch rung. A V slot that changes rung
    /// starts on it from a still and a key frame.
    pub(super) async fn hand_over(&mut self, holder: Option<&str>) {
        if !self.desktop || !self.hub.rdp || self.agent.is_none() {
            return;
        }
        // A live view never holds the lease.
        let holder = holder.filter(|id| self.slots.get(*id).is_some_and(|s| !s.live));
        let was = self
            .slots
            .iter()
            .find(|(_, s)| s.holds)
            .map(|(id, _)| id.clone());
        if was.as_deref() == holder {
            return;
        }
        if let Some(id) = &was {
            let slot = self.slots.get_mut(id).expect("found");
            slot.holds = false;
            if slot.primary.is_some() {
                tracing::info!(viewer = %id, "the lease's holder left it: passthrough to V");
                self.continue_over_v(id).await;
            } else if slot.conn.is_some() && slot.v() {
                self.went_awaiting(id, salsa_proto::video::StillReason::Join);
            }
        }
        if let Some(id) = holder {
            let slot = self.slots.get_mut(id).expect("found");
            slot.holds = true;
            if slot.conn.is_some() && slot.v() {
                self.went_awaiting(id, salsa_proto::video::StillReason::Join);
            }
            // The hand-over's `Epoch` is a natural one (§7.3): the forced `Epoch`s' time and
            // bytes rules don't hold it back.
            self.epochs.handed_over();
        }
    }

    /// Before the hub routes a batch: its channel-16 bytes count for the budget, and at an
    /// `Epoch` (forced or natural) the returning primary switches to passthrough, so that the
    /// `Epoch` is its first message after the last V message it got.
    pub(super) fn before_route(&mut self, batch: &[DisplayOut], read_at: Instant) {
        let mut epoch = false;
        for m in batch.iter().filter(|m| m.channel == DISPLAY) {
            let ty = display_type(&m.message);
            let is_epoch = ty == Some(salsa_proto::display::msg_type::EPOCH);
            let frame_end = ty == Some(salsa_proto::display::msg_type::FRAME_END);
            epoch |= is_epoch;
            self.epochs
                .message(read_at, m.message.len() as u64, is_epoch, frame_end);
            self.demand.push(read_at, m.message.len() as u64);
        }
        if !epoch {
            return;
        }
        let Some(id) = self.returning_id() else {
            return;
        };
        let slot = self.slots.get_mut(&id).expect("found");
        tracing::info!(viewer = %id, "the opener returns to passthrough at an Epoch");
        // A new stream: its replay buffer and pacer start at this `Epoch`, message 1. No channel
        // 17 goes to it from here.
        slot.primary = Some(Box::new(Primary::new()));
        slot.egress = Egress::Passthrough;
        slot.awaits_epoch = true;
        slot.awaits_key = false;
        slot.behind = false;
        slot.owes_still = None;
        self.epochs.set_returning(read_at, false);
        self.degraded = None;
        // The native rung loses its slot: it is held, and stops in time.
        self.update_rungs();
    }

    /// After each event, command or wake: an unanswered `NewEpoch` times out, and a forced
    /// `Epoch` is asked for when the rules allow one. No client message forces one: a
    /// visibility change or a `Lost` can only make a primary returning, which the rules bound.
    pub(super) async fn epoch_rules(&mut self) {
        let now = Instant::now();
        if self.epochs.answer_timed_out(now) {
            tracing::info!("no answer to a NewEpoch in 10 s: the host doesn't reset in-channel");
            // A lean session's promotion waited for it, a display
            // restart, or a lean primary.
            self.promotion_epoch(false).await;
            self.restart_epoch(false);
            self.lean_epoch_refused();
        }
        self.look_at_link(now);
        let returning = self.returning_id();
        // A detached salsa frame waits for an Epoch as a returning primary does (D6).
        let detached = self.restart.detached_waits();
        // But the forced Epochs' budget spares a passthrough primary's picture: once none drives
        // (it left, its page is hidden, or it is on V like every other viewer), the detach's
        // Epoch is asked at once, as a crash restart's is.
        if detached && self.pacing() != super::primary_hub::Pacing::Primary && !self.epochs.asking()
        {
            tracing::info!("no passthrough primary drives: the detached salsa frame's Epoch now");
            self.epochs.asked(now);
            self.session.send(ToAdapter::NewEpoch).await;
        }
        self.epochs
            .set_returning(now, returning.is_some() || detached);
        // V first: the key frame its V stream starts at has been sent it. A detached salsa
        // frame's display makes none before its Epoch.
        let keyed = match &returning {
            _ if detached => true,
            Some(id) => !self.slots[id].awaits_key,
            None => return,
        };
        if self.epochs.may_force(now, keyed) {
            tracing::info!(
                viewer = ?returning,
                detached,
                "a forced Epoch for the returning primary or the detached salsa frame"
            );
            self.epochs.asked(now);
            self.session.send(ToAdapter::NewEpoch).await;
        }
    }

    /// When the run loop next needs to look at the forced-`Epoch` rules, or at `salsa frame`'s
    /// lag (D6), without an event.
    pub(super) fn epochs_due(&self) -> Option<Instant> {
        let now = Instant::now();
        self.epochs
            .due(now)
            .into_iter()
            .chain(self.epochs.answer_due())
            .chain(self.degraded.map(|d| d.due(now)).filter(|&t| t > now))
            .chain(self.detach_due())
            .min()
    }

    /// A primary on V for its link: whether the link is healthy at `now` ([`crate::degraded`]).
    /// It counts only while the opener would return but for it: attached, visible, on V.
    fn look_at_link(&mut self, now: Instant) {
        if self.degraded.is_none() {
            return;
        }
        let healthy = self.link_health(now).iter().all(|&(_, ok)| ok);
        if let Some(d) = &mut self.degraded {
            d.look(now, healthy);
        }
    }

    /// The link's health's parts at `now`, each named, for the look and the dev stats: the
    /// opener would return but for its link, V's rate control shows no queue, and its target
    /// carries the display stream's demand.
    fn link_health(&self, now: Instant) -> [(&'static str, bool); 3] {
        let rate = self.video.rate.as_ref();
        [
            ("returns", self.would_return().is_some()),
            ("no_queue", rate.is_some_and(|r| !r.queued(now))),
            (
                "carries",
                rate.is_some_and(|r| u64::from(r.target()) >= self.demand.bps(now)),
            ),
        ]
    }

    /// The dev stats' `video.degraded`: the times a link sent the opener to V and when it last
    /// did (`last_ms`, in `video.epochs`' times: ms since the session opened), the display
    /// stream's demand, and, while it is on V for its link, since when, how long the link has
    /// been healthy, and its health's parts now (`health`: `returns`, `no_queue`, `carries`).
    pub(super) fn degraded_json(&self, now: Instant) -> serde_json::Value {
        let mut json = serde_json::json!({
            "count": self.link_v,
            "last_ms": self.link_v_at.map(|at| self.epochs.ms(at)),
            "demand_kbps": self.demand.bps(now) / 1000,
            "since_ms": null,
            "healthy_ms": null,
        });
        if let (Some(d), serde_json::Value::Object(map)) = (&self.degraded, &mut json)
            && let serde_json::Value::Object(times) = d.json(now)
        {
            map.extend(times);
            let health: serde_json::Map<_, _> = self
                .link_health(now)
                .into_iter()
                .map(|(name, ok)| (name.to_owned(), ok.into()))
                .collect();
            map.insert("health".into(), health.into());
        }
        json
    }

    /// The adapter's answer to a `NewEpoch`: `true` counts a forced `Epoch`, `false`
    /// leaves the returning primary on V for the rest of the session (S1's fallback).
    pub(super) fn epoch_answer(&mut self, started: bool) {
        tracing::info!(started, "the adapter answered a NewEpoch");
        self.epochs.answer(started);
    }

    /// `FrameEnd`s handed to `salsa frame` at `now`: its lag counts from the oldest it hasn't
    /// composed.
    pub(super) fn frame_relayed(&mut self, frame_ends: &[u64], now: Instant) {
        for &n in frame_ends {
            if self.frame_pending.len() == MAX_PENDING {
                tracing::warn!("salsa frame's lag notes are full");
                break;
            }
            self.frame_pending.push_back((n, now));
        }
    }

    /// `salsa frame` composed the frames up to `frame`, at `now`: the newest of them gives its
    /// decode and render time, from the hub's relay of its `FrameEnd`.
    pub(super) fn frame_composed(&mut self, frame: u64, now: Instant) {
        let mut newest = None;
        while let Some(&(_, at)) = self.frame_pending.front().filter(|&&(n, _)| n <= frame) {
            self.frame_pending.pop_front();
            newest = Some(at);
        }
        if let Some(at) = newest {
            self.frame_render = Some(now.saturating_duration_since(at));
        }
    }

    /// `salsa frame`'s lag: the time since the hub relayed the oldest `FrameEnd`
    /// that its `Done` doesn't cover yet, or zero.
    pub(super) fn frame_lag(&self, now: Instant) -> Duration {
        self.frame_pending
            .front()
            .map_or(Duration::ZERO, |&(_, at)| now.saturating_duration_since(at))
    }
}
