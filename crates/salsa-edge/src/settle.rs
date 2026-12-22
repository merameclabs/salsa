//! An agent desktop's screen record and settling.
//!
//! - **The record** ([`Screen`]): every `Done` of `salsa frame` reaches it from the hub, in order,
//!   none dropped, with the edge's time of arrival ([`Screen::done`]). It holds the picture's size,
//!   the newest `Done`'s refining count, the acts' windows, the tiles' activity, the pending
//!   events, and the watchers that settles and drains wait on.
//! - **Act windows:** an act's window runs from its first input to the end of its settle, or to
//!   1,000 ms after its last input when it takes no screen. A change inside any window is the
//!   agent's own: it makes no activity and no `unsolicited_change`. A window always ends: its
//!   guard ([`Window`]) closes it when dropped.
//! - **Activity:** a tile is active while at least 3 `Done`s in the last 3,000 ms changed it
//!   outside every act window; its `hz` is those changes divided by 3.
//! - **Events:** `unsolicited_change`, the bounding rectangle of tiles changed outside every window
//!   that weren't active then; `display_changed`, a picture whose size differs from the screen of
//!   the session's newest observation. Each observation takes them; the first takes none.
//! - **Settling** ([`settle`]): a [`Watcher`] registered at `t_first` sees each later `Done` that
//!   changed a tile outside its excluded set; the settle answers once its condition holds, the
//!   picture isn't blank (one colour, as Windows' screens while it logs on or reconnects) and no
//!   Windows logon is pending, or at its deadline with `settled: false`.
//! - **The drain** ([`drain`]): before a stale check, until no change outside the excluded set has
//!   come for 100 ms, at most 300 ms.
//!
//! Every wait here is bounded by a deadline. Times are tokio's, so tests can pause them.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

pub(crate) use salsa_ipc::frame::REFINE_FOR;
use salsa_ipc::frame::{TILE, changed_tiles, grid, tiles_of};
use salsa_ipc::picture::Rect;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::time::{Instant, sleep_until};

/// The span over which a tile's changes make it active.
pub(crate) const ACTIVE_SPAN: Duration = Duration::from_millis(3000);
/// The changes in [`ACTIVE_SPAN`] that make a tile active.
pub(crate) const ACTIVE_CHANGES: u16 = 3;
/// An act that takes no screen keeps its window this long after its last input.
pub(crate) const AFTER_INPUT: Duration = Duration::from_millis(1000);
/// The drain's quiet: no change for this long…
pub(crate) const DRAIN_QUIET: Duration = Duration::from_millis(100);
/// …or this long after the turn.
pub(crate) const DRAIN_MAX: Duration = Duration::from_millis(300);
/// A Windows logon holds settles at most this long after the session learned it was pending: a
/// server that names Windows but never sends the notification stops holding them then.
pub(crate) const LOGON_MAX: Duration = Duration::from_secs(60);
/// The recent `Done`s the drain looks back over.
pub(crate) const RECENT: Duration = Duration::from_millis(1000);
const RECENT_MAX: usize = 1024;

/// A `Done`, as the hub hands it to the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Done {
    /// The picture's size after it; 0 × 0 before there is one.
    pub(crate) size: (u16, u16),
    /// `FromFrame::Done`'s bit set, on that size's grid.
    pub(crate) changed: Vec<u8>,
    pub(crate) refining: u32,
    /// The picture is one colour (`FromFrame::Done`'s `blank`).
    pub(crate) blank: bool,
}

/// A set of tiles on the grid of a picture of `size`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TileSet {
    size: (u16, u16),
    cols: usize,
    tiles: Vec<bool>,
}

impl TileSet {
    /// No tile, on `size`'s grid.
    pub(crate) fn empty(size: (u16, u16)) -> Self {
        let (cols, rows) = grid(size.0, size.1);
        Self {
            size,
            cols,
            tiles: vec![false; cols * rows],
        }
    }

    /// The tiles each rectangle (screen pixels) overlaps.
    pub(crate) fn of_rects(size: (u16, u16), rects: &[Rect]) -> Self {
        let mut set = Self::empty(size);
        for r in rects {
            set.add_rect(*r);
        }
        set
    }

    pub(crate) fn add_rect(&mut self, r: Rect) {
        for i in tiles_of(r, self.size.0, self.size.1) {
            self.tiles[i] = true;
        }
    }

    /// The tile under a screen point, if it is on the grid.
    pub(crate) fn tile_at(&self, (x, y): (u16, u16)) -> Option<usize> {
        let side = usize::from(TILE);
        let (x, y) = (usize::from(x), usize::from(y));
        (x < usize::from(self.size.0) && y < usize::from(self.size.1))
            .then(|| (y / side) * self.cols + x / side)
    }

    pub(crate) fn contains(&self, i: usize) -> bool {
        self.tiles.get(i).copied().unwrap_or(false)
    }

    pub(crate) fn union(&mut self, other: &Self) {
        if other.size == self.size {
            for (a, b) in self.tiles.iter_mut().zip(&other.tiles) {
                *a |= *b;
            }
        }
    }
}

/// One rectangle of `active_regions`, in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ActiveRegion {
    pub(crate) rect: Rect,
    pub(crate) hz: f64,
}

impl ActiveRegion {
    pub(crate) fn json(&self) -> Value {
        json!({
            "x": self.rect.x,
            "y": self.rect.y,
            "width": self.rect.width,
            "height": self.rect.height,
            "hz": self.hz,
        })
    }
}

/// An observation's event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Event {
    /// The new screen's size.
    DisplayChanged((u16, u16)),
    /// The tiles changed without the agent, as one rectangle in screen pixels.
    UnsolicitedChange(Rect),
}

impl Event {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::DisplayChanged(_) => "display_changed",
            Self::UnsolicitedChange(_) => "unsolicited_change",
        }
    }
}

/// What a settle waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Until {
    ChangeThenQuiet,
    Quiet,
    Change,
}

impl Until {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::ChangeThenQuiet => "change_then_quiet",
            Self::Quiet => "quiet",
            Self::Change => "change",
        }
    }
}

/// A settle's terms, its times decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Terms {
    pub(crate) until: Until,
    pub(crate) min: Duration,
    pub(crate) quiet: Duration,
    /// After `t_last`, the screen is taken anyway.
    pub(crate) timeout: Duration,
}

/// An observation's `settle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Settled {
    pub(crate) until: Until,
    pub(crate) settled: bool,
    pub(crate) changed: bool,
    pub(crate) waited_ms: u64,
}

impl Settled {
    pub(crate) fn json(&self) -> Value {
        json!({
            "until": self.until.name(),
            "settled": self.settled,
            "changed": self.changed,
            "waited_ms": self.waited_ms,
        })
    }
}

/// Whether a `Done` of a picture of `size` that changed the tiles `changed` changed a tile outside
/// `excluded`. On another size's grid, the excluded set says nothing: every changed tile counts.
fn changes(excluded: &TileSet, size: (u16, u16), changed: &[usize]) -> bool {
    changed
        .iter()
        .any(|&i| size != excluded.size || !excluded.contains(i))
}

/// What a watcher has seen since it began.
#[derive(Debug)]
struct WatchState {
    since: Instant,
    excluded: TileSet,
    /// When the last change came, if one did.
    last_change: Option<Instant>,
}

impl WatchState {
    fn on_done(&mut self, at: Instant, size: (u16, u16), changed: &[usize]) {
        if at < self.since {
            return;
        }
        if changes(&self.excluded, size, changed) {
            self.last_change = Some(at);
        }
    }
}

/// A settle's or a drain's view of the record from its `since`: each later `Done` that changed a
/// tile outside its excluded set is a change. It stops seeing them when dropped.
#[derive(Debug)]
pub(crate) struct Watcher(Arc<Mutex<WatchState>>);

impl Watcher {
    fn state(&self) -> MutexGuard<'_, WatchState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// When the last change came, if one did.
    pub(crate) fn last_change(&self) -> Option<Instant> {
        self.state().last_change
    }
}

/// An act's window in the record: it ends at [`Window::close`], or when dropped, at most
/// [`AFTER_INPUT`] after then.
#[derive(Debug)]
pub(crate) struct Window {
    screen: Arc<Screen>,
    id: u64,
    closed: bool,
}

impl Window {
    /// The window ends at `end`.
    pub(crate) fn close(mut self, end: Instant) {
        self.screen.record().close(self.id, end);
        self.closed = true;
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        if !self.closed {
            self.screen
                .record()
                .close(self.id, Instant::now() + AFTER_INPUT);
        }
    }
}

/// The screen record of an agent's desktop session.
#[derive(Debug, Default)]
pub(crate) struct Screen {
    record: Mutex<Record>,
    /// The agent's calls' hold on full rate: an rdp desktop's ack floor lifts while
    /// one is held.
    pub(crate) full_rate: crate::hub_floor::FullRate,
}

/// A `Done`'s changed tiles, ascending: shared by the record's queues.
type Changed = Arc<[usize]>;

#[derive(Debug, Default)]
struct Record {
    /// The newest `Done`'s picture size, and its grid's columns.
    size: (u16, u16),
    cols: usize,
    /// The newest `Done`'s arrival and its refining count.
    newest: Option<(Instant, u32)>,
    /// Whether the newest `Done`'s picture is blank.
    blank: bool,
    /// A Windows server's logon (`FromAdapter::Logon`): `None` for a server that doesn't notify
    /// it; else since when it was pending, and whether it completed.
    logon: Option<(Instant, bool)>,
    /// Changes outside every window in the last [`ACTIVE_SPAN`], oldest first, and each tile's
    /// count of them.
    outside: VecDeque<(Instant, Changed)>,
    counts: Vec<u16>,
    /// The acts' windows: id, start and end (none while the act runs).
    windows: Vec<(u64, Instant, Option<Instant>)>,
    next_window: u64,
    watchers: Vec<Weak<Mutex<WatchState>>>,
    /// Pending events: the unsolicited change's bounding box (whole tiles), and a display change.
    unsolicited: Option<Rect>,
    display: bool,
    /// The screen of the session's newest observation; `None` before its first.
    observed: Option<(u16, u16)>,
    /// The `Done`s of the last [`RECENT`]: arrival, size and changed tiles.
    recent: VecDeque<(Instant, (u16, u16), Changed)>,
}

impl Record {
    fn prune(&mut self, now: Instant) {
        while let Some((at, tiles)) = self.outside.front() {
            if now.saturating_duration_since(*at) < ACTIVE_SPAN {
                break;
            }
            for &i in tiles.iter() {
                if let Some(c) = self.counts.get_mut(i) {
                    *c = c.saturating_sub(1);
                }
            }
            self.outside.pop_front();
        }
        self.windows
            .retain(|(_, _, end)| end.is_none_or(|e| e + ACTIVE_SPAN > now));
    }

    fn in_window(&self, at: Instant) -> bool {
        self.windows
            .iter()
            .any(|&(_, start, end)| start <= at && end.is_none_or(|e| at <= e))
    }

    fn close(&mut self, id: u64, end: Instant) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.0 == id) {
            w.2 = Some(end);
        }
    }

    fn active(&self) -> TileSet {
        let mut set = TileSet::empty(self.size);
        for (i, &c) in self.counts.iter().enumerate() {
            if c >= ACTIVE_CHANGES {
                set.tiles[i] = true;
            }
        }
        set
    }
}

impl Screen {
    fn record(&self) -> MutexGuard<'_, Record> {
        self.record.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A `Done` arrived at `at`.
    pub(crate) fn done(&self, d: &Done, at: Instant) {
        let mut guard = self.record();
        let r = &mut *guard;
        r.prune(at);
        let new_grid = d.size != r.size;
        if new_grid {
            // A new grid: the old one's activity says nothing of it. Its picture (the first, or a
            // resize's) changes every tile once: that is `display_changed`, not activity nor an
            // unsolicited change.
            let (cols, rows) = grid(d.size.0, d.size.1);
            r.size = d.size;
            r.cols = cols;
            r.outside.clear();
            r.counts = vec![0; cols * rows];
        }
        if r.observed.is_some_and(|o| o != d.size) {
            r.display = true;
        }
        r.newest = Some((at, d.refining));
        r.blank = d.blank;
        let n = r.counts.len();
        let changed: Changed = changed_tiles(&d.changed).take_while(|&i| i < n).collect();
        if !new_grid && !changed.is_empty() && !r.in_window(at) {
            // Tiles that weren't active then are an unsolicited change.
            let cols = r.cols.max(1);
            for &i in changed.iter().filter(|&&i| r.counts[i] < ACTIVE_CHANGES) {
                let tile = Rect {
                    x: (i % cols) as u16 * TILE,
                    y: (i / cols) as u16 * TILE,
                    width: TILE,
                    height: TILE,
                };
                r.unsolicited = Some(r.unsolicited.map_or(tile, |u| u.union(tile)));
            }
            for &i in changed.iter() {
                r.counts[i] = r.counts[i].saturating_add(1);
            }
            r.outside.push_back((at, changed.clone()));
        }
        r.watchers.retain(|w| match w.upgrade() {
            Some(w) => {
                w.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .on_done(at, d.size, &changed);
                true
            }
            None => false,
        });
        while r
            .recent
            .front()
            .is_some_and(|(t, _, _)| at.saturating_duration_since(*t) > RECENT)
            || r.recent.len() >= RECENT_MAX
        {
            r.recent.pop_front();
        }
        r.recent.push_back((at, d.size, changed));
    }

    /// The newest `Done`'s picture size: (0, 0) before there is one.
    pub(crate) fn size(&self) -> (u16, u16) {
        self.record().size
    }

    /// Whether Progressive tiles are refining at `now`: the newest `Done`'s count is above 0 and it
    /// is less than [`REFINE_FOR`] old. When so, until when.
    pub(crate) fn refining(&self, now: Instant) -> Option<Instant> {
        self.record()
            .newest
            .filter(|&(at, n)| n > 0 && now.saturating_duration_since(at) < REFINE_FOR)
            .map(|(at, _)| at + REFINE_FOR)
    }

    /// Whether the newest picture is blank (one colour): Windows shows such a screen, still, for
    /// seconds while it logs on or reconnects, so no settle answers settled on it.
    pub(crate) fn blank(&self) -> bool {
        self.record().blank
    }

    /// The adapter said where the server's Windows logon is (`FromAdapter::Logon`), at `at`.
    pub(crate) fn logon(&self, complete: bool, at: Instant) {
        let mut r = self.record();
        r.logon = match (r.logon, complete) {
            (Some((since, _)), true) => Some((since, true)),
            (None, true) => Some((at, true)),
            (_, false) => Some((at, false)),
        };
    }

    /// Whether the server is Windows, which notifies its logon: the open waits longer for it.
    pub(crate) fn windows(&self) -> bool {
        self.record().logon.is_some()
    }

    /// While a Windows logon is pending at `now` (at most [`LOGON_MAX`]), until when it may be.
    /// Windows draws its logon screens (the user's tile, Welcome, Applying user settings) before
    /// its notification, and holds them still for seconds: no settle is settled on them.
    pub(crate) fn logging_on(&self, now: Instant) -> Option<Instant> {
        self.record()
            .logon
            .filter(|&(since, complete)| !complete && now < since + LOGON_MAX)
            .map(|(since, _)| since + LOGON_MAX)
    }

    /// The tiles active at `now`.
    pub(crate) fn active(&self, now: Instant) -> TileSet {
        let mut r = self.record();
        r.prune(now);
        r.active()
    }

    /// `active_regions` at `now`: each maximal run of active tiles side by side in
    /// one tile row, clipped to the screen, top to bottom then left to right; `hz` is the run's
    /// highest tile's changes in the span divided by 3, to one decimal.
    pub(crate) fn active_regions(&self, now: Instant) -> Vec<ActiveRegion> {
        let mut r = self.record();
        r.prune(now);
        let (cols, side) = (r.cols, usize::from(TILE));
        let (w, h) = (usize::from(r.size.0), usize::from(r.size.1));
        let mut out = Vec::new();
        if cols == 0 {
            return out;
        }
        let span = ACTIVE_SPAN.as_secs_f64();
        for (ty, row) in r.counts.chunks(cols).enumerate() {
            let mut tx = 0;
            while tx < row.len() {
                if row[tx] < ACTIVE_CHANGES {
                    tx += 1;
                    continue;
                }
                let start = tx;
                let mut most = 0;
                while tx < row.len() && row[tx] >= ACTIVE_CHANGES {
                    most = most.max(row[tx]);
                    tx += 1;
                }
                let (x0, y0) = (start * side, ty * side);
                let (x1, y1) = ((tx * side).min(w), ((ty + 1) * side).min(h));
                out.push(ActiveRegion {
                    rect: Rect {
                        x: x0 as u16,
                        y: y0 as u16,
                        width: (x1 - x0) as u16,
                        height: (y1 - y0) as u16,
                    },
                    hz: (f64::from(most) / span * 10.0).round() / 10.0,
                });
            }
        }
        out
    }

    /// The tiles a settle or a drain leaves out: those `ignore` overlaps
    /// (screen pixels), and with `active`, the tiles active at `now`.
    pub(crate) fn excluded(&self, now: Instant, ignore: &[Rect], active: bool) -> TileSet {
        let mut set = TileSet::of_rects(self.size(), ignore);
        if active {
            set.union(&self.active(now));
        }
        set
    }

    /// An act's window, from `start` (its first input).
    pub(crate) fn window(self: &Arc<Self>, start: Instant) -> Window {
        let mut r = self.record();
        let id = r.next_window;
        r.next_window += 1;
        r.windows.push((id, start, None));
        Window {
            screen: self.clone(),
            id,
            closed: false,
        }
    }

    /// When the newest act's window that closed ends or ended: the record keeps one
    /// [`ACTIVE_SPAN`] after its end.
    pub(crate) fn acted(&self) -> Option<Instant> {
        self.record()
            .windows
            .iter()
            .filter_map(|&(_, _, end)| end)
            .max()
    }

    /// A watcher of the changes from `since` outside `excluded`.
    pub(crate) fn watch(&self, since: Instant, excluded: TileSet) -> Watcher {
        let state = Arc::new(Mutex::new(WatchState {
            since,
            excluded,
            last_change: None,
        }));
        self.record().watchers.push(Arc::downgrade(&state));
        Watcher(state)
    }

    /// The tiles changed by the `Done`s that arrived at or after `from` (at most [`RECENT`] ago),
    /// on the newest picture's grid.
    pub(crate) fn changed_since(&self, from: Instant) -> TileSet {
        let r = self.record();
        let mut set = TileSet::empty(r.size);
        for (_, _, changed) in r
            .recent
            .iter()
            .filter(|(at, size, _)| *at >= from && *size == r.size)
        {
            for &i in changed.iter() {
                if let Some(t) = set.tiles.get_mut(i) {
                    *t = true;
                }
            }
        }
        set
    }

    /// When the last change outside `excluded` came, of the `Done`s that arrived at or after
    /// `from` (at most [`RECENT`] ago).
    pub(crate) fn last_change_since(&self, from: Instant, excluded: &TileSet) -> Option<Instant> {
        self.record()
            .recent
            .iter()
            .filter(|(at, size, changed)| *at >= from && changes(excluded, *size, changed))
            .map(|(at, _, _)| *at)
            .next_back()
    }

    /// An observation of `screen` is returned: it takes the pending events (`display_changed`
    /// first) and clears them. The session's first observation takes none.
    pub(crate) fn take_events(&self, screen: (u16, u16)) -> Vec<Event> {
        let mut r = self.record();
        let first = r.observed.is_none();
        r.observed = Some(screen);
        let display = std::mem::take(&mut r.display);
        let unsolicited = r.unsolicited.take();
        if first {
            return Vec::new();
        }
        let mut events = Vec::new();
        if display {
            events.push(Event::DisplayChanged(r.size));
        }
        if let Some(u) = unsolicited {
            let x1 = u.right().min(u32::from(r.size.0));
            let y1 = u.bottom().min(u32::from(r.size.1));
            if u32::from(u.x) < x1 && u32::from(u.y) < y1 {
                events.push(Event::UnsolicitedChange(Rect {
                    width: (x1 - u32::from(u.x)) as u16,
                    height: (y1 - u32::from(u.y)) as u16,
                    ..u
                }));
            }
        }
        events
    }
}

/// An act's settle timeout: its `timeout_ms`, clamped to the call's wait cap less
/// the act's own waits and dwells. A cap under the act's waits plus its timeout clamps the settle;
/// it never refuses the act.
pub(crate) fn act_timeout(timeout: Duration, cap: Duration, waits: Duration) -> Duration {
    timeout.min(cap.saturating_sub(waits))
}

/// Waits for the screen to settle: `watcher` began at `t_first`; `t_last` is when the
/// act's last input went (the settle's start for an observe or the open). Wakes on each `Done`
/// (`composed`) and at each time the answer could change. Answers once settled, or at `t_last` +
/// `terms.timeout` with `settled: false`.
pub(crate) async fn settle(
    screen: &Screen,
    composed: &mut watch::Receiver<Option<(u64, Instant)>>,
    watcher: &Watcher,
    terms: Terms,
    t_last: Instant,
) -> Settled {
    let deadline = t_last + terms.timeout;
    let quiet_from = t_last + terms.min.max(terms.quiet);
    let mut wakes = true;
    loop {
        let now = Instant::now();
        let last = watcher.last_change();
        let changed = last.is_some();
        let refining = screen.refining(now);
        let quiet_since = last.is_none_or(|c| now.saturating_duration_since(c) >= terms.quiet);
        let quiet = now >= quiet_from && quiet_since && refining.is_none();
        // A blank picture, or a Windows logon still pending, is never settled: the next Done
        // (or the hub's wake at the logon's notification) wakes this loop.
        let logging_on = screen.logging_on(now);
        let settled = !screen.blank()
            && logging_on.is_none()
            && match terms.until {
                Until::Change => changed && now >= t_last + terms.min,
                Until::Quiet => quiet,
                Until::ChangeThenQuiet => changed && quiet,
            };
        if settled || now >= deadline {
            return Settled {
                until: terms.until,
                settled,
                changed,
                waited_ms: now.saturating_duration_since(t_last).as_millis() as u64,
            };
        }
        // The next time the answer could change without a Done.
        let mut next = deadline;
        for t in [
            Some(quiet_from),
            Some(t_last + terms.min),
            last.map(|c| c + terms.quiet),
            refining,
            logging_on,
        ]
        .into_iter()
        .flatten()
        {
            if t > now {
                next = next.min(t);
            }
        }
        wait(composed, &mut wakes, next).await;
    }
}

/// The drain before a stale check: from `turn`, until no change outside `excluded`
/// has come for [`DRAIN_QUIET`], at most [`DRAIN_MAX`] after `turn`. The changes of the
/// [`DRAIN_QUIET`] before `turn` count.
pub(crate) async fn drain(
    screen: &Screen,
    composed: &mut watch::Receiver<Option<(u64, Instant)>>,
    excluded: &TileSet,
    turn: Instant,
) {
    let from = turn.checked_sub(DRAIN_QUIET).unwrap_or(turn);
    let deadline = turn + DRAIN_MAX;
    let mut wakes = true;
    loop {
        let now = Instant::now();
        let last = screen.last_change_since(from, excluded);
        let quiet_at = last.map_or(now, |c| c + DRAIN_QUIET);
        if now >= quiet_at || now >= deadline {
            return;
        }
        wait(composed, &mut wakes, quiet_at.min(deadline)).await;
    }
}

/// Sleeps until `next`, or until the next `Done` while `wakes`. When the hub ends, `wakes` turns
/// false: only the clock moves after.
async fn wait(
    composed: &mut watch::Receiver<Option<(u64, Instant)>>,
    wakes: &mut bool,
    next: Instant,
) {
    if *wakes {
        tokio::select! {
            () = sleep_until(next) => {}
            c = composed.changed() => if c.is_err() {
                *wakes = false;
            },
        }
    } else {
        sleep_until(next).await;
    }
}

#[cfg(test)]
#[path = "settle_tests.rs"]
mod tests;
