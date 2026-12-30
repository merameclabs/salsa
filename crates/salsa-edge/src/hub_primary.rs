//! The hub's side of a passthrough primary: its replay buffer's routing and bound, a
//! continuing resume, the pacing of the target's acks, its feedback (`Received`,
//! `Presented`, `Taken`), `Visibility` and `Lost`, and its dev stats.
//! [`crate::primary`] keeps the state; this decides what it means for the session.

use super::*;
use crate::primary::{REPLAY_CAP, Short, tenth_ms};

/// Who paces the target's acks, as the dev stats' `pacing` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pacing {
    /// `full`, its primary attached and visible, and `salsa frame` a second or more behind:
    /// `salsa frame` and the primary's egress pacer. Only until the hub detaches it, which it
    /// does wherever the display may restart at an `Epoch` (`detach_behind`). A promoted `lean` session's, its primary
    /// attached, within the replay bound.
    Both,
    /// `full` otherwise: `salsa frame` alone.
    Frame,
    /// `lean`, its primary attached: the egress pacer, within the replay bound. `full`, its
    /// primary attached and visible, and `salsa frame` within its second (D6): the egress pacer.
    Primary,
    /// `lean`, its primary detached: the replay bound.
    Replay,
    /// An agent's desktop that no one watches, no call of the agent's holding full rate, its
    /// recording paced: one frame every 500 ms (a vnc one's by its requests, not its acks).
    Floor,
}

impl Pacing {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Both => "both",
            Self::Frame => "frame",
            Self::Primary => "primary",
            Self::Replay => "replay",
            Self::Floor => "floor",
        }
    }
}

/// How long a `lean` session's primary may stay detached before the target is told to stop
/// drawing, and how long a page is hidden before it is away.
pub(crate) const DETACHED_SUPPRESS: Duration = Duration::from_secs(60);

/// The transport of a slot's connection.
fn transport_of(conn: &Option<(u64, Link)>) -> Option<&Transport> {
    conn.as_ref().map(|(_, link)| &link.transport)
}

/// [`Primary::note_link`]'s `holds`: what `transport` shows of its link ([`Transport::holds`]).
fn holds(transport: Option<&Transport>, now: Instant) -> impl FnOnce(Duration) -> Option<bool> {
    move |interval| transport?.holds(interval, now)
}

impl HubTask {
    /// The slot that holds the passthrough primary's state, attached or not.
    pub(super) fn primary_slot(&self) -> Option<&Slot> {
        self.slots.values().find(|s| s.primary.is_some())
    }

    /// The id of [`Self::primary_slot`].
    pub(super) fn primary_id(&self) -> Option<String> {
        self.slots
            .iter()
            .find(|(_, s)| s.primary.is_some())
            .map(|(id, _)| id.clone())
    }

    /// Who paces the acks now.
    pub(super) fn pacing(&self) -> Pacing {
        if self.floor_on() {
            return Pacing::Floor;
        }
        // A held open's stream reaches no viewer yet: `salsa frame` alone paces it (hub_signin).
        if self.signin_holds() {
            return Pacing::Frame;
        }
        match (self.hub.lean, self.primary_slot()) {
            (true, Some(s)) if s.conn.is_none() => Pacing::Replay,
            // A promoted lean session's salsa frame a second or more behind.
            (true, Some(_)) if self.promoted_behind(Instant::now()) => Pacing::Both,
            (true, _) => Pacing::Primary,
            (false, Some(s)) if s.passthrough() && s.visibility == Visibility::Visible => {
                // D6: a visible primary never waits on salsa frame while it is within its second.
                if self.frame_lag(Instant::now()) < super::epochs_hub::FRAME_RING {
                    Pacing::Primary
                } else {
                    Pacing::Both
                }
            }
            (false, _) => Pacing::Frame,
        }
    }

    /// The ack floor applies: an agent's desktop under `agent_rate = "paced"`, no
    /// call of the agent's holding full rate, and no one watching (no slot connected).
    pub(super) fn floor_on(&self) -> bool {
        self.floor
            .as_ref()
            .is_some_and(|f| f.paced && !f.held() && !self.slots.values().any(|s| s.conn.is_some()))
    }

    /// When the floor's next ack may go, while it applies and a frame waits.
    pub(super) fn floor_due(&self) -> Option<Instant> {
        if !self.floor_on() {
            return None;
        }
        self.floor
            .as_ref()
            .filter(|f| f.requests.is_none())?
            .due(self.acked, self.frame_done)
    }

    /// Tells an agent's vnc desktop's adapter when the floor on its requests begins and lifts.
    pub(super) async fn tell_floor(&mut self) {
        let on = self.floor_on();
        let done = self.frame_done.max(self.restart.skipped);
        if let Some(m) = self.floor.as_mut().and_then(|f| f.tell(on, done)) {
            self.session.send(m).await;
        }
    }

    /// Sends the adapter `FramesDone` whenever the pacers' common frame grows, with
    /// the queue it leaves as `queue_bytes`, and as `render_ms` the newest decode
    /// and render time of the screen that paces (RDP QoE frame acks): the primary's while it
    /// does, once it presented a frame; `salsa frame`'s otherwise; 0 before either.
    pub(super) async fn pace_acks(&mut self) {
        let now = Instant::now();
        let pacing = self.pacing();
        if pacing != Pacing::Floor
            && let Some(floor) = &mut self.floor
        {
            floor.lifted();
        }
        // The frames a display restart's salsa frame never took count as composed: the adapter
        // paces by egress meanwhile.
        let frame_done = self.frame_done.max(self.restart.skipped);
        let (transport, mut primary) = self
            .slots
            .values_mut()
            .find(|s| s.primary.is_some())
            .map_or((None, None), |s| {
                (transport_of(&s.conn), s.primary.as_deref_mut())
            });
        let frame = match (pacing, primary.as_deref_mut()) {
            // Bounded by the replay buffer in a promoted lean session too.
            (Pacing::Both, Some(p)) => frame_done.min(p.egress_frame(now, self.hub.lean)),
            // Bounded by the replay buffer in `lean` only.
            (Pacing::Primary, Some(p)) => p.egress_frame(now, self.hub.lean),
            (Pacing::Replay, Some(p)) => p.replay_frame(now),
            // A lean session without its primary has nothing to pace by.
            (Pacing::Primary | Pacing::Replay, None) => self.acked,
            (Pacing::Frame, _) | (Pacing::Both, None) => frame_done,
            (Pacing::Floor, _) => {
                let floor = self.floor.as_mut().expect("the floor applies");
                if floor.requests.is_some() {
                    // A vnc adapter takes no acks: its requests are held (tell_floor).
                    self.acked = frame_done;
                    return;
                }
                match floor.frame(self.acked, frame_done, now) {
                    Some(frame) => frame,
                    None => return,
                }
            }
        };
        // A full primary's link, as it paces.
        if let Some(p) = primary.as_deref_mut() {
            if !self.hub.lean && matches!(pacing, Pacing::Both | Pacing::Primary) {
                p.note_link(now, holds(transport, now));
            } else {
                p.no_deficit();
            }
        }
        if frame <= self.acked {
            return;
        }
        let from = self.acked;
        self.acked = frame;
        let render = match (pacing, primary.as_deref()) {
            (Pacing::Both | Pacing::Primary | Pacing::Replay, Some(p)) => p.render,
            _ => None,
        }
        .or(self.frame_render);
        let queue = match (pacing, primary) {
            (Pacing::Both | Pacing::Primary, Some(p)) => {
                p.acked(from, frame);
                p.unpresented_bytes(frame)
            }
            (Pacing::Replay, Some(p)) => p.buffered_acked_bytes(frame),
            _ => 0,
        };
        self.session
            .send(ToAdapter::FramesDone {
                frame,
                queue_bytes: u32::try_from(queue).unwrap_or(u32::MAX),
                render_ms: render.map_or(0, |d| u16::try_from(d.as_millis()).unwrap_or(u16::MAX)),
            })
            .await;
    }

    /// The primary's stream from one of the adapter's batches: every channel-16
    /// message from the session's first `Epoch` goes into its replay buffer, numbered, and to
    /// its connection while it is attached and hasn't lapsed, with channel 4. A batch that ends
    /// a frame is timed, and its `Taken` reaches the pacer. While the slot waits for an `Epoch`,
    /// nothing before it goes, and its frames count as delivered: no one draws them.
    pub(super) async fn route_primary(&mut self, id: &str, batch: &[DisplayOut], read_at: Instant) {
        let Some(slot) = self.slots.get_mut(id) else {
            return;
        };
        let Some(primary) = slot.primary.as_deref_mut() else {
            return;
        };
        let mut out = Vec::new();
        let mut newest = None;
        for m in batch {
            if m.channel == DISPLAY {
                if slot.awaits_epoch && is_epoch(&m.message) {
                    slot.awaits_epoch = false;
                }
                let frame_end = frame_end_of(&m.message);
                if slot.awaits_epoch {
                    if let Some(frame) = frame_end {
                        primary.passed(frame);
                    }
                    continue;
                }
                primary.push(&m.message, frame_end, read_at);
                if primary.lapsed {
                    // A lapsed lean primary's frames reach no one (lean_hub).
                    if let Some(frame) = frame_end {
                        primary.passed(frame);
                    }
                    continue;
                }
                newest = newest.max(frame_end);
            }
            out.push((m.channel, m.message.clone()));
        }
        let Some(&(generation, _)) = slot.conn.as_ref() else {
            return;
        };
        if let Some(frame) = newest {
            primary.sent_through(frame);
        }
        let timed = newest.map(|frame| self.primary_timed(id, generation, frame, read_at));
        if !out.is_empty() {
            self.send_desktop_timed(id, out, timed).await;
        }
    }

    /// A continuing resume of the primary's slot from `display_seq`, which the
    /// caller checked: `Resumed` echoes it, the old connection is superseded, and the new one
    /// gets the cursor, then the buffered messages after it in order, then the live stream. The
    /// slot attaches visible, so a lean target whose output was suppressed draws again. Without
    /// a `display_seq`, a lean primary's resume that can't continue, which the caller checked
    /// its host can serve ([`Self::lean_epochs`]): `Resumed` has none, and its stream starts
    /// again at an `Epoch`.
    pub(super) async fn resume_primary(
        &mut self,
        viewer_id: String,
        display_seq: Option<u64>,
        link: Link,
        reply: oneshot::Sender<Resumed>,
    ) {
        self.generation += 1;
        let generation = self.generation;
        let slot = self.slots.get_mut(&viewer_id).expect("the caller found it");
        // An agent's desktop's lease holder: its role
        // follows the lease, which it hears first.
        let role = match &self.watched {
            Some(w) => w.lease.role_of(&viewer_id),
            None => slot.role,
        };
        let attach = Attach {
            viewer_id: viewer_id.clone(),
            role,
            generation,
            channel: main_channel(self.desktop),
            waits: false,
        };
        if reply.send(Ok((attach, display_seq))).is_err() {
            return;
        }
        if let Some(w) = &mut self.watched {
            slot.lease_sent = Some(w.resumed(&viewer_id, role, &link));
        }
        if let Some((_, old)) = slot.conn.replace((generation, link)) {
            let _ = old.events.send(ConnEvent::Superseded);
        }
        let away = slot.visibility == Visibility::Away;
        slot.visibility = Visibility::Visible;
        let primary = slot.primary.as_deref_mut().expect("the caller checked");
        primary.detached_at = None;
        let Some(display_seq) = display_seq else {
            tracing::info!(viewer = %viewer_id, "the lean primary resumed; its stream starts again");
            self.update_linger();
            self.send_cursor(&viewer_id).await;
            self.send_position_to(&viewer_id).await;
            self.check_primary().await;
            self.lean_epoch_for(&viewer_id, true).await;
            self.pace_acks().await;
            return;
        };
        let replay = primary
            .continue_from(display_seq)
            .expect("the caller checked");
        if let Some(frame) = replay.newest {
            primary.sent_through(frame);
        }
        tracing::info!(viewer = %viewer_id, display_seq, replayed = replay.messages.len(), "the passthrough primary resumed its stream");
        self.update_linger();
        self.send_cursor(&viewer_id).await;
        self.send_position_to(&viewer_id).await;
        if !replay.messages.is_empty() {
            let timed = replay
                .newest
                .map(|frame| self.primary_timed(&viewer_id, generation, frame, Instant::now()));
            let messages = replay.messages.into_iter().map(|m| (DISPLAY, m)).collect();
            self.send_desktop_timed(&viewer_id, messages, timed).await;
        }
        self.check_primary().await;
        if self.hub.lean && away {
            self.lean_back(&viewer_id).await;
        }
        self.pace_acks().await;
    }

    /// The timing of a batch to the primary on `generation`'s attachment that ends `frame`: its
    /// `Taken` reaches the pacer.
    fn primary_timed(
        &self,
        viewer_id: &str,
        generation: u64,
        frame: u64,
        read_at: Instant,
    ) -> Timed {
        Timed {
            read_at,
            sink: self.passthrough_times.clone(),
            taken: Some((
                self.taken_tx.clone(),
                Taken {
                    viewer_id: viewer_id.to_owned(),
                    generation,
                    frame,
                },
            )),
        }
    }

    /// The primary's slot, if `viewer_id` is it on `generation`'s attachment and hasn't lapsed:
    /// the only slot whose `Received` and `Presented` count.
    fn counted_primary(&mut self, viewer_id: &str, generation: u64) -> Option<&mut Primary> {
        if !self.attached_as(viewer_id, generation) {
            return None;
        }
        self.slots
            .get_mut(viewer_id)
            .filter(|s| s.passthrough())
            .and_then(|s| s.primary.as_deref_mut())
    }

    /// A viewer's `Presented{frame}`. From the passthrough slot it must
    /// grow, and never name a frame the hub hasn't sent that client, or the connection closes
    /// with 4000; then it paces the acks. From any other slot it is ignored.
    pub(super) async fn presented(&mut self, viewer_id: &str, generation: u64, frame: u64) {
        let Some(primary) = self.counted_primary(viewer_id, generation) else {
            return;
        };
        let (last, sent) = (primary.presented, primary.sent);
        if primary.on_presented(frame, Instant::now()).is_err() {
            tracing::info!(viewer = %viewer_id, frame, last, sent, "a Presented that breaks its checks");
            self.notify(viewer_id, ConnEvent::BadFeedback).await;
            return;
        }
        self.pace_acks().await;
    }

    /// A viewer's `Received{frame}`, checked as `Presented` is: the replay buffer
    /// drops what it confirms, and the pacer hears it, as of `held` before it came (the page held
    /// it back to send it with the frame's `Presented`).
    pub(super) async fn received(
        &mut self,
        viewer_id: &str,
        generation: u64,
        frame: u64,
        held: std::time::Duration,
    ) {
        let Some(primary) = self.counted_primary(viewer_id, generation) else {
            return;
        };
        let (last, sent) = (primary.received, primary.sent);
        let now = Instant::now();
        let at = now.checked_sub(held).unwrap_or(now);
        if primary.on_received(frame, at).is_err() {
            tracing::info!(viewer = %viewer_id, frame, last, sent, "a Received that breaks its checks");
            self.notify(viewer_id, ConnEvent::BadFeedback).await;
            return;
        }
        self.pace_acks().await;
    }

    /// The transport took a batch for the primary's attachment: the egress pacer's `S`.
    pub(super) async fn on_taken(&mut self, taken: Taken) {
        let Some(primary) = self.counted_primary(&taken.viewer_id, taken.generation) else {
            return;
        };
        primary.on_taken(taken.frame, Instant::now());
        self.pace_acks().await;
    }

    /// A viewer's `Visibility{state}`. The slot is away from an `away` until the next
    /// `visible`; a `hidden` in between, or the state it has, changes nothing. A passthrough or V
    /// slot acts on it; any other slot (rects, stills, a terminal's) only keeps it, for whether a
    /// person watches (require_observer).
    pub(super) async fn visibility(&mut self, viewer_id: &str, generation: u64, state: Visibility) {
        if !self.attached_as(viewer_id, generation) {
            return;
        }
        let lean = self.hub.lean;
        let Some(slot) = self.slots.get_mut(viewer_id) else {
            return;
        };
        let was = slot.visibility;
        if was == state || (was == Visibility::Away && state == Visibility::Hidden) {
            return;
        }
        slot.visibility = state;
        tracing::info!(viewer = %viewer_id, state = state.as_str(), "a viewer's visibility");
        let primary = slot.primary.is_some();
        if !self.desktop || (!primary && !slot.v()) {
            return;
        }
        if primary {
            let lapsed = slot.primary.as_ref().is_some_and(|p| p.lapsed);
            if !lean && state == Visibility::Away && !lapsed {
                // A full primary away lapses: no more channel 16, and V when it is back.
                tracing::info!(viewer = %viewer_id, "the passthrough primary is away; it lapses");
                slot.primary.as_deref_mut().expect("checked").lapse();
            } else if !lean && state == Visibility::Visible && lapsed {
                self.continue_over_v(viewer_id).await;
                return;
            }
            self.check_primary().await;
            if lean && was == Visibility::Away {
                self.lean_back(viewer_id).await;
            }
            self.pace_acks().await;
            return;
        }
        // A V slot away gets no channel 17 and holds the encoder no longer; back, it starts at a
        // key frame after the cached `VideoConfig`.
        if state == Visibility::Visible && was == Visibility::Away {
            self.went_awaiting(viewer_id, salsa_proto::video::StillReason::Join);
        }
        self.update_rungs();
        self.stills_tick().await;
    }

    /// A viewer's `Lost`: a V slot starts again at a key frame; a full primary
    /// becomes V at once; a lean primary's stream starts again at an `Epoch` where its host
    /// resets in-channel ([`super::lean_hub`]), and ends the session, `display_lost`, where it
    /// doesn't. Rects slots ignore it.
    pub(super) async fn lost(&mut self, viewer_id: &str, generation: u64) {
        if !self.attached_as(viewer_id, generation) {
            return;
        }
        let Some(slot) = self.slots.get_mut(viewer_id) else {
            return;
        };
        tracing::info!(viewer = %viewer_id, "a viewer lost its picture");
        if slot.primary.is_some() {
            if self.hub.lean {
                if self.lean_epochs() {
                    self.lean_epoch_for(viewer_id, true).await;
                } else {
                    self.end_with(Some(closed_with(CloseReason::DisplayLost)), None);
                }
                return;
            }
            self.continue_over_v(viewer_id).await;
        } else if slot.v() {
            // Its decoder failed: it starts again at its rung's next key frame, under the 2 s
            // rule.
            slot.awaits_key = true;
            slot.behind = false;
            // A held live view takes no frame: its return asks.
            let held = slot.held;
            if let Some(rung) = self.slots.get(viewer_id).and_then(|s| self.rung_of(s))
                && !held
            {
                self.ask_key(rung);
            }
            self.update_rungs();
        }
    }

    /// The session ends at the run loop's next turn, as `closed` says, audited `audit` if the
    /// `Closed` doesn't say why.
    pub(super) fn end_with(&mut self, closed: Option<Closed>, audit: Option<&'static str>) {
        if self.end.is_none() {
            self.end = Some(closed);
            self.end_audit = audit;
        }
    }

    /// A full primary that lapsed (or lost its picture) becomes V at once: its stream gone, the
    /// cursor and the position, then the cached `VideoConfig` and a key frame.
    pub(super) async fn continue_over_v(&mut self, viewer_id: &str) {
        let Some(slot) = self.slots.get_mut(viewer_id) else {
            return;
        };
        tracing::info!(viewer = %viewer_id, "the passthrough primary continues over V");
        slot.primary = None;
        slot.egress = Egress::V;
        slot.awaits_epoch = false;
        // What its queue does from here is the hub's, and never reaches the adapter: one told
        // that the queue filled would wait for good, and ask its server for no more pictures.
        self.adapter_backpressure(viewer_id.to_owned(), 0).await;
        self.send_cursor(viewer_id).await;
        self.send_position_to(viewer_id).await;
        // The native rung, from a still and a key frame.
        self.went_awaiting(viewer_id, salsa_proto::video::StillReason::Join);
        self.update_rungs();
        self.stills_tick().await;
        self.pace_acks().await;
    }

    /// The replay bound's rules, at `now`: a full primary past it while detached or
    /// hidden lapses, as does one attached and visible whose link held its acks for most of the
    /// last 3 s after the shaping (it goes to V for its link), as does a lean one detached past it where its host resets in-channel
    /// ([`super::lean_hub`]); a lean session's target is told to stop drawing while its primary
    /// is away, or detached past the bound or for 60 s, and to draw again once it is back; a lean
    /// buffer at the cap ends the session. A full primary that lapses while attached and visible
    /// becomes V at once ([`Self::bound_rules`] says so; this does it).
    pub(super) async fn check_primary(&mut self) {
        if let Some(id) = self.bound_rules().await {
            self.continue_over_v(&id).await;
        }
    }

    /// [`Self::check_primary`]'s rules: the primary's slot if it must become V now. A detach calls
    /// this alone, since its slot isn't attached (and `continue_over_v`'s sends can lead to a
    /// detach: calling it from here would make the async fns recursive).
    pub(super) async fn bound_rules(&mut self) -> Option<String> {
        let now = Instant::now();
        let lean = self.hub.lean;
        let lean_epochs = self.lean_epochs();
        let id = self.primary_id()?;
        let slot = self.slots.get_mut(&id).expect("found");
        let attached = slot.conn.is_some();
        let visibility = slot.visibility;
        let primary = slot.primary.as_deref_mut().expect("found");
        if lean {
            // Where an Epoch can start its stream again, a lean primary detached past the bound
            // lapses, as a full one does: its resume comes back at an Epoch (lean_hub).
            if lean_epochs && !attached && !primary.lapsed && !primary.within_bound(now) {
                tracing::info!(viewer = %id, bytes = primary.buffer_bytes(), "the lean primary is past its replay bound; it lapses");
                primary.lapse();
            }
            if primary.buffer_bytes() >= REPLAY_CAP {
                tracing::warn!(
                    bytes = primary.buffer_bytes(),
                    "the lean session's replay buffer overflowed; ending the session"
                );
                let closed = attached.then(|| closed_with(CloseReason::Error));
                self.end_with(closed, Some("replay_overflow"));
                return None;
            }
            let suppress = if attached {
                visibility == Visibility::Away
            } else {
                primary.suppressed
                    || primary.lapsed
                    || !primary.within_bound(now)
                    || primary
                        .detached_at
                        .is_some_and(|at| now.duration_since(at) >= DETACHED_SUPPRESS)
            };
            if suppress != primary.suppressed {
                primary.suppressed = suppress;
                tracing::info!(suppress, "the lean session's target output");
                self.session
                    .send(ToAdapter::SuppressOutput { suppress })
                    .await;
            }
            return None;
        }
        if primary.lapsed {
            return None;
        }
        let bounded = !attached || visibility != Visibility::Visible;
        // A deficit after ack shaping: V, its own encoder, until the link is healthy again.
        if bounded {
            primary.no_deficit();
        } else {
            primary.note_link(now, holds(transport_of(&slot.conn), now));
        }
        if !bounded && primary.deficit(now) {
            // What it was short by, and the numbers of its last look: a page that keeps up and is
            // moved for nothing shows here.
            let by = |why| primary.short_by(now, |w| w == why).as_millis() as u64;
            tracing::info!(
                viewer = %id,
                overdue_ms = by(Short::Overdue),
                untaken_ms = by(Short::Untaken),
                window_ms = by(Short::Window),
                min_rtt_ms = primary.min_rtt(now).map(tenth_ms),
                srtt_ms = primary.srtt().map(tenth_ms),
                interval_ms = tenth_ms(primary.interval()),
                window_bytes = primary.window(now),
                unreceived_bytes = primary.unreceived_bytes(),
                "the passthrough primary's link fell short after ack shaping; it goes to V"
            );
            primary.lapse();
            self.degraded = Some(crate::degraded::Degraded::new(now));
            self.link_v += 1;
            self.link_v_at = Some(now);
            return Some(id);
        }
        // Past the bound while detached or hidden; or, attached and visible, at the cap: a
        // client that never confirms what it gets.
        let past = (bounded && !primary.within_bound(now)) || primary.buffer_bytes() >= REPLAY_CAP;
        if !past {
            return None;
        }
        tracing::info!(viewer = %id, bytes = primary.buffer_bytes(), attached, "the passthrough primary is past its replay bound; it lapses");
        primary.lapse();
        if attached && visibility == Visibility::Visible {
            return Some(id);
        }
        self.pace_acks().await;
        None
    }

    /// When the replay bound's rules next need a look without an event: a full primary detached
    /// or hidden whose oldest message ages out, or attached and visible whose link's deficit
    /// may reach its bound ([`crate::primary::Primary::deficit_due`]); a lean primary detached whose oldest message ages
    /// out, or whose 60 s run out.
    pub(super) fn primary_due(&self) -> Option<Instant> {
        let slot = self.primary_slot()?;
        let primary = slot.primary.as_deref()?;
        let attached = slot.conn.is_some();
        if self.hub.lean {
            if attached || primary.suppressed {
                return None;
            }
            let quiet = primary.detached_at.map(|at| at + DETACHED_SUPPRESS);
            return match (primary.ages_out_at(), quiet) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
        let bounded = !attached || slot.visibility != Visibility::Visible;
        if primary.lapsed {
            return None;
        }
        if !bounded {
            // An attached, visible primary's deficit.
            return primary.deficit_due(Instant::now());
        }
        primary.ages_out_at()
    }

    /// The dev stats' `video.primary`: null without a passthrough slot.
    pub(super) fn primary_json(&mut self) -> serde_json::Value {
        let now = Instant::now();
        let opened = self.opened_at;
        let Some(slot) = self.slots.values_mut().find(|s| s.primary.is_some()) else {
            return serde_json::Value::Null;
        };
        let link = slot
            .conn
            .as_ref()
            .map_or(serde_json::Value::Null, |(_, l)| l.transport.json());
        let (attached, visibility) = (slot.conn.is_some(), slot.visibility);
        let mut json = slot
            .primary
            .as_deref_mut()
            .expect("found")
            .json(now, opened);
        if let serde_json::Value::Object(map) = &mut json {
            map.insert("visibility".into(), visibility.as_str().into());
            map.insert("attached".into(), attached.into());
            map.insert("link".into(), link);
        }
        json
    }
}

/// The frame an encoded display message ends, if it is a `FrameEnd`: its type, the first varint,
/// tells one before it is decoded.
pub(crate) fn frame_end_of(message: &[u8]) -> Option<u64> {
    if display_type(message) != Some(salsa_proto::display::msg_type::FRAME_END) {
        return None;
    }
    match DisplayMessage::decode(message) {
        Ok(DisplayMessage::FrameEnd { frame }) => Some(frame),
        _ => None,
    }
}
