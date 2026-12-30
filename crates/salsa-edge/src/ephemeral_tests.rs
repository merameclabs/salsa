//! `session_open{ephemeral}`.

use std::path::{Path, PathBuf};

use salsa_control::Principal;
use salsa_ipc::{FailCode, FromAdapter};
use serde_json::{Value, json};

use crate::AppState;
use crate::kills_tests::call;
use crate::mcp::tools;
use crate::sandboxes::testing::row;

const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";
const SANDBOXES: &str = "[sandboxes]\ndomains = [\"*.sbx.test\"]\ncidrs = [\"127.0.0.1/32\"]\n";

/// A fake adapter that answers an `OpenExec` with `reply` (and every other message with nothing).
fn adapter_answering(dir: &Path, reply: &FromAdapter) -> PathBuf {
    let python = salsa_devkit::testenv::which("python3").expect("python3 is in the dev shell");
    let script = dir.join("answering-adapter");
    let reply = salsa_ipc::hex(&salsa_ipc::encode(reply).unwrap());
    std::fs::write(
        &script,
        format!(
            "#!{python} -I\n\
             import socket\n\
             ipc = socket.socket(fileno=3)\n\
             ipc.send(bytes([0, {version}]))\n\
             while True:\n\
             \x20   d = ipc.recv(1 << 20)\n\
             \x20   if not d:\n\
             \x20       break\n\
             \x20   if d[:2] == bytes([0, {open_exec}]):\n\
             \x20       ipc.send(bytes([0]) + bytes.fromhex('{reply}'))\n",
            python = python.display(),
            version = salsa_ipc::IPC_VERSION,
            open_exec = salsa_ipc::tag::<salsa_ipc::ToAdapter>("OpenExec"),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    script
}

/// A `--dev` edge with `[sandboxes]` and the adapter `program`.
async fn edge(dir: &Path, program: PathBuf) -> AppState {
    let config = crate::EdgeConfig {
        web_root: Some(dir.to_path_buf()),
        state_dir: dir.join("state"),
        targets: crate::config::Config::parse(SANDBOXES, Path::new(".")).unwrap(),
        dev: true,
        ..crate::EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process(program).await;
    crate::test_state(config, supervisor).await
}

fn ssh_eph(url: &str, key: &str) -> Value {
    json!({"ephemeral": {"kind": "ssh", "url": url, "user": "u", "host_key_sha256": PIN}, "open_key": key})
}

fn removed_reasons(state: &AppState, name: &str) -> Vec<Value> {
    salsa_control::Store::open(&state.config.state_dir)
        .unwrap()
        .audit_entries(0)
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "target.removed" && e.subject == name)
        .map(|e| e.detail["reason"].clone())
        .collect()
}

/// Waits up to 2 s for `f`.
async fn until(mut f: impl FnMut() -> bool) -> bool {
    for _ in 0..200 {
        if f() {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    false
}

/// Exactly one of target and ephemeral; a connector token's ephemeral is
/// forbidden; MCP's checks of ephemeral's object.
#[tokio::test(flavor = "current_thread")]
async fn session_open_takes_target_or_ephemeral() {
    let dir = tempfile::tempdir().unwrap();
    let (program, _) = crate::binding_tests::job_adapter(dir.path());
    let state = edge(dir.path(), program).await;
    let dev = || Principal::Dev;
    let refused = |sc: &Value| {
        (
            sc["code"].as_str().unwrap_or_default().to_owned(),
            sc["message"].as_str().unwrap_or_default().to_owned(),
        )
    };
    let mut both = ssh_eph("tcp://127.0.0.1:2222", "k");
    both["target"] = json!("dev-ssh");
    let (sc, error) = call(&state, dev(), "session_open", both).await;
    assert!(error);
    assert_eq!(
        refused(&sc),
        (
            "invalid_request".into(),
            "give target or ephemeral, not both".into()
        )
    );
    let (sc, error) = call(&state, dev(), "session_open", json!({"open_key": "k"})).await;
    assert!(error);
    assert_eq!(
        refused(&sc),
        (
            "invalid_request".into(),
            "give target or ephemeral. You may open no target".into()
        )
    );
    for (ephemeral, why) in [
        (json!("tcp://127.0.0.1:1"), "ephemeral must be an object"),
        (json!({"kind": "vnc"}), "url is required"),
        (
            json!({"kind": "vnc", "url": "wss://a.sbx.test/", "headers": {"x": "y"}}),
            "unknown field \"headers\"",
        ),
        (
            json!({"kind": "vnc", "url": "wss://a.sbx.test/", "password": "p"}),
            "unknown field \"password\"",
        ),
        (
            json!({"kind": "vnc", "url": "ws://a.sbx.test/"}),
            "its scheme must be wss",
        ),
        (
            json!({"kind": "vnc", "url": "wss://a.sbx.test/", "name": "box"}),
            "must match ^sbx-",
        ),
        (
            json!({"kind": "ssh", "url": "wss://a.sbx.test/"}),
            "an ssh sandbox needs user",
        ),
        (
            json!({"kind": "vnc", "url": "wss://a.sbx.test/", "ttl_ms": 1}),
            "ttl_ms must be",
        ),
    ] {
        let (sc, error) = call(
            &state,
            dev(),
            "session_open",
            json!({"ephemeral": ephemeral, "open_key": "k"}),
        )
        .await;
        assert!(error, "{ephemeral}");
        let (code, message) = refused(&sc);
        assert_eq!(code, "invalid_request", "{ephemeral}: {message}");
        assert!(message.contains(why), "{ephemeral}: {message}");
    }
    // A connector token's is forbidden, and registers nothing.
    let connector = Principal::Connector(Box::new(salsa_control::ConnectorPrincipal::new(
        salsa_control::oauth::connector::ConnectorToken {
            id: "ct-0000000000000000000000a2".into(),
            user_id: "u-0000000000000000000000a3".into(),
            name: "demo".into(),
            audience: "https://localhost:8443".into(),
            tools: vec!["session_open".into()],
            targets: vec!["dev-ssh".into()],
            created_at: 0,
            expires_at: i64::MAX,
            last_used_at: None,
        },
    )));
    let (sc, error) = call(
        &state,
        connector,
        "session_open",
        ssh_eph("tcp://127.0.0.1:2222", "c"),
    )
    .await;
    assert!(error);
    assert_eq!(refused(&sc).0, "forbidden");
    let names = salsa_control::Store::open(&state.config.state_dir)
        .unwrap()
        .sandbox_targets()
        .unwrap();
    assert!(names.is_empty(), "{names:?}");
}

/// The result's target and `expires_at` (after target, and in the line); the
/// target goes at the session's close, at a kill, with an open that fails; and the session ends
/// when its target expires.
#[tokio::test(flavor = "current_thread")]
async fn an_ephemeral_session_registers_its_target_and_removes_it_at_the_end() {
    let dir = tempfile::tempdir().unwrap();
    let (program, _) = crate::binding_tests::job_adapter(dir.path());
    let state = edge(dir.path(), program).await;
    let (sc, error) = call(
        &state,
        Principal::Dev,
        "session_open",
        ssh_eph("tcp://127.0.0.1:2222", "e-1"),
    )
    .await;
    assert!(!error, "{sc}");
    let target = sc["target"].as_str().unwrap().to_owned();
    assert!(
        target.len() == 20
            && target.starts_with("sbx-")
            && target[4..].bytes().all(|b| b.is_ascii_hexdigit()),
        "{target}"
    );
    let keys: Vec<&String> = sc.as_object().unwrap().keys().collect();
    let at = |k: &str| keys.iter().position(|x| *x == k).unwrap();
    assert_eq!(at("expires_at"), at("target") + 1, "{keys:?}");
    let expires = salsa_control::store::parse_rfc3339(sc["expires_at"].as_str().unwrap()).unwrap();
    assert!(
        (salsa_control::store::now() + 3590..=salsa_control::store::now() + 3601)
            .contains(&expires)
    );
    let line = tools::line("session_open", sc.as_object().unwrap());
    assert!(
        line.contains(&format!(
            "target={target} expires_at={}",
            sc["expires_at"].as_str().unwrap()
        )),
        "{line}"
    );
    let row = row(&state, &target).await.unwrap();
    assert_eq!(row.sandbox.unwrap().owner, "dev");
    // A target open's result has no expires_at.
    let handle = sc["handle"].as_str().unwrap().to_owned();
    // session_close: the target goes, session_ended.
    let (sc, error) = call(
        &state,
        Principal::Dev,
        "session_close",
        json!({"handle": handle}),
    )
    .await;
    assert!(!error, "{sc}");
    assert!(until(|| removed_reasons(&state, &target) == [json!("session_ended")]).await);
    assert!(!state.keys.holds(&target));

    // A kill (every session of the principal closed): its target goes too.
    let (sc, _) = call(
        &state,
        Principal::Dev,
        "session_open",
        ssh_eph("tcp://127.0.0.1:2223", "e-2"),
    )
    .await;
    let killed = sc["target"].as_str().unwrap().to_owned();
    assert_eq!(state.agents.close_all("dev"), 1);
    assert!(until(|| removed_reasons(&state, &killed) == [json!("session_ended")]).await);

    // Its target's expiry ends the session.
    let (sc, _) = call(
        &state,
        Principal::Dev,
        "session_open",
        ssh_eph("tcp://127.0.0.1:2224", "e-3"),
    )
    .await;
    let (expiring, h) = (
        sc["target"].as_str().unwrap().to_owned(),
        sc["handle"].as_str().unwrap().to_owned(),
    );
    crate::sandboxes::remove(
        &state,
        &expiring,
        salsa_control::inventory::SandboxRow::Any,
        crate::sandboxes::Reason::Expired,
    )
    .await
    .unwrap();
    assert!(until(|| state.agents.by_handle(&h).is_none()).await);
    let (sc, error) = call(
        &state,
        Principal::Dev,
        "shell_run",
        json!({"handle": h, "cmd": "true"}),
    )
    .await;
    assert!(error);
    assert_eq!(sc["code"], "session_expired");
    // Only expired: the session's end finds the target gone already.
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(removed_reasons(&state, &expiring), [json!("expired")]);

    // An open that fails leaves no row.
    let dir = tempfile::tempdir().unwrap();
    let failing = adapter_answering(
        dir.path(),
        &FromAdapter::Failed {
            code: FailCode::TargetUnreachable,
            message: "127.0.0.1:1: connection refused".into(),
        },
    );
    let state = edge(dir.path(), failing).await;
    let (sc, error) = call(
        &state,
        Principal::Dev,
        "session_open",
        ssh_eph("tcp://127.0.0.1:1", "f-1"),
    )
    .await;
    assert!(error);
    assert_eq!(sc["code"], "target_unavailable");
    let rows = salsa_control::Store::open(&state.config.state_dir)
        .unwrap()
        .sandbox_targets()
        .unwrap();
    assert!(rows.is_empty(), "{rows:?}");
}

/// A session's end removes the registration it made, and
/// nothing registered since under its name: another principal's, after an admin removed the
/// session's target, keeps its row and its held values; and of its owner's two ephemeral opens
/// of one name, within the same second too, the first's close leaves the second's.
#[tokio::test(flavor = "current_thread")]
async fn an_ephemeral_sessions_end_removes_only_its_own_registration() {
    let dir = tempfile::tempdir().unwrap();
    let (program, _) = crate::binding_tests::job_adapter(dir.path());
    let state = edge(dir.path(), program).await;
    let a = || Principal::Service("sp-aaaa".into());
    let named = |name: &str, key: &str| {
        let mut body = ssh_eph("tcp://127.0.0.1:2222", key);
        body["ephemeral"]["name"] = json!(name);
        body
    };
    let (sc, error) = call(&state, a(), "session_open", named("sbx-shared", "s-1")).await;
    assert!(!error, "{sc}");
    let h = sc["handle"].as_str().unwrap().to_owned();
    // An admin removes it; its session goes on here, as this edge runs no access sweep (`serve`'s
    // would end it within a second unless the name were registered again first).
    assert!(
        salsa_control::Store::open(&state.config.state_dir)
            .unwrap()
            .remove_target("sbx-shared")
            .unwrap()
    );
    assert!(state.agents.by_handle(&h).is_some());
    // Another principal registers the name, with a held header.
    let b = Principal::Service("sp-bbbb".into());
    let body = json!({"name": "sbx-shared", "kind": "vnc", "url": "wss://127.0.0.1:9443/",
                      "headers": {"x-token": "tok-b-xyzzy"}});
    let r = crate::sandboxes::parse(
        body.as_object().unwrap().clone(),
        crate::sandboxes::Form::Rest,
        86_400,
        String::new,
    )
    .unwrap();
    crate::sandboxes::register(&state, &b, r).await.unwrap();
    // The first session's close leaves the other principal's row and its held values.
    let (sc, error) = call(&state, a(), "session_close", json!({"handle": h})).await;
    assert!(!error, "{sc}");
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let kept = row(&state, "sbx-shared")
        .await
        .expect("the other principal's row stays");
    assert_eq!(kept.sandbox.as_ref().unwrap().owner, "sp-bbbb");
    assert!(state.keys.held(&kept).is_some());
    assert!(
        !removed_reasons(&state, "sbx-shared").contains(&json!("session_ended")),
        "{:?}",
        removed_reasons(&state, "sbx-shared")
    );

    // Its owner opens two ephemerals of one name, one after the other: the second's
    // registration replaces the first's with another expires_at.
    let (one, error) = call(&state, a(), "session_open", named("sbx-twice", "t-1")).await;
    assert!(!error, "{one}");
    let (two, error) = call(&state, a(), "session_open", named("sbx-twice", "t-2")).await;
    assert!(!error, "{two}");
    assert_ne!(one["expires_at"], two["expires_at"]);
    let two_h = two["handle"].as_str().unwrap().to_owned();
    // The first's close leaves the second's target and session.
    let (sc, error) = call(
        &state,
        a(),
        "session_close",
        json!({"handle": one["handle"]}),
    )
    .await;
    assert!(!error, "{sc}");
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(row(&state, "sbx-twice").await.is_some());
    assert!(removed_reasons(&state, "sbx-twice").is_empty());
    let (sc, error) = call(
        &state,
        a(),
        "shell_run",
        json!({"handle": two_h, "cmd": "true"}),
    )
    .await;
    assert!(!error, "{sc}");
    // The second's close removes it.
    let (sc, error) = call(&state, a(), "session_close", json!({"handle": two_h})).await;
    assert!(!error, "{sc}");
    assert!(until(|| removed_reasons(&state, "sbx-twice") == [json!("session_ended")]).await);
}

/// A retry with the same `open_key`, kind and URL is the same session
/// (created false), and registers nothing more; another URL, or a target open with that key, is
/// `precondition_failed`.
#[tokio::test(flavor = "current_thread")]
async fn an_ephemeral_retry_returns_the_same_session() {
    let dir = tempfile::tempdir().unwrap();
    let (program, _) = crate::binding_tests::job_adapter(dir.path());
    let state = edge(dir.path(), program).await;
    let (first, error) = call(
        &state,
        Principal::Dev,
        "session_open",
        ssh_eph("wss://a.sbx.test/", "r-1"),
    )
    .await;
    assert!(!error, "{first}");
    assert_eq!(first["created"], true);
    // The same URL as written another way (the host's case, the default port).
    let (again, error) = call(
        &state,
        Principal::Dev,
        "session_open",
        ssh_eph("wss://A.sbx.test", "r-1"),
    )
    .await;
    assert!(!error, "{again}");
    assert_eq!(
        (&again["handle"], &again["created"], &again["target"]),
        (&first["handle"], &json!(false), &first["target"])
    );
    assert_eq!(again["expires_at"], first["expires_at"]);
    assert_eq!(
        salsa_control::Store::open(&state.config.state_dir)
            .unwrap()
            .sandbox_targets()
            .unwrap()
            .len(),
        1,
        "no second registration"
    );
    let (sc, error) = call(
        &state,
        Principal::Dev,
        "session_open",
        ssh_eph("wss://a.sbx.test/other", "r-1"),
    )
    .await;
    assert!(error);
    assert_eq!(sc["code"], "precondition_failed");
    let mut vnc = ssh_eph("wss://a.sbx.test/", "r-1");
    vnc["ephemeral"] = json!({"kind": "vnc", "url": "wss://a.sbx.test/"});
    let (sc, error) = call(&state, Principal::Dev, "session_open", vnc).await;
    assert!(error);
    assert_eq!(sc["code"], "precondition_failed");
    // A session opened on a target: its key with an ephemeral is another target's.
    let mut store = salsa_control::Store::open(&state.config.state_dir).unwrap();
    let r = crate::sandboxes::parse(
        json!({"name": "sbx-named", "kind": "ssh", "url": "wss://a.sbx.test/", "user": "u", "host_key_sha256": PIN})
            .as_object()
            .unwrap()
            .clone(),
        crate::sandboxes::Form::Rest,
        3600,
        String::new,
    )
    .unwrap();
    store
        .register_sandbox_target(&crate::sandboxes::target_of(&r, "dev", i64::MAX), 1)
        .unwrap();
    let (sc, error) = call(
        &state,
        Principal::Dev,
        "session_open",
        json!({"target": "sbx-named", "open_key": "t-1"}),
    )
    .await;
    assert!(!error, "{sc}");
    assert!(
        sc.get("expires_at").is_none(),
        "a target open has no expires_at"
    );
    let (sc, error) = call(
        &state,
        Principal::Dev,
        "session_open",
        ssh_eph("wss://a.sbx.test/", "t-1"),
    )
    .await;
    assert!(error);
    assert_eq!(sc["code"], "precondition_failed");
}

/// An ephemeral ssh sandbox that refuses the login is `auth_failed`, and
/// says the principal and the user CA's key its sshd must trust; its target goes.
#[tokio::test(flavor = "current_thread")]
async fn an_ephemeral_ssh_login_failure_names_the_principal_and_ca() {
    let dir = tempfile::tempdir().unwrap();
    let refusing = adapter_answering(
        dir.path(),
        &FromAdapter::Failed {
            code: FailCode::AuthFailed,
            message: "127.0.0.1:2222: the target refused the session's certificate".into(),
        },
    );
    let state = edge(dir.path(), refusing).await;
    let mut body = ssh_eph("tcp://127.0.0.1:2222", "a-1");
    body["ephemeral"]["name"] = json!("sbx-login");
    let (sc, error) = call(&state, Principal::Dev, "session_open", body).await;
    assert!(error);
    assert_eq!(sc["code"], "auth_failed");
    let message = sc["message"].as_str().unwrap();
    assert!(
        message.contains("refused the session's certificate"),
        "{message}"
    );
    assert!(
        message.contains(&format!(
            "the sandbox's sshd must trust Salsa's user CA ({}) for the principal sbx-login/u",
            state.keys.user_ca()
        )),
        "{message}"
    );
    assert!(row(&state, "sbx-login").await.is_none());
    assert_eq!(
        removed_reasons(&state, "sbx-login"),
        [json!("session_ended")]
    );
    // A desktop's failed login has no such hint.
    let mut vnc =
        json!({"ephemeral": {"kind": "vnc", "url": "tcp://127.0.0.1:5900"}, "open_key": "a-2"});
    vnc["ephemeral"]["name"] = json!("sbx-desk");
    let (sc, error) = call(&state, Principal::Dev, "session_open", vnc).await;
    assert!(error);
    assert!(
        !sc["message"]
            .as_str()
            .unwrap_or_default()
            .contains("user CA"),
        "{sc}"
    );
}
