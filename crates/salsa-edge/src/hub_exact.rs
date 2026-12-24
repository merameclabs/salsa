//! A still screen's pixels as they are, over the video (`docs/design/display-and-media.md`
//! §7.2, "Exact"). The video's picture of a still screen is as sharp as its codec makes it, which
//! is not the screen: its chroma is at half the resolution, so thin coloured text stays soft at
//! any quantizer. Once the native rung's picture is settled, its viewer is sent the screen's own
//! pixels over it, a part at a time.
//!
//! - **Who:** the one slot on the native rung, over V, whose client said it draws a
//!   `VideoFrame`'s `coded` parts alone and takes `Exact` (`Hello.exact`), while it is visible
//!   and its stream's picture is the surface's size (a scaled picture's parts wouldn't land on
//!   whole pixels).
//! - **What is stale:** what the page doesn't show exactly: everything at first and after an
//!   access unit of the whole picture (a key frame, or an encoder that doesn't say what it
//!   codes), else the `coded` parts of the access units sent since. An `Exact` part the page was
//!   never sent is stale too.
//! - **When:** `salsa encode` says the rung is settled ([`FromEncode::Settled`]): nothing left to
//!   sharpen, nothing new. The hub asks `salsa frame` for the stale parts ([`ToFrame::Exact`]),
//!   within a budget of 100 ms of the link's rate, and asks for what is left once that much time
//!   has passed, so that a slow link carries a screen in parts and an access unit never waits
//!   behind one. An access unit ends it: the screen moved.
//! - **What is still changing is left out:** what an access unit coded within the last
//!   [`STILL_FOR`] is asked for only once it has been left alone that long (`salsa frame` is
//!   told to avoid it; a refinement's access units don't count, the screen didn't change). A key typed, or a cursor's blink, is then no exact part of its own: a
//!   person typing is sent the video's bytes alone (an exact part for each key was seven times
//!   them), a blinking cursor's tile stays the video's, and the text beside it comes exact all
//!   the same.
//! - **An answer that crossed an access unit:** a part that touches what an access unit coded
//!   since the ask is not sent (the page would draw a picture older than the video's over it),
//!   and stays stale.

use salsa_ipc::picture::Rect;
use salsa_proto::video::Exact as SwpExact;

use super::*;

/// An ask's budget: this long of the link's rate, within [`MIN_BUDGET`] and [`MAX_BUDGET`].
const BUDGET_TIME: Duration = Duration::from_millis(100);
/// The exact parts' share of the rate control's target, in halves: 3, one and a half times it.
/// The target is what the video is held to while the screen moves, with room under the link's
/// rate for the delays it reads; a still screen's video sends nothing, so the parts take the
/// room too, and what they queue delays only themselves.
const RATE_HALVES: u64 = 3;
/// With no access unit of the native rung for this long, and the rung not held, the screen is
/// still, whether or not `salsa encode` said so: its word comes at its next pump, which a rung
/// let go by the hub's hold may wait long for.
const QUIET: Duration = Duration::from_millis(400);
const MIN_BUDGET: u32 = 4 * 1024;
const MAX_BUDGET: u32 = 256 * 1024;
/// What an access unit coded is asked for once no access unit coded it again for this long:
/// over a cursor's half blink (600 ms as terminals have it), and a slow typist's key.
const STILL_FOR: Duration = Duration::from_millis(700);
/// More stale rects than this are the whole picture.
const MAX_STALE: usize = 256;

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
    /// The ask in flight: its id, and what access units coded since it was sent.
    asked: Option<(u64, Stale)>,
    /// No ask before this: the last answer's bytes at the link's rate.
    next: Option<Instant>,
    /// The native rung's last access unit.
    last_frame: Option<Instant>,
    /// What access units coded within the last [`STILL_FOR`], and when each last was; and when
    /// one last coded the whole picture.
    fresh: Vec<(Rect, Instant)>,
    fresh_all: Option<Instant>,
    ids: u64,
    /// For the dev stats.
    asks: u64,
    parts: u64,
    bytes: u64,
    crossed: u64,
}

impl HubTask {
    /// An access unit of the native rung goes to its viewers: what it codes is no longer exact
    /// on the page, and the screen isn't still.
    pub(super) fn exact_frame(&mut self, coded: Option<&[Rect]>, refine: bool) {
        let e = &mut self.video.exact;
        e.settled = false;
        let now = Instant::now();
        e.last_frame = Some(now);
        match coded {
            // A refinement sharpens what is still: it is no change of the screen's.
            _ if refine => {}
            Some(rects) if e.fresh.len() + rects.len() <= MAX_STALE => {
                for r in rects {
                    match e.fresh.iter_mut().find(|f| f.0 == *r) {
                        Some(f) => f.1 = now,
                        None => e.fresh.push((*r, now)),
                    }
                }
            }
            _ => e.fresh_all = Some(now),
        }
        e.stale.add(coded);
        if let Some((_, since)) = e.asked.as_mut() {
            since.add(coded);
        }
    }

    /// The native rung's stream starts again (a `Config`): the page has nothing of it.
    pub(super) fn exact_reset(&mut self) {
        let e = &mut self.video.exact;
        (e.stale, e.settled, e.asked) = (Stale::All, false, None);
        e.fresh.clear();
        e.fresh_all = None;
    }

    /// `salsa encode` says the native rung's picture is settled.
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

    /// When the next ask is due, if one waits for its time: the last answer's bytes' time on
    /// the link, or now. None while the native rung is held (the hold's end is a moment of the
    /// hub's own, and the rungs' update asks) or nobody takes the parts.
    pub(super) fn exact_due(&self) -> Option<Instant> {
        let e = &self.video.exact;
        let display = self.session.display.is_some();
        if !display || self.video.rate_held || self.exact_viewer().is_none() {
            return None;
        }
        if !e.settled {
            // Still, once nothing came for long enough.
            return e.last_frame.map(|t| t + QUIET);
        }
        if e.asked.is_some() || e.stale.is_none() {
            return None;
        }
        // What is stale and still, at once (or when the last answer's bytes are through); else
        // when the first of what is still changing has been left alone long enough.
        let now = Instant::now();
        match self.exact_ripe(now) {
            Ok(()) => Some(e.next.unwrap_or(now).max(now)),
            Err(at) => Some(at.max(e.next.unwrap_or(at))),
        }
    }

    /// Whether something stale has been left alone for [`STILL_FOR`]; or when the first of it
    /// will have been.
    fn exact_ripe(&self, now: Instant) -> Result<(), Instant> {
        let e = &self.video.exact;
        if let Some(at) = e.fresh_all.map(|t| t + STILL_FOR).filter(|at| *at > now) {
            return Err(at);
        }
        let changing = |r: &Rect| (e.fresh.iter()).find(|f| f.0 == *r && f.1 + STILL_FOR > now);
        match &e.stale {
            Stale::All => Ok(()),
            Stale::Rects(rects) => match rects.iter().filter_map(changing).map(|f| f.1).min() {
                Some(first) if rects.iter().all(|r| changing(r).is_some()) => {
                    Err(first + STILL_FOR)
                }
                _ => Ok(()),
            },
        }
    }

    /// Asks `salsa frame` for the stale parts, if the screen is settled, the viewer takes them,
    /// none is asked for, and the last answer's bytes have had their time on the link.
    pub(super) fn exact_ask(&mut self) {
        let now = Instant::now();
        let quiet = (self.video.exact.last_frame).is_some_and(|t| now >= t + QUIET);
        if quiet && !self.video.rate_held {
            self.video.exact.settled = true;
        }
        let e = &self.video.exact;
        if !e.settled || e.asked.is_some() || e.stale.is_none() || e.next.is_some_and(|t| now < t) {
            return;
        }
        if self.exact_viewer().is_none() {
            // Nobody to send it to (a page hidden or away draws its next frame whole): all of
            // it is stale for whoever is next.
            self.video.exact.stale = Stale::All;
            return;
        }
        if self.video.rate_held || self.exact_ripe(now).is_err() {
            return;
        }
        let Some(display) = self.session.display.as_ref() else {
            return;
        };
        let budget = (u64::from(self.exact_rate()) * BUDGET_TIME.as_millis() as u64 / 8000)
            .clamp(u64::from(MIN_BUDGET), u64::from(MAX_BUDGET)) as u32;
        let e = &mut self.video.exact;
        e.ids += 1;
        e.asks += 1;
        e.next = None;
        // What is still changing is avoided, and stays stale: it is as if coded since the ask.
        e.fresh.retain(|f| f.1 + STILL_FOR > now);
        let avoid: Vec<Rect> = e.fresh.iter().map(|f| f.0).collect();
        let mut since = Stale::none();
        since.add(Some(&avoid));
        e.asked = Some((e.ids, since));
        let rects = match &e.stale {
            Stale::All => None,
            Stale::Rects(rects) => Some(rects.clone()),
        };
        display.frame(ToFrame::Exact {
            id: e.ids,
            rects,
            avoid,
            budget,
        });
    }

    /// The link's rate for the exact parts: one and a half times the native rung's rate
    /// control's target ([`RATE_HALVES`]).
    fn exact_rate(&self) -> u32 {
        let target = (self.video.rate.as_ref()).map_or(rate::MAX_BPS, rate::RateControl::target);
        (u64::from(target) * RATE_HALVES / 2).min(u64::from(u32::MAX)) as u32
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
        // What is stale now: what the budget left, and what was coded since the ask.
        let mut stale = since.clone();
        stale.add(Some(&left));
        let viewer = self.exact_viewer();
        let mut sent = 0u64;
        let mut messages = Vec::new();
        for (rect, data) in parts {
            let swp = SwpExact {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
                data,
            };
            if viewer.is_none() || since.touches(rect) || swp.data.is_empty() {
                stale.add(Some(&[rect]));
                self.video.exact.crossed += 1;
                continue;
            }
            sent += swp.data.len() as u64;
            messages.push((VIDEO, VideoMessage::Exact(swp).encode()));
        }
        let rate = u64::from(self.exact_rate()).max(1);
        let e = &mut self.video.exact;
        e.stale = stale;
        e.parts += messages.len() as u64;
        e.bytes += sent;
        e.next = Some(Instant::now() + Duration::from_millis(sent * 8000 / rate));
        if let Some(id) = viewer
            && !messages.is_empty()
        {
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
            "stale": match &e.stale {
                Stale::All => serde_json::json!("all"),
                Stale::Rects(r) => serde_json::json!(r.len()),
            },
            "asks": e.asks,
            "parts": e.parts,
            "bytes": e.bytes,
            "crossed": e.crossed,
        })
    }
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
