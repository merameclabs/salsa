//! Group commit on SQLite: one sync of the write-ahead log for the commits of many connections.
//!
//! SQLite syncs the log inside each commit (`synchronous = FULL`, its default here), holding the
//! write lock meanwhile. So a store commits once for each sync its disk does (250 a second at
//! 4 ms), every other writer waits in the busy handler behind it, and a sync that stalls for
//! longer than the busy timeout fails them all.
//!
//! A connection that joins a [`CommitGroup`] commits with `synchronous = NORMAL` instead: the
//! commit writes the log and syncs nothing, so the write lock is held for the write alone. In
//! SQLite's words, `FULL` is `NORMAL` and "an additional sync operation of the WAL file after
//! each transaction commit": the group does that sync itself ([`Connection::settle`]), once for
//! every commit made before it began. A caller that settles before it answers is told of a
//! commit only once it is on disk, as under `FULL`; what changes is that other connections can
//! read a commit a sync's length before it is durable.
//!
//! The log is `<database>-wal`, opened for each sync and closed after: it carries none of
//! SQLite's locks (those are on the database and its `-shm`, which must never be opened and
//! closed here: closing any descriptor of a file drops the process's locks on it).
//!
//! [`Connection::settle`]: super::Connection::settle

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use super::{Error, ErrorKind, Result};

/// The connections of one process to one SQLite file whose commits share their syncs.
pub struct CommitGroup {
    /// The database's write-ahead log.
    wal: PathBuf,
    rounds: Mutex<Rounds>,
    ended: Condvar,
}

/// The syncs so far, one at a time.
#[derive(Default)]
struct Rounds {
    /// How many began. The last is still running when it is past `ended`.
    begun: u64,
    /// How many ended.
    ended: u64,
    /// The last round that failed, and with what.
    failed: Option<(u64, String)>,
}

impl std::fmt::Debug for CommitGroup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("CommitGroup").field(&self.wal).finish()
    }
}

impl CommitGroup {
    /// A group for the connections to the SQLite database whose log is `wal`.
    pub(super) fn new(wal: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            wal,
            rounds: Mutex::default(),
            ended: Condvar::new(),
        })
    }

    /// The log this group syncs.
    pub(super) fn wal(&self) -> &std::path::Path {
        &self.wal
    }

    /// How many syncs the group has made: for the tests that count them.
    #[cfg(test)]
    pub(super) fn syncs(&self) -> u64 {
        self.rounds().ended
    }

    fn rounds(&self) -> MutexGuard<'_, Rounds> {
        self.rounds.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Returns once a sync that began after this call has ended: what the caller committed before
    /// it is on disk. The callers that wait at once share one sync; the first of them does it.
    pub(super) fn sync(&self) -> Result<()> {
        self.sync_with(|| std::fs::File::open(&self.wal)?.sync_data())
    }

    /// [`Self::sync`], the log synced by `sync`.
    fn sync_with(&self, sync: impl FnOnce() -> std::io::Result<()>) -> Result<()> {
        let mut rounds = self.rounds();
        // A round that is running began before this commit may have been written: the next one.
        let wanted = rounds.begun + 1;
        let mut sync = Some(sync);
        while rounds.ended < wanted {
            if rounds.begun > rounds.ended {
                rounds = self.ended.wait(rounds).unwrap_or_else(|e| e.into_inner());
                continue;
            }
            rounds.begun += 1;
            let round = rounds.begun;
            drop(rounds);
            // This caller's own round is `wanted` or later, so it ends the wait: once.
            let synced = sync.take().expect("a caller syncs once")();
            rounds = self.rounds();
            rounds.ended = round;
            if let Err(e) = synced {
                rounds.failed = Some((round, format!("syncing {}: {e}", self.wal.display())));
            }
            self.ended.notify_all();
        }
        match &rounds.failed {
            // The round that covers this commit failed, or one since did: a sync that works after
            // one that failed doesn't say that the first one's pages were written.
            Some((round, why)) if *round >= wanted => {
                Err(Error::Database(ErrorKind::Other, why.clone()))
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    /// The commits that wait while a sync runs share the next one: six callers, two syncs. None
    /// returns on the sync that was already running when it came, which may have begun before
    /// its commit was written: the second sync stalls too, and only the first caller returns
    /// meanwhile.
    #[test]
    fn the_commits_that_wait_at_once_share_one_sync() {
        let group = CommitGroup::new("unused-wal".into());
        let syncs = Arc::new(AtomicUsize::new(0));
        let (began, begun) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        // The later syncs stall until `hold` is dropped.
        let (hold, held) = mpsc::channel::<()>();
        let held = Mutex::new(held);
        let (done, returned) = mpsc::channel();
        std::thread::scope(|scope| {
            // The first caller's sync stalls until it is released.
            let (g, n, d) = (group.clone(), syncs.clone(), done.clone());
            scope.spawn(move || {
                g.sync_with(|| {
                    n.fetch_add(1, Ordering::SeqCst);
                    began.send(()).unwrap();
                    released.recv().unwrap();
                    Ok(())
                })
                .unwrap();
                d.send(0).unwrap();
            });
            begun.recv().unwrap();
            // Five more commit meanwhile: each waits, and none syncs yet.
            for i in 1..=5 {
                let (g, n, d, held) = (group.clone(), syncs.clone(), done.clone(), &held);
                scope.spawn(move || {
                    g.sync_with(|| {
                        n.fetch_add(1, Ordering::SeqCst);
                        let _ = held.lock().unwrap().recv();
                        Ok(())
                    })
                    .unwrap();
                    d.send(i).unwrap();
                });
            }
            assert!(
                returned.recv_timeout(Duration::from_millis(200)).is_err(),
                "a caller returned while the only sync so far still ran"
            );
            assert_eq!(syncs.load(Ordering::SeqCst), 1);
            release.send(()).unwrap();
            assert_eq!(
                returned.recv().unwrap(),
                0,
                "the first caller's own sync covered it"
            );
            assert!(
                returned.recv_timeout(Duration::from_millis(200)).is_err(),
                "a caller returned on the sync that was running when it came"
            );
            drop(hold);
            let mut order: Vec<i32> = (0..5).map(|_| returned.recv().unwrap()).collect();
            order.sort();
            assert_eq!(order, [1, 2, 3, 4, 5]);
        });
        // The five waited for the first sync to end, then for one sync between them. (A caller
        // that came after that one began starts another: at most one each, never none.)
        let syncs = syncs.load(Ordering::SeqCst);
        assert!((2..=6).contains(&syncs), "{syncs} syncs");
        let rounds = group.rounds();
        assert_eq!((rounds.begun, rounds.ended), (syncs as u64, syncs as u64));
    }

    /// A sync that fails fails the commit it covered, with why; the next commit's sync is its own.
    #[test]
    fn a_sync_that_fails_fails_the_commits_it_covered() {
        let group = CommitGroup::new("/nonexistent-salsa-dir/salsa.db-wal".into());
        let e = group.sync().unwrap_err();
        assert!(
            e.to_string()
                .starts_with("syncing /nonexistent-salsa-dir/salsa.db-wal: "),
            "{e}"
        );
        group.sync_with(|| Ok(())).unwrap();
        // And again a failure: each caller hears of the round that covered it.
        let e = group
            .sync_with(|| Err(std::io::Error::other("the disk is gone")))
            .unwrap_err();
        assert!(e.to_string().ends_with("the disk is gone"), "{e}");
    }
}
