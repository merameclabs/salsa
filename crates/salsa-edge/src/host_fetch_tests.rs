// `admin_host_fetch` through the router, in login mode, its adapter a stand-in
// that answers `Fetch` with what `DIR/answer` holds (the real adapter's fetch has its own tests in
// salsa-adapter's fetch_tests.rs, and the e2e test runs the whole path against the test sshd).

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use salsa_ipc::{FailCode, FetchKind, FromAdapter, HostIdentity, ToAdapter};
use serde_json::{Value, json};

use super::*;
use crate::app_api::tests::{
    Answer, LOGIN_HOST, SO, call, h, login_state, ok, problem, signed_in, with,
};

/// A message's datagram, as the IPC sends it.
async fn datagram<M: salsa_ipc::Message>(message: &M) -> Vec<u8> {
    let (ours, theirs) = salsa_ipc::IpcSocket::pair().unwrap();
    let theirs = salsa_ipc::IpcSocket::from_owned(theirs).unwrap();
    theirs.send(message).await.unwrap();
    let mut buf = [0u8; 2048];
    let n = ours.recv_datagram(&mut buf).await.unwrap();
    buf[..n].to_vec()
}

/// A stand-in adapter: it logs each `Fetch` to `DIR/log` and answers it with `DIR/answer`'s
/// bytes (a datagram, in hex), then exits.
async fn stand_in(dir: &Path) -> PathBuf {
    let python = salsa_devkit::testenv::which("python3").expect("python3 is in the dev shell");
    let fetch = datagram(&ToAdapter::Fetch {
        kind: FetchKind::Ssh,
        host: String::new(),
        port: 0,
    })
    .await[1];
    let script = dir.join("stand-in");
    std::fs::write(
        &script,
        format!(
            r#"#!{python} -I
import socket
ipc = socket.socket(fileno=3)
ipc.send(bytes([0, {version}]))
while True:
    d = ipc.recv(65536)
    if not d: break
    if d == bytes([0, {version}]): continue
    if d[1] == {fetch}:
        open({log:?}, "a").write("fetch\n")
        ipc.send(bytes.fromhex(open({answer:?}).read()))
        break
"#,
            python = python.display(),
            version = salsa_ipc::IPC_VERSION,
            log = dir.join("log").display().to_string(),
            answer = dir.join("answer").display().to_string(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

/// Makes the stand-in answer `message`.
async fn answer(dir: &Path, message: &FromAdapter) {
    let hex: String = datagram(message)
        .await
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    std::fs::write(dir.join("answer"), hex).unwrap();
}

async fn post(app: &Router, cookie: &(&'static str, String), body: Value) -> Answer {
    let mut headers = with(&h(&[("host", LOGIN_HOST), SO]), std::slice::from_ref(cookie));
    headers.push(("content-type", "application/json".to_owned()));
    call(
        app,
        "POST",
        "/api/v1/admin/host-fetch",
        &headers,
        Some(body.to_string()),
    )
    .await
}

#[tokio::test]
async fn an_admin_fetches_a_hosts_key_and_certificate_for_a_pin() {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, _root, _) = login_state().await;
    let mut config = (*state.config).clone();
    config.targets.admin_roles = vec!["admin".into()];
    state.config = std::sync::Arc::new(config);
    state.supervisor = crate::supervisor::in_process(stand_in(dir.path()).await).await;
    let (dave, dave_id) = signed_in(&state, "dave", &["admin"]).await;
    let (alice, _) = signed_in(&state, "alice", &["ops"]).await;
    let app = crate::http::router(state.clone());
    let ssh = json!({"kind": "ssh", "host": "db.example", "port": 22});

    // Not an admin: 403, before anything is asked or audited.
    problem(&post(&app, &alice, ssh.clone()).await, 403, "forbidden", &[]);
    // A body that isn't a HostFetchRequest: 400, each member named.
    let bad = post(&app, &dave, json!({"kind": "vnc", "host": "", "port": 0})).await;
    problem(
        &bad,
        400,
        "invalid_request",
        &[("body", "/kind"), ("body", "/host"), ("body", "/port")],
    );
    assert!(!dir.path().join("log").exists(), "nothing was asked");

    // An SSH host's key.
    let key = HostIdentity::SshKey {
        algorithm: "ssh-ed25519".into(),
        fingerprint: format!("SHA256:{}", "k".repeat(43)),
    };
    answer(dir.path(), &FromAdapter::Fetched(key)).await;
    let got = post(&app, &dave, ssh.clone()).await;
    assert_eq!(
        ok(&got),
        &json!({"kind": "ssh", "host": "db.example", "port": 22, "rdp": null,
                "ssh": {"algorithm": "ssh-ed25519", "fingerprint": format!("SHA256:{}", "k".repeat(43))}})
    );

    // An RDP host's certificate.
    let cert = HostIdentity::RdpCertificate {
        sha256: "ab".repeat(32),
        subject: "CN=win.corp.example".into(),
        issuer: "CN=win.corp.example".into(),
        not_before: "2026-01-01T00:00:00Z".into(),
        not_after: "2026-07-01T00:00:00Z".into(),
    };
    answer(dir.path(), &FromAdapter::Fetched(cert)).await;
    let rdp = json!({"kind": "rdp", "host": "10.0.0.5", "port": 3389});
    let got = post(&app, &dave, rdp).await;
    let got = ok(&got);
    assert_eq!(got["ssh"], Value::Null);
    assert_eq!(got["rdp"]["sha256"], "ab".repeat(32));
    assert_eq!(got["rdp"]["not_after"], "2026-07-01T00:00:00Z");

    // The destination policy's refusal is 403 target_denied; a host that doesn't answer, 503.
    let denied = FromAdapter::Failed {
        code: FailCode::TargetDenied,
        message: "meta.example:22: the destination policy denies 169.254.169.254 (metadata)".into(),
    };
    answer(dir.path(), &denied).await;
    problem(&post(&app, &dave, ssh.clone()).await, 403, "target_denied", &[]);
    let unreachable = FromAdapter::Failed {
        code: FailCode::TargetUnreachable,
        message: "db.example:22: connection refused".into(),
    };
    answer(dir.path(), &unreachable).await;
    let refused = post(&app, &dave, ssh.clone()).await;
    problem(&refused, 503, "target_unavailable", &[]);
    assert!(
        refused.json["detail"]
            .as_str()
            .is_some_and(|d| d.contains("connection refused")),
        "{refused:?}"
    );

    // Each fetch the admin asked for is audited as them, before it connects.
    state.audit.written().await;
    let entries = state.db.run(|s| s.audit_entries(0)).await.unwrap();
    let fetched: Vec<_> = entries
        .into_iter()
        .filter(|e| e.action == "target.fetched")
        .map(|e| (e.actor, e.subject, e.detail))
        .collect();
    assert_eq!(fetched.len(), 4, "{fetched:?}");
    assert_eq!(
        fetched[0],
        (
            dave_id.clone(),
            "db.example:22".to_owned(),
            json!({"kind": "ssh", "host": "db.example", "port": 22})
        )
    );
    assert_eq!(fetched[1].1, "10.0.0.5:3389");
    let asked = std::fs::read_to_string(dir.path().join("log")).unwrap();
    assert_eq!(asked.lines().count(), 4, "{asked}");
}
