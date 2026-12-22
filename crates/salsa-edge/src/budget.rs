//! The frame budget: the edge keeps it for its own node, from the config and
//! fixed costs per rung, until the node agent does (a registered shortcut).
//!
//! - **Desktops:** at most `[budget] desktops` desktop sessions with a `salsa frame` at once.
//! - **Encode units:** V encoding, in units of 640 × 360 at 30 frames a second. A wanted native
//!   rung counts its picture at 30, and is never refused or degraded. A wanted watch rung counts
//!   its level's cost: `full` 30 frames a second, `half_rate` 15, `off` 0. A desktop the GPU
//!   encode broker encodes still takes a place, but its rungs count 0
//!   units: its watch rung stays at `full`, and the broker's load is bounded by `[gpu] sessions`
//!   alone (a shortcut, until the node agent's measured capacity).
//!
//! The pure part: the costs, the plan, and how a level moves towards its target. Then the
//! [`Ledger`], which keeps the edge's places and rungs: an open takes a [`Place`] before it
//! spawns, its hub reports its wanted rungs through it, and each hub hears its watch rung's level.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use salsa_ipc::control::Encoder;
pub use salsa_ipc::encode::cost;
use salsa_ipc::encode::{Level, Rung};
use tokio::sync::watch;
use tokio::time::Instant;

/// A watch rung's level rises at most one step this often; it falls at once.
pub const RISE_EVERY: Duration = Duration::from_secs(2);

/// The edge plans again at least this often.
pub const PLAN_EVERY: Duration = Duration::from_secs(2);

/// The units a wanted native rung of `picture` costs: its picture at 30 frames a second.
pub fn native_units(picture: (u16, u16)) -> u32 {
    cost(picture.0, picture.1, Level::Full.fps())
}

/// A watch rung's level, best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum WatchLevel {
    #[default]
    Full,
    HalfRate,
    Off,
}

impl WatchLevel {
    /// The watch rung's encode level, or `None` when off.
    pub fn level(self) -> Option<Level> {
        match self {
            Self::Full => Some(Level::Full),
            Self::HalfRate => Some(Level::HalfRate),
            Self::Off => None,
        }
    }

    pub fn name(self) -> &'static str {
        self.level().map_or("off", Level::name)
    }

    /// One step down; `off` stays `off`.
    pub fn down(self) -> Self {
        match self {
            Self::Full => Self::HalfRate,
            Self::HalfRate | Self::Off => Self::Off,
        }
    }

    /// One step up; `full` stays `full`.
    pub fn up(self) -> Self {
        match self {
            Self::Off => Self::HalfRate,
            Self::HalfRate | Self::Full => Self::Full,
        }
    }

    /// The units a rung of `picture` costs at this level: 0 when off.
    pub fn units(self, picture: (u16, u16)) -> u32 {
        self.level()
            .map_or(0, |level| cost(picture.0, picture.1, level.fps()))
    }
}

/// A wanted watch rung, as the plan sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchRung {
    /// Its picture: the desktop's size fitted into 1920 × 1080 (1920 × 1080 before a picture).
    pub picture: (u16, u16),
    /// The order its session opened in: a later session has a higher number.
    pub opened: u64,
}

/// The plan: every wanted watch rung starts at `full`; while the natives (`natives`
/// units) and the watch rungs cost more than `units`, one watch rung that isn't `off` steps down
/// a level: the one at the best level, then with the highest cost there, then whose session
/// opened last. The result is each rung's target level, in `rungs`' order.
pub fn plan(units: u32, natives: u32, rungs: &[WatchRung]) -> Vec<WatchLevel> {
    let mut levels = vec![WatchLevel::Full; rungs.len()];
    let total = |levels: &[WatchLevel]| -> u64 {
        u64::from(natives)
            + levels
                .iter()
                .zip(rungs)
                .map(|(l, r)| u64::from(l.units(r.picture)))
                .sum::<u64>()
    };
    while total(&levels) > u64::from(units) {
        let pick = levels
            .iter()
            .zip(rungs)
            .enumerate()
            .filter(|(_, (l, _))| **l != WatchLevel::Off)
            // The best level (Full < HalfRate), then the highest cost, then the newest session.
            .min_by_key(|(_, (l, r))| {
                (
                    **l,
                    std::cmp::Reverse(l.units(r.picture)),
                    std::cmp::Reverse(r.opened),
                )
            })
            .map(|(i, _)| i);
        match pick {
            Some(i) => levels[i] = levels[i].down(),
            // Every watch rung is off: the natives alone are over, and they are never degraded.
            None => break,
        }
    }
    levels
}

/// A watch rung's applied level, and when it last changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Applied {
    pub level: WatchLevel,
    pub changed: Instant,
}

/// Moves a rung's applied level towards `target` at `now`: a rung newly wanted (`None`) takes its
/// target at once, so it starts at it; a lower target applies at once; a higher one rises one
/// step, at most one every [`RISE_EVERY`] since the last change.
pub fn apply(current: Option<Applied>, target: WatchLevel, now: Instant) -> Applied {
    let Some(current) = current else {
        return Applied {
            level: target,
            changed: now,
        };
    };
    if target > current.level {
        // A worse level: at once.
        return Applied {
            level: target,
            changed: now,
        };
    }
    if target < current.level && now.duration_since(current.changed) >= RISE_EVERY {
        return Applied {
            level: current.level.up(),
            changed: now,
        };
    }
    current
}

/// The edge's frame budget at run time: the desktops that hold a place, and each
/// one's wanted rungs.
pub(crate) struct Ledger {
    desktops: u32,
    encode_units: u32,
    inner: Mutex<Inner>,
    /// Told when what is left changes: a place taken or freed, a rung wanted or let go. The node's
    /// beat writes its room in its row then, not only every 2 s.
    changed: tokio::sync::Notify,
    /// The node's resyncs' bucket (storm control), which every desktop with a place shares.
    pub(crate) resyncs: crate::resync::Bucket,
}

impl std::fmt::Debug for Ledger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ledger")
            .field("desktops", &self.desktops)
            .field("encode_units", &self.encode_units)
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct Inner {
    /// The next place's number: places are numbered in the order their sessions opened.
    next: u64,
    entries: BTreeMap<u64, Entry>,
}

/// A desktop session's place and rungs.
struct Entry {
    /// Its session's id, once it has one.
    session: String,
    /// Its encoder: a GPU broker session's rungs count no units, so its
    /// watch rung stays at `full`.
    encoder: Encoder,
    /// Its wanted native rung's picture, if one is wanted.
    native: Option<(u16, u16)>,
    /// Its wanted watch rung's picture, if one is wanted.
    watch: Option<(u16, u16)>,
    /// The watch rung's applied level, while it is wanted.
    applied: Option<Applied>,
    /// Where its hub hears the level.
    level: watch::Sender<WatchLevel>,
}

/// An open's refusal: the desktops in use, and the most.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AtCapacity {
    pub(crate) max: u32,
}

impl AtCapacity {
    /// The refusal's words, before the caller's ending (`try again later`, or `retry after 5 s`).
    pub(crate) fn message(&self) -> String {
        format!(
            "the server runs its most desktop sessions at once ([budget] desktops = {})",
            self.max
        )
    }

    /// The refusal's words on a node of several: it is refused only when
    /// every node up is full.
    pub(crate) fn message_on_every_node(&self) -> String {
        format!(
            "every node of the instance runs its most desktop sessions at once ([budget] desktops \
             = {} on this one)",
            self.max
        )
    }
}

/// An agent's desktop open beyond the budget is retried after this many seconds.
pub(crate) const RETRY_AFTER_S: u64 = 5;

impl Ledger {
    pub(crate) fn new(config: crate::config::Budget) -> Arc<Self> {
        Self::with_resync(config, crate::config::Resync::default())
    }

    /// The ledger, with `[resync]`'s bucket.
    pub(crate) fn with_resync(
        config: crate::config::Budget,
        resync: crate::config::Resync,
    ) -> Arc<Self> {
        Arc::new(Self {
            desktops: config.desktops,
            encode_units: config.encode_units,
            inner: Mutex::default(),
            changed: tokio::sync::Notify::new(),
            resyncs: crate::resync::Bucket::new(resync.events_per_s, resync.bytes_per_s),
        })
    }

    /// Wakes when what is left changes ([`Ledger::room`]): at once if it changed since the last
    /// wake.
    pub(crate) async fn changed(&self) {
        self.changed.notified().await;
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A place for a desktop session about to spawn, or the refusal when every place is taken.
    /// `principal` is for the log.
    pub(crate) fn admit(self: &Arc<Self>, principal: &str) -> Result<Place, AtCapacity> {
        let mut inner = self.inner();
        let used = inner.entries.len() as u32;
        if used >= self.desktops {
            tracing::warn!(
                used,
                max = self.desktops,
                principal,
                "desktop refused: at capacity"
            );
            return Err(AtCapacity { max: self.desktops });
        }
        inner.next += 1;
        let id = inner.next;
        let (level, rx) = watch::channel(WatchLevel::Full);
        inner.entries.insert(
            id,
            Entry {
                session: String::new(),
                encoder: Encoder::Process,
                native: None,
                watch: None,
                applied: None,
                level,
            },
        );
        self.changed.notify_one();
        Ok(Place {
            ledger: self.clone(),
            id,
            level: rx,
        })
    }

    /// Plans again and applies each wanted watch rung's level, telling each hub of a
    /// change.
    fn replan(&self, inner: &mut Inner, now: Instant) {
        // Only rungs that salsa encode processes encode count.
        let natives: u32 = inner
            .entries
            .values()
            .filter(|e| e.encoder == Encoder::Process)
            .filter_map(|e| e.native)
            .map(native_units)
            .sum();
        // A place's number is the order its session opened in.
        let rungs: Vec<WatchRung> = inner
            .entries
            .iter()
            .filter(|(_, e)| e.encoder == Encoder::Process)
            .filter_map(|(id, e)| {
                e.watch.map(|picture| WatchRung {
                    picture,
                    opened: *id,
                })
            })
            .collect();
        // A GPU broker session's wanted watch rung runs at full: the broker's load is bounded by
        // [gpu] sessions alone (the shortcut, until the node agent).
        for e in inner.entries.values_mut() {
            if e.encoder != Encoder::Process && e.watch.is_some() {
                e.applied = Some(Applied {
                    level: WatchLevel::Full,
                    changed: e.applied.map_or(now, |a| a.changed),
                });
                e.level.send_if_modified(|l| {
                    let changed = *l != WatchLevel::Full;
                    *l = WatchLevel::Full;
                    changed
                });
            }
        }
        let targets = plan(self.encode_units, natives, &rungs);
        for (rung, target) in rungs.iter().zip(targets) {
            let e = inner.entries.get_mut(&rung.opened).expect("listed");
            let before = e.applied.map(|a| a.level);
            let applied = apply(e.applied, target, now);
            e.applied = Some(applied);
            if before != Some(applied.level) {
                tracing::info!(
                    session = %e.session,
                    level = applied.level.name(),
                    units = applied.level.units(rung.picture),
                    "watch rung level"
                );
            }
            e.level.send_if_modified(|l| {
                let changed = *l != applied.level;
                *l = applied.level;
                changed
            });
        }
        for e in inner.entries.values_mut().filter(|e| e.watch.is_none()) {
            e.applied = None;
        }
    }

    /// What is left (a node's room): desktops, and encode units.
    pub(crate) fn room(&self) -> (u32, u32) {
        let inner = self.inner();
        let mut used = 0u32;
        for e in inner.entries.values() {
            if e.encoder != Encoder::Process {
                continue;
            }
            used += e.native.map_or(0, native_units);
            used += e.watch.map_or(0, |picture| {
                e.applied
                    .map_or(WatchLevel::Full, |a| a.level)
                    .units(picture)
            });
        }
        (
            self.desktops.saturating_sub(inner.entries.len() as u32),
            self.encode_units.saturating_sub(used),
        )
    }

    /// `GET /api/dev/budget`'s answer.
    pub(crate) fn json(&self) -> serde_json::Value {
        let inner = self.inner();
        let mut used = 0u32;
        let mut rungs = Vec::new();
        for e in inner.entries.values() {
            // A broker rung costs 0 units, and `used` counts process rungs alone.
            let process = e.encoder == Encoder::Process;
            if let Some(picture) = e.native {
                let units = if process { native_units(picture) } else { 0 };
                used += units;
                rungs.push((
                    e.session.clone(),
                    Rung::Native,
                    "full",
                    units,
                    picture,
                    e.encoder,
                ));
            }
            if let Some(picture) = e.watch {
                let level = e.applied.map_or(WatchLevel::Full, |a| a.level);
                let units = if process { level.units(picture) } else { 0 };
                used += units;
                rungs.push((
                    e.session.clone(),
                    Rung::Watch,
                    level.name(),
                    units,
                    picture,
                    e.encoder,
                ));
            }
        }
        rungs.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
        let rungs: Vec<serde_json::Value> = rungs
            .into_iter()
            .map(|(session, rung, level, units, picture, encoder)| {
                serde_json::json!({
                    "session": session,
                    "rung": rung.name(),
                    "level": level,
                    "units": units,
                    "picture": [picture.0, picture.1],
                    "encoder": encoder.name(),
                })
            })
            .collect();
        serde_json::json!({
            "desktops": {"used": inner.entries.len(), "max": self.desktops},
            "encode_units": {"used": used, "max": self.encode_units},
            "rungs": rungs,
        })
    }
}

/// A desktop session's place in the budget, from before its spawn until its hub (and so its
/// display processes) ends: dropping it frees the place, and plans again.
pub(crate) struct Place {
    pub(crate) ledger: Arc<Ledger>,
    id: u64,
    /// The session's watch rung's applied level, as the ledger last set it.
    pub(crate) level: watch::Receiver<WatchLevel>,
}

impl std::fmt::Debug for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Place").field("id", &self.id).finish()
    }
}

impl Place {
    /// The session's id, for the log and the dev route, and its encoder.
    pub(crate) fn name(&self, session: &str, encoder: Encoder) {
        let mut inner = self.ledger.inner();
        if let Some(e) = inner.entries.get_mut(&self.id) {
            e.session = session.to_owned();
            e.encoder = encoder;
        }
        self.ledger.replan(&mut inner, Instant::now());
    }

    /// The session's wanted rungs changed: each one's picture, `None` while unwanted. The ledger
    /// plans again; the session's watch level is the answer, so that a rung newly wanted starts
    /// at it.
    pub(crate) fn report(
        &self,
        native: Option<(u16, u16)>,
        watch: Option<(u16, u16)>,
    ) -> WatchLevel {
        let mut inner = self.ledger.inner();
        if let Some(e) = inner.entries.get_mut(&self.id) {
            e.native = native;
            e.watch = watch;
        }
        self.ledger.replan(&mut inner, Instant::now());
        self.ledger.changed.notify_one();
        inner
            .entries
            .get(&self.id)
            .and_then(|e| e.applied)
            .map_or(WatchLevel::Full, |a| a.level)
    }

    /// Plans again: a level waiting to rise rises when its time has come.
    pub(crate) fn replan(&self) {
        let mut inner = self.ledger.inner();
        self.ledger.replan(&mut inner, Instant::now());
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut inner = self.ledger.inner();
        inner.entries.remove(&self.id);
        self.ledger.replan(&mut inner, Instant::now());
        self.ledger.changed.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use WatchLevel::{Full, HalfRate, Off};

    fn rung(w: u16, h: u16, opened: u64) -> WatchRung {
        WatchRung {
            picture: (w, h),
            opened,
        }
    }

    #[test]
    fn costs_are_640x360_at_30_units() {
        assert_eq!(cost(1024, 768, 30), 4);
        assert_eq!(cost(1024, 768, 15), 2);
        assert_eq!(cost(1920, 1080, 30), 9);
        assert_eq!(cost(1920, 1080, 15), 5);
        assert_eq!(cost(3840, 2160, 30), 36);
        assert_eq!(cost(640, 360, 30), 1);
        assert_eq!(cost(16, 16, 15), 1, "at least 1");
        assert_eq!(HalfRate.units((1280, 720)), 2);
        assert_eq!(Off.units((1920, 1080)), 0);
    }

    /// The plan steps down the rung at the best level first, then the costliest
    /// there, then the newest session's, one level at a time, down to `off`.
    #[test]
    fn the_budget_plan_degrades_the_best_level_highest_cost_newest_first() {
        // budget.sh's numbers: natives 4 + 4 (two 1024 × 768 desktops) of 10.
        assert_eq!(plan(10, 8, &[rung(1024, 768, 1)]), [HalfRate]);
        assert_eq!(
            plan(10, 8, &[rung(1024, 768, 1), rung(1024, 768, 2)]),
            [HalfRate, Off]
        );
        assert_eq!(
            plan(12, 8, &[rung(1024, 768, 1), rung(1024, 768, 2)]),
            [HalfRate, HalfRate]
        );
        // Room for everything: all full.
        assert_eq!(
            plan(100, 8, &[rung(1920, 1080, 1), rung(1024, 768, 2)]),
            [Full, Full]
        );
        // Mixed sizes: 1080p (9 at full, 5 at half) and 768p (4, 2). Natives 0.
        let rungs = [rung(1920, 1080, 1), rung(1024, 768, 2), rung(1024, 768, 3)];
        // 17 at full. Over 16: the costliest full one (1080p) halves first: 5 + 4 + 4 = 13.
        assert_eq!(plan(16, 0, &rungs), [HalfRate, Full, Full]);
        // Over 12: then a full one again, the newest of the two 768p: 5 + 4 + 2 = 11.
        assert_eq!(plan(12, 0, &rungs), [HalfRate, Full, HalfRate]);
        // Over 10: the last full one: 5 + 2 + 2 = 9.
        assert_eq!(plan(10, 0, &rungs), [HalfRate; 3]);
        // Over 8: all at half; the costliest (1080p) goes off: 0 + 2 + 2 = 4.
        assert_eq!(plan(8, 0, &rungs), [Off, HalfRate, HalfRate]);
        // Over 3: the newest of the equal ones: 0 + 2 + 0.
        assert_eq!(plan(3, 0, &rungs), [Off, HalfRate, Off]);
        assert_eq!(plan(1, 0, &rungs), [Off, Off, Off]);
        // Each step is one level, the newest first among equals.
        let same = [rung(1024, 768, 5), rung(1024, 768, 9), rung(1024, 768, 7)];
        assert_eq!(plan(10, 0, &same), [Full, HalfRate, Full]);
        assert_eq!(plan(8, 0, &same), [Full, HalfRate, HalfRate]);
        assert_eq!(plan(6, 0, &same), [HalfRate; 3]);
        assert_eq!(plan(4, 0, &same), [HalfRate, Off, HalfRate]);
        assert_eq!(plan(2, 0, &same), [HalfRate, Off, Off]);
        assert_eq!(plan(0, 0, &same), [Off; 3]);
        assert!(plan(0, 0, &[]).is_empty());
    }

    /// A GPU broker session takes a desktop place, but its rungs count 0
    /// units: its watch rung stays at `full` whatever the budget, and `encode_units.used` counts
    /// the process rungs alone. The dev route names each rung's encoder.
    #[test]
    fn broker_rungs_count_no_encode_units() {
        let ledger = Ledger::new(crate::config::Budget {
            desktops: 3,
            encode_units: 10,
            lean_launch: true,
        });
        // A process session: 1024 × 768 natives cost 4, its watch rung 4 at full.
        let process = ledger.admit("p").unwrap();
        process.name("s-process", Encoder::Process);
        assert_eq!(process.report(Some((1024, 768)), Some((1024, 768))), Full);
        // A broker session with two 4K rungs: 0 units, so the process rungs are untouched, and
        // its own watch rung is full though it would cost 36.
        let broker = ledger.admit("b").unwrap();
        broker.name("s-broker", Encoder::Broker { device: 0 });
        assert_eq!(broker.report(Some((3840, 2160)), Some((1920, 1080))), Full);
        assert_eq!(*process.level.borrow(), Full);
        let json = ledger.json();
        assert_eq!(json["encode_units"]["used"], 8, "{json}");
        assert_eq!(
            json["desktops"]["used"], 2,
            "a broker session takes a place"
        );
        let rungs = json["rungs"].as_array().unwrap();
        let of = |session: &str, rung: &str| {
            rungs
                .iter()
                .find(|r| r["session"] == session && r["rung"] == rung)
                .unwrap()
                .clone()
        };
        for rung in ["native", "watch"] {
            let r = of("s-broker", rung);
            assert_eq!(
                (r["encoder"].as_str(), r["units"].as_u64()),
                (Some("broker"), Some(0))
            );
            assert_eq!(r["level"], "full");
            assert_eq!(of("s-process", rung)["encoder"], "process");
            assert_eq!(of("s-process", rung)["units"], 4);
        }
        // A second process session over the budget steps the process watch rungs down; the
        // broker's stays full.
        let other = ledger.admit("q").unwrap();
        other.name("s-other", Encoder::Process);
        other.report(Some((1024, 768)), Some((1024, 768)));
        let json = ledger.json();
        assert_eq!(of("s-broker", "watch")["level"], "full");
        assert!(
            json["rungs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["encoder"] == "process" && r["rung"] == "watch" && r["level"] != "full"),
            "{json}"
        );
        assert_eq!(*broker.level.borrow(), Full);
        assert!(json["encode_units"]["used"].as_u64().unwrap() <= 10);
    }

    /// Natives over the budget alone turn every watch rung off, and nothing else: the
    /// plan has no way to degrade a native rung.
    #[test]
    fn native_rungs_are_never_degraded() {
        // Three 4K natives (108 units) against 36.
        let rungs = [rung(1920, 1080, 1), rung(1920, 1080, 2), rung(1024, 768, 3)];
        assert_eq!(plan(36, 108, &rungs), [Off; 3]);
        // At the budget exactly, the watch rungs still go off; the natives run.
        assert_eq!(plan(36, 36, &rungs), [Off; 3]);
        assert_eq!(plan(36, 36, &[]), Vec::<WatchLevel>::new());
        // One unit spare: the cheapest fits at half_rate.
        assert_eq!(plan(38, 36, &rungs), [Off, Off, HalfRate]);
    }

    /// A falling target applies at once; a rising one a step per 2 s; a newly wanted
    /// rung starts at its target.
    #[test]
    fn watch_levels_fall_at_once_and_rise_one_step_every_2_s() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        // New: at its target at once, whatever it is.
        for target in [Full, HalfRate, Off] {
            assert_eq!(apply(None, target, t0).level, target);
        }
        // Falls at once, even right after a change.
        let a = apply(None, Full, t0);
        let a = apply(Some(a), Off, at(10));
        assert_eq!((a.level, a.changed), (Off, at(10)));
        // Rises: not before 2 s, then one step at a time.
        let b = apply(Some(a), Full, at(1500));
        assert_eq!(b, a, "too soon");
        let b = apply(Some(b), Full, at(2010));
        assert_eq!((b.level, b.changed), (HalfRate, at(2010)));
        let c = apply(Some(b), Full, at(3000));
        assert_eq!(c.level, HalfRate, "a step every 2 s");
        let c = apply(Some(c), Full, at(4010));
        assert_eq!(c.level, Full);
        // Unchanged target: nothing moves.
        assert_eq!(apply(Some(c), Full, at(9000)), c);
        // A fall then a quick recovery waits 2 s from the fall.
        let d = apply(Some(c), HalfRate, at(9000));
        assert_eq!(apply(Some(d), Full, at(10_500)).level, HalfRate);
        assert_eq!(apply(Some(d), Full, at(11_000)).level, Full);
    }
}
