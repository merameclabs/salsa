//! The native rung under constraint (`docs/design/display-and-media.md` §7.2: "drop encoder
//! input first, then fps, then resolution"). The edge drops the encoder's input first (its
//! window, and its hold over 64 KiB of its own queue); this is what comes after it, in
//! `salsa encode`, which alone knows what the link's rate buys the picture: the QP its low-delay
//! CBR ([`crate::cbr`]) picks.
//!
//! - **The steps:** every picture the desktop draws ([`STEPS`]' first), then at most 15 a second
//!   (the pace of text nobody types at already), then 15 of a picture fitted into half the full
//!   one's box (a quarter of its pixels: a new stream, with its `Config` and an IDR). Recovery
//!   goes back the same way. No step goes under 15 a second: at 10, a page that came back every
//!   2 s (`desktop.cbr.links`'s resumes, each half a second without pictures) saw under 8 a
//!   second, and half the pixels gain about twice what a third fewer pictures do.
//! - **Fewer, then smaller:** while the edge's rate holds the rung under the bitrate rule
//!   for the full picture, the content access units' QP over the last [`WINDOW`] (each weighed by
//!   the pixels it coded: a cursor's few at a fine QP say nothing of a scroll's) at [`HIGH_QP`] or
//!   more takes the next step: at that QP a moving picture is a smear, and fewer pictures each get
//!   more of the link (halving them is about 6 QPs finer), a quarter of the pixels about 12.
//! - **Back** one step when the window's QP, plus what the step back would cost it (6 × log2 of
//!   the pictures a second gained, 12 for the pixels), is at most [`UP_QP`]: the margin under
//!   [`HIGH_QP`] is the hysteresis, and the cost is the model's at the same content, which a step
//!   down rarely gains in full (pictures further apart move further, and a smaller picture of text
//!   is denser), so the estimate errs on the side of staying. A step back taken down again within
//!   [`PROBE`] doubles the wait before the next, to at most [`UP_WAIT_MAX`]; one that holds that
//!   long brings it back to [`WINDOW`]. A rate at the rule or over it, or none (the edge doesn't
//!   pace the rung), is no constraint: the rung goes back to every picture at once.
//! - **A still screen is shown whole:** a halved picture goes back to the whole one once no
//!   content access unit of more than [`STILL_PIXELS`] (a key typed, a cursor's blink) has gone
//!   out for [`STILL_BACK`]. The smaller picture buys a moving one its pictures a second; a
//!   screen that stopped has nothing to buy, and a quarter of its pixels is what a person then
//!   reads (text shown at half its size and scaled back up stayed so for as long as the
//!   screen was still, since a still screen gave the window nothing to judge). It keeps its
//!   pictures a second: the screen that moves again is judged again from there.
//! - **Evidence:** each step waits [`WINDOW`] at the step before it is judged, with at least
//!   [`MIN_UNITS`] content access units in the window, the first of them [`SPAN`] old: a still
//!   screen's refinements and key frames don't count, so a still screen keeps its step, and a
//!   moment's motion (a scroll of a second) doesn't take one.

use std::collections::VecDeque;
use std::time::Duration;

use tokio::time::Instant;

/// One step: the pictures a second at most (none: every picture the desktop draws), and whether
/// the picture is fitted into half the box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub fps: Option<u32>,
    pub halved: bool,
}

/// The steps, from none.
pub const STEPS: [Step; 3] = [
    Step {
        fps: None,
        halved: false,
    },
    Step {
        fps: Some(15),
        halved: false,
    },
    Step {
        fps: Some(15),
        halved: true,
    },
];

/// The pictures a second the CBR spends its rate on at the first step: the native rung's 30.
const FULL_FPS: u32 = 30;
/// The QP's window, and the least time at a step before it is judged.
pub const WINDOW: Duration = Duration::from_secs(3);
/// The content access units the window needs before it is judged.
pub const MIN_UNITS: usize = 8;
/// The window's first content access unit is at least this old before it is judged: the QP has
/// been where it is for several seconds of content, not for a scroll's first few pictures.
pub const SPAN: Duration = Duration::from_millis(2700);
/// The window's QP at this or over takes a step down: the CBR's QP near its top (51).
pub const HIGH_QP: f64 = 44.0;
/// The window's QP, plus what a step back would cost it, at this or under takes it.
pub const UP_QP: f64 = 40.0;
/// A step back taken down again within this doubles the wait before the next.
pub const PROBE: Duration = Duration::from_secs(6);
/// The longest that wait doubles to.
pub const UP_WAIT_MAX: Duration = Duration::from_secs(24);
/// A halved picture goes back to the whole one this long after the last content access unit of
/// more than [`STILL_PIXELS`].
pub const STILL_BACK: Duration = Duration::from_millis(400);
/// A content access unit of at most this many pixels is no motion: 128 × 128, a line of typed
/// text or a cursor.
pub const STILL_PIXELS: f64 = 128.0 * 128.0;
/// The least pixels a content access unit weighs, as the CBR's model counts them.
const MIN_PIXELS: f64 = 4096.0;

/// The native rung's step under constraint.
#[derive(Debug, Clone)]
pub struct Constraint {
    step: usize,
    /// When the rung came to its step (or its constraint began).
    since: Option<Instant>,
    /// (when, (QP, pixels)) of the content access units of the last [`WINDOW`] at the step.
    units: VecDeque<(Instant, (u8, f64))>,
    /// How long after a step down the next step back waits, at least.
    up_wait: Duration,
    /// When the last step back was taken.
    last_up: Option<Instant>,
    /// The last content access unit of more than [`STILL_PIXELS`].
    moving: Option<Instant>,
    /// Steps taken down and back, for the stats.
    downs: u64,
    ups: u64,
}

impl Default for Constraint {
    fn default() -> Self {
        Self {
            step: 0,
            since: None,
            units: VecDeque::new(),
            up_wait: WINDOW,
            last_up: None,
            moving: None,
            downs: 0,
            ups: 0,
        }
    }
}

impl Constraint {
    /// The step it is at.
    pub fn step(&self) -> Step {
        STEPS[self.step]
    }

    /// The pictures a second the CBR spends its rate on: the step's, or 30.
    pub fn fps(&self) -> u32 {
        self.step().fps.unwrap_or(FULL_FPS)
    }

    /// The least time between access units with new content, at a step that has one.
    pub fn interval(&self) -> Option<Duration> {
        self.step().fps.map(|fps| Duration::from_secs(1) / fps)
    }

    /// A content access unit went out at `now`, coding `pixels` at `qp`, while the rung was
    /// constrained.
    pub fn content(&mut self, now: Instant, qp: u8, pixels: f64) {
        self.units.push_back((now, (qp, pixels.max(MIN_PIXELS))));
        if pixels > STILL_PIXELS {
            self.moving = Some(now);
        }
    }

    /// When a halved picture goes back to the whole one if the screen stays still
    /// ([`STILL_BACK`]): the stream judges it then, with no access unit to wake it.
    pub fn still_at(&self) -> Option<Instant> {
        let since = self.since.filter(|_| self.step().halved)?;
        Some(self.moving.map_or(since, |m| m.max(since)) + STILL_BACK)
    }

    /// The window's QP at `now`, each content access unit weighed by its pixels, once it has
    /// [`MIN_UNITS`] over [`SPAN`].
    fn qp(&self, now: Instant) -> Option<f64> {
        let &(first, _) = self.units.front()?;
        if self.units.len() < MIN_UNITS || now < first + SPAN {
            return None;
        }
        let (sum, weight) = self
            .units
            .iter()
            .fold((0.0, 0.0), |(s, w), &(_, (qp, px))| {
                (s + f64::from(qp) * px, w + px)
            });
        Some(sum / weight)
    }

    /// What a step back from the step it is at costs the QP, by the model (bytes ∝ pixels ×
    /// 2^(-QP / 6)): 6 × log2 of the pictures a second it gains, and 12 for four times the
    /// pixels.
    fn up_cost(&self) -> f64 {
        let (from, to) = (STEPS[self.step], STEPS[self.step - 1]);
        let fps = |s: Step| f64::from(s.fps.unwrap_or(FULL_FPS));
        let pixels = if from.halved && !to.halved { 12.0 } else { 0.0 };
        6.0 * (fps(to) / fps(from)).log2() + pixels
    }

    fn moved(&mut self, now: Instant, to: usize) {
        self.step = to;
        self.since = Some(now);
        self.units.clear();
    }

    /// Judges the step at `now`; `constrained` while the edge's rate holds the rung under the
    /// rule for its full picture. True when the step moved.
    pub fn judge(&mut self, now: Instant, constrained: bool) -> bool {
        if !constrained {
            self.since = None;
            self.units.clear();
            if self.step == 0 {
                return false;
            }
            self.moved(now, 0);
            self.since = None;
            self.ups += 1;
            return true;
        }
        let since = *self.since.get_or_insert(now);
        while self
            .units
            .front()
            .is_some_and(|&(t, _)| now.duration_since(t) > WINDOW)
        {
            self.units.pop_front();
        }
        if self.still_at().is_some_and(|at| now >= at) {
            // A still screen is shown whole.
            self.moved(now, self.step - 1);
            self.ups += 1;
            return true;
        }
        if self.last_up.is_some_and(|t| now >= t + PROBE) {
            // The last step back held.
            self.last_up = None;
            self.up_wait = WINDOW;
        }
        let Some(qp) = self.qp(now).filter(|_| now >= since + WINDOW) else {
            return false;
        };
        // (A picture is halved for what moves: a still screen's small changes at the top QP,
        // which would bring back the half picture it was just shown whole from, take no such
        // step.)
        let still = self.moving.is_none_or(|t| now >= t + STILL_BACK);
        let down = self.step + 1 < STEPS.len() && !(STEPS[self.step + 1].halved && still);
        if qp >= HIGH_QP && down {
            if self.last_up.take().is_some() {
                // The step back was one the link couldn't carry.
                self.up_wait = (self.up_wait * 2).min(UP_WAIT_MAX);
            }
            self.moved(now, self.step + 1);
            self.downs += 1;
            true
        } else if self.step > 0 && qp + self.up_cost() <= UP_QP && now >= since + self.up_wait {
            self.moved(now, self.step - 1);
            self.last_up = Some(now);
            self.ups += 1;
            true
        } else {
            false
        }
    }

    /// The stats' `constraint` at `now`: the step's pictures a second (null: every one) and
    /// whether the picture is halved, the window's QP, and the steps taken down and back.
    pub fn json(&self, now: Instant) -> serde_json::Value {
        let step = self.step();
        serde_json::json!({
            "step": self.step,
            "fps": step.fps,
            "halved": step.halved,
            "qp": self.qp(now).map(|q| (q * 10.0).round() / 10.0),
            "downs": self.downs,
            "ups": self.ups,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `n` content access units of `qp`, one every `every`, each of a whole 1024 × 768 picture,
    /// judged as each goes: the steps taken, in order.
    fn feed(
        c: &mut Constraint,
        now: &mut Instant,
        qp: u8,
        for_: Duration,
        every: Duration,
    ) -> Vec<usize> {
        let mut moves = Vec::new();
        let end = *now + for_;
        while *now < end {
            c.content(*now, qp, 1024.0 * 768.0);
            if c.judge(*now, true) {
                moves.push(c.step);
            }
            *now += every;
        }
        moves
    }

    /// The same, until the first step: the step it took, if any within `for_`.
    fn until_move(
        c: &mut Constraint,
        now: &mut Instant,
        qp: u8,
        for_: Duration,
        every: Duration,
    ) -> Option<usize> {
        let end = *now + for_;
        while *now < end {
            c.content(*now, qp, 1024.0 * 768.0);
            let moved = c.judge(*now, true);
            *now += every;
            if moved {
                return Some(c.step);
            }
        }
        None
    }

    const FRAME: Duration = Duration::from_millis(33);

    /// A QP near the top for a window takes a step: 15 a second, then a halved picture, each
    /// after a window of its own; no further.
    #[test]
    fn a_qp_near_the_top_takes_fewer_pictures_then_a_smaller_one() {
        let mut now = Instant::now();
        let mut c = Constraint::default();
        // Under a window: nothing yet.
        assert!(feed(&mut c, &mut now, 51, Duration::from_millis(2900), FRAME).is_empty());
        let moves = feed(&mut c, &mut now, 51, Duration::from_secs(20), FRAME);
        assert_eq!(moves, vec![1, 2], "{c:?}");
        assert_eq!(c.step(), STEPS[2]);
        assert_eq!(c.interval(), Some(Duration::from_secs(1) / 15));
        assert_eq!(c.fps(), 15);
    }

    /// A QP under the top keeps every picture, whatever its window; a cursor's small access units
    /// at a fine QP don't hold a smeared scroll's step back.
    #[test]
    fn the_qp_is_the_pixels_not_the_count() {
        let mut now = Instant::now();
        let mut c = Constraint::default();
        assert!(feed(&mut c, &mut now, 43, Duration::from_secs(10), FRAME).is_empty());
        // A scroll at QP 50, a cursor's blink at QP 20 between each two of its pictures.
        let mut moves = Vec::new();
        for i in 0..200 {
            let (qp, px) = if i % 2 == 0 {
                (50, 600.0 * 520.0)
            } else {
                (20, 256.0)
            };
            c.content(now, qp, px);
            if c.judge(now, true) {
                moves.push(c.step);
            }
            now += Duration::from_millis(16);
        }
        assert_eq!(moves.first(), Some(&1), "{c:?}");
    }

    /// Back one step at a time when the QP and the step's cost leave the margin; a QP that would
    /// sit just over the top again at the step before stays.
    #[test]
    fn back_up_with_a_margin() {
        let mut now = Instant::now();
        let mut c = Constraint::default();
        feed(&mut c, &mut now, 51, Duration::from_secs(10), FRAME);
        assert_eq!(c.step, 2);
        let (fifteenth, ten_s, four_s) = (
            Duration::from_millis(66),
            Duration::from_secs(10),
            Duration::from_secs(4),
        );
        // Halved, QP 30: full size would be about 42, over the margin.
        assert_eq!(until_move(&mut c, &mut now, 30, ten_s, fifteenth), None);
        // QP 27: about 39 at full size.
        assert_eq!(until_move(&mut c, &mut now, 27, four_s, fifteenth), Some(1));
        // At 15 a second, QP 35: about 41 at 30, over the margin.
        assert_eq!(until_move(&mut c, &mut now, 35, ten_s, fifteenth), None);
        // QP 34: exactly 40 at 30.
        assert_eq!(until_move(&mut c, &mut now, 34, four_s, fifteenth), Some(0));
        assert_eq!(c.interval(), None);
    }

    /// A step back the link can't carry (the QP is at the top again within [`PROBE`]) doubles the
    /// wait before the next: a link just under a step tries it less and less often.
    #[test]
    fn a_step_back_that_fails_waits_longer_next_time() {
        let mut now = Instant::now();
        let mut c = Constraint::default();
        feed(&mut c, &mut now, 51, Duration::from_secs(4), FRAME);
        assert_eq!(c.step, 1);
        let fifteenth = Duration::from_millis(66);
        let mut ups = Vec::new();
        // Each try: 15 a second at QP 33 says 30 would do; 30 a second is at QP 46.
        for _ in 0..4 {
            let start = now;
            while c.step == 1 {
                feed(&mut c, &mut now, 33, fifteenth, fifteenth);
            }
            ups.push(now.duration_since(start));
            while c.step == 0 {
                feed(&mut c, &mut now, 46, FRAME, FRAME);
            }
        }
        let secs: Vec<u64> = ups.iter().map(|d| d.as_secs_f64().round() as u64).collect();
        assert_eq!(secs, vec![3, 6, 12, 24], "{ups:?}");
    }

    /// No constraint (the rate at the rule or over it, or none) is every picture at once; a still
    /// screen (no content access units, or only a cursor's and a typed key's) keeps its
    /// pictures a second, and is shown whole: a halved picture goes back to the whole one 400 ms
    /// after the screen stopped, and stays there.
    #[test]
    fn no_constraint_is_every_picture_and_a_still_screen_keeps_its_step() {
        let mut now = Instant::now();
        let mut c = Constraint::default();
        let ten_s = Duration::from_secs(10);
        assert_eq!(until_move(&mut c, &mut now, 51, ten_s, FRAME), Some(1));
        assert_eq!(until_move(&mut c, &mut now, 51, ten_s, FRAME), Some(2));
        // (`until_move` stepped the clock one frame past the move.)
        assert_eq!(c.still_at(), Some(now - FRAME + STILL_BACK));
        let mut moves = Vec::new();
        for i in 0..100 {
            now += Duration::from_millis(100);
            // A cursor blinks all the while, at the top QP: it is no motion.
            c.content(now, 51, 16.0 * 16.0);
            if c.judge(now, true) {
                moves.push((i, c.step));
            }
        }
        assert_eq!(moves, [(3, 1)], "whole after 400 ms, then as it is");
        assert_eq!(c.still_at(), None);
        assert!(c.judge(now, false));
        assert_eq!(c.step(), STEPS[0]);
        assert!(!c.judge(now, false));
    }
}
