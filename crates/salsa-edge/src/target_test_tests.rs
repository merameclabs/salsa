// Test connection: `admin_target_test` through the router, in login mode, its adapter a stand-in
// that answers the session's first message with what `DIR/answer` holds (the e2e test runs the
// whole path against the test sshd and the testenvs' desktops).

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use salsa_ipc::{FailCode, FromAdapter, ToAdapter};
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

/// A stand-in adapter: it logs the tag of the session's first message to `DIR/log`, keeps its
/// datagram in `DIR/open`, and answers it with `DIR/answer`'s datagrams (one a line, in hex), then logs the tag of each later
/// message, answers the counts' `Query` with `DIR/reply`'s datagram when there is one, and logs
/// `shutdown` when told to and exits.
async fn stand_in(dir: &Path) -> PathBuf {
    let python = salsa_devkit::testenv::which("python3").expect("python3 is in the dev shell");
    let shutdown = datagram(&ToAdapter::Shutdown).await[1];
    let query = datagram(&ToAdapter::Query {
        id: 1,
        query: salsa_ipc::Query::Stats,
    })
    .await;
    let script = dir.join("stand-in");
    std::fs::write(
        &script,
        format!(
            r#"#!{python} -I
import os, socket
ipc = socket.socket(fileno=3)
ipc.send(bytes([0, {version}]))
log = open({log:?}, "a", buffering=1)
opened = False
while True:
    d = ipc.recv(65536)
    if not d: break
    if d == bytes([0, {version}]): continue
    if not opened:
        opened = True
        log.write("open %d\n" % d[1])
        open({first:?}, "wb").write(d)
        for line in open({answer:?}).read().split():
            ipc.send(bytes.fromhex(line))
    elif d[1] == {shutdown}:
        log.write("shutdown\n")
        break
    else:
        log.write("got %d\n" % d[1])
        if d == bytes.fromhex({query:?}) and os.path.exists({reply:?}):
            ipc.send(bytes.fromhex(open({reply:?}).read()))
"#,
            python = python.display(),
            version = salsa_ipc::IPC_VERSION,
            log = dir.join("log").display().to_string(),
            first = dir.join("open").display().to_string(),
            answer = dir.join("answer").display().to_string(),
            reply = dir.join("reply").display().to_string(),
            query = hex(&query),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Makes the stand-in answer `message`.
async fn answer(dir: &Path, message: &FromAdapter) {
    answers(dir, std::slice::from_ref(message)).await;
}

/// Makes the stand-in answer with `messages`, in order.
async fn answers(dir: &Path, messages: &[FromAdapter]) {
    let mut lines = Vec::new();
    for message in messages {
        lines.push(hex(&datagram(message).await));
    }
    std::fs::write(dir.join("answer"), lines.join("\n")).unwrap();
}

async fn post(app: &Router, cookie: &(&'static str, String), path: &str) -> Answer {
    let headers = with(&h(&[("host", LOGIN_HOST), SO]), std::slice::from_ref(cookie));
    call(app, "POST", path, &headers, None).await
}

/// The answer's steps and code.
fn steps(got: &Value) -> Value {
    json!({
        "ok": got["ok"], "reach": got["reach"], "trust": got["trust"],
        "sign_in": got["sign_in"], "code": got["code"],
    })
}

#[tokio::test]
async fn an_admin_tests_a_targets_connection() {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, _root, _) = login_state().await;
    let mut config = (*state.config).clone();
    config.targets.admin_roles = vec!["admin".into()];
    state.config = std::sync::Arc::new(config);
    state.supervisor = crate::supervisor::in_process(stand_in(dir.path()).await).await;
    let (dave, dave_id) = signed_in(&state, "dave", &["admin"]).await;
    let (alice, _) = signed_in(&state, "alice", &["ops"]).await;
    let app = crate::http::router(state.clone());
    let path = "/api/v1/admin/targets/dev-ssh/test";

    // Not an admin: 403, before anything is asked or audited. No such target: 404. A query: 400.
    problem(&post(&app, &alice, path).await, 403, "forbidden", &[]);
    problem(
        &post(&app, &dave, "/api/v1/admin/targets/no-such/test").await,
        404,
        "not_found",
        &[],
    );
    problem(
        &post(&app, &dave, &format!("{path}?x=1")).await,
        400,
        "invalid_request",
        &[],
    );
    assert!(!dir.path().join("log").exists(), "nothing was asked");

    // It opens: every step passed. An ssh target's test is an exec session's open.
    answer(dir.path(), &FromAdapter::Opened).await;
    let got = post(&app, &dave, path).await;
    let got = ok(&got);
    assert_eq!(
        steps(got),
        json!({"ok": true, "reach": "passed", "trust": "passed", "sign_in": "passed", "code": null})
    );
    assert_eq!(
        (&got["target"], &got["kind"], &got["host"]),
        (&json!("dev-ssh"), &json!("ssh"), &json!("127.0.0.1"))
    );
    assert!(got["elapsed_ms"].as_u64().is_some(), "{got}");

    // The host's key isn't the pin: reached, not trusted, the adapter's message said.
    let mismatch = FromAdapter::Failed {
        code: FailCode::HostKeyMismatch,
        message: "127.0.0.1:1 presented SHA256:other, not the pin".into(),
    };
    answer(dir.path(), &mismatch).await;
    let got = post(&app, &dave, path).await;
    let got = ok(&got);
    assert_eq!(
        steps(got),
        json!({"ok": false, "reach": "passed", "trust": "failed", "sign_in": "untried",
               "code": "host_key_mismatch"})
    );
    assert_eq!(got["message"], "127.0.0.1:1 presented SHA256:other, not the pin");

    // A closed port: not reached.
    let closed = FromAdapter::Failed {
        code: FailCode::TargetUnreachable,
        message: "127.0.0.1:1: connection refused".into(),
    };
    answer(dir.path(), &closed).await;
    let got = post(&app, &dave, path).await;
    assert_eq!(
        steps(ok(&got)),
        json!({"ok": false, "reach": "failed", "trust": "untried", "sign_in": "untried",
               "code": "target_unreachable"})
    );
    assert_eq!(ok(&got)["why"], Value::Null);

    // An RDS broker's redirect to a host the target doesn't list: the
    // broker was reached, trusted and took the login; `why` names what failed after it.
    let stray = FromAdapter::Failed {
        code: FailCode::TargetDenied,
        message: salsa_ipc::redirect(salsa_ipc::REDIRECT_UNLISTED, "rdsh9.corp.example"),
    };
    answer(dir.path(), &stray).await;
    let got = post(&app, &dave, path).await;
    assert_eq!(
        steps(ok(&got)),
        json!({"ok": false, "reach": "passed", "trust": "passed", "sign_in": "passed",
               "code": "target_denied"})
    );
    assert_eq!(ok(&got)["why"], "unlisted_session_host");

    // A sign-in that asks a person, which no test's session should relay: not a pass, and
    // nothing counts as tried (the page would say the host was reached and trusted otherwise).
    let prompt = FromAdapter::AuthPrompt(salsa_ipc::AuthPrompt {
        round: 1,
        name: String::new(),
        instruction: String::new(),
        prompts: vec![salsa_ipc::PromptLine {
            text: "Password: ".into(),
            echo: false,
        }],
    });
    answer(dir.path(), &prompt).await;
    let got = post(&app, &dave, path).await;
    assert_eq!(
        steps(ok(&got)),
        json!({"ok": false, "reach": "untried", "trust": "untried", "sign_in": "untried",
               "code": "internal"})
    );

    // An ssh host that would go on to ask a person (keyboard-interactive): reached and trusted,
    // its sign-in untried, and a pass (as a person's session would open), not refused credentials.
    let person = FromAdapter::Failed {
        code: FailCode::AuthFailed,
        message: format!(
            "127.0.0.1:1 took the certificate for u (principal dev-ssh/u) and asks for \
             keyboard-interactive; {}",
            salsa_ipc::NEEDS_A_PERSON
        ),
    };
    answer(dir.path(), &person).await;
    let got = post(&app, &dave, path).await;
    let got = ok(&got);
    assert_eq!(
        steps(got),
        json!({"ok": true, "reach": "passed", "trust": "passed", "sign_in": "untried",
               "code": null})
    );
    let message = got["message"].as_str().unwrap();
    assert!(
        message.contains("only a person answers (keyboard-interactive)")
            && message.contains("took the certificate for u"),
        "{message}"
    );

    // Each test is audited as the admin, before it connects; each adapter was stopped.
    state.audit.written().await;
    let entries = state.db.run(|s| s.audit_entries(0)).await.unwrap();
    let tested: Vec<_> = entries
        .into_iter()
        .filter(|e| e.action == "target.tested")
        .map(|e| (e.actor, e.subject, e.detail))
        .collect();
    assert_eq!(tested.len(), 6, "{tested:?}");
    assert_eq!(
        tested[0],
        (dave_id.clone(), "dev-ssh".to_owned(), json!({"kind": "ssh"}))
    );
    let open_exec = datagram(&ToAdapter::OpenExec {
        target: salsa_ipc::SshTarget {
            host: String::new(),
            port: 0,
            user: String::new(),
            host_trust: salsa_ipc::HostTrust::Pin(String::new()),
        },
        job_ttl_s: 0,
        max_sessions: 0,
        sudo_path: String::new(),
        secrets: Vec::new(),
        password: None,
        recording: None,
        websocket: None,
    })
    .await[1];
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let log = loop {
        let log = std::fs::read_to_string(dir.path().join("log")).unwrap();
        if log.matches("shutdown").count() == 6 || std::time::Instant::now() > deadline {
            break log;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert_eq!(
        log.matches(&format!("open {open_exec}\n")).count(),
        6,
        "{log}"
    );
    assert_eq!(log.matches("shutdown").count(), 6, "{log}");
}

/// A target whose saved settings can't make a session (a password secret that isn't bound to
/// it): `target_incomplete`, every step untried, the message naming the secret, and no adapter
/// started, so the host is never contacted. A session says `auth_failed` for it, which the page
/// would read as the host refusing the credentials.
#[tokio::test]
async fn an_incomplete_target_is_never_dialed() {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, _root, _) = login_state().await;
    let mut config = (*state.config).clone();
    config.targets.admin_roles = vec!["admin".into()];
    state.config = std::sync::Arc::new(config);
    state.supervisor = crate::supervisor::in_process(stand_in(dir.path()).await).await;
    state
        .db
        .run(|s| {
            for (name, kind) in [("nopass-ssh", "ssh"), ("nopass-vnc", "vnc")] {
                let mut input = crate::app_api::tests::target_input(name, kind, &["ops"]);
                input.password_ref = Some("no-such-secret".into());
                let entry = input.check().map_err(|e| anyhow::anyhow!(e))?;
                s.add_target(&entry, false, 1)?;
            }
            Ok(())
        })
        .await
        .unwrap();
    answer(dir.path(), &FromAdapter::Opened).await;
    let (dave, _) = signed_in(&state, "dave", &["admin"]).await;
    let app = crate::http::router(state.clone());
    for name in ["nopass-ssh", "nopass-vnc"] {
        let got = post(&app, &dave, &format!("/api/v1/admin/targets/{name}/test")).await;
        let got = ok(&got);
        assert_eq!(
            steps(got),
            json!({"ok": false, "reach": "untried", "trust": "untried", "sign_in": "untried",
                   "code": "target_incomplete"}),
            "{name}"
        );
        assert_eq!(
            got["message"],
            "its password names the vault secret no-such-secret, which isn't bound to it",
            "{name}"
        );
    }
    assert!(!dir.path().join("log").exists(), "no adapter was started");
}

/// Proxmox consoles: a console's terminal has no SSH for an exec session, so its test opens the
/// terminal as a person's session does; a console that didn't open names why.
#[tokio::test]
async fn a_proxmox_consoles_terminal_is_tested_as_a_persons_session() {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, _root, _) = login_state().await;
    let mut config = (*state.config).clone();
    config.targets.admin_roles = vec!["admin".into()];
    state.config = std::sync::Arc::new(config);
    state.supervisor = crate::supervisor::in_process(stand_in(dir.path()).await).await;
    state
        .db
        .run(|s| {
            let mut input = crate::app_api::tests::target_input("pve-ct", "ssh", &["ops"]);
            (input.host, input.port) = (None, None);
            input.url =
                Some("wss://pve.test:8006/api2/json/nodes/pve/lxc/101/vncwebsocket".into());
            (input.user, input.host_key_sha256) = (String::new(), None);
            let entry = input.check().map_err(|e| anyhow::anyhow!(e))?;
            s.add_target(&entry, false, 1)?;
            Ok(())
        })
        .await
        .unwrap();
    let (dave, _) = signed_in(&state, "dave", &["admin"]).await;
    let app = crate::http::router(state.clone());
    let path = "/api/v1/admin/targets/pve-ct/test";

    answer(dir.path(), &FromAdapter::Opened).await;
    let got = post(&app, &dave, path).await;
    let got = ok(&got);
    assert_eq!(
        steps(got),
        json!({"ok": true, "reach": "passed", "trust": "passed", "sign_in": "passed", "code": null})
    );
    assert_eq!(
        got["message"],
        "reached, its certificate is the trusted one, and it took the credentials"
    );
    // Its first message is a terminal's `Open`, not an exec session's.
    let terminal = crate::hub::open_message(
        crate::hub::Opening::Terminal {
            target: salsa_ipc::SshTarget {
                host: "pve.test".into(),
                port: 8006,
                user: String::new(),
                host_trust: salsa_ipc::HostTrust::Pin(String::new()),
            },
            cols: 80,
            rows: 24,
            appearance: crate::swp::appearance(None, None),
            policy: salsa_ipc::TerminalPolicy {
                clipboard_write: false,
                hyperlink_schemes: Vec::new(),
            },
            prompt_timeout_s: 60,
            websocket: None,
        },
        None,
        "v",
        false,
        None,
    );
    let tag = datagram(&terminal).await[1];
    // (The stand-in logs its shutdown in its own time: only the open is read here.)
    let log = std::fs::read_to_string(dir.path().join("log")).unwrap();
    assert!(log.starts_with(&format!("open {tag}\n")), "{log}");

    // Its guest isn't running: Proxmox answered, and `why` names it.
    let stopped = FromAdapter::Failed {
        code: FailCode::TargetUnreachable,
        message: salsa_ipc::proxmox(
            salsa_ipc::PROXMOX_NOT_RUNNING,
            "container 101 on node pve is stopped",
        ),
    };
    answer(dir.path(), &stopped).await;
    let got = post(&app, &dave, path).await;
    let got = ok(&got);
    assert_eq!(
        (&got["code"], &got["why"]),
        (&json!("target_unreachable"), &json!("proxmox_not_running"))
    );
    // Its node was reached, its certificate checked and the token taken: only the guest failed.
    assert_eq!(
        steps(got),
        json!({"ok": false, "reach": "passed", "trust": "passed", "sign_in": "passed",
               "code": "target_unreachable"})
    );
    // No such guest: the node was reached and checked; the token's reach wasn't shown.
    let missing = FromAdapter::Failed {
        code: FailCode::TargetUnreachable,
        message: salsa_ipc::proxmox(salsa_ipc::PROXMOX_REFUSED, "HTTP 500 no such VM"),
    };
    answer(dir.path(), &missing).await;
    let got = post(&app, &dave, path).await;
    let got = ok(&got);
    assert_eq!(
        steps(got),
        json!({"ok": false, "reach": "passed", "trust": "passed", "sign_in": "untried",
               "code": "target_unreachable"})
    );
    // Its token is refused: reached, its certificate checked, the sign-in failed.
    let refused = FromAdapter::Failed {
        code: FailCode::AuthFailed,
        message: salsa_ipc::proxmox(salsa_ipc::PROXMOX_TOKEN, "HTTP 401"),
    };
    answer(dir.path(), &refused).await;
    let got = post(&app, &dave, path).await;
    let got = ok(&got);
    assert_eq!(
        steps(got),
        json!({"ok": false, "reach": "passed", "trust": "passed", "sign_in": "failed",
               "code": "auth_failed"})
    );
    assert_eq!(got["why"], "proxmox_token");
}

/// A vnc target without a VeNCrypt pin has no trust to check: `none`, whether it opens or refuses
/// the password; one with a pin has. An ssh target's failure names the step it stopped at.
#[tokio::test]
async fn each_step_is_what_the_session_reached() {
    use crate::target_test::{Step, failed, opened};
    let (state, _root, _) = login_state().await;
    let vnc = state
        .db
        .run(|s| s.target("ops-vnc"))
        .await
        .unwrap()
        .unwrap();
    assert!(vnc.cert_sha256().is_none());
    let got = opened(&vnc);
    assert_eq!(
        (got.reach, got.trust, got.sign_in, got.code),
        (Step::Passed, Step::None, Step::Passed, None)
    );
    let got = failed(&vnc, FailCode::AuthFailed, "refused".into());
    assert_eq!(
        (got.reach, got.trust, got.sign_in, got.code),
        (Step::Passed, Step::None, Step::Failed, Some("auth_failed"))
    );
    // Over WebSocket, the TLS certificate is always checked: by its pin, or the web's
    // authorities.
    for pin in [None, Some("07".repeat(32))] {
        let ws = vnc
            .clone()
            .with_websocket(Some(salsa_control::inventory::WebSocket {
                url: "wss://desk.example/websockify".into(),
                headers: Vec::new(),
                cert_sha256: pin.clone(),
            }));
        let got = opened(&ws);
        assert_eq!(
            (got.reach, got.trust, got.sign_in, got.message.as_str()),
            (
                Step::Passed,
                Step::Passed,
                Step::Passed,
                "reached, its certificate is the trusted one, and it took the credentials"
            ),
            "{pin:?}"
        );
    }

    let ssh = state
        .db
        .run(|s| s.target("dev-ssh"))
        .await
        .unwrap()
        .unwrap();
    for (code, want) in [
        (
            FailCode::TargetDenied,
            (Step::Failed, Step::Untried, Step::Untried),
        ),
        (
            FailCode::AuthFailed,
            (Step::Passed, Step::Passed, Step::Failed),
        ),
        (
            FailCode::TargetClosed,
            (Step::Passed, Step::Untried, Step::Untried),
        ),
        (
            FailCode::Internal,
            (Step::Untried, Step::Untried, Step::Untried),
        ),
    ] {
        let got = failed(&ssh, code, String::new());
        assert_eq!((got.reach, got.trust, got.sign_in), want, "{code:?}");
        assert_eq!(got.code, Some(code.as_str()));
    }
    // Refused credentials that end without a question for a person stay refused, and a vnc
    // target's words never count as one (only an ssh host asks keyboard-interactive).
    let got = failed(&ssh, FailCode::AuthFailed, "127.0.0.1:1 refused u".into());
    assert_eq!(
        (got.sign_in, got.code),
        (Step::Failed, Some("auth_failed"))
    );
    // A refused password on a host that also allows keyboard-interactive (upstream OpenSSH's
    // default) is the adapter's refusal, as login.rs words it: refused, not a question.
    let got = failed(
        &ssh,
        FailCode::AuthFailed,
        "127.0.0.1:1 refused u: tried publickey (certificate for dev-ssh/u), password; it \
         allows publickey, password, keyboard-interactive"
            .into(),
    );
    assert_eq!(
        (got.trust, got.sign_in, got.code),
        (Step::Passed, Step::Failed, Some("auth_failed"))
    );
    let got = failed(&vnc, FailCode::AuthFailed, salsa_ipc::NEEDS_A_PERSON.into());
    assert_eq!(
        (got.sign_in, got.code),
        (Step::Failed, Some("auth_failed"))
    );
    // An RDS broker's redirect that wasn't followed: whatever the code, the
    // target (the broker) passed every step before it; `why` says what failed after.
    for (code, why) in salsa_ipc::REDIRECT_WHYS {
        let got = failed(&ssh, code, salsa_ipc::redirect(why, "rdsh9"));
        assert_eq!(
            (got.reach, got.trust, got.sign_in, got.code, got.why),
            (
                Step::Passed,
                Step::Passed,
                Step::Passed,
                Some(code.as_str()),
                Some(why)
            ),
            "{why}"
        );
    }
    // The broker's own refusals stay the target's.
    let got = failed(&ssh, FailCode::CertificateMismatch, "presented x".into());
    assert_eq!((got.trust, got.why), (Step::Failed, None));
}

/// What a desktop target lacks, in the words of a refused opening.
#[tokio::test]
async fn an_unopenable_desktop_says_what_it_lacks() {
    use crate::target_test::unopenable;
    let (state, _root, _) = login_state().await;
    let mut rdp = state
        .db
        .run(|s| s.target("ops-vnc"))
        .await
        .unwrap()
        .unwrap();
    rdp.kind = salsa_control::inventory::TargetKind::Rdp;
    assert!(rdp.cert_sha256().is_none());
    assert!(unopenable(&rdp, true).starts_with("it has no certificate pin"));
    rdp.ssh.host_trust = salsa_ipc::HostTrust::Pin("ab".repeat(32));
    rdp.rdp.credentials = salsa_control::rdp_login::Credentials::Vault;
    assert_eq!(
        unopenable(&rdp, false),
        "it signs in with a vault password, but names no password secret"
    );
}

/// An rdp target whose person types their account is tested by a fetch of its host's
/// certificate. A host that answers, but not as an RDP server does, was reached: the test says
/// so, with the fetch's own code, as a vault target's test does; one that doesn't answer wasn't.
#[tokio::test]
async fn a_prompt_targets_host_that_speaks_no_rdp_was_reached() {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, _root, _) = login_state().await;
    let mut config = (*state.config).clone();
    config.targets.admin_roles = vec!["admin".into()];
    state.config = std::sync::Arc::new(config);
    state.supervisor = crate::supervisor::in_process(stand_in(dir.path()).await).await;
    state
        .db
        .run(|s| {
            let mut input = crate::app_api::tests::target_input("win", "rdp", &["ops"]);
            input.cert_sha256 = Some("ab".repeat(32));
            input.rdp_login.auth = Some("ntlm".into());
            input.rdp_login.credentials = Some("prompt".into());
            let entry = input.check().map_err(|e| anyhow::anyhow!(e))?;
            s.add_target(&entry, false, 1)?;
            Ok(())
        })
        .await
        .unwrap();
    let (dave, _) = signed_in(&state, "dave", &["admin"]).await;
    let app = crate::http::router(state.clone());
    let path = "/api/v1/admin/targets/win/test";
    for (code, reach) in [
        (salsa_ipc::FailCode::TargetProtocol, "passed"),
        (salsa_ipc::FailCode::TargetUnsupported, "passed"),
        (salsa_ipc::FailCode::TargetUnreachable, "failed"),
        (salsa_ipc::FailCode::TargetDenied, "failed"),
    ] {
        let message = "what the fetch found".to_owned();
        answer(dir.path(), &FromAdapter::Failed { code, message }).await;
        let got = post(&app, &dave, path).await;
        let got = ok(&got);
        assert_eq!(
            steps(got),
            json!({"ok": false, "reach": reach, "trust": "untried", "sign_in": "untried",
                   "code": code.as_str()}),
            "{got}"
        );
        assert_eq!(got["message"], "what the fetch found");
    }
}

/// Makes the stand-in answer the counts' `Query` with `stats`.
async fn counts(dir: &Path, stats: Value) {
    let reply = FromAdapter::Reply {
        id: 1,
        json: stats.to_string(),
    };
    std::fs::write(dir.join("reply"), hex(&datagram(&reply).await)).unwrap();
}

/// An rdp target's test watches the host's graphics once its session opened, as `salsa rdp
/// probe` does: it acks the frames, asks the adapter for its counts, answers the probe's report
/// (`probe`) and stores what it learnt for the target, as the probe stores it. A host that draws
/// without the graphics pipeline is stored as legacy.
#[tokio::test]
async fn an_rdp_targets_test_reports_and_stores_what_its_host_draws() {
    use salsa_proto::display::DisplayMessage;
    let dir = tempfile::tempdir().unwrap();
    let (mut state, _root, _) = login_state().await;
    let mut config = (*state.config).clone();
    config.targets.admin_roles = vec!["admin".into()];
    state.config = std::sync::Arc::new(config);
    state.supervisor = crate::supervisor::in_process(stand_in(dir.path()).await).await;
    state
        .db
        .run(|s| {
            let mut input = crate::app_api::tests::target_input("win", "rdp", &["ops"]);
            input.user = "u".into();
            input.cert_sha256 = Some("ab".repeat(32));
            input.password_ref = Some("win-pw".into());
            input.rdp_login.auth = Some("ntlm".into());
            let entry = input.check().map_err(|e| anyhow::anyhow!(e))?;
            s.add_target(&entry, false, 1)?;
            Ok(())
        })
        .await
        .unwrap();
    salsa_keys::vault::FileSecretStore::open(&state.config.state_dir)
        .unwrap()
        .set(
            "win-pw",
            &["win".to_owned()],
            &salsa_ipc::Secret::new(b"pw".to_vec()),
            false,
            1,
        )
        .unwrap();
    state.keys = crate::keys::in_process_at(&state.config.state_dir).await;
    let (dave, _) = signed_in(&state, "dave", &["admin"]).await;
    let app = crate::http::router(state.clone());
    let path = "/api/v1/admin/targets/win/test";
    let frame_ends = |frames: std::ops::RangeInclusive<u64>| {
        FromAdapter::Display(
            frames
                .map(|frame| salsa_ipc::DisplayOut {
                    channel: salsa_proto::channel::DISPLAY,
                    message: DisplayMessage::FrameEnd { frame }.encode(),
                })
                .collect(),
        )
    };

    // A host whose pipeline opened at 10.7, allowed AVC and sent H.264.
    answers(dir.path(), &[FromAdapter::Opened, frame_ends(1..=3)]).await;
    counts(dir.path(), json!({"gfx": {"caps": "10.7", "avc": true, "h264": {"views": 2},
        "codecs": {"avc420": 2, "clearcodec": 1, "planar": 0}}, "legacy": null}))
    .await;
    let got = post(&app, &dave, path).await;
    let got = ok(&got);
    assert_eq!(
        steps(got),
        json!({"ok": true, "reach": "passed", "trust": "passed", "sign_in": "passed", "code": null})
    );
    let probe = &got["probe"];
    assert_eq!(
        json!({"gfx": probe["gfx"], "legacy": probe["legacy"], "avc": probe["avc"],
               "h264": probe["h264"], "codecs": probe["codecs"], "frames": probe["frames"],
               "fps_max": probe["fps_max"], "ended": probe["ended"], "stored": probe["stored"]}),
        json!({"gfx": "10.7", "legacy": false, "avc": true, "h264": true,
               "codecs": {"avc420": 2, "clearcodec": 1}, "frames": 3, "fps_max": 3,
               "ended": "time",
               "stored": "video allowed, H.264 sent; epoch as text: not probed; epoch as video: \
                          not probed"}),
        "{probe}"
    );
    let seconds = probe["seconds"].as_f64().unwrap();
    assert!(
        seconds >= crate::target_test::WATCH.as_secs_f64() - 0.1 && got["elapsed_ms"].as_u64().unwrap() >= 4_900,
        "it watched for its time: {got}"
    );
    let (readiness, legacy) = state
        .db
        .run(|s| Ok((s.rdp_readiness("win")?, s.rdp_legacy("win", "127.0.0.1", 1)?)))
        .await
        .unwrap();
    let readiness = readiness.unwrap();
    assert!(readiness.is_for("127.0.0.1", 1) && readiness.allows_video());
    assert_eq!((readiness.h264, legacy), (Some(true), Some(false)));
    // It acked the frames (`FramesDone`), and asked for the counts once.
    let tag = |m: ToAdapter| async move { datagram(&m).await[1] };
    let acked = tag(ToAdapter::FramesDone {
        frame: 3,
        queue_bytes: 0,
        render_ms: 0,
    })
    .await;
    let asked = tag(ToAdapter::Query {
        id: 1,
        query: salsa_ipc::Query::Stats,
    })
    .await;
    let log = std::fs::read_to_string(dir.path().join("log")).unwrap();
    assert!(log.contains(&format!("got {acked}\n")), "{log}");
    assert_eq!(log.matches(&format!("got {asked}\n")).count(), 1, "{log}");
    // Its session advertised the codecs a full session does (RemoteFX and NSCodec), not a lean
    // one's: a host that prefers them sends them, as to a person and to `salsa rdp probe`.
    let first = std::fs::read(dir.path().join("open")).unwrap();
    match postcard::from_bytes::<ToAdapter>(&first[1..]).unwrap() {
        ToAdapter::OpenRdp { lean, agent, .. } => assert!(!lean && !agent),
        other => panic!("not an OpenRdp: {other:?}"),
    }

    // A host that closes the connection while it is watched (the adapter's `Exited`): the watch
    // stops there, says so, asks for no counts and stores nothing.
    answers(
        dir.path(),
        &[
            FromAdapter::Opened,
            frame_ends(1..=2),
            FromAdapter::Exited {
                status: None,
                signal: None,
            },
        ],
    )
    .await;
    std::fs::remove_file(dir.path().join("log")).unwrap();
    let got = post(&app, &dave, path).await;
    let got = ok(&got);
    let probe = &got["probe"];
    assert_eq!(
        json!({"gfx": probe["gfx"], "codecs": probe["codecs"], "frames": probe["frames"],
               "ended": probe["ended"], "stored": probe["stored"]}),
        json!({"gfx": null, "codecs": {}, "frames": 2, "ended": "target_closed",
               "stored": null}),
        "{probe}"
    );
    assert!(
        probe["seconds"].as_f64().unwrap() < 1.0 && got["elapsed_ms"].as_u64().unwrap() < 4_000,
        "it stopped watching when the host closed: {got}"
    );
    let log = std::fs::read_to_string(dir.path().join("log")).unwrap();
    assert!(!log.contains(&format!("got {asked}\n")), "{log}");
    let readiness = state.db.run(|s| s.rdp_readiness("win")).await.unwrap();
    assert_eq!(readiness.map(|r| r.h264), Some(Some(true)), "what was stored stays");

    // A host that draws without the graphics pipeline: legacy, its bitmaps its codecs.
    answers(
        dir.path(),
        &[FromAdapter::Legacy, FromAdapter::Opened, frame_ends(1..=1)],
    )
    .await;
    counts(dir.path(), json!({"gfx": {"caps": null, "codecs": {}}, "legacy": {"frames": 1,
        "bitmaps": {"interleaved": 0, "planar": 4, "uncompressed": 0},
        "surface_bits": {"remotefx": 0, "nscodec": 0}}}))
    .await;
    let got = post(&app, &dave, path).await;
    let probe = &ok(&got)["probe"];
    assert_eq!(
        json!({"gfx": probe["gfx"], "legacy": probe["legacy"], "avc": probe["avc"],
               "codecs": probe["codecs"], "stored": probe["stored"]}),
        json!({"gfx": null, "legacy": true, "avc": null, "codecs": {"planar": 4},
               "stored": salsa_control::rdp_readiness::Readiness::LEGACY}),
        "{probe}"
    );
    let legacy = state
        .db
        .run(|s| s.rdp_legacy("win", "127.0.0.1", 1))
        .await
        .unwrap();
    assert_eq!(legacy, Some(true));

    // An ssh target's test has no report.
    answer(dir.path(), &FromAdapter::Opened).await;
    let got = post(&app, &dave, "/api/v1/admin/targets/dev-ssh/test").await;
    assert_eq!(ok(&got)["probe"], Value::Null);
}
