//! `salsa target`'s rows for WebSocket and sandbox targets: schema 13, the
//! list's JSON and table, and `target.added`'s detail.

use std::process::Command;

use salsa_control::Store;
use salsa_control::inventory::{Sandbox, Target, TargetInput, TargetKind};
use serde_json::{Value, json};

const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";
const CERT: &str = "ab0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcd";

fn salsa(state: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_salsa"))
        .args(args)
        .arg("--state-dir")
        .arg(state)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "salsa {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn input(name: &str, kind: TargetKind) -> TargetInput {
    TargetInput {
        group: None,
        client: false,
        client_of: None,
        name: name.into(),
        kind,
        host: Some("10.9.8.7".into()),
        port: Some(22),
        url: None,
        headers: Vec::new(),
        user: if kind == TargetKind::Ssh {
            "alice".into()
        } else {
            String::new()
        },
        host_key_sha256: (kind == TargetKind::Ssh).then(|| PIN.into()),
        host_ca: None,
        max_sessions: None,
        sudo_path: None,
        password_ref: None,
        osc52: None,
        osc8_schemes: None,
        roles: Vec::new(),
        tags: Vec::new(),
        cert_sha256: None,
        cert_ca: None,
        clipboard: None,
        clipboard_max_bytes: None,
        clipboard_formats: None,
        clipboard_max_image_bytes: None,
        files: None,
        files_via: None,
        class: None,
        audio: None,
        session_hosts: Vec::new(),
        rdp_login: Default::default(),
    }
}

/// The added entries' details by subject, oldest first.
fn added(store: &Store) -> Vec<(String, String, Value)> {
    store
        .audit_entries(0)
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "target.added")
        .map(|e| (e.subject, e.actor, e.detail))
        .collect()
}

/// Schema 12 → 13 keeps every row, with the five columns' defaults; the
/// list's four keys (null for other targets) and the table's ADDRESS; `target.added`'s detail for
/// a plain target, a WebSocket target and a sandbox target.
#[test]
fn target_rows_carry_websocket_and_sandbox_columns() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");

    // A version 12 store with a target, made by taking a new store's version 13 columns away.
    let mut store = Store::open(&state).unwrap();
    store
        .add_target(&input("old", TargetKind::Ssh).check().unwrap(), false, 1)
        .unwrap();
    drop(store);
    {
        let conn = rusqlite::Connection::open(state.join("salsa.db")).unwrap();
        conn.execute_batch(
            "DROP TABLE open_sessions; \
             ALTER TABLE targets DROP COLUMN ws_url; ALTER TABLE targets DROP COLUMN ws_headers; \
             ALTER TABLE targets DROP COLUMN ws_cert_sha256; ALTER TABLE targets DROP COLUMN owner; \
             ALTER TABLE targets DROP COLUMN expires_at; PRAGMA user_version = 12;",
        )
        .unwrap();
    }
    let mut store = Store::open(&state).unwrap().audited_as("cli:1000".into());
    let old = store.target("old").unwrap().unwrap();
    assert_eq!((old.websocket.as_ref(), old.sandbox.as_ref()), (None, None));
    assert_eq!(old.ssh.host, "10.9.8.7");
    {
        let conn = rusqlite::Connection::open(state.join("salsa.db")).unwrap();
        let v: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, salsa_control::store::SCHEMA_VERSION);
        let row: (String, String, String, String, i64) = conn
            .query_row(
                "SELECT ws_url, ws_headers, ws_cert_sha256, owner, expires_at FROM targets",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(row, ("".into(), "[]".into(), "".into(), "".into(), 0));
    }

    // A WebSocket vnc target and an ssh one, and an agent's sandbox target with a held header.
    let mut v = input("ws-v", TargetKind::Vnc);
    (v.host, v.port) = (None, None);
    v.url = Some("wss://localhost:9443/websockify?token=q".into());
    v.headers = vec!["e2b-traffic-access-token=dev-ws-token".into()];
    v.cert_sha256 = Some(CERT.into());
    store.add_target(&v.check().unwrap(), false, 2).unwrap();
    let mut s = input("ws-s", TargetKind::Ssh);
    (s.host, s.port) = (None, None);
    s.url = Some("wss://[2001:db8::1]/".into());
    store.add_target(&s.check().unwrap(), false, 3).unwrap();
    let expires_at = 1_795_000_000;
    let mut sbx = input("sbx-x", TargetKind::Vnc);
    sbx.name = "probe".into();
    (sbx.host, sbx.port) = (None, None);
    sbx.url = Some("wss://6080-abc.e2b.app/websockify".into());
    let mut sbx: Target = sbx.check().unwrap().target;
    sbx.name = "sbx-x".into();
    let ws = sbx.websocket.as_mut().unwrap();
    ws.headers = vec![salsa_control::inventory::HeaderRef {
        name: "e2b-traffic-access-token".into(),
        secret: None,
    }];
    sbx.sandbox = Some(Sandbox {
        owner: "sp-0123".into(),
        expires_at,
    });
    store.register_sandbox_target(&sbx, 4).unwrap();
    drop(store);

    // The JSON: url, headers, owner and expires_at after logon and before roles; a WebSocket
    // target's pin in cert_sha256.
    let list: Value = serde_json::from_str(&salsa(&state, &["target", "list", "--json"])).unwrap();
    let rows = list["targets"].as_array().unwrap();
    let row = |name: &str| rows.iter().find(|r| r["name"] == name).unwrap().clone();
    let keys: Vec<String> = row("old").as_object().unwrap().keys().cloned().collect();
    let at = |k: &str| keys.iter().position(|x| x == k).unwrap();
    assert!(
        at("logon") < at("url")
            && at("url") < at("headers")
            && at("headers") < at("owner")
            && at("owner") < at("expires_at")
            && at("expires_at") < at("roles"),
        "{keys:?}"
    );
    let r = row("old");
    assert_eq!(
        (&r["url"], &r["headers"], &r["owner"], &r["expires_at"]),
        (&json!(null), &json!(null), &json!(null), &json!(null))
    );
    let r = row("ws-v");
    assert_eq!(r["url"], "wss://localhost:9443/websockify?token=q");
    assert_eq!(
        r["headers"],
        json!([{"name": "e2b-traffic-access-token", "secret": "dev-ws-token"}])
    );
    assert_eq!(
        (r["host"].clone(), r["port"].clone()),
        (json!("localhost"), json!(9443))
    );
    assert_eq!(r["cert_sha256"], CERT);
    assert_eq!(
        (r["owner"].clone(), r["expires_at"].clone()),
        (json!(null), json!(null))
    );
    assert_eq!(r["source"], "cli");
    let r = row("ws-s");
    assert_eq!(
        (
            r["url"].clone(),
            r["headers"].clone(),
            r["cert_sha256"].clone()
        ),
        (json!("wss://[2001:db8::1]/"), json!([]), json!(null))
    );
    assert_eq!(r["principal"], "ws-s/alice");
    let r = row("sbx-x");
    assert_eq!(
        r["headers"],
        json!([{"name": "e2b-traffic-access-token", "secret": null}])
    );
    assert_eq!(r["owner"], "sp-0123");
    assert_eq!(r["expires_at"], salsa_control::store::rfc3339(expires_at));
    assert_eq!(
        (r["source"].clone(), r["roles"].clone()),
        (json!("agent"), json!([]))
    );

    // The table's ADDRESS: a WebSocket target's URL without its query.
    let table = salsa(&state, &["target", "list"]);
    let line = |name: &str| {
        table
            .lines()
            .find(|l| l.starts_with(&format!("{name} ")))
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .to_owned()
    };
    assert_eq!(line("old"), "10.9.8.7:22");
    assert_eq!(line("ws-v"), "wss://localhost:9443/websockify");
    assert_eq!(line("ws-s"), "wss://[2001:db8::1]/");
    assert_eq!(line("sbx-x"), "wss://6080-abc.e2b.app/websockify");

    // target.added: url and headers (names) for a WebSocket target alone, owner and expires_at
    // for a sandbox target alone, audited as its owner.
    let store = Store::open(&state).unwrap();
    let entries = added(&store);
    let detail = |name: &str| entries.iter().find(|e| e.0 == name).unwrap().2.clone();
    // The CLI's own target, added after the upgrade.
    salsa(
        &state,
        &[
            "target",
            "add",
            "plain",
            "--host",
            "10.9.8.7",
            "--port",
            "22",
            "--user",
            "u",
            "--host-key",
            PIN,
        ],
    );
    let entries_now = added(&store);
    let plain = entries_now
        .iter()
        .find(|e| e.0 == "plain")
        .unwrap()
        .2
        .clone();
    for key in ["url", "headers", "owner", "expires_at"] {
        assert!(plain.get(key).is_none(), "{key} in {plain}");
    }
    let d = detail("ws-v");
    assert_eq!(d["url"], "wss://localhost:9443/websockify?token=q");
    assert_eq!(d["headers"], json!(["e2b-traffic-access-token"]));
    assert!(d.get("owner").is_none() && d.get("expires_at").is_none());
    assert_eq!(detail("ws-s")["headers"], json!([]));
    let d = detail("sbx-x");
    assert_eq!(
        (d["owner"].clone(), d["expires_at"].clone()),
        (
            json!("sp-0123"),
            json!(salsa_control::store::rfc3339(expires_at))
        )
    );
    assert_eq!(d["headers"], json!(["e2b-traffic-access-token"]));
    assert_eq!(d["roles"], json!([]));
    assert_eq!(
        entries.iter().find(|e| e.0 == "sbx-x").unwrap().1,
        "sp-0123"
    );
}

/// A client target's sessions end and its client stops when
/// it is removed or given an address, unlike any other target's, and the CLI's help and output
/// say so.
#[test]
fn removing_a_client_target_says_its_client_stops() {
    let dir = tempfile::tempdir().unwrap();
    let state = &dir.path().join("state");
    let stops = "its open sessions end, and its computer's Salsa client is told so";

    salsa(
        state,
        &["target", "add", "desk", "--kind", "vnc", "--client"],
    );
    let removed = salsa(state, &["target", "remove", "desk"]);
    assert!(removed.starts_with("removed target desk\n"), "{removed}");
    assert!(
        removed.contains("desk was a client target, now removed"),
        "{removed}"
    );
    assert!(removed.contains(stops), "{removed}");

    salsa(
        state,
        &["target", "add", "desk", "--kind", "vnc", "--client"],
    );
    let replaced = salsa(
        state,
        &[
            "target",
            "add",
            "desk",
            "--kind",
            "vnc",
            "--host",
            "127.0.0.1",
            "--port",
            "5900",
            "--replace",
        ],
    );
    assert!(
        replaced.contains("desk was a client target, now given an address"),
        "{replaced}"
    );
    assert!(replaced.contains(stops), "{replaced}");

    // Any other target's removal or replacement says nothing of a client.
    let replaced = salsa(
        state,
        &[
            "target",
            "add",
            "desk",
            "--kind",
            "vnc",
            "--host",
            "127.0.0.1",
            "--port",
            "5901",
            "--replace",
        ],
    );
    assert_eq!(replaced, "replaced target desk\n");
    assert_eq!(
        salsa(state, &["target", "remove", "desk"]),
        "removed target desk\n"
    );

    for (args, words) in [
        (
            &["target", "remove", "--help"][..],
            "Running sessions on it end within seconds. A client target's (--client) computer's Salsa client is told it was removed",
        ),
        (
            &["target", "add", "--help"][..],
            "replaced by one with an address is no longer its client's",
        ),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_salsa"))
            .args(args)
            .output()
            .unwrap();
        let help = String::from_utf8(out.stdout)
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(help.contains(words), "{args:?}: {help}");
    }
}

/// `salsa secret set NAME --target T…` with `value` on stdin.
fn set_secret(state: &std::path::Path, name: &str, targets: &[&str], value: &str) {
    use std::io::Write as _;
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_salsa"));
    cmd.args(["secret", "set", name]);
    for t in targets {
        cmd.args(["--target", t]);
    }
    let mut child = cmd
        .arg("--state-dir")
        .arg(state)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(value.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "secret set {name}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The vault's secrets, by name, with their targets: `salsa secret list --json`.
fn secrets(state: &std::path::Path) -> Vec<(String, Value)> {
    let listed: Value = serde_json::from_str(&salsa(state, &["secret", "list", "--json"])).unwrap();
    listed["secrets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["name"].as_str().unwrap().to_owned(), s["targets"].clone()))
        .collect()
}

/// Secrets are bound to targets by name, so `salsa
/// target remove` unbinds the target's, and a new target of its name, made later for another
/// host, has none bound. A secret bound to it alone is removed; one bound to others too stays
/// theirs; another target's is untouched. The output and the audit entry name them.
#[test]
fn a_removed_targets_secrets_arent_bound_to_a_new_target_of_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let state = &dir.path().join("state");
    let add = |host: &str| {
        salsa(
            state,
            &[
                "target",
                "add",
                "web-1",
                "--host",
                host,
                "--port",
                "22",
                "--user",
                "deploy",
                "--host-key",
                PIN,
                "--password-ref",
                "web-1-password",
            ],
        )
    };
    add("10.1.1.1");
    set_secret(state, "web-1-password", &["web-1"], "old-host-password");
    set_secret(state, "shared-pw", &["web-1", "web-2"], "shared-password");
    set_secret(state, "web-2-pw", &["web-2"], "web-2-password");

    let removed = salsa(state, &["target", "remove", "web-1"]);
    assert_eq!(
        removed,
        "removed target web-1\n\
         unbound secret shared-pw from web-1: it stays bound to its other targets\n\
         removed secret web-1-password: it was bound to web-1 alone\n"
    );
    assert_eq!(
        secrets(state),
        [
            ("shared-pw".to_owned(), json!(["web-2"])),
            ("web-2-pw".to_owned(), json!(["web-2"])),
        ]
    );
    let store = Store::open(state).unwrap();
    let entry = store.audit_entries(1).unwrap().pop().unwrap();
    assert_eq!(
        (entry.action.as_str(), entry.subject.as_str(), entry.detail),
        (
            "target.removed",
            "web-1",
            json!({"secrets_unbound": ["shared-pw"], "secrets_removed": ["web-1-password"]})
        )
    );

    // Another admin's new web-1, for another host: no secret is bound to it.
    add("10.2.2.2");
    assert!(
        secrets(state)
            .iter()
            .all(|(_, targets)| !targets.as_array().unwrap().contains(&json!("web-1"))),
        "{:?}",
        secrets(state)
    );
    assert!(
        !state.join("keys/vault/web-1-password.json").exists(),
        "the old host's password is gone from the vault"
    );

    // A target nothing is bound to says nothing of secrets; no such target is refused.
    assert_eq!(
        salsa(state, &["target", "remove", "web-1"]),
        "removed target web-1\n"
    );
    let out = Command::new(env!("CARGO_BIN_EXE_salsa"))
        .args(["target", "remove", "web-1", "--state-dir"])
        .arg(state)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("no target named web-1"));
    assert_eq!(secrets(state).len(), 2);
}

/// The rich clipboard: `salsa target add`'s `--clipboard-formats` and
/// `--clipboard-max-image-bytes` reach the store and `target.added`'s detail, a replacement
/// without them has the defaults again, and a value out of their range is refused.
#[test]
fn target_add_takes_the_clipboard_formats_and_image_limit() {
    let dir = tempfile::tempdir().unwrap();
    let state = &dir.path().join("state");
    let add = [
        "target", "add", "v", "--kind", "vnc", "--host", "10.9.8.7", "--port", "5900",
    ];
    let policy = |state: &std::path::Path| {
        let store = Store::open(state).unwrap();
        let listed = store.list_targets().unwrap();
        let t = &listed[0].target;
        (t.clipboard.formats(), t.clipboard.max_image_bytes)
    };

    let mut args = add.to_vec();
    args.extend([
        "--clipboard-formats",
        "text-image",
        "--clipboard-max-image-bytes",
        "4096",
    ]);
    salsa(state, &args);
    assert_eq!(policy(state), ("text-image", 4096));
    let detail = &added(&Store::open(state).unwrap())[0].2;
    assert_eq!(detail["clipboard_formats"], "text-image");
    assert_eq!(detail["clipboard_max_image_bytes"], 4096);

    let mut args = add.to_vec();
    args.push("--replace");
    salsa(state, &args);
    assert_eq!(policy(state), ("text-html-image", 8 * 1024 * 1024));

    for bad in [
        ["--clipboard-formats", "html"],
        ["--clipboard-max-image-bytes", "0"],
        ["--clipboard-max-image-bytes", "8388609"],
    ] {
        let mut args = add.to_vec();
        args.push("--replace");
        args.extend(bad);
        let out = Command::new(env!("CARGO_BIN_EXE_salsa"))
            .args(&args)
            .arg("--state-dir")
            .arg(state)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{bad:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(bad[0]), "{bad:?}: {err}");
    }
    assert_eq!(policy(state), ("text-html-image", 8 * 1024 * 1024));
}

/// `--cert-ca FILE` names a vnc target's CA for VeNCrypt (`-` reads stdin,
/// `webpki` the web PKI's roots), which `target list --json` shows as its host_ca; it is refused
/// beside `--cert-sha256`, and on an ssh target before its file is read.
#[test]
fn target_add_takes_a_vnc_targets_ca() {
    let dir = tempfile::tempdir().unwrap();
    let state = &dir.path().join("state");
    let key = rcgen::KeyPair::generate().unwrap();
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let pem = params.self_signed(&key).unwrap().pem();
    let file = dir.path().join("lab-ca.pem");
    std::fs::write(&file, &pem).unwrap();
    let file = file.to_str().unwrap();
    let add = [
        "target", "add", "v", "--kind", "vnc", "--host", "vnc.lan", "--port", "5900",
    ];
    let listed = |state: &std::path::Path| {
        let list: Value =
            serde_json::from_str(&salsa(state, &["target", "list", "--json"])).unwrap();
        let row = list["targets"][0].clone();
        (row["host_ca"].clone(), row["cert_sha256"].clone())
    };

    let mut args = add.to_vec();
    args.extend(["--cert-ca", file]);
    salsa(state, &args);
    assert_eq!(listed(state), (json!(pem.trim()), Value::Null));
    let mut args = add.to_vec();
    args.extend(["--replace", "--cert-ca", "webpki"]);
    salsa(state, &args);
    assert_eq!(listed(state), (json!("webpki"), Value::Null));

    let refused = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_salsa"))
            .args(args)
            .arg("--state-dir")
            .arg(state)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{args:?}");
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let mut args = add.to_vec();
    args.extend(["--replace", "--cert-ca", file, "--cert-sha256", CERT]);
    let err = refused(&args);
    assert!(
        err.contains("--cert-ca") && err.contains("--cert-sha256"),
        "{err}"
    );
    let err = refused(&[
        "target",
        "add",
        "s",
        "--host",
        "10.9.8.7",
        "--port",
        "22",
        "--user",
        "u",
        "--host-key",
        PIN,
        "--cert-ca",
        "/nonexistent",
    ]);
    assert!(err.contains("--cert-ca is for vnc targets"), "{err}");
    std::fs::write(dir.path().join("key.pem"), key.serialize_pem()).unwrap();
    let mut args = add.to_vec();
    let key_file = dir.path().join("key.pem");
    args.extend(["--replace", "--cert-ca", key_file.to_str().unwrap()]);
    let err = refused(&args);
    assert!(
        err.contains("--cert-ca: the CA certificates hold a PRIVATE KEY block"),
        "{err}"
    );
    assert_eq!(listed(state), (json!("webpki"), Value::Null));
}

/// `--group` puts a target in a folder, made with its parents; `--replace`
/// without it takes it out; a path no folder could have is refused, naming the flag.
#[test]
fn target_add_puts_a_target_in_a_folder() {
    let dir = tempfile::tempdir().unwrap();
    let state = &dir.path().join("state");
    let add = [
        "target", "add", "v", "--kind", "vnc", "--host", "10.9.8.7", "--port", "5900",
    ];
    let group = |state: &std::path::Path| {
        let store = Store::open(state).unwrap();
        store.list_targets().unwrap()[0].group.clone()
    };
    let mut args = add.to_vec();
    args.extend(["--group", "floor-3/east"]);
    salsa(state, &args);
    assert_eq!(group(state).as_deref(), Some("floor-3/east"));
    let store = Store::open(state).unwrap();
    let top = store.admin_groups_page("", None, 10).unwrap();
    assert_eq!(top.len(), 1);
    assert_eq!((top[0].path.as_str(), top[0].groups), ("floor-3", 1));
    drop(store);
    let detail = &added(&Store::open(state).unwrap())[0].2;
    assert_eq!(detail["group"], "floor-3/east");

    let mut args = add.to_vec();
    args.push("--replace");
    salsa(state, &args);
    assert_eq!(group(state), None);
    assert!(
        added(&Store::open(state).unwrap())[1]
            .2
            .get("group")
            .is_none()
    );

    for bad in ["Floor 3", "a/", "a/b/c/d/e/f/g/h/i"] {
        let mut args = add.to_vec();
        args.extend(["--replace", "--group", bad]);
        let out = Command::new(env!("CARGO_BIN_EXE_salsa"))
            .args(&args)
            .arg("--state-dir")
            .arg(state)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{bad:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("--group"), "{bad:?}: {err}");
    }
}

/// `salsa template list` gives a target's field
/// templates' names and when they were registered (their bodies are sealed by the edge), and
/// `salsa template remove` removes one, audited as the admin API's removal is; a template or a
/// target that isn't there is refused.
#[test]
fn a_targets_field_templates_are_listed_and_removed() {
    use salsa_control::field_templates::FieldTemplateRow;

    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let mut store = Store::open(&state).unwrap();
    for t in ["desk", "other"] {
        let mut v = input(t, TargetKind::Vnc);
        v.port = Some(5900);
        store.add_target(&v.check().unwrap(), false, 1).unwrap();
    }
    for (target, name) in [
        ("desk", "login-otp"),
        ("desk", "admin-otp"),
        ("other", "login-otp"),
    ] {
        let row = FieldTemplateRow {
            target: target.into(),
            name: name.into(),
            body: b"sealed".to_vec(),
            created_at: 1_766_000_000,
        };
        store
            .put_field_template_if(&row, |_, _| Ok::<(), ()>(()))
            .unwrap()
            .unwrap();
    }
    drop(store);

    let at = "2025-12-17T19:33:20Z";
    let listed: Value =
        serde_json::from_str(&salsa(&state, &["template", "list", "desk", "--json"])).unwrap();
    assert_eq!(
        listed,
        json!({"templates": [
            {"name": "admin-otp", "created_at": at},
            {"name": "login-otp", "created_at": at},
        ]})
    );
    let table = salsa(&state, &["template", "list", "desk"]);
    assert!(table.starts_with("NAME"), "{table}");
    assert!(table.contains("login-otp") && table.contains(at), "{table}");

    assert_eq!(
        salsa(&state, &["template", "remove", "desk", "login-otp"]),
        "removed field template login-otp from desk\n"
    );
    let store = Store::open(&state).unwrap();
    let names = |t: &str| -> Vec<String> {
        store
            .field_templates(t)
            .unwrap()
            .into_iter()
            .map(|r| r.name)
            .collect()
    };
    assert_eq!(names("desk"), ["admin-otp"]);
    // Another target's of that name stays.
    assert_eq!(names("other"), ["login-otp"]);
    let removed: Vec<_> = store
        .audit_entries(0)
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "field_template.removed")
        .map(|e| (e.subject, e.detail))
        .collect();
    assert_eq!(removed, [("desk".to_owned(), json!({"name": "login-otp"}))]);

    for (args, said) in [
        (
            &["template", "remove", "desk", "login-otp"][..],
            "no field template login-otp on desk",
        ),
        (&["template", "list", "gone"][..], "no target gone"),
        (
            &["template", "remove", "gone", "admin-otp"][..],
            "no target gone",
        ),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_salsa"))
            .args(args)
            .arg("--state-dir")
            .arg(&state)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(err, format!("salsa template: {said}\n"), "{args:?}");
    }
}

/// A login-mode `salsa serve` on a state directory of its own, with a service principal that is
/// an admin (role `admin`, `[admin] roles`' default) and one that isn't (role `ops`), and their
/// agent files: for `salsa target` and `salsa secret` over HTTP.
struct Served {
    server: std::process::Child,
    /// `https://localhost:PORT`.
    url: String,
    state: std::path::PathBuf,
    admin: std::path::PathBuf,
    admin_id: String,
    other: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

impl Served {
    fn start() -> Self {
        use std::io::BufRead as _;
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let web = dir.path().join("web");
        std::fs::create_dir_all(web.join("app")).unwrap();
        std::fs::write(web.join("app/index.html"), "<div></div>").unwrap();
        let config = dir.path().join("salsa.toml");
        std::fs::write(&config, "").unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let url = format!("https://localhost:{port}");
        let mut server = Command::new(env!("CARGO_BIN_EXE_salsa"))
            .args(["serve", "--listen", &format!("127.0.0.1:{port}")])
            .args(["--public-url", &url, "--state-dir"])
            .arg(&state)
            .arg("--web-root")
            .arg(&web)
            .arg("--config")
            .arg(&config)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        std::io::BufReader::new(server.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert!(line.contains("\"listening\""), "{line:?}");
        // Each principal as its admin makes it: a key, then the principal, then its file.
        let principal = |name: &str, role: &str| {
            let key = dir.path().join(format!("{name}.pem"));
            let jwk = dir.path().join(format!("{name}.jwk"));
            let out = Command::new(env!("CARGO_BIN_EXE_salsa"))
                .args(["principal", "keygen"])
                .arg(&key)
                .output()
                .unwrap();
            assert!(out.status.success());
            std::fs::write(&jwk, out.stdout).unwrap();
            let added = salsa(
                &state,
                &[
                    "principal",
                    "add",
                    name,
                    "--jwk",
                    jwk.to_str().unwrap(),
                    "--role",
                    role,
                ],
            );
            let id = added
                .split_once('(')
                .and_then(|(_, id)| id.split_once(')'))
                .unwrap()
                .0
                .to_owned();
            let file = dir.path().join(format!("{name}.json"));
            std::fs::write(
                &file,
                json!({
                    "url": url,
                    "principal": name,
                    "key_file": key,
                    "ca_file": state.join("tls/cert.pem"),
                })
                .to_string(),
            )
            .unwrap();
            (file, id)
        };
        let (admin, admin_id) = principal("inventory", "admin");
        let (other, _) = principal("reader", "ops");
        Self {
            server,
            url,
            state,
            admin,
            admin_id,
            other,
            _dir: dir,
        }
    }

    /// `GET path` on the admin API as the admin principal: the status and the JSON.
    async fn get(&self, path: &str) -> (u16, Value) {
        let url = format!("{}{path}", self.url);
        let auth = salsa_dev::agent::auth_headers(&self.admin, "GET", &url)
            .await
            .unwrap();
        let headers: Vec<(&str, &str)> =
            auth.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
        let (status, body) =
            salsa_dev::client::http_request(&self.url, "GET", path, &headers, None, true)
                .await
                .unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }
}

/// `salsa ARGS --agent-file FILE`, with `input` on stdin: its exit status, stdout and stderr.
fn over_http(file: &std::path::Path, args: &[&str], input: Option<&str>) -> (i32, String, String) {
    use std::io::Write as _;
    let mut child = Command::new(env!("CARGO_BIN_EXE_salsa"))
        .args(args)
        .arg("--agent-file")
        .arg(file)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    if let Some(input) = input {
        stdin.write_all(input.as_bytes()).unwrap();
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

/// `salsa target code` prints the command whole, with the address the server is at and the
/// SHA-256 of the certificate it serves: before any server ran on the directory, it says it can't.
#[test]
fn a_code_comes_with_the_servers_own_address_and_pin() {
    let code = |state: &std::path::Path| {
        salsa(
            state,
            &[
                "target", "add", "desk", "--kind", "vnc", "--client", "--role", "ops",
            ],
        );
        salsa(state, &["target", "code", "desk"])
    };
    let dir = tempfile::tempdir().unwrap();
    let none = code(&dir.path().join("state"));
    assert!(none.contains("address isn't known here"), "{none}");

    let served = Served::start();
    let printed = code(&served.state);
    let cert = salsa_edge::tls::read_cert_info(&served.state.join("tls/cert.pem")).unwrap();
    let first = printed.lines().next().unwrap();
    let command = format!(
        "\n  ./salsa-client enrol {} {first} --pin {}\n",
        served.url, cert.sha256
    );
    assert!(printed.contains(&command), "{printed}");
}

/// `salsa target` and `salsa secret` with `--agent-file` work on a running
/// server through the admin API, as an admin service principal from anywhere: `target list
/// --json` is `admin_target_list` with every page, its table the state directory's; an add, a
/// folder, a replace and a remove, and a secret set, replaced, listed and removed, are the
/// server's, audited as the principal. A principal that isn't an admin is refused with the reason,
/// and changes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn target_and_secret_work_on_a_running_server_over_http() {
    const HOST_KEY: &str = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let s = Served::start();
    let ok = |args: &[&str], input: Option<&str>| {
        let (code, out, err) = over_http(&s.admin, args, input);
        assert_eq!(code, 0, "{args:?}: {err}");
        assert_eq!(err, "", "{args:?}");
        out
    };

    // A target in a folder, and a desktop whose password the vault holds.
    let ssh = [
        "target",
        "add",
        "web1",
        "--host",
        "10.0.0.9",
        "--port",
        "22",
        "--user",
        "deploy",
        "--host-key",
        HOST_KEY,
        "--role",
        "ops",
        "--tag",
        "prod",
    ];
    let mut in_folder = ssh.to_vec();
    in_folder.extend(["--group", "floor-3/east"]);
    assert_eq!(ok(&in_folder, None), "added target web1\n");
    let desk = [
        "target",
        "add",
        "desk",
        "--kind",
        "vnc",
        "--host",
        "10.0.0.5",
        "--port",
        "5900",
        "--password-ref",
        "desk-pw",
        "--role",
        "ops",
    ];
    assert_eq!(ok(&desk, None), "added target desk\n");
    let set = ["secret", "set", "desk-pw", "--target", "desk"];
    assert_eq!(
        ok(&set, Some("hunter22hunter\n")),
        "set secret desk-pw for desk\n"
    );
    let (_, web1) = s.get("/api/v1/admin/targets/web1").await;
    assert_eq!(web1["group"], "floor-3/east", "{web1}");
    assert_eq!(web1["settings"]["tags"], json!(["prod"]));
    assert_eq!(web1["source"], "api");

    // An add of a name there is refused, saying how to replace it; --replace replaces every
    // field and the folder (none without --group).
    let (code, _, err) = over_http(&s.admin, &ssh, None);
    assert_eq!(code, 1);
    assert_eq!(
        err,
        "salsa target: exists: a target named web1 exists: use --replace to replace it\n"
    );
    let mut moved = ssh.to_vec();
    moved[6] = "2222";
    moved.push("--replace");
    assert_eq!(ok(&moved, None), "replaced target web1\n");
    let (_, web1) = s.get("/api/v1/admin/targets/web1").await;
    assert_eq!(web1["settings"]["address"]["port"], 2222, "{web1}");
    assert_eq!(web1["group"], Value::Null);
    let replace = ["secret", "set", "desk-pw", "--target", "desk", "--replace"];
    assert_eq!(
        ok(&replace, Some("other-value-1")),
        "replaced secret desk-pw for desk\n"
    );

    // More than a page: the list is admin_target_list's pages, the table the state directory's.
    let mut store = Store::open(&s.state).unwrap();
    for i in 0..60 {
        let entry = input(&format!("bulk-{i:02}"), TargetKind::Ssh)
            .check()
            .unwrap();
        store.add_target(&entry, false, 1).unwrap();
    }
    drop(store);
    let (status, first) = s.get("/api/v1/admin/targets").await;
    assert_eq!(status, 200, "{first}");
    let cursor = first["next_cursor"].as_str().expect("a second page");
    let (_, second) = s
        .get(&format!("/api/v1/admin/targets?cursor={cursor}"))
        .await;
    assert_eq!(second["next_cursor"], Value::Null);
    let mut items = first["items"].as_array().unwrap().clone();
    items.extend(second["items"].as_array().unwrap().iter().cloned());
    assert_eq!(items.len(), 62);
    let listed: Value = serde_json::from_str(&ok(&["target", "list", "--json"], None)).unwrap();
    assert_eq!(listed, json!({"items": items, "next_cursor": null}));
    assert_eq!(
        ok(&["target", "list"], None),
        salsa(&s.state, &["target", "list"])
    );
    let (_, vault) = s.get("/api/v1/admin/secrets").await;
    let listed: Value = serde_json::from_str(&ok(&["secret", "list", "--json"], None)).unwrap();
    assert_eq!(listed, vault);
    assert_eq!(listed["items"][0]["targets"], json!(["desk"]));
    assert!(ok(&["secret", "list"], None).contains("desk-pw  desk  "));

    // A principal that isn't an admin is refused, with why, and writes nothing.
    let refused = "forbidden: you aren't an admin of this server: the service principal reader \
                   holds no role that the server's [admin] roles or [admin] sysadmin_roles lists \
                   (an admin of the server gives it one, as salsa principal add --role admin \
                   does)\n";
    let mut other = desk.to_vec();
    other[2] = "desk-2";
    for (args, input, what) in [
        (&["target", "list", "--json"][..], None, "target"),
        (&other[..], None, "target"),
        (&["target", "remove", "web1"][..], None, "target"),
        (
            &["secret", "set", "x-pw", "--target", "desk"][..],
            Some("a-long-value"),
            "secret",
        ),
        (&["secret", "remove", "desk-pw"][..], None, "secret"),
    ] {
        let (code, out, err) = over_http(&s.other, args, input);
        assert_eq!((code, out.as_str()), (1, ""), "{args:?}");
        assert_eq!(err, format!("salsa {what}: {refused}"), "{args:?}");
    }
    let (_, after) = s.get("/api/v1/admin/targets?q=desk").await;
    assert_eq!(after["items"].as_array().unwrap().len(), 1, "{after}");

    // Removing: the secret bound to desk alone goes with it, as the API removes it.
    assert_eq!(
        ok(&["target", "remove", "web1"], None),
        "removed target web1\n"
    );
    assert_eq!(s.get("/api/v1/admin/targets/web1").await.0, 404);
    let (code, _, err) = over_http(&s.admin, &["target", "remove", "web1"], None);
    assert_eq!(
        (code, err.as_str()),
        (1, "salsa target: not_found: no target web1\n")
    );
    assert_eq!(
        ok(&["secret", "remove", "desk-pw"], None),
        "removed secret desk-pw\n"
    );
    assert_eq!(secrets(&s.state), Vec::new());

    // The server audited each change as the principal.
    let store = Store::open(&s.state).unwrap();
    let entries = store.audit_entries(0).unwrap();
    let by = |action: &str, subject: &str| {
        entries
            .iter()
            .filter(|e| e.action == action && e.subject == subject)
            .map(|e| e.actor.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        by("target.added", "web1"),
        [s.admin_id.as_str(), s.admin_id.as_str()]
    );
    assert_eq!(by("target.removed", "web1"), [s.admin_id.as_str()]);
    assert_eq!(
        by("secret.set", "desk-pw"),
        [s.admin_id.as_str(), s.admin_id.as_str()]
    );
}
