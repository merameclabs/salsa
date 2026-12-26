//! The stream's own low-delay CBR: while the edge's rate control holds a rung under the bitrate
//! rule, the viewer's link is the limit, and the stream picks each access unit's QP itself, which
//! OpenH264 codes with its own rate control off.
//!
//! OpenH264's rate control can't keep an access unit to a slow link's frame intervals: it codes a
//! key frame at QP 40 at most, and moves a frame's QP at most 4 from the last one's. On a
//! 1024 × 768 page of text at 300 kbit/s a join's key frame was 365 kB (ten seconds of the link)
//! and a scroll after a still screen began with frames of 271, 112 and 68 kB, against 1.25 kB an
//! interval.
//!
//! - **The VBV** is two frame intervals of the link's bytes at the edge's rate: a content access
//!   unit targets one interval less half of what the stream has queued on such a link
//!   ([`Cbr::target`]), at least half an interval, so that one over its target is made up for by
//!   the next ones and the queue empties between access units. Dropping the encoder's input when
//!   the link falls behind stays the edge's (its window, which reads the bytes in flight on
//!   the real link, where the edge's rate is an estimate under it). A refinement, which only
//!   sharpens a still picture, waits until no more than one interval is queued
//!   ([`Cbr::refine_at`]).
//! - **A key frame** targets [`KEY_HOLD`] of the link, and one over [`KEY_OVER`] times that is
//!   coded again at the QP that would have fit (`stream`'s loop), up to QP 51.
//! - **The QP** comes from a model of each kind of access unit, with its `k` learnt from the last
//!   ones of the kind, those OpenH264's rate control picked included (so that the CBR takes up
//!   from where it left the stream). A key frame's or a content access unit's bytes are `k ×
//!   pixels × 2^(-QP / 6)`, the pixels a content access unit codes those of the damage since the
//!   last (the first after a refinement costs what a key frame's model says, if more). A
//!   refinement's are `k × pixels × (2^(-QP / 6) - 2^(-shown / 6))`, what coding the picture at
//!   its QP costs over what it cost at the QP it shows, so that a step costs more the finer it
//!   is: a step from QP 23 to 22 costs about 25 times one from 51 to 50. Its `k` still varies
//!   with the QP and the picture, so each run of refinements learns its own, from a guess. A
//!   refinement sharpens the still picture as far as [`REFINE_HOLD`] of the link pays for (what
//!   was queued has drained first), from one step to [`MAX_STEPS`]: one that the hold doesn't pay
//!   for goes if the model puts it within [`STEP_OVER`] holds, so that a slow link's picture
//!   sharpens too, and refinement ends where it doesn't, or at [`MIN_QP`] ([`Cbr::refines`],
//!   asked again as each refinement goes, at the rate then). On a slow link that is a coarser QP
//!   than on a fast one: a step of the whole picture there is most of a second.
//! - **Over the rule** OpenH264's rate control picks the QP, unless the CBR runs the encoder
//!   already: then the CBR keeps it, at the rule's rate, until a key frame's new encoder
//!   (`stream`'s `cbr_keeps`), since OpenH264's rate control takes up from the state it had.
//!
//! A content access unit over its target can't be coded again (the encoder has moved on to it):
//! the next ones' targets are smaller until the link has carried it, and the model learns from it.

use std::time::Duration;

use tokio::time::Instant;

/// A key frame's target: this much of the link's time. A join's or a resume's picture comes
/// within about this, coarse, and refinement sharpens it.
pub const KEY_HOLD: Duration = Duration::from_millis(250);
/// A key frame over this many times its target is coded again at a higher QP.
pub const KEY_OVER: f64 = 1.5;
/// A refinement's target: this much of the link's time, which a still screen leaves unused.
pub const REFINE_HOLD: Duration = Duration::from_millis(100);
/// A refinement goes at most this many steps of QP under what the picture shows, and the first
/// after other access units one: a refinement's cost per [`scale`] is learnt from the last one,
/// and was 4 times as much for a jump from QP 51 to 34 as for a step from 34 to 33.
pub const MAX_STEPS: u8 = 4;
/// A refinement whose target pays for no step goes one if the model puts it within this many
/// times [`REFINE_HOLD`] of the link, and refinement ends if not: a step of the whole picture
/// costs more the finer it is, and on a slow link a step at a fine QP is a second of the link.
pub const STEP_OVER: f64 = 1.5;
/// The least QP the CBR picks: finer costs a slow link more than it shows.
pub const MIN_QP: u8 = 18;
/// The QP a scene of text is coded at where the link pays for it ([`Cbr::scene_qp`]): the
/// step over the finest that a drag's moving picture is coded at, where text decodes within
/// 48 dB.
pub const SCENE_QP: u8 = 24;
/// A picture that shows less than this many QPs over the least isn't sharpened in bands: a step
/// that short the encoder codes little of.
pub const BAND_STEP: u8 = 4;
/// The least pixels a model counts, so that a damaged cursor isn't coded nearly losslessly.
const MIN_PIXELS: f64 = 4096.0;
/// The most a content access unit's QP is under the last one's: the model learns a frame's cost at
/// one QP, and a frame at QP 51, whose blocks are mostly skipped, says little of one at 45 (the
/// two alternated, 1 kB and 14 kB, on a scroll).
pub const MAX_DOWN: u8 = 3;
/// How much of `k` the last access unit of its kind makes.
const LEARN: f64 = 0.5;
/// A refinement under this much of what its model said teaches it nothing.
const CHEAP: f64 = 0.25;
/// A QP the model puts this little over a whole one is that one.
const ROUNDING: f64 = 1e-6;

/// What the CBR knows of an encoder before it has seen its access units: its first guesses, and
/// how a still picture is sharpened with it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Model {
    /// Each kind's first `k` ([`Cbr`]'s), until an access unit of the kind teaches it.
    pub k: [f64; 3],
    /// The least a refinement goes under the QP the picture shows, and the first after other
    /// access units goes this far: a finer step than the encoder codes anything for sharpens
    /// nothing.
    pub step: u8,
    /// The most a refinement goes under it ([`MAX_STEPS`], or more where the least step is).
    pub steps: u8,
    /// The least QP on a link that holds the stream at the bitrate rule or over it, where the
    /// CBR runs there too ([`MIN_QP`] under the rule): what a still picture settles at.
    pub finest: u8,
    /// A still picture is sharpened a band at a time: each refinement codes as much of what
    /// changed as its target pays for, straight at the least QP ([`Cbr::band`]), where the others
    /// code all of it a step finer. For an encoder that can be told which blocks to code.
    pub bands: bool,
}

impl Model {
    /// OpenH264: a busy desktop's costs (a page of text and a noisy wallpaper, at 1024 × 768),
    /// and refinement a QP at a time, which it codes.
    pub const H264: Self = Self {
        k: [20.0, 16.0, 8.0],
        step: 1,
        steps: MAX_STEPS,
        finest: MIN_QP,
        bands: false,
    };

    /// libaom's real-time AV1 with its screen-content tools, one layer. Its costs are lower, and fall far
    /// less with the QP than `2^(-QP / 6)` says on text (a 1280 × 800 desktop's key frame: 57 kB
    /// at QP 25, 42 at 38 and 27 at 50, a `k` of 1, 3 and 8; a refinement of a 640 × 360 one
    /// from QP 30 to 21 and on to 11, a `k` of 0.3 and 0.7), so the guesses are a middling QP's:
    /// the first key frame goes at about QP 25, under its target, and the model learns from it.
    /// And a refinement's steps are long: a
    /// picture coded again a few QPs finer is skipped whole (what the coarser quantizer left is
    /// under the finer one's threshold), and from about 12 QPs finer it is coded (at libaom's
    /// speed 9, which every picture but a key frame is coded at: from QP 49, nothing at 43, a
    /// thirtieth of the error gone at 41, a quarter at 38 and half at 36; from QP 41, nothing
    /// at 33 and a tenth at 31; from QP 31 and under, 5 QPs finer is coded). A step that long of a
    /// whole picture is more than a slow link's refinement may take (a 1024 × 768 desktop's from
    /// QP 26 to 18: 89 kB), so a one-layer stream, which libaom can be told the blocks to code
    /// of, is sharpened a band at a time: a refinement's `k` is then of a band taken from what
    /// the picture shows to the least QP (0.3 to 1.5: the guess is the most, so that the first
    /// band is no more than its target).
    pub const AV1: Self = Self {
        k: [2.0, 2.0, 1.5],
        step: 12,
        steps: 18,
        finest: 12,
        bands: true,
    };

    /// libaom with temporal layers (the watch rung): as [`Model::AV1`], but a refinement is the
    /// whole picture's, a long step at a time. Which blocks an access unit must code depends
    /// there on which earlier one it refers to, so libaom is told none.
    pub const AV1_LAYERS: Self = Self {
        k: [2.0, 2.0, 0.5],
        bands: false,
        ..Self::AV1
    };
}

/// What an access unit is, for its target and its model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Key,
    Content,
    Refine,
}

impl Kind {
    fn index(self) -> usize {
        self as usize
    }
}

/// One rung's CBR state.
#[derive(Debug, Clone)]
pub struct Cbr {
    /// The bytes sent that the link hadn't carried yet at `at`, at its rate.
    queued: f64,
    at: Option<Instant>,
    /// Each kind's `k`: a key frame's and a content access unit's bytes × 2^(QP / 6) per pixel
    /// coded, a refinement's bytes per pixel over 2^(-QP / 6) - 2^(-shown / 6). Until one is
    /// sent, a guess from a busy desktop's (a page of text and a noisy wallpaper, at 1024 × 768).
    k: [f64; 3],
    /// The QP of the last access unit: what the picture shows.
    shown: Option<u8>,
    /// The QP of the last content access unit.
    content: Option<u8>,
    /// The coarsest QP of the access units with new content since the picture was last settled
    /// ([`Cbr::settled`]): what a band not yet sharpened shows, at worst.
    coarse: Option<u8>,
    /// The last access unit was a refinement: the next content codes against a sharper picture
    /// than the ones its model learnt from, and costs about what a key frame does (a scroll after
    /// a still screen: 97 kB at the QP that the steady scroll's 7 kB said).
    refined: bool,
    /// Its encoder's.
    model: Model,
    /// The link holds the stream at the bitrate rule or over it ([`Cbr::unconstrained`]).
    unconstrained: bool,
}

impl Default for Cbr {
    fn default() -> Self {
        Self::new(Model::H264)
    }
}

/// A frame interval's bytes at `bps` and `fps`.
fn interval(bps: u32, fps: f32) -> f64 {
    f64::from(bps) / 8.0 / f64::from(fps)
}

impl Cbr {
    /// A stream's CBR on an encoder of `model`.
    pub fn new(model: Model) -> Self {
        Self {
            queued: 0.0,
            at: None,
            k: model.k,
            shown: None,
            content: None,
            coarse: None,
            refined: false,
            model,
            unconstrained: false,
        }
    }

    /// Its encoder's model.
    pub fn model(&self) -> &Model {
        &self.model
    }

    /// Whether the link holds the stream at the bitrate rule or over it: the CBR then runs at
    /// the rule's rate (on an encoder whose own rate control it doesn't leave the stream to), and
    /// its least QP is the model's `finest`.
    pub fn unconstrained(&mut self, unconstrained: bool) {
        self.unconstrained = unconstrained;
    }

    /// The picture has nothing left to sharpen: every block of it is settled.
    pub fn settled(&mut self) {
        self.coarse = None;
    }

    /// How much of the picture a refinement sharpens to the least QP within its target, in
    /// pixels, on a model of bands: at least [`MIN_PIXELS`]. The picture takes the first blocks
    /// of what changed that hold it.
    pub fn band(&self, now: Instant, bps: u32, fps: f32, floor: u8) -> f64 {
        let target = self.target(Kind::Refine, now, bps, fps);
        let least = self.least(floor);
        let coarse = self.coarse.unwrap_or(crate::backend::MAX_QP).max(least);
        let per_pixel = self.k[Kind::Refine.index()] * (scale(least) - scale(coarse));
        if per_pixel <= 0.0 {
            return f64::MAX;
        }
        (target / per_pixel).max(MIN_PIXELS)
    }

    /// The least QP it picks, over `floor`.
    pub fn least(&self, floor: u8) -> u8 {
        let least = if self.unconstrained {
            self.model.finest
        } else {
            MIN_QP
        };
        least.max(floor)
    }

    /// The bytes still queued at `now`, on a link of `bps` at `fps`: under nothing by what the
    /// link carried and the stream didn't send, an interval's at most. That credit is the next
    /// content access units' (a CBR makes its rate on average: an access unit under its target
    /// leaves bytes for the next, as one over it takes them).
    pub fn queued(&self, now: Instant, bps: u32, fps: f32) -> f64 {
        let carried = self.at.map_or(0.0, |at| {
            now.saturating_duration_since(at).as_secs_f64() * f64::from(bps) / 8.0
        });
        (self.queued - carried).max(-interval(bps, fps))
    }

    /// When a refinement may go, if it must wait (perhaps past): once no more than one frame
    /// interval is queued on a link of `bps`. A refinement uses what the link leaves unused.
    pub fn refine_at(&self, bps: u32, fps: f32) -> Option<Instant> {
        let over = self.queued - interval(bps, fps);
        let at = self.at?;
        (over >= 1.0).then(|| at + Duration::from_secs_f64(over * 8.0 / f64::from(bps)))
    }

    /// An access unit's target bytes, less half of what is queued, at least half an interval: a
    /// content access unit's an interval (and half the credit, if nothing is queued), a key
    /// frame's [`KEY_HOLD`] of the link and a refinement's [`REFINE_HOLD`] (each at least an
    /// interval). No more, so that the stream leaves the link's queue empty between access units:
    /// the edge's rate control grows the rate only while its queue is short.
    pub fn target(&self, kind: Kind, now: Instant, bps: u32, fps: f32) -> f64 {
        let i = interval(bps, fps);
        let queued = self.queued(now, bps, fps);
        let hold = |d: Duration| (f64::from(bps) / 8.0 * d.as_secs_f64()).max(i);
        let (full, queued) = match kind {
            Kind::Key => (hold(KEY_HOLD), queued.max(0.0)),
            Kind::Content => (i, queued),
            Kind::Refine => (hold(REFINE_HOLD), queued.max(0.0)),
        };
        (full - queued / 2.0).max(i / 2.0)
    }

    /// The QP that the model says codes `pixels` of `kind` in its target, from [`MIN_QP`] (or
    /// `floor`, if higher) to 51; a content access unit's no more than [`MAX_DOWN`] under the last
    /// one's. A refinement's is as far under what the picture shows as its target pays for, from
    /// the model's least step ([`STEP_OVER`], [`Self::refines`]) to its most ([`MAX_STEPS`] on
    /// OpenH264), and never under the least.
    pub fn qp(&self, kind: Kind, pixels: f64, now: Instant, bps: u32, fps: f32, floor: u8) -> u8 {
        let target = self.target(kind, now, bps, fps);
        let least = self.least(floor);
        let pixels = pixels.max(MIN_PIXELS);
        match (kind, self.shown) {
            // A band, straight at the least.
            (Kind::Refine, _) if self.model.bands => least,
            (Kind::Refine, Some(shown)) => {
                let per_pixel = target / (self.k[kind.index()] * pixels) + scale(shown);
                let qp = (-6.0 * per_pixel.log2() - ROUNDING).ceil();
                let steps = if self.refined {
                    self.model.steps
                } else {
                    self.model.step
                };
                let finest = shown.saturating_sub(steps).max(least);
                let most = shown.saturating_sub(self.model.step).max(least);
                qp.clamp(f64::from(finest), f64::from(most)) as u8
            }
            (Kind::Content, _) => {
                // (A stream sharpened in bands codes only what is new in a content access unit.)
                let k = match self.refined && !self.model.bands {
                    true => self.k[Kind::Content.index()].max(self.k[Kind::Key.index()]),
                    false => self.k[Kind::Content.index()],
                };
                let qp = qp_for(k * pixels, target, least);
                self.content
                    .map_or(qp, |c| qp.max(c.saturating_sub(MAX_DOWN)))
            }
            // A refinement of nothing shown codes the picture whole.
            _ => qp_for(self.k[Kind::Key.index()] * pixels, target, least),
        }
    }

    /// The QP of a content access unit that is a scene of text by itself (a window closed over
    /// a page, a page turned: [`crate::stream`] says which): what a key frame's target pays
    /// for ([`KEY_HOLD`] of the link, less the queue), where that is [`SCENE_QP`] or finer; else
    /// [`SCENE_QP`] if twice that target pays for it, and what twice pays for if not. A content
    /// access unit's own target is an interval of the link, which on 1 Mbit/s coded such a
    /// scene at a QP whose text nobody reads (a third of a megapixel of small type in 7 kB),
    /// to be made good a part at a time over the two seconds after. At [`SCENE_QP`] text
    /// decodes within 48 dB of the screen.
    pub fn scene_qp(&self, pixels: f64, now: Instant, bps: u32, fps: f32, floor: u8) -> u8 {
        let least = self.least(floor);
        let k_pixels = self.k[Kind::Content.index()] * pixels.max(MIN_PIXELS);
        let target = self.target(Kind::Key, now, bps, fps);
        let qp = qp_for(k_pixels, target, least);
        if qp <= SCENE_QP {
            return qp;
        }
        qp_for(k_pixels, 2.0 * target, least).max(SCENE_QP)
    }

    /// Whether a refinement of `pixels` would sharpen the picture within the link of `bps`:
    /// what it shows is over the least QP, and the model puts its least step under it within
    /// [`STEP_OVER`] times [`REFINE_HOLD`] of the link.
    pub fn refines(&self, pixels: f64, bps: u32, floor: u8) -> bool {
        let least = self.least(floor);
        if self.model.bands {
            // A band always fits: what is left is sharpened while it shows a QP that a step to
            // the least sharpens.
            return self.coarse.is_some_and(|c| c >= least + BAND_STEP);
        }
        let Some(shown) = self.shown.filter(|&shown| shown > least) else {
            return false;
        };
        let to = shown.saturating_sub(self.model.step).max(least);
        let step =
            self.k[Kind::Refine.index()] * pixels.max(MIN_PIXELS) * (scale(to) - scale(shown));
        step <= STEP_OVER * f64::from(bps) / 8.0 * REFINE_HOLD.as_secs_f64()
    }

    /// An access unit of `kind`, coding `pixels` at `qp`, went out at `now` with `bytes`.
    #[allow(clippy::too_many_arguments)]
    pub fn sent(
        &mut self,
        kind: Kind,
        pixels: f64,
        qp: u8,
        bytes: usize,
        now: Instant,
        bps: u32,
        fps: f32,
    ) {
        self.queued = self.queued(now, bps, fps) + bytes as f64;
        self.at = Some(now);
        let pixels = pixels.max(MIN_PIXELS);
        // What a refinement sharpened showed before: a band's, the coarsest QP since the picture
        // was settled.
        let from = if self.model.bands {
            self.coarse
        } else {
            self.shown
        };
        let k = match (kind, from) {
            (Kind::Refine, Some(shown)) if shown > qp => {
                let k = bytes as f64 / pixels / (scale(qp) - scale(shown));
                // One far under the model says little of the next: the encoder kept most of the
                // picture (a step from QP 51 to 50 was 24 bytes, the next four 22 kB).
                (k >= CHEAP * self.k[Kind::Refine.index()]).then_some(k)
            }
            // A refinement at the QP shown says nothing of a step's cost.
            (Kind::Refine, _) => None,
            _ => Some(bytes as f64 * 2f64.powf(f64::from(qp) / 6.0) / pixels),
        };
        if kind != Kind::Refine {
            // A refinement's cost per scale depends on the QP it reaches (on the tests' desktop
            // of text, about 20 at QP 46 and 2.5 at QP 23) and on the picture: each run of
            // refinements learns its own from the guess, as it sharpens. What the last run
            // learnt at its finest QP once kept every key frame after the first at QP 51 on a
            // slow link, and jumped a fast one's first step four QPs at twice its target.
            self.k[Kind::Refine.index()] = self.model.k[Kind::Refine.index()];
        }
        if let Some(k) = k {
            let i = kind.index();
            self.k[i] = match kind {
                // A refinement's cost per scale grows as its QP falls: the model takes a rise at
                // once.
                Kind::Refine if k > self.k[i] => k,
                _ => LEARN * k + (1.0 - LEARN) * self.k[i],
            };
        }
        if kind != Kind::Refine {
            self.coarse = Some(self.coarse.map_or(qp, |c| c.max(qp)));
        }
        if !(self.model.bands && kind == Kind::Refine) {
            self.shown = Some(qp);
        }
        self.refined = kind == Kind::Refine;
        if kind == Kind::Content {
            self.content = Some(qp);
        }
    }

    /// The last content access unit was coded coarser than the `qp` picked here, for a reason
    /// that isn't the link's (a drag's): the next one's QP is held to [`MAX_DOWN`] under what
    /// was picked, not under what was coded.
    pub fn picked(&mut self, qp: u8) {
        self.content = Some(qp);
    }
}

/// 2^(-QP / 6): what a picture coded at `qp` costs, for a `k` of 1 a pixel.
fn scale(qp: u8) -> f64 {
    2f64.powf(-f64::from(qp) / 6.0)
}

/// The least QP from `floor` to 51 at which `k_pixels` × 2^(-QP / 6) is within `target`.
fn qp_for(k_pixels: f64, target: f64, floor: u8) -> u8 {
    let qp = (6.0 * (k_pixels / target).log2() - ROUNDING).ceil();
    qp.clamp(f64::from(floor), f64::from(crate::backend::MAX_QP)) as u8
}

/// The QP that would have coded an access unit of `bytes` at `qp` in `target`: the model's, at
/// least one more.
pub fn again(qp: u8, bytes: usize, target: f64) -> u8 {
    let more = (6.0 * (bytes as f64 / target).log2() - ROUNDING)
        .ceil()
        .max(1.0);
    (f64::from(qp) + more).min(f64::from(crate::backend::MAX_QP)) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    const BPS: u32 = 300_000;

    /// A scene of text is coded finer than a content access unit's interval pays for: at what
    /// a quarter of a second of the link pays for where that is QP 24 or finer, at QP 24 where
    /// half a second does, at what half a second pays for on a link too slow for that; never
    /// under the least QP, and coarser while the link's queue is full.
    #[test]
    fn a_scene_of_text_is_coded_to_be_read_where_the_link_pays_for_it() {
        let t0 = Instant::now();
        let cbr = Cbr::new(Model::AV1);
        let scene = |pixels: f64, bps: u32| cbr.scene_qp(pixels, t0, bps, 30.0, 0);
        let content = |pixels: f64, bps: u32| cbr.qp(Kind::Content, pixels, t0, bps, 30.0, 0);
        let pixels = 430_000.0;
        // Finer as the link is faster, never coarser than a content access unit's own QP.
        let qps: Vec<u8> = [100_000, 300_000, 1_000_000, 4_000_000, 16_000_000]
            .map(|bps| scene(pixels, bps))
            .to_vec();
        assert!(qps.windows(2).all(|w| w[0] >= w[1]), "{qps:?}");
        for bps in [100_000, 300_000, 1_000_000, 4_000_000] {
            assert!(scene(pixels, bps) <= content(pixels, bps), "{bps} bit/s");
        }
        assert!(qps[4] >= cbr.least(0) && qps[4] <= SCENE_QP, "{qps:?}");
        // A small scene on a slow link is finer than QP 24; a whole screen on a very slow one
        // is coarser, and what twice a key frame's target pays for.
        assert!(scene(20_000.0, 1_000_000) < SCENE_QP);
        let slow = scene(4_000_000.0, 100_000);
        assert!(
            slow > SCENE_QP && slow <= content(4_000_000.0, 100_000),
            "{slow}"
        );
        // On 1 Mbit/s a third of a megapixel is coded finer than its interval pays for.
        assert!(scene(pixels, 1_000_000) < content(pixels, 1_000_000));
        // Where a quarter of a second doesn't pay for QP 24 and half a second does, it is 24.
        let between = (1..400)
            .map(|i| scene(pixels, i * 50_000))
            .filter(|qp| *qp == SCENE_QP)
            .count();
        assert!(between > 0, "some link's scene is at QP 24 exactly");
        // A full queue leaves less of the target.
        let mut queued = Cbr::new(Model::AV1);
        queued.sent(Kind::Content, pixels, 30, 60_000, t0, 1_000_000, 30.0);
        assert!(queued.scene_qp(pixels, t0, 1_000_000, 30.0, 0) >= scene(pixels, 1_000_000));
    }

    /// 300 kbit/s at 30 a second: 1,250 bytes an interval. What was sent drains at the link's
    /// rate, and what the link could have carried and wasn't sent is a credit of an interval at
    /// most.
    #[test]
    fn the_vbv_drains_at_the_link_s_rate() {
        let t0 = Instant::now();
        let mut cbr = Cbr::default();
        assert_eq!(cbr.queued(t0, BPS, 30.0), 0.0, "nothing sent");
        cbr.sent(Kind::Content, 1e5, 40, 1_250, t0, BPS, 30.0);
        cbr.sent(Kind::Content, 1e5, 40, 3_750, t0, BPS, 30.0);
        assert_eq!(cbr.queued(t0, BPS, 30.0), 5_000.0);
        let later = t0 + Duration::from_millis(100);
        assert!((cbr.queued(later, BPS, 30.0) - 1_250.0).abs() < 1e-6);
        // The credit: an interval at most.
        assert_eq!(cbr.queued(later, 2 * BPS, 30.0), -2_500.0);
        assert_eq!(cbr.queued(t0 + Duration::from_secs(1), BPS, 30.0), -1_250.0);
    }

    /// A refinement waits until no more than one interval is queued: 5,000 bytes, of which three
    /// intervals must drain first, 100 ms.
    #[test]
    fn a_refinement_waits_for_the_link() {
        let t0 = Instant::now();
        let mut cbr = Cbr::default();
        assert_eq!(cbr.refine_at(BPS, 30.0), None, "nothing sent");
        cbr.sent(Kind::Content, 1e5, 40, 1_250, t0, BPS, 30.0);
        assert_eq!(cbr.refine_at(BPS, 30.0), None, "one interval queued");
        cbr.sent(Kind::Content, 1e5, 40, 3_750, t0, BPS, 30.0);
        let wait = cbr.refine_at(BPS, 30.0).unwrap().duration_since(t0);
        assert!(wait.abs_diff(Duration::from_millis(100)) < Duration::from_micros(1));
    }

    #[test]
    fn targets_are_an_interval_and_a_key_frame_a_quarter_second() {
        let t0 = Instant::now();
        let mut cbr = Cbr::default();
        assert_eq!(cbr.target(Kind::Content, t0, BPS, 30.0), 1_250.0);
        assert_eq!(cbr.target(Kind::Key, t0, BPS, 30.0), 9_375.0);
        assert_eq!(cbr.target(Kind::Refine, t0, BPS, 30.0), 3_750.0);
        cbr.sent(Kind::Content, 1e5, 40, 1_000, t0, BPS, 30.0);
        let less = cbr.target(Kind::Content, t0, BPS, 30.0);
        assert_eq!(less, 750.0, "less half the queue");
        assert_eq!(cbr.target(Kind::Key, t0, BPS, 30.0), 8_875.0);
        cbr.sent(Kind::Content, 1e5, 40, 9_000, t0, BPS, 30.0);
        assert_eq!(
            cbr.target(Kind::Content, t0, BPS, 30.0),
            625.0,
            "at least half"
        );
    }

    /// The model learns `k` from what was sent, and picks the QP that fits the target: 6 more
    /// for half the bytes; a content access unit's at most [`MAX_DOWN`] under the last one's.
    #[test]
    fn the_qp_follows_what_the_last_cost() {
        let t0 = Instant::now();
        let px = 786_432.0;
        // Long after, nothing is queued and the credit is an interval: content targets an
        // interval and a half.
        let later = t0 + Duration::from_secs(3600);
        let taught = |kind, qp, bytes| {
            let mut cbr = Cbr::default();
            for _ in 0..200 {
                cbr.sent(kind, px, qp, bytes, t0, BPS, 30.0);
            }
            cbr.content = None;
            cbr
        };
        // Content of the whole picture at QP 42 was 7,500 bytes: 4 times its target.
        let cbr = taught(Kind::Content, 42, 7_500);
        assert_eq!(cbr.target(Kind::Content, later, BPS, 30.0), 1_875.0);
        assert_eq!(
            cbr.qp(Kind::Content, px, later, BPS, 30.0, 0),
            51,
            "54, at most 51"
        );
        // A quarter of the picture costs a quarter: 2 bytes for every 1 at the same QP over…
        assert_eq!(cbr.qp(Kind::Content, px / 4.0, later, BPS, 30.0, 0), 42);
        // …and a link twice as fast takes 6 less.
        assert_eq!(cbr.qp(Kind::Content, px / 4.0, later, 2 * BPS, 30.0, 0), 36);
        // Never under the least, or the floor.
        assert_eq!(cbr.qp(Kind::Content, 1.0, later, BPS, 30.0, 0), MIN_QP);
        assert_eq!(cbr.qp(Kind::Content, 1.0, later, BPS, 30.0, 30), 30);
        // At most MAX_DOWN under the last content access unit.
        let mut cbr = cbr;
        cbr.content = Some(44);
        assert_eq!(
            cbr.qp(Kind::Content, px / 4.0, later, 2 * BPS, 30.0, 0),
            44 - MAX_DOWN
        );
        assert_eq!(
            cbr.qp(Kind::Content, px, later, BPS, 30.0, 0),
            51,
            "up at once"
        );

        // After a refinement, content costs what a key frame does, if more: a key frame's k is
        // 4 times content's here, 12 more.
        let mut cbr = taught(Kind::Key, 42, 30_000);
        cbr.k[Kind::Content.index()] = taught(Kind::Content, 42, 7_500).k[Kind::Content.index()];
        cbr.sent(Kind::Refine, px, 41, 100, t0, BPS, 30.0);
        assert_eq!(cbr.qp(Kind::Content, px / 16.0, later, BPS, 30.0, 0), 42);
        // Then its own model learns from that one: 7,500 bytes for a sixteenth at QP 42, k 19.5
        // against its 1.2 before, half of it.
        cbr.sent(Kind::Content, px / 16.0, 42, 7_500, t0, BPS, 30.0);
        assert_eq!(cbr.k[Kind::Content.index()], (1.220703125 + 19.53125) / 2.0);
    }

    /// A refinement goes as far under the QP shown as its target pays for, its bytes `k × pixels ×
    /// (2^(-QP / 6) - 2^(-shown / 6))`: from one step (the first after a key frame, and one the
    /// target doesn't pay for, if the model puts it within [`STEP_OVER`] holds) to [`MAX_STEPS`].
    /// Its `k` takes a rise at once, a fall by half, and nothing from one far under the model.
    #[test]
    fn a_refinement_sharpens_as_far_as_the_link_pays_for() {
        let t0 = Instant::now();
        let mut cbr = Cbr::default();
        let px = 786_432.0;
        let later = t0 + Duration::from_secs(60);
        cbr.sent(Kind::Key, px, 51, 40_000, t0, BPS, 30.0);
        assert_eq!(
            cbr.qp(Kind::Refine, px, later, 4 * BPS, 30.0, 0),
            50,
            "the first after a key frame: one step"
        );
        // At QP 40, a step costs 2 × pixels × (2^(-39/6) - 2^(-40/6)): 1,896 bytes.
        cbr.k[Kind::Refine.index()] = 2.0;
        cbr.shown = Some(40);
        cbr.refined = true;
        assert_eq!(
            cbr.qp(Kind::Refine, px, later, BPS, 30.0, 0),
            39,
            "3,750 bytes"
        );
        assert_eq!(cbr.qp(Kind::Refine, px, later, 2 * BPS, 30.0, 0), 37);
        assert_eq!(
            cbr.qp(Kind::Refine, px, later, 4 * BPS, 30.0, 0),
            40 - MAX_STEPS,
            "five paid for"
        );
        // A quarter of the link pays for none: one goes while the model puts it within
        // STEP_OVER holds (937.5 bytes), and refinement ends if not.
        assert!(cbr.refines(px, BPS, 0));
        assert!(!cbr.refines(px, BPS / 4, 0));
        assert!(cbr.refines(px / 2.0, BPS / 4, 0), "948 bytes");
        assert_eq!(cbr.qp(Kind::Refine, px, later, BPS / 4, 30.0, 0), 39);

        // Learning: one step of 3,792 bytes is a k of 4, taken at once…
        let mut taught = cbr.clone();
        taught.sent(Kind::Refine, px, 39, 3_792, later, BPS, 30.0);
        assert!((taught.k[Kind::Refine.index()] - 4.0).abs() < 0.01);
        // …and then one of 1,896 at QP 40 again, 2, by half.
        taught.shown = Some(40);
        taught.sent(Kind::Refine, px, 39, 1_896, later, BPS, 30.0);
        assert!((taught.k[Kind::Refine.index()] - 3.0).abs() < 0.01);
        // One under a quarter of the model teaches nothing (a step from QP 51 was 24 bytes).
        taught.shown = Some(40);
        taught.sent(Kind::Refine, px, 39, 400, later, BPS, 30.0);
        assert!((taught.k[Kind::Refine.index()] - 3.0).abs() < 0.01);
        // Any other access unit starts the next run of refinements from the guess.
        let guess = Cbr::default().k[Kind::Refine.index()];
        for kind in [Kind::Key, Kind::Content] {
            let mut next = taught.clone();
            next.sent(kind, px, 51, 20_000, later, BPS, 30.0);
            assert_eq!(next.k[Kind::Refine.index()], guess, "{kind:?}");
        }

        // Never under the least, or the floor; refinement ends at the least.
        cbr.shown = Some(20);
        assert_eq!(cbr.qp(Kind::Refine, px, later, 100 * BPS, 30.0, 0), MIN_QP);
        assert_eq!(cbr.qp(Kind::Refine, px, later, 100 * BPS, 30.0, 25), 25);
        cbr.shown = Some(MIN_QP);
        assert!(!cbr.refines(1.0, 100 * BPS, 0));
        cbr.shown = Some(25);
        assert!(!cbr.refines(1.0, 100 * BPS, 25));
    }

    #[test]
    fn a_key_frame_over_its_target_is_coded_again_where_it_fits() {
        assert_eq!(again(40, 4 * 9_375, 9_375.0), 51, "52, at most 51");
        assert_eq!(again(36, 2 * 9_375, 9_375.0), 42);
        assert_eq!(again(36, 9_400, 9_375.0), 37, "at least one more");
    }
}
