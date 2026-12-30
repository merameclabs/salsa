//! Steps, lanes and execute-once, per agent session.
//!
//! - **Lanes:** a lane is (session, `run_id`). Its acting calls hold its gate, a FIFO lock, from
//!   the start of their action until they end, so they run one at a time in arrival order.
//! - **Steps:** `"E.F.S"`. E is the session's input lease's epoch: 0 while
//!   no person touched the session and the agent asked for none (its own request and
//!   that request's expiry each raise it too). F is 0 for shell and file
//!   sessions, and on a desktop the frame of the newest observation returned in the lane.
//!   S counts the actions the lane has run.
//! - **Bases**: on a desktop, the newest observation returned in the lane
//!   is its base, which arms it; the act that runs disarms it. The desk checks an act against it.
//! - **Execute-once:** an acting call's [`Key`] is its lane, tool, `step`, `call_id` and the hash
//!   of its other arguments, canonicalized. [`Memory::begin`] either replays a matching call (in
//!   progress, or remembered) or starts a [`Flight`]. A flight is remembered only once its
//!   action succeeded ([`Flight::keep`]), from the moment it ends; dropping it ends it, so a
//!   client that goes away ends its call at once.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{OwnedMutexGuard, watch};
use tokio::time::Instant;

use crate::desktop::{BLINK_STATES, Base, Blinks, Look, Now};
use crate::settle::TileSet;

/// How long a call without a `call_id` is remembered after it ends.
pub(crate) const WINDOW: Duration = Duration::from_secs(2);
/// How long a call with a `call_id` is remembered after it ends.
pub(crate) const CALL_ID_WINDOW: Duration = Duration::from_secs(600);
/// How many calls with a `call_id` a session remembers.
pub(crate) const CALL_IDS: usize = 64;

/// An acting call's identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Key {
    pub(crate) run_id: Option<String>,
    pub(crate) tool: &'static str,
    pub(crate) step: Option<String>,
    pub(crate) call_id: Option<String>,
    /// The sha256 of the other arguments, canonicalized ([`canonical`]).
    pub(crate) args: [u8; 32],
}

impl Key {
    /// The key of a call to `tool` with `arguments`: all of them, `handle` included, which the
    /// key ignores along with the ones it holds apart.
    pub(crate) fn new(tool: &'static str, arguments: &Map<String, Value>) -> Self {
        let text = |name: &str| {
            arguments
                .get(name)
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let mut canon = String::new();
        canonical_object(
            arguments,
            &["handle", "run_id", "step", "call_id"],
            &mut canon,
        );
        Self {
            run_id: text("run_id"),
            tool,
            step: text("step"),
            call_id: text("call_id"),
            args: Sha256::digest(canon.as_bytes()).into(),
        }
    }

    /// [`Key::args`] in hex: what an audit entry and an approval record.
    pub(crate) fn args_hex(&self) -> String {
        salsa_ipc::hex(&self.args)
    }
}

/// `value` as compact JSON with object keys sorted and null members left out (a null argument
/// is an absent one), so that equal arguments give equal text.
pub(crate) fn canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => canonical_object(map, &[], out),
        Value::Array(items) => {
            out.push('[');
            for (i, v) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(v, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// [`canonical`] for an object, leaving out the members named in `skip`.
fn canonical_object(map: &Map<String, Value>, skip: &[&str], out: &mut String) {
    let mut keys: Vec<&String> = map
        .iter()
        .filter(|(k, v)| !v.is_null() && !skip.contains(&k.as_str()))
        .map(|(k, _)| k)
        .collect();
    keys.sort();
    out.push('{');
    for (i, k) in keys.into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&Value::String(k.clone()).to_string());
        out.push(':');
        canonical(&map[k], out);
    }
    out.push('}');
}

/// A session's lanes and remembered calls.
#[derive(Debug, Default)]
pub(crate) struct Memory {
    inner: Arc<Mutex<Inner>>,
}

#[derive(Debug, Default)]
struct Inner {
    lanes: HashMap<Option<String>, Lane>,
    /// The session's lease epoch: a step's E. The lease sets it.
    epoch: Arc<std::sync::atomic::AtomicU64>,
    /// Calls in progress, and remembered ones.
    calls: Vec<Call>,
    next_id: u64,
}

#[derive(Debug, Default)]
struct Lane {
    gate: Arc<tokio::sync::Mutex<()>>,
    /// The actions the lane has run: S.
    seq: u64,
    /// The newest observation returned in the lane: its frame is F; its screen and tiles, and
    /// whether the next act is checked against them.
    base: Option<Base>,
    /// The look that last counted, and what its tiles were seen showing since while they blinked:
    /// F in what a confirmation binds ([`Memory::bound_step`]).
    still: Option<Still>,
    /// Its base is from before the session's latest resume: another
    /// connection's, which an act may not build on.
    resumed: bool,
    /// The whole screens returned in it, each once, the newest last: an act stops before it
    /// presses on a page that is none of them ([`crate::desktop::unseen`]).
    looks: Vec<Look>,
    /// Its next act is one its person asked for again: see [`Memory::asked_again`].
    asked_again: bool,
}

/// How many screens a lane keeps ([`Lane::looks`]), more than a model's conversation holds; and
/// how many cells of them in all, two bytes each: of a 4K screen, 16.
const LOOKS: usize = 32;
const LOOK_CELLS: usize = 1 << 21;

#[derive(Debug)]
struct Call {
    id: u64,
    key: Key,
    /// When it ended; `None` while it is in progress.
    ended: Option<Instant>,
    /// Its latest result: its action's, then its final one. Shared with its waiters.
    result: Option<Arc<Value>>,
    phase: watch::Sender<Phase>,
}

#[derive(Debug, Clone)]
enum Phase {
    Running,
    /// Its latest result, or `None` if it left nothing to remember.
    Ended(Option<Arc<Value>>),
}

/// What [`Memory::begin`] decided.
#[derive(Debug)]
pub(crate) enum Begin {
    /// A matching call's latest result.
    Replay(Value),
    /// No call matches: this one runs.
    Run(Flight),
}

/// The look that last counted in a lane: the newest
/// observation returned in it that changed more than what only blinks since the one that counted
/// before it. Each look is compared with it, not with the look before, so that a change seen while
/// it animated counts once it settles on something new.
#[derive(Debug)]
struct Still {
    look: Base,
    /// The tiles `look` changed from the look before it, not active then: an act's own change, a
    /// caret it placed, whose state there may be one it is about to blink in.
    fresh: HashSet<usize>,
    /// Each tile's states seen while it blinked, the newest [`BLINK_STATES`]: its hashes at the
    /// looks from `look` on that found it active, those a hold's watch saw it come back from
    /// ([`Memory::learn`]), and, once one of those was seen, its state at `look` if it is fresh.
    blinks: Blinks,
    /// Each tile's states a hold's screen showed in place of `look`'s, not active then, the newest
    /// [`BLINK_STATES`]: what a
    /// page drew after the look and before the hold (a spell checker's underline under what the
    /// act typed) is in the screen the person confirmed, so a look that shows it isn't newer.
    shown: Blinks,
}

impl Still {
    /// `look` counts; `before` is the look before it in the lane.
    fn new(look: Base, before: Option<&Base>) -> Self {
        let fresh = before
            .filter(|b| b.screen == look.screen && b.tiles.0.len() == look.tiles.0.len())
            .map(|b| {
                let (old, new) = (&b.tiles.0, &look.tiles.0);
                (0..new.len())
                    .filter(|&i| old[i] != new[i] && !look.active.contains(i))
                    .collect()
            })
            .unwrap_or_default();
        let mut still = Self {
            look,
            fresh,
            blinks: Blinks::new(),
            shown: Blinks::new(),
        };
        let look = still.look.clone();
        still.note(&look);
        still
    }

    /// Keeps the states a hold's screen `now` shows in place of the look's, in the tiles not
    /// active then.
    fn held(&mut self, now: Now<'_>) {
        let old = &self.look.tiles.0;
        if now.screen != self.look.screen || now.tiles.len() != old.len() {
            return;
        }
        let mut active = TileSet::empty(now.screen);
        active.union(now.active);
        for (i, &hash) in now.tiles.iter().enumerate() {
            if hash != old[i] && !active.contains(i) {
                push_state(self.shown.entry(i).or_default(), hash);
            }
        }
    }

    /// Keeps `hash` as a state tile `i` was seen blinking in, and the look's own state there if
    /// the look changed that tile.
    fn keep(&mut self, i: usize, hash: u64) {
        let counted = self
            .fresh
            .contains(&i)
            .then(|| self.look.tiles.0.get(i).copied())
            .flatten();
        let states = self.blinks.entry(i).or_default();
        for hash in counted.into_iter().chain([hash]) {
            push_state(states, hash);
        }
    }

    /// Keeps the states `look`'s active tiles show.
    fn note(&mut self, look: &Base) {
        for (i, &hash) in look.tiles.0.iter().enumerate() {
            if look.active.contains(i) {
                self.keep(i, hash);
            }
        }
    }

    /// Whether `newer`, with the screen `now`, shows what the look shows but for what only
    /// blinks: at one size, each tile it changed shows what a hold's screen showed there
    /// ([`Still::shown`]), or is active now, or else was seen blinking (active) as `newer` shows
    /// it, and is back as the look (or a hold's screen) showed it now, or was seen blinking so too
    /// and shows now a state it was seen blinking in. A caret's tile blinks between two states; a
    /// banner that flickered and settled on something new isn't back as it was, so it counts.
    fn holds(&self, newer: &Base, now: Now<'_>) -> bool {
        let (old, new) = (&self.look.tiles.0, &newer.tiles.0);
        if self.look.frame == newer.frame {
            return true;
        }
        let mut active = TileSet::empty(newer.screen);
        active.union(now.active);
        let blinked = |i: usize, hash: u64| self.blinks.get(&i).is_some_and(|s| s.contains(&hash));
        let was = |i: usize, hash: u64| {
            old[i] == hash || self.shown.get(&i).is_some_and(|s| s.contains(&hash))
        };
        self.look.screen == newer.screen
            && now.screen == newer.screen
            && old.len() == new.len()
            && now.tiles.len() == new.len()
            && (0..new.len()).all(|i| {
                was(i, new[i])
                    || active.contains(i)
                    || blinked(i, new[i])
                        && (was(i, now.tiles[i]) || blinked(i, old[i]) && blinked(i, now.tiles[i]))
            })
    }
}

/// Adds `hash` to a tile's `states`, keeping the newest [`BLINK_STATES`].
fn push_state(states: &mut Vec<u64>, hash: u64) {
    if !states.contains(&hash) {
        if states.len() == BLINK_STATES {
            states.remove(0);
        }
        states.push(hash);
    }
}

fn lock(inner: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    inner.lock().unwrap_or_else(|e| e.into_inner())
}

/// A lane's step, less its last `uncounted` acts. Given the screen `now`, its F is the look that
/// last counted ([`Lane::still`]) while the newest look and `now` differ from it only in what
/// blinks ([`Still::holds`]); else it is the newest look's.
fn step_of(
    epoch: &std::sync::atomic::AtomicU64,
    lane: &Lane,
    uncounted: u64,
    now: Option<Now<'_>>,
) -> String {
    let e = epoch.load(std::sync::atomic::Ordering::SeqCst);
    let frame = match (now, &lane.still, &lane.base) {
        (Some(now), Some(still), Some(base)) if still.holds(base, now) => still.look.frame,
        _ => lane.base.as_ref().map_or(0, |b| b.frame),
    };
    format!("{e}.{frame}.{}", lane.seq.saturating_sub(uncounted))
}

impl Inner {
    /// Forgets what no call may match any more.
    fn prune(&mut self, now: Instant) {
        self.calls.retain(|c| match c.ended {
            None => true,
            Some(ended) if c.key.call_id.is_some() => now - ended < CALL_ID_WINDOW,
            Some(ended) => now - ended < WINDOW,
        });
        let mut with_id: Vec<(Instant, u64)> = self
            .calls
            .iter()
            .filter(|c| c.key.call_id.is_some())
            .filter_map(|c| c.ended.map(|e| (e, c.id)))
            .collect();
        if with_id.len() > CALL_IDS {
            with_id.sort_unstable_by(|a, b| b.cmp(a));
            let old: Vec<u64> = with_id[CALL_IDS..].iter().map(|(_, id)| *id).collect();
            self.calls.retain(|c| !old.contains(&c.id));
        }
    }
}

impl Memory {
    /// The current step of the lane `run_id`; `0.0.0` for a lane that hasn't acted.
    pub(crate) fn step(&self, run_id: Option<&str>) -> String {
        self.step_less(run_id, 0, None)
    }

    /// The lane's step before the act in progress in it counted: what its `evidence` records.
    /// Only the act holding the lane asks.
    pub(crate) fn step_before_act(&self, run_id: Option<&str>) -> String {
        self.step_less(run_id, 1, None)
    }

    /// The lane's step as a confirmation binds it, against the screen `now`:
    /// its F is the newest look that changed more than what only blinks, so that a caret the agent
    /// saw blinking, again or stopped, doesn't make a newer screen, while a change it saw animating
    /// counts once it settled on something new, seen so or not.
    pub(crate) fn bound_step(&self, run_id: Option<&str>, now: Now<'_>) -> String {
        self.step_less(run_id, 0, Some(now))
    }

    /// [`Memory::bound_step`] before the act in progress in it counted: what a confirmed act's
    /// approval bound. Only the act holding the lane asks.
    pub(crate) fn bound_step_before_act(&self, run_id: Option<&str>, now: Now<'_>) -> String {
        self.step_less(run_id, 1, Some(now))
    }

    /// The lane's step, less its last `uncounted` acts; [`step_of`]'s `now`.
    fn step_less(&self, run_id: Option<&str>, uncounted: u64, now: Option<Now<'_>>) -> String {
        let inner = lock(&self.inner);
        let epoch = &inner.epoch;
        inner.lanes.get(&run_id.map(str::to_owned)).map_or_else(
            || step_of(epoch, &Lane::default(), uncounted, now),
            |l| step_of(epoch, l, uncounted, now),
        )
    }

    /// The cell holding the session's lease epoch, which the lease sets.
    pub(crate) fn epoch_cell(&self) -> Arc<std::sync::atomic::AtomicU64> {
        lock(&self.inner).epoch.clone()
    }

    /// Notes an observation returned in the lane `run_id`: its frame is the step's F, and it is
    /// the lane's base, armed.
    pub(crate) fn saw(&self, run_id: Option<&str>, base: Base) {
        let mut inner = lock(&self.inner);
        let lane = inner.lanes.entry(run_id.map(str::to_owned)).or_default();
        let as_seen = Now {
            screen: base.screen,
            tiles: &base.tiles.0,
            active: &base.active,
        };
        match &mut lane.still {
            Some(still) if still.holds(&base, as_seen) => still.note(&base),
            _ => lane.still = Some(Still::new(base.clone(), lane.base.as_ref())),
        }
        lane.base = Some(base);
        lane.resumed = false;
    }

    /// Notes the whole screen an observation in the lane showed.
    pub(crate) fn looked(&self, run_id: Option<&str>, look: Look) {
        let mut inner = lock(&self.inner);
        let lane = inner.lanes.entry(run_id.map(str::to_owned)).or_default();
        lane.looks.retain(|l| *l != look);
        lane.looks.push(look);
        while lane.looks.len() > LOOKS
            || lane.looks.iter().map(|l| l.cells.0.len()).sum::<usize>() > LOOK_CELLS
        {
            lane.looks.remove(0);
        }
    }

    /// The whole screens the lane was shown.
    pub(crate) fn looks(&self, run_id: Option<&str>) -> Vec<Look> {
        lock(&self.inner)
            .lanes
            .get(&run_id.map(str::to_owned))
            .map(|l| l.looks.clone())
            .unwrap_or_default()
    }

    /// A hold's screen `now` (`Desk::approval_screen`), whose watch saw tiles come back to their
    /// state at the hold (`blinks`): the lane's counted look keeps the states the screen shows in
    /// place of its own, in the tiles not active then, as what the person confirmed; and those
    /// `blinks` as states those tiles blink in, as it does what a look sees of an active tile.
    pub(crate) fn learn(&self, run_id: Option<&str>, now: Now<'_>, blinks: &Blinks) {
        let mut inner = lock(&self.inner);
        if let Some(still) = inner
            .lanes
            .get_mut(&run_id.map(str::to_owned))
            .and_then(|l| l.still.as_mut())
            .filter(|s| s.look.screen == now.screen)
        {
            still.held(now);
            for (&i, states) in blinks {
                for &hash in states {
                    still.keep(i, hash);
                }
            }
        }
    }

    /// The states the lane's looks since the one that counted, and the holds' watches, saw each
    /// tile of a picture of `screen` blinking in.
    pub(crate) fn blinks(&self, run_id: Option<&str>, screen: (u16, u16)) -> Blinks {
        lock(&self.inner)
            .lanes
            .get(&run_id.map(str::to_owned))
            .and_then(|l| l.still.as_ref())
            .filter(|s| s.look.screen == screen)
            .map(|s| s.blinks.clone())
            .unwrap_or_default()
    }

    /// The session resumed: every lane's base is from before it.
    pub(crate) fn resumed(&self) {
        for lane in lock(&self.inner).lanes.values_mut() {
            lane.resumed = lane.base.is_some();
        }
    }

    /// Whether the lane's newest observation is from before the session's latest resume.
    pub(crate) fn observed_before_resume(&self, run_id: Option<&str>) -> bool {
        lock(&self.inner)
            .lanes
            .get(&run_id.map(str::to_owned))
            .is_some_and(|l| l.resumed)
    }

    /// The lane's base, if an observation was returned in it.
    pub(crate) fn base(&self, run_id: Option<&str>) -> Option<Base> {
        lock(&self.inner)
            .lanes
            .get(&run_id.map(str::to_owned))
            .and_then(|l| l.base.clone())
    }

    /// The lane's next act is one that nobody confirmed in time and that its person asked for
    /// again: it is checked against the lane's base before it is held, since the screen may have
    /// changed in the hours between.
    pub(crate) fn asked_again(&self, run_id: Option<&str>) {
        lock(&self.inner)
            .lanes
            .entry(run_id.map(str::to_owned))
            .or_default()
            .asked_again = true;
    }

    /// Whether the act now is one asked for again: once.
    pub(crate) fn take_asked_again(&self, run_id: Option<&str>) -> bool {
        lock(&self.inner)
            .lanes
            .get_mut(&run_id.map(str::to_owned))
            .is_some_and(|l| std::mem::take(&mut l.asked_again))
    }

    /// An act ran in the lane: the acts after it aren't checked against its tiles.
    pub(crate) fn disarm(&self, run_id: Option<&str>) {
        if let Some(base) = lock(&self.inner)
            .lanes
            .get_mut(&run_id.map(str::to_owned))
            .and_then(|l| l.base.as_mut())
        {
            base.armed = false;
        }
    }

    /// Replays the call matching `key`, waiting for it if it is in progress, or starts a new
    /// flight. A replay of a call that ends leaving nothing runs as a fresh call instead.
    pub(crate) async fn begin(&self, key: Key) -> Begin {
        loop {
            let mut phase = {
                let mut inner = lock(&self.inner);
                inner.prune(Instant::now());
                match inner.calls.iter().find(|c| c.key == key) {
                    Some(call) if call.ended.is_some() => {
                        return Begin::Replay(
                            call.result.as_deref().cloned().unwrap_or(Value::Null),
                        );
                    }
                    Some(call) => call.phase.subscribe(),
                    None => {
                        let id = inner.next_id;
                        inner.next_id += 1;
                        let run_id = key.run_id.clone();
                        inner.calls.push(Call {
                            id,
                            key,
                            ended: None,
                            result: None,
                            phase: watch::channel(Phase::Running).0,
                        });
                        return Begin::Run(Flight {
                            inner: self.inner.clone(),
                            id,
                            run_id,
                            lane: None,
                        });
                    }
                }
            };
            let ended = phase
                .wait_for(|p| matches!(p, Phase::Ended(_)))
                .await
                .map(|p| p.clone());
            if let Ok(Phase::Ended(Some(result))) = ended {
                return Begin::Replay(Value::clone(&result));
            }
        }
    }
}

#[cfg(test)]
impl Memory {
    /// The results the memory keeps (never an image).
    pub(crate) fn remembered(&self) -> Vec<Value> {
        lock(&self.inner)
            .calls
            .iter()
            .filter_map(|c| c.result.as_deref().cloned())
            .collect()
    }
}

/// An acting call in progress. Dropping it ends the call: it is remembered with its latest
/// result if its action succeeded, and forgotten otherwise; and its lane is free.
#[derive(Debug)]
pub(crate) struct Flight {
    inner: Arc<Mutex<Inner>>,
    id: u64,
    run_id: Option<String>,
    lane: Option<OwnedMutexGuard<()>>,
}

impl Flight {
    /// Waits for the lane, in arrival order, then holds it and counts the action it begins:
    /// the lane's step after it.
    pub(crate) async fn act(&mut self) -> String {
        let gate = lock(&self.inner)
            .lanes
            .entry(self.run_id.clone())
            .or_default()
            .gate
            .clone();
        self.lane = Some(gate.lock_owned().await);
        let mut inner = lock(&self.inner);
        let epoch = inner.epoch.clone();
        let lane = inner.lanes.entry(self.run_id.clone()).or_default();
        lane.seq += 1;
        step_of(&epoch, lane, 0, None)
    }

    /// The action it counted ran nothing (a stale act): it isn't counted.
    pub(crate) fn ran_nothing(&self) {
        if self.lane.is_some() {
            let mut inner = lock(&self.inner);
            let lane = inner.lanes.entry(self.run_id.clone()).or_default();
            lane.seq = lane.seq.saturating_sub(1);
        }
    }

    /// Remembers `result` as the call's latest result: its action succeeded.
    pub(crate) fn keep(&self, result: Value) {
        if let Some(call) = lock(&self.inner).calls.iter_mut().find(|c| c.id == self.id) {
            call.result = Some(Arc::new(result));
        }
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        let mut inner = lock(&self.inner);
        let Some(i) = inner.calls.iter().position(|c| c.id == self.id) else {
            return;
        };
        let call = &mut inner.calls[i];
        let result = call.result.clone();
        // Its waiters replay its result, or run as fresh calls.
        call.phase.send_replace(Phase::Ended(result.clone()));
        if result.is_some() {
            call.ended = Some(Instant::now());
        } else {
            inner.calls.remove(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn key(args: Value) -> Key {
        Key::new("shell_run", args.as_object().unwrap())
    }

    fn replayed(begin: &Begin) -> Option<&Value> {
        match begin {
            Begin::Replay(v) => Some(v),
            Begin::Run(_) => None,
        }
    }

    /// Runs one call to the end, remembering `result`.
    async fn ran(memory: &Memory, args: Value, result: Value) {
        let Begin::Run(mut flight) = memory.begin(key(args)).await else {
            panic!("a replay");
        };
        flight.act().await;
        flight.keep(result);
    }

    #[tokio::test(start_paused = true)]
    async fn mcp_execute_once_rules() {
        // The key: object key order ignored, null members absent; step, call_id, lane and tool
        // included; the handle ignored.
        let a = key(json!({"handle": "h1", "cmd": "x", "env": {"A": "1", "B": "2"}}));
        let b =
            key(json!({"env": {"B": "2", "A": "1"}, "cmd": "x", "handle": "h2", "workdir": null}));
        assert_eq!(a, b);
        for other in [
            json!({"cmd": "y", "env": {"A": "1", "B": "2"}}),
            json!({"cmd": "x", "env": {"A": "1", "B": "3"}}),
            json!({"cmd": "x", "env": {"A": "1", "B": "2"}, "step": "0.0.1"}),
            json!({"cmd": "x", "env": {"A": "1", "B": "2"}, "call_id": "c"}),
            json!({"cmd": "x", "env": {"A": "1", "B": "2"}, "run_id": "r"}),
        ] {
            assert_ne!(a, key(other.clone()), "{other}");
        }
        let fs = Key::new(
            "fs_write",
            json!({"cmd": "x", "env": {"A": "1", "B": "2"}})
                .as_object()
                .unwrap(),
        );
        assert_ne!(a, fs, "the tool");

        let memory = Memory::default();
        // The 2 s window, counted from the end.
        let args = json!({"cmd": "two"});
        let Begin::Run(mut flight) = memory.begin(key(args.clone())).await else {
            panic!()
        };
        assert_eq!(flight.act().await, "0.0.1");
        flight.keep(json!("first"));
        tokio::time::sleep(Duration::from_secs(5)).await;
        drop(flight);
        tokio::time::sleep(Duration::from_millis(1900)).await;
        let again = memory.begin(key(args.clone())).await;
        assert_eq!(replayed(&again), Some(&json!("first")));
        tokio::time::sleep(Duration::from_millis(200)).await;
        let Begin::Run(_late) = memory.begin(key(args.clone())).await else {
            panic!("2.1 s after the end: a new run")
        };
        drop(_late);

        // An in-progress match waits for its end, and gets the final result.
        let args = json!({"cmd": "wait"});
        let Begin::Run(mut flight) = memory.begin(key(args.clone())).await else {
            panic!()
        };
        flight.act().await;
        flight.keep(json!("action"));
        let waiter = {
            let k = key(args.clone());
            let memory = &memory;
            async move { memory.begin(k).await }
        };
        let finish = async {
            tokio::time::sleep(Duration::from_secs(3)).await;
            flight.keep(json!("final"));
            drop(flight);
        };
        let (begin, ()) = tokio::join!(waiter, finish);
        assert_eq!(replayed(&begin), Some(&json!("final")));

        // A call_id: remembered after 9 minutes, not after 11, and not once 64 newer ones exist.
        let with_id = json!({"cmd": "id", "call_id": "c-0"});
        ran(&memory, with_id.clone(), json!("c0")).await;
        tokio::time::sleep(Duration::from_secs(9 * 60)).await;
        assert_eq!(
            replayed(&memory.begin(key(with_id.clone())).await),
            Some(&json!("c0"))
        );
        tokio::time::sleep(Duration::from_secs(2 * 60)).await;
        let Begin::Run(f) = memory.begin(key(with_id.clone())).await else {
            panic!("a call_id after 11 minutes: a new run")
        };
        drop(f);
        ran(&memory, with_id.clone(), json!("c0 again")).await;
        for i in 1..=63 {
            ran(
                &memory,
                json!({"cmd": "id", "call_id": format!("c-{i}")}),
                json!(i),
            )
            .await;
        }
        assert_eq!(
            replayed(&memory.begin(key(with_id.clone())).await),
            Some(&json!("c0 again")),
            "63 newer ones"
        );
        ran(&memory, json!({"cmd": "id", "call_id": "c-64"}), json!(64)).await;
        let Begin::Run(f) = memory.begin(key(with_id.clone())).await else {
            panic!("64 newer call_ids: forgotten")
        };
        drop(f);
        assert!(
            replayed(
                &memory
                    .begin(key(json!({"cmd": "id", "call_id": "c-64"})))
                    .await
            )
            .is_some()
        );

        // A failure, and a drop before the action, remember nothing; a waiter then runs.
        let args = json!({"cmd": "fails"});
        let Begin::Run(mut flight) = memory.begin(key(args.clone())).await else {
            panic!()
        };
        let before = memory.step(None);
        flight.act().await;
        let waiter = {
            let k = key(args.clone());
            let memory = &memory;
            async move { memory.begin(k).await }
        };
        let fail = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            drop(flight);
        };
        let (begin, ()) = tokio::join!(waiter, fail);
        assert!(replayed(&begin).is_none(), "a failed call's waiter runs");
        drop(begin);
        assert_ne!(memory.step(None), before);
        let Begin::Run(f) = memory.begin(key(args.clone())).await else {
            panic!("a failed call left nothing")
        };
        drop(f);
        let unstarted = memory.begin(key(json!({"cmd": "never"}))).await;
        drop(unstarted);
        assert!(matches!(
            memory.begin(key(json!({"cmd": "never"}))).await,
            Begin::Run(_)
        ));

        // S grows only when an action runs: replays and unstarted calls leave it.
        let default_lane = memory.step(None);
        let lane = json!({"cmd": "s", "run_id": "lane-s"});
        assert_eq!(memory.step(Some("lane-s")), "0.0.0");
        ran(&memory, lane.clone(), json!("s1")).await;
        assert_eq!(memory.step(Some("lane-s")), "0.0.1");
        assert!(replayed(&memory.begin(key(lane.clone())).await).is_some());
        drop(
            memory
                .begin(key(json!({"cmd": "t", "run_id": "lane-s"})))
                .await,
        );
        assert_eq!(memory.step(Some("lane-s")), "0.0.1");
        ran(
            &memory,
            json!({"cmd": "u", "run_id": "lane-s"}),
            json!("s2"),
        )
        .await;
        assert_eq!(memory.step(Some("lane-s")), "0.0.2");
        assert_eq!(memory.step(None), default_lane, "the default lane is apart");
    }

    #[tokio::test(start_paused = true)]
    async fn lanes_run_acting_calls_in_order() {
        let memory = Arc::new(Memory::default());
        let Begin::Run(mut first) = memory.begin(key(json!({"cmd": "1"}))).await else {
            panic!()
        };
        first.act().await;
        let order = Arc::new(Mutex::new(Vec::new()));
        let mut tasks = Vec::new();
        for i in 2..=4 {
            let (memory, order) = (memory.clone(), order.clone());
            tasks.push(tokio::spawn(async move {
                let Begin::Run(mut f) = memory.begin(key(json!({"cmd": i}))).await else {
                    panic!()
                };
                let step = f.act().await;
                order.lock().unwrap().push((i, step));
                tokio::time::sleep(Duration::from_millis(10)).await;
            }));
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        // Another lane isn't held up.
        let Begin::Run(mut other) = memory.begin(key(json!({"cmd": "o", "run_id": "o"}))).await
        else {
            panic!()
        };
        assert_eq!(other.act().await, "0.0.1");
        assert!(order.lock().unwrap().is_empty());
        drop(first);
        for t in tasks {
            t.await.unwrap();
        }
        assert_eq!(
            *order.lock().unwrap(),
            [
                (2, "0.0.2".into()),
                (3, "0.0.3".into()),
                (4, "0.0.4".into())
            ]
        );
    }
}
