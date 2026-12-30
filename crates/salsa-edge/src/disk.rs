//! The room left on the disk that holds the state directory: the store, the anchors and this
//! node's recordings, which nothing removes. An admin's operations page says it, and says first
//! that it needs them once it is [`low`](Room::low) or full [`SOON`]; the log warns of it then,
//! once a day.
//!
//! - **The pace** ([`Memory::pace`]) is what the disk filled by: over the last hour, the lesser of
//!   its two halves, so that one large copy isn't taken for a habit; and over the last day, once
//!   there are [`DAY_NEEDS`] of it. The faster of the two counts: a warning too early costs a look,
//!   one too late the recordings. Room made (a recording moved away) begins the measure anew.
//! - **Telling the admins** ([`Memory::news`]): when the disk is first low or full within
//!   [`SOON`], and again each time a quarter of the hours last told is left, so at most four times
//!   on the way down, however long it takes. It is news again once there were twice [`SOON`] and
//!   room enough. Each admin and sysadmin gets an e-mail and a push to each browser
//!   ([`crate::notify::server`]), and a `[[webhook]]` with `server = true` its `server.disk`.
//! - **What it remembers** is in `<state>/anchors/disk.json`, so that a restart neither forgets the
//!   pace nor tells the same twice.
//!
//! A full disk ends no session: its recording stops there (`best_effort`), and a new session is
//! refused, since its recording can't begin.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use salsa_control::store::now;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// How often [`watch`] looks.
const WATCH_EVERY: Duration = Duration::from_secs(60);

/// The most free room that is still low, on a disk of any size: 20 GB.
const LOW_AT_MOST: u64 = 20_000_000_000;

const DAY: Duration = Duration::from_secs(24 * 3600);

/// How often a look is kept, in seconds, and for how long.
const KEPT_EVERY: i64 = 600;
const KEPT_FOR: i64 = 24 * 3600;
/// The recent pace's halves, in seconds: two of them.
const HALF: i64 = 1800;
/// The least of the last day, in seconds, that has a pace of its own.
const DAY_NEEDS: i64 = 6 * 3600;
/// Full within so many hours, a disk needs its admin: two days, so that whoever is told has one
/// left after a night, or a day away.
const SOON: f64 = 48.0;
/// A pace that fills the disk in more than so many hours says nothing: a year.
const FAR: f64 = 365.0 * 24.0;

/// The name of what [`Memory`] keeps, in `<state>/anchors/`.
const MEMORY_FILE: &str = "disk.json";

/// A disk's room, in bytes: what an unprivileged process may still write, and its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Room {
    pub free: u64,
    pub total: u64,
}

impl Room {
    /// The room of the disk that holds `path`; none when the system doesn't say.
    pub(crate) fn of(path: &Path) -> Option<Self> {
        let stat = nix::sys::statvfs::statvfs(path)
            .map_err(|e| tracing::debug!(error = %e, "statvfs"))
            .ok()?;
        let block = stat.fragment_size();
        Some(Self {
            free: stat.blocks_available().saturating_mul(block),
            total: stat.blocks().saturating_mul(block),
        })
    }

    /// Whether an admin should make room: less than a tenth of the disk is free, and less than
    /// 20 GB.
    pub(crate) fn low(self) -> bool {
        self.free < (self.total / 10).min(LOW_AT_MOST)
    }

    /// Whether an admin should act now: it is low, or full within [`SOON`].
    fn needs(self, hours: Option<f64>) -> bool {
        self.low() || hours.is_some_and(|h| h <= SOON)
    }

    /// `AdminOperations.disk`, and what `server.disk` says of it, with the hours left at its pace.
    pub(crate) fn json(self, hours: Option<f64>) -> Value {
        json!({
            "free_bytes": self.free,
            "total_bytes": self.total,
            "low": self.needs(hours),
            "full_in_hours": hours.map(|h| h as u64),
        })
    }
}

/// What this node knows of its disk's past: the room left at each look it keeps, the oldest first,
/// and the hours left when the admins were last told.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
struct Memory {
    /// Unix seconds, and the bytes free then.
    looks: Vec<(i64, u64)>,
    told: Option<f64>,
}

impl Memory {
    fn file(state_dir: &Path) -> PathBuf {
        crate::anchor::anchors_dir(state_dir).join(MEMORY_FILE)
    }

    fn read(state_dir: &Path) -> Self {
        std::fs::read(Self::file(state_dir))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// A temporary file, then a rename. One that fails (a full disk) costs a restart its memory.
    fn write(&self, state_dir: &Path) -> std::io::Result<()> {
        let path = Self::file(state_dir);
        let new = path.with_extension("json.new");
        std::fs::write(&new, serde_json::to_vec(self)?)?;
        std::fs::rename(&new, &path)
    }

    /// The disk had `room` at `at`: whether that look is kept.
    fn look(&mut self, at: i64, room: Room) -> bool {
        // Room was made, or the clock was set back: what was before says nothing of the pace now.
        if self
            .looks
            .last()
            .is_some_and(|&(t, free)| at < t || room.free > free.saturating_add(room.total / 100))
        {
            self.looks.clear();
        }
        if self.looks.last().is_some_and(|&(t, _)| at - t < KEPT_EVERY) {
            return false;
        }
        self.looks.push((at, room.free));
        self.looks.retain(|&(t, _)| at - t <= KEPT_FOR);
        true
    }

    /// The room left `ago` seconds before `at`: the newest look at least that old, and when.
    fn before(&self, at: i64, ago: i64) -> Option<(i64, u64)> {
        self.looks
            .iter()
            .rev()
            .find(|&&(t, _)| at - t >= ago)
            .copied()
    }

    /// What the disk fills by at `at`, in bytes an hour; none before there is an hour of it, or
    /// when it doesn't fill.
    fn pace(&self, at: i64, free: u64) -> Option<f64> {
        let between = |(t0, f0): (i64, u64), (t1, f1): (i64, u64)| {
            f0.saturating_sub(f1) as f64 * 3600.0 / (t1 - t0).max(1) as f64
        };
        let now = (at, free);
        let recent = self.before(at, HALF).and_then(|half| {
            Some(between(self.before(at, 2 * HALF)?, half).min(between(half, now)))
        });
        let day = self
            .looks
            .first()
            .filter(|&&(t, _)| at - t >= DAY_NEEDS)
            .map(|&first| between(first, now));
        let pace = recent.into_iter().chain(day).fold(0.0, f64::max);
        (pace > 0.0).then_some(pace)
    }

    /// The hours until the disk is full, at its pace; none when that says nothing.
    fn hours(&self, at: i64, free: u64) -> Option<f64> {
        self.pace(at, free)
            .map(|pace| free as f64 / pace)
            .filter(|&h| h < FAR)
    }

    /// Whether the admins are to be told of `room` now, with `hours` left: once, and again when a
    /// quarter of what they were last told is left (not under an hour: they know).
    fn news(&mut self, room: Room, hours: Option<f64>) -> bool {
        if !room.needs(hours) {
            if hours.is_none_or(|h| h > 2.0 * SOON) {
                self.told = None;
            }
            return false;
        }
        let left = hours.unwrap_or(SOON).min(SOON);
        let news = self
            .told
            .is_none_or(|told| told >= 1.0 && left <= told / 4.0);
        if news {
            self.told = Some(left);
        }
        news
    }
}

/// The hours left at the disk's pace, as [`watch`] last found them: the operations page's.
#[derive(Debug, Default)]
pub(crate) struct Forecast(Mutex<Option<f64>>);

impl Forecast {
    pub(crate) fn hours(&self) -> Option<f64> {
        *self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set(&self, hours: Option<f64>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = hours;
    }
}

/// The hours left in words: "in about 9 hours", "within the hour".
fn in_words(hours: f64) -> String {
    match hours as u64 {
        0 => "within the hour".to_owned(),
        1 => "in about an hour".to_owned(),
        h @ 2..=71 => format!("in about {h} hours"),
        h => format!("in about {} days", h / 24),
    }
}

/// What the admins are told: a title, and a line that says what follows and what to do.
fn words(node: &str, room: Room, hours: Option<f64>) -> (String, String) {
    let gb = |bytes: u64| format!("{:.1} GB", bytes as f64 / 1e9);
    let title = match hours {
        Some(h) if room.needs(Some(h)) => {
            format!("Salsa's disk is full {} at today's pace", in_words(h))
        }
        _ => "Salsa's disk is nearly full".to_owned(),
    };
    let body = format!(
        "The disk with node {node}'s recordings has {} left of {}. Once it is full no session \
         opens, and what is under way is no longer recorded: make room, or give the state \
         directory a larger disk.",
        gb(room.free),
        gb(room.total)
    );
    (title, body)
}

/// Looks at the state directory's disk once a minute, until shutdown: tells the admins when it is
/// news ([`Memory::news`]), and warns in the log when it needs them, once a day while it does.
pub(crate) async fn watch(state: crate::AppState) {
    let mut tick = tokio::time::interval(WATCH_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut warned: Option<tokio::time::Instant> = None;
    let dir = state.config.state_dir.clone();
    let mut memory = Memory::read(&dir);
    loop {
        tokio::select! {
            () = state.shutdown.cancelled() => return,
            _ = tick.tick() => {}
        }
        let Some(room) = Room::of(&dir) else {
            continue;
        };
        let at = now();
        let kept = memory.look(at, room);
        let hours = memory.hours(at, room.free);
        state.disk.set(hours);
        let news = memory.news(room, hours);
        if kept || news {
            let (memory, dir) = (memory.clone(), dir.clone());
            let wrote = tokio::task::spawn_blocking(move || memory.write(&dir)).await;
            if let Ok(Err(e)) = wrote {
                tracing::debug!(error = %e, "writing what the disk's watch remembers");
            }
        }
        if news {
            let (title, body) = words(state.db.node(), room, hours);
            crate::notify::server(&state, title, body, room.json(hours)).await;
        }
        if !room.needs(hours) {
            warned = None;
        } else if warned.is_none_or(|at| at.elapsed() >= DAY) {
            warned = Some(tokio::time::Instant::now());
            tracing::warn!(
                free_mb = room.free / 1_000_000,
                total_mb = room.total / 1_000_000,
                full_in_hours = hours.map(|h| h as u64),
                state_dir = %dir.display(),
                hint = "once it is full no session opens, and what is under way is no longer \
                        recorded: make room, or give the state directory a larger disk",
                "the state directory's disk is nearly full"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disk_is_low_under_a_tenth_and_under_20_gb() {
        let low = |free: u64, total: u64| Room { free, total }.low();
        assert!(low(0, 30 * GB));
        assert!(low(3 * GB - 1, 30 * GB));
        assert!(!low(3 * GB, 30 * GB));
        // A large disk's tenth is a lot of room.
        assert!(!low(20 * GB, 4000 * GB));
        assert!(low(20 * GB - 1, 4000 * GB));
    }

    #[test]
    fn a_directory_s_disk_has_room_and_a_missing_one_s_isn_t_known() {
        let dir = tempfile::tempdir().unwrap();
        let room = Room::of(dir.path()).unwrap();
        assert!(room.total > 0 && room.free <= room.total, "{room:?}");
        assert_eq!(Room::of(&dir.path().join("none")), None);
    }

    const GB: u64 = 1_000_000_000;
    const HOUR: i64 = 3600;

    /// The disk's `hours` at each minute from `from` for `hours`, with `free` its room at a minute:
    /// when the admins were told, in hours since `from`, and the hours left they were told.
    fn told(
        memory: &mut Memory,
        total: u64,
        minutes: i64,
        free: impl Fn(i64) -> u64,
    ) -> Vec<(f64, Option<u64>)> {
        let mut out = Vec::new();
        for m in 0..=minutes {
            let (at, room) = (
                1_800_000_000 + m * 60,
                Room {
                    free: free(m),
                    total,
                },
            );
            memory.look(at, room);
            let hours = memory.hours(at, room.free);
            if memory.news(room, hours) {
                out.push((m as f64 / 60.0, hours.map(|h| h as u64)));
            }
        }
        out
    }

    /// 40 desktops at work, 5.7 GB an hour, on a disk of 500 GB: told first two days before the
    /// end, then at a quarter of what was left each time, four times in all.
    #[test]
    fn the_admins_are_told_two_days_before_and_when_it_is_much_worse() {
        let total = 500 * GB;
        let free = |m: i64| total.saturating_sub(5_700_000_000 / 60 * m as u64);
        let end = 500.0 / 5.7;
        let news = told(&mut Memory::default(), total, (end * 60.0) as i64, free);
        let left: Vec<f64> = news.iter().map(|(at, _)| end - at).collect();
        assert_eq!(news.len(), 4, "{news:?}");
        for (left, want) in left.iter().zip([48.0, 12.0, 3.0, 0.75]) {
            assert!(
                (left - want).abs() < 0.2,
                "{left} h before the end, not {want}: {news:?}"
            );
        }
        assert_eq!(news[0].1, Some(47));
    }

    /// A small disk that fills within hours is told of as soon as there is a pace: an hour in.
    #[test]
    fn a_disk_that_fills_in_hours_is_told_of_after_an_hour() {
        let total = 30 * GB;
        let news = told(&mut Memory::default(), total, 290, |m| {
            total.saturating_sub(100_000_000 * m as u64)
        });
        assert_eq!(news.first(), Some(&(1.0, Some(4))), "{news:?}");
        assert!(news.len() <= 3, "{news:?}");
    }

    /// One large copy isn't a pace, a disk that stays as it is has none, and one that is low is
    /// told of once however long it stays so.
    #[test]
    fn a_copy_isn_t_a_pace_and_a_low_disk_is_told_of_once() {
        let copy = |m: i64| if m < 90 { 300 * GB } else { 200 * GB };
        assert_eq!(told(&mut Memory::default(), 500 * GB, 5 * 60, copy), []);
        let week = 7 * 24 * 60;
        assert_eq!(
            told(&mut Memory::default(), 500 * GB, week, |_| 200 * GB),
            []
        );
        let mut low = Memory::default();
        assert_eq!(told(&mut low, 500 * GB, week, |_| 10 * GB), [(0.0, None)]);
        // Room made, and lost again: that is news.
        assert_eq!(told(&mut low, 500 * GB, 60, |_| 300 * GB), []);
        assert_eq!(told(&mut low, 500 * GB, 60, |_| 10 * GB), [(0.0, None)]);
    }

    /// Days of work with idle nights: the last day's pace holds through the night, so the night
    /// isn't good news, and the morning isn't news again.
    #[test]
    fn a_night_doesn_t_make_it_news_again() {
        let total = 200 * GB;
        // 8 h a day at 4 GB an hour.
        let free = |m: i64| {
            let (day, hour) = (m / 1440, (m % 1440) as f64 / 60.0);
            total - ((day as f64 * 32.0 + hour.min(8.0) * 4.0) * 1e9) as u64
        };
        let news = told(&mut Memory::default(), total, 5 * 1440, free);
        assert!((1..=3).contains(&news.len()), "{news:?}");
        assert!(news[0].0 < 5.0 * 24.0 - 24.0, "{news:?}");
    }

    /// A restart goes on from what the file says: the pace, and what was told.
    #[test]
    fn the_memory_outlives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(crate::anchor::anchors_dir(dir.path())).unwrap();
        assert_eq!(Memory::read(dir.path()), Memory::default());
        let mut memory = Memory::default();
        told(&mut memory, 30 * GB, 120, |m| {
            30 * GB - 100_000_000 * m as u64
        });
        assert!(
            memory.told.is_some() && memory.looks.len() == 13,
            "{memory:?}"
        );
        memory.write(dir.path()).unwrap();
        assert_eq!(Memory::read(dir.path()), memory);
        std::fs::write(Memory::file(dir.path()), "{").unwrap();
        assert_eq!(Memory::read(dir.path()), Memory::default());
        assert!(memory.looks.last().unwrap().0 - memory.looks[0].0 == 2 * HOUR);
    }

    #[test]
    fn the_words_say_when() {
        let room = Room {
            free: 60 * GB,
            total: 500 * GB,
        };
        let (title, body) = words("n1", room, Some(9.7));
        assert_eq!(
            title,
            "Salsa's disk is full in about 9 hours at today's pace"
        );
        assert!(body.starts_with("The disk with node n1's recordings has 60.0 GB left of 500.0 GB. Once it is full no session opens"), "{body}");
        let low = Room {
            free: GB,
            total: 500 * GB,
        };
        assert_eq!(words("n1", low, None).0, "Salsa's disk is nearly full");
        assert_eq!(in_words(0.4), "within the hour");
        assert_eq!(in_words(1.9), "in about an hour");
        assert_eq!(in_words(80.0), "in about 3 days");
    }
}
