//! How this process opens a store that an older salsa made, whose schema isn't this one's yet:
//!
//! - **To read** ([`to_read`]: the lists): the store is left as it is, at its version. What is read
//!   is a copy of it in memory, brought to this schema ([`Store::open_to_read`]). A store at this
//!   schema is read where it is, with no copy.
//! - **To write** ([`to_write`], and `salsa serve`'s start, [`keep_before_move`]): the store moves to
//!   this schema, and first a backup of it as it was is kept in the state directory, in
//!   [`KEPT`]: the way back when the newer salsa misbehaves (the operator's guide, "Going back").
//!   The last one alone. It leaves the recordings out, which no move touches. When it can't be kept
//!   (a full disk), the store doesn't move.
//!
//! A store on Postgres has its own backups: a list there refuses an older one, and a move keeps
//! no copy, and says so ([`Store::moved`]). Of several nodes on one SQLite file, the one that moves it keeps the backup, in its own
//! state directory, with its own keys.

use std::os::unix::fs::DirBuilderExt as _;
use std::path::Path;

use anyhow::{Context, Result};
use salsa_control::store::{self, SCHEMA_VERSION, Store};

/// The state directory's directory of the backup kept before the store last moved.
const KEPT: &str = "before-update";

/// Opens `state`'s store to read it, moving nothing: an empty one is made when there is none, as a
/// command that writes makes it.
pub fn to_read(state: &Path) -> Result<Store> {
    match Store::open_to_read(state)? {
        Some(store) => Ok(store),
        None => Store::open(state),
    }
}

/// Opens `state`'s store to write to it. An older one moves to this schema, a backup kept first:
/// when it can't be, nothing is changed.
pub fn to_write(state: &Path) -> Result<Store> {
    keep_before_move(state, |said| eprintln!("salsa: {said}"))?;
    let store = Store::open(state)?;
    if let Some(moved) = store.moved() {
        eprintln!("salsa: {moved}");
    }
    Ok(store)
}

/// Keeps a backup of `state`'s store when opening it to write is about to move it to this schema.
/// `say` is told so before it (a large store's takes a while, and nothing answers meanwhile), how
/// far it is every few seconds, and where it is after it; nothing when the store doesn't move.
pub fn keep_before_move(state: &Path, say: impl Fn(String)) -> Result<()> {
    let Some((file, version)) = store::older_file(state)? else {
        return Ok(());
    };
    say(format!(
        "keeping a backup of the store ({} MB) at schema version {version} before it moves",
        std::fs::metadata(&file).map_or(0, |m| m.len().div_ceil(1_000_000))
    ));
    let began = std::time::Instant::now();
    let dir = state.join(KEPT);
    let kept = dir.join(format!("schema-{version}.tar"));
    keep(state, &dir, &kept, &say).with_context(|| {
        format!(
            "the store is as it was, at schema version {version}: this salsa moves it to \
             {SCHEMA_VERSION}, and first keeps a backup of it in {}, which failed",
            dir.display()
        )
    })?;
    say(format!(
        "the store moves from schema version {version} to {SCHEMA_VERSION}. As it was, without the \
         recordings, it is kept in {} (the operator's guide, \"Going back\"); keeping it took {} ms",
        kept.display(),
        began.elapsed().as_millis()
    ));
    Ok(())
}

fn keep(state: &Path, dir: &Path, kept: &Path, say: &dyn Fn(String)) -> Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    // Written beside the last one until it is whole and synced (a full disk leaves that one). What a process killed half way left goes first.
    let new = dir.join(format!(".{}.new", std::process::id()));
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let stem = path.file_name().unwrap_or_default().to_string_lossy();
        let pid = stem
            .strip_prefix('.')
            .and_then(|n| n.strip_suffix(".new"))
            .map(str::to_owned);
        if let Some(pid) = pid
            && (path == new || !Path::new("/proc").join(pid).exists())
        {
            std::fs::remove_file(path)?;
        }
    }
    crate::backup::keep(state, &new, say)?;
    #[cfg(test)]
    reached("unnamed");
    std::fs::rename(&new, kept)?;
    std::fs::File::open(dir)?.sync_all()?;
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path != kept && path.extension().is_some_and(|e| e == "tar") {
            std::fs::remove_file(path)?;
        }
    }
    Ok(())
}

/// Where a test's process kills itself (`SALSA_TEST_KILL_AT`), as `kill -9` would.
#[cfg(test)]
pub(crate) fn reached(point: &str) {
    if std::env::var("SALSA_TEST_KILL_AT").is_ok_and(|at| at == point) {
        let _ = nix::sys::signal::kill(nix::unistd::Pid::this(), nix::sys::signal::Signal::SIGKILL);
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt as _;
    use std::path::PathBuf;

    use salsa_control::db::Connection;

    use super::*;

    /// A state directory in `at` whose store is at the schema version before this one, its last
    /// row in the write-ahead log alone, as a server killed at work leaves it: the file without its
    /// log lacks that row.
    fn older(at: &Path) -> PathBuf {
        let made = at.join("made");
        drop(Store::open(&made).unwrap());
        let db = made.join("salsa.db");
        let conn = Connection::open_beside(&db).unwrap();
        conn.execute_batch(&format!(
            "PRAGMA wal_autocheckpoint = 0; CREATE TABLE of_test (said TEXT, filler BLOB); \
             INSERT INTO of_test VALUES ('in the file', randomblob(3000000)); \
             PRAGMA user_version = {}; PRAGMA wal_checkpoint(TRUNCATE); \
             INSERT INTO of_test VALUES ('in the log', NULL);",
            SCHEMA_VERSION - 1
        ))
        .unwrap();
        let state = at.join("state");
        std::fs::create_dir(&state).unwrap();
        std::fs::copy(&db, state.join("salsa.db")).unwrap();
        assert_eq!(rows(&state.join("salsa.db")), ["in the file"]);
        std::fs::remove_file(state.join("salsa.db")).unwrap();
        for file in ["salsa.db", "salsa.db-wal"] {
            std::fs::copy(made.join(file), state.join(file)).unwrap();
        }
        assert!(std::fs::metadata(state.join("salsa.db-wal")).unwrap().len() > 0);
        state
    }

    fn rows(db: &Path) -> Vec<String> {
        let conn = Connection::open_beside(db).unwrap();
        let whole: String = conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(whole, "ok");
        let mut said = conn
            .prepare("SELECT said FROM of_test ORDER BY rowid")
            .unwrap();
        let said = said.query_map([], |r| r.get(0)).unwrap();
        said.map(|r| r.unwrap()).collect()
    }

    fn kept_in(state: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(state.join(KEPT))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// The backup kept in `state` is alone there, whole, and the store as it was, the write-ahead
    /// log's row too.
    fn is_kept(state: &Path, back: &Path) {
        let name = format!("schema-{}.tar", SCHEMA_VERSION - 1);
        assert_eq!(kept_in(state), [name.as_str()]);
        crate::backup::restore(back, Some(&state.join(KEPT).join(name))).unwrap();
        let db = back.join("salsa.db");
        assert_eq!(store::file_version(&db).unwrap(), SCHEMA_VERSION - 1);
        assert_eq!(rows(&db), ["in the file", "in the log"]);
    }

    #[test]
    fn the_backup_kept_holds_what_only_the_log_had() {
        let at = tempfile::tempdir().unwrap();
        let state = older(at.path());
        // Straight from the file: held, not copied first.
        let held = store::hold(&state.join("salsa.db")).unwrap().unwrap();
        // What a plain copy of the file has, while it is held.
        let plain = at.path().join("plain.db");
        std::io::copy(&mut &held.file, &mut std::fs::File::create(&plain).unwrap()).unwrap();
        assert_eq!(rows(&plain), ["in the file", "in the log"]);
        drop(held);
        // And from the store as the killed server left it.
        let again = at.path().join("again");
        std::fs::create_dir(&again).unwrap();
        let state = older(&again);
        keep_before_move(&state, |_| {}).unwrap();
        is_kept(&state, &again.join("back"));
    }

    /// While a store is held nobody reads or writes it, and once it is let go they do; one that
    /// another has open isn't held (its writes would wait), and its backup is whole all the same.
    #[test]
    fn a_store_another_has_open_is_copied_and_never_locked() {
        let at = tempfile::tempdir().unwrap();
        let state = older(at.path());
        let db = state.join("salsa.db");
        let write = |conn: &Connection| {
            conn.busy_timeout(std::time::Duration::ZERO).unwrap();
            conn.execute("UPDATE of_test SET said = said", [])
        };
        let held = store::hold(&db).unwrap().unwrap();
        let other = Connection::open_beside(&db).unwrap();
        write(&other).unwrap_err();
        // One that waits gets its turn when the store is let go.
        let waits = std::thread::spawn({
            let db = db.clone();
            move || {
                let conn = Connection::open_beside(&db).unwrap();
                conn.busy_timeout(std::time::Duration::from_secs(30))
                    .unwrap();
                conn.execute("UPDATE of_test SET said = said", []).unwrap()
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!waits.is_finished());
        drop(held);
        assert_eq!(waits.join().unwrap(), 2);
        write(&other).unwrap();
        assert!(store::hold(&db).unwrap().is_none());
        write(&other).unwrap();
        keep_before_move(&state, |_| {}).unwrap();
        write(&other).unwrap();
        drop(other);
        is_kept(&state, &at.path().join("back"));
    }

    /// Both ways say how far they are while they copy, the size growing: straight from the file, and
    /// through SQLite's copy of a store that another has open.
    #[test]
    fn a_backup_says_how_far_it_is_on_both_ways() {
        let at = tempfile::tempdir().unwrap();
        let state = older(at.path());
        let db = state.join("salsa.db");
        let other = Connection::open_beside(&db).unwrap();
        other
            .execute_batch(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 60) \
                 INSERT INTO of_test SELECT 'more', randomblob(1000000) FROM n; \
                 PRAGMA wal_checkpoint(TRUNCATE);",
            )
            .unwrap();
        // The sizes said between none and all of it, by the line's words.
        let part_way = |after: &str| {
            let said = std::cell::RefCell::new(Vec::new());
            keep_before_move(&state, |line| said.borrow_mut().push(line)).unwrap();
            let said = said.into_inner();
            let sizes: Vec<u64> = said
                .iter()
                .filter_map(|line| line.strip_prefix("the backup of the store: "))
                .filter_map(|line| line.strip_suffix(after))
                .filter_map(|line| {
                    let (done, size) = line.trim_start_matches("about ").split_once(" of ")?;
                    let (done, size): (u64, u64) = (done.parse().ok()?, size.parse().ok()?);
                    (done > 0 && done < size).then_some(done)
                })
                .collect();
            assert!(sizes.is_sorted(), "{said:?}");
            assert!(sizes.first() < sizes.last(), "{said:?}");
        };
        part_way(
            " MB copied, the first of two times, as another node or command has the store open",
        );
        drop(other);
        part_way(" MB copied");
    }

    /// Killed in the copy, before the sync and before the rename: no backup counts as kept, the
    /// store is as it was, and the next start keeps a whole one and clears what was left.
    #[test]
    fn a_start_killed_in_the_backup_leaves_none_that_counts() {
        const NAME: &str = "opened::tests::a_start_killed_in_the_backup_leaves_none_that_counts";
        if let Some(state) = std::env::var_os("SALSA_TEST_KILL_STATE") {
            keep_before_move(Path::new(&state), |_| {}).unwrap();
            return;
        }
        for point in ["copying", "unsynced", "unnamed"] {
            let at = tempfile::tempdir().unwrap();
            let state = older(at.path());
            let died = std::process::Command::new(std::env::current_exe().unwrap())
                .args([NAME, "--exact", "--nocapture"])
                .env("SALSA_TEST_KILL_AT", point)
                .env("SALSA_TEST_KILL_STATE", &state)
                .output()
                .unwrap();
            assert_eq!(died.status.signal(), Some(9), "{point}: {died:?}");
            let left = kept_in(&state);
            assert!(
                left.len() == 1 && left[0].starts_with('.') && left[0].ends_with(".new"),
                "{point}: {left:?}"
            );
            if point == "copying" {
                // Cut short, it isn't taken for a backup either.
                let half = state.join(KEPT).join(&left[0]);
                crate::backup::restore(&at.path().join("half"), Some(&half)).unwrap_err();
            }
            assert_eq!(
                store::file_version(&state.join("salsa.db")).unwrap(),
                SCHEMA_VERSION - 1
            );
            keep_before_move(&state, |_| {}).unwrap();
            is_kept(&state, &at.path().join("back"));
        }
    }
}
