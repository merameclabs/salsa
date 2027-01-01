//! The hub's V rungs: which slot is on which rung, when each
//! rung starts, is held and stops, per-watcher delivery on the watch rung, join key frames under
//! the 2 s rule, and stills.
//!
//! - **Rungs:** the opener of a person's desktop, on V, is on the `native` rung; every other V slot
//!   is on the shared `watch` rung. A rung is *wanted* while a slot on it is attached and not
//!   `away`, and *ready* while one of those owes no masking still. A ready rung starts (`Start`),
//!   an unready one is held, and one unwanted for [`STOP_AFTER`] stops. The native rung is held
//!   while its slot is congested too; the watch rung never is.
//! - **Delivery:** a slot on a rung is `awaiting` (a key frame, after the rung's cached
//!   `VideoConfig`), `live` or `behind`. On the watch rung a live slot over 64 KiB misses droppable
//!   access units (those `salsa encode` says no later one refers to: L1T3's top layer); over [`MIDDLE_BYTES`] it misses
//!   the middle layer's too (by the layer `salsa encode` names), and every upper-layer one after
//!   such a miss until the base layer's next; and over [`BEHIND_BYTES`] it goes `behind` at the
//!   next base-layer one. Below 64 KiB again a slot `behind` rejoins with a still and a key frame.
//!   Before its queue grows, a watcher's link takes layers away:
//!   its `VideoReceived`s measure what the link
//!   carries, and it misses the layers that don't fit in it, top first ([`super::rate`]'s
//!   `WatchLink`); a missed middle-layer access unit is one missed at [`MIDDLE_BYTES`].
//! - **Key frames:** one pending request per rung, at most one per [`JOIN_KEY_GAP`] after the
//!   rung's last key frame. A rung that is starting is never asked. A rung let go (unwanted) since
//!   its last key frame is asked at once: no slot has its stream, so the key frame reaches only
//!   slots that wait for it.
//! - **Stills:** `salsa frame` makes them, at most one in flight and one per [`STILL_EVERY`], only
//!   when a slot needs one and the picture is newer than the last still, but for two
//!   cases: a live view's return from a take-over, and a slot owed a masking still that the kept
//!   one can't serve, which have one made of an unchanged screen. The hub keeps the newest, and
//!   sends each to each slot that needs it once, below 64 KiB queued: never to a held live view,
//!   nor one asked for by the hand-back to a live view, nor to a person's slot that owes no
//!   masking still and whose last still since it attached was of the same frame.
//! - **Thumbnails**: a read of a desktop's thumbnail asks for stills
//!   for [`THUMB_FOR`], under the same pace (at most two a second, and only of a changed
//!   picture). It is answered at once with the kept still when that shows the screen as it is, or
//!   is at most [`THUMB_FRESH`] old; else with the next still.

use salsa_ipc::encode::pace;
use salsa_proto::video::{Still as SwpStill, StillReason, VideoColor};

use super::*;
use crate::budget::WatchLevel;

/// At most one join key frame per rung this often.
pub(crate) const JOIN_KEY_GAP: Duration = Duration::from_secs(2);
/// A live watch slot queued this much misses the watch rung's middle-layer access units:
/// its picture goes on at the base layer's quarter
/// of the frame rate, where at [`BEHIND_BYTES`] it would stop.
pub(crate) const MIDDLE_BYTES: u64 = 131_072;
/// A live watch slot queued this much goes `behind` at its next base-layer access unit.
pub(crate) const BEHIND_BYTES: u64 = 262_144;
/// At most one still request this often.
pub(crate) const STILL_EVERY: Duration = Duration::from_millis(500);
/// A rung unwanted this long stops.
pub(crate) const STOP_AFTER: Duration = Duration::from_secs(10);
/// A still request unanswered this long no longer blocks the next one.
const STILL_WAIT: Duration = Duration::from_secs(5);
/// A thumbnail's read asks for stills this long: a list read every
/// second keeps them coming.
pub(crate) const THUMB_FOR: Duration = Duration::from_secs(5);
/// A kept still of a changed screen this old or younger is a thumbnail read's answer at once;
/// an older one waits for the next still.
pub(crate) const THUMB_FRESH: Duration = Duration::from_millis(800);

/// The wanted rungs the frame budget last heard of: the native's picture and the watch's, each
/// `None` while unwanted.
pub(super) type Reported = (Option<(u16, u16)>, Option<(u16, u16)>);

/// One rung, as the hub sees it.
#[derive(Default)]
pub(super) struct RungState {
    /// A `Start` went, and no `Stop` since.
    pub(super) started: bool,
    /// The hold last sent, while started.
    pub(super) held: bool,
    /// The level its last `Start` named.
    level: Option<Level>,
    /// The rung's current `VideoConfig`, encoded.
    pub(super) config: Option<Vec<u8>>,
    /// Its stream's picture is the surface's size (its `Config`'s).
    pub(super) unscaled: bool,
    /// Its next access unit must be a key frame: the first after each `Config`.
    stream_awaits_key: bool,
    /// A `Start` (or a level change) went, and its first access unit, an IDR, hasn't come.
    starting: bool,
    /// When its last key frame came.
    pub(super) last_key: Option<Instant>,
    /// A `Keyframe` went and no key frame has come since.
    key_asked: bool,
    /// When the pending `Keyframe` goes, under the 2 s rule.
    pub(super) key_due: Option<Instant>,
    /// Since when no slot has wanted it, while started.
    unwanted_since: Option<Instant>,
    /// It was unwanted after its last key frame: no slot has its stream, so its next key frame
    /// is asked at once, not under the 2 s rule.
    let_go: bool,
    /// Its key frames, and the `Keyframe` requests sent it.
    pub(super) key_frames: u64,
    pub(super) join_requests: u64,
    /// The newest display frame its gateway samples have covered.
    noted: u64,
    /// Its gateway latency, in ms: the last [`MAX_SAMPLES`].
    samples: VecDeque<f64>,
}

/// A `VideoLate` this soon after the last one counted is not counted: the pictures it speaks of
/// were made before the pace that one set.
pub(crate) const LATE_GAP: Duration = Duration::from_millis(150);

/// The native rung's pace for a viewer that shows its pictures late: a decoder, or a page,
/// that doesn't keep up with the stream says so (`VideoLate`, SWP §6e), and each one counted
/// widens the least time between the rung's access units ([`salsa_ipc::encode::pace`]), which
/// `salsa encode` narrows back by itself as time passes without one. Each access unit is still
/// the newest picture: the pictures between are never made, where without the pace they are
/// made, sent and decoded in order, each older than the last when it was shown.
#[derive(Default)]
pub(super) struct Late {
    /// The interval `salsa encode` was last told, and when.
    set: Option<(Duration, Instant)>,
    /// The `VideoLate`s counted, those not counted, and the last one's lateness.
    counted: u64,
    ignored: u64,
    last_ms: u16,
}

impl Late {
    /// The interval in force at `now`, if any.
    fn in_force(&self, now: Instant) -> Option<Duration> {
        let (set, at) = self.set?;
        pace::after(set, now.saturating_duration_since(at))
    }

    /// A `VideoLate` of `ms` at `now`: the interval to tell `salsa encode`, in ms, unless it
    /// came within [`LATE_GAP`] of the last one counted.
    pub(super) fn late(&mut self, ms: u16, now: Instant) -> Option<u16> {
        self.last_ms = ms;
        if self.set.is_some_and(|(_, at)| now < at + LATE_GAP) {
            self.ignored += 1;
            return None;
        }
        self.counted += 1;
        // In whole ms, as `salsa encode` hears it: both then reckon the same interval.
        let interval = pace::wider(self.in_force(now)).as_millis() as u16;
        self.set = Some((Duration::from_millis(interval.into()), now));
        Some(interval)
    }

    /// The rung started again: its encoder has no pace.
    fn forgotten(&mut self) {
        self.set = None;
    }

    /// The dev stats' `video.rungs.native.late`.
    fn json(&self, now: Instant) -> serde_json::Value {
        serde_json::json!({
            "counted": self.counted,
            "ignored": self.ignored,
            "last_ms": self.last_ms,
            "interval_ms": self.in_force(now).map(|d| d.as_millis() as u64),
        })
    }
}

impl RungState {
    /// The rung stopped: its stream is gone.
    fn stopped(&mut self) {
        self.started = false;
        self.held = false;
        self.level = None;
        self.config = None;
        self.stream_awaits_key = false;
        self.starting = false;
        self.key_asked = false;
        self.key_due = None;
        self.unwanted_since = None;
        self.let_go = false;
    }

    /// `{"n", "p50", "p95"}` of its gateway latency, in ms.
    pub(super) fn gateway_json(&self) -> serde_json::Value {
        percentiles(self.samples.iter().copied(), 10.0)
    }
}

/// The newest still `salsa frame` made.
pub(super) struct Kept {
    /// Its request's id.
    id: u64,
    frame: u64,
    surface: (u16, u16),
    width: u16,
    height: u16,
    jpeg: Arc<Vec<u8>>,
    /// When it came.
    made: Instant,
}

/// The hub's stills.
#[derive(Default)]
pub(super) struct Stills {
    /// When the request in flight went.
    pub(super) in_flight: Option<Instant>,
    /// When the last request went.
    asked_at: Option<Instant>,
    next_id: u64,
    pub(super) kept: Option<Kept>,
    /// The kept still's number, from 1: a slot's `still_seq` says which it has had.
    seq: u64,
    /// The frame of the newest answer, with an image or not, and its request's id.
    answered: u64,
    answered_id: u64,
    pub(super) made: u64,
    pub(super) sent: u64,
    /// Until when a thumbnail's reader wants stills.
    thumb_until: Option<Instant>,
    /// The thumbnail reads waiting for the next still.
    thumb_waiters: Vec<oneshot::Sender<Option<Thumbnail>>>,
}

/// What an agent's live views may be sent once a person has handed the
/// lease back. Whatever is older was made while the person held the session, or shows the screen
/// as it was then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LiveFloor {
    /// The newest still request sent by the hand-back: a still asked for by then was made, or is
    /// being made, during the take-over, and is kept from them whatever frame it shows. One is
    /// asked for after it, even of an unchanged screen.
    pub(super) asked: u64,
    /// `salsa frame`'s newest composed frame at the hand-back: no still they get shows an older
    /// one (a still asked for later can't).
    pub(super) still: u64,
    /// The newest composed frame the screen's last change before the hand-back came after: an
    /// access unit whose source is that frame or an older one is kept from them. An access
    /// unit's source is the newest frame that changed the picture, so on a screen that has
    /// stopped changing it stays below `still`.
    pub(super) source: u64,
}

impl Stills {
    /// The newest still request's id.
    pub(super) fn asked(&self) -> u64 {
        self.next_id
    }

    /// The kept still's frame, if there is one.
    pub(super) fn last_frame(&self) -> Option<u64> {
        self.kept.as_ref().map(|k| k.frame)
    }
}

impl HubTask {
    /// The codec this session's V is made in.
    pub(super) fn video_codec(&self) -> salsa_proto::video::VideoCodec {
        self.video.codec.unwrap_or(ENCODERS[0])
    }

    /// The session's display processes are new (its start, its promotion, a restart): the codec
    /// of its V is its encoder's. The GPU broker's where that took it, else its own `salsa
    /// encode`'s, both of which its opener decodes. A viewer on V that decodes only the other
    /// one fails at the next key frame, and gets rects or stills when it resumes.
    pub(super) fn encoder_changed(&mut self) {
        self.video.codec_told = false;
        let Some((software, broker)) = self.video.codecs else {
            return;
        };
        let on_broker = self
            .session
            .display
            .as_ref()
            .is_some_and(|d| matches!(d.encoder, salsa_ipc::control::Encoder::Broker { .. }));
        let codec = match broker {
            Some(broker) if on_broker => broker,
            _ => software,
        };
        if self.video.codec.is_some_and(|was| was != codec) {
            tracing::info!(
                codec = codec.as_str(),
                "the session's V changes codec with its encoder"
            );
        }
        self.video.codec = Some(codec);
    }

    /// Whether the GPU broker may take the session's display: a person's, whose opener decodes
    /// what the broker makes.
    pub(super) fn broker_may_encode(&self) -> bool {
        self.agent.is_none() && self.video.codecs.is_none_or(|(_, broker)| broker.is_some())
    }

    /// The rung `slot` is on, if any: a full primary over V (the opener of a person's desktop,
    /// or the lease holder of an agent's rdp desktop) is on the native rung; every other V slot
    /// on the watch rung.
    pub(super) fn rung_of(&self, slot: &Slot) -> Option<Rung> {
        if !self.desktop || !slot.v() {
            return None;
        }
        Some(if self.full_primary(slot) {
            Rung::Native
        } else {
            Rung::Watch
        })
    }

    /// Whether `slot` is the desktop's full primary: a person's session's opener, its slot made
    /// by its `Open` (the only `Controller` one), or an agent's rdp desktop's lease holder.
    pub(super) fn full_primary(&self, slot: &Slot) -> bool {
        slot.holds
            || (slot.role == Role::Controller && self.agent.is_none() && self.watched.is_none())
    }

    /// Whether `slot` takes `rung`'s frames now: on it, attached and not away.
    pub(super) fn takes(&self, slot: &Slot, rung: Rung) -> bool {
        slot.v_watching() && self.rung_of(slot) == Some(rung)
    }

    /// The slots that take `rung`'s frames.
    fn rung_ids(&self, rung: Rung) -> Vec<String> {
        self.slots
            .iter()
            .filter(|(_, s)| self.takes(s, rung))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// A rung is wanted while a slot takes its frames.
    pub(super) fn wanted(&self, rung: Rung) -> bool {
        self.slots.values().any(|s| self.takes(s, rung))
    }

    /// A rung is ready while a slot that takes its frames owes no masking still: its `Start`, and
    /// its hold's release, wait for the still.
    ///
    /// And no rung is ready while a tls target's sign-in is undecided (hub_signin: from the
    /// session's start until its held `Opened` goes on): its opener is told nothing of the
    /// session yet, and a page takes no video of a session it hasn't heard opened (over WSS it
    /// ends the connection). The rung starts when the open goes on.
    fn ready(&self, rung: Rung) -> bool {
        self.signin.is_none()
            && self
                .slots
                .values()
                .any(|s| self.takes(s, rung) && s.owes_still.is_none())
    }

    /// The level the watch rung runs at, if it runs: `None` while it is `off`.
    fn rung_level(&self, rung: Rung) -> Option<Level> {
        match rung {
            Rung::Native => Some(Level::Full),
            Rung::Watch => self.video.watch_level.level(),
        }
    }

    /// Tells the frame budget of a change in the wanted rungs or their pictures, and takes the
    /// watch rung's level it answers: a rung newly wanted starts at it.
    fn report_budget(&mut self) {
        let Some(place) = &self.budget else {
            return;
        };
        let surface = self.video.surface;
        let wanted = |rung| self.wanted(rung).then(|| rung_picture(rung, surface));
        let report = (wanted(Rung::Native), wanted(Rung::Watch));
        if report == self.budget_reported {
            return;
        }
        self.budget_reported = report;
        self.budget_planned = Some(Instant::now());
        let level = place.report(report.0, report.1);
        self.apply_watch_level(level);
    }

    /// Starts, holds, lets go and stops each rung as its slots now need.
    pub(super) fn update_rungs(&mut self) {
        if self.session.display.is_none() {
            return;
        }
        self.report_budget();
        // The codec, before any rung starts on this encoder.
        if !self.video.codec_told {
            self.video.codec_told = true;
            if let (Some(m), Some(display)) = (
                codec_message(self.video_codec()),
                self.session.display.as_ref(),
            ) {
                display.encode(m);
            }
        }
        let now = Instant::now();
        for rung in Rung::ALL {
            let wanted = self.wanted(rung);
            let ready = self.ready(rung);
            let level = self.rung_level(rung);
            // Only the native rung's slot holds its rung: no watch slot does.
            // Or while its rate control's window is full.
            let rate_held = rung == Rung::Native && self.rate_congested(now);
            if rung == Rung::Native {
                self.video.rate_held = rate_held;
            }
            let congested = rung == Rung::Native
                && (self
                    .slots
                    .values()
                    .any(|s| self.takes(s, rung) && s.congested())
                    || rate_held);
            let r = &mut self.video.rungs[rung.index()];
            let mut out = Vec::new();
            match level {
                None => {
                    if r.started {
                        out.push(ToEncode::Stop { rung });
                        r.stopped();
                    }
                }
                Some(level) => {
                    let start = !r.started && ready;
                    // A level change rebuilds the encoder: its first access unit is an IDR.
                    if start || (r.started && r.level != Some(level)) {
                        out.push(ToEncode::Start { rung, level });
                        // The native rung started again has forgotten its rate.
                        if start
                            && rung == Rung::Native
                            && let Some(rate) = self.video.rate.as_mut()
                        {
                            rate.forgotten();
                            if let Some(bps) = rate.report() {
                                out.push(ToEncode::Rate { rung, bps });
                            }
                        }
                        if start && rung == Rung::Native {
                            self.video.late.forgotten();
                        }
                        if start {
                            r.started = true;
                            r.held = false;
                        }
                        r.level = Some(level);
                        r.starting = true;
                        r.key_asked = false;
                        r.key_due = None;
                    }
                    if r.started {
                        let hold = !ready || congested;
                        if hold != r.held {
                            out.push(ToEncode::Hold { rung, held: hold });
                            r.held = hold;
                        }
                    }
                }
            }
            if wanted {
                r.unwanted_since = None;
            } else if r.started {
                r.let_go = true;
                let since = *r.unwanted_since.get_or_insert(now);
                if now >= since + STOP_AFTER {
                    tracing::info!(rung = rung.name(), "a rung unwanted for 10 s stops");
                    out.push(ToEncode::Stop { rung });
                    r.stopped();
                }
            }
            let display = self.session.display.as_ref().expect("checked above");
            for m in out {
                display.encode(m);
            }
        }
        // The exact parts wait for the native rung's hold, which was looked at just now: a hold
        // ends with no event of the encoder's.
        self.exact_ask();
    }

    /// A slot on a rung needs a key frame: one is asked for now if the rung's last went
    /// [`JOIN_KEY_GAP`] ago or more, or if the rung was let go since then, else when that time
    /// comes. A rung that is starting, or whose next access unit is a key frame anyway, or that
    /// has a request pending, isn't asked.
    pub(super) fn ask_key(&mut self, rung: Rung) {
        let now = Instant::now();
        let r = &mut self.video.rungs[rung.index()];
        if !r.started || r.starting || r.stream_awaits_key || r.key_asked || r.key_due.is_some() {
            return;
        }
        match r.last_key {
            Some(last) if now < last + JOIN_KEY_GAP && !r.let_go => {
                r.key_due = Some(last + JOIN_KEY_GAP)
            }
            _ => self.send_key(rung),
        }
    }

    /// Asks the rung's `salsa encode` for a key frame, once the node's resyncs allow it (storm
    /// control); until then the rung's key frame is due when the bucket says.
    fn send_key(&mut self, rung: Rung) {
        let held = self.resyncs().and_then(|b| b.take(Instant::now()).err());
        let r = &mut self.video.rungs[rung.index()];
        if let Some(at) = held {
            r.key_due = Some(at);
            return;
        }
        r.key_due = None;
        r.key_asked = true;
        r.join_requests += 1;
        if let Some(display) = &self.session.display {
            display.encode(ToEncode::Keyframe { rung });
        }
    }

    /// Whether a slot on `rung` waits for a key frame it could take now.
    fn needs_key(&self, rung: Rung) -> bool {
        self.slots.values().any(|s| {
            self.takes(s, rung)
                && s.awaits_key
                && s.owes_still.is_none()
                && s.conn
                    .as_ref()
                    .is_some_and(|(_, l)| l.queued.get() < VIEWER_BACKPRESSURE_BYTES)
        })
    }

    /// Slot `id` goes `awaiting` on its rung: by a `Join`, a `Resume`, a return from
    /// `away` or a rejoin. It is owed a masking still first, once `salsa frame` has a picture;
    /// with none, it asks for its key frame at once. The caller then updates the rungs.
    pub(super) fn went_awaiting(&mut self, id: &str, reason: StillReason) {
        let Some(rung) = self.slots.get(id).and_then(|s| self.rung_of(s)) else {
            return;
        };
        let picture = self.frame_done > 0 && self.session.display.is_some();
        self.fresh_stills(id, true);
        let slot = self.slots.get_mut(id).expect("found above");
        slot.awaits_key = true;
        slot.behind = false;
        slot.owes_still = picture.then_some(reason);
        if slot.owes_still.is_none() {
            self.ask_key(rung);
        }
    }

    /// Pictured slot `id` attached (a Join or a Resume): a V viewer gets the last cursor and
    /// position, then a still and its rung's next key frame; a stills viewer, the
    /// stills.
    pub(super) async fn pictured_attached(&mut self, id: &str, v: bool) {
        // A live view held while a person holds the lease starts when they hand back.
        if self.slots.get(id).is_some_and(|s| s.held) {
            self.update_rungs();
            return;
        }
        self.send_cursor(id).await;
        self.send_position_to(id).await;
        self.fresh_stills(id, false);
        if v {
            self.went_awaiting(id, StillReason::Join);
        }
        self.update_rungs();
        self.stills_tick().await;
    }

    /// Slot `id` attached, or went awaiting (`masking`: it is owed a masking still): the kept
    /// still is its to have if it shows `salsa frame`'s newest picture, even if it had it before;
    /// an older one isn't sent it, and it gets the next one. A masking still is meant to be
    /// immediate, so while the pace holds back the next request (and none is in flight) the kept
    /// still serves, though older: it was asked for within the last [`STILL_EVERY`].
    pub(super) fn fresh_stills(&mut self, id: &str, masking: bool) {
        let st = &self.video.stills;
        let paced = st.in_flight.is_none()
            && st
                .asked_at
                .is_some_and(|t| Instant::now() < t + STILL_EVERY);
        let current = st
            .kept
            .as_ref()
            .is_some_and(|k| k.frame >= self.frame_done || (masking && paced));
        let seq = self.video.stills.seq;
        if let Some(slot) = self.slots.get_mut(id) {
            slot.still_seq = if current { seq.saturating_sub(1) } else { seq };
        }
    }

    /// A V or stills slot's queue crossed 64 KiB, `queued` now. Downwards,
    /// a slot `behind` rejoins, and one awaiting asks for the key frame it passed up. Either way,
    /// the native rung's hold follows its slot's queue.
    pub(super) async fn video_crossed(&mut self, id: &str, queued: u64) {
        let down = queued < VIEWER_BACKPRESSURE_BYTES;
        let Some(slot) = self.slots.get(id) else {
            return;
        };
        if let Some(rung) = self.rung_of(slot).filter(|_| down) {
            if slot.behind {
                tracing::info!(viewer = %id, "a watcher behind rejoins");
                self.went_awaiting(id, StillReason::Behind);
            } else if slot.awaits_key && slot.owes_still.is_none() {
                self.ask_key(rung);
            }
        }
        self.update_rungs();
        self.stills_tick().await;
    }

    /// The watch rung's level from the frame budget. At `off` the rung stops and its
    /// slots wait, getting stills; above it, a stopped rung starts at the level, a started one
    /// changes to it.
    pub(super) async fn set_watch_level(&mut self, level: WatchLevel) {
        if self.apply_watch_level(level) {
            self.update_rungs();
            self.stills_tick().await;
        }
    }

    /// [`Self::set_watch_level`]'s part that needs no `await`: the level, and at `off` the watch
    /// slots awaiting. Whether it changed; the caller updates the rungs and the stills.
    fn apply_watch_level(&mut self, level: WatchLevel) -> bool {
        if level == self.video.watch_level {
            return false;
        }
        tracing::info!(level = level.name(), "the watch rung's level");
        self.video.watch_level = level;
        if level == WatchLevel::Off {
            let ids: Vec<String> = self
                .slots
                .iter()
                .filter(|(_, s)| self.rung_of(s) == Some(Rung::Watch))
                .map(|(id, _)| id.clone())
                .collect();
            for id in ids {
                let slot = self.slots.get_mut(&id).expect("listed");
                slot.awaits_key = true;
                slot.behind = false;
            }
        }
        true
    }

    /// When the rungs or the stills next need a look without an event.
    pub(super) fn video_due(&self) -> Option<Instant> {
        self.session.display.as_ref()?;
        let mut due: Option<Instant> = None;
        let mut at = |t: Instant| due = Some(due.map_or(t, |d| d.min(t)));
        for r in &self.video.rungs {
            if let Some(t) = r.key_due {
                at(t);
            }
            if r.started
                && let Some(since) = r.unwanted_since
            {
                at(since + STOP_AFTER);
            }
        }
        // The rate control's hold of the native rung ends by time, with nothing in
        // flight to arrive and say so. Until the rungs' next update sees it ended, even once
        // that time has passed: another event may come first.
        if self.video.rate_held
            && let Some(t) = self.video.rate.as_ref().and_then(|r| r.hold_until())
        {
            at(t);
        }
        if let Some(t) = self.exact_due() {
            at(t);
        }
        let st = &self.video.stills;
        if let Some(asked) = st.in_flight {
            at(asked + STILL_WAIT);
        } else if self.still_wanted() {
            at(st.asked_at.map_or_else(Instant::now, |t| t + STILL_EVERY));
        }
        // The budget plans again every 2 s while the watch rung is wanted: a level rises in time.
        if self.budget.is_some() && self.budget_reported.1.is_some() {
            at(self
                .budget_planned
                .map_or_else(Instant::now, |t| t + crate::budget::PLAN_EVERY));
        }
        due
    }

    /// The rungs' and the stills' timers.
    pub(super) async fn video_tick(&mut self) {
        let now = Instant::now();
        if let Some(place) = &self.budget
            && self.budget_reported.1.is_some()
            && self
                .budget_planned
                .is_none_or(|t| now >= t + crate::budget::PLAN_EVERY)
        {
            self.budget_planned = Some(now);
            place.replan();
            let level = *place.level.borrow();
            self.apply_watch_level(level);
        }
        for rung in Rung::ALL {
            let r = &mut self.video.rungs[rung.index()];
            if r.key_due.is_some_and(|t| t <= now) {
                r.key_due = None;
                if self.needs_key(rung) {
                    self.send_key(rung);
                }
            }
        }
        self.update_rungs();
        self.stills_tick().await;
    }

    /// Why `slot` needs stills now, if it does: it owes a masking still, it is a stills slot, or
    /// it waits on a watch rung that is `off`.
    fn still_reason(&self, slot: &Slot) -> Option<StillReason> {
        // A held live view gets no still until the hand-back.
        if slot.held {
            return None;
        }
        if let Some(reason) = slot.owes_still {
            return Some(reason);
        }
        if slot.egress == Egress::Stills {
            return Some(StillReason::Stills);
        }
        let off = self.video.watch_level == WatchLevel::Off;
        (off && slot.awaits_key && self.rung_of(slot) == Some(Rung::Watch))
            .then_some(StillReason::Budget)
    }

    /// Whether a new still should be asked for, pace aside, for an attached slot that needs
    /// stills. One of:
    /// - `salsa frame`'s newest picture is newer than the last still's;
    /// - the slot is a live view, and no still has been answered since a person handed back:
    ///   the kept one is from the take-over, though the screen may not
    ///   have changed since;
    /// - the slot owes a masking still and was passed over for the kept one (an older picture,
    ///   or for a live view one from the take-over): on a screen that has stopped changing no
    ///   other rule asks, after an answer without an image for one. Its answer serves the slot,
    ///   or without an image releases it, so this asks once.
    fn still_wanted(&self) -> bool {
        let st = &self.video.stills;
        if st.in_flight.is_some() {
            return false;
        }
        let newer = self.frame_done > st.answered;
        // A thumbnail's reader wants a still of a changed picture.
        if newer && st.thumb_until.is_some_and(|t| Instant::now() < t) {
            return true;
        }
        let returned = self
            .video
            .live_floor
            .is_some_and(|f| st.answered_id <= f.asked);
        self.slots.values().any(|s| {
            s.conn.is_some()
                && self.still_reason(s).is_some()
                && (newer
                    || (returned && s.live)
                    || (s.owes_still.is_some() && s.still_seq >= st.seq))
        })
    }

    /// Sends the kept still to every slot that needs it and hasn't had it, then asks for a new
    /// one if one is wanted and the pace allows.
    pub(super) async fn stills_tick(&mut self) {
        if !self.desktop || self.session.display.is_none() {
            return;
        }
        self.deliver_stills().await;
        let now = Instant::now();
        let st = &mut self.video.stills;
        if st.in_flight.is_some_and(|t| now >= t + STILL_WAIT) {
            tracing::warn!("salsa frame didn't answer a still request in 5 s");
            st.in_flight = None;
        }
        if !self.still_wanted() {
            // No still is coming: a thumbnail's reads take the kept one.
            if self.video.stills.in_flight.is_none() {
                self.answer_thumbnails();
            }
            return;
        }
        let st = &mut self.video.stills;
        if st.asked_at.is_some_and(|t| now < t + STILL_EVERY) {
            return;
        }
        st.next_id += 1;
        st.in_flight = Some(now);
        st.asked_at = Some(now);
        let id = st.next_id;
        if let Some(display) = &self.session.display {
            display.frame(ToFrame::Still { id });
        }
    }

    /// The kept still to each attached slot that needs it and hasn't had it, below 64 KiB queued.
    /// A stills slot or a budget one over that misses it and gets the next; a slot owed a masking
    /// still gets it once it drains, since a still screen makes no next one. A slot whose masking
    /// still went asks for its key frame (or lets its rung start).
    async fn deliver_stills(&mut self) {
        let Some(kept) = &self.video.stills.kept else {
            return;
        };
        let asked = kept.id;
        let (frame, surface, width, height, jpeg) = (
            kept.frame,
            kept.surface,
            kept.width,
            kept.height,
            kept.jpeg.clone(),
        );
        let seq = self.video.stills.seq;
        let mut ids: Vec<(u64, String)> = self
            .slots
            .iter()
            .filter(|(_, s)| s.conn.is_some() && s.still_seq < seq)
            .map(|(id, s)| (s.number, id.clone()))
            .collect();
        ids.sort();
        let mut masked = Vec::new();
        let floor = self.video.live_floor;
        for (_, id) in ids {
            let slot = &self.slots[&id];
            let Some(reason) = self.still_reason(slot) else {
                continue;
            };
            // A live view gets no still from before a person's hand-back:
            // the kept one, or one that was in flight. It waits for the next. And a slot
            // whose page shows this frame needs no second still of it, such as the one made
            // for a live view's return to an unchanged screen. That is judged by the still the
            // slot was sent, not by `still_seq`, which also counts the stills it passed up and
            // is set back for one that attaches.
            let from_the_hold =
                slot.live && floor.is_some_and(|f| asked <= f.asked || frame < f.still);
            let had = !slot.live && slot.owes_still.is_none() && slot.still_had == Some(frame);
            if from_the_hold || had {
                self.slots.get_mut(&id).expect("listed").still_seq = seq;
                continue;
            }
            let full = slot.congested();
            let owed = slot.owes_still.is_some();
            if full {
                if !owed {
                    self.slots.get_mut(&id).expect("listed").still_seq = seq;
                }
                continue;
            }
            let payload = VideoMessage::Still(SwpStill {
                source: frame,
                width,
                height,
                surface_width: surface.0,
                surface_height: surface.1,
                reason,
                data: jpeg.to_vec(),
            })
            .encode();
            let slot = self.slots.get_mut(&id).expect("listed");
            slot.still_seq = seq;
            slot.still_had = Some(frame);
            slot.stills += 1;
            slot.owes_still = None;
            // A stream's frames after a still follow its config again.
            slot.config_ahead = None;
            self.video.stills.sent += 1;
            self.send_desktop(&id, vec![(VIDEO, payload)]).await;
            if owed {
                masked.push(id);
            }
        }
        if masked.is_empty() {
            return;
        }
        for id in masked {
            if let Some(rung) = self.slots.get(&id).and_then(|s| self.rung_of(s)) {
                self.ask_key(rung);
            }
        }
        self.update_rungs();
    }

    /// `salsa frame`'s still: kept if it has an image, which goes to the slots that
    /// need it. One without (none before a picture, or over the cap) releases the slots owed a
    /// masking still: they go on to their key frames without it.
    pub(super) async fn still_made(&mut self, still: salsa_ipc::frame::Still) {
        let st = &mut self.video.stills;
        st.in_flight = None;
        st.answered = st.answered.max(still.frame);
        st.answered_id = st.answered_id.max(still.id);
        // SWP's rules for a `Still`: its sides in range, no larger than the surface, and data.
        let image = still.jpeg.filter(|jpeg| {
            SwpStill {
                source: still.frame,
                width: still.width,
                height: still.height,
                surface_width: still.surface.0,
                surface_height: still.surface.1,
                reason: StillReason::Join,
                data: jpeg[..jpeg.len().min(1)].to_vec(),
            }
            .valid()
        });
        match image {
            Some(jpeg) => {
                st.seq += 1;
                st.made += 1;
                st.kept = Some(Kept {
                    id: still.id,
                    frame: still.frame,
                    surface: still.surface,
                    width: still.width,
                    height: still.height,
                    jpeg: Arc::new(jpeg),
                    made: Instant::now(),
                });
            }
            None => {
                tracing::warn!(frame = still.frame, "a still without an image");
                let owed: Vec<String> = self
                    .slots
                    .iter()
                    .filter(|(_, s)| s.owes_still.is_some())
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in owed {
                    self.slots.get_mut(&id).expect("listed").owes_still = None;
                    if let Some(rung) = self.slots.get(&id).and_then(|s| self.rung_of(s)) {
                        self.ask_key(rung);
                    }
                }
                self.update_rungs();
            }
        }
        self.answer_thumbnails();
        self.stills_tick().await;
    }

    /// A thumbnail's read: stills are wanted for [`THUMB_FOR`] from
    /// now; the kept still answers at once if it is current or fresh, or if no still will come
    /// (none is in flight or wanted). Else the read waits for the next.
    pub(super) async fn thumbnail(&mut self, reply: oneshot::Sender<Option<Thumbnail>>) {
        if !self.desktop || self.session.display.is_none() {
            let _ = reply.send(None);
            return;
        }
        let now = Instant::now();
        self.video.stills.thumb_until = Some(now + THUMB_FOR);
        if let Some(thumb) = self.kept_thumbnail(now).filter(|t| t.age <= THUMB_FRESH) {
            let _ = reply.send(Some(thumb));
            return;
        }
        self.video.stills.thumb_waiters.push(reply);
        self.stills_tick().await;
    }

    /// The kept still as a thumbnail: age zero if no change to the picture came after its frame.
    fn kept_thumbnail(&self, now: Instant) -> Option<Thumbnail> {
        let kept = self.video.stills.kept.as_ref()?;
        let current = kept.frame > self.video.changed_after;
        Some(Thumbnail {
            jpeg: kept.jpeg.clone(),
            age: if current {
                Duration::ZERO
            } else {
                now.saturating_duration_since(kept.made)
            },
        })
    }

    /// Answers every waiting thumbnail read with the kept still, whatever its age (or `None`).
    fn answer_thumbnails(&mut self) {
        if self.video.stills.thumb_waiters.is_empty() {
            return;
        }
        let thumb = self.kept_thumbnail(Instant::now());
        for waiter in std::mem::take(&mut self.video.stills.thumb_waiters) {
            let _ = waiter.send(thumb.clone());
        }
    }

    /// Whether the native rung's rate control holds it: its window is full for the
    /// attachment of the slot on the rung.
    fn rate_congested(&self, now: Instant) -> bool {
        let Some(rate) = self.video.rate.as_ref() else {
            return false;
        };
        self.slots.values().any(|s| {
            self.takes(s, Rung::Native)
                && s.conn
                    .as_ref()
                    .is_some_and(|(generation, _)| rate.congested(*generation, now))
        })
    }

    /// The viewer's `VideoReceived{frame, at_us}`: the native rung's rate control
    /// takes its slot's (an access unit's arrival counts while its page is visible: a hidden
    /// page's events can come late), the hold follows its window, and `salsa encode` hears the
    /// target when it moved. A watcher's goes to its own link, which only the layers it takes
    /// follow. Anyone else's is ignored.
    pub(super) fn video_received(&mut self, id: &str, generation: u64, frame: u64, at_us: u64) {
        if !self.attached_as(id, generation) {
            return;
        }
        let slot = &self.slots[id];
        let rung = self.rung_of(slot);
        let visible = slot.visibility == Visibility::Visible;
        // Over WebTransport, quinn's path beside the page's clock.
        let path = slot
            .conn
            .as_ref()
            .and_then(|(_, l)| l.transport.quic_path());
        let now = Instant::now();
        if rung == Some(Rung::Watch) {
            let slot = self.slots.get_mut(id).expect("attached");
            if let Some(link) = slot.link.as_mut() {
                link.received(generation, frame, visible.then_some(at_us), path, now);
            }
            return;
        }
        if rung != Some(Rung::Native) {
            return;
        }
        let Some(rate) = self.video.rate.as_mut() else {
            return;
        };
        rate.received(generation, frame, visible.then_some(at_us), path, now);
        // Against the rung as it is, not the window a moment ago: the window may have ended by
        // time since the rung was held.
        let held = self.video.rungs[Rung::Native.index()].held;
        if self.rate_congested(now) != held {
            self.update_rungs();
        }
        let Some(rate) = self.video.rate.as_mut() else {
            return;
        };
        // A stopped rung hears it at its `Start`.
        if !self.video.rungs[Rung::Native.index()].started {
            return;
        }
        if let Some(bps) = rate.report() {
            tracing::debug!(bps, "the native rung's rate");
            if let Some(display) = self.session.display.as_ref() {
                display.encode(ToEncode::Rate {
                    rung: Rung::Native,
                    bps,
                });
            }
        }
    }

    /// The viewer's `VideoLate{frame, ms}`: its decoder, or its page, shows the stream's
    /// pictures late. The native rung's slot's, while its page is visible and the frame is one
    /// the session has made, widens the rung's pace ([`Late`]), and `salsa encode` hears the
    /// interval. Anyone else's is ignored: the watch rung is shared, and a hidden page shows
    /// nothing.
    pub(super) fn video_late(&mut self, id: &str, generation: u64, frame: u64, ms: u16) {
        if !self.attached_as(id, generation) {
            return;
        }
        let slot = &self.slots[id];
        if self.rung_of(slot) != Some(Rung::Native)
            || slot.visibility != Visibility::Visible
            || frame > self.video.last_frame
            || !self.video.rungs[Rung::Native.index()].started
        {
            return;
        }
        let Some(interval_ms) = self.video.late.late(ms, Instant::now()) else {
            return;
        };
        tracing::debug!(frame, ms, interval_ms, "the native rung's viewer is late");
        if let Some(display) = self.session.display.as_ref() {
            display.encode(ToEncode::Pace {
                rung: Rung::Native,
                interval_ms,
            });
        }
    }

    /// Routes one of `salsa encode`'s messages to the slots on its rung, after checking it.
    /// The error is a display failure's detail.
    pub(super) async fn route_video(&mut self, m: FromEncode) -> Result<(), String> {
        match m {
            FromEncode::Config {
                rung,
                codec,
                width,
                height,
                picture_width,
                picture_height,
                color,
            } => {
                let config = VideoConfig {
                    codec,
                    width,
                    height,
                    picture_width,
                    picture_height,
                    // The encoder's colour, which the page's decoder takes.
                    color: match color {
                        salsa_ipc::encode::VideoColor::Bt709Full => VideoColor::Bt709Full,
                        salsa_ipc::encode::VideoColor::Bt601Limited => VideoColor::Bt601Limited,
                    },
                };
                if !config.valid() {
                    return Err(format!(
                        "a bad Config: {codec:?}, {width}x{height}, picture {picture_width}x{picture_height}",
                        codec = config.codec
                    ));
                }
                if rung == Rung::Native {
                    self.exact_reset();
                }
                let r = &mut self.video.rungs[rung.index()];
                r.unscaled = (width, height) == (picture_width, picture_height);
                if !r.started {
                    // From before its `Stop`: nothing takes it.
                    tracing::debug!(rung = rung.name(), "a Config of a stopped rung");
                    return Ok(());
                }
                let payload = VideoMessage::VideoConfig(config).encode();
                r.config = Some(payload.clone());
                r.stream_awaits_key = true;
                // To a viewer that waits for its key frame too, where it may hear of the
                // session (no sign-in is undecided) and no still is owed it: an encoder that was
                // made before the target drew says its stream ahead of the first picture, and
                // the page makes its decoder and sizes its canvas meanwhile.
                let told = self.signin.is_none();
                for id in self.rung_ids(rung) {
                    let slot = self.slots.get_mut(&id).expect("listed");
                    slot.config_ahead = None;
                    if slot.behind || (slot.awaits_key && (!told || slot.owes_still.is_some())) {
                        continue;
                    }
                    if slot.awaits_key {
                        if slot.keyed {
                            continue;
                        }
                        let attached = slot.conn.as_ref().map(|(generation, _)| *generation);
                        slot.config_ahead = attached.map(|generation| (generation, rung));
                    }
                    self.send_desktop(&id, vec![(VIDEO, payload.clone())]).await;
                }
                // The first picture as it is, if it was whole before the stream's config came.
                if rung == Rung::Native {
                    self.send_first_screen().await;
                }
            }
            FromEncode::Frame {
                rung,
                frame,
                source,
                key,
                layer,
                droppable,
                refine,
                data,
                coded,
            } => {
                if data.is_empty() || data.len() > MAX_ACCESS_UNIT {
                    return Err(format!("an access unit of {} bytes", data.len()));
                }
                // A restarted salsa encode counts from 1 again: its numbers go on from the last
                // one sent.
                let frame = self.renumbered(frame);
                if frame <= self.video.last_frame {
                    return Err(format!(
                        "access unit {frame} after {}",
                        self.video.last_frame
                    ));
                }
                self.video.last_frame = frame;
                let r = &mut self.video.rungs[rung.index()];
                if r.config.is_none() {
                    if r.started && !r.starting {
                        return Err(format!(
                            "access unit {frame} of the {} rung before any Config",
                            rung.name()
                        ));
                    }
                    // From before a `Stop` (or a restart's `Config`): nothing takes it.
                    tracing::debug!(
                        rung = rung.name(),
                        frame,
                        "an access unit of a stopped rung"
                    );
                    return Ok(());
                }
                if r.stream_awaits_key && !key {
                    return Err(format!(
                        "access unit {frame} after a Config isn't a key frame"
                    ));
                }
                r.stream_awaits_key = false;
                if key {
                    r.key_frames += 1;
                    r.last_key = Some(Instant::now());
                    r.let_go = false;
                    r.key_asked = false;
                    r.key_due = None;
                    r.starting = false;
                    // A key frame is a resync's picture: the node's next ones wait for its bytes.
                    if let Some(bucket) = self.resyncs() {
                        bucket.charge(data.len() as u64, Instant::now());
                    }
                }
                if !refine {
                    self.gateway(rung, source);
                }
                if rung == Rung::Native {
                    self.exact_frame(coded.as_deref(), refine, data.len(), source);
                    // The stream's own picture is the first from here.
                    self.first_screen_over();
                }
                let coded = coded.map(|rects| {
                    (rects.iter().map(|r| [r.x, r.y, r.width, r.height])).collect::<Vec<_>>()
                });
                let message = VideoMessage::VideoFrame(VideoFrame {
                    frame,
                    key,
                    refine,
                    data,
                    after: None,
                    coded: coded.clone(),
                });
                let payload = message.encode();
                let VideoMessage::VideoFrame(VideoFrame { data, .. }) = message else {
                    unreachable!("built above");
                };
                // Droppability is the encoder's word (`Frame.droppable`). The watch rung's
                // layers are weighed against each watcher's link:
                // 0 the base, 1 the middle (the
                // layer `salsa encode` names, not droppable), 2 the top (droppable).
                let now = Instant::now();
                let droppable = rung == Rung::Watch && !key && droppable;
                let class = if droppable { 2 } else { usize::from(layer > 0) };
                let rates = (rung == Rung::Watch).then(|| {
                    let layers = &mut self.video.watch_layers;
                    layers.push(now, class, payload.len() as u64);
                    layers.bps(now)
                });
                let floor = self.video.live_floor.map_or(0, |f| f.source);
                let mut passed_up = false;
                let mut rate_sent = false;
                // A frame stream waits a frame interval of the watch rung's level at most.
                let fps = self.video.rungs[rung.index()]
                    .level
                    .unwrap_or(Level::Full)
                    .fps();
                let wait = Duration::from_secs(1) / fps;
                for id in self.rung_ids(rung) {
                    let slot = self.slots.get_mut(&id).expect("listed");
                    let queued = slot.conn.as_ref().map_or(0, |(_, l)| l.queued.get());
                    let frame_streams = slot
                        .conn
                        .as_ref()
                        .is_some_and(|(_, l)| l.transport.frame_streams().is_some());
                    if layer == 0 {
                        // The base layer refers to no upper-layer access unit: a slot that
                        // missed a middle-layer one can take them again.
                        slot.base_only = false;
                    }
                    let layers = rates
                        .and_then(|r| slot.link.as_mut().map(|l| l.layers(now, r)))
                        .unwrap_or(super::rate::LAYERS);
                    let messages = if slot.awaits_key {
                        // A key frame after the cached config, once the masking still went.
                        if !key || slot.owes_still.is_some() || queued >= VIEWER_BACKPRESSURE_BYTES
                        {
                            continue;
                        }
                        // A live view starts on no key frame whose picture is from before a
                        // person's hand-back: one that was on its way.
                        if slot.live && source <= floor {
                            passed_up = true;
                            continue;
                        }
                        slot.awaits_key = false;
                        // (Its config went ahead, to this attachment: the key frame alone.)
                        let attached = slot.conn.as_ref().map(|(generation, _)| *generation);
                        let ahead = slot.config_ahead.take();
                        let first = !std::mem::replace(&mut slot.keyed, true);
                        if first && ahead.is_some() && ahead == attached.map(|g| (g, rung)) {
                            vec![(VIDEO, payload.clone())]
                        } else {
                            let config = self.video.rungs[rung.index()].config.clone();
                            vec![
                                (VIDEO, config.expect("checked above")),
                                (VIDEO, payload.clone()),
                            ]
                        }
                    } else if slot.behind {
                        continue;
                    } else if slot.base_only {
                        // An upper-layer access unit after a middle-layer one it missed: it may
                        // refer to that one.
                        slot.dropped += 1;
                        continue;
                    } else if class >= layers {
                        // Its link carries fewer of the watch rung's layers than this one's: a
                        // missed middle-layer one is as one missed at `MIDDLE_BYTES`.
                        if class == 1 {
                            slot.base_only = true;
                            slot.dropped_middle += 1;
                        }
                        slot.dropped += 1;
                        slot.link.as_mut().expect("it took fewer").dropped += 1;
                        continue;
                    } else if rung == Rung::Native
                        || (queued < VIEWER_BACKPRESSURE_BYTES && !frame_streams)
                    {
                        vec![(VIDEO, payload.clone())]
                    } else if droppable {
                        if queued >= VIEWER_BACKPRESSURE_BYTES {
                            slot.dropped += 1;
                            continue;
                        }
                        // On WebTransport, a frame stream of its own, which the connection
                        // resets once it falls behind (README §3a): it follows the last frame
                        // channel 17's stream carried to this slot.
                        let payload = VideoMessage::VideoFrame(VideoFrame {
                            frame,
                            key,
                            refine,
                            data: data.clone(),
                            after: Some(slot.last_frame),
                            coded: coded.clone(),
                        })
                        .encode();
                        watch_sent(slot, frame, class, payload.len(), now);
                        self.send_droppable(&id, payload, wait).await;
                        continue;
                    } else if queued < VIEWER_BACKPRESSURE_BYTES {
                        vec![(VIDEO, payload.clone())]
                    } else if layer > 0 && queued >= MIDDLE_BYTES {
                        // The middle layer's: only upper-layer access units refer to it, so its
                        // picture goes on at the base layer's rate (an H.264 decoder takes the gap
                        // in `frame_num`, which the SPS allows).
                        if slot.dropped_middle == 0 {
                            tracing::info!(viewer = %id, queued, "a watcher misses the middle layer");
                        }
                        slot.base_only = true;
                        slot.dropped += 1;
                        slot.dropped_middle += 1;
                        continue;
                    } else if queued >= BEHIND_BYTES {
                        // A base-layer access unit it can't take: nothing more until it rejoins.
                        tracing::info!(viewer = %id, queued, "a watcher falls behind");
                        slot.behind = true;
                        slot.dropped += 1;
                        continue;
                    } else {
                        vec![(VIDEO, payload.clone())]
                    };
                    slot.last_frame = frame;
                    if rung == Rung::Watch {
                        watch_sent(slot, frame, class, payload.len(), now);
                    } else if let Some((generation, link)) = slot.conn.as_ref() {
                        let rate = self
                            .video
                            .rate
                            .get_or_insert_with(|| super::rate::RateControl::new(now));
                        let attachment = (*generation, link.video_received);
                        rate.sent(attachment, frame, 0, payload.len() as u64, now);
                        // Its window may be full now.
                        rate_sent = true;
                    }
                    self.send_desktop(&id, messages).await;
                }
                if rate_sent && self.rate_congested(Instant::now()) {
                    self.update_rungs();
                }
                if passed_up {
                    self.ask_key(rung);
                }
                if rung == Rung::Native {
                    // The encoder hears at once whether its viewer takes exact parts.
                    self.exact_ask();
                }
            }
            FromEncode::Settled { rung, .. } => {
                if rung == Rung::Native {
                    self.exact_settled();
                }
            }
            FromEncode::Reply { .. } => {}
        }
        Ok(())
    }

    /// An access unit of `rung` with new content of `source`: a sample for each noted `FrameEnd`
    /// it covers that the rung's samples haven't.
    fn gateway(&mut self, rung: Rung, source: u64) {
        let now = Instant::now();
        let v = &mut self.video;
        let r = &mut v.rungs[rung.index()];
        for &(n, at) in v.notes.iter() {
            if n > source {
                break;
            }
            if n <= r.noted {
                continue;
            }
            if r.samples.len() == MAX_SAMPLES {
                r.samples.pop_front();
            }
            r.samples
                .push_back(now.duration_since(at).as_secs_f64() * 1000.0);
        }
        r.noted = r.noted.max(source);
        // A note every started rung has covered is done with.
        let covered = v
            .rungs
            .iter()
            .filter(|r| r.started)
            .map(|r| r.noted)
            .min()
            .unwrap_or(u64::MAX);
        while v.notes.front().is_some_and(|&(n, _)| n <= covered) {
            v.notes.pop_front();
        }
    }

    /// The dev stats' `video.rungs`, `video.slots` and `video.stills`, and the
    /// top-level `gateway_ms`: the native rung's while it is started, else the watch rung's.
    pub(super) fn video_json(&self) -> [serde_json::Value; 4] {
        let surface = self.video.surface;
        let rung_json = |rung: Rung| {
            // An agent's desktop has no native rung.
            if rung == Rung::Native && (self.agent.is_some() || self.watched.is_some()) {
                return serde_json::Value::Null;
            }
            let r = &self.video.rungs[rung.index()];
            let wanted = self.wanted(rung);
            let level = match rung {
                Rung::Native => WatchLevel::Full,
                Rung::Watch => self.video.watch_level,
            };
            let units = if wanted {
                rung_units(rung, level, surface)
            } else {
                0
            };
            let slots = self
                .slots
                .values()
                .filter(|s| s.conn.is_some() && self.rung_of(s) == Some(rung))
                .count();
            let last_key_ms = r
                .last_key
                .map(|t| t.saturating_duration_since(self.opened_at).as_millis() as u64);
            serde_json::json!({
                "wanted": wanted,
                "level": level.name(),
                "units": units,
                "slots": slots,
                "key_frames": r.key_frames,
                "join_requests": r.join_requests,
                "last_key_ms": last_key_ms,
                "gateway_ms": r.gateway_json(),
                // The native rung's rate control, null before its first access unit,
                // with the link of the slot on the rung (its WSS writer's rate, chunk and unsent
                // bytes).
                "rate": match rung {
                    Rung::Native => self.video.rate.as_ref().map(|r| {
                        let mut json = r.json();
                        json["link"] = self
                            .slots
                            .values()
                            .find(|s| self.takes(s, Rung::Native))
                            .and_then(|s| s.conn.as_ref())
                            .map_or(serde_json::Value::Null, |(_, l)| l.transport.json());
                        json
                    }),
                    Rung::Watch => None,
                },
                // The native rung's pace for a viewer that shows its pictures late.
                "late": (rung == Rung::Native).then(|| self.video.late.json(Instant::now())),
                // The watch rung's bits a second over the last second: of the base layer, then
                // with the middle one, then of every layer (null on the native rung).
                "layers_bps": (rung == Rung::Watch)
                    .then(|| self.video.watch_layers.bps(Instant::now())),
            })
        };
        let rungs = serde_json::json!({
            "native": rung_json(Rung::Native),
            "watch": rung_json(Rung::Watch),
        });
        let mut slots: Vec<(&String, &Slot)> = self
            .slots
            .iter()
            .filter(|(_, s)| s.conn.is_some())
            .collect();
        slots.sort_by_key(|(_, s)| s.number);
        let slots: Vec<serde_json::Value> = slots
            .into_iter()
            .map(|(_, s)| {
                let rung = self.rung_of(s);
                let state = rung.map(|_| s.rung_state());
                serde_json::json!({
                    "number": s.number,
                    "egress": s.egress.as_str(),
                    "rung": rung.map(Rung::name),
                    "state": state,
                    "dropped": s.dropped,
                    "dropped_middle": s.dropped_middle,
                    // null before its first access
                    // unit of the watch rung.
                    "link": s.link.as_ref().map(|l| l.json()),
                    "frame_streams": s.conn.as_ref()
                        .and_then(|(_, l)| l.transport.frame_streams())
                        .map(crate::swp::FrameStreams::json),
                    "stills": s.stills,
                    "visibility": s.visibility.as_str(),
                })
            })
            .collect();
        let st = &self.video.stills;
        // `live_floor`: null until a person has handed a lease back.
        let live_floor = self
            .video
            .live_floor
            .map(|f| serde_json::json!({"still": f.still, "source": f.source}));
        let stills = serde_json::json!({
            "made": st.made,
            "sent": st.sent,
            "last_frame": st.last_frame(),
            "live_floor": live_floor,
        });
        let native = &self.video.rungs[Rung::Native.index()];
        let gateway = if native.started {
            native.gateway_json()
        } else {
            self.video.rungs[Rung::Watch.index()].gateway_json()
        };
        [rungs, serde_json::Value::Array(slots), stills, gateway]
    }
}

/// A watch slot was sent access unit `frame` of `layer` and `bytes` at `now`: its link counts it
/// in flight.
fn watch_sent(slot: &mut Slot, frame: u64, layer: usize, bytes: usize, now: Instant) {
    if let Some((generation, _)) = slot.conn.as_ref() {
        slot.link
            .get_or_insert_with(|| Box::new(super::rate::WatchLink::new(now)))
            .sent(*generation, frame, layer, bytes as u64, now);
    }
}

/// The next level the frame budget sets for the session's watch rung; never, without a place.
pub(super) async fn level_changed(budget: &mut Option<crate::budget::Place>) -> WatchLevel {
    let Some(place) = budget else {
        return std::future::pending().await;
    };
    if place.level.changed().await.is_err() {
        return std::future::pending().await;
    }
    *place.level.borrow_and_update()
}

/// The units a wanted rung counts at `level`: its picture, the desktop's `surface`
/// fitted into its box (1920 × 1080 before any picture), at 30 frames a second for the native
/// rung, and at its level's rate for the watch rung.
pub(crate) fn rung_units(rung: Rung, level: WatchLevel, surface: Option<(u16, u16)>) -> u32 {
    let picture = rung_picture(rung, surface);
    match rung {
        Rung::Native => crate::budget::native_units(picture),
        Rung::Watch => level.units(picture),
    }
}

/// A rung's picture for the budget: the desktop's `surface` fitted into the rung's box, or
/// 1920 × 1080 before any picture.
pub(crate) fn rung_picture(rung: Rung, surface: Option<(u16, u16)>) -> (u16, u16) {
    match surface {
        Some((w, h)) if w > 0 && h > 0 => {
            let g = salsa_ipc::encode::Geometry::fit(w, h, rung.fit_box());
            (g.picture_width, g.picture_height)
        }
        _ => salsa_ipc::encode::WATCH_BOX,
    }
}
