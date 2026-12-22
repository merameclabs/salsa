//! An agent's marks on a watched desktop: `annotate` (MCP's, and REST's
//! `POST /sessions/{handle}/annotate`) points at, boxes, circles or leaves a note on part of the
//! desktop, for the person who watches it.
//!
//! - **Never in the target's pixels:** the marks go to the session's watchers as SWP's `Marks`,
//!   and every view (the app's watching tab, the live view, an embedder's `<salsa-desktop>`) draws
//!   them over its canvas. What the agent observes, the screen a held call shows and the target's
//!   own apps are as they were.
//! - **Not an act:** it needs no lease, so it draws while a person holds the session (when the
//!   agent most needs to point), and no step. It is a policy action of its own, `annotate`, which
//!   the built-in policy allows; its command is the marks' summary in screen pixels.
//! - **How long:** a mark lasts until the agent clears it (`clear`), its `ttl_ms` passes (30 s by
//!   default, at most 10 min), the session closes, or newer marks replace it: at most
//!   [`MAX_MARKS`] at once, the oldest giving way. A change of the screen's size drops the marks
//!   made on the old one.
//! - **Every node:** the marks are kept with the session's lease, on the node that holds the
//!   session; a watcher on another node reaches its hub through the relay.
//! - **Recorded**: each mark's `mark` event, and the `mark_ended` of
//!   those a call or their time ended, go to the session's recording with its calls
//!   ([`salsa_rec::marks`]), so its player draws them as the watchers saw them. The session's end
//!   ends the rest there.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use salsa_proto::control::{self, MarkKind};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::api::ApiError;
use crate::desktop::{Point, Region, Space, chars_within, within};

/// The most marks at once, and in one call.
pub(crate) const MAX_MARKS: usize = control::MAX_MARKS;
/// A label's most characters.
pub(crate) const MAX_LABEL: usize = 64;
/// A note's most characters.
pub(crate) const MAX_NOTE: usize = 280;
/// `ttl_ms`: 1 to 600,000, 30,000 by default.
pub(crate) const DEFAULT_TTL_MS: u64 = 30_000;
pub(crate) const MAX_TTL_MS: u64 = 600_000;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnnotateBody {
    marks: Option<Vec<MarkBody>>,
    space: Option<Space>,
    clear: Option<bool>,
    ttl_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MarkBody {
    #[serde(rename = "type")]
    kind: KindBody,
    at: Option<Point>,
    rect: Option<Region>,
    text: Option<String>,
    label: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum KindBody {
    Point,
    Box,
    Circle,
    Note,
}

/// One mark as a call asks for it, in the call's space.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Asked {
    pub(crate) kind: MarkKind,
    /// A box's or a circle's rect; a point's or a note's point, of no size.
    pub(crate) rect: Region,
    pub(crate) label: String,
    pub(crate) text: String,
}

/// `annotate`'s arguments, with the defaults applied: only their shape is checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AnnotateArgs {
    pub(crate) marks: Vec<Asked>,
    pub(crate) space: Space,
    pub(crate) clear: bool,
    pub(crate) ttl_ms: u64,
}

/// A label's or a note's words: `range` characters, a line break in a note alone.
fn words(
    name: &str,
    value: &str,
    range: std::ops::RangeInclusive<usize>,
    lines: bool,
) -> Result<(), ApiError> {
    chars_within(name, value, range)?;
    if value
        .chars()
        .any(|c| c.is_control() && !(lines && c == '\n'))
    {
        return Err(ApiError::invalid(format!(
            "{name} may hold no control character{}",
            if lines { " but a line break" } else { "" }
        )));
    }
    Ok(())
}

/// `annotate`'s body (REST's, and MCP's arguments but its own).
pub(crate) fn annotate_request(body: &[u8]) -> Result<AnnotateArgs, ApiError> {
    let b: AnnotateBody = crate::api::parse(body, true)?;
    let clear = b.clear.unwrap_or(false);
    let list = b.marks.unwrap_or_default();
    if list.is_empty() && !clear {
        return Err(ApiError::invalid("give marks, clear: true, or both"));
    }
    within("marks' length", list.len() as u64, 0..=MAX_MARKS as u64)?;
    let ttl_ms = within("ttl_ms", b.ttl_ms.unwrap_or(DEFAULT_TTL_MS), 1..=MAX_TTL_MS)?;
    let mut marks = Vec::with_capacity(list.len());
    for (i, m) in list.into_iter().enumerate() {
        let name = |f: &str| format!("marks[{i}].{f}");
        let kind = match m.kind {
            KindBody::Point => MarkKind::Point,
            KindBody::Box => MarkKind::Box,
            KindBody::Circle => MarkKind::Circle,
            KindBody::Note => MarkKind::Note,
        };
        // Each coordinate within the most any space takes, as act's.
        let rect = match (kind.sized(), m.at, m.rect) {
            (false, Some(at), None) => {
                within(&name("at.x"), at.x, 0..=8191)?;
                within(&name("at.y"), at.y, 0..=8191)?;
                Region {
                    x: at.x,
                    y: at.y,
                    width: 0,
                    height: 0,
                }
            }
            (true, None, Some(r)) => {
                within(&name("rect.x"), r.x, 0..=8191)?;
                within(&name("rect.y"), r.y, 0..=8191)?;
                within(&name("rect.width"), r.width, 1..=8192)?;
                within(&name("rect.height"), r.height, 1..=8192)?;
                r
            }
            _ => {
                let (want, other) = if kind.sized() {
                    ("rect", "at")
                } else {
                    ("at", "rect")
                };
                return Err(ApiError::invalid(format!(
                    "{} is a {}: it takes {want}, not {other}",
                    name("type"),
                    kind.as_str()
                )));
            }
        };
        let text = match (kind, m.text) {
            (MarkKind::Note, Some(text)) => {
                words(&name("text"), &text, 1..=MAX_NOTE, true)?;
                text
            }
            (MarkKind::Note, None) => {
                return Err(ApiError::invalid(format!("{} is required", name("text"))));
            }
            (_, Some(_)) => {
                return Err(ApiError::invalid(format!(
                    "{} is a {}: only a note has text",
                    name("type"),
                    kind.as_str()
                )));
            }
            (_, None) => String::new(),
        };
        if let Some(label) = &m.label {
            words(&name("label"), label, 1..=MAX_LABEL, false)?;
        }
        let label = m.label.unwrap_or_default();
        marks.push(Asked {
            kind,
            rect,
            label,
            text,
        });
    }
    Ok(AnnotateArgs {
        marks,
        space: b.space.unwrap_or_default(),
        clear,
        ttl_ms,
    })
}

/// One mark, on the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mark {
    pub(crate) id: u64,
    pub(crate) kind: MarkKind,
    /// x, y, width and height in screen pixels: a point's and a note's of no size.
    pub(crate) rect: [u64; 4],
    pub(crate) label: String,
    pub(crate) text: String,
    until: Instant,
}

impl Mark {
    /// As a policy's command reads it: `circle 100,200 80x40 "Sign in"`, `note 190,210 "…"`.
    fn summary(&self) -> String {
        let [x, y, w, h] = self.rect;
        let mut s = format!("{} {x},{y}", self.kind.as_str());
        if self.kind.sized() {
            s.push_str(&format!(" {w}x{h}"));
        }
        for words in [&self.label, &self.text] {
            if !words.is_empty() {
                s.push_str(&format!(" {words:?}"));
            }
        }
        s
    }
}

/// An annotate's marks placed on the screen, before they are put: what the policy decides.
#[derive(Debug, Clone)]
pub(crate) struct Placed {
    screen: (u16, u16),
    marks: Vec<Mark>,
    clear: bool,
    ttl: Duration,
}

impl Placed {
    /// The marks' summary, `; `-separated; `clear` alone when it only clears.
    pub(crate) fn summary(&self) -> String {
        let mut parts: Vec<String> = self.marks.iter().map(Mark::summary).collect();
        if self.clear {
            parts.insert(0, "clear".into());
        }
        crate::desktop::summary(&parts)
    }
}

/// `args`' marks on a `screen`-sized screen whose whole-screen image is `image`: each point and
/// rect in its space must lie within it, as an act's.
pub(crate) fn place(
    args: &AnnotateArgs,
    image: (u32, u32),
    screen: (u16, u16),
) -> Result<Placed, ApiError> {
    let until = Instant::now() + Duration::from_millis(args.ttl_ms);
    let marks = args
        .marks
        .iter()
        .map(|m| {
            let rect = if m.kind.sized() {
                let r = crate::desktop::region_to_screen(m.rect, args.space, image, screen)?;
                [r.x, r.y, r.width, r.height].map(u64::from)
            } else {
                let (x, y) = crate::desktop::point_to_screen(
                    (m.rect.x, m.rect.y),
                    args.space,
                    image,
                    screen,
                )?;
                [x.into(), y.into(), 0, 0]
            };
            Ok(Mark {
                id: 0,
                kind: m.kind,
                rect,
                label: m.label.clone(),
                text: m.text.clone(),
                until,
            })
        })
        .collect::<Result<_, ApiError>>()?;
    Ok(Placed {
        screen,
        marks,
        clear: args.clear,
        ttl: Duration::from_millis(args.ttl_ms),
    })
}

/// Salsa's marks of a held act's targets on a `screen`-sized screen: a
/// point at each of `points`, in screen pixels, numbered from 1 in the act's order as a
/// confirmation's screen numbers them, at most [`MAX_MARKS`], for `ttl`.
pub(crate) fn targets(screen: (u16, u16), points: &[(u16, u16)], ttl: Duration) -> Placed {
    let until = Instant::now() + ttl;
    let marks = points
        .iter()
        .take(MAX_MARKS)
        .enumerate()
        .map(|(i, &(x, y))| Mark {
            id: 0,
            kind: MarkKind::Point,
            rect: [x.into(), y.into(), 0, 0],
            label: (i + 1).to_string(),
            text: String::new(),
            until,
        })
        .collect();
    Placed {
        screen,
        marks,
        clear: false,
        ttl,
    }
}

/// `args`' marks placed on `desk`'s screen as it is now.
pub(crate) fn placed(desk: &crate::desktop::Desk, args: &AnnotateArgs) -> Result<Placed, ApiError> {
    let screen = desk.screen().ok_or_else(|| {
        ApiError::new(crate::api::Code::Internal, "the session has no screen yet")
    })?;
    place(args, crate::desktop::image_of(screen, desk.profile), screen)
}

/// A session's marks now.
#[derive(Debug, Default)]
pub(crate) struct Marks(Mutex<Inner>);

#[derive(Debug, Default)]
struct Inner {
    /// The last id given.
    last: u64,
    /// The screen they are on; none before the first.
    screen: Option<(u16, u16)>,
    list: Vec<Mark>,
}

impl Marks {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Puts `placed`'s marks for `by` in its call `call`, after clearing the others if it says so
    /// (or if they were made on a screen of another size), the oldest giving way past
    /// [`MAX_MARKS`]: their ids, and how many there are now. What changed goes to `record` as
    /// the recording's events ([`salsa_rec::marks`]), in the order it changed: an end, then
    /// each mark put, then an end of those that gave way.
    fn put(
        &self,
        placed: Placed,
        by: &str,
        call: Option<u64>,
        mut record: impl FnMut(Value),
    ) -> (Vec<u64>, usize) {
        let mut inner = self.inner();
        let n = inner.list.len();
        if placed.clear {
            ended(&mut record, inner.list.drain(..n), "cleared");
        } else if inner.screen != Some(placed.screen) {
            ended(&mut record, inner.list.drain(..n), "replaced");
        }
        inner.screen = Some(placed.screen);
        let (w, h) = placed.screen;
        let mut ids = Vec::with_capacity(placed.marks.len());
        for mut m in placed.marks {
            inner.last += 1;
            m.id = inner.last;
            ids.push(m.id);
            let [x, y, width, height] = m.rect;
            record(json!({
                "event": salsa_rec::marks::MARK, "call": call, "by": by, "id": m.id,
                "type": m.kind.as_str(),
                "rect": {"x": x, "y": y, "width": width, "height": height},
                "label": m.label, "text": m.text, "screen": {"width": w, "height": h},
            }));
            inner.list.push(m);
        }
        // Never one of those put: a call puts at most MAX_MARKS.
        let over = inner.list.len().saturating_sub(MAX_MARKS);
        ended(&mut record, inner.list.drain(..over), "replaced");
        (ids, inner.list.len())
    }

    /// Takes away the marks whose time ran out: whether any were. Their end goes to `record`.
    fn expire(&self, record: impl FnMut(Value)) -> bool {
        let now = Instant::now();
        let mut inner = self.inner();
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut inner.list)
            .into_iter()
            .partition(|m| m.until <= now);
        inner.list = kept;
        let any = !gone.is_empty();
        ended(record, gone.into_iter(), "expired");
        any
    }

    /// Takes away those of the marks `ids` that are still there: whether any were. Their end goes
    /// to `record`.
    fn remove(&self, ids: &[u64], record: impl FnMut(Value)) -> bool {
        let mut inner = self.inner();
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut inner.list)
            .into_iter()
            .partition(|m| ids.contains(&m.id));
        inner.list = kept;
        let any = !gone.is_empty();
        ended(record, gone.into_iter(), "cleared");
        any
    }

    /// Takes them all away (the session ended).
    pub(crate) fn clear(&self) {
        self.inner().list.clear();
    }

    /// The marks now, as SWP's `Marks`: none before the first was put.
    pub(crate) fn message(&self) -> Option<control::Marks> {
        let inner = self.inner();
        let screen = inner.screen?;
        let list = &inner.list;
        Some(control::Marks {
            screen,
            ids: list.iter().map(|m| m.id).collect(),
            kinds: list.iter().map(|m| m.kind).collect(),
            rects: list.iter().flat_map(|m| m.rect).collect(),
            labels: list.iter().map(|m| m.label.clone()).collect(),
            texts: list.iter().map(|m| m.text.clone()).collect(),
        })
    }
}

/// The `mark_ended` event of the marks `gone`, `why`, when there are any.
fn ended(mut record: impl FnMut(Value), gone: impl Iterator<Item = Mark>, why: &str) {
    let ids: Vec<u64> = gone.map(|m| m.id).collect();
    if !ids.is_empty() {
        record(json!({"event": salsa_rec::marks::MARK_ENDED, "ids": ids, "why": why}));
    }
}

/// Records `event` in `agent`'s session's recording.
fn record(agent: &crate::agent::Agent, event: Value) {
    agent.record(crate::calls::Rec {
        kind: salsa_rec::kind::EVENT,
        payload: event.to_string().into_bytes(),
        reply_of: None,
    });
}

/// Puts `placed` on `agent`'s session for `by` (the caller's principal) in its call `call` (MCP's;
/// REST's has none), records what changed, tells its watchers, and takes the marks away again
/// when their time runs out: the answer's `handle`, `ids` and `count`.
pub(crate) async fn put(
    agent: &Arc<crate::agent::Agent>,
    placed: Placed,
    by: &str,
    call: Option<u64>,
) -> Value {
    let ttl = placed.ttl;
    let (ids, count) = agent
        .lease
        .marks
        .put(placed, by, call, |event| record(agent, event));
    agent.lease.marks_changed().await;
    if !ids.is_empty() {
        let me = Arc::downgrade(agent);
        tokio::spawn(async move {
            tokio::time::sleep(ttl).await;
            if let Some(agent) = me.upgrade()
                && agent.lease.marks.expire(|event| record(&agent, event))
            {
                agent.lease.marks_changed().await;
            }
        });
    }
    json!({"handle": agent.handle, "ids": ids, "count": count})
}

/// Puts `placed` on a person's own desktop session, `hub`, for `by` (an Ask's guide run):
/// as [`put`] does on an agent's, recorded in the session's recording
/// and told to its watchers, its marks taken away again when their time runs out.
pub(crate) async fn put_on_hub(hub: &crate::hub::Hub, placed: Placed, by: &str) -> Value {
    let ttl = placed.ttl;
    let mut events = Vec::new();
    let (ids, count) = hub.marks.put(placed, by, None, |event| events.push(event));
    hub_changed(hub, events).await;
    if !ids.is_empty() {
        let hub = hub.clone();
        tokio::spawn(async move {
            tokio::time::sleep(ttl).await;
            let mut events = Vec::new();
            if hub.marks.expire(|event| events.push(event)) {
                hub_changed(&hub, events).await;
            }
        });
    }
    json!({"ids": ids, "count": count})
}

/// Takes away every mark on a person's own desktop session, `hub` (its Ask ended), records their
/// end and tells its watchers.
pub(crate) async fn clear_on_hub(hub: &crate::hub::Hub) {
    let ids = hub.marks.message().map(|m| m.ids).unwrap_or_default();
    let mut events = Vec::new();
    if hub.marks.remove(&ids, |event| events.push(event)) {
        hub_changed(hub, events).await;
    }
}

/// What changed on a person's session's marks: its `events` in its recording, then its watchers
/// told.
async fn hub_changed(hub: &crate::hub::Hub, events: Vec<Value>) {
    for event in events {
        hub.send(crate::hub::Cmd::Record {
            kind: salsa_rec::kind::EVENT,
            payload: event.to_string().into_bytes(),
        })
        .await;
    }
    hub.send(crate::hub::Cmd::MarksChanged).await;
}

/// Takes away the marks `ids` of `agent`'s session that are still there, records their end and
/// tells its watchers: Salsa's own, once what they marked is over.
pub(crate) async fn remove(agent: &crate::agent::Agent, ids: &[u64]) {
    if agent.lease.marks.remove(ids, |event| record(agent, event)) {
        agent.lease.marks_changed().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: Value) -> Result<AnnotateArgs, ApiError> {
        annotate_request(&serde_json::to_vec(&v).unwrap())
    }

    fn message(r: Result<AnnotateArgs, ApiError>) -> String {
        r.expect_err("refused").message
    }

    #[test]
    fn annotate_arguments_are_checked() {
        let a = args(json!({"marks": [
            {"type": "circle", "rect": {"x": 10, "y": 20, "width": 30, "height": 40}, "label": "Sign in"},
            {"type": "note", "at": {"x": 50, "y": 60}, "text": "Click <b>here</b>\nthen wait"},
            {"type": "point", "at": {"x": 1, "y": 2}},
        ]}))
        .unwrap();
        assert_eq!(
            (a.space, a.clear, a.ttl_ms),
            (Space::Image, false, DEFAULT_TTL_MS)
        );
        assert_eq!(a.marks[0].kind, MarkKind::Circle);
        assert_eq!(a.marks[0].label, "Sign in");
        assert_eq!(a.marks[1].text, "Click <b>here</b>\nthen wait");
        assert_eq!((a.marks[2].rect.width, a.marks[2].rect.height), (0, 0));
        // clear alone clears.
        assert!(args(json!({"clear": true})).unwrap().marks.is_empty());
        let note =
            |text: &str| json!({"marks": [{"type": "note", "at": {"x": 0, "y": 0}, "text": text}]});
        for (body, says) in [
            (json!({}), "give marks, clear: true, or both"),
            (json!({"marks": []}), "give marks, clear: true, or both"),
            (
                json!({"clear": true, "ttl_ms": 0}),
                "ttl_ms is 0; it must be from 1 to 600000",
            ),
            (
                json!({"clear": true, "ttl_ms": 600_001}),
                "ttl_ms is 600001",
            ),
            (
                json!({"marks": [{"type": "box", "at": {"x": 0, "y": 0}}]}),
                "marks[0].type is a box: it takes rect, not at",
            ),
            (
                json!({"marks": [{"type": "point", "rect": {"x": 0, "y": 0, "width": 1, "height": 1}}]}),
                "marks[0].type is a point: it takes at, not rect",
            ),
            (
                json!({"marks": [{"type": "note", "at": {"x": 0, "y": 0}}]}),
                "marks[0].text is required",
            ),
            (
                json!({"marks": [{"type": "point", "at": {"x": 0, "y": 0}, "text": "hi"}]}),
                "only a note has text",
            ),
            (
                json!({"marks": [{"type": "box", "rect": {"x": 0, "y": 0, "width": 0, "height": 1}}]}),
                "marks[0].rect.width is 0",
            ),
            (
                json!({"marks": [{"type": "arrow", "at": {"x": 0, "y": 0}}]}),
                "the request body",
            ),
            (
                note(""),
                "marks[0].text has 0 characters; it must have 1 to 280",
            ),
            (note(&"x".repeat(281)), "marks[0].text has 281 characters"),
            (
                note("a\u{7}b"),
                "marks[0].text may hold no control character but a line break",
            ),
            (
                json!({"marks": [{"type": "point", "at": {"x": 0, "y": 0}, "label": "a\nb"}]}),
                "marks[0].label may hold no control character",
            ),
            (
                json!({"marks": [{"type": "point", "at": {"x": 0, "y": 0}, "label": "x".repeat(65)}]}),
                "marks[0].label has 65 characters",
            ),
            (
                json!({"marks": [{"type": "point", "at": {"x": 0, "y": 0}, "label": ""}]}),
                "marks[0].label has 0 characters",
            ),
            (
                json!({"marks": [{"type": "point", "at": {"x": 8192, "y": 0}}]}),
                "marks[0].at.x is 8192",
            ),
            (
                json!({"marks": [{"type": "box", "rect": {"x": 0, "y": 8192, "width": 1, "height": 1}}]}),
                "marks[0].rect.y is 8192",
            ),
        ] {
            let got = message(args(body.clone()));
            assert!(got.contains(says), "{body}: {got}");
        }
        let seventeen: Vec<Value> = (0..17)
            .map(|_| json!({"type": "point", "at": {"x": 0, "y": 0}}))
            .collect();
        assert!(message(args(json!({"marks": seventeen}))).contains("marks' length is 17"));
    }

    #[test]
    fn marks_map_to_the_screen_and_the_oldest_give_way() {
        // A 2000 × 1000 screen whose image is 1000 × 500.
        let (image, screen) = ((1000, 500), (2000, 1000));
        let a = args(json!({"marks": [
            {"type": "box", "rect": {"x": 10, "y": 20, "width": 30, "height": 40}},
            {"type": "note", "at": {"x": 50, "y": 60}, "text": "here"},
        ]}))
        .unwrap();
        let placed = place(&a, image, screen).unwrap();
        // Each image pixel's centre on the screen, as act's.
        assert_eq!(placed.summary(), "box 21,41 59x79; note 101,121 \"here\"");
        // Outside the space, as an act's.
        let far = args(json!({"marks": [{"type": "point", "at": {"x": 1000, "y": 0}}]})).unwrap();
        assert_eq!(
            place(&far, image, screen).unwrap_err().code,
            crate::api::Code::OutOfBounds
        );
        let marks = Marks::default();
        assert!(marks.message().is_none());
        // What each change records, in order.
        let events = std::cell::RefCell::new(Vec::<Value>::new());
        let put = |placed: &Placed| {
            marks.put(placed.clone(), "dev", Some(4), |e| {
                events.borrow_mut().push(e)
            })
        };
        let took = || std::mem::take(&mut *events.borrow_mut());
        assert_eq!(put(&placed), (vec![1, 2], 2));
        assert_eq!(
            took(),
            [
                json!({"event": "mark", "call": 4, "by": "dev", "id": 1, "type": "box",
                    "rect": {"x": 21, "y": 41, "width": 59, "height": 79}, "label": "", "text": "",
                    "screen": {"width": 2000, "height": 1000}}),
                json!({"event": "mark", "call": 4, "by": "dev", "id": 2, "type": "note",
                    "rect": {"x": 101, "y": 121, "width": 0, "height": 0}, "label": "",
                    "text": "here", "screen": {"width": 2000, "height": 1000}}),
            ]
        );
        let m = marks.message().unwrap();
        assert!(m.valid());
        assert_eq!(m.screen, screen);
        assert_eq!(m.rects, [21, 41, 59, 79, 101, 121, 0, 0]);
        assert_eq!(m.texts, ["", "here"]);
        // Past 16, the oldest give way; a clear clears first; another screen's marks go.
        for _ in 0..8 {
            put(&placed);
        }
        assert_eq!(marks.message().unwrap().ids, (3..=18).collect::<Vec<_>>());
        let ended =
            |ids: Vec<u64>, why: &str| json!({"event": "mark_ended", "ids": ids, "why": why});
        let last = took();
        assert_eq!(last[last.len() - 1], ended(vec![1, 2], "replaced"));
        assert_eq!(last[last.len() - 2]["id"], 18);
        let clear = args(json!({"clear": true})).unwrap();
        assert_eq!(put(&place(&clear, image, screen).unwrap()), (vec![], 0));
        assert_eq!(took(), [ended((3..=18).collect(), "cleared")]);
        // A clear of none records nothing.
        put(&place(&clear, image, screen).unwrap());
        assert_eq!(took(), [] as [Value; 0]);
        put(&placed);
        assert_eq!(
            put(&place(&a, (500, 500), (1000, 1000)).unwrap()),
            (vec![21, 22], 2)
        );
        let last = took();
        assert_eq!(last[2], ended(vec![19, 20], "replaced"));
        assert_eq!(last[3]["screen"], json!({"width": 1000, "height": 1000}));
        // Their time runs out.
        let short =
            args(json!({"ttl_ms": 1, "marks": [{"type": "point", "at": {"x": 1, "y": 1}}]}))
                .unwrap();
        marks.put(place(&short, image, screen).unwrap(), "dev", None, |_| {});
        std::thread::sleep(Duration::from_millis(5));
        assert!(marks.expire(|e| events.borrow_mut().push(e)));
        assert_eq!(took(), [ended(vec![23], "expired")]);
        assert!(marks.message().unwrap().ids.is_empty());
        assert!(!marks.expire(|e| events.borrow_mut().push(e)));
        assert!(took().is_empty());
        // The recording's readers keep as many as the edge shows.
        assert_eq!(salsa_rec::marks::MAX_MARKS, MAX_MARKS);
    }
}
