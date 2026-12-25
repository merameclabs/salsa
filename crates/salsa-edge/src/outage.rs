//! The outage model (`docs/design/reliability-and-scale.md` §2): what a node may do, given how
//! old its view of the store's kill log is.
//!
//! **The view.** A node reads the kill log from the store ten times a second (`kills::poll`),
//! and each reading that succeeds makes its view fresh ([`View::read`]). So does a look at a
//! SQLite store whose change counter says nothing was committed since the last reading (the log
//! holds what that one found), and while the kill lane waits on such a store's writes it stands
//! for the view ([`View::stand`]), two seconds at a time; the store is read every second all
//! the same. When the store can't be
//! read (the file is damaged, or the store is on another machine and the link to it is down),
//! the view ages: the node no longer knows whether someone was revoked. Staleness is the time
//! since the last reading that succeeded, on `CLOCK_BOOTTIME`, so a machine that slept counts the
//! time it slept.
//!
//! **What staleness means** ([`View::status`]):
//! - under T ([`Settings::stale_after`]): launches, resumes and joins are authorized as ever;
//! - at T the node is **fenced**: no launch, resume or join. With `locking: fail_closed`, input
//!   freezes;
//! - at 2T, with `locking: fail_closed`, every session ends;
//! - at the **lease** ([`Settings::lease`]), every session ends whatever the locking.
//!
//! The state is plain, with the time passed in: [`crate::node`] reads the clock and acts.

use std::time::Duration;

/// What a session does while the node is fenced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Locking {
    /// It runs on until a kill arrives or the lease runs out.
    #[default]
    Lease,
    /// Its input freezes at T, and it ends at 2T.
    FailClosed,
}

impl Locking {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lease => "lease",
            Self::FailClosed => "fail_closed",
        }
    }
}

/// `[outage]`'s settings, as times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// T: how stale the node's view may be before it is fenced.
    pub stale_after: Duration,
    pub locking: Locking,
    /// The authorization lease: how long a session may run on a view that isn't refreshed.
    pub lease: Duration,
}

/// Why every session ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// `locking: fail_closed`, 2T after the last reading.
    Locked,
    /// The authorization lease ran out.
    Lease,
}

/// What the node may do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    /// How old the node's view of the kill log is.
    pub stale: Duration,
    /// No launch, resume or join.
    pub fenced: bool,
    /// Input is frozen (`locking: fail_closed`, while fenced).
    pub frozen: bool,
    /// Every session ends.
    pub end: Option<End>,
    /// How far the node has applied the kill log: the `seq` its last reading ended at.
    pub applied: i64,
}

/// A node's view of the kill log.
#[derive(Debug)]
pub struct View {
    settings: Settings,
    /// When the log was last read to its end.
    read_at: Duration,
    /// How old the view was at `read_at`: nothing for a reading, the dev fault's age.
    aged: Duration,
    applied: i64,
    /// The dev fault: readings count for nothing, as with a store that can't be reached.
    cut: bool,
    /// Until when the kill lane stands for the view: it waits on the store's writes and has seen
    /// none since it read the log to its end, so until then (or until it says otherwise) the
    /// view is as fresh as the asking.
    standing: Option<Duration>,
}

impl View {
    /// The view of a node that read the log to `applied` at `now`.
    pub fn new(settings: Settings, now: Duration, applied: i64) -> Self {
        Self {
            settings,
            read_at: now,
            aged: Duration::ZERO,
            applied,
            cut: false,
            standing: None,
        }
    }

    pub fn settings(&self) -> Settings {
        self.settings
    }

    /// The node read the kill log to its end, `applied`, at `now`: its view is fresh.
    pub fn read(&mut self, now: Duration, applied: i64) {
        if self.cut {
            return;
        }
        self.applied = self.applied.max(applied);
        self.read_at = now;
        self.aged = Duration::ZERO;
    }

    /// The kill lane found at `now` that nothing was committed to the store since it read the log
    /// to its end: the view is fresh at `now`. With `until`, it is waiting on the store's writes
    /// and will say so before it acts on one: the view stays fresh until then, unless
    /// it comes back first. With `None` it stands for nothing past `now`.
    pub fn stand(&mut self, now: Duration, until: Option<Duration>) {
        if self.cut {
            return;
        }
        let applied = self.applied;
        self.read(now, applied);
        self.standing = until;
    }

    /// How long from `now` until the view, left unread, is first old enough to change what the
    /// node may do (T, or the lease if that is shorter): nothing, once it is.
    pub fn quiet_for(&self, now: Duration) -> Duration {
        let first = self.settings.stale_after.min(self.settings.lease);
        first.saturating_sub(self.stale(now))
    }

    /// The dev fault (`--dev`): with `Some(age)`, the view is `age` old and readings count for
    /// nothing from now; with `None`, they count again.
    pub fn cut(&mut self, now: Duration, age: Option<Duration>) {
        match age {
            Some(age) => {
                self.cut = true;
                self.standing = None;
                self.read_at = now;
                self.aged = age;
            }
            None => self.cut = false,
        }
    }

    /// How old the view is at `now`.
    pub fn stale(&self, now: Duration) -> Duration {
        // While the kill lane stands for it, the view is as fresh as the asking; past that, it
        // has aged since the lane last stood for it.
        let fresh_at = match self.standing {
            Some(until) => self.read_at.max(now.min(until)),
            None => self.read_at,
        };
        now.saturating_sub(fresh_at) + self.aged
    }

    /// What the node may do at `now`.
    pub fn status(&self, now: Duration) -> Status {
        let stale = self.stale(now);
        let t = self.settings.stale_after;
        let fenced = stale >= t;
        let fail_closed = self.settings.locking == Locking::FailClosed;
        let end = if fail_closed && stale >= t * 2 {
            Some(End::Locked)
        } else if stale >= self.settings.lease {
            Some(End::Lease)
        } else {
            None
        };
        Status {
            stale,
            fenced,
            frozen: fenced && fail_closed,
            end,
            applied: self.applied,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// While the kill lane stands for the view it doesn't age; past the time the lane stood
    /// for, it ages from there; and the lane's word that it stands no longer ages it from then.
    #[test]
    fn a_view_the_kill_lane_stands_for_ages_only_past_its_word() {
        let s = |n| Duration::from_secs(n);
        let settings = Settings {
            stale_after: s(60),
            locking: Locking::Lease,
            lease: s(3600),
        };
        let mut view = View::new(settings, s(100), 7);
        view.stand(s(101), Some(s(103)));
        assert_eq!(view.stale(s(101)), Duration::ZERO);
        assert_eq!(view.stale(s(102)), Duration::ZERO);
        assert_eq!(view.stale(s(103)), Duration::ZERO);
        // The lane never came back: aged from where its word ended.
        assert_eq!(view.stale(s(110)), s(7));
        assert_eq!(view.status(s(163)).fenced, true);
        assert_eq!(view.status(s(162)).fenced, false);
        assert_eq!(view.status(s(110)).applied, 7);
        // It comes back for a write and stands no longer: aged from then, until a reading.
        view.stand(s(120), Some(s(122)));
        view.stand(s(121), None);
        assert_eq!(view.stale(s(121)), Duration::ZERO);
        assert_eq!(view.stale(s(125)), s(4));
        view.read(s(126), 8);
        assert_eq!(view.stale(s(127)), s(1));
        // The dev fault ends its word, and nothing stands for a cut view.
        view.stand(s(130), Some(s(140)));
        view.cut(s(131), Some(s(50)));
        assert_eq!(view.stale(s(133)), s(52));
        view.stand(s(134), Some(s(140)));
        assert_eq!(view.stale(s(135)), s(54));
    }

    const T: Duration = Duration::from_secs(300);
    const LEASE: Duration = Duration::from_secs(4 * 3600);

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    fn view(locking: Locking, lease: Duration, now: Duration) -> View {
        let settings = Settings {
            stale_after: T,
            locking,
            lease,
        };
        View::new(settings, now, 0)
    }

    #[test]
    fn a_node_is_fenced_at_t_and_fail_closed_freezes_then_ends_at_2t() {
        let mut view = view(Locking::FailClosed, LEASE, secs(100));
        let s = view.status(secs(100));
        assert_eq!(
            (s.stale, s.fenced, s.frozen, s.end),
            (secs(0), false, false, None)
        );
        // Read ten times a second: fresh.
        view.read(secs(101), 0);
        assert_eq!(view.status(secs(101)).stale, secs(0));
        // The readings stop: nothing until T.
        let s = view.status(secs(101) + T - Duration::from_millis(1));
        assert_eq!((s.fenced, s.frozen, s.end), (false, false, None));
        // At T: fenced, and input frozen.
        let s = view.status(secs(101) + T);
        assert_eq!((s.fenced, s.frozen, s.end), (true, true, None));
        assert_eq!(s.stale, T);
        let s = view.status(secs(101) + 2 * T - Duration::from_millis(1));
        assert_eq!((s.fenced, s.frozen, s.end), (true, true, None));
        // At 2T: every session ends.
        assert_eq!(view.status(secs(101) + 2 * T).end, Some(End::Locked));
        // The store answers again: the fence lifts with the next reading.
        view.read(secs(101) + 2 * T + secs(5), 3);
        let s = view.status(secs(101) + 2 * T + secs(5));
        assert_eq!(
            (s.fenced, s.frozen, s.end, s.applied),
            (false, false, None, 3)
        );
        // The watermark never goes back.
        view.read(secs(101) + 2 * T + secs(6), 2);
        assert_eq!(view.status(secs(101) + 2 * T + secs(6)).applied, 3);
    }

    #[test]
    fn a_lease_session_runs_on_until_the_lease_runs_out() {
        let view = view(Locking::Lease, LEASE, secs(100));
        // Past T and 2T it is fenced, and nothing freezes or ends.
        for at in [
            secs(100) + T,
            secs(100) + 2 * T,
            secs(100) + LEASE - secs(1),
        ] {
            let s = view.status(at);
            assert_eq!((s.fenced, s.frozen, s.end), (true, false, None), "{at:?}");
        }
        assert_eq!(view.status(secs(100) + LEASE).end, Some(End::Lease));
        // `fail_closed` ends at the lease too, when that comes before 2T.
        let strict = super::tests::view(Locking::FailClosed, secs(400), secs(0));
        assert_eq!(strict.status(secs(400)).end, Some(End::Lease));
        assert_eq!(strict.status(secs(600)).end, Some(End::Locked));
    }

    #[test]
    fn the_dev_cut_ages_the_view_and_readings_count_for_nothing_until_it_heals() {
        let mut view = view(Locking::FailClosed, LEASE, secs(0));
        view.read(secs(1), 1);
        // On a machine that booted a moment ago too: the age isn't taken off the clock.
        view.cut(secs(2), Some(T));
        let s = view.status(secs(2));
        assert_eq!((s.stale, s.fenced, s.frozen), (T, true, true));
        // A reading during the fault changes nothing: the view goes on ageing.
        view.read(secs(3), 2);
        let s = view.status(secs(3));
        assert_eq!((s.stale, s.applied), (T + secs(1), 1));
        view.cut(secs(4), None);
        assert!(view.status(secs(4)).fenced);
        view.read(secs(5), 2);
        let s = view.status(secs(5));
        assert_eq!((s.fenced, s.applied), (false, 2));
        assert_eq!(
            (Locking::Lease.as_str(), Locking::FailClosed.as_str()),
            ("lease", "fail_closed")
        );
    }
}
