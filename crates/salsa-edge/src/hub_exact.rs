//! A still screen's pixels as they are, over the video (`docs/design/display-and-media.md`
//! §7.2, "Exact"). The video's picture of a still screen is as sharp as its codec makes it, which
//! is not the screen: its chroma is at half the resolution, so thin coloured text stays soft at
//! any quantizer. Its viewer is sent the screen's own pixels over it, a part at a time, where the
//! screen has stopped changing.
//!
//! - **Who:** the one slot on the native rung, over V, whose client said it draws a
//!   `VideoFrame`'s `coded` parts alone and takes `Exact` (`Hello.exact`), while it is visible
//!   and its stream's picture is the surface's size (a scaled picture's parts wouldn't land on
//!   whole pixels).
//! - **What is stale:** what the page doesn't show exactly: everything at first and after an
//!   access unit of the whole picture (a key frame, or an encoder that doesn't say what it
//!   codes), else the `coded` parts of the access units sent since. An `Exact` part the page was
//!   never sent is stale too.
//! - **When:** as soon as what is stale has been left alone ([`STILL_FOR`], below), whatever
//!   the rest of the screen does: the hub asks `salsa frame` for the stale parts
//!   ([`ToFrame::Exact`]) within a budget of 100 ms of the link's rate, and asks for what is
//!   left once that much time has passed, so that a slow link carries a screen in parts and an
//!   access unit never waits long behind one. Not while the video itself takes the link (a
//!   quarter of the parts' rate or more over the last half second: something plays).
//! - **In what form:** PNGs of runs of tiles; or, for a viewer whose client draws them
//!   (`Hello.exact_zstd`), zstd frames of rectangles of tiles (`salsa_frame::exact`), a third
//!   of the bytes or less for a page of type. And no tile the viewer has exact already is in
//!   an answer ([`ToFrame::Exact`]'s `have`).
//! - **A screen that changed at a pace and has just stopped** ([`HubTask::exact_stopped`]):
//!   its parts take the link whole, and the ask's budget is [`STOPPED_BUDGET_TIME`] of the
//!   link. What little is stale besides what changed last goes with it ([`ALONG`]).
//! - **The link's rate** for the parts is the most of one and a half times the rate control's
//!   target and nine tenths of what the link was seen to deliver while it queued
//!   ([`rate::RateControl::delivered`]). The target alone is far under a slow link's rate once
//!   an open's first second has cut it, and a still screen sends nothing that would grow it
//!   back.
//! - **No refinement first:** `salsa encode` is told that the viewer takes the parts
//!   ([`ToEncode::Exact`]) and then refines nothing by itself. A screen of text refined took
//!   two or three seconds of a 1 Mbit/s link, and the parts then covered every byte of it. Once
//!   nothing more is to be asked for, the hub says what the viewer has exact and the encoder
//!   refines the rest ([`ToEncode::Sharpen`]): a photograph's tiles, which no part covers. With
//!   something still changing for good (a cursor that blinks), it says so [`HOLD_MAX`] after
//!   the change, so that the rest isn't held back by it.
//! - **While the screen moves** (its access units with new content come to [`MOVING_BPS`] or
//!   more, or [`MOVING_UNITS`] of them in [`MOVING_WINDOW`]), nothing is asked for.
//! - **What is still changing is left out:** what an access unit coded within the last
//!   [`STILL_FOR`] is asked for only once it has been left alone that long (`salsa frame` is
//!   told to avoid it; a refinement's access units don't count, the screen didn't change). A key typed, or a cursor's blink, is then no exact part of its own: a
//!   person typing is sent the video's bytes alone (an exact part for each key was seven times
//!   them), a blinking cursor's tile stays the video's, and the text beside it comes exact all
//!   the same.
//! - **A small change comes as it is:** `salsa frame` sends a key's glyph or a moved caret
//!   itself, with no access unit of it ([`FromFrame::Direct`], while it is told the viewer
//!   takes parts: [`ToFrame::Direct`]); the hub passes it on at once
//!   ([`HubTask::exact_direct`]). An access unit that codes there afterwards makes the place
//!   stale as any does; one of an older picture than the part, which was being coded as the
//!   part was made, shows what was there before, and the place is asked for at once.
//! - **An answer that crossed an access unit:** a part that touches what an access unit coded
//!   since the ask is not sent (the page would draw a picture older than the video's over it),
//!   and stays stale.

use salsa_ipc::picture::Rect;
use salsa_proto::video::Exact as SwpExact;

use super::*;

/// An ask's budget: this long of the link's rate, within [`MIN_BUDGET`] and [`MAX_BUDGET`].
const BUDGET_TIME: Duration = Duration::from_millis(100);
/// And this long for an ask of what a screen that changed at a pace and has just stopped left
/// ([`HubTask::exact_stopped`]): nothing is behind those parts but the rest of them, and each
/// ask's answer was a part and a wait (a window a video closed over came in six asks over
/// 1.2 s of a 1 Mbit/s link, 72 kB that are 20 kB as one part).
const STOPPED_BUDGET_TIME: Duration = Duration::from_millis(500);
/// What is stale besides what changed last is asked for with it when all of it is no more
/// than this many times what changed last, as the tiles they touch: the ring of blocks a
/// video's access units coded around its window, not a page still on its way. (By itself it
/// was a second ask a quarter of a second after the first one's parts, for what one part
/// holds.)
const ALONG: u64 = 3;
/// The exact parts' share of the rate control's target, in halves: 3, one and a half times it.
/// The target is what the video is held to while the screen moves, with room under the link's
/// rate for the delays it reads; a still screen's video sends nothing, so the parts take the
/// room too, and what they queue delays only themselves.
const RATE_HALVES: u64 = 3;
/// The parts' rate is at least this share of what the link was seen to deliver, in tenths.
const DELIVERED_TENTHS: u64 = 9;
/// The video takes the link while its access units of the last [`BUSY_WINDOW`] come to this
/// share of the parts' rate or more: no part is asked for then.
const BUSY_SHARE: u64 = 4;
const BUSY_WINDOW: Duration = Duration::from_millis(500);
/// The encoder is told to refine this long after a change at the latest, where what changed
/// never stays still long enough to be asked for.
const HOLD_MAX: Duration = Duration::from_secs(2);
/// The parts take half the link for this long after an access unit with new content.
const CHANGED_LATELY: Duration = Duration::from_secs(1);
/// The most rects remembered as coded last ([`ExactState::first`]).
const MAX_FIRST: usize = 8;
const MIN_BUDGET: u32 = 4 * 1024;
const MAX_BUDGET: u32 = 256 * 1024;
/// What an access unit coded is asked for once no access unit coded it again for this long:
/// over a cursor's half blink (600 ms as terminals have it), and a slow typist's key.
const STILL_FOR: Duration = Duration::from_millis(700);
/// And for this long where the access unit coded [`BIG`] pixels or more (a window uncovered, a
/// page turned, a key frame): no caret blinks that wide, and a key typed goes to the viewer as
/// it is with no access unit ([`FromFrame::Direct`]).
const STILL_BIG: Duration = Duration::from_millis(250);
/// And for less where the screen had been changing at a pace and then didn't, on a link that
/// shows no queue: twice the time between its last two changes and [`STOPPED_MARGIN`],
/// [`STOPPED_LEAST`] at least. A video that a window closed over drew every 33 ms; a tenth of
/// a second with no picture of it is its end. Wrong, it costs one ask's parts, which the next
/// access unit crosses. On a link that queues the pictures come as the link lets them (a
/// 1 Mbit/s link's video stood for 600 ms behind one access unit of 17 kB, and the parts asked
/// for meanwhile were 25 kB more in front of it), so the pace says nothing there.
const STOPPED_LEAST: Duration = Duration::from_millis(100);
const STOPPED_MARGIN: Duration = Duration::from_millis(30);
/// While the screen moves or the video takes the link, the hub looks again this often.
const LOOK_AGAIN: Duration = Duration::from_millis(50);
/// And this long after an answer that sent nothing and left a part too large for an ask that
/// wasn't sure the screen had stopped ([`ToFrame::Exact`]'s `sure`).
const UNSURE_AGAIN: Duration = Duration::from_millis(100);
/// 256 × 256 pixels.
const BIG: u32 = 256 * 256;
/// The screen moves ([`MOVING_BPS`]) by its access units of this long.
const MOVING_WINDOW: Duration = Duration::from_millis(250);
/// The most direct parts remembered ([`ExactState::direct`]).
const MAX_DIRECT: usize = 64;
/// The screen moves while its access units with new content of the last [`BUSY_WINDOW`] come
/// to this rate or more: over a typist's keys and a cursor's blink, under a drag's or a
/// scroll's. Nothing is asked for meanwhile: a window dragged about uncovers and covers the
/// same places again and again, a scroll's video codes a ring of blocks around what scrolls
/// in every access unit, and a part for each of those was a third more bytes than a drag's
/// video and half as many again as a scroll's.
const MOVING_BPS: u64 = 64_000;
/// Or while the screen changed by [`MOVING_AREA`] or more this many times in the last
/// [`MOVING_WINDOW`], whatever the bytes: as an access unit coded it, or as `salsa frame`
/// composed it. A window dragged over an RDP desktop is 12 to 17 access units a second, some of
/// a hundred bytes (the codec finds the window where it was), and the parts asked for behind
/// it were 150 to 300 kbit/s beside the video's 180. And on a 1 Mbit/s link the parts
/// themselves held the video back: a part of 25 kB is a quarter of a second of the link, the
/// access units behind it came four a second, which by their bytes alone was a still screen,
/// and the next part was asked for (a video over a page of text: 14 access units and 210 kB of
/// parts in 3.3 s, the video's place among them, again and again). What the screen itself did
/// is `salsa frame`'s to say: it composes every frame, sent or not. Two within the window cost
/// a still screen no wait it didn't have ([`STILL_BIG`] is as long).
const MOVING_UNITS: usize = 2;
/// A change counts there from this many pixels: 128 × 128. A spinner or a clock that ticks ten
/// times a second is no moving screen, and the text around it comes exact all the same.
const MOVING_AREA: u32 = 128 * 128;
/// And while the controller holds a pointer button down, for this long after an access unit
/// with new content: a window dragged over an RDP desktop comes in bursts with a quarter of a
/// second and more between them (xrdp's), each pause long enough for the parts of the whole
/// window's place to be asked for, made and sent, and the next burst to cross them. A button
/// held over a screen that doesn't change holds nothing back past it. (xrdp's pauses in a
/// drag were up to 600 ms.)
const PRESSED_WINDOW: Duration = Duration::from_secs(1);
/// More stale rects than this are the whole picture.
const MAX_STALE: usize = 256;

/// How long what an access unit coded (`fresh`: where, when, and whether the access unit coded
/// [`BIG`] pixels or more in all) is left alone before it is asked for: `big` for such an
/// access unit's ([`ExactState::still_big`]), whatever the rect's own size. A window uncovered
/// is coded as rects of every size (the runs of blocks its edges cut), and each of them is the
/// window's end, not a caret's blink: held to its own size, the small ones waited 700 ms and
/// were holes in what was asked for meanwhile.
fn still(fresh: &(Rect, Instant, bool), big: Duration) -> Duration {
    match fresh.2 {
        true => big,
        false => STILL_FOR,
    }
}

/// What the page doesn't show exactly.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum Stale {
    #[default]
    All,
    Rects(Vec<Rect>),
}

impl Stale {
    fn none() -> Self {
        Self::Rects(Vec::new())
    }

    fn is_none(&self) -> bool {
        matches!(self, Self::Rects(r) if r.is_empty())
    }

    /// And what an access unit coded (`None`: the whole picture).
    fn add(&mut self, coded: Option<&[Rect]>) {
        match (&mut *self, coded) {
            (Self::Rects(mine), Some(more)) if mine.len() + more.len() <= MAX_STALE => {
                for r in more {
                    if !mine.contains(r) {
                        mine.push(*r);
                    }
                }
            }
            _ => *self = Self::All,
        }
    }

    fn touches(&self, rect: Rect) -> bool {
        let apart = |a: Rect, b: Rect| {
            a.x >= b.x.saturating_add(b.width)
                || b.x >= a.x.saturating_add(a.width)
                || a.y >= b.y.saturating_add(b.height)
                || b.y >= a.y.saturating_add(a.height)
        };
        match self {
            Self::All => true,
            Self::Rects(rects) => rects.iter().any(|r| !apart(*r, rect)),
        }
    }
}

/// The native rung's viewer's exact picture.
#[derive(Debug, Default)]
pub(crate) struct ExactState {
    stale: Stale,
    /// `salsa encode` said the rung is settled, and no access unit of it came since.
    settled: bool,
    /// The ask in flight: its id, and what access units coded since it was sent; and what it
    /// was told to avoid.
    asked: Option<(u64, Stale)>,
    asked_avoid: Vec<Rect>,
    /// No ask before this: the last answer's bytes at the link's rate.
    next: Option<Instant>,
    /// The native rung's last access unit.
    last_frame: Option<Instant>,
    /// What access units coded within the last [`STILL_FOR`], when each last was and whether
    /// that access unit coded [`BIG`] pixels or more; and when one last coded the whole picture.
    fresh: Vec<(Rect, Instant, bool)>,
    fresh_all: Option<Instant>,
    /// What `salsa encode` was last told of the viewer ([`ToEncode::Exact`]).
    told: Option<bool>,
    /// The parts sent since the encoder was last told to refine ([`ToEncode::Sharpen`]).
    sent: Vec<Rect>,
    /// The parts sent that no access unit, a refinement's either, has coded over since: what
    /// the viewer shows exact, [`MAX_STALE`] of them at most. An ask names them
    /// ([`ToFrame::Exact`]'s `have`).
    have: Vec<Rect>,
    /// The first access unit with new content since then: the encoder holds its refinement.
    held_since: Option<Instant>,
    /// (when, bytes) of the native rung's access units of the last [`BUSY_WINDOW`].
    recent: VecDeque<(Instant, usize)>,
    /// A controller holds a pointer button down ([`HubTask::exact_pressed`]).
    pressed: bool,
    /// What access units coded last, newest last, [`MAX_FIRST`] at most: asked for before the
    /// rest of what is stale. And what an ask of those alone left out, until its answer.
    first: Vec<Rect>,
    rest: Option<Stale>,
    /// What the budget left of an ask of what changed last: asked for before anything else,
    /// until none is left.
    first_left: Vec<Rect>,
    /// The time between the screen's last two changes of [`MOVING_AREA`] or more as `salsa
    /// frame` composed them, when it was under [`MOVING_WINDOW`]; and when the last was.
    pace: Option<Duration>,
    drew: Option<Instant>,
    /// The ask in flight is of what changed last alone: its parts take the link whole.
    asked_first: bool,
    /// The ask in flight is for zstd frames, not PNGs: its viewer's client draws them
    /// (`Hello.exact_zstd`).
    asked_zstd: bool,
    /// The ask in flight was made while the screen moved elsewhere or the video took the link.
    shared: bool,
    /// When the screen last changed by [`MOVING_AREA`] or more, of the last [`MOVING_WINDOW`]:
    /// as `salsa frame` composed it ([`HubTask::exact_drew`]), and as an access unit coded it.
    drawn: VecDeque<Instant>,
    moves: VecDeque<Instant>,
    /// What the viewer was sent as it is, with no access unit ([`FromFrame::Direct`]): each
    /// rect and its display frame, until an access unit codes there.
    direct: VecDeque<(Rect, u64)>,
    /// The direct parts sent since the ask that is out: its answer's parts there are older.
    direct_since: Vec<Rect>,
    /// Direct parts sent, and their bytes, for the dev stats.
    direct_parts: u64,
    direct_bytes: u64,
    ids: u64,
    /// For the dev stats.
    asks: u64,
    parts: u64,
    bytes: u64,
    crossed: u64,
}

impl ExactState {
    /// How long a big change is left alone ([`STILL_BIG`]; less after a screen that changed at
    /// a pace, [`STOPPED_LEAST`]).
    fn still_big(&self) -> Duration {
        match self.pace {
            Some(pace) => (pace * 2 + STOPPED_MARGIN).clamp(STOPPED_LEAST, STILL_BIG),
            None => STILL_BIG,
        }
    }
}

impl HubTask {
    /// An access unit of the native rung goes to its viewers: what it codes is no longer exact
    /// on the page, and the screen isn't still.
    pub(super) fn exact_frame(
        &mut self,
        coded: Option<&[Rect]>,
        refine: bool,
        bytes: usize,
        source: u64,
    ) {
        let e = &mut self.video.exact;
        e.settled = false;
        let now = Instant::now();
        // Where it codes over what the viewer was sent as it is, the viewer shows the video's
        // again. An access unit of an older picture than that part shows what was there
        // before: that is asked for at once, not once it has been left alone.
        let covers = |r: &Rect| coded.is_none_or(|c| Stale::Rects(c.to_vec()).touches(*r));
        let older: Vec<Rect> = (e.direct.iter())
            .filter(|(r, at)| source < *at && covers(r))
            .map(|d| d.0)
            .collect();
        e.direct.retain(|(r, _)| !covers(r));
        let older = Stale::Rects(older);
        e.last_frame = Some(now);
        let area = coded.map(|c| {
            c.iter()
                .map(|r| u32::from(r.width) * u32::from(r.height))
                .sum()
        });
        if !refine && area.is_none_or(|a: u32| a >= MOVING_AREA) {
            note(&mut e.moves, now);
        }
        while (e.recent.front()).is_some_and(|&(at, _)| now >= at + BUSY_WINDOW) {
            e.recent.pop_front();
        }
        if !refine {
            match coded {
                Some(rects) => {
                    e.first.retain(|r| !rects.contains(r));
                    e.first.extend_from_slice(rects);
                    let over = e.first.len().saturating_sub(MAX_FIRST);
                    e.first.drain(..over);
                }
                None => e.first.clear(),
            }
            e.recent.push_back((now, bytes));
            e.held_since.get_or_insert(now);
            // What it codes is the video's again, whatever part was sent of it.
            match coded {
                Some(rects) => {
                    let coded = Stale::Rects(rects.to_vec());
                    e.sent.retain(|r| !coded.touches(*r));
                }
                None => e.sent.clear(),
            }
        }
        // Whatever it is, the viewer draws it over what it had exact there.
        match coded {
            Some(rects) => {
                let coded = Stale::Rects(rects.to_vec());
                e.have.retain(|r| !coded.touches(*r));
            }
            None => e.have.clear(),
        }
        let big = e.still_big();
        e.fresh.retain(|f| f.1 + still(f, big) > now);
        let wide = area.is_none_or(|a: u32| a >= BIG);
        match coded {
            // A refinement sharpens what is still: it is no change of the screen's.
            _ if refine => {}
            Some(rects) if e.fresh.len() + rects.len() <= MAX_STALE => {
                // A wide change over what a wide change coded a moment ago is that place
                // coded again, whatever rects each named it by: a video's access units name
                // its window and the blocks around it a little differently each time, and
                // those of the one before its last were left alone a frame sooner than its
                // last one's, and asked for without them.
                if wide {
                    let coded = Stale::Rects(rects.to_vec());
                    for f in e.fresh.iter_mut().filter(|f| f.2 && coded.touches(f.0)) {
                        f.1 = now;
                    }
                }
                for r in rects.iter().filter(|r| !older.touches(**r)) {
                    match e.fresh.iter_mut().find(|f| f.0 == *r) {
                        Some(f) => (f.1, f.2) = (now, wide),
                        None => e.fresh.push((*r, now, wide)),
                    }
                }
            }
            _ => e.fresh_all = Some(now),
        }
        e.stale.add(coded);
        if let Some((_, since)) = e.asked.as_mut() {
            since.add(coded);
        }
        tracing::debug!(bytes, refine, area, source, "exact: an access unit");
    }

    /// The native rung's stream starts again (a `Config`): the page has nothing of it.
    pub(super) fn exact_reset(&mut self) {
        let e = &mut self.video.exact;
        (e.stale, e.settled, e.asked) = (Stale::All, false, None);
        (e.rest, e.first) = (None, Vec::new());
        e.first_left.clear();
        e.have.clear();
        e.fresh.clear();
        e.fresh_all = None;
        // A new stream's encoder knows nothing of the viewer.
        (e.told, e.held_since) = (None, None);
        e.sent.clear();
        e.direct.clear();
        e.direct_since.clear();
        // And `salsa frame` sends nothing as it is until that encoder is told.
        if let Some(display) = self.session.display.as_ref() {
            display.frame(ToFrame::Direct { on: false });
        }
    }

    /// `salsa frame` sent a small change as it is ([`FromFrame::Direct`]): its parts go to the
    /// viewer at once. With nobody to take them (the viewer went as they were made), they are
    /// stale for whoever is next: `salsa encode` was told that they went.
    pub(super) async fn exact_direct(&mut self, source: u64, parts: Vec<(Rect, Vec<u8>)>) {
        let viewer = self.exact_viewer();
        let e = &mut self.video.exact;
        let rects: Vec<Rect> = parts.iter().map(|p| p.0).collect();
        let Some(id) = viewer else {
            e.stale.add(Some(&rects));
            return;
        };
        let mut messages = Vec::with_capacity(parts.len());
        for (rect, data) in parts {
            if data.is_empty() {
                e.stale.add(Some(&[rect]));
                continue;
            }
            e.direct_parts += 1;
            e.direct_bytes += data.len() as u64;
            e.direct.push_back((rect, source));
            if e.asked.is_some() {
                e.direct_since.push(rect);
            }
            let swp = SwpExact {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
                data,
                fresh: true,
                zstd: false,
            };
            messages.push((VIDEO, VideoMessage::Exact(swp).encode()));
        }
        while e.direct.len() > MAX_DIRECT {
            e.direct.pop_front();
        }
        if !messages.is_empty() {
            let bytes: usize = messages.iter().map(|(_, m)| m.len()).sum();
            self.exact_counts(bytes as u64);
            self.send_desktop(&id, messages).await;
        }
    }

    /// The viewer is sent `bytes` of exact parts: the rate control counts them on its link.
    fn exact_counts(&mut self, bytes: u64) {
        if let Some(rate) = self.video.rate.as_mut() {
            rate.also(bytes, Instant::now());
        }
    }

    /// `salsa encode` says the native rung's picture is settled (the dev stats show it).
    pub(super) fn exact_settled(&mut self) {
        self.video.exact.settled = true;
        self.exact_ask();
    }

    /// The slot the exact parts go to, if it takes them now.
    fn exact_viewer(&self) -> Option<String> {
        let mut native = (self.slots.iter()).filter(|(_, s)| self.takes(s, Rung::Native));
        let (id, slot) = native.next()?;
        if native.next().is_some() {
            return None;
        }
        let exact = slot.conn.as_ref().is_some_and(|(_, link)| link.exact);
        let ready = !slot.awaits_key && !slot.behind && slot.visibility == Visibility::Visible;
        let unscaled = self.video.rungs[Rung::Native.index()].unscaled;
        (exact && ready && unscaled && self.agent.is_none()).then(|| id.clone())
    }

    /// Whether the viewer's client draws an `Exact` that is a zstd frame (`Hello.exact_zstd`).
    fn exact_zstd(&self, viewer: &str) -> bool {
        let link = self.slots.get(viewer).and_then(|s| s.conn.as_ref());
        link.is_some_and(|(_, link)| link.exact_zstd)
    }

    /// The rate of the access units with new content of the last [`BUSY_WINDOW`], in bits a
    /// second.
    fn exact_content_bps(&self, now: Instant) -> u64 {
        let recent = (self.video.exact.recent.iter()).filter(|(at, _)| now < *at + BUSY_WINDOW);
        let bytes: u64 = recent.map(|&(_, bytes)| bytes as u64).sum();
        bytes * 8000 / BUSY_WINDOW.as_millis() as u64
    }

    /// Whether the video's access units of the last [`BUSY_WINDOW`] take the link: a
    /// [`BUSY_SHARE`]th of the parts' rate or more.
    fn exact_busy(&self, now: Instant) -> bool {
        self.exact_content_bps(now) * BUSY_SHARE >= u64::from(self.exact_rate())
    }

    /// The controller's pointer has a button down, or none: a drag goes on while one is held.
    pub(super) fn exact_pressed(&mut self, pressed: bool) {
        if std::mem::replace(&mut self.video.exact.pressed, pressed) == pressed {
            return;
        }
        // `salsa encode` codes a drag's moving picture a step coarser.
        if let Some(display) = self.session.display.as_ref() {
            display.encode(ToEncode::Pressed { on: pressed });
        }
    }

    /// `salsa frame` composed a frame that changed `tiles` of the picture's 64 × 64 tiles: the
    /// screen's own word that it moves, whatever the link let the video send of it.
    pub(super) fn exact_drew(&mut self, tiles: u32) {
        if tiles * 64 * 64 >= MOVING_AREA {
            let now = Instant::now();
            // (No pace on a link that queues: there a video's pictures come as the link lets
            // them, and a gap in them is the link's, not the video's end.)
            let queued = (self.video.rate.as_ref()).is_some_and(|r| r.queued(now));
            let e = &mut self.video.exact;
            note(&mut e.drawn, now);
            let since = e.drew.replace(now).map(|at| now.duration_since(at));
            e.pace = since.filter(|gap| *gap < MOVING_WINDOW && !queued);
            tracing::debug!(tiles, queued, pace = ?e.pace, "exact: drew");
        }
    }

    /// Whether the screen moves ([`MOVING_BPS`], [`MOVING_UNITS`], [`PRESSED_WINDOW`]).
    fn exact_moving(&self, now: Instant) -> bool {
        if self.exact_changing(now) {
            return true;
        }
        if self.exact_dragging(now) {
            return true;
        }
        let recent = (self.video.exact.recent.iter()).filter(|(at, _)| now < *at + MOVING_WINDOW);
        let bytes: u64 = recent.map(|&(_, bytes)| bytes as u64).sum();
        bytes * 8000 / MOVING_WINDOW.as_millis() as u64 >= MOVING_BPS
    }

    /// A drag's pause is no still screen: the button is down, and the screen changed within
    /// the drag's window ([`PRESSED_WINDOW`]).
    fn exact_dragging(&self, now: Instant) -> bool {
        let e = &self.video.exact;
        e.pressed && (e.recent.back()).is_some_and(|(at, _)| now < *at + PRESSED_WINDOW)
    }

    /// The screen changes by [`MOVING_AREA`] or more again and again ([`MOVING_UNITS`] times in
    /// [`MOVING_WINDOW`]), and has not stopped: its last such change is no older than a big
    /// change is left alone ([`ExactState::still_big`]).
    fn exact_changing(&self, now: Instant) -> bool {
        let e = &self.video.exact;
        let big = e.still_big();
        let goes = |q: &VecDeque<Instant>| {
            q.iter().filter(|at| now < **at + MOVING_WINDOW).count() >= MOVING_UNITS
                && q.back().is_some_and(|at| now < *at + big)
        };
        goes(&e.drawn) || goes(&e.moves)
    }

    /// The screen had been changing at a pace and stopped, within the last [`CHANGED_LATELY`]:
    /// its last change, as `salsa frame` composed it, is older than a big change is left alone
    /// ([`ExactState::still_big`], which the pace made short). What its video weighed until
    /// then is over: the parts of what it left take the link whole, and wait for no half
    /// second without access units. (Not without a pace: on a link that queues a quarter of
    /// a second with no picture is as often the link's as the video's end. Taken for its end,
    /// a video's first frame was 60 kB of parts in front of it on a 1 Mbit/s link, the gap
    /// those made was taken for its end again, and its real end waited behind them all.)
    fn exact_stopped(&self, now: Instant) -> bool {
        let e = &self.video.exact;
        let since = e.drew.filter(|_| e.pace.is_some());
        since.is_some_and(|at| now >= at + e.still_big() && now < at + CHANGED_LATELY)
    }

    /// What changed last and has been left alone, of what is stale: asked for first, whatever
    /// the rest of the screen does (but a drag). What an earlier such ask's budget left, then
    /// what access units coded last.
    fn exact_newest(&self, now: Instant) -> Vec<Rect> {
        let e = &self.video.exact;
        if self.exact_dragging(now) || self.exact_changing(now) {
            return Vec::new();
        }
        let big = e.still_big();
        let changing = |r: &Rect| {
            e.fresh
                .iter()
                .any(|f| f.0 == *r && f.1 + still(f, big) > now)
        };
        let whole = e.fresh_all.is_some_and(|t| t + big > now);
        (e.first_left.iter().chain(e.first.iter()).copied())
            .filter(|r| !whole && !changing(r) && e.stale.touches(*r))
            .collect()
    }

    /// When the hub next has something to do for the exact parts on its own: an ask whose time
    /// comes (the last answer's bytes' on the link, what is stale left alone long enough, the
    /// video's access units gone quiet), or the encoder's word to refine. None while the native
    /// rung is held (the hold's end is a moment of the hub's own, and the rungs' update asks),
    /// an ask is out, or nobody takes the parts.
    pub(super) fn exact_due(&self) -> Option<Instant> {
        let e = &self.video.exact;
        let display = self.session.display.is_some();
        if !display || self.video.rate_held || self.exact_viewer().is_none() || e.asked.is_some() {
            return None;
        }
        let now = Instant::now();
        let sharpen = e.held_since.map(|t| t + HOLD_MAX);
        if e.stale.is_none() {
            // Nothing to ask for: the encoder is told at once (the rungs' update did).
            return None;
        }
        match self.exact_ripe(now) {
            // (What changed last waits for neither.)
            Ok(()) if !self.exact_newest(now).is_empty() => Some(e.next.unwrap_or(now).max(now)),
            // (While the screen moves: looked at again soon.)
            Ok(()) if self.exact_busy(now) || self.exact_moving(now) => Some(now + LOOK_AGAIN),
            Ok(()) => Some(e.next.unwrap_or(now).max(now)),
            Err(at) => Some(sharpen.map_or(at, |s| s.min(at))),
        }
    }

    /// Whether something stale has been left alone for [`STILL_FOR`]; or when the first of it
    /// will have been.
    fn exact_ripe(&self, now: Instant) -> Result<(), Instant> {
        let e = &self.video.exact;
        let big = e.still_big();
        if let Some(at) = e.fresh_all.map(|t| t + big).filter(|at| *at > now) {
            return Err(at);
        }
        let changing = |r: &Rect| (e.fresh.iter()).find(|f| f.0 == *r && f.1 + still(f, big) > now);
        match &e.stale {
            Stale::All => Ok(()),
            Stale::Rects(rects) => {
                let first = (rects.iter().filter_map(changing))
                    .map(|f| f.1 + still(f, big))
                    .min();
                match first {
                    Some(first) if rects.iter().all(|r| changing(r).is_some()) => Err(first),
                    _ => Ok(()),
                }
            }
        }
    }

    /// Tells `salsa encode` whether the native rung's viewer takes the parts, when that
    /// changed: it holds its refinement for the hub's word while one does.
    fn exact_tell(&mut self, on: bool) {
        // (An encoder that was told nothing refines by itself.)
        if self.video.exact.told.unwrap_or(false) == on {
            return;
        }
        let Some(display) = self.session.display.as_ref() else {
            return;
        };
        if !self.video.rungs[Rung::Native.index()].started {
            return;
        }
        // (The encoder first when it starts, `salsa frame` first when it ends: a part that goes
        // as it is with an encoder that codes it too is two pictures of one change, and right;
        // one that neither sends is none.)
        if !on {
            display.frame(ToFrame::Direct { on });
        }
        display.encode(ToEncode::Exact {
            rung: Rung::Native,
            on,
        });
        if on {
            display.frame(ToFrame::Direct { on });
        }
        let e = &mut self.video.exact;
        e.told = Some(on);
        if on {
            // Whatever it was refining is held from now: the hub's word is owed.
            e.held_since.get_or_insert(Instant::now());
        } else {
            // It refines by itself again.
            e.held_since = None;
            e.sent.clear();
        }
    }

    /// Tells `salsa encode` to refine what the viewer doesn't have exact, if it holds a
    /// refinement or parts went since it was last told.
    fn exact_sharpen(&mut self) {
        let e = &mut self.video.exact;
        if e.held_since.is_none() && e.sent.is_empty() {
            return;
        }
        let mut exact = std::mem::take(&mut e.sent);
        exact.truncate(salsa_ipc::encode::MAX_EXACT);
        e.held_since = None;
        if let Some(display) = self.session.display.as_ref() {
            display.encode(ToEncode::Sharpen {
                rung: Rung::Native,
                exact,
            });
        }
    }

    /// The exact parts' next step: asks `salsa frame` for what is stale and has been left
    /// alone, if the viewer takes parts, none is asked for, the video leaves the link to them
    /// and the last answer's bytes have had their time on it; and with nothing to ask for,
    /// tells the encoder to refine what no part covers.
    pub(super) fn exact_ask(&mut self) {
        let now = Instant::now();
        let on = self.exact_viewer().is_some() && self.session.display.is_some();
        self.exact_tell(on);
        if !on {
            // Nobody to send it to (a page hidden or away draws its next frame whole): all of
            // it is stale for whoever is next.
            let e = &mut self.video.exact;
            (e.stale, e.asked) = (Stale::All, None);
            (e.rest, e.first) = (None, Vec::new());
            e.first_left.clear();
            e.have.clear();
            return;
        }
        if self.video.exact.asked.is_some() || self.video.rate_held {
            return;
        }
        let ripe = self.exact_ripe(now);
        let e = &self.video.exact;
        if e.stale.is_none() || ripe.is_err() {
            // Nothing to ask for now. With nothing waiting either, or with what waits changing
            // for too long, the encoder refines the rest.
            let long = e.held_since.is_some_and(|t| now >= t + HOLD_MAX);
            if e.stale.is_none() || long {
                self.exact_sharpen();
            }
            return;
        }
        // What changed last and stopped is asked for whatever else moves or plays.
        let newest = self.exact_newest(now);
        // (A screen that changed at a pace and has just stopped isn't one that moves or plays,
        // whatever its last half second's access units weigh.)
        let shared = self.exact_dragging(now)
            || (!self.exact_stopped(now) && (self.exact_busy(now) || self.exact_moving(now)));
        if e.next.is_some_and(|t| now < t) || (shared && newest.is_empty()) {
            return;
        }
        let Some(display) = self.session.display.as_ref() else {
            return;
        };
        let stopped = self.exact_stopped(now) && !newest.is_empty();
        let time = if stopped {
            STOPPED_BUDGET_TIME
        } else {
            BUDGET_TIME
        };
        let budget = (u64::from(self.exact_rate()) * time.as_millis() as u64 / 8000)
            .clamp(u64::from(MIN_BUDGET), u64::from(MAX_BUDGET)) as u32;
        let zstd = (self.exact_viewer()).is_some_and(|id| self.exact_zstd(&id));
        let e = &mut self.video.exact;
        e.ids += 1;
        e.asks += 1;
        e.next = None;
        // What is still changing is avoided, and stays stale: it is as if coded since the ask.
        let big = e.still_big();
        e.fresh.retain(|f| f.1 + still(f, big) > now);
        let avoid: Vec<Rect> = e.fresh.iter().map(|f| f.0).collect();
        e.direct_since.clear();
        e.asked = Some((e.ids, Stale::none()));
        e.asked_avoid = avoid.clone();
        // What changed last comes first, by itself, when more than it is stale: a window that
        // closed over a page still on its way is what the person looks at.
        // (What is still changing waits its turn.)
        e.first.retain(|r| avoid.contains(r));
        e.first_left.clear();
        e.shared = shared;
        // (As the 64 × 64 tiles the rects touch: they lie one over another.)
        let area = |rects: &[Rect]| -> u64 {
            let mut tiles = std::collections::HashSet::new();
            for r in rects.iter().filter(|r| r.width > 0 && r.height > 0) {
                let (x1, y1) = (
                    (u32::from(r.x) + u32::from(r.width) - 1) / 64,
                    (u32::from(r.y) + u32::from(r.height) - 1) / 64,
                );
                for ty in u32::from(r.y) / 64..=y1 {
                    tiles.extend((u32::from(r.x) / 64..=x1).map(|tx| (tx, ty)));
                }
            }
            tiles.len() as u64
        };
        let more = match &e.stale {
            Stale::All => true,
            // (The little that is stale besides goes along.)
            Stale::Rects(rects) if area(rects) <= ALONG * area(&newest) => false,
            Stale::Rects(rects) => rects.iter().any(|r| !newest.contains(r)),
        };
        e.asked_first = !newest.is_empty();
        let rects = if !newest.is_empty() && more {
            e.rest = Some(match &e.stale {
                Stale::All => Stale::All,
                Stale::Rects(rects) => Stale::Rects(
                    rects
                        .iter()
                        .copied()
                        .filter(|r| !newest.contains(r))
                        .collect(),
                ),
            });
            Some(newest)
        } else {
            match &e.stale {
                Stale::All => None,
                Stale::Rects(rects) => Some(rects.clone()),
            }
        };
        tracing::debug!(
            id = e.ids,
            rects = rects.as_ref().map(Vec::len),
            avoid = avoid.len(),
            budget,
            first = e.asked_first,
            "exact: asked"
        );
        e.asked_zstd = zstd;
        // What the viewer has exact already is in no part again: what is stale is rects as
        // the access units named them, one over another, and a part sent for one covers much
        // of the next.
        let have = e.have.clone();
        // Whether the screen is known to have stopped: its last change of [`MOVING_AREA`] or
        // more, as `salsa frame` composed it, is older than a big change is left alone after
        // a pace, and than twice that without one (on a link that queues, a quarter of a
        // second with no picture is as often the link's as the video's end). Only then does a
        // part of far more than the budget go.
        let sure = e.drew.is_none_or(|at| {
            now >= at
                + match e.pace {
                    Some(_) => big,
                    None => 2 * STILL_BIG,
                }
        });
        display.frame(ToFrame::Exact {
            id: e.ids,
            rects,
            avoid,
            have,
            budget,
            zstd,
            sure,
        });
    }

    /// The link's rate for the exact parts: one and a half times the native rung's rate
    /// control's target ([`RATE_HALVES`]), or [`DELIVERED_TENTHS`] of what the link was seen
    /// to deliver, if that is more.
    fn exact_rate(&self) -> u32 {
        let rate = self.video.rate.as_ref();
        let target = rate.map_or(rate::MAX_BPS, rate::RateControl::target);
        let delivered = rate.and_then(rate::RateControl::delivered).unwrap_or(0);
        (u64::from(target) * RATE_HALVES / 2)
            .max(u64::from(delivered) * DELIVERED_TENTHS / 10)
            .min(u64::from(u32::MAX)) as u32
    }

    /// `salsa frame`'s answer: its parts go to the viewer, but those an access unit crossed.
    pub(super) async fn exact_made(
        &mut self,
        id: u64,
        parts: Vec<(Rect, Vec<u8>)>,
        left: Vec<Rect>,
    ) {
        let e = &mut self.video.exact;
        let Some((_, since)) = e.asked.take_if(|(asked, _)| *asked == id) else {
            return;
        };
        // What is stale now: what the budget left, what was coded since the ask, and what the
        // ask left out.
        let mut stale = since.clone();
        stale.add(Some(&left));
        match e.rest.take() {
            Some(Stale::All) => stale = Stale::All,
            Some(Stale::Rects(rest)) => stale.add(Some(&rest)),
            None => {}
        }
        let viewer = self.exact_viewer();
        // (A viewer that came since the ask may draw PNGs alone: the parts are asked for again.)
        let zstd = self.video.exact.asked_zstd;
        let viewer = viewer.filter(|id| !zstd || self.exact_zstd(id));
        let mut sent = 0u64;
        let mut messages = Vec::new();
        for (rect, data) in parts {
            let swp = SwpExact {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
                data,
                fresh: false,
                zstd,
            };
            if viewer.is_none() || since.touches(rect) || swp.data.is_empty() {
                stale.add(Some(&[rect]));
                self.video.exact.crossed += 1;
                continue;
            }
            // (Older than a part that went as it was: the viewer has that. A tile's run holds
            // more than the part, so it is asked for again.)
            if Stale::Rects(self.video.exact.direct_since.clone()).touches(rect) {
                stale.add(Some(&[rect]));
                self.video.exact.crossed += 1;
                continue;
            }
            sent += swp.data.len() as u64;
            self.video.exact.sent.push(rect);
            let have = &mut self.video.exact.have;
            have.retain(|r| *r != rect);
            have.push(rect);
            let over = have.len().saturating_sub(MAX_STALE);
            have.drain(..over);
            messages.push((VIDEO, VideoMessage::Exact(swp).encode()));
        }
        let rate = u64::from(self.exact_rate()).max(1);
        let e = &mut self.video.exact;
        // What the ask avoided stays stale, but where a part that was sent took it in (a
        // rectangle of tiles' may: the viewer has it as the screen had it then).
        let within = |inner: &Rect, outer: &Rect| {
            inner.x >= outer.x
                && inner.y >= outer.y
                && u32::from(inner.x) + u32::from(inner.width)
                    <= u32::from(outer.x) + u32::from(outer.width)
                && u32::from(inner.y) + u32::from(inner.height)
                    <= u32::from(outer.y) + u32::from(outer.height)
        };
        let avoided: Vec<Rect> = (std::mem::take(&mut e.asked_avoid).into_iter())
            .filter(|a| !e.have.iter().any(|part| within(a, part)))
            .collect();
        stale.add(Some(&avoided));
        e.stale = stale;
        e.parts += messages.len() as u64;
        e.bytes += sent;
        // The bytes' time on the link; twice that while the screen has changed lately, so that
        // the parts take half the link and the video's next access unit the other. But for
        // what changed last, which is what stopped: nothing waits behind it but the rest.
        let changed =
            (e.recent.back()).is_some_and(|(at, _)| Instant::now() < *at + CHANGED_LATELY);
        let first = std::mem::take(&mut e.asked_first);
        if first {
            // What the budget left of what changed last is next.
            e.first_left = left.iter().copied().take(MAX_STALE).collect();
        }
        let share = if (changed && !first) || std::mem::take(&mut e.shared) {
            2
        } else {
            1
        };
        // (Nothing sent of what was left: a part too large for an ask that wasn't sure the
        // screen had stopped. It is asked for again a little later, when it may be.)
        let wait = match sent == 0 && !left.is_empty() {
            true => UNSURE_AGAIN,
            false => Duration::from_millis(share * sent * 8000 / rate),
        };
        e.next = Some(Instant::now() + wait);
        tracing::debug!(
            id,
            parts = messages.len(),
            sent,
            rate,
            share,
            wait_ms = share * sent * 8000 / rate,
            "exact: answered"
        );
        if let Some(id) = viewer
            && !messages.is_empty()
        {
            self.exact_counts(sent);
            self.send_desktop(&id, messages).await;
        }
        self.exact_ask();
    }

    /// The dev stats' `video.exact`.
    pub(super) fn exact_json(&self) -> serde_json::Value {
        let e = &self.video.exact;
        // Why nobody is sent them, when nobody is: the native rung's slots, and each condition.
        let native: Vec<&Slot> = (self.slots.values())
            .filter(|s| self.takes(s, Rung::Native))
            .collect();
        let why = serde_json::json!({
            "native": native.len(),
            "says_exact": native.iter().any(|s| s.conn.as_ref().is_some_and(|(_, l)| l.exact)),
            "awaits_key": native.iter().any(|s| s.awaits_key),
            "visible": native.iter().all(|s| s.visibility == Visibility::Visible),
            "unscaled": self.video.rungs[Rung::Native.index()].unscaled,
            "held": self.video.rate_held,
        });
        serde_json::json!({
            "viewer": self.exact_viewer().is_some(),
            "why": why,
            "settled": e.settled,
            "told": e.told,
            "held": e.held_since.is_some(),
            "rate_bps": self.exact_rate(),
            "stale": match &e.stale {
                Stale::All => serde_json::json!("all"),
                Stale::Rects(r) => serde_json::json!(r.len()),
            },
            "direct": {"parts": e.direct_parts, "bytes": e.direct_bytes},
            "asks": e.asks,
            "parts": e.parts,
            "bytes": e.bytes,
            "crossed": e.crossed,
        })
    }
}

/// Notes a moment in `q`, which keeps [`MOVING_WINDOW`] of them.
fn note(q: &mut VecDeque<Instant>, now: Instant) {
    while q.front().is_some_and(|at| now >= *at + MOVING_WINDOW) {
        q.pop_front();
    }
    q.push_back(now);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: u16, y: u16, width: u16, height: u16) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    /// What is stale grows by what each access unit codes, and is everything after one of the
    /// whole picture or more rects than are worth naming.
    #[test]
    fn stale_is_what_access_units_coded() {
        let mut s = Stale::none();
        assert!(s.is_none());
        assert!(!s.touches(rect(0, 0, 10, 10)));
        s.add(Some(&[rect(16, 16, 32, 16)]));
        s.add(Some(&[rect(16, 16, 32, 16), rect(100, 0, 8, 8)]));
        assert_eq!(
            s,
            Stale::Rects(vec![rect(16, 16, 32, 16), rect(100, 0, 8, 8)])
        );
        assert!(s.touches(rect(0, 0, 17, 17)));
        assert!(!s.touches(rect(0, 0, 16, 64)), "beside it");
        assert!(!s.touches(rect(48, 16, 8, 8)));
        s.add(None);
        assert_eq!(s, Stale::All);
        assert!(s.touches(rect(500, 500, 1, 1)));
        let mut many = Stale::none();
        for i in 0..=MAX_STALE as u16 {
            many.add(Some(&[rect(i, 0, 1, 1)]));
        }
        assert_eq!(many, Stale::All);
        assert_eq!(Stale::default(), Stale::All);
    }
}
