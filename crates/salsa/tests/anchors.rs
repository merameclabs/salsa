//! The CLIs and the anchors: every admin change audited in its own transaction, and
//! `salsa anchor`, `salsa audit` and `salsa recording verify` on a state directory whose anchors
//! are signed through `salsa_keys`'s anchor key, with each tamper the anchors catch.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use salsa_control::Store;
use salsa_control::audit::{Entry, Event};
use salsa_rec::anchor::{Leaf, Line};
use salsa_rec::{DataKey, Header, HeaderKey, Sealer, SegmentMeta, kind};
use serde_json::{Value, json};

mod common;

const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";

/// `salsa ARGS… --state-dir STATE`, with `stdin`.
fn salsa_in(state: &Path, args: &[&str], stdin: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_salsa"))
        .args(args)
        .arg("--state-dir")
        .arg(state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    child.wait_with_output().unwrap()
}

fn salsa(state: &Path, args: &[&str]) -> Output {
    salsa_in(state, args, b"")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Exit 0, and stdout.
fn ok(state: &Path, args: &[&str]) -> String {
    let out = salsa(state, args);
    assert!(out.status.success(), "{args:?}: {}", text(&out.stderr));
    text(&out.stdout)
}

/// Exit 1, and stderr.
fn fails(state: &Path, args: &[&str]) -> String {
    let out = salsa(state, args);
    assert_eq!(
        out.status.code(),
        Some(1),
        "{args:?}: {}",
        text(&out.stdout)
    );
    text(&out.stderr)
}

fn entries(state: &Path) -> Vec<Entry> {
    Store::open(state).unwrap().audit_entries(0).unwrap()
}

fn actor() -> String {
    format!("cli:{}", nix::unistd::getuid().as_raw())
}

/// The last entry: its actor, action, subject and detail.
fn last(state: &Path) -> (String, String, String, Value) {
    let e = entries(state).pop().expect("an entry");
    (e.actor, e.action, e.subject, e.detail)
}

fn want(state: &Path, action: &str, subject: &str, detail: Value) {
    assert_eq!(
        last(state),
        (actor(), action.to_owned(), subject.to_owned(), detail)
    );
}

/// Makes the store refuse every audit entry, as a full disk or a broken table would.
fn break_audit(state: &Path, broken: bool) {
    let conn = rusqlite_conn(state);
    let sql = if broken {
        "CREATE TRIGGER no_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT, 'no entries today'); END;"
    } else {
        "DROP TRIGGER no_audit;"
    };
    conn.execute_batch(sql).unwrap();
}

fn rusqlite_conn(state: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(state.join("salsa.db")).unwrap()
}

/// `salsa.db`'s bytes, its WAL checkpointed into it first.
fn backup(state: &Path) -> Vec<u8> {
    rusqlite_conn(state)
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    std::fs::read(state.join("salsa.db")).unwrap()
}

/// Puts back what [`backup`] took.
fn restore(state: &Path, bytes: &[u8]) {
    for side in ["salsa.db-wal", "salsa.db-shm"] {
        let _ = std::fs::remove_file(state.join(side));
    }
    std::fs::write(state.join("salsa.db"), bytes).unwrap();
}

/// Changes entry `seq`'s subject and fixes its hash and every later one, as an attacker who knows
/// the chain's rules would.
fn rewrite_audit_from(state: &Path, seq: i64) {
    let conn = rusqlite_conn(state);
    let rows: Vec<(i64, String)> = conn
        .prepare("SELECT seq, entry FROM audit WHERE seq >= ?1 ORDER BY seq")
        .unwrap()
        .query_map([seq], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let mut prev: Option<[u8; 32]> = None;
    for (s, text) in rows {
        let mut v: Value = serde_json::from_str(&text).unwrap();
        if s == seq {
            v["subject"] = json!("mallory");
        }
        if let Some(p) = prev {
            v["prev"] = json!(salsa_rec::anchor::hex(&p));
        }
        let text = v.to_string();
        let hash = salsa_rec::sha256(text.as_bytes());
        conn.execute(
            "UPDATE audit SET entry = ?1, hash = ?2 WHERE seq = ?3",
            rusqlite::params![text, hash.to_vec(), s],
        )
        .unwrap();
        prev = Some(hash);
    }
}

/// A complete recording of `id` in `state`'s spool, its data key wrapped by the node's recording
/// key, whose segment `i` holds the output `texts[i]`.
fn recording(state: &Path, id: &str, texts: &[&str]) -> PathBuf {
    let rk = salsa_keys::RecordingKey::open_or_create(state).unwrap().0;
    let (key, wrapped) = rk.new_data_key(id).unwrap();
    write_recording(state, id, &key, rk.kek(), &wrapped, texts)
}

fn write_recording(
    state: &Path,
    id: &str,
    key: &[u8; 32],
    kek: &str,
    wrapped: &[u8],
    texts: &[&str],
) -> PathBuf {
    let header = Header {
        recording: id.into(),
        kind: "terminal".into(),
        target: "dev-ssh".into(),
        ssh_user: "dev".into(),
        principal: "dev".into(),
        user: None,
        started_at: "2026-11-06T12:00:00Z".into(),
        cols: 80,
        rows: 24,
        mode: "best_effort".into(),
        input: false,
        freeze_after_s: 30,
        key: HeaderKey {
            alg: "A256GCM".into(),
            kek: kek.into(),
            wrapped: salsa_rec::encode_wrapped(wrapped),
        },
    };
    let mut file = header.to_bytes();
    let key = DataKey::from_bytes(key).unwrap();
    let mut sealer = Sealer::new(&key, salsa_rec::sha256(&file));
    for (i, t) in texts.iter().enumerate() {
        let mut plain = Vec::new();
        let t_us = 1000 * (i as u64 + 1);
        salsa_rec::encode_record(&mut plain, t_us, kind::OUTPUT, t.as_bytes());
        let meta = SegmentMeta {
            t_first_us: t_us,
            t_last_us: t_us,
            records: 1,
            last: i + 1 == texts.len(),
        };
        sealer.seal(&plain, meta, &mut file);
    }
    let spool = state.join("spool");
    std::fs::create_dir_all(&spool).unwrap();
    let path = salsa_rec::recording_path(&spool, id);
    std::fs::write(&path, file).unwrap();
    path
}

#[test]
fn cli_changes_are_audited() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");

    // Targets: added, replaced and removed, each with its detail.
    fn add<'a>(extra: &[&'a str]) -> Vec<&'a str> {
        let mut args = vec![
            "target",
            "add",
            "x-ssh",
            "--host",
            "127.0.0.1",
            "--port",
            "2222",
            "--user",
            "xuser",
            "--host-key",
            PIN,
        ];
        args.extend_from_slice(extra);
        args
    }
    ok(&state, &add(&["--role", "ops", "--role", "lab"]));
    want(
        &state,
        "target.added",
        "x-ssh",
        json!({"replaced": false, "host": "127.0.0.1", "port": 2222, "user": "xuser", "roles": ["lab", "ops"], "tags": []}),
    );
    ok(&state, &add(&["--role", "ops", "--replace"]));
    want(
        &state,
        "target.added",
        "x-ssh",
        json!({"replaced": true, "host": "127.0.0.1", "port": 2222, "user": "xuser", "roles": ["ops"], "tags": []}),
    );
    ok(&state, &["target", "remove", "x-ssh"]);
    want(&state, "target.removed", "x-ssh", json!({}));

    // Grants and revokes: one entry for all of a command's roles, sorted, once each; and one for
    // a grant that changed nothing.
    ok(
        &state,
        &["user", "grant", "Pat@Example.test", "ops", "lab", "ops"],
    );
    want(
        &state,
        "role.granted",
        "pat@example.test",
        json!({"roles": ["lab", "ops"]}),
    );
    let n = entries(&state).len();
    ok(&state, &["user", "grant", "pat@example.test", "ops"]);
    assert_eq!(entries(&state).len(), n + 1);
    ok(&state, &["user", "revoke", "pat@example.test", "lab"]);
    want(
        &state,
        "role.revoked",
        "pat@example.test",
        json!({"roles": ["lab"]}),
    );

    // Principals: added (its id, name, roles and thumbprint), removed.
    let jwk = dir.path().join("ci.jwk");
    let pem = dir.path().join("ci.pem");
    let key = Command::new(env!("CARGO_BIN_EXE_salsa"))
        .args(["principal", "keygen"])
        .arg(&pem)
        .output()
        .unwrap();
    assert!(key.status.success(), "{}", text(&key.stderr));
    let key = key.stdout;
    std::fs::write(&jwk, key).unwrap();
    ok(
        &state,
        &[
            "principal",
            "add",
            "ci-bot",
            "--jwk",
            jwk.to_str().unwrap(),
            "--role",
            "ops",
        ],
    );
    let listed: Value =
        serde_json::from_str(&ok(&state, &["principal", "list", "--json"])).unwrap();
    let p = &listed["principals"][0];
    let id = p["id"].as_str().unwrap();
    want(
        &state,
        "principal.added",
        id,
        json!({"name": "ci-bot", "roles": ["ops"], "jkt": p["jkt"]}),
    );
    ok(&state, &["principal", "remove", "ci-bot"]);
    want(&state, "principal.removed", id, json!({"name": "ci-bot"}));

    // Secrets: set and replaced, with their targets, never their values; removed.
    let value = b"xyzzy-secret-value-1";
    let set = salsa_in(
        &state,
        &[
            "secret",
            "set",
            "ci-secret",
            "--target",
            "lab-ssh",
            "--target",
            "dev-ssh",
        ],
        value,
    );
    assert!(set.status.success(), "{}", text(&set.stderr));
    want(
        &state,
        "secret.set",
        "ci-secret",
        json!({"targets": ["dev-ssh", "lab-ssh"], "replaced": false}),
    );
    let set = salsa_in(
        &state,
        &[
            "secret",
            "set",
            "ci-secret",
            "--target",
            "dev-ssh",
            "--replace",
        ],
        b"xyzzy-secret-value-2",
    );
    assert!(set.status.success(), "{}", text(&set.stderr));
    want(
        &state,
        "secret.set",
        "ci-secret",
        json!({"targets": ["dev-ssh"], "replaced": true}),
    );
    ok(&state, &["secret", "remove", "ci-secret"]);
    want(&state, "secret.removed", "ci-secret", json!({}));

    // A refused change appends nothing.
    let n = entries(&state).len();
    fails(&state, &["target", "remove", "no-such-target"]);
    fails(&state, &["principal", "remove", "no-such-principal"]);
    fails(&state, &["secret", "remove", "no-such-secret"]);
    ok(&state, &add(&[]));
    fails(&state, &add(&[]));
    assert_eq!(entries(&state).len(), n + 1);
    let db = std::fs::read(state.join("salsa.db")).unwrap();
    let wal = std::fs::read(state.join("salsa.db-wal")).unwrap_or_default();
    for bytes in [&db, &wal] {
        assert!(
            !bytes.windows(10).any(|w| w == b"xyzzy-secr"),
            "a secret's value in salsa.db"
        );
    }

    // A change and its entry commit together: when the entry can't be written, the change isn't.
    break_audit(&state, true);
    let err = fails(&state, &["target", "remove", "x-ssh"]);
    assert!(err.contains("no entries today"), "{err}");
    let err = fails(&state, &["user", "grant", "kim@example.test", "ops"]);
    assert!(err.contains("no entries today"), "{err}");
    let err = fails(
        &state,
        &["principal", "add", "ci-bot", "--jwk", jwk.to_str().unwrap()],
    );
    assert!(err.contains("no entries today"), "{err}");
    break_audit(&state, false);
    let targets: Value = serde_json::from_str(&ok(&state, &["target", "list", "--json"])).unwrap();
    assert_eq!(
        targets["targets"][0]["name"], "x-ssh",
        "the removal was rolled back"
    );
    let users: Value = serde_json::from_str(&ok(&state, &["user", "list", "--json"])).unwrap();
    assert!(
        users["grants"]
            .as_array()
            .unwrap()
            .iter()
            .all(|g| g["email"] != "kim@example.test"),
        "{users}"
    );
    let principals: Value =
        serde_json::from_str(&ok(&state, &["principal", "list", "--json"])).unwrap();
    assert_eq!(principals["principals"], json!([]));

    // An export: recording.exported, appended before it prints; with no audit log to write to,
    // it prints nothing.
    let rec = "s-0123456789abcdef01234567";
    recording(&state, rec, &["one", "two"]);
    let cast = ok(&state, &["recording", "export", rec]);
    assert!(cast.starts_with("{\"version\":2,"), "{cast}");
    want(&state, "recording.exported", rec, json!({"format": "cast"}));
    ok(&state, &["recording", "export", rec, "--format", "jsonl"]);
    want(
        &state,
        "recording.exported",
        rec,
        json!({"format": "jsonl"}),
    );
    break_audit(&state, true);
    let out = salsa(&state, &["recording", "export", rec]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(
        text(&out.stderr).starts_with("salsa recording: the audit log: "),
        "{}",
        text(&out.stderr)
    );
    break_audit(&state, false);
    Store::open(&state)
        .unwrap()
        .audit_verify()
        .unwrap()
        .unwrap();
}

/// A state directory with an anchor key, a recording, audit entries and anchors that hold them.
struct Anchored {
    _dir: tempfile::TempDir,
    state: PathBuf,
    rec: PathBuf,
    witness: PathBuf,
    lines: Vec<Line>,
}

const REC: &str = "s-0123456789abcdef01234567";

fn sign(state: &Path, lines: &mut [Line]) {
    let key = salsa_keys::AnchorKey::open_or_create(state).unwrap().0;
    for i in 0..lines.len() {
        if i > 0 {
            lines[i].anchor.prev = lines[i - 1].anchor.hash();
        }
        lines[i].anchor.kid = key.kid().to_owned();
        lines[i].anchor.sig = key.sign(&lines[i].anchor.message()).unwrap();
    }
}

fn segment_hashes(path: &Path) -> Vec<[u8; 32]> {
    let data = std::fs::read(path).unwrap();
    let mut file = std::io::Cursor::new(&data);
    let mut chain = salsa_rec::anchor::Chain::open(&mut file, REC)
        .unwrap()
        .unwrap();
    let mut out = Vec::new();
    chain
        .advance(&mut file, data.len() as u64, |_, h| {
            out.push(*h);
            true
        })
        .unwrap()
        .unwrap();
    out
}

fn write_log(state: &Path, lines: &[Line]) {
    let dir = state.join("anchors");
    std::fs::create_dir_all(&dir).unwrap();
    let text: String = lines.iter().map(Line::to_line).collect();
    std::fs::write(dir.join("anchors.jsonl"), text).unwrap();
}

fn anchored() -> Anchored {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    std::fs::create_dir_all(state.join("keys")).unwrap();
    let rec = recording(&state, REC, &["zero", "one", "TEXT-TO-FORGE", "three"]);
    let segs = segment_hashes(&rec);
    let mut store = Store::open(&state).unwrap();
    let mut heads = Vec::new();
    for subject in ["a", "b", "c"] {
        let seq = store
            .audit_append(
                "dev",
                subject,
                &Event::TargetRemoved {
                    reason: None,
                    secrets: Default::default(),
                },
                1_793_880_000,
            )
            .unwrap();
        heads.push((seq, store.audit_head().unwrap().1));
    }
    let leaf = |index: u64| Leaf {
        recording: REC.into(),
        index,
        segment: segs[index as usize],
    };
    let mut lines = vec![Line::unsigned(
        None,
        1_793_880_000_000,
        vec![leaf(1)],
        heads[0].0,
        heads[0].1,
    )];
    lines.push(Line::unsigned(
        Some(&lines[0].anchor),
        1_793_880_005_000,
        vec![],
        heads[2].0,
        heads[2].1,
    ));
    lines.push(Line::unsigned(
        Some(&lines[1].anchor),
        1_793_880_010_000,
        vec![leaf(3)],
        heads[2].0,
        heads[2].1,
    ));
    sign(&state, &mut lines);
    write_log(&state, &lines);
    let witness = dir.path().join("witness.jsonl");
    let copy: String = lines.iter().map(|l| l.anchor.to_json() + "\n").collect();
    std::fs::write(&witness, copy).unwrap();
    std::fs::write(
        state.join("anchors/witnesses.json"),
        json!({"witnesses": [
            {"name": "usb", "kind": "file", "target": witness.display().to_string(),
             "delivered": 3, "error": null, "failing_since_ms": null},
            {"name": "siem", "kind": "webhook", "target": "https://siem.example/a",
             "delivered": 1, "error": "HTTP 503", "failing_since_ms": 1_793_880_006_000u64},
        ]})
        .to_string(),
    )
    .unwrap();
    Anchored {
        _dir: dir,
        state,
        rec,
        witness,
        lines,
    }
}

#[test]
fn anchor_cli_verifies_and_compares_witnesses() {
    let a = anchored();
    let state = &a.state;
    let kid = a.lines[0].anchor.kid.clone();
    let w = a.witness.to_str().unwrap();

    // salsa anchor status: the newest anchor, and each witness's lag and error.
    let status: Value = serde_json::from_str(&ok(state, &["anchor", "status", "--json"])).unwrap();
    assert_eq!(
        (&status["last_seq"], &status["last_time_ms"], &status["kid"]),
        (&json!(3), &json!(1_793_880_010_000u64), &json!(kid))
    );
    let ws = status["witnesses"].as_array().unwrap();
    let keys: Vec<&str> = ws[0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        ["name", "kind", "target", "delivered", "lag_ms", "error"]
    );
    assert_eq!(
        (&ws[0]["delivered"], &ws[0]["lag_ms"], &ws[0]["error"]),
        (&json!(3), &json!(0), &Value::Null)
    );
    // The webhook lacks anchors 2 and 3: its lag is now minus anchor 2's time.
    assert!(ws[1]["lag_ms"].as_u64().unwrap() > 1000, "{status}");
    assert_eq!(ws[1]["error"], "HTTP 503");
    let text_status = ok(state, &["anchor", "status"]);
    let lines: Vec<&str> = text_status.lines().collect();
    assert!(
        lines[0].starts_with("anchors: 3, the newest at 2026-11-05T12:00:10Z (key ak-"),
        "{text_status}"
    );
    assert_eq!(
        lines[1],
        format!("witness usb (file {w}): has every anchor")
    );
    assert!(
        lines[2].starts_with("witness siem (webhook https://siem.example/a): has 1 of 3, ")
            && lines[2].ends_with(" s behind: HTTP 503"),
        "{text_status}"
    );

    // salsa anchor verify, alone and with the witness.
    assert_eq!(
        ok(state, &["anchor", "verify"]),
        "anchors 1–3: ok: 1 recordings, audit entries 1–3\n"
    );
    let v: Value = serde_json::from_str(&ok(state, &["anchor", "verify", "--json"])).unwrap();
    assert_eq!(
        v,
        json!({"ok": true, "last_seq": 3, "recordings": 1, "audit_seq": 3, "witness": null, "errors": []})
    );
    assert_eq!(
        ok(state, &["anchor", "verify", "--witness", w]),
        format!(
            "anchors 1–3: ok: 1 recordings, audit entries 1–3\nwitness {w}: anchors 1–3, the same as the log's\n"
        )
    );
    let short = a.witness.with_extension("short");
    let first: String = a.lines[0].anchor.to_json() + "\n";
    std::fs::write(&short, format!("{first}{first}")).unwrap();
    let out = ok(
        state,
        &["anchor", "verify", "--witness", short.to_str().unwrap()],
    );
    assert!(
        out.ends_with("anchors 1–1, the same as the log's; 2 newer ones aren't there yet\n"),
        "{out}"
    );
    let v: Value = serde_json::from_str(&ok(
        state,
        &[
            "anchor",
            "verify",
            "--witness",
            short.to_str().unwrap(),
            "--json",
        ],
    ))
    .unwrap();
    assert_eq!(v["witness"], json!({"last_seq": 1, "repeats": 1}));

    // salsa audit list and verify.
    let list: Value = serde_json::from_str(&ok(state, &["audit", "list", "--json"])).unwrap();
    assert_eq!(list["entries"].as_array().unwrap().len(), 3);
    assert_eq!(
        list["entries"][0],
        json!({"seq": 1, "at": "2026-11-05T12:00:00Z", "actor": "dev", "action": "target.removed", "subject": "a", "detail": {}})
    );
    let two: Value =
        serde_json::from_str(&ok(state, &["audit", "list", "--limit", "2", "--json"])).unwrap();
    let seqs: Vec<u64> = two["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, [2, 3]);
    let table = ok(state, &["audit", "list"]);
    assert!(table.starts_with("SEQ  AT"), "{table}");
    assert!(
        table
            .lines()
            .nth(1)
            .unwrap()
            .ends_with("target.removed  a        {}"),
        "{table}"
    );
    assert_eq!(
        ok(state, &["audit", "verify"]),
        "audit entries 1–3: ok; anchored through entry 3 (anchor 2)\n"
    );
    let v: Value = serde_json::from_str(&ok(state, &["audit", "verify", "--json"])).unwrap();
    assert_eq!(
        v,
        json!({"ok": true, "last_seq": 3, "anchored_seq": 3, "anchor": 2, "error": null})
    );

    // salsa recording verify: its anchors, and a proof per leaf.
    let out = ok(state, &["recording", "verify", REC]);
    assert!(
        out.ends_with(&format!(
            "\n{REC}: anchored: 4 of 4 segments, by anchor 3\n"
        )),
        "{out}"
    );
    let v: Value =
        serde_json::from_str(&ok(state, &["recording", "verify", REC, "--json"])).unwrap();
    let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "id",
            "ok",
            "state",
            "segments",
            "records",
            "output_bytes",
            "input_bytes",
            "redacted_bytes",
            "duration_ms",
            "torn_tail_bytes",
            "anchored_segments",
            "anchor",
            "proofs",
            "error"
        ]
    );
    assert_eq!(
        (&v["anchored_segments"], &v["anchor"]),
        (&json!(4), &json!(3))
    );
    let proofs = v["proofs"].as_array().unwrap();
    assert_eq!(proofs.len(), 2);
    assert_eq!(
        proofs[0],
        json!({"anchor": 1, "index": 1, "segment": salsa_rec::anchor::hex(&a.lines[0].leaves[0].segment),
               "leaf": 0, "size": 1, "path": []})
    );

    // Each tamper in turn.
    let original = std::fs::read(&a.rec).unwrap();
    let rk = salsa_keys::RecordingKey::open(state).unwrap();
    let header = salsa_rec::parse_header(&original, REC).unwrap().0;
    let key = rk
        .open_data_key(REC, &header.key.kek, &header.wrapped_key().unwrap())
        .unwrap();
    let wrapped = header.wrapped_key().unwrap();
    // Rewritten with the node's keys after its anchor.
    write_recording(
        state,
        REC,
        &key,
        rk.kek(),
        &wrapped,
        &["zero", "one", "TEXT-FORGED!!", "three"],
    );
    let err = fails(state, &["recording", "verify", REC]);
    assert_eq!(
        err,
        format!("salsa recording: {REC}: segment 3 isn't the one anchor 3 holds\n")
    );
    let v: Value =
        serde_json::from_slice(&salsa(state, &["recording", "verify", REC, "--json"]).stdout)
            .unwrap();
    assert_eq!(
        (
            &v["ok"],
            &v["state"],
            &v["anchored_segments"],
            &v["anchor"],
            &v["proofs"]
        ),
        (
            &json!(false),
            &json!("invalid"),
            &Value::Null,
            &Value::Null,
            &Value::Null
        )
    );
    let err = fails(state, &["recording", "export", REC]);
    assert!(
        err.contains("segment 3 isn't the one anchor 3 holds"),
        "{err}"
    );
    let err = fails(state, &["anchor", "verify"]);
    assert_eq!(
        err,
        format!("salsa anchor: recording {REC}: segment 3 isn't the one anchor 3 holds\n")
    );
    // Cut at a segment boundary, and inside its last segment.
    let header_len = salsa_rec::anchor::Chain::open(&mut std::io::Cursor::new(&original), REC)
        .unwrap()
        .unwrap()
        .pos as usize;
    let mut cut = original.clone();
    cut.truncate(original.len() - 3);
    for bytes in [&cut, &original[..header_len]] {
        std::fs::write(&a.rec, bytes).unwrap();
        let err = fails(state, &["recording", "verify", REC]);
        assert!(err.contains(": the recording ends before segment"), "{err}");
        let err = fails(state, &["anchor", "verify"]);
        assert!(
            err.contains(&format!(
                "recording {REC}: the recording ends before segment"
            )),
            "{err}"
        );
    }
    // Deleted.
    std::fs::remove_file(&a.rec).unwrap();
    let err = fails(state, &["recording", "verify", REC]);
    assert_eq!(
        err,
        format!("salsa recording: no recording named {REC}, but anchor 3 holds its segment 3\n")
    );
    let err = fails(state, &["anchor", "verify"]);
    assert_eq!(
        err,
        format!("salsa anchor: recording {REC} is missing, but anchor 3 holds its segment 3\n")
    );
    std::fs::write(&a.rec, &original).unwrap();
    ok(state, &["anchor", "verify"]);

    // The audit log: an entry edited; rewritten with every later hash fixed; the newest cut.
    let saved = backup(state);
    let conn = rusqlite_conn(state);
    conn.execute_batch("UPDATE audit SET entry = replace(entry, '\"subject\":\"b\"', '\"subject\":\"x\"') WHERE seq = 2")
        .unwrap();
    drop(conn);
    let err = fails(state, &["audit", "verify"]);
    assert_eq!(
        err,
        "salsa audit: audit entry 2: its hash isn't the SHA-256 of its text\n"
    );
    let err = fails(state, &["anchor", "verify"]);
    assert!(
        err.contains("audit entry 2: its hash isn't the SHA-256 of its text"),
        "{err}"
    );
    restore(state, &saved);
    rewrite_audit_from(state, 2);
    let err = fails(state, &["audit", "verify"]);
    assert_eq!(
        err,
        "salsa audit: audit entry 3 isn't the one anchor 2 holds\n"
    );
    restore(state, &saved);
    let conn = rusqlite_conn(state);
    conn.execute_batch("DELETE FROM audit WHERE seq > 1")
        .unwrap();
    drop(conn);
    let err = fails(state, &["audit", "verify"]);
    assert_eq!(
        err,
        "salsa audit: the audit log ends at entry 1, but anchor 2 holds entry 3\n"
    );
    let v: Value =
        serde_json::from_slice(&salsa(state, &["audit", "verify", "--json"]).stdout).unwrap();
    assert_eq!(
        v,
        json!({"ok": false, "last_seq": null, "anchored_seq": null, "anchor": null,
               "error": "the audit log ends at entry 1, but anchor 2 holds entry 3"})
    );
    restore(state, &saved);
    ok(state, &["audit", "verify"]);

    // The anchor log edited (a root): its signature names it.
    let log = state.join("anchors/anchors.jsonl");
    let good = std::fs::read_to_string(&log).unwrap();
    let mut edited = a.lines.clone();
    edited[1].anchor.time_ms += 1;
    write_log(state, &edited);
    let err = fails(state, &["anchor", "verify"]);
    assert_eq!(
        err,
        "salsa anchor: anchor 2: the signature doesn't verify\n"
    );
    let v: Value =
        serde_json::from_slice(&salsa(state, &["anchor", "verify", "--json"]).stdout).unwrap();
    assert_eq!(
        (&v["ok"], &v["errors"]),
        (
            &json!(false),
            &json!(["anchor 2: the signature doesn't verify"])
        )
    );
    // A line removed.
    write_log(state, &[a.lines[0].clone(), a.lines[2].clone()]);
    let err = fails(state, &["anchor", "verify"]);
    assert!(err.starts_with("salsa anchor: anchor 3: "), "{err}");
    // A line that doesn't parse: a recording checked against the log reads as invalid, named
    // once, and its own format failure still comes first.
    let mut cut: Vec<&str> = good.lines().collect();
    cut[1] = &cut[1][..20];
    std::fs::write(&log, cut.join("\n") + "\n").unwrap();
    let err = fails(state, &["recording", "verify", REC]);
    assert!(
        err.starts_with(&format!("salsa recording: {REC}: the anchor log: line 2: ")),
        "{err}"
    );
    let v: Value =
        serde_json::from_slice(&salsa(state, &["recording", "verify", REC, "--json"]).stdout)
            .unwrap();
    assert_eq!((&v["ok"], &v["state"]), (&json!(false), &json!("invalid")));
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .starts_with("the anchor log: line 2: "),
        "{v}"
    );
    let original = std::fs::read(&a.rec).unwrap();
    let mut flipped = original.clone();
    *flipped.last_mut().unwrap() ^= 1;
    std::fs::write(&a.rec, &flipped).unwrap();
    let err = fails(state, &["recording", "verify", REC]);
    assert!(
        err.starts_with(&format!("salsa recording: {REC}: segment 3: ")),
        "{err}"
    );
    std::fs::write(&a.rec, &original).unwrap();
    std::fs::write(&log, &good).unwrap();

    // Rolled back to its first anchor: it passes alone, and the witness says so.
    write_log(state, &a.lines[..1]);
    ok(state, &["anchor", "verify"]);
    let err = fails(state, &["anchor", "verify", "--witness", w]);
    assert_eq!(
        err,
        "salsa anchor: the witness holds anchor 2, which the local log lacks\n"
    );
    // Remade, and re-signed with the node's anchor key: only the witness shows the fork.
    let mut remade = vec![a.lines[0].clone()];
    remade[0].anchor.time_ms += 1;
    sign(state, &mut remade);
    write_log(state, &remade);
    ok(state, &["anchor", "verify"]);
    let err = fails(state, &["anchor", "verify", "--witness", w]);
    assert_eq!(err, "salsa anchor: anchor 1 differs from the witness's\n");
    let mut copy = std::fs::read_to_string(&a.witness).unwrap();
    copy.push_str(&(remade[0].anchor.to_json() + "\n"));
    std::fs::write(&a.witness, copy).unwrap();
    let err = fails(state, &["anchor", "verify", "--witness", w]);
    assert_eq!(
        err,
        "salsa anchor: the witness holds two different anchors numbered 1\n"
    );
    std::fs::write(&log, &good).unwrap();

    // Without an anchor key, anchors can't be checked; without anchors, nothing needs one.
    std::fs::rename(
        state.join("keys/anchor.key"),
        state.join("keys/anchor.key.bak"),
    )
    .unwrap();
    let err = fails(state, &["anchor", "verify"]);
    assert!(
        err.ends_with(
            "anchor.key is missing: salsa serve makes the anchor key at its first start\n"
        ),
        "{err}"
    );
    std::fs::remove_dir_all(state.join("anchors")).unwrap();
    assert_eq!(ok(state, &["anchor", "verify"]), "anchors: none yet\n");
    assert_eq!(
        ok(state, &["anchor", "status"]),
        "anchors: none yet\nwitnesses: none: anchors stay on this node\n"
    );
    assert_eq!(
        ok(state, &["audit", "verify"]),
        "audit entries 1–3: ok; not anchored yet\n"
    );
    let out = ok(state, &["recording", "verify", REC]);
    assert!(
        out.ends_with(&format!("\n{REC}: not anchored yet\n")),
        "{out}"
    );
}

/// A syslog receiver over TLS (RFC 5425) on loopback, on a thread: its port, its CA's file, and
/// each message it reads, by its octet-counting frames, from any number of connections.
fn siem_receiver(dir: &Path) -> (u16, PathBuf, std::sync::mpsc::Receiver<String>) {
    use std::io::Read;
    let (config, ca_file) = common::test_tls(dir);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for tcp in listener.incoming() {
            let (Ok(tcp), tx, config) = (tcp, tx.clone(), config.clone()) else {
                return;
            };
            std::thread::spawn(move || {
                let conn = rustls::ServerConnection::new(config).unwrap();
                let mut stream = rustls::StreamOwned::new(conn, tcp);
                loop {
                    let mut len = 0usize;
                    let mut byte = [0u8; 1];
                    loop {
                        if stream.read_exact(&mut byte).is_err() {
                            return;
                        }
                        match byte[0] {
                            b'0'..=b'9' => len = len * 10 + usize::from(byte[0] - b'0'),
                            b' ' => break,
                            b => panic!("a frame's length has {b:?}"),
                        }
                    }
                    let mut msg = vec![0u8; len];
                    if stream.read_exact(&mut msg).is_err() {
                        return;
                    }
                    if tx.send(String::from_utf8(msg).unwrap()).is_err() {
                        return;
                    }
                }
            });
        }
    });
    (port, ca_file, rx)
}

/// `salsa serve` with `[siem]` sends every audit entry to the SIEM, from inside
/// its sandbox: a CLI's change too, as an RFC 5424 message whose MSG is an OCSF event.
#[test]
fn serve_sends_the_audit_log_to_the_siem() {
    let dir = tempfile::tempdir().unwrap();
    let (port, ca_file, messages) = siem_receiver(dir.path());
    let config = dir.path().join("salsa.toml");
    std::fs::write(
        &config,
        format!(
            "[siem]\nhost = \"127.0.0.1\"\nport = {port}\nca_file = \"{}\"\n",
            ca_file.display()
        ),
    )
    .unwrap();
    let (mut server, _stdout, _startup) = common::serve_dev(dir.path(), &config, |_| {});
    let state = dir.path().join("state");
    ok(&state, &["user", "grant", "pat@example.test", "ops"]);
    let seq = entries(&state).last().unwrap().seq;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let message = loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let m = messages
            .recv_timeout(left)
            .expect("the SIEM gets the grant within 10 s");
        if m.contains(" role.granted ") {
            break m;
        }
    };
    let _ = server.kill();
    let _ = server.wait();
    assert!(message.starts_with("<110>1 "), "{message}");
    let (head, event) = message.split_once('\u{feff}').expect("a BOM");
    assert!(head.ends_with(" salsa - role.granted - "), "{head}");
    let event: Value = serde_json::from_str(event).unwrap();
    assert_eq!(event["class_uid"], 6003);
    assert_eq!(event["type_uid"], 600301);
    assert_eq!(event["metadata"]["sequence"], seq);
    assert_eq!(event["actor"]["user"]["uid"], actor());
    assert_eq!(
        event["resources"],
        json!([{"uid": "pat@example.test", "type": "role"}])
    );
    assert_eq!(event["unmapped"]["detail"], json!({"roles": ["ops"]}));
    // The cursor is where the server keeps what goes off the node.
    let saved: Value =
        serde_json::from_slice(&std::fs::read(state.join("anchors/siem.json")).unwrap()).unwrap();
    assert_eq!(saved["address"], format!("127.0.0.1:{port}"));
}

/// `salsa serve` with `[siem] otlp` sends every audit entry to the collector's
/// `/v1/logs`, from inside its sandbox: a CLI's change too, as a log record whose body is the
/// entry's OCSF event.
#[test]
fn serve_sends_the_audit_log_over_otlp() {
    let dir = tempfile::tempdir().unwrap();
    let (port, ca_file, exports) = common::otlp_receiver(dir.path());
    let config = dir.path().join("salsa.toml");
    std::fs::write(
        &config,
        format!(
            "[siem]\notlp = \"https://127.0.0.1:{port}\"\nca_file = \"{}\"\n",
            ca_file.display()
        ),
    )
    .unwrap();
    let (mut server, _stdout, _startup) = common::serve_dev(dir.path(), &config, |_| {});
    let state = dir.path().join("state");
    ok(&state, &["user", "grant", "pat@example.test", "ops"]);
    let seq = entries(&state).last().unwrap().seq;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let (path, record) = 'found: loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let (path, body) = exports
            .recv_timeout(left)
            .expect("the collector gets the grant within 10 s");
        let records = body["resourceLogs"][0]["scopeLogs"][0]["logRecords"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for record in records {
            if record["attributes"].as_array().unwrap().contains(
                &json!({"key": "salsa.audit.action", "value": {"stringValue": "role.granted"}}),
            ) {
                break 'found (path, record);
            }
        }
    };
    let _ = server.kill();
    let _ = server.wait();
    assert_eq!(path, "/v1/logs");
    let fields: Vec<&Value> = record["body"]["kvlistValue"]["values"]
        .as_array()
        .unwrap()
        .iter()
        .collect();
    let field = |key: &str| {
        &fields
            .iter()
            .find(|kv| kv["key"] == key)
            .unwrap_or_else(|| panic!("no {key} in {record}"))["value"]
    };
    assert_eq!(field("class_uid"), &json!({"intValue": "6003"}));
    assert_eq!(field("type_uid"), &json!({"intValue": "600301"}));
    assert_eq!(field("message"), &json!({"stringValue": "role.granted"}));
    assert!(
        record["attributes"]
            .as_array()
            .unwrap()
            .contains(&json!({"key": "salsa.audit.seq", "value": {"intValue": seq.to_string()}})),
        "{record}"
    );
    let saved: Value =
        serde_json::from_slice(&std::fs::read(state.join("anchors/siem.json")).unwrap()).unwrap();
    assert_eq!(
        saved["address"],
        format!("https://127.0.0.1:{port}/v1/logs")
    );
}

/// The GPU broker's telemetry: `salsa serve` with `[gpu]` (the software stand-in) and
/// `[telemetry]` sends the broker's sessions and capacity as metrics, from the supervisor through
/// the sandboxed edge, labelled by the GPU alone.
#[test]
fn serve_sends_the_gpu_broker_s_state_as_metrics() {
    let dir = tempfile::tempdir().unwrap();
    let (port, ca_file, exports) = common::otlp_receiver(dir.path());
    let config = dir.path().join("salsa.toml");
    std::fs::write(
        &config,
        format!(
            "[gpu]\nbackend = \"software\"\nsessions = 3\n\n\
             [telemetry]\notlp = \"https://127.0.0.1:{port}\"\nca_file = \"{}\"\ninterval_s = 1\n",
            ca_file.display()
        ),
    )
    .unwrap();
    let (mut server, _stdout, _startup) = common::serve_dev(dir.path(), &config, |_| {});
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let metrics = loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let (path, body) = exports
            .recv_timeout(left)
            .expect("the collector gets the broker's metrics within 10 s");
        let metrics = body["resourceMetrics"][0]["scopeMetrics"][0]["metrics"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if path == "/v1/metrics"
            && metrics
                .iter()
                .any(|m| m["name"] == "salsa.gpu.broker.capacity")
        {
            break metrics;
        }
    };
    let _ = server.kill();
    let _ = server.wait();
    let point = |name: &str| {
        metrics
            .iter()
            .find(|m| m["name"] == name)
            .unwrap_or_else(|| panic!("no {name}"))["gauge"]["dataPoints"][0]
            .clone()
    };
    assert_eq!(point("salsa.gpu.broker.capacity")["asInt"], "3");
    let sessions = point("salsa.gpu.broker.sessions");
    assert_eq!(sessions["asInt"], "0");
    assert_eq!(
        sessions["attributes"],
        json!([
            {"key": "hw.id", "value": {"stringValue": "gpu0"}},
            {"key": "hw.name", "value": {"stringValue": "software"}},
            {"key": "salsa.gpu.backend", "value": {"stringValue": "software"}},
        ])
    );
    // The stand-in has no GPU to read: no NVML metric.
    assert!(
        !metrics.iter().any(|m| m["name"] == "hw.gpu.utilization"),
        "{metrics:?}"
    );
}

/// `salsa audit clipboard FILE` gives the HMAC of FILE's bytes under the
/// installation's clipboard key (from `keys/instance.key`, as the edge's), and the clipboard
/// entries a format of which had exactly those bytes; `-` reads standard input.
#[test]
fn audit_clipboard_matches_a_content_to_its_entries() {
    use salsa_control::audit::ClipHmacs;
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    std::fs::create_dir_all(state.join("keys")).unwrap();
    // No instance key yet: the edge makes it at its first start.
    let mut store = Store::open(&state).unwrap();
    let leaked = dir.path().join("leaked.txt");
    std::fs::write(&leaked, "the leaked text").unwrap();
    let err = fails(&state, &["audit", "clipboard", leaked.to_str().unwrap()]);
    assert!(err.contains("instance key"), "{err}");

    let (key, _) = salsa_keys::instance::InstanceKey::open_or_create(&state).unwrap();
    let hmac = |s: &str| salsa_edge::clipboard::hmac_hex(&*key.edge_key(), s.as_bytes());
    let events = [
        Event::ClipboardTransferred {
            direction: "to_remote",
            bytes: 22,
            formats: "text,html".into(),
            hmac: ClipHmacs(vec![
                ("text", hmac("the leaked text")),
                ("html", hmac("<b>x</b>")),
            ]),
        },
        Event::ClipboardTransferred {
            direction: "from_remote",
            bytes: 5,
            formats: "text".into(),
            hmac: ClipHmacs(vec![("text", hmac("other"))]),
        },
        Event::ClipboardBlocked {
            direction: "from_remote",
            bytes: Some(15),
            formats: Some("html".into()),
            reason: "dlp",
            hmac: ClipHmacs(vec![("html", hmac("the leaked text"))]),
        },
    ];
    for event in &events {
        store
            .audit_append("alice", "s1", event, 1_793_880_000)
            .unwrap();
    }
    let want = hmac("the leaked text");
    let v: Value = serde_json::from_str(&ok(
        &state,
        &["audit", "clipboard", leaked.to_str().unwrap(), "--json"],
    ))
    .unwrap();
    assert_eq!(v["hmac"], want.as_str());
    let seqs: Vec<u64> = v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, [1, 3]);
    assert_eq!(v["entries"][0]["detail"]["hmac"]["text"], want.as_str());
    let table = ok(&state, &["audit", "clipboard", leaked.to_str().unwrap()]);
    let lines: Vec<&str> = table.lines().collect();
    assert_eq!(lines[0], format!("hmac {want}"));
    assert!(lines[1].starts_with("SEQ  AT"), "{table}");
    assert!(lines[2].ends_with("to_remote    text"), "{table}");
    assert!(lines[3].ends_with("from_remote  html"), "{table}");
    // Standard input, and a content no entry holds.
    let out = salsa_in(&state, &["audit", "clipboard", "-"], b"never copied");
    assert!(out.status.success());
    assert_eq!(
        text(&out.stdout),
        format!(
            "hmac {}\nno clipboard entry holds this content (its HMAC is of these exact bytes)\n",
            hmac("never copied")
        )
    );
    // A copied text with an editor's newline at its end: no entry holds it, and the reason why.
    let out = salsa_in(&state, &["audit", "clipboard", "-"], b"the leaked text\n");
    assert!(out.status.success());
    assert!(
        text(&out.stdout).ends_with(
            "it ends with a newline, which a copied text seldom does: try it without \
             (printf '%s' TEXT | salsa audit clipboard -)\n"
        ),
        "{}",
        text(&out.stdout)
    );
}
