//! `salsa store backup` and `salsa store restore`, on a running
//! `salsa serve --dev`: a backup taken while sessions run and the audit log grows restores to a
//! server that has all of it, whose anchors verify, and that serves; and a store a newer salsa
//! moved is refused at the start, saying to restore the backup.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use salsa_control::store::SCHEMA_VERSION;
use salsa_dev::term::Term;
use serde_json::Value;

mod common;
use common::{Env, PROMPT, STEP};

fn salsa(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_salsa"))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// `salsa audit verify --json` on `state`.
fn verify(state: &Path) -> Value {
    let out = salsa(&[
        "audit",
        "verify",
        "--json",
        "--state-dir",
        state.to_str().unwrap(),
    ]);
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {} {}", text(&out.stdout), text(&out.stderr)))
}

/// Waits up to 20 s (four of the anchorer's ticks) for `state`'s audit log to be anchored through
/// an entry past `past`: the verify's JSON then.
async fn anchored_past(state: &Path, past: u64) -> Value {
    let start = Instant::now();
    loop {
        let v = verify(state);
        assert_eq!(v["ok"], true, "{v}");
        if v["anchored_seq"].as_u64().is_some_and(|s| s > past) {
            return v;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "never anchored past {past}: {v}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Each audit entry's hash, entry 1 first, read through the store as the CLIs read it.
fn chain(state: &Path) -> Vec<[u8; 32]> {
    let store = salsa_control::Store::open_read_only(state)
        .unwrap()
        .unwrap();
    store.audit_verify().unwrap().unwrap().hashes
}

/// Opens `dev-ssh` on the server at `swp`, and waits for its prompt.
async fn shell(swp: &str) -> Term {
    let (mut term, _) = Term::open(swp, true, "dev-ssh", 80, 24).await.unwrap();
    term.wait_text(PROMPT, STEP).await.unwrap();
    term
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backup_taken_while_sessions_run_restores_the_same_server() {
    let env = Env::start();
    let config = env.state.parent().unwrap().join("salsa.toml");
    let state = env.state.to_str().unwrap().to_owned();
    // Two sessions that stay open through the backup, and the audit log anchored.
    let held = [shell(&env.swp).await, shell(&env.swp).await];
    anchored_past(&env.state, 0).await;

    // Sessions open and close all the while: the audit log grows under the backup.
    let (stop, churned) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicU64::new(0)),
    );
    // A thread of its own: a `Term` stays on the thread that opened it.
    let churn = std::thread::spawn({
        let (swp, stop, churned) = (env.swp.clone(), stop.clone(), churned.clone());
        move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                while !stop.load(Ordering::Relaxed) {
                    let mut term = shell(&swp).await;
                    term.type_text("exit\r").await.unwrap();
                    term.wait_closed(STEP).await.unwrap();
                    churned.fetch_add(1, Ordering::Relaxed);
                }
            })
        }
    });
    let wait_churned = |n: u64| {
        let churned = churned.clone();
        async move {
            let start = Instant::now();
            while churned.load(Ordering::Relaxed) < n {
                assert!(start.elapsed() < STEP * 2, "sessions stopped opening");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    };
    wait_churned(2).await;
    let before = verify(&env.state)["last_seq"].as_u64().unwrap();

    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("salsa-backup.tar");
    let out = salsa(&[
        "store",
        "backup",
        "--state-dir",
        &state,
        "--out",
        archive.to_str().unwrap(),
    ]);
    let said = text(&out.stderr);
    assert!(out.status.success(), "{said}");
    assert!(out.stdout.is_empty(), "the report is on stderr");
    let mode = std::fs::metadata(&archive).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "for the person alone");
    // The sessions went on through it, and after it.
    let during = churned.load(Ordering::Relaxed);
    wait_churned(during + 2).await;
    stop.store(true, Ordering::Relaxed);
    churn.join().unwrap();

    let taken: u64 = said
        .split("audit entries 1–")
        .nth(1)
        .and_then(|s| s.split(')').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("{said}"));
    assert!(taken >= before, "{taken} < {before}: {said}");
    let recordings = held.len() as u64 + during;
    assert!(
        said.contains(&format!(
            "salsa store: backed up {state}: the store (schema version {SCHEMA_VERSION}, audit \
             entries 1–{taken}), keys/, tls/, anchors/, spool/ ("
        )) && said.contains("; left out: ")
            && said.contains("flight"),
        "{said}"
    );
    let at_least = said
        .split("spool/ (")
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|n| n.parse::<u64>().ok())
        .unwrap_or_else(|| panic!("{said}"));
    assert!(at_least >= recordings, "{recordings} sessions: {said}");
    // Standard output, when it is a pipe, is the same archive; the recordings may stay out.
    let out = salsa(&["store", "backup", "--no-recordings", "--state-dir", &state]);
    let said = text(&out.stderr);
    assert!(out.status.success(), "{said}");
    assert_eq!(&out.stdout[..17], b"salsa-backup.json");
    assert!(
        said.contains("anchors/; ") && said.contains("spool"),
        "{said}"
    );

    // Restored into a new state directory: every entry the backup took, the same chain.
    let restored_dir = dir.path().join("restored");
    let restored = restored_dir.join("state");
    let out = salsa(&[
        "store",
        "restore",
        archive.to_str().unwrap(),
        "--state-dir",
        restored.to_str().unwrap(),
    ]);
    let said = text(&out.stdout);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        said.contains(&format!(
            "audit entries 1–{taken}: ok; anchored through entry "
        )),
        "{said}"
    );
    let mode = std::fs::metadata(&restored).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    // Every recording its anchors hold is there, and verifies.
    let anchors = || {
        let out = salsa(&[
            "anchor",
            "verify",
            "--state-dir",
            restored.to_str().unwrap(),
        ]);
        assert!(
            out.status.success(),
            "{}{}",
            text(&out.stdout),
            text(&out.stderr)
        );
    };
    anchors();
    let (original, copy) = (chain(&env.state), chain(&restored));
    assert_eq!(copy.len() as u64, taken);
    assert!(original.len() > copy.len(), "the original went on");
    assert_eq!(original[..copy.len()], copy[..]);
    // The sessions open while it was taken are in its audit log.
    let out = salsa(&[
        "audit",
        "list",
        "--limit",
        "0",
        "--json",
        "--state-dir",
        restored.to_str().unwrap(),
    ]);
    let listed = text(&out.stdout);
    for term in &held {
        assert!(listed.contains(&term.session_id), "{}", term.session_id);
    }
    // Into a directory that holds anything, never.
    let out = salsa(&[
        "store",
        "restore",
        archive.to_str().unwrap(),
        "--state-dir",
        restored.to_str().unwrap(),
    ]);
    assert!(
        text(&out.stderr).contains("isn't empty (it holds "),
        "{}",
        text(&out.stderr)
    );

    // Cut short where an entry starts (a full disk, an interrupted docker exec or copy): refused,
    // and nothing written, never a server with a new CA.
    let whole = std::fs::read(&archive).unwrap();
    let ca = tar::Archive::new(&whole[..])
        .entries()
        .unwrap()
        .map(Result::unwrap)
        .find(|e| e.path().unwrap().as_ref() == Path::new("keys/ssh-user-ca"))
        .expect("the backup holds the CA")
        .raw_header_position() as usize;
    let cut = dir.path().join("cut.tar");
    std::fs::write(&cut, &whole[..ca]).unwrap();
    let into = dir.path().join("from-cut");
    let out = salsa(&[
        "store",
        "restore",
        cut.to_str().unwrap(),
        "--state-dir",
        into.to_str().unwrap(),
    ]);
    assert!(
        !out.status.success()
            && text(&out.stderr).contains("the backup is cut short after keys")
            && text(&out.stderr).contains(", without its salsa-backup-end.json: "),
        "{}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
    assert_eq!(std::fs::read_dir(&into).unwrap().count(), 0);

    // The restored server serves: the sshd trusts its CA, as it did the original's, and the audit
    // log goes on from where the backup took it, anchored.
    let (mut server, _stdout, startup) = common::serve_dev(&restored_dir, &config, |_| {});
    let swp = startup["swp"].as_str().unwrap().to_owned();
    let mut term = shell(&swp).await;
    term.type_text("printf 'BACK-%s\\n' UP\r").await.unwrap();
    term.wait_text("BACK-UP", STEP).await.unwrap();
    term.type_text("exit\r").await.unwrap();
    term.wait_closed(STEP).await.unwrap();
    let v = anchored_past(&restored, taken).await;
    assert!(v["last_seq"].as_u64().unwrap() > taken, "{v}");
    let copy_then = chain(&restored);
    assert_eq!(copy_then[..copy.len()], copy[..]);
    anchors();
    server.kill().unwrap();
    server.wait().unwrap();

    // Gone back: a store a newer salsa moved, which takes its own version alone, is refused at
    // the start, saying what to do.
    rusqlite::Connection::open(restored.join("salsa.db"))
        .unwrap()
        .execute_batch(&format!(
            "PRAGMA user_version = {0}; PRAGMA application_id = {0}",
            SCHEMA_VERSION + 1
        ))
        .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_salsa"))
        .args(["serve", "--dev", "--listen", "127.0.0.1:0", "--state-dir"])
        .arg(&restored)
        .arg("--config")
        .arg(&config)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let said = text(&out.stderr);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains(&format!(
            "has schema version {0}; this salsa knows {SCHEMA_VERSION}, and the store takes the \
             salsa of schema version {0} alone: a newer salsa moved it",
            SCHEMA_VERSION + 1
        )) && said.contains("on a cluster, the release the other nodes run")
            && said.contains("restore the backup taken before the update"),
        "{said}"
    );
    drop(held);
}
