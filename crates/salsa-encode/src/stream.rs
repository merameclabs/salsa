//! The streams: which access unit to make when, on each
//! rung. A session has at most two rungs, `native` and `watch`, each a stream of its own: each
//! `Geometry` (or `Start`) begins a new one, whose first access unit is an IDR after its `Config`;
//! every picture taken is encoded unless held (or paced, below); `Keyframe` makes an IDR; the
//! unchanged picture is refined while the screen is still; and an access unit over the cap is
//! never sent.
//!
//! The native rung's picture is the surface fitted into 3840 × 2160, one temporal layer: every
//! picture the desktop draws, but text nobody is typing at, which goes at most once per
//! [`OUTPUT_PACE`] (as the terminal paces it: [`Stream::input`]; what is text:
//! [`crate::look`]); under constraint fewer, then a smaller picture ([`crate::constraint`]). The
//! watch rung's is fitted into
//! 1920 × 1080, at most one access unit per 33 ms (`full`) or 66 ms (`half_rate`), refinements
//! included, with three temporal layers (L1T3; two on the GPU broker). Frame numbers count both
//! rungs, from 1. On each picture
//! every started rung takes the damage at its own scale, then the native rung encodes, then the
//! watch rung.

use std::collections::VecDeque;
use std::os::fd::OwnedFd;
use std::time::Duration;

use salsa_ipc::encode::{FromEncode, Level, MAX_ACCESS_UNIT, Rung, VideoColor, pace};
use salsa_ipc::picture::{MAX_DAMAGE_RECTS, Rect};
use tokio::time::Instant;

use crate::backend::{Backend, MAX_QP, Picture, Settings};
use crate::cbr::{self, Cbr, KEY_OVER, Kind};
use crate::constraint::Constraint;
use crate::look::Look;
use crate::picture::{Geometry, Memfd};

/// A drag: the controller holds a pointer button down (`ToEncode::Pressed`) and the picture
/// moves, which it does once this many access units with new content came in a row, each
/// within [`MOVING_GAP`] of the one before. The next of the run are coded one refinement step
/// (the model's least, [`crate::cbr::Model::step`]) over the CBR's least QP, never under it: a
/// window dragged about is a picture nobody reads a pixel of until it is dropped (at the least
/// QP it was near lossless, at several times the bytes), and what is dropped is made exact, or
/// refined at the least QP, as any picture that stopped is. One step and no less, because a
/// refinement of less codes nothing: a picture coded four QPs over stayed so. Nothing else is
/// coded coarser for it: text scrolling and a video have no button held, a click's or a key's
/// change is the first of its run, and a rung whose link picks a coarser QP keeps that.
pub const MOVING_RUN: u32 = 3;
pub const MOVING_GAP: Duration = Duration::from_millis(200);
/// Refinement starts this long after an access unit with new content.
pub const REFINE_AFTER: Duration = Duration::from_millis(100);
/// Then repeats this often.
pub const REFINE_EVERY: Duration = Duration::from_millis(33);
/// At most this many times.
pub const MAX_REFINES: u32 = 30;
/// It stops early after this many refinement access units in a row, each under [`SMALL`] bytes.
pub const SMALL_RUN: u32 = 3;
pub const SMALL: usize = 4096;
/// The native rung's least time between access units of text ([`Look::Text`]), unless a
/// person's input came within [`INPUT_WINDOW`] of when the next would go, or moving pictures
/// within [`PICTURES_WINDOW`]:
/// at most 15 a second of text nobody is typing at, as the
/// terminal's stream of output is paced (`docs/design/terminal.md`, Pacing), at the watch rung's
/// `half_rate`. Text scrolling for minutes was every picture the desktop drew, 40 to 47 a
/// second, each coded nearly losslessly at the QP the unused bitrate leaves. A picture paced
/// further apart moves further, and costs more: on the stand-in for the Guacamole pair's desktop
/// 20 a second was 0.65 of the bytes, 15 a second 0.52. A video or an animation is never paced:
/// it keeps the frame rate the desktop draws.
pub const OUTPUT_PACE: Duration = Duration::from_millis(66);
/// Input this recent (`ToEncode::Input`) lets every picture go at once: a key's echo, a drag, the
/// output a command typed makes.
pub const INPUT_WINDOW: Duration = Duration::from_millis(250);
/// Moving pictures this recent ([`Look::Pictures`]) let every picture go at once: a video's
/// frame that happens to look like text (a title, a page of it) is one of the video's.
pub const PICTURES_WINDOW: Duration = Duration::from_secs(1);
/// The least bitrate a `Rate` sets: below it an encoder holds its coarsest QP and overshoots
/// anyway (OpenH264: QP 51).
pub const MIN_RATE: u32 = 100_000;
/// How much the QP floor rises when an access unit is over the cap.
pub const QP_STEP: u8 = 8;
/// The samples `encode_us` keeps.
const SAMPLES: usize = 1000;

/// Why the stream can't go on: `salsa encode` logs it and exits 1; the GPU broker ends that
/// session alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamError {
    /// `bad picture memfd`, with its detail.
    Memfd(String),
    /// `encoder failed`, with its detail.
    Encoder(String),
}

/// A read of the memfd failed: a bad memfd's.
impl From<std::io::Error> for StreamError {
    fn from(e: std::io::Error) -> Self {
        Self::Memfd(format!("reading it: {e}"))
    }
}

/// When to refine the still picture.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Refine {
    pub next: Option<Instant>,
    pub count: u32,
    small: u32,
}

impl Refine {
    /// An access unit with new content went out at `now`: refinement starts afresh.
    pub fn content(&mut self, now: Instant) {
        *self = Self {
            next: Some(now + REFINE_AFTER),
            count: 0,
            small: 0,
        };
    }

    /// A refinement access unit of `size` bytes went out at `now`.
    pub fn refined(&mut self, now: Instant, size: usize) {
        self.count += 1;
        self.small = if size < SMALL { self.small + 1 } else { 0 };
        self.next =
            (self.count < MAX_REFINES && self.small < SMALL_RUN).then(|| now + REFINE_EVERY);
    }

    /// A refinement the CBR picked the QP of went out at `now`: one goes on while `more` (the
    /// picture shows a QP over the CBR's least, [`crate::cbr::Cbr::refines`]). Its refinements
    /// go a step finer each, within the link's rate, so they end without [`MAX_REFINES`] or
    /// [`SMALL_RUN`]; on a slow link each is under [`SMALL`] by design.
    pub fn sharpened(&mut self, now: Instant, more: bool) {
        self.count += 1;
        self.next = more.then(|| now + REFINE_EVERY);
    }

    pub fn due(&self, now: Instant) -> bool {
        self.next.is_some_and(|t| now >= t)
    }
}

/// What the stats report, per rung.
#[derive(Debug, Default)]
pub struct Counts {
    pub frames: u64,
    pub keyframes: u64,
    pub refines: u64,
    /// Access units no later one refers to (the watch rung's top layer; H.264's have
    /// `nal_ref_idc` 0 in every VCL NAL unit).
    pub droppable: u64,
    pub bytes: u64,
    /// `encode_us`: the conversion and encoding of each access unit, the last 1,000.
    pub encode_us: VecDeque<u64>,
}

/// The watch rung's least time between access units at `level`.
pub fn watch_pace(level: Level) -> Duration {
    Duration::from_millis(1000 / u64::from(level.fps()))
}

/// One started rung: a stream, at its own scale.
pub struct RungStream<P> {
    pub rung: Rung,
    pub level: Level,
    /// Its temporal layers: 1 on the native rung; on the watch rung three, or as many as its
    /// backend makes ([`Backend::max_layers`]).
    layers: u8,
    /// None before the session's first `Geometry`. Its encoder is none until the first access
    /// unit, after a rebuild, and after a level change.
    picture: Option<P>,
    config_sent: bool,
    /// The codec of the `Config` sent ahead of the stream's first access unit, from its primed
    /// encoder ([`Stream::pump`]): the edge's viewer makes its decoder meanwhile.
    config_told: Option<String>,
    /// The next encoder made is a new stream's, a start's or a level's: it is logged.
    announce: bool,
    qp_floor: u8,
    /// A picture was taken and isn't encoded yet.
    new_picture: bool,
    /// `Keyframe` asked for an IDR.
    keyframe: bool,
    held: bool,
    /// Its viewer is sent exact parts ([`ToEncode::Exact`]): it refines when the edge says
    /// ([`ToEncode::Sharpen`]), not by itself.
    exact: bool,
    refine: Refine,
    /// The watch rung's pace: when its last access unit went out.
    last_au: Option<Instant>,
    /// The edge was told the picture is settled ([`FromEncode::Settled`]) since its last access
    /// unit.
    settled_told: bool,
    /// The native rung's pace: when its last access unit with new content (not a refinement)
    /// went out.
    last_content: Option<Instant>,
    /// The access units with new content in a row, each within [`MOVING_GAP`] of the one
    /// before.
    run: u32,
    /// The controller holds a pointer button down ([`Stream::pressed`]).
    pressed: bool,
    /// Conversion time not yet counted in an access unit's `encode_us`.
    convert_us: u64,
    /// The edge's rate control's bitrate for it (`Rate`), none before its first.
    rate: Option<u32>,
    /// The low-delay CBR's state ([`crate::cbr`]), which picks the QP while `rate` is under the
    /// rule.
    cbr: Cbr,
    /// How much of the picture was damaged since its last access unit with new content, as a
    /// fraction (over 1 when the damage overlaps).
    damaged: f64,
    /// The CBR's QP for its last access unit; none when the encoder's rate control picked it.
    qp: Option<u8>,
    /// The native rung's step under constraint: fewer pictures, then a smaller one
    /// ([`crate::constraint`]). The watch rung's stays at none.
    constraint: Constraint,
    /// The native rung's pace for a viewer that shows its pictures late ([`ToEncode::Pace`]):
    /// the interval it was set to, and when. It narrows back by itself
    /// ([`salsa_ipc::encode::pace::after`]).
    pace: Option<(Duration, Instant)>,
    pub counts: Counts,
}

impl<P: Picture> RungStream<P> {
    fn new(rung: Rung, level: Level, max_layers: u8) -> Self {
        Self {
            rung,
            level,
            layers: match rung {
                Rung::Native => 1,
                Rung::Watch => max_layers.min(3),
            },
            picture: None,
            config_sent: false,
            config_told: None,
            announce: true,
            qp_floor: 0,
            new_picture: false,
            keyframe: false,
            held: false,
            exact: false,
            refine: Refine::default(),
            last_au: None,
            settled_told: false,
            last_content: None,
            run: 0,
            pressed: false,
            convert_us: 0,
            rate: None,
            cbr: Cbr::default(),
            damaged: 0.0,
            qp: None,
            constraint: Constraint::default(),
            pace: None,
            counts: Counts::default(),
        }
    }

    /// The least time between access units with new content that the viewer's lateness asks
    /// for at `now`, while it asks for one.
    pub fn late_pace(&self, now: Instant) -> Option<Duration> {
        let (set, at) = self.pace?;
        pace::after(set, now.saturating_duration_since(at))
    }

    pub fn held(&self) -> bool {
        self.held
    }

    pub fn qp_floor(&self) -> u8 {
        self.qp_floor
    }

    /// The picture's size, once there is a geometry.
    pub fn picture_size(&self) -> Option<(u16, u16)> {
        self.picture.as_ref().map(|p| {
            let g = p.geometry();
            (g.picture_width, g.picture_height)
        })
    }

    /// Its access units a second at most: the watch rung's level's; on the native rung none
    /// (every picture the desktop draws), unless its step under constraint has fewer
    /// ([`crate::constraint`]).
    pub fn fps(&self) -> Option<u32> {
        match self.rung {
            Rung::Native => self.constraint.step().fps,
            Rung::Watch => Some(self.level.fps()),
        }
    }

    /// The native rung's step under constraint ([`crate::constraint`]).
    pub fn constraint(&self) -> &Constraint {
        &self.constraint
    }

    /// The box its picture is fitted into for a `width` × `height` surface: the rung's, and on a
    /// native rung constrained to a smaller picture half the full picture's (a quarter of its
    /// pixels).
    fn fit_box(&self, width: u16, height: u16) -> (u16, u16) {
        let fit_box = self.rung.fit_box();
        if !self.constraint.step().halved {
            return fit_box;
        }
        let full = Geometry::fit(width, height, fit_box);
        let (w, h) = (full.picture_width, full.picture_height);
        (w.max(h).div_ceil(2), w.min(h).div_ceil(2))
    }

    /// Its picture's geometry were it not halved, once there is a picture.
    fn full_geometry(&self) -> Option<Geometry> {
        let g = self.picture.as_ref()?.geometry();
        Some(Geometry::fit(g.width, g.height, self.rung.fit_box()))
    }

    /// The edge's rate holds it under the bitrate rule: the viewer's link constrains it.
    fn constrained(&self) -> bool {
        self.under_rule().is_some()
    }

    /// Its temporal layers: three on the watch rung (fewer on a backend that makes fewer), one on
    /// the native.
    pub fn layers(&self) -> u8 {
        self.layers
    }

    /// The rule's bitrate for its picture, halved at `half_rate`: what its encoder is set to at
    /// most (OpenH264 refuses more than the picture's level allows).
    fn rule(&self) -> Option<u32> {
        self.picture.as_ref().map(|p| self.rule_of(&p.geometry()))
    }

    /// The rule's bitrate for `geometry` at its level.
    fn rule_of(&self, geometry: &Geometry) -> u32 {
        let full = crate::backend::bitrate(geometry);
        match self.level {
            Level::Full => full,
            Level::HalfRate => full / 2,
        }
    }

    /// The rule, and no more than the edge's rate control's ([`Self::rate`]): what its encoder
    /// targets.
    pub fn bitrate(&self) -> Option<u32> {
        let rule = self.rule()?;
        Some(self.rate.map_or(rule, |rate| rule.min(rate)))
    }

    /// The rate the low-delay CBR ([`crate::cbr`]) holds the stream to: the edge's while it is
    /// under the rule, and over it the rule's while the CBR still runs the encoder
    /// ([`Self::cbr_keeps`]).
    fn cbr_bps(&self) -> Option<u32> {
        self.under_rule().or_else(|| {
            self.rule()
                .filter(|_| self.cbr_keeps() || self.cbr_always())
        })
    }

    /// Its encoder leaves the QPs to the CBR over the rule too ([`Picture::rate_control`]).
    fn cbr_always(&self) -> bool {
        self.picture.as_ref().is_some_and(|p| !p.rate_control())
    }

    /// The edge's rate, while it is under the rule: the viewer's link is the limit. The rule is
    /// the full picture's on a native picture halved under constraint: the CBR spends the edge's
    /// rate on it, and its QP says whether the full picture would do.
    fn under_rule(&self) -> Option<u32> {
        let rule = self.rule_of(&self.full_geometry()?);
        self.rate.filter(|&rate| rate < rule)
    }

    /// The CBR runs the encoder, and keeps it over the rule until a key frame's new encoder
    /// gives the QP back to the encoder's rate control: OpenH264's would take up from the
    /// state it had before the CBR (its QP then, which it moves at most 4 a frame), and began
    /// with frames of 6 to 15 intervals. (libaom's never has it: [`Self::cbr_always`].)
    fn cbr_keeps(&self) -> bool {
        self.qp.is_some() && self.has_encoder()
    }

    /// When the CBR lets its next refinement go, if it must wait (perhaps past): once the link
    /// has carried what was queued.
    fn refine_at(&self) -> Option<Instant> {
        self.cbr.refine_at(self.cbr_bps()?, self.cbr_fps())
    }

    /// Whether the CBR would sharpen the picture with a refinement ([`Cbr::refines`]), when it
    /// picks the QP.
    fn cbr_refines(&self) -> Option<bool> {
        let bps = self.cbr_bps()?;
        let (w, h) = self.picture_size()?;
        Some(
            self.cbr
                .refines(f64::from(w) * f64::from(h), bps, self.qp_floor),
        )
    }

    /// Whether a refinement would sharpen its picture: a block of it changed since refinement
    /// last settled it ([`Picture::refining`]).
    pub fn refining(&self) -> bool {
        self.picture.as_ref().is_some_and(|p| p.refining())
    }

    /// The QP of its last access unit, when the CBR picked it ([`crate::cbr`]).
    pub fn qp(&self) -> Option<u8> {
        self.qp
    }

    /// Its access units a second at most, as its encoder is made: the watch rung's level's, 30
    /// on the native rung, constrained or not (OpenH264 picks the stream's level from them, and
    /// one made at 10 a second refuses a higher bitrate later).
    fn max_fps(&self) -> f32 {
        match self.rung {
            Rung::Native => 30.0,
            Rung::Watch => self.level.fps() as f32,
        }
    }

    /// The access units a second the CBR spends its rate on: [`Self::max_fps`], or the native
    /// rung's step's under constraint.
    fn cbr_fps(&self) -> f32 {
        self.fps().map_or(30.0, |f| f as f32)
    }

    /// The edge's rate control's last `Rate` for it, if any.
    pub fn rate(&self) -> Option<u32> {
        self.rate
    }

    /// The earliest an access unit may go out. On the native rung, when what waits is text
    /// ([`Waiting::text`]): [`OUTPUT_PACE`] after its last with new content, unless a person's
    /// input came within [`INPUT_WINDOW`] of then, or moving pictures within
    /// [`PICTURES_WINDOW`] (at once); and constrained to fewer pictures, its step's interval
    /// after it whatever waits, input and video included; and so for a viewer that shows its
    /// pictures late, its pace's interval ([`ToEncode::Pace`]). On the watch rung its level's
    /// pace after its last.
    fn paced_at(&self, waiting: &Waiting) -> Option<Instant> {
        match self.rung {
            Rung::Native => {
                let last = self.last_content?;
                let late = self.late_pace(last).map(|i| last + i);
                let at = last + OUTPUT_PACE;
                let within = |t: Option<Instant>, window| t.is_some_and(|t| t + window >= at);
                let text = (waiting.text
                    && !within(waiting.last_input, INPUT_WINDOW)
                    && !within(waiting.last_pictures, PICTURES_WINDOW))
                .then_some(at);
                text.max(self.constraint.interval().map(|i| last + i))
                    .max(late)
            }
            Rung::Watch => self.last_au.map(|t| t + watch_pace(self.level)),
        }
    }

    /// A new geometry: a new picture at this rung's scale from `backend` (the old one goes
    /// first), and a new stream. The QP floor returns to 0.
    fn geometry<B: Backend<Picture = P>>(
        &mut self,
        backend: &mut B,
        width: u16,
        height: u16,
    ) -> Result<(), StreamError> {
        self.picture = None;
        let fit_box = self.fit_box(width, height);
        let picture = backend.picture(self.rung, Geometry::fit(width, height, fit_box))?;
        // Another codec's encoder: its CBR starts from that encoder's model.
        if picture.model() != *self.cbr.model() {
            self.cbr = Cbr::new(picture.model());
        }
        self.picture = Some(picture);
        self.config_sent = false;
        self.config_told = None;
        self.announce = true;
        self.qp_floor = 0;
        self.new_picture = false;
        self.keyframe = false;
        self.refine = Refine::default();
        self.last_content = None;
        self.damaged = 0.0;
        self.qp = None;
        Ok(())
    }

    /// What its encoder is made with now, its rate control picking the QP.
    fn settings(&self) -> Settings {
        Settings {
            qp_floor: self.qp_floor,
            bitrate: self.bitrate().expect("a picture after a Geometry"),
            max_fps: self.max_fps(),
            layers: self.layers(),
            qp: None,
        }
    }

    /// Makes its encoder ahead of the picture's first access unit ([`Picture::prime`]): at a
    /// `Geometry`, which `salsa frame` sends as the surface is made, before the target has drawn
    /// it.
    fn prime(&mut self, at_ms: u64) -> Result<(), StreamError> {
        let settings = self.settings();
        self.picture
            .as_mut()
            .expect("a picture after a Geometry")
            .prime(&settings, at_ms)
    }

    /// Its encoder exists: its stream has had an access unit since the last rebuild, or it was
    /// primed.
    fn has_encoder(&self) -> bool {
        self.picture.as_ref().is_some_and(P::has_encoder)
    }

    /// Drops its encoder: the next is made with the encoder's own rate control, unless the CBR
    /// picks its first QP.
    fn drop_encoder(&mut self) {
        if let Some(p) = self.picture.as_mut() {
            p.drop_encoder();
        }
        self.qp = None;
    }

    /// Refinement of what changed starts, if anything would sharpen: [`REFINE_AFTER`] after the
    /// last new content. One under way goes on.
    fn sharpen(&mut self, now: Instant) {
        let refining = self.picture.as_ref().is_some_and(|p| p.refining());
        if !refining || self.cbr_refines() == Some(false) {
            self.refine = Refine::default();
            if !refining {
                self.cbr.settled();
            }
        } else if self.refine.next.is_none() {
            self.refine.content(self.last_content.unwrap_or(now));
        }
    }

    fn deadline(&self, have_picture: bool, waiting: &Waiting) -> Option<Instant> {
        if self.held || !have_picture {
            return None;
        }
        let paced = self.paced_at(waiting);
        if self.new_picture || self.keyframe {
            return paced;
        }
        let refine = self.refine.next?;
        let refine = self.refine_at().map_or(refine, |t| t.max(refine));
        Some(paced.map_or(refine, |p| p.max(refine)))
    }
}

/// What decides whether the native rung's next picture waits for the pace.
#[derive(Debug, Default, Clone, Copy)]
struct Waiting {
    /// The pictures taken since the native rung's last access unit with new content look like
    /// text, and none like moving pictures ([`crate::look`]).
    text: bool,
    /// One of them looks like moving pictures.
    pictures: bool,
    /// When the edge last said a person's input went to the target ([`Stream::input`]).
    last_input: Option<Instant>,
    /// When a picture that looks like moving pictures last waited, or went out.
    last_pictures: Option<Instant>,
}

impl Waiting {
    /// A picture that looks like `look` was taken; `more` when the native rung hasn't encoded
    /// the one before.
    fn took(&mut self, look: Look, more: bool) {
        if !more {
            (self.text, self.pictures) = (false, false);
        }
        self.pictures |= look == Look::Pictures;
        self.text = !self.pictures && (self.text || look == Look::Text);
    }
}

/// The streams of one `salsa encode`, or of one session in the GPU broker.
pub struct Stream<B: Backend> {
    backend: B,
    /// The current geometry's memfd.
    memfd: Option<Memfd>,
    /// The picture's newest display frame.
    source: u64,
    /// A picture has been taken since the geometry: there is something to encode.
    have_picture: bool,
    /// The rungs, native then watch: None while stopped.
    rungs: [Option<RungStream<B::Picture>>; 2],
    /// The session's frame numbers, across both rungs.
    frames: u64,
    /// What the native rung's pace goes by.
    waiting: Waiting,
    /// The controller holds a pointer button down (`Pressed{on}`).
    pressed: bool,
    /// A row of the memfd, for [`crate::look`].
    row: Vec<u8>,
    started: Instant,
    /// Each picture's updates, all rungs, in µs: the last 1,000 (the broker's `upload_us`).
    uploads: VecDeque<u64>,
    /// The largest access unit sent: [`MAX_ACCESS_UNIT`], lowered only by `salsa gpu check`'s
    /// `cap` check.
    cap: usize,
}

impl<B: Backend> Stream<B> {
    pub fn new(backend: B, now: Instant) -> Self {
        Self {
            backend,
            memfd: None,
            source: 0,
            have_picture: false,
            rungs: [None, None],
            frames: 0,
            waiting: Waiting::default(),
            pressed: false,
            row: Vec::new(),
            started: now,
            uploads: VecDeque::new(),
            cap: MAX_ACCESS_UNIT,
        }
    }

    /// The same stream with access units capped at `cap` bytes, below [`MAX_ACCESS_UNIT`]: for
    /// checking the QP floor's rebuild on small pictures.
    pub fn with_cap(mut self, cap: usize) -> Self {
        self.cap = cap.min(MAX_ACCESS_UNIT);
        self
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    /// A started rung, or None.
    pub fn rung(&self, rung: Rung) -> Option<&RungStream<B::Picture>> {
        self.rungs[rung.index()].as_ref()
    }

    /// Each picture's updates, all rungs together, in µs: the last 1,000.
    pub fn uploads(&self) -> &VecDeque<u64> {
        &self.uploads
    }

    /// True when no rung is producing: none started, or each started one held.
    pub fn held(&self) -> bool {
        self.rungs.iter().flatten().all(|r| r.held)
    }

    /// `Codec{codec}`: the streams started from now on are made in `codec`
    /// ([`Backend::set_codec`]). Each started rung begins a new one in it, as at a `Geometry`.
    pub fn codec(&mut self, codec: salsa_ipc::encode::VideoCodec) -> Result<(), StreamError> {
        if codec == self.backend.codec() {
            return Ok(());
        }
        self.backend.set_codec(codec)?;
        let at_ms = self.at_ms();
        let have_picture = self.have_picture;
        if let Some(memfd) = &self.memfd {
            for r in self.rungs.iter_mut().flatten() {
                refit(r, &mut self.backend, memfd, have_picture, at_ms)?;
            }
        }
        Ok(())
    }

    /// `Start{rung, level}`. A stopped rung starts: after the first `Geometry`, with
    /// a new encoder, a `Config` and the current picture at once as an IDR; before it, the rung
    /// is only recorded. A started rung with a new level rebuilds its encoder, whose first access
    /// unit is an IDR, with no `Config`; the same level changes nothing. The native rung refuses
    /// `HalfRate`.
    pub fn start(&mut self, rung: Rung, level: Level) -> Result<(), StreamError> {
        if rung == Rung::Native && level != Level::Full {
            tracing::warn!("Start of the native rung at half_rate refused: it runs at full only");
            return Ok(());
        }
        let have_picture = self.have_picture;
        if let Some(r) = self.rungs[rung.index()].as_mut() {
            if r.level != level {
                r.level = level;
                r.drop_encoder();
                r.announce = true;
                r.keyframe = false;
                r.new_picture = have_picture;
                r.refine = Refine::default();
            }
            return Ok(());
        }
        let mut r = RungStream::new(rung, level, self.backend.max_layers());
        let at_ms = self.at_ms();
        if let Some(memfd) = &self.memfd {
            refit(&mut r, &mut self.backend, memfd, have_picture, at_ms)?;
        }
        self.rungs[rung.index()] = Some(r);
        Ok(())
    }

    /// Judges the native rung's step under constraint at `now` ([`crate::constraint`]). A step
    /// to or from a smaller picture is a new stream: a new picture at its scale, taken whole,
    /// whose first access unit is an IDR after its `Config`.
    fn constrain(&mut self, now: Instant) -> Result<(), StreamError> {
        let Some(r) = self.rungs[Rung::Native.index()].as_mut() else {
            return Ok(());
        };
        let halved = r.constraint.step().halved;
        if !r.constraint.judge(now, r.constrained()) {
            return Ok(());
        }
        let step = r.constraint.step();
        tracing::info!(
            fps = step.fps,
            halved = step.halved,
            rate = r.rate,
            "the native rung's step under constraint"
        );
        if step.halved != halved
            && let Some(memfd) = &self.memfd
        {
            let at_ms = Instant::now().duration_since(self.started).as_millis() as u64;
            refit(r, &mut self.backend, memfd, self.have_picture, at_ms)?;
        }
        Ok(())
    }

    /// `Rate{rung, bps}`: the rung's encoder targets at most `bps` (at least
    /// [`MIN_RATE`]) from its next access unit, retargeted as it goes, with no IDR. A rung
    /// stopped, or started again, has none until the next `Rate`.
    pub fn rate(&mut self, rung: Rung, bps: u32) {
        if let Some(r) = self.rungs[rung.index()].as_mut() {
            r.rate = Some(bps.max(MIN_RATE));
        }
    }

    /// `Pace{rung, interval_ms}`: the rung's viewer shows its pictures late, and from `now`
    /// its access units with new content are at least that far apart, less as time passes
    /// ([`RungStream::late_pace`]). A rung stopped, or started again, has none.
    pub fn pace(&mut self, rung: Rung, interval_ms: u16, now: Instant) {
        if let Some(r) = self.rungs[rung.index()].as_mut() {
            r.pace = Some((Duration::from_millis(interval_ms.into()), now));
        }
    }

    /// `Stop{rung}`: its encoder goes, and nothing more comes from it until a `Start`.
    pub fn stop(&mut self, rung: Rung) {
        self.rungs[rung.index()] = None;
    }

    /// A new geometry, with its memfd: checked, then a new stream on every started rung.
    pub fn geometry(&mut self, fd: OwnedFd, width: u16, height: u16) -> Result<(), StreamError> {
        let memfd = Memfd::check(fd, width, height).map_err(StreamError::Memfd)?;
        let at_ms = self.at_ms();
        for r in self.rungs.iter_mut().flatten() {
            r.geometry(&mut self.backend, width, height)?;
            r.prime(at_ms)?;
        }
        self.memfd = Some(memfd);
        self.source = 0;
        self.have_picture = false;
        Ok(())
    }

    /// The stream's time now, as its access units are stamped.
    fn at_ms(&self) -> u64 {
        Instant::now().duration_since(self.started).as_millis() as u64
    }

    /// A picture: its damaged rects are read and converted, on every started rung. The caller
    /// then answers `Taken`.
    pub fn picture(&mut self, source: u64, damage: &[Rect]) -> Result<(), StreamError> {
        self.picture_quiet(source, damage, &[])
    }

    /// [`Stream::picture`], of which the viewer was sent `quiet` as it is (`Quiet`, which came
    /// before the `Picture`): the native rung's stream, while its viewer takes exact parts,
    /// doesn't code those rects for their own sake.
    pub fn picture_quiet(
        &mut self,
        source: u64,
        damage: &[Rect],
        quiet: &[Rect],
    ) -> Result<(), StreamError> {
        let Some(memfd) = &self.memfd else {
            return Err(StreamError::Memfd("a Picture before any Geometry".into()));
        };
        if damage.is_empty() || damage.len() > MAX_DAMAGE_RECTS {
            return Err(StreamError::Memfd(format!(
                "a Picture with {} rects: 1-{MAX_DAMAGE_RECTS} are allowed",
                damage.len()
            )));
        }
        if let Some(r) = damage.iter().find(|r| !r.within(memfd.width, memfd.height)) {
            return Err(StreamError::Memfd(format!(
                "a {}x{} rect at ({}, {}) outside the {}x{} picture",
                r.width, r.height, r.x, r.y, memfd.width, memfd.height
            )));
        }
        if let Some(native) = &self.rungs[Rung::Native.index()] {
            let look = crate::look::look(memfd, damage, &mut self.row)?;
            self.waiting.took(look, native.new_picture);
        }
        let area = f64::from(memfd.width) * f64::from(memfd.height);
        let damaged = damage
            .iter()
            .map(|r| f64::from(r.width) * f64::from(r.height))
            .sum::<f64>()
            / area;
        let mut upload_us = 0;
        for r in self.rungs.iter_mut().flatten() {
            let t = std::time::Instant::now();
            let picture =
                (r.picture.as_mut()).expect("a started rung has a picture after a Geometry");
            let code = match r.exact && r.rung == Rung::Native && !quiet.is_empty() {
                true => picture.update_quiet(memfd, damage, quiet)?,
                false => {
                    picture.update(memfd, damage)?;
                    true
                }
            };
            let us = t.elapsed().as_micros() as u64;
            r.convert_us += us;
            upload_us += us;
            // (Nothing to code of a change that went to the viewer as it is.)
            if code {
                r.new_picture = true;
                r.damaged += damaged;
            }
        }
        if self.rungs.iter().any(Option::is_some) {
            if self.uploads.len() == SAMPLES {
                self.uploads.pop_front();
            }
            self.uploads.push_back(upload_us);
        }
        self.source = source;
        self.have_picture = true;
        Ok(())
    }

    /// `Keyframe{rung}`: its next access unit is an IDR. Before its stream's first access unit
    /// it changes nothing: that one is an IDR anyway.
    pub fn keyframe(&mut self, rung: Rung) {
        if let Some(r) = self.rungs[rung.index()].as_mut()
            && r.has_encoder()
        {
            r.keyframe = true;
        }
    }

    /// `Input`: a person's key or pointer event went to the target at `now`. The native rung's
    /// pictures go at once for [`INPUT_WINDOW`] after it, unpaced.
    pub fn input(&mut self, now: Instant) {
        self.waiting.last_input = Some(now);
    }

    /// `Pressed{on}`: the controller holds a pointer button down, or let go. What moves while
    /// one is held is a drag ([`MOVING_RUN`]).
    pub fn pressed(&mut self, on: bool) {
        self.pressed = on;
    }

    /// `Hold{rung, held}`, for a started rung.
    pub fn hold(&mut self, rung: Rung, held: bool) {
        if let Some(r) = self.rungs[rung.index()].as_mut() {
            r.held = held;
        }
    }

    /// `Exact{rung, on}`, for a started rung. One that no longer waits for the edge's word
    /// refines what it held back; one that waits from now stops refining.
    pub fn exact(&mut self, rung: Rung, on: bool, now: Instant) {
        if let Some(r) = self.rungs[rung.index()].as_mut() {
            let was = std::mem::replace(&mut r.exact, on);
            if was && !on {
                // What went to the viewer as it was is the stream's to show from now.
                if r.picture.as_mut().is_some_and(|p| p.unquiet()) {
                    r.new_picture = true;
                }
                r.sharpen(now);
            } else if on && !was {
                // A refinement it started by itself waits for the edge's word too.
                r.refine = Refine::default();
            }
        }
    }

    /// `Sharpen{rung, exact}`, for a started rung whose viewer is sent exact parts: `exact`
    /// needs no refinement, and the rest of what changed is refined, [`REFINE_AFTER`] after
    /// the rung's last new content as ever.
    pub fn sharpen(&mut self, rung: Rung, exact: &[Rect], now: Instant) {
        if let Some(r) = self.rungs[rung.index()].as_mut().filter(|r| r.exact) {
            if let Some(p) = r.picture.as_mut() {
                p.exact(exact);
            }
            r.sharpen(now);
        }
    }

    /// When [`Stream::pump`] next has something to do on its own: a paced picture or a
    /// refinement.
    pub fn deadline(&self) -> Option<Instant> {
        let rungs = (self.rungs.iter().flatten())
            .filter_map(|r| r.deadline(self.have_picture, &self.waiting));
        // A halved picture of a screen gone still goes back to the whole one with no access
        // unit to say so.
        let still = (self.rungs[Rung::Native.index()].as_ref())
            .filter(|r| self.have_picture && !r.held && r.constrained())
            .and_then(|r| r.constraint.still_at());
        rungs.chain(still).min()
    }

    /// Makes whatever access units are due now, the native rung's first: the newest picture, an
    /// IDR, or a refinement.
    pub fn pump(&mut self, now: Instant) -> Result<Vec<FromEncode>, StreamError> {
        let mut out = Vec::new();
        self.constrain(now)?;
        // A primed encoder's stream is known before its first picture: its `Config` goes now,
        // and the viewer's decoder is made while the target draws that picture.
        let color = self.backend.color();
        for r in self.rungs.iter_mut().flatten() {
            // (The native rung's, whose viewer opened the session and waits for its first
            // picture; a watcher joins a stream that runs.)
            if r.rung != Rung::Native {
                continue;
            }
            let Some(picture) = r.picture.as_ref().filter(|_| !r.config_sent) else {
                continue;
            };
            let Some(codec) = picture.primed_codec().filter(|_| r.config_told.is_none()) else {
                continue;
            };
            let (codec, geometry) = (codec.to_owned(), picture.geometry());
            out.push(FromEncode::Config {
                rung: r.rung,
                codec: codec.clone(),
                width: geometry.width,
                height: geometry.height,
                picture_width: geometry.picture_width,
                picture_height: geometry.picture_height,
                color,
            });
            r.config_told = Some(codec);
        }
        if !self.have_picture {
            return Ok(out);
        }
        if self.waiting.pictures {
            self.waiting.last_pictures = Some(now);
        }
        for i in 0..2 {
            let Some(r) = self.rungs[i].as_mut() else {
                continue;
            };
            r.pressed = self.pressed;
            // The CBR's least QP is finer on a link that holds the stream at the rule.
            let unconstrained = r.under_rule().is_none();
            r.cbr.unconstrained(unconstrained);
            if r.held || r.paced_at(&self.waiting).is_some_and(|t| now < t) {
                continue;
            }
            // New content (or a key frame asked for), else a refinement when one is due.
            let (key, refine) = if r.new_picture || r.keyframe {
                let key = r.keyframe;
                r.new_picture = false;
                r.keyframe = false;
                (key, false)
            } else if r.refine.due(now) && r.refine_at().is_none_or(|t| now >= t) {
                if r.cbr_refines() == Some(false) {
                    // At the rate in force now, a step costs the link more than the CBR lets a
                    // refinement take (the rate fell, or the CBR took over from the encoder's
                    // rate control, since it was asked for): refinement ends.
                    r.refine.next = None;
                    if let Some(p) = r.picture.as_mut() {
                        p.settled();
                    }
                    continue;
                }
                (false, true)
            } else {
                continue;
            };
            let made = encode(
                r,
                self.cap,
                self.backend.color(),
                &mut self.frames,
                self.source,
                self.started,
                now,
                key,
                refine,
            )?;
            if refine {
                let size = match made.last() {
                    Some(FromEncode::Frame { data, .. }) => data.len(),
                    _ => 0,
                };
                match r.cbr_refines() {
                    Some(more) => r.refine.sharpened(now, more),
                    None => r.refine.refined(now, size),
                }
                let picture = r.picture.as_mut().expect("encoded");
                if !picture.refining() {
                    // The picture is as sharp as a refinement would make it.
                    r.refine = Refine::default();
                } else if r.refine.next.is_none() {
                    picture.settled();
                }
            } else {
                if !made.is_empty() {
                    let running = r.last_content.is_some_and(|t| now < t + MOVING_GAP);
                    r.run = if running { r.run + 1 } else { 1 };
                    r.last_content = Some(now);
                }
                if r.rung == Rung::Native {
                    // Nothing waits: the next picture's look is its own.
                    (self.waiting.text, self.waiting.pictures) = (false, false);
                }
                if r.picture.as_ref().is_some_and(|p| p.refining())
                    && r.cbr_refines() != Some(false)
                {
                    if r.exact {
                        // Held for the edge's word: most of it comes exact.
                        r.refine = Refine::default();
                    } else {
                        r.refine.content(now);
                    }
                } else {
                    // Shown as well as a refinement would show it: none is due.
                    r.refine = Refine::default();
                }
            }
            if r.picture.as_ref().is_some_and(|p| !p.refining()) {
                r.cbr.settled();
            }
            out.extend(made);
        }
        // A rung whose picture is out and has nothing left to sharpen says so, once.
        for r in self.rungs.iter_mut().flatten() {
            let still = r.last_au.is_some()
                && !r.held
                && !r.new_picture
                && !r.keyframe
                && r.refine.next.is_none()
                // (A refinement held for the edge's word is still to come.)
                && !(r.exact && r.picture.as_ref().is_some_and(|p| p.refining()));
            if still && !r.settled_told {
                r.settled_told = true;
                out.push(FromEncode::Settled {
                    rung: r.rung,
                    source: self.source,
                });
            }
        }
        Ok(out)
    }
}

/// A new stream on `r` at its current scale ([`RungStream::geometry`]): the picture in `memfd`
/// taken whole when there is one (`have_picture`), else its encoder made ahead of it.
fn refit<B: Backend>(
    r: &mut RungStream<B::Picture>,
    backend: &mut B,
    memfd: &Memfd,
    have_picture: bool,
    at_ms: u64,
) -> Result<(), StreamError> {
    r.geometry(backend, memfd.width, memfd.height)?;
    if !have_picture {
        return r.prime(at_ms);
    }
    let t = std::time::Instant::now();
    let whole = [Rect {
        x: 0,
        y: 0,
        width: memfd.width,
        height: memfd.height,
    }];
    r.picture
        .as_mut()
        .expect("made above")
        .update(memfd, &whole)?;
    r.convert_us += t.elapsed().as_micros() as u64;
    r.new_picture = true;
    r.damaged = 1.0;
    Ok(())
}

/// Encodes a rung's current picture: `Config` first if its stream has none yet, then the access
/// unit. One over the cap is never sent: the encoder is rebuilt with a higher QP floor, and the
/// picture encoded again as an IDR. While the edge's rate is under the rule, the low-delay CBR
/// picks the QP ([`crate::cbr`]), and a key frame over [`KEY_OVER`] times its target is encoded
/// again, by a new encoder, at the QP that would have fit.
#[allow(clippy::too_many_arguments)]
fn encode<P: Picture>(
    r: &mut RungStream<P>,
    cap: usize,
    color: VideoColor,
    frames: &mut u64,
    source: u64,
    started: Instant,
    now: Instant,
    key: bool,
    refine: bool,
) -> Result<Vec<FromEncode>, StreamError> {
    let geometry = r
        .picture
        .as_ref()
        .expect("a picture after a Geometry")
        .geometry();
    let bitrate = r.bitrate().expect("a picture after a Geometry");
    let (fps, layers) = (r.fps(), r.layers());
    let at_ms = now.duration_since(started).as_millis() as u64;
    let t = std::time::Instant::now();
    let mut key = key;
    if key && r.cbr_keeps() && r.under_rule().is_none() && !r.cbr_always() {
        // Over the rule, a key frame's new encoder gives the QP back to the encoder's rate
        // control, where it has one the stream uses.
        r.drop_encoder();
    }
    // The CBR's: what kind of access unit this is, the pixels it codes, and its QP.
    let cbr_bps = r.cbr_bps();
    let whole = f64::from(geometry.picture_width) * f64::from(geometry.picture_height);
    let (mut kind, mut pixels) = if key || !r.config_sent || !r.has_encoder() {
        (Kind::Key, whole)
    } else if refine {
        (Kind::Refine, whole)
    } else {
        (Kind::Content, r.damaged.min(1.0) * whole)
    };
    let cbr_fps = r.cbr_fps();
    // A refinement in bands: as much of what changed as its target pays for.
    if let (Kind::Refine, Some(bps), true) = (kind, cbr_bps, r.cbr.model().bands) {
        let band = r.cbr.band(now, bps, cbr_fps, r.qp_floor);
        let picture = r.picture.as_mut().expect("a picture after a Geometry");
        if let Some(taken) = picture.band(band) {
            pixels = taken;
        }
    }
    let mut qp = cbr_bps.map(|bps| r.cbr.qp(kind, pixels, now, bps, cbr_fps, r.qp_floor));
    // A drag's access units, past the run's first.
    let moving = r.run >= MOVING_RUN && r.last_content.is_some_and(|t| now < t + MOVING_GAP);
    // (What the CBR picked by itself, when the drag's step is over it: the picture after the
    // drag is coded from there.)
    let mut picked = None;
    if kind == Kind::Content && moving && r.pressed {
        let least = r
            .cbr
            .least(r.qp_floor)
            .saturating_add(r.cbr.model().step)
            .min(MAX_QP);
        picked = qp.filter(|q| *q < least);
        qp = qp.map(|q| q.max(least));
    }
    // A key frame's target, which one over KEY_OVER times is coded again.
    let key_target = cbr_bps.map(|bps| r.cbr.target(Kind::Key, now, bps, cbr_fps));
    let au = loop {
        let settings = Settings { qp, ..r.settings() };
        let picture = r.picture.as_mut().expect("a picture after a Geometry");
        let Some(au) = picture.encode(&settings, at_ms, key)? else {
            return Ok(Vec::new());
        };
        if au.key && kind != Kind::Key {
            // The encoder made a key frame of its own accord: the CBR counts it as one.
            (kind, pixels) = (Kind::Key, whole);
        }
        let size = au.data.len();
        if size > cap {
            if r.qp_floor >= MAX_QP {
                return Err(StreamError::Encoder(format!(
                    "an access unit of {size} bytes at QP {MAX_QP}"
                )));
            }
            r.qp_floor = (r.qp_floor + QP_STEP).min(MAX_QP);
            tracing::warn!(
                rung = r.rung.name(),
                bytes = size,
                qp_floor = r.qp_floor,
                "an access unit over the cap; encoding it again"
            );
            qp = qp.map(|q| q.max(r.qp_floor));
        } else if let (Some(target), Some(q)) = (key_target, qp)
            && au.key
            && q < MAX_QP
            && size as f64 > KEY_OVER * target
        {
            qp = Some(cbr::again(q, size, target));
            tracing::debug!(
                rung = r.rung.name(),
                bytes = size,
                target,
                qp,
                "a key frame over the CBR's target; encoding it again"
            );
        } else {
            break au;
        }
        r.drop_encoder();
        key = true;
    };
    // The CBR learns from every access unit, those the encoder's rate control picked the QP of
    // included, so that it takes up from there.
    if let (Some(bps), Some(q)) = (cbr_bps.or(r.bitrate()), qp.or(au.qp)) {
        r.cbr
            .sent(kind, pixels, q, au.data.len(), now, bps, cbr_fps);
        if let Some(picked) = picked.filter(|_| kind == Kind::Content) {
            r.cbr.picked(picked);
        }
        if kind == Kind::Content && r.rung == Rung::Native && r.constrained() {
            r.constraint.content(now, q, pixels);
        }
    }
    r.qp = qp;
    if !refine {
        r.damaged = 0.0;
    }
    let mut out = Vec::with_capacity(2);
    let codec = (!r.config_sent || r.announce)
        .then(|| {
            au.codec.clone().ok_or_else(|| {
                StreamError::Encoder("a stream's first access unit names no codec".into())
            })
        })
        .transpose()?;
    if r.announce {
        r.announce = false;
        tracing::info!(
            rung = r.rung.name(),
            width = geometry.width,
            height = geometry.height,
            picture_width = geometry.picture_width,
            picture_height = geometry.picture_height,
            codec = codec.as_deref().unwrap_or_default(),
            bitrate,
            fps,
            layers,
            "video stream"
        );
    }
    if !r.config_sent {
        // (Unless it went ahead of the stream, from the primed encoder, and is the same.)
        let codec = codec.expect("made above");
        if r.config_told.take().as_deref() != Some(codec.as_str()) {
            out.push(FromEncode::Config {
                rung: r.rung,
                codec,
                width: geometry.width,
                height: geometry.height,
                picture_width: geometry.picture_width,
                picture_height: geometry.picture_height,
                color,
            });
        }
        r.config_sent = true;
    }
    let c = &mut r.counts;
    c.frames += 1;
    c.keyframes += u64::from(au.key);
    c.refines += u64::from(refine);
    c.droppable += u64::from(au.droppable);
    c.bytes += au.data.len() as u64;
    if c.encode_us.len() == SAMPLES {
        c.encode_us.pop_front();
    }
    c.encode_us
        .push_back(t.elapsed().as_micros() as u64 + std::mem::take(&mut r.convert_us));
    r.last_au = Some(now);
    *frames += 1;
    // A key frame is the picture whole, whatever its encoder was told before it.
    let coded = (r.picture.as_mut().and_then(|p| p.coded())).filter(|_| !au.key);
    out.push(FromEncode::Frame {
        rung: r.rung,
        // The frame numbers count from 1 per session, across both rungs.
        frame: *frames,
        source,
        key: au.key,
        layer: au.layer,
        droppable: au.droppable,
        refine,
        data: au.data,
        coded,
    });
    r.settled_told = false;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs::File;
    use std::rc::Rc;

    use nix::fcntl::{FcntlArg, SealFlag, fcntl};
    use nix::sys::memfd::{MFdFlags, memfd_create};

    use super::*;
    use crate::backend::AccessUnit;

    /// A backend that records what is done to its pictures, by rung.
    #[derive(Default)]
    struct Recording(Rc<RefCell<Vec<(Rung, &'static str)>>>);

    struct Recorded {
        rung: Rung,
        geometry: Geometry,
        log: Rc<RefCell<Vec<(Rung, &'static str)>>>,
        encoder: bool,
    }

    impl Backend for Recording {
        type Picture = Recorded;

        fn color(&self) -> VideoColor {
            VideoColor::Bt709Full
        }

        fn codec(&self) -> salsa_ipc::encode::VideoCodec {
            salsa_ipc::encode::VideoCodec::Av1
        }

        fn picture(&mut self, rung: Rung, geometry: Geometry) -> Result<Recorded, StreamError> {
            self.0.borrow_mut().push((rung, "picture"));
            Ok(Recorded {
                rung,
                geometry,
                log: self.0.clone(),
                encoder: false,
            })
        }

        fn encoder(&self) -> serde_json::Value {
            serde_json::Value::Null
        }
    }

    impl Picture for Recorded {
        fn geometry(&self) -> Geometry {
            self.geometry
        }

        fn update(&mut self, _memfd: &Memfd, _damage: &[Rect]) -> Result<(), StreamError> {
            self.log.borrow_mut().push((self.rung, "update"));
            Ok(())
        }

        fn has_encoder(&self) -> bool {
            self.encoder
        }

        fn prime(&mut self, _settings: &Settings, _at_ms: u64) -> Result<(), StreamError> {
            self.log.borrow_mut().push((self.rung, "prime"));
            self.encoder = true;
            Ok(())
        }

        fn drop_encoder(&mut self) {
            self.encoder = false;
        }

        fn encode(
            &mut self,
            _settings: &Settings,
            _at_ms: u64,
            _key: bool,
        ) -> Result<Option<AccessUnit>, StreamError> {
            Ok(None)
        }
    }

    fn memfd(width: u16, height: u16) -> std::os::fd::OwnedFd {
        let fd = memfd_create(
            "test-picture",
            MFdFlags::MFD_CLOEXEC | MFdFlags::MFD_ALLOW_SEALING,
        )
        .unwrap();
        let file = File::from(fd);
        file.set_len(u64::from(width) * u64::from(height) * 4)
            .unwrap();
        let seals = SealFlag::F_SEAL_SHRINK | SealFlag::F_SEAL_GROW | SealFlag::F_SEAL_SEAL;
        fcntl(&file, FcntlArg::F_ADD_SEALS(seals)).unwrap();
        file.into()
    }

    /// A `Geometry` primes each started rung's picture before any picture is taken (`salsa
    /// frame` sends it as the surface is made, before the target draws it), and so does a rung's
    /// start between a `Geometry` and its first picture; a rung started once there is a picture
    /// encodes it at once, unprimed.
    #[tokio::test]
    async fn a_geometry_primes_the_started_rungs() {
        let recording = Recording::default();
        let log = recording.0.clone();
        let mut stream = Stream::new(recording, Instant::now());
        let taken = || std::mem::take(&mut *log.borrow_mut());
        stream.start(Rung::Native, Level::Full).unwrap();
        assert_eq!(taken(), [], "no geometry yet");
        stream.geometry(memfd(64, 48), 64, 48).unwrap();
        assert_eq!(
            taken(),
            [(Rung::Native, "picture"), (Rung::Native, "prime")]
        );
        stream.start(Rung::Watch, Level::Full).unwrap();
        assert_eq!(taken(), [(Rung::Watch, "picture"), (Rung::Watch, "prime")]);
        let whole = [Rect {
            x: 0,
            y: 0,
            width: 64,
            height: 48,
        }];
        stream.picture(1, &whole).unwrap();
        assert_eq!(taken(), [(Rung::Native, "update"), (Rung::Watch, "update")]);
        stream.stop(Rung::Watch);
        stream.start(Rung::Watch, Level::HalfRate).unwrap();
        assert_eq!(
            taken(),
            [(Rung::Watch, "picture"), (Rung::Watch, "update")],
            "a picture to encode at once"
        );
        stream.geometry(memfd(32, 16), 32, 16).unwrap();
        assert_eq!(
            taken(),
            [
                (Rung::Native, "picture"),
                (Rung::Native, "prime"),
                (Rung::Watch, "picture"),
                (Rung::Watch, "prime")
            ]
        );
    }
}
