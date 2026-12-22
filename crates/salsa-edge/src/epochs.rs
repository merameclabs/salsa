//! Forced `Epoch`s and their budget: pure, on the caller's clock.
//!
//! A `full` rdp session's opener who asked for passthrough and is on V (a *returning primary*)
//! comes back to passthrough at the session's next `Epoch`. When none comes on its own, the hub
//! forces one, by asking the adapter for an in-channel reset (`ToAdapter::NewEpoch`), when all
//! of these hold ([`Epochs::may_force`]):
//! 1. a returning primary exists, and has been sent its V key frame (the hub checks both);
//! 2. the host is *capable*: no `EpochAnswer{started: false}` has come in this session, and no
//!    `NewEpoch` went unanswered for its mode's time ([`RdpEpochs::answer_timeout`]);
//! 3. no `NewEpoch` waits for its answer;
//! 4. **the time rule:** no forced `Epoch` started in the last [`FORCED_EVERY`];
//! 5. **the bytes rule:** the repaint bytes of the forced `Epoch`s started in the last hour, plus
//!    this one's estimate (the latest `Epoch`'s cost), are at most [`FORCED_SHARE`] of the display
//!    stream's bytes over the last hour. It doesn't apply when no forced `Epoch` started in the
//!    last hour: read alone it would keep a quiet desktop, or a session's first minutes, on V;
//! 6. **an idle moment:** no input in the last [`IDLE`], or the primary has been returning for
//!    [`IDLE_WAIT`].
//!
//! A lease hand-over on an agent's rdp desktop makes the next `Epoch` a natural one
//! (`display-and-media.md` §7.3): until the stream's next
//! `Epoch`, rules 4 and 5 don't hold the new holder's return back ([`Epochs::handed_over`]). The
//! `Epoch` the hub asks for then counts as forced, for the rules that follow it.
//!
//! All of this only in a session whose [`RdpEpochs`] makes `Epoch`s:
//! a target whose stored readiness data says its host resets in-channel when asked
//! as the session's profile (`salsa rdp probe --epoch`), `InChannel`; and since ARC, one whose
//! probe found it doesn't, `Reconnect`: a Windows host doesn't reset on a re-advertise (Server
//! 2016 doesn't answer; 2025 confirms, then corrupts or ends the session), so the adapter makes
//! the `Epoch` by an ARC reconnect. With `Off`, a target never probed with `--epoch`, the hub
//! never forces an `Epoch` ([`Epochs::may_force`] is false): a returning primary comes back only
//! at an `Epoch` the host makes itself, and otherwise stays on V.
//!
//! The numbers: the display stream's bytes are every channel-16 byte the adapter sent, kept over
//! a sliding hour by the minute; an `Epoch`'s cost is its channel-16 bytes from the `Epoch`
//! through its epoch's first `FrameEnd`.

use std::collections::VecDeque;
use std::time::Duration;

use tokio::time::Instant;

use crate::primary::tenth_ms;

/// Whether the hub may force an `Epoch` in a session, and how the adapter makes it: from the
/// target's stored readiness data (`salsa rdp probe --epoch`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RdpEpochs {
    /// The hub never forces an `Epoch`: a returning primary comes back to passthrough only at an
    /// `Epoch` the host makes itself (a new capabilities confirm, then a `ResetGraphics`), and
    /// otherwise stays on V. No Windows Server makes one, a resize included.
    #[default]
    Off,
    /// Forced `Epoch`s, for a host whose probe found that a re-advertise asked as the
    /// session's profile resets in-channel.
    InChannel,
    /// An ARC reconnect makes each `Epoch` (PLAN §5.1), for a host whose probe found that a
    /// re-advertise asked as the session's profile doesn't reset in-channel: every Windows Server.
    Reconnect,
}

impl RdpEpochs {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::InChannel => "in-channel",
            Self::Reconnect => "reconnect",
        }
    }

    /// Whether the host makes an `Epoch` when asked: a joiner may promote a lean session, a
    /// display restart, and a returning primary's `Epoch` be forced.
    pub fn makes_epochs(self) -> bool {
        self != Self::Off
    }

    /// How long a `NewEpoch` may wait for its answer before it counts as refused: a reconnect's
    /// is the adapter's connection and graphics pipeline times, and a margin.
    pub fn answer_timeout(self) -> Duration {
        match self {
            Self::Off | Self::InChannel => ANSWER_TIMEOUT,
            Self::Reconnect => RECONNECT_ANSWER_TIMEOUT,
        }
    }
}

/// The time rule: at most one forced `Epoch` in this long.
pub(crate) const FORCED_EVERY: Duration = Duration::from_secs(600);
/// The bytes rule: forced `Epoch`s' repaints within this share of the hour's display bytes.
pub(crate) const FORCED_SHARE: f64 = 0.05;
/// The sliding window of both sums.
pub(crate) const HOUR: Duration = Duration::from_secs(3600);
/// An idle moment: no input for this long.
pub(crate) const IDLE: Duration = Duration::from_secs(1);
/// Or a primary returning this long.
pub(crate) const IDLE_WAIT: Duration = Duration::from_secs(10);
/// A `NewEpoch` unanswered this long counts as refused.
pub(crate) const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
/// An ARC reconnect's: the adapter's 15 s to connect, its 10 s for the graphics pipeline, 5 more.
pub(crate) const RECONNECT_ANSWER_TIMEOUT: Duration = Duration::from_secs(30);
/// The display bytes are kept by the minute.
const MINUTE: Duration = Duration::from_secs(60);
/// While the bytes rule refuses, the rules are looked at again at least this often: the hour's
/// bytes grow by the minute.
const BYTES_RECHECK: Duration = Duration::from_secs(60);

/// A forced `Epoch` that started: when its `NewEpoch` went, and its repaint's bytes once its
/// first `FrameEnd` came.
#[derive(Debug, Clone, Copy)]
struct Forced {
    at: Instant,
    cost: Option<u64>,
}

/// The latest `Epoch` of the display stream, measured from it through its first `FrameEnd`.
#[derive(Debug, Clone, Copy)]
struct Latest {
    /// The `NewEpoch` that waited for its answer when it came, if one did.
    asked_at: Option<Instant>,
    bytes: u64,
    /// When its first `FrameEnd` came: its cost is then `bytes`.
    ended: Option<Instant>,
    /// Its answer said it was ours: a forced `Epoch`.
    forced: bool,
}

/// A session's `Epoch`s, and its forced ones' budget.
#[derive(Debug)]
pub(crate) struct Epochs {
    opened: Instant,
    /// `[rdp] epochs`: `Off` forces none.
    mode: RdpEpochs,
    /// The `Epoch`s in the display stream, the first included.
    count: u64,
    forced: u64,
    refused: u64,
    /// `None` before the first answer.
    capable: Option<bool>,
    /// When the `NewEpoch` that waits for its answer went.
    asking: Option<Instant>,
    /// When the latest forced `Epoch`'s `NewEpoch` went.
    last_forced: Option<Instant>,
    /// The forced `Epoch`s of the last hour, oldest first.
    hour_forced: VecDeque<Forced>,
    /// The display stream's bytes, by the minute since the session opened, oldest first.
    minutes: VecDeque<(u64, u64)>,
    latest: Option<Latest>,
    /// The latest `Epoch`'s cost: the next forced one's estimate.
    last_cost: Option<u64>,
    /// From the latest forced `Epoch`'s `NewEpoch` to its epoch's first `FrameEnd`.
    last_reset: Option<Duration>,
    /// Since when a returning primary has waited, if one does.
    returning_since: Option<Instant>,
    /// The newest input from any viewer.
    last_input: Option<Instant>,
    /// A lease hand-over came since the stream's last `Epoch`.
    hand_over: bool,
}

impl Epochs {
    pub(crate) fn new(opened: Instant, mode: RdpEpochs) -> Self {
        Self {
            opened,
            mode,
            count: 0,
            forced: 0,
            refused: 0,
            capable: None,
            asking: None,
            last_forced: None,
            hour_forced: VecDeque::new(),
            minutes: VecDeque::new(),
            latest: None,
            last_cost: None,
            last_reset: None,
            returning_since: None,
            last_input: None,
            hand_over: false,
        }
    }

    /// One channel-16 message of `len` bytes, read at `now`: an `Epoch`, a `FrameEnd`, or another.
    pub(crate) fn message(&mut self, now: Instant, len: u64, epoch: bool, frame_end: bool) {
        let minute = self.minute(now);
        match self.minutes.back_mut() {
            Some((m, bytes)) if *m == minute => *bytes += len,
            _ => self.minutes.push_back((minute, len)),
        }
        self.expire(now);
        if epoch {
            self.count += 1;
            self.hand_over = false;
            self.latest = Some(Latest {
                asked_at: self.asking,
                bytes: 0,
                ended: None,
                forced: false,
            });
        }
        let Some(latest) = self.latest.as_mut().filter(|l| l.ended.is_none()) else {
            return;
        };
        latest.bytes += len;
        if frame_end {
            latest.ended = Some(now);
            self.last_cost = Some(latest.bytes);
            if latest.forced {
                self.forced_measured();
            }
        }
    }

    /// The latest `Epoch`, which the answer said was forced, has its cost and its time.
    fn forced_measured(&mut self) {
        let Some(latest) = self.latest else { return };
        let (Some(asked_at), Some(ended)) = (latest.asked_at, latest.ended) else {
            return;
        };
        self.last_reset = Some(ended.saturating_duration_since(asked_at));
        if let Some(f) = self
            .hour_forced
            .iter_mut()
            .rev()
            .find(|f| f.at == asked_at && f.cost.is_none())
        {
            f.cost = Some(latest.bytes);
        }
    }

    /// Whether the host refused a `NewEpoch` of this session, or didn't answer one: it makes no
    /// `Epoch` in-channel (a lean session refuses joiners then).
    pub(crate) fn incapable(&self) -> bool {
        self.capable == Some(false)
    }

    /// Whether a `NewEpoch` waits for its answer.
    pub(crate) fn asking(&self) -> bool {
        self.asking.is_some()
    }

    /// The hub sent `NewEpoch` at `now`.
    pub(crate) fn asked(&mut self, now: Instant) {
        self.asking = Some(now);
    }

    /// The adapter's `EpochAnswer`. `true` counts a forced `Epoch`, timed from its `NewEpoch`;
    /// `false` marks the host not capable for the rest of the session.
    pub(crate) fn answer(&mut self, started: bool) {
        let Some(asked_at) = self.asking.take() else {
            return;
        };
        if !started {
            self.refuse();
            return;
        }
        self.capable = Some(true);
        self.forced += 1;
        self.last_forced = Some(asked_at);
        self.hour_forced.push_back(Forced {
            at: asked_at,
            cost: None,
        });
        // The answer follows the batch that holds the `Epoch`: the latest is ours.
        if let Some(latest) = self
            .latest
            .as_mut()
            .filter(|l| l.asked_at == Some(asked_at))
        {
            latest.forced = true;
            if latest.ended.is_some() {
                self.forced_measured();
            }
        }
    }

    fn refuse(&mut self) {
        self.refused += 1;
        self.capable = Some(false);
    }

    /// No answer within the mode's time ([`RdpEpochs::answer_timeout`]) counts as `started:
    /// false`.
    pub(crate) fn answer_due(&self) -> Option<Instant> {
        self.asking.map(|at| at + self.mode.answer_timeout())
    }

    /// At `now`, past [`Self::answer_due`]: the host is refused. True if it was.
    pub(crate) fn answer_timed_out(&mut self, now: Instant) -> bool {
        if self.answer_due().is_none_or(|due| now < due) {
            return false;
        }
        self.asking = None;
        self.refuse();
        true
    }

    /// A lease hand-over: the time and bytes rules don't apply until the stream's next `Epoch`.
    pub(crate) fn handed_over(&mut self) {
        self.hand_over = true;
    }

    /// Input from any viewer, at `now`.
    pub(crate) fn input(&mut self, now: Instant) {
        self.last_input = Some(now);
    }

    /// Whether a returning primary exists now.
    pub(crate) fn set_returning(&mut self, now: Instant, returning: bool) {
        match (returning, self.returning_since) {
            (true, None) => self.returning_since = Some(now),
            (false, Some(_)) => self.returning_since = None,
            _ => {}
        }
    }

    pub(crate) fn returning(&self) -> bool {
        self.returning_since.is_some()
    }

    /// The display stream's bytes over the last hour.
    pub(crate) fn hour_bytes(&self, now: Instant) -> u64 {
        let first = self.first_minute(now);
        self.minutes
            .iter()
            .filter(|(m, _)| *m >= first)
            .map(|(_, b)| b)
            .sum()
    }

    /// The repaint bytes of the forced `Epoch`s started in the last hour: one whose repaint
    /// hasn't ended yet counts the estimate.
    pub(crate) fn forced_hour_bytes(&self, now: Instant) -> u64 {
        let estimate = self.last_cost.unwrap_or(0);
        self.hour_forced
            .iter()
            .filter(|f| now.saturating_duration_since(f.at) < HOUR)
            .map(|f| f.cost.unwrap_or(estimate))
            .sum()
    }

    /// The minute since the session opened that `now` falls in.
    fn minute(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.opened).as_secs() / MINUTE.as_secs()
    }

    /// The first minute of the sliding hour that ends at `now`.
    fn first_minute(&self, now: Instant) -> u64 {
        (self.minute(now) + 1).saturating_sub(HOUR.as_secs() / MINUTE.as_secs())
    }

    /// Drops what has left the hour.
    fn expire(&mut self, now: Instant) {
        let first = self.first_minute(now);
        while self.minutes.front().is_some_and(|(m, _)| *m < first) {
            self.minutes.pop_front();
        }
        while self
            .hour_forced
            .front()
            .is_some_and(|f| now.saturating_duration_since(f.at) >= HOUR)
        {
            self.hour_forced.pop_front();
        }
    }

    /// The time rule's: the earliest a forced `Epoch` may start again.
    pub(crate) fn next_forced(&self) -> Option<Instant> {
        self.last_forced.map(|at| at + FORCED_EVERY)
    }

    /// The bytes rule at `now`.
    fn bytes_allow(&self, now: Instant) -> bool {
        let started = self
            .hour_forced
            .iter()
            .any(|f| now.saturating_duration_since(f.at) < HOUR);
        if !started {
            return true;
        }
        let spent = self.forced_hour_bytes(now) + self.last_cost.unwrap_or(0);
        spent as f64 <= FORCED_SHARE * self.hour_bytes(now) as f64
    }

    /// The idle rule at `now`.
    fn idle(&self, now: Instant) -> bool {
        self.last_input
            .is_none_or(|at| now.saturating_duration_since(at) >= IDLE)
            || self
                .returning_since
                .is_some_and(|at| now.saturating_duration_since(at) >= IDLE_WAIT)
    }

    /// Whether the hub may send `NewEpoch` now: rules 1–6, with `keyed` the returning slot having
    /// been sent its V key frame (rule 7, the hub's).
    pub(crate) fn may_force(&mut self, now: Instant, keyed: bool) -> bool {
        self.expire(now);
        keyed && self.earliest(now) == Some(now)
    }

    /// The next moment the rules could allow a forced `Epoch` that they don't allow at `now`,
    /// if one is waited for: for the run loop's wake. Rule 7's key frame wakes the hub itself.
    pub(crate) fn due(&self, now: Instant) -> Option<Instant> {
        self.earliest(now).filter(|&at| at > now)
    }

    /// Rules 1–6 from `now`, for [`Self::may_force`] and [`Self::due`] alike: `None` while rules
    /// 1–3 refuse, `now` itself when they all allow a forced `Epoch` now, and otherwise the next
    /// moment to look at them again (the time and idle rules' exact moment, the bytes rule's
    /// recheck).
    fn earliest(&self, now: Instant) -> Option<Instant> {
        // With `[rdp] epochs = "off"` nothing is forced, ever.
        if self.mode == RdpEpochs::Off
            || !self.returning()
            || self.capable == Some(false)
            || self.asking.is_some()
        {
            return None;
        }
        let mut at = now;
        if let Some(next) = self.next_forced().filter(|_| !self.hand_over) {
            at = at.max(next);
        }
        // Not idle: an input came within `IDLE`, and the primary returns for less than
        // `IDLE_WAIT`. The sooner of the two ends it.
        if !self.idle(at)
            && let (Some(input), Some(since)) = (self.last_input, self.returning_since)
        {
            at = at.max((input + IDLE).min(since + IDLE_WAIT));
        }
        if !self.hand_over && !self.bytes_allow(at) {
            // The hour's oldest forced `Epoch` ages out, or the bytes grow: look again.
            let ages_out = self.hour_forced.front().map(|f| f.at + HOUR);
            let recheck = at + BYTES_RECHECK;
            at = ages_out.map_or(recheck, |a| a.min(recheck)).max(at);
        }
        Some(at)
    }

    /// `at` in the dev stats' times: ms since the session opened.
    pub(crate) fn ms(&self, at: Instant) -> f64 {
        tenth_ms(at.saturating_duration_since(self.opened))
    }

    /// The dev stats' `video.epochs`: times in ms since the session opened.
    pub(crate) fn json(&self, now: Instant) -> serde_json::Value {
        let ms = |at: Instant| self.ms(at);
        serde_json::json!({
            "mode": self.mode.as_str(),
            "count": self.count,
            "forced": self.forced,
            "refused": self.refused,
            "capable": self.capable,
            "asking": self.asking.is_some(),
            "returning": self.returning(),
            // The time rule's next moment, from the same number, so that it reads exactly
            // `last_forced_ms` + 600,000.
            "last_forced_ms": self.last_forced.map(ms),
            "next_forced_ms": self.last_forced.map(|at| ms(at) + FORCED_EVERY.as_secs_f64() * 1000.0),
            "last_cost": self.last_cost,
            "last_reset_ms": self.last_reset.map(tenth_ms),
            "hour_bytes": self.hour_bytes(now),
            "forced_hour_bytes": self.forced_hour_bytes(now),
        })
    }
}

#[cfg(test)]
#[path = "epochs_tests.rs"]
mod tests;
