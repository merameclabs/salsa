//! The bound on refused tries: ten failed tries in a row are two
//! entries, not ten, and the runs counted at once are bounded too. And the queue holds what it
//! couldn't write while the store was away, and writes it, in order, when it is back.

use std::sync::Arc;

use serde_json::json;

use super::*;

fn start() -> (Arc<Audit>, Db, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open_in(dir.path().to_path_buf()).unwrap();
    let events = Arc::new(crate::events::Events::on(db.clone()));
    (Audit::start(db.clone(), events), db, dir)
}

fn login(address: &str, reason: &str) -> Attempt {
    Attempt {
        kind: Refused::Login("passkey"),
        actor: ANONYMOUS.to_owned(),
        address: address.to_owned(),
        reason: reason.to_owned(),
    }
}

/// Each entry's actor, action, subject and detail, oldest first.
async fn entries(db: &Db) -> Vec<(String, String, String, serde_json::Value)> {
    db.run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .map(|e| (e.actor, e.action, e.subject, e.detail))
        .collect()
}

fn failed(address: &str, reason: &str, tries: u64) -> (String, String, String, serde_json::Value) {
    (
        ANONYMOUS.to_owned(),
        "login.failed".to_owned(),
        address.to_owned(),
        json!({"method": "passkey", "address": address, "reason": reason, "tries": tries}),
    )
}

#[tokio::test(start_paused = true)]
async fn ten_failed_tries_in_a_row_are_two_entries() {
    let (audit, db, _dir) = start();
    for _ in 0..10 {
        audit.refused(login("192.0.2.1", "an unknown passkey"));
    }
    // Another address, and another reason, are runs of their own.
    audit.refused(login("192.0.2.2", "an unknown passkey"));
    audit.refused(login("192.0.2.1", "no such sign-in in progress"));
    audit.written().await;
    assert_eq!(
        entries(&db).await,
        [
            failed("192.0.2.1", "an unknown passkey", 1),
            failed("192.0.2.2", "an unknown passkey", 1),
            failed("192.0.2.1", "no such sign-in in progress", 1),
        ]
    );

    // The window ends: the other nine are one entry; the runs of one try write nothing more.
    tokio::time::sleep(RUN_WINDOW + std::time::Duration::from_secs(1)).await;
    audit.written().await;
    let all = entries(&db).await;
    assert_eq!(all.len(), 4, "{all:?}");
    assert_eq!(all[3], failed("192.0.2.1", "an unknown passkey", 9));

    // A try after the window starts a new run, written at once.
    audit.refused(login("192.0.2.1", "an unknown passkey"));
    audit.written().await;
    assert_eq!(
        entries(&db).await[4],
        failed("192.0.2.1", "an unknown passkey", 1)
    );
    assert!(db.run(|s| s.audit_verify()).await.unwrap().is_ok());
}

#[tokio::test(start_paused = true)]
async fn the_runs_counted_at_once_are_bounded() {
    let (audit, db, _dir) = start();
    for n in 0..MAX_RUNS {
        audit.refused(login(&format!("10.0.{}.{}", n / 256, n % 256), "r"));
    }
    // Past the bound, every new address joins one run, from anywhere.
    for n in 0..20 {
        audit.refused(login(&format!("10.9.0.{n}"), "r"));
    }
    // A run already counted keeps counting.
    audit.refused(login("10.0.0.0", "r"));
    audit.written().await;
    let all = entries(&db).await;
    assert_eq!(all.len(), MAX_RUNS + 1);
    assert_eq!(all[MAX_RUNS], failed("*", "many", 1));
    // Shutdown writes the counts not yet written.
    audit
        .shutdown(Instant::now() + std::time::Duration::from_secs(5))
        .await;
    let all = entries(&db).await;
    assert_eq!(all.len(), MAX_RUNS + 3, "{:?}", &all[MAX_RUNS..]);
    let tail = &all[MAX_RUNS + 1..];
    assert!(tail.contains(&failed("*", "many", 19)), "{tail:?}");
    assert!(tail.contains(&failed("10.0.0.0", "r", 1)), "{tail:?}");
}

#[test]
fn each_kind_is_its_action() {
    let attempt = |kind| Attempt {
        kind,
        actor: "u-1".into(),
        address: "192.0.2.1".into(),
        reason: "why".into(),
    };
    let (actor, subject, event) = attempt(Refused::StepUp).entry(2);
    assert_eq!((actor.as_str(), subject.as_str()), ("u-1", "192.0.2.1"));
    assert_eq!(event.action(), "step_up.failed");
    assert_eq!(
        event.detail(),
        json!({"reason": "why", "address": "192.0.2.1", "tries": 2})
    );
    let (_, _, event) = attempt(Refused::Credential("dpop")).entry(1);
    assert_eq!(event.action(), "credential.refused");
    assert_eq!(
        event.detail(),
        json!({"check": "dpop", "reason": "why", "address": "192.0.2.1", "tries": 1})
    );
}

#[tokio::test(start_paused = true)]
async fn a_long_reason_is_clipped() {
    let (audit, db, _dir) = start();
    audit.refused(login("192.0.2.1", &"é".repeat(MAX_REASON + 50)));
    audit.written().await;
    assert_eq!(
        entries(&db).await,
        [failed("192.0.2.1", &"é".repeat(MAX_REASON), 1)]
    );
}

/// The store away (its Postgres's socket gone, its connections ended): the entries made meanwhile
/// wait in the queue, none written and none lost, and are written in order once it is back, the
/// chain whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn entries_made_while_the_store_is_away_are_written_in_order_when_it_is_back() {
    let Ok(url) = std::env::var("SALSA_TEST_POSTGRES_PLAIN") else {
        crate::db::tests::on_postgres(
            "audit::tests::entries_made_while_the_store_is_away_are_written_in_order_when_it_is_back",
        );
        return;
    };
    // The server's socket, reached through a directory of the test's own, where a link to it
    // comes and goes: the store away and back.
    let (host, database) = url
        .strip_prefix("postgres://salsa@")
        .and_then(|rest| rest.split_once('/'))
        .expect("pg-scratch's URL");
    let socket = std::path::PathBuf::from(host.replace("%2F", "/").replace("%25", "%"))
        .join(".s.PGSQL.5432");
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join(".s.PGSQL.5432");
    std::os::unix::fs::symlink(&socket, &link).unwrap();
    let through = format!(
        "postgres://salsa@{}/{database}",
        dir.path()
            .display()
            .to_string()
            .replace('%', "%25")
            .replace('/', "%2F")
    );
    let location = salsa_control::store::Location::postgres(&through, None, None).unwrap();
    let db = Db::open(location, "n".into(), 2).unwrap();
    let audit = Audit::start(db.clone(), Arc::new(crate::events::Events::on(db.clone())));
    audit.append("a", "before", Event::RecordingPlayed { format: "cast" });
    audit.written().await;

    // Away: no socket, and the connections it had ended.
    std::fs::remove_file(&link).unwrap();
    let direct = salsa_control::store::Store::open_at(
        &salsa_control::store::Location::postgres(&url, None, None).unwrap(),
    )
    .unwrap();
    direct
        .execute_batch(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
             WHERE application_name = 'salsa' AND pid <> pg_backend_pid()",
        )
        .unwrap();
    for i in 0..3 {
        audit.append(
            "a",
            &format!("away-{i}"),
            Event::RecordingPlayed { format: "cast" },
        );
    }
    let written = |store: &salsa_control::store::Store| -> Vec<String> {
        store
            .audit_entries(0)
            .unwrap()
            .into_iter()
            .map(|e| e.subject)
            .collect()
    };
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
    let direct = salsa_control::store::Store::open_at(
        &salsa_control::store::Location::postgres(&url, None, None).unwrap(),
    )
    .unwrap();
    assert_eq!(
        written(&direct),
        ["before"],
        "written while the store was away"
    );
    assert_eq!(
        audit.queued.load(Ordering::SeqCst),
        3,
        "the queue lost what it held"
    );

    // Back.
    std::os::unix::fs::symlink(&socket, &link).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), audit.written())
        .await
        .expect("the queue wasn't written within 10 s of the store's return");
    assert_eq!(written(&direct), ["before", "away-0", "away-1", "away-2"]);
    assert!(
        direct.audit_verify().unwrap().is_ok(),
        "the chain isn't whole"
    );
}

fn played(subject: &str) -> (String, String, String, serde_json::Value) {
    (
        "a".to_owned(),
        "recording.played".to_owned(),
        subject.to_owned(),
        json!({"format": "cast"}),
    )
}

/// The entries queued while the writer was busy are
/// appended together, up to [`BATCH`] in a transaction, in the order they were made: 600 entries
/// are three commits, not 600, so the writer keeps up with a store whose commit is slow.
#[tokio::test]
async fn entries_queued_together_are_appended_in_one_transaction() {
    let (audit, db, _dir) = start();
    let before = db.calls();
    for i in 0..600 {
        audit.append(
            "a",
            &format!("r-{i}"),
            Event::RecordingPlayed { format: "cast" },
        );
    }
    audit.written().await;
    assert_eq!(db.calls() - before, 600_u64.div_ceil(BATCH as u64));
    let wanted: Vec<_> = (0..600).map(|i| played(&format!("r-{i}"))).collect();
    assert_eq!(entries(&db).await, wanted);
    db.run(|s| s.audit_verify()).await.unwrap().unwrap();
}

/// An entry the store refuses for a reason of its own (not busy, not away) is lost alone: the
/// others of its transaction are appended, in order, each by itself.
#[tokio::test]
async fn an_entry_the_store_refuses_is_lost_alone() {
    let (audit, db, _dir) = start();
    // A terminal session's open also writes the actor's recent targets: without the table, that
    // entry can't be appended.
    db.run(|s| s.execute_batch("DROP TABLE recent_targets"))
        .await
        .unwrap();
    audit.append("a", "r-0", Event::RecordingPlayed { format: "cast" });
    audit.append(
        "a",
        "s-1",
        Event::SessionOpened {
            kind: "terminal",
            target: "dev-ssh".to_owned(),
            ssh_user: "dev".to_owned(),
            handle: None,
            user: None,
        },
    );
    audit.append("a", "r-2", Event::RecordingPlayed { format: "cast" });
    audit.written().await;
    assert_eq!(entries(&db).await, [played("r-0"), played("r-2")]);
}
