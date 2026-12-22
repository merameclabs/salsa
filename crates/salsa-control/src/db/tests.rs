//! What the seam promises the store's modules, on the store the run is on: SQLite, or (with
//! `SALSA_TEST_POSTGRES`, which `tools/pg-scratch run` sets) Postgres. Each test holds on both.

use std::path::Path;
use std::time::Duration;

use super::*;
use crate::store::Store;

/// A store, and its connection's own table `seam` (an integer key, text, a blob).
fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store
        .conn
        .execute_batch("CREATE TABLE seam (i INTEGER PRIMARY KEY, t TEXT, b BLOB)")
        .unwrap();
    (dir, store)
}

fn count(conn: &Connection) -> i64 {
    conn.query_row("SELECT count(*) FROM seam", [], |r| r.get(0))
        .unwrap()
}

/// A second connection to the store in `dir`, which waits `busy_ms` for the write lock.
fn second(dir: &Path, busy_ms: u64) -> Connection {
    let conn = Store::test_connection(dir);
    conn.busy_timeout(Duration::from_millis(busy_ms)).unwrap();
    conn
}

#[test]
fn values_of_every_class_go_in_and_come_back() {
    let (_dir, store) = store();
    let conn = &store.conn;
    let every: Vec<u8> = (0..=255).collect();
    let text = "héllo ' \" ? $1 \\ ; -- 日本";
    assert_eq!(
        conn.execute(
            "INSERT INTO seam (i, t, b) VALUES (?1, ?2, ?3), (?4, ?5, ?6), (?7, NULL, NULL)",
            params![
                i64::MIN,
                text,
                every,
                i64::MAX,
                String::new(),
                Vec::<u8>::new(),
                7u16
            ],
        )
        .unwrap(),
        3
    );
    let rows: Vec<(i64, Option<String>, Option<Vec<u8>>)> = conn
        .prepare_cached("SELECT i, t, b FROM seam ORDER BY i")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_>>()
        .unwrap();
    assert_eq!(
        rows,
        [
            (i64::MIN, Some(text.to_owned()), Some(every.clone())),
            (7, None, None),
            (i64::MAX, Some(String::new()), Some(Vec::new())),
        ]
    );
    // The narrower types: an integer as any integer or a boolean, a blob as an array of its size.
    let digest = [0xabu8; 32];
    conn.execute(
        "UPDATE seam SET b = ?1, t = ?3 WHERE i = ?2",
        params![digest, 7, None::<String>],
    )
    .unwrap();
    let (n, flag, back): (u32, bool, [u8; 32]) = conn
        .query_row("SELECT i, i = 7, b FROM seam WHERE i = ?1", [7], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap();
    assert_eq!((n, flag, back), (7, true, digest));
    // An aggregate of integers is an integer, and of no rows NULL.
    let (sum, none): (i64, Option<i64>) = conn
        .query_row(
            "SELECT (SELECT CAST(sum(i) AS INTEGER) FROM seam WHERE i IN (7, ?1)), \
               (SELECT max(i) FROM seam WHERE i = 8)",
            [3i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((sum, none), (7, None));

    // What isn't the type asked for is refused, by its column and class.
    let wrong = conn
        .query_row("SELECT t, i FROM seam WHERE i = ?1", [i64::MAX], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap_err();
    assert!(
        matches!(wrong, Error::InvalidColumnType(0, Type::Text)),
        "{wrong:?}"
    );
    let narrow = conn
        .query_row("SELECT i FROM seam WHERE i = ?1", [i64::MAX], |r| {
            r.get::<_, u16>(0)
        })
        .unwrap_err();
    assert!(
        matches!(narrow, Error::FromSqlConversionFailure(0, Type::Integer, _)),
        "{narrow:?}"
    );
    let short = conn
        .query_row("SELECT b FROM seam WHERE i = 7", [], |r| {
            r.get::<_, [u8; 16]>(0)
        })
        .unwrap_err();
    assert!(
        matches!(short, Error::FromSqlConversionFailure(0, Type::Blob, _)),
        "{short:?}"
    );
    assert!(matches!(
        conn.query_row("SELECT i FROM seam", [], |r| r.get::<_, i64>(3))
            .unwrap_err(),
        Error::InvalidColumnIndex(3)
    ));
    // A number SQL has no room for, a wrong count of parameters, and no row.
    assert!(matches!(
        conn.execute("DELETE FROM seam WHERE i = ?1", params![u64::MAX])
            .unwrap_err(),
        Error::ToSqlConversionFailure(_)
    ));
    assert!(matches!(
        conn.execute("DELETE FROM seam WHERE i = ?1", params![1, 2])
            .unwrap_err(),
        Error::InvalidParameterCount(2, 1)
    ));
    assert!(matches!(
        conn.query_row("SELECT i FROM seam WHERE i = 8", [], |r| r.get::<_, i64>(0)),
        Err(Error::QueryReturnedNoRows)
    ));
    assert_eq!(
        conn.query_row("SELECT i FROM seam WHERE i = 8", [], |r| r.get::<_, i64>(0))
            .optional()
            .unwrap(),
        None
    );
    assert!(
        conn.prepare("SELECT 1 FROM seam WHERE i = 7")
            .unwrap()
            .exists([])
            .unwrap()
    );
    // A value for a number the statement skips is taken, as SQLite takes it.
    let third: String = conn
        .query_row("SELECT ?3 || ?1", params!["a", vec![1u8], "c"], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(third, "ca");
    assert_eq!(count(conn), 3);
}

#[test]
fn the_dialect_means_the_same_on_both_stores() {
    let (_dir, store) = store();
    let conn = &store.conn;
    conn.execute_batch(
        "INSERT INTO seam (i, t, b) VALUES (1, 'b', x'00ff'), (2, 'B', zeroblob(3)), (3, 'a', NULL), \
           (4, 'é', NULL), (5, 'Z', NULL), (6, NULL, NULL), (7, 'É', NULL)",
    )
    .unwrap();
    let texts = |sql: &str| -> Vec<String> {
        conn.prepare(sql)
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap()
    };
    // Text sorts and compares by its bytes, whatever the database's collation (the throwaway
    // server's is ICU's en-US, which would put a before B): role_grants' roles.
    for role in ["b", "B", "a", "é", "Z"] {
        conn.execute(
            "INSERT OR IGNORE INTO role_grants (email, role, created_at) VALUES ('x@example.test', ?1, 1)",
            [role],
        )
        .unwrap();
    }
    assert_eq!(
        conn.execute(
            "INSERT OR IGNORE INTO role_grants (email, role, created_at) VALUES ('x@example.test', 'a', 2)",
            [],
        )
        .unwrap(),
        0,
        "INSERT OR IGNORE writes nothing over a row that is there"
    );
    assert_eq!(
        texts("SELECT role FROM role_grants ORDER BY role"),
        ["B", "Z", "a", "b", "é"]
    );
    assert_eq!(
        texts("SELECT role FROM role_grants WHERE role > 'Z' ORDER BY role DESC"),
        ["é", "b", "a"]
    );
    // LIKE takes ASCII letters of either case as the same, and no others.
    assert_eq!(
        texts("SELECT role FROM role_grants WHERE role LIKE 'b%' ORDER BY role"),
        ["B", "b"]
    );
    assert_eq!(
        texts("SELECT role FROM role_grants WHERE role LIKE 'É'"),
        Vec::<String>::new()
    );
    let like: Vec<String> = conn
        .prepare("SELECT role FROM role_grants WHERE role LIKE ?1 ESCAPE '\\' ORDER BY role")
        .unwrap()
        .query_map(["Z%"], |r| r.get(0))
        .unwrap()
        .collect::<Result<_>>()
        .unwrap();
    assert_eq!(like, ["Z"]);
    // A negative LIMIT is none; NULL-safe IS; the functions the seam spells.
    let limited = |limit: i64| -> Vec<i64> {
        conn.prepare_cached("SELECT i FROM seam ORDER BY i LIMIT ?1")
            .unwrap()
            .query_map([limit], |r| r.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap()
    };
    assert_eq!(limited(2), [1, 2]);
    assert_eq!(limited(-1).len(), 7);
    assert_eq!(limited(i64::MAX).len(), 7);
    let is = |t: Option<&str>| -> Vec<i64> {
        conn.prepare_cached("SELECT i FROM seam WHERE t IS ?1 ORDER BY i")
            .unwrap()
            .query_map([t], |r| r.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap()
    };
    assert_eq!((is(Some("a")), is(None)), (vec![3], vec![6]));
    let isnt: i64 = conn
        .query_row(
            "SELECT count(*) FROM seam WHERE t IS NOT ?1",
            [None::<String>],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(isnt, 6);
    let (hex, zeros, kind, absent, greatest, least, roles): (
        String,
        Vec<u8>,
        String,
        Option<String>,
        i64,
        i64,
        String,
    ) = conn
        .query_row(
            "SELECT (SELECT hex(b) FROM seam WHERE i = 1), (SELECT b FROM seam WHERE i = 2), \
               json_extract(?1, '$.detail.kind'), json_extract(?1, '$.detail.none'), \
               max(?2, 3), min(?2, 3), \
               (SELECT json_group_array(role) FROM (SELECT role FROM role_grants ORDER BY role))",
            params![r#"{"detail":{"kind":"terminal"}}"#, 9],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        (hex.as_str(), zeros, kind.as_str(), absent),
        ("00FF", vec![0, 0, 0], "terminal", None)
    );
    assert_eq!((greatest, least), (9, 3));
    assert_eq!(
        serde_json::from_str::<Vec<String>>(&roles).unwrap(),
        ["B", "Z", "a", "b", "é"]
    );
    let none: String = conn
        .query_row(
            "SELECT json_group_array(role) FROM role_grants WHERE role = 'nobody'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(none, "[]");
    // The rows of a statement are whole before the first is handed over: its closure may query.
    let doubled: Vec<i64> = conn
        .prepare_cached("SELECT i FROM seam WHERE i <= 2 ORDER BY i")
        .unwrap()
        .query_map([], |r| {
            let i: i64 = r.get(0)?;
            conn.query_row("SELECT ?1 * 2", [i], |r| r.get(0))
        })
        .unwrap()
        .collect::<Result<_>>()
        .unwrap();
    assert_eq!(doubled, [2, 4]);
    // More statements than a connection keeps: the oldest goes, and comes back when asked for.
    for i in 0..400 {
        let got: i64 = conn
            .prepare_cached(&format!("SELECT {i} + count(*) FROM seam"))
            .unwrap()
            .query_row([], |r| r.get(0))
            .unwrap();
        assert_eq!(got, i + 7);
    }
    let again: i64 = conn
        .prepare_cached("SELECT 0 + count(*) FROM seam")
        .unwrap()
        .query_row([], |r| r.get(0))
        .unwrap();
    assert_eq!(again, 7);
}

#[test]
fn a_statement_that_fails_leaves_its_transaction_usable() {
    let (dir, mut store) = store();
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    tx.execute("INSERT INTO seam (i, t) VALUES (1, 'one')", [])
        .unwrap();
    // A key that is there, a row that names no target, a NULL where none may be, a statement
    // that doesn't parse: each fails alone, with its kind.
    let unique = tx
        .execute("INSERT INTO seam (i, t) VALUES (1, 'again')", [])
        .unwrap_err();
    assert_eq!(unique.kind(), ErrorKind::Unique, "{unique}");
    let foreign = tx
        .execute(
            "INSERT INTO target_roles (target, role) VALUES ('nowhere', 'ops')",
            [],
        )
        .unwrap_err();
    assert_eq!(foreign.kind(), ErrorKind::ForeignKey, "{foreign}");
    let null = tx
        .execute(
            "INSERT INTO role_grants (email, role, created_at) VALUES ('a', NULL, 1)",
            [],
        )
        .unwrap_err();
    assert_eq!(null.kind(), ErrorKind::Constraint, "{null}");
    assert!(
        tx.execute("INSERT INTO no_such_table VALUES (1)", [])
            .is_err()
    );
    assert!(
        tx.query_row("SELECT nothing FROM seam", [], |r| r.get::<_, i64>(0))
            .is_err()
    );
    assert!(
        tx.execute_batch("INSERT INTO seam (i) VALUES (2); INSERT INTO seam (i) VALUES (1)")
            .is_err()
    );
    // What came before stands, and what comes after is written.
    tx.execute("INSERT INTO seam (i, t) VALUES (3, 'three')", [])
        .unwrap();
    let seen: Vec<i64> = tx
        .prepare("SELECT i FROM seam ORDER BY i")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_>>()
        .unwrap();
    // SQLite keeps the batch's first statement, which ran; Postgres runs a batch whole or not
    // at all. No module's batch counts on either.
    assert!(seen == [1, 2, 3] || seen == [1, 3], "{seen:?}");
    tx.commit().unwrap();
    assert_eq!(count(&second(dir.path(), 5000)), seen.len() as i64);

    // Dropped without a commit, a transaction leaves nothing; so does a rollback.
    let tx = store.conn.transaction().unwrap();
    tx.execute("INSERT INTO seam (i) VALUES (10)", []).unwrap();
    drop(tx);
    let tx = store.conn.unchecked_transaction().unwrap();
    tx.execute("INSERT INTO seam (i) VALUES (11)", []).unwrap();
    tx.rollback().unwrap();
    assert_eq!(count(&store.conn), seen.len() as i64);
    // And the connection takes the next transaction.
    let tx = store.conn.transaction().unwrap();
    tx.execute("INSERT INTO seam (i) VALUES (12)", []).unwrap();
    tx.commit().unwrap();
    assert_eq!(count(&store.conn), seen.len() as i64 + 1);
}

/// A whole transaction (`Transaction::whole`) writes as any other, deferred or immediate; and a
/// statement that fails in one fails it on Postgres, where its statements run without a
/// savepoint each: the next is refused and the commit fails, with nothing written. SQLite's is
/// as any other transaction.
#[test]
fn a_whole_transaction_writes_and_on_postgres_a_failure_ends_it() {
    let (dir, mut store) = store();
    for behavior in [
        TransactionBehavior::Deferred,
        TransactionBehavior::Immediate,
    ] {
        let tx = store
            .conn
            .transaction_with_behavior(behavior)
            .unwrap()
            .whole();
        tx.execute("INSERT INTO seam (i, t) VALUES (1, 'x')", [])
            .unwrap();
        assert_eq!(count(&tx), 1);
        tx.execute_batch("UPDATE seam SET t = 'y'").unwrap();
        tx.commit().unwrap();
        assert_eq!(count(&second(dir.path(), 5000)), 1);
        store.conn.execute("DELETE FROM seam", []).unwrap();
    }
    let backend = store.conn.backend();
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap()
        .whole();
    tx.execute("INSERT INTO seam (i) VALUES (1)", []).unwrap();
    let unique = tx
        .execute("INSERT INTO seam (i) VALUES (1)", [])
        .unwrap_err();
    assert_eq!(unique.kind(), ErrorKind::Unique, "{unique}");
    match backend {
        Backend::Postgres => {
            assert!(tx.execute("INSERT INTO seam (i) VALUES (2)", []).is_err());
            assert!(tx.commit().is_err());
            assert_eq!(count(&store.conn), 0);
        }
        Backend::Sqlite => {
            tx.execute("INSERT INTO seam (i) VALUES (2)", []).unwrap();
            tx.commit().unwrap();
            assert_eq!(count(&store.conn), 2);
        }
    }
    // The next transaction is as any other: a failed statement leaves it usable.
    store.conn.execute("DELETE FROM seam", []).unwrap();
    let tx = store.conn.transaction().unwrap();
    tx.execute("INSERT INTO seam (i) VALUES (1)", []).unwrap();
    assert!(tx.execute("INSERT INTO seam (i) VALUES (1)", []).is_err());
    tx.execute("INSERT INTO seam (i) VALUES (2)", []).unwrap();
    tx.commit().unwrap();
    assert_eq!(count(&store.conn), 2);
}

/// A statement planned for its values (`prepare_for_values`) answers as any other does, alone or
/// in a transaction, and after one that fails. On Postgres each run is planned for its values,
/// past the sixth, where a kept statement's plan is made once for any; and the connection's next
/// statement is planned as before.
#[test]
fn a_statement_planned_for_its_values_is_planned_for_each_run() {
    let (_dir, mut store) = store();
    store
        .conn
        .execute("INSERT INTO seam (i, t) VALUES (1, 'v1'), (2, 'v2')", [])
        .unwrap();
    let by_text = |conn: &Connection, t: &str| -> Vec<i64> {
        conn.prepare_for_values("SELECT i FROM seam WHERE t = ?1")
            .unwrap()
            .query_map(params![t], |r| r.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap()
    };
    for _ in 0..8 {
        assert_eq!(by_text(&store.conn, "v2"), [2]);
    }
    {
        let tx = store.conn.transaction().unwrap();
        assert!(
            tx.prepare_for_values("SELECT i / ?1 FROM seam")
                .unwrap()
                .query_map(params![0], |r| r.get::<_, i64>(0))
                .and_then(|rows| rows.collect::<Result<Vec<_>>>())
                .is_err_and(|e| e.to_string().contains("division by zero"))
                || tx.backend() == Backend::Sqlite
        );
        assert_eq!(by_text(&tx, "v1"), [1]);
        tx.execute("INSERT INTO seam (i, t) VALUES (3, 'v1')", [])
            .unwrap();
        tx.commit().unwrap();
    }
    assert_eq!(by_text(&store.conn, "v1"), [1, 3]);
    if store.backend() == Backend::Sqlite {
        return;
    }
    // How the server planned each run of a statement: (for any values, for each run's).
    let planned = |conn: &Connection, sql: &str, for_values: bool| -> (i64, i64) {
        for n in 0..8 {
            match for_values {
                true => conn.prepare_for_values(sql),
                false => conn.prepare(sql),
            }
            .unwrap()
            .query_map(params![format!("v{n}")], |r| r.get::<_, i64>(0))
            .unwrap()
            .for_each(drop);
        }
        conn.query_row(
            "SELECT generic_plans, custom_plans FROM pg_prepared_statements \
             WHERE statement = ?1",
            params![sql.replace("?1", "$1")],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    };
    assert_eq!(
        planned(
            &store.conn,
            "SELECT i FROM seam WHERE t = ?1 OR i = 0",
            true
        ),
        (0, 8)
    );
    assert_eq!(
        store
            .conn
            .query_row("SHOW plan_cache_mode", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "auto"
    );
    // What it spares one: a statement kept by its text alone is planned for any values from its
    // sixth run.
    assert_eq!(
        planned(
            &store.conn,
            "SELECT i FROM seam WHERE t = ?1 OR i = 1",
            false
        ),
        (3, 5)
    );
}

#[test]
fn one_writer_at_a_time_and_readers_beside_it() {
    let (dir, mut store) = store();
    let other = second(dir.path(), 50);
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    tx.execute("INSERT INTO seam (i) VALUES (1)", []).unwrap();
    // The other connection reads what is committed, and no write of any shape gets in: each
    // waits its busy timeout and fails busy, with nothing written.
    assert_eq!(count(&other), 0);
    let refused = [
        other
            .execute("INSERT INTO seam (i) VALUES (2)", [])
            .map(|_| ()),
        other.execute_batch("INSERT INTO seam (i) VALUES (2)"),
        other
            .query_row("INSERT INTO seam (i) VALUES (2) RETURNING i", [], |r| {
                r.get::<_, i64>(0)
            })
            .map(|_| ()),
        other.execute_batch("BEGIN IMMEDIATE"),
    ];
    for e in refused {
        let e = e.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Busy, "{e}");
        assert!(crate::store::is_busy(
            &anyhow::Error::new(e).context("writing")
        ));
    }
    assert_eq!(count(&other), 0);
    tx.commit().unwrap();
    // The lock is free again, and the refused connection is as good as before.
    assert_eq!(count(&other), 1);
    other
        .execute("INSERT INTO seam (i) VALUES (2)", [])
        .unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    other
        .execute("INSERT INTO seam (i) VALUES (3)", [])
        .unwrap();
    // …and now it is the first connection that waits, for a write outside any transaction too.
    store.conn.busy_timeout(Duration::from_millis(50)).unwrap();
    let e = store
        .conn
        .execute("INSERT INTO seam (i) VALUES (4)", [])
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Busy, "{e}");
    other.execute_batch("COMMIT").unwrap();
    store
        .conn
        .execute("INSERT INTO seam (i) VALUES (4)", [])
        .unwrap();
    assert_eq!(count(&store.conn), 4);
}

/// A write its row's lock makes safe: on Postgres it takes
/// no writer lock, alone ([`Connection::execute_unlocked`]) or in an unlocked transaction, so it
/// goes on while another holds the lock; on SQLite, which lets one writer in, it waits as any write
/// does. On both, a write of a row another holds waits for it, and is then made of what it left.
#[test]
fn an_unlocked_write_waits_only_for_the_row_it_writes() {
    let (dir, mut store) = store();
    let other = second(dir.path(), 50);
    let backend = store.conn.backend();
    let add = "INSERT INTO seam (i, t) VALUES (?1, ?2) \
               ON CONFLICT (i) DO UPDATE SET t = seam.t || excluded.t";
    // Another holds the writer lock.
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    tx.execute("INSERT INTO seam (i, t) VALUES (1, 'a')", [])
        .unwrap();
    let alone = other.execute_unlocked(add, params![2, "a"]);
    let in_one = other
        .begin(TransactionBehavior::Unlocked)
        .and_then(|()| other.execute(add, params![3, "a"]))
        .and_then(|_| other.end(true));
    match backend {
        Backend::Postgres => {
            assert_eq!(alone.unwrap(), 1);
            in_one.unwrap();
            assert_eq!(count(&other), 2);
        }
        Backend::Sqlite => {
            for e in [alone.map(|_| ()), in_one] {
                assert_eq!(e.unwrap_err().kind(), ErrorKind::Busy);
            }
            assert_eq!(count(&other), 0);
        }
    }
    tx.commit().unwrap();
    other.execute_unlocked(add, params![2, "a"]).unwrap();
    // A row another unlocked transaction holds: its write waits, and is then made of the row as
    // that one left it.
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Unlocked)
        .unwrap()
        .whole();
    tx.execute(add, params![2, "b"]).unwrap();
    let path = dir.path().to_owned();
    let waits = std::thread::spawn(move || {
        second(&path, 5000)
            .execute_unlocked(add, params![2, "c"])
            .unwrap()
    });
    std::thread::sleep(Duration::from_millis(200));
    tx.commit().unwrap();
    assert_eq!(waits.join().unwrap(), 1);
    let t: String = store
        .conn
        .query_row("SELECT t FROM seam WHERE i = 2", [], |r| r.get(0))
        .unwrap();
    // On SQLite the first `a` waited out the lock above, and only the second went in.
    assert_eq!(
        t,
        match backend {
            Backend::Postgres => "aabc",
            Backend::Sqlite => "abc",
        }
    );
}

/// A SQLite connection that joins its file's commit
/// group commits with no sync of its own (`synchronous = NORMAL`), and `settle` waits for the
/// group's sync of the log: once for what it changed since it last settled, and not at all when
/// it changed nothing. Another file's group is refused. Postgres has no group to join.
#[test]
fn a_connection_in_a_commit_group_settles_what_it_changed() {
    let (_dir, mut store) = store();
    let Some(group) = store.conn.commit_group() else {
        assert_eq!(store.conn.backend(), Backend::Postgres);
        store.conn.settle().unwrap();
        return;
    };
    let synchronous = |conn: &Connection| -> i64 {
        conn.query_row("PRAGMA synchronous", [], |r| r.get(0))
            .unwrap()
    };
    const FULL: i64 = 2;
    const NORMAL: i64 = 1;
    assert_eq!(synchronous(&store.conn), FULL);
    store.conn.settle().unwrap();
    store.conn.join(&group).unwrap();
    assert_eq!(synchronous(&store.conn), NORMAL);
    store.conn.settle().unwrap();
    assert_eq!(group.syncs(), 0, "nothing was changed");
    store
        .conn
        .execute("INSERT INTO seam (i) VALUES (1)", [])
        .unwrap();
    store.conn.settle().unwrap();
    assert_eq!(group.syncs(), 1);
    // A read changes nothing, and what is settled isn't synced again.
    assert_eq!(count(&store.conn), 1);
    store.conn.settle().unwrap();
    assert_eq!(group.syncs(), 1);
    // A transaction's commits are one change to settle.
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    tx.execute("INSERT INTO seam (i) VALUES (2), (3)", [])
        .unwrap();
    tx.commit().unwrap();
    store.conn.settle().unwrap();
    assert_eq!(group.syncs(), 2);

    let (_other_dir, mut other) = self::store();
    let e = other.conn.join(&group).unwrap_err();
    assert!(e.to_string().ends_with("is another file's"), "{e}");
    assert_eq!(synchronous(&other.conn), FULL);
}

#[test]
fn a_deferred_transaction_reads_one_snapshot() {
    let (dir, mut store) = store();
    let other = second(dir.path(), 5000);
    other
        .execute("INSERT INTO seam (i) VALUES (1)", [])
        .unwrap();
    let tx = store.conn.transaction().unwrap();
    assert_eq!(count(&tx), 1);
    // A deferred transaction holds no write lock: the other connection writes beside it…
    other
        .execute("INSERT INTO seam (i) VALUES (2)", [])
        .unwrap();
    assert_eq!(count(&other), 2);
    // …and it goes on reading what it first saw.
    assert_eq!(count(&tx), 1);
    drop(tx);
    assert_eq!(count(&store.conn), 2);
    // Its own write takes the lock, and is there when it commits.
    let tx = store.conn.transaction().unwrap();
    tx.execute("INSERT INTO seam (i) VALUES (3)", []).unwrap();
    assert_eq!(count(&tx), 3);
    assert_eq!(count(&other), 2);
    tx.commit().unwrap();
    assert_eq!(count(&other), 3);
}

#[test]
fn a_read_only_connection_refuses_a_write() {
    let (dir, store) = store();
    store
        .conn
        .execute("INSERT INTO seam (i) VALUES (1)", [])
        .unwrap();
    let reader = Store::open_read_only(dir.path()).unwrap().unwrap();
    assert_eq!(count(&reader.conn), 1);
    for e in [
        reader
            .conn
            .execute("INSERT INTO seam (i) VALUES (2)", [])
            .map(|_| ()),
        reader.conn.execute_batch("DELETE FROM seam"),
    ] {
        let e = e.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::ReadOnly, "{e}");
    }
    assert_eq!(count(&store.conn), 1);
    // A directory with no store in it is none, and nothing is made there.
    let nowhere = dir.path().join("nowhere");
    assert!(Store::open_read_only(&nowhere).unwrap().is_none());
    assert!(!nowhere.exists());
}

/// The run's Postgres, when it is on one.
fn postgres() -> Option<String> {
    crate::store::test_postgres()
}

#[test]
fn the_tests_stores_are_on_the_store_the_run_names() {
    let (dir, store) = store();
    match postgres() {
        // No file is made for a store on Postgres.
        Some(_) => {
            assert_eq!(store.backend(), Backend::Postgres);
            assert!(!dir.path().join(crate::store::DB_FILE).exists());
        }
        None => {
            assert_eq!(store.backend(), Backend::Sqlite);
            assert!(dir.path().join(crate::store::DB_FILE).is_file());
        }
    }
}

/// On a run with Postgres (`tools/pg-scratch run`, whose server has a role that logs in with
/// SCRAM-SHA-256): the client logs in with a password, and each refusal says what was refused.
/// A run on SQLite has no server to ask.
#[test]
fn a_password_login_is_scram_and_a_refusal_says_why() {
    let (Some(url), Ok(scram)) = (postgres(), std::env::var("SALSA_TEST_POSTGRES_SCRAM")) else {
        return;
    };
    let open =
        |url: &str| Connection::open_postgres(url, None, None, None, false, Duration::from_secs(1));
    let conn = open(&scram).unwrap();
    let who: String = conn
        .query_row("SELECT current_user", [], |r| r.get(0))
        .unwrap();
    assert_eq!(who, "scram");
    // The wrong password, none, a role and a database that don't exist, a server that isn't there.
    let refused = |url: String| match open(&url) {
        Err(Error::Connection(message)) => message,
        Err(other) => panic!("{url}: {other:?}"),
        Ok(_) => panic!("{url}: connected"),
    };
    let wrong = refused(scram.replace("scram-secret", "wrong"));
    assert!(wrong.contains("password authentication failed"), "{wrong}");
    assert!(!wrong.contains("wrong"), "{wrong}");
    let none = refused(scram.replace(":scram-secret", ""));
    assert!(none.contains("asks scram for a password"), "{none}");
    let nobody = refused(url.replace("//salsa@", "//nobody@"));
    assert!(nobody.contains("nobody"), "{nobody}");
    let nowhere = refused(format!("{}_none", url));
    assert!(nowhere.contains("does not exist"), "{nowhere}");
    let gone = refused("postgres://salsa@%2Fnonexistent%2Fpg/salsa".to_owned());
    assert!(gone.contains("/nonexistent/pg/.s.PGSQL.5432"), "{gone}");
    assert!(matches!(open("mysql://x"), Err(Error::Connection(m)) if m.contains("postgres://")));
    // The store's name in an error never holds the password.
    assert!(!Connection::postgres_label(&scram, None).contains("scram-secret"));
}

/// Postgres over TLS, on a run with Postgres (`tools/pg-scratch run --tls`, whose server also
/// listens on TCP with TLS, its certificate for `localhost` signed by a CA of its own): the
/// client logs in over TLS with the server's certificate verified, its SCRAM login bound to the
/// channel (`SCRAM-SHA-256-PLUS`), and refuses the same server by another of its names.
#[test]
fn a_login_over_tls_is_verified_and_bound_to_the_channel() {
    let (Some(_), Ok(url), Ok(ca)) = (
        postgres(),
        std::env::var("SALSA_TEST_POSTGRES_TLS"),
        std::env::var("SALSA_TEST_POSTGRES_CA"),
    ) else {
        return;
    };
    let ca = PostgresCa::read(Path::new(&ca)).unwrap();
    let open = |url: &str| {
        Connection::open_postgres(url, None, Some(&ca), None, false, Duration::from_secs(1))
    };
    let conn = open(&url).unwrap();
    let (who, ssl): (String, i64) = conn
        .query_row(
            "SELECT current_user, CASE WHEN ssl THEN 1 ELSE 0 END FROM pg_stat_ssl \
             WHERE pid = pg_backend_pid()",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((who.as_str(), ssl), ("scram", 1));
    assert!(
        conn.channel_bound(),
        "the login wasn't bound to the channel"
    );
    // sslmode=require with ca_file is verified as verify-full is.
    let require = url.replace("verify-full", "require");
    assert!(open(&require).unwrap().channel_bound());
    // The same server, by its address: its certificate names localhost alone.
    let by_address = url.replace("@localhost:", "@127.0.0.1:");
    match open(&by_address) {
        Err(Error::Connection(why)) => assert!(
            why.contains("its certificate is for another host name (localhost), not 127.0.0.1"),
            "{why}"
        ),
        Err(other) => panic!("{other:?}"),
        Ok(_) => panic!("connected to {by_address}"),
    }
}

/// On a run with Postgres: a connection that ends (the server ended it, or went away) fails as a
/// connection and not as a statement, and stays failed: nothing is sent on it again, its
/// transaction wrote nothing, and its writer lock is free. (Coming back when the store does is
/// the server's part, not the seam's.) A SQLite file has no connection to lose.
#[test]
fn a_connection_that_ends_fails_as_one_and_stays_failed() {
    if postgres().is_none() {
        return;
    }
    let (dir, mut store) = store();
    let other = second(dir.path(), 5000);
    let pid: i64 = store
        .conn
        .query_row("SELECT pg_backend_pid()", [], |r| r.get(0))
        .unwrap();
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    tx.execute("INSERT INTO seam (i) VALUES (1)", []).unwrap();
    let ended: bool = other
        .query_row("SELECT pg_terminate_backend(?1)", [pid], |r| r.get(0))
        .unwrap();
    assert!(ended);
    let e = tx
        .execute("INSERT INTO seam (i) VALUES (2)", [])
        .unwrap_err();
    assert!(matches!(e, Error::Connection(_)), "{e:?}");
    let e = tx.commit().unwrap_err();
    assert!(matches!(e, Error::Connection(_)), "{e:?}");
    for _ in 0..2 {
        let e = store
            .conn
            .query_row("SELECT 1", [], |r| r.get::<_, i64>(0))
            .unwrap_err();
        assert!(
            matches!(&e, Error::Connection(m) if m.contains("is lost")),
            "{e:?}"
        );
    }
    assert!(store.conn.execute_batch("DELETE FROM seam").is_err());
    assert!(store.conn.transaction().is_err());
    // The other connection writes at once: the lost one's lock went with it, and its row.
    other
        .execute("INSERT INTO seam (i) VALUES (3)", [])
        .unwrap();
    assert_eq!(count(&other), 1);
}
