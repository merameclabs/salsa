//! The lease tests: the ops and their epochs, the revoke of a desktop's act, the calls'
//! refusals on MCP and REST, steps and `wait_event`'s lease form, and the audit entries and
//! marks. Sessions are stand-ins ([`crate::agent::Agents::insert_fake`] and
//! [`crate::agent::Agents::insert_desk`]); a watcher is a played hub that answers who watches.

use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use salsa_control::Principal;
use salsa_proto::control::LeaseState;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::*;
use crate::AppState;
use crate::desktop::testing::Got;
use crate::hub::{Cmd, Hub};
use crate::mcp::confirm::Retry;
use crate::mcp::tools::{self, Ctx, Reply};
use crate::oauth::testing::TestAgent;

const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";
pub(crate) const DEV_HOST: &str = "127.0.0.1:8443";
const SHIFT: u32 = 0xffe1;
const TAB: u32 = 0xff09;

pub(crate) fn target(name: &str) -> crate::config::Target {
    target_for(name, &[])
}

fn target_for(name: &str, roles: &[&str]) -> crate::config::Target {
    target_input(name, roles).check().unwrap().target
}

/// An ssh target's input, for the store or the config.
fn target_input(name: &str, roles: &[&str]) -> salsa_control::inventory::TargetInput {
    salsa_control::inventory::TargetInput {
        group: None,
        client: false,
        client_of: None,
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
        name: name.into(),
        kind: salsa_control::inventory::TargetKind::Ssh,
        host: Some("127.0.0.1".into()),
        port: Some(22),
        url: None,
        headers: Vec::new(),
        user: "u".into(),
        host_key_sha256: Some(PIN.into()),
        host_ca: None,
        max_sessions: None,
        sudo_path: None,
        password_ref: None,
        osc52: None,
        osc8_schemes: None,
        roles: roles.iter().map(|r| (*r).to_owned()).collect(),
        tags: Vec::new(),
    }
}

/// `--dev` with dev-ssh and desk.
pub(crate) async fn dev_state(dir: &std::path::Path) -> AppState {
    let config = crate::EdgeConfig {
        web_root: Some(dir.to_path_buf()),
        state_dir: dir.join("state"),
        targets: crate::config::Config {
            targets: vec![target("dev-ssh"), target("desk")],
            ..crate::config::Config::default()
        },
        dev: true,
        ..crate::EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = crate::test_state(config, supervisor).await;
    let _ = state.public.set(format!("https://{DEV_HOST}"));
    state
}

/// An MCP call as the dev agent: its whole result.
pub(crate) async fn call(state: &AppState, tool: &'static str, args: Value) -> Value {
    let ctx = Ctx {
        state: state.clone(),
        principal: Principal::Dev,
        cap: tools::MAX_WAIT,
        tracker: Arc::new(Mutex::new(tools::Track::default())),
        opened: None,
        call: None,
        elicit: None,
        retry: Retry::default(),
        authority: "127.0.0.1:8443".into(),
        metered: true,
    };
    match tools::call(&ctx, tool, args.as_object().unwrap().clone()).await {
        Reply::Complete(v) => v,
        other => panic!("not a complete result: {other:?}"),
    }
}

pub(crate) fn ok(result: &Value) -> &Value {
    assert_eq!(result["isError"], false, "{result}");
    &result["structuredContent"]
}

pub(crate) fn refused<'a>(result: &'a Value, code: &str) -> &'a Value {
    assert_eq!(result["isError"], true, "{result}");
    assert_eq!(result["structuredContent"]["code"], code, "{result}");
    &result["structuredContent"]
}

/// The summary line: the last text item.
pub(crate) fn line(result: &Value) -> String {
    result["content"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|c| c["type"] == "text")
        .unwrap()["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// A REST call as `agent`: its status and body.
pub(crate) async fn rest(
    app: &Router,
    agent: &TestAgent,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let uri = format!("/api/v1{path}");
    let mut request = Request::builder()
        .method(method)
        .uri(&uri)
        .header("host", DEV_HOST)
        .header("content-type", "application/json");
    for (name, value) in agent.headers(method, DEV_HOST, &uri) {
        request = request.header(name, value);
    }
    let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A played hub with the watchers `viewers` (of `job`), which the lease tells of its changes:
/// how many changes it heard.
pub(crate) fn watcher(lease: &Lease, viewers: &[&str], job: Option<&str>) -> Arc<AtomicUsize> {
    let (hub, mut rx) = Hub::played("dev", false);
    lease.add_hub(hub);
    let viewers: Vec<String> = viewers.iter().map(|v| (*v).to_owned()).collect();
    let job = job.map(str::to_owned);
    let heard = Arc::new(AtomicUsize::new(0));
    let count = heard.clone();
    tokio::spawn(async move {
        while let Some(cmd) = rx.recv().await {
            match cmd {
                Cmd::Watching { viewer, reply } => {
                    let _ = reply.send(viewers.contains(&viewer).then(|| crate::hub::Watcher {
                        job: job.clone(),
                        live: false,
                        embed: None,
                    }));
                }
                Cmd::LeaseChanged => {
                    count.fetch_add(1, Ordering::SeqCst);
                }
                // Its watchers are attached.
                Cmd::Attached { reply } => {
                    let _ = reply.send(!viewers.is_empty());
                }
                _ => {}
            }
        }
    });
    heard
}

pub(super) fn at(view: &View) -> (LeaseState, u64, Option<&str>) {
    (view.state, view.epoch, view.holder.as_deref())
}

/// The audit's entries with `action`: (actor, subject, detail).
pub(crate) async fn entries(state: &AppState, action: &str) -> Vec<(String, String, Value)> {
    state.audit.written().await;
    let action = action.to_owned();
    state
        .db
        .run(move |s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == action)
        .map(|e| (e.actor, e.subject, e.detail))
        .collect()
}

/// Waits up to 5 s for `f`.
pub(super) async fn until(what: &str, f: impl Fn() -> bool) {
    let start = std::time::Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(5), "never: {what}");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

#[tokio::test]
async fn the_lease_moves_between_agent_paused_and_person() {
    use LeaseState::{Agent, Paused, Person};
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    let lease = &agent.lease;
    let heard = watcher(lease, &["v1", "v2"], None);
    assert_eq!(at(&lease.view()), (Agent, 0, None));
    assert_eq!(agent.mcp.step(None), "0.0.0");

    // From agent: hand_back changes nothing; pause does.
    assert_eq!(at(&lease.op(Op::HandBack, "dev").await), (Agent, 0, None));
    assert_eq!(at(&lease.op(Op::Pause, "dev").await), (Paused, 1, None));
    // From paused: pause changes nothing; hand_back and take_over do.
    assert_eq!(at(&lease.op(Op::Pause, "dev").await), (Paused, 1, None));
    assert_eq!(at(&lease.op(Op::HandBack, "dev").await), (Agent, 2, None));
    assert_eq!(at(&lease.op(Op::HandBack, "dev").await), (Agent, 2, None));
    // From agent: take_over.
    let v = lease.take_over("dev", "v1").await.unwrap();
    assert_eq!(at(&v), (Person, 3, Some("v1")));
    // From person: take_over by the holder changes nothing; by another watcher it does.
    let v = lease.take_over("dev", "v1").await.unwrap();
    assert_eq!(at(&v), (Person, 3, Some("v1")));
    let v = lease.take_over("dev", "v2").await.unwrap();
    assert_eq!(at(&v), (Person, 4, Some("v2")));
    // A viewer that isn't watching is refused, and changes nothing.
    let e = lease.take_over("dev", "nobody").await.unwrap_err();
    assert_eq!(e.code, Code::PreconditionFailed);
    assert_eq!(
        e.message,
        format!("viewer nobody isn't watching session {}", agent.handle)
    );
    assert_eq!(at(&lease.view()), (Person, 4, Some("v2")));
    // From person: pause; from paused: take_over; from person: hand_back.
    assert_eq!(at(&lease.op(Op::Pause, "dev").await), (Paused, 5, None));
    let v = lease.take_over("dev", "v1").await.unwrap();
    assert_eq!(at(&v), (Person, 6, Some("v1")));
    assert_eq!(at(&lease.op(Op::HandBack, "dev").await), (Agent, 7, None));
    // released: only the holder's slot going releases it, to paused.
    let v = lease.take_over("dev", "v1").await.unwrap();
    assert_eq!(at(&v), (Person, 8, Some("v1")));
    lease.released("v2").await;
    assert_eq!(at(&lease.view()), (Person, 8, Some("v1")));
    lease.released("v1").await;
    assert_eq!(at(&lease.view()), (Paused, 9, None));
    lease.released("v1").await;
    assert_eq!(at(&lease.view()), (Paused, 9, None));

    // Every change, and only a change, reached the watchers' hub; the steps carry the epoch.
    until("the hub heard 9 changes", || {
        heard.load(Ordering::SeqCst) == 9
    })
    .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(heard.load(Ordering::SeqCst), 9);
    assert_eq!(agent.mcp.step(None), "9.0.0");
    assert_eq!(lease.view().json(), json!({"state": "paused", "epoch": 9}));
}

#[tokio::test]
async fn a_revoke_stops_the_act_and_releases_what_it_holds() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    watcher(&agent.lease, &["v1"], None);
    let h = agent.handle.clone();

    // An act holding Shift, Tab and `a` in a 5 s wait.
    let act = {
        let (state, h) = (state.clone(), h.clone());
        tokio::spawn(async move {
            call(
                &state,
                "act",
                json!({"handle": h, "return": "none", "actions": [
                    {"type": "key_down", "key": "shift"}, {"type": "key_down", "key": "tab"},
                    {"type": "key_down", "key": "a"},
                    {"type": "wait", "ms": 5000}]}),
            )
            .await
        })
    };
    until("all keys pressed", || {
        played.got().contains(&Got::K(u32::from('A'), true))
    })
    .await;
    let started = std::time::Instant::now();
    let v = agent.lease.take_over("dev", "v1").await.unwrap();
    assert_eq!(v.state, LeaseState::Person);
    // The op answered once the act had released, newest first.
    assert_eq!(
        played.take(),
        [
            Got::K(SHIFT, true),
            Got::K(TAB, true),
            Got::K(u32::from('A'), true),
            Got::K(u32::from('A'), false),
            Got::K(TAB, false),
            Got::K(SHIFT, false),
        ]
    );
    let result = act.await.unwrap();
    let sc = refused(&result, "control_revoked");
    assert_eq!(sc["retryable"], true);
    assert!(started.elapsed() < Duration::from_secs(2));
    // Nothing more reached the desktop.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(played.take().is_empty());

    // An act whose actions all went before a pause answers its result, with no screen.
    agent.lease.op(Op::HandBack, "dev").await;
    let act = {
        let (state, h) = (state.clone(), h.clone());
        tokio::spawn(async move {
            call(
                &state,
                "act",
                json!({"handle": h, "actions": [{"type": "click", "x": 10, "y": 10}]}),
            )
            .await
        })
    };
    until("the click's release", || {
        played
            .got()
            .iter()
            .any(|g| matches!(g, Got::P(_, _, 0, None)))
    })
    .await;
    let v = agent.lease.op(Op::Pause, "dev").await;
    assert_eq!(v.state, LeaseState::Paused);
    let result = act.await.unwrap();
    let sc = ok(&result);
    assert_eq!(sc["actions"], 1);
    assert_eq!(sc["observation"], Value::Null);
    // It took no screen.
    assert!(!played.got().iter().any(|g| matches!(g, Got::Observe(..))));
    // While paused, an act runs nothing: it is refused before its turn.
    let result = call(
        &state,
        "act",
        json!({"handle": h, "actions": [{"type": "click", "x": 10, "y": 10}]}),
    )
    .await;
    refused(&result, "paused");
}

#[tokio::test]
async fn calls_answer_the_lease_before_anything_else() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = dev_state(dir.path()).await;
    let token = TestAgent::dev(&mut state);
    let app = crate::http::router(state.clone());
    let (ssh, log) = state
        .agents
        .insert_fake_keyed("dev", "", "dev-ssh", Some("k1"));
    let (desk, played) = state.agents.insert_desk("dev", "", "desk", false);
    watcher(&ssh.lease, &["v1"], None);
    watcher(&desk.lease, &["v2"], None);
    let (s, d) = (ssh.handle.clone(), desk.handle.clone());
    let job = "j-000000000000000000000000";
    let decided = || async { entries(&state, "policy.decided").await.len() };
    let calls = |s: &str, d: &str| -> Vec<(&'static str, Value, bool)> {
        // (tool, arguments, acting)
        vec![
            ("shell_run", json!({"handle": s, "cmd": "id"}), true),
            (
                "shell_write",
                json!({"handle": s, "job": job, "chars": "x"}),
                true,
            ),
            ("shell_write", json!({"handle": s, "job": job}), false),
            (
                "fs_read",
                json!({"handle": s, "path": "/etc/hostname"}),
                false,
            ),
            (
                "fs_write",
                json!({"handle": s, "path": "/tmp/f", "if_match": "absent", "content": "x"}),
                true,
            ),
            (
                "wait_event",
                json!({"handle": s, "job": job, "timeout_ms": 0}),
                false,
            ),
            ("observe", json!({"handle": d}), false),
            (
                "act",
                json!({"handle": d, "actions": [{"type": "click", "x": 1, "y": 1}], "return": "none"}),
                true,
            ),
        ]
    };

    // 1. Taken over: every call is control_revoked, but wait_event without a job.
    ssh.lease.take_over("dev", "v1").await.unwrap();
    desk.lease.take_over("dev", "v2").await.unwrap();
    let before = decided().await;
    for (tool, args, _) in calls(&s, &d) {
        let result = call(&state, tool, args.clone()).await;
        let handle = args["handle"].as_str().unwrap();
        let sc = refused(&result, "control_revoked");
        assert_eq!(sc["retryable"], true);
        assert_eq!(
            line(&result),
            format!(
                "error code=control_revoked retryable=true: a person has taken over session {handle}: call wait_event with only the handle to wait until they hand it back"
            ),
            "{tool}"
        );
    }
    refused(
        &call(&state, "session_close", json!({"handle": s})).await,
        "control_revoked",
    );
    refused(
        &call(
            &state,
            "session_open",
            json!({"target": "dev-ssh", "open_key": "k1"}),
        )
        .await,
        "control_revoked",
    );
    // wait_event's approval and lease forms aren't refused.
    refused(
        &call(
            &state,
            "wait_event",
            json!({"handle": s, "approval_id": "ap-000000000000000000000000"}),
        )
        .await,
        "not_found",
    );
    let sc = ok(&call(&state, "wait_event", json!({"handle": s, "timeout_ms": 0})).await).clone();
    assert_eq!(sc["event"], "timeout");
    // REST alike.
    let rest_calls = [
        (
            "POST",
            format!("/sessions/{s}/jobs"),
            Some(json!({"cmd": "id"})),
        ),
        (
            "POST",
            format!("/sessions/{s}/jobs/{job}"),
            Some(json!({"chars": "x"})),
        ),
        ("POST", format!("/sessions/{s}/jobs/{job}"), Some(json!({}))),
        (
            "POST",
            format!("/sessions/{s}/fs/read"),
            Some(json!({"path": "/etc/hostname"})),
        ),
        (
            "POST",
            format!("/sessions/{s}/fs/write"),
            Some(json!({"path": "/tmp/f", "if_match": "absent", "content": "x"})),
        ),
        ("POST", format!("/sessions/{d}/observe"), Some(json!({}))),
        (
            "POST",
            format!("/sessions/{d}/act"),
            Some(json!({"actions": [{"type": "click", "x": 1, "y": 1}]})),
        ),
        ("DELETE", format!("/sessions/{s}"), None),
        (
            "POST",
            "/sessions".to_owned(),
            Some(json!({"target": "dev-ssh", "open_key": "k1"})),
        ),
    ];
    for (method, path, body) in &rest_calls {
        let (status, body) = rest(&app, &token, method, path, body.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {body}");
        assert_eq!(body["error"]["code"], "control_revoked", "{method} {path}");
        assert_eq!(body["error"]["retryable"], true);
    }
    // Nothing reached a session, was decided, or was remembered.
    assert!(log.lock().unwrap().is_empty());
    assert!(played.take().is_empty());
    assert_eq!(decided().await, before);

    // 2. Paused: acting calls are paused; reads go on, and so do reuse and close.
    ssh.lease.op(Op::Pause, "dev").await;
    desk.lease.op(Op::Pause, "dev").await;
    let before = decided().await;
    for (tool, args, acting) in calls(&s, &d) {
        let result = call(&state, tool, args).await;
        if acting {
            refused(&result, "paused");
        } else if tool == "wait_event" || tool == "shell_write" {
            // The fake knows no job: the job check refuses it, after the lease.
            refused(&result, "not_found");
        } else {
            ok(&result);
        }
    }
    for (method, path, body) in &rest_calls[..7] {
        let (status, body) = rest(&app, &token, method, path, body.clone()).await;
        let acting = path.ends_with("/jobs")
            || path.ends_with("/act")
            || path.ends_with("/fs/write")
            || body["error"]["code"] == "paused";
        if acting {
            assert_eq!(body["error"]["code"], "paused", "{method} {path}: {body}");
            assert_eq!(status, StatusCode::FORBIDDEN);
        } else {
            assert_ne!(body["error"]["code"], "paused", "{method} {path}: {body}");
        }
    }
    // The reads reached the sessions; nothing acting did.
    assert_eq!(
        *log.lock().unwrap(),
        ["read /etc/hostname", "read /etc/hostname"]
    );
    let got = played.take();
    assert!(got.iter().all(|g| matches!(g, Got::Observe(..))), "{got:?}");
    assert!(decided().await > before);
    let reused = call(
        &state,
        "session_open",
        json!({"target": "dev-ssh", "open_key": "k1"}),
    )
    .await;
    assert_eq!(ok(&reused)["created"], false);

    // 3. Handed back: the same acting call runs (nothing was remembered), and close works.
    ssh.lease.op(Op::HandBack, "dev").await;
    let ran = call(&state, "shell_run", json!({"handle": s, "cmd": "id"})).await;
    assert_eq!(ok(&ran)["replayed"], false);
    assert_eq!(log.lock().unwrap().last().unwrap(), "run id");
    ok(&call(&state, "session_close", json!({"handle": s})).await);
}

/// The idle TTL doesn't run while the agent doesn't hold the lease, and starts afresh at the
/// hand-back.
#[tokio::test]
async fn the_idle_ttl_waits_for_the_lease() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let ttl = Duration::from_millis(300);
    let (agent, _played) = state.agents.insert_desk_task("dev", "desk", ttl);
    // The idle TTL suspends the session, which keeps its handle.
    let awake = || !agent.suspended();
    agent.lease.op(Op::Pause, "dev").await;
    tokio::time::sleep(ttl * 3).await;
    assert!(awake(), "a paused session suspended");
    agent.lease.op(Op::HandBack, "dev").await;
    tokio::time::sleep(ttl / 2).await;
    assert!(awake(), "the idle TTL didn't start afresh at the hand-back");
    until("the idle suspend", || !awake()).await;
    assert!(
        state.agents.by_handle(&agent.handle).is_some(),
        "a suspended session keeps its handle"
    );
}

#[tokio::test]
async fn hand_back_invalidates_steps_and_returns_the_lease() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (desk, played) = state.agents.insert_desk("dev", "", "desk", false);
    let (ssh, log) = state.agents.insert_fake("dev", "", "dev-ssh");
    watcher(&desk.lease, &["v1"], None);
    watcher(&ssh.lease, &["v2"], Some("j-111111111111111111111111"));
    let d = desk.handle.clone();

    // A session no person touched has E = 0, and wait_event's lease form answers at once.
    let result = call(&state, "wait_event", json!({"handle": d})).await;
    let sc = ok(&result);
    assert_eq!(sc["event"], "lease_returned");
    assert_eq!(sc["lease"], json!({"state": "agent", "epoch": 0}));
    assert_eq!(sc["human_activity"], Value::Null);
    let old = sc["step"].as_str().unwrap().to_owned();
    assert!(old.starts_with("0."), "{old}");
    // Its structuredContent's members, in order.
    let keys: Vec<&str> = sc.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "event",
            "lease",
            "human_activity",
            // The session's newest request for a person.
            "request",
            "observation",
            "handle",
            "run_id",
            "step"
        ]
    );
    played.take();

    // Taken over; the person presses keys and a button (as the hub counts them).
    desk.lease.take_over("dev", "v1").await.unwrap();
    for _ in 0..21 {
        desk.lease.count(Press::Key);
    }
    desk.lease.count(Press::Pointer);
    desk.lease.count(Press::Pointer);
    // wait_event waits while the person holds it, and times out.
    let started = std::time::Instant::now();
    let result = call(
        &state,
        "wait_event",
        json!({"handle": d, "timeout_ms": 200}),
    )
    .await;
    assert!(started.elapsed() >= Duration::from_millis(190));
    let sc = ok(&result);
    assert_eq!(sc["event"], "timeout");
    assert_eq!(sc["lease"], json!({"state": "person", "epoch": 1}));
    assert_eq!(sc["human_activity"], Value::Null);
    assert_eq!(sc["observation"], Value::Null);
    assert_eq!(
        line(&result),
        format!(
            "event=timeout lease=person epoch=1 by=null took_control=null key_presses=null pointer_presses=null pastes=null job=null frame=null image=null screen=null region=null cursor=null omitted=null settled=null events=null step={}",
            sc["step"].as_str().unwrap()
        )
    );
    // A wait that the hand-back ends.
    let waiting = {
        let (state, d) = (state.clone(), d.clone());
        tokio::spawn(async move {
            call(
                &state,
                "wait_event",
                json!({"handle": d, "timeout_ms": 20000}),
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    desk.lease.op(Op::HandBack, "dev").await;
    let result = waiting.await.unwrap();
    let sc = ok(&result).clone();
    assert_eq!(sc["event"], "lease_returned");
    assert_eq!(sc["lease"], json!({"state": "agent", "epoch": 2}));
    let activity = &sc["human_activity"];
    let keys: Vec<&str> = activity
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "by",
            "took_control",
            "revoked_at",
            "returned_at",
            "key_presses",
            "pointer_presses",
            "pastes",
            "job"
        ]
    );
    assert_eq!(activity["by"], "dev");
    assert_eq!(activity["took_control"], true);
    assert_eq!(activity["key_presses"], 21);
    assert_eq!(activity["pointer_presses"], 2);
    assert_eq!(activity["pastes"], 0);
    assert_eq!(activity["job"], Value::Null);
    for at in ["revoked_at", "returned_at"] {
        let t = activity[at].as_str().unwrap();
        assert!(
            salsa_control::store::parse_rfc3339(t).is_some() && t.ends_with('Z') && t.len() == 20,
            "{t}"
        );
    }
    // A new screen, which set the lane's F; the image first, then the line.
    assert_eq!(sc["observation"]["frame"], 1);
    assert!(
        played
            .take()
            .iter()
            .any(|g| matches!(g, Got::Observe(None, None, None)))
    );
    let new = sc["step"].as_str().unwrap().to_owned();
    assert_eq!(new, "2.1.0");
    let content = result["content"].as_array().unwrap();
    assert_eq!(content[0]["type"], "image");
    assert_eq!(
        line(&result),
        format!(
            "event=lease_returned lease=agent epoch=2 by=dev took_control=true key_presses=21 pointer_presses=2 pastes=0 job=null frame=1 image=1365x768 screen=1920x1080 region=null cursor=null omitted=null settled=null events=null step={new}"
        )
    );
    // It never holds a key or a character.
    assert!(!result.to_string().contains("\"key\""));

    // The old step is refused before anything runs; the new one runs; none is fine.
    let act = |step: Option<&str>| {
        let mut args =
            json!({"handle": d, "actions": [{"type": "click", "x": 1, "y": 1}], "return": "none"});
        if let Some(step) = step {
            args["step"] = step.into();
        }
        args
    };
    let result = call(&state, "act", act(Some(&old))).await;
    let sc = refused(&result, "precondition_failed");
    assert_eq!(
        sc["message"],
        format!(
            "step {old} is from before the input lease changed: call wait_event with only the handle for the new step"
        )
    );
    assert!(played.take().is_empty());
    ok(&call(&state, "act", act(Some(&new))).await);
    assert!(!played.take().is_empty());

    // An ssh session: a pause and a hand-back; the summary names the job its watch held last,
    // and has no observation part.
    let s = ssh.handle.clone();
    ssh.lease.op(Op::Pause, "dev").await;
    ssh.lease.take_over("dev", "v2").await.unwrap();
    ssh.lease.count(Press::Paste);
    ssh.lease.op(Op::HandBack, "dev").await;
    let result = call(&state, "wait_event", json!({"handle": s})).await;
    let sc = ok(&result);
    assert_eq!(sc["human_activity"]["job"], "j-111111111111111111111111");
    assert_eq!(sc["human_activity"]["pastes"], 1);
    assert_eq!(sc["observation"], Value::Null);
    assert_eq!(
        line(&result),
        format!(
            "event=lease_returned lease=agent epoch=3 by=dev took_control=true key_presses=0 pointer_presses=0 pastes=1 job=j-111111111111111111111111 step={}",
            sc["step"].as_str().unwrap()
        )
    );
    assert!(sc["step"].as_str().unwrap().starts_with("3."));
    // An ssh step's old E is refused too.
    let result = call(
        &state,
        "shell_run",
        json!({"handle": s, "cmd": "id", "step": "0.0.0"}),
    )
    .await;
    refused(&result, "precondition_failed");
    assert!(log.lock().unwrap().is_empty());
    let step = sc["step"].as_str().unwrap();
    ok(&call(
        &state,
        "shell_run",
        json!({"handle": s, "cmd": "id", "step": step}),
    )
    .await);
}

#[tokio::test]
async fn lease_operations_are_audited_and_marked() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state
        .agents
        .insert_desk_task("dev", "desk", Duration::from_secs(600));
    watcher(&agent.lease, &["v1"], Some("j-111111111111111111111111"));
    let lease = &agent.lease;
    lease.op(Op::Pause, "u-alice").await;
    lease.op(Op::Pause, "u-alice").await;
    lease.take_over("u-alice", "v1").await.unwrap();
    lease.take_over("u-alice", "v1").await.unwrap();
    lease.released("v1").await;
    lease.op(Op::HandBack, "u-bob").await;
    lease.op(Op::HandBack, "u-bob").await;

    let want = [
        ("u-alice", "pause", "paused", 1, Value::Null),
        (
            "u-alice",
            "take_over",
            "person",
            2,
            json!("j-111111111111111111111111"),
        ),
        ("u-alice", "released", "paused", 3, Value::Null),
        ("u-bob", "hand_back", "agent", 4, Value::Null),
    ];
    let got = entries(&state, "session.lease").await;
    assert_eq!(got.len(), want.len(), "{got:?}");
    for ((actor, subject, detail), (by, op, st, epoch, job)) in got.iter().zip(&want) {
        assert_eq!(actor, by);
        assert_eq!(subject, &agent.session_id());
        assert_eq!(
            detail,
            &json!({"handle": agent.handle, "op": op, "state": st, "epoch": epoch, "job": job})
        );
    }
    // The marks reached the session's adapter, through its hub, in order.
    until("four marks", || {
        played
            .got()
            .iter()
            .filter(|g| matches!(g, Got::Record(7, _)))
            .count()
            == 4
    })
    .await;
    let marks: Vec<Value> = played
        .got()
        .into_iter()
        .filter_map(|g| match g {
            Got::Record(7, payload) => Some(serde_json::from_slice(&payload).unwrap()),
            _ => None,
        })
        .collect();
    for (mark, (by, op, st, epoch, job)) in marks.iter().zip(&want) {
        assert_eq!(
            mark,
            &json!({"event": "lease", "op": op, "state": st, "epoch": epoch, "by": by, "job": job})
        );
    }
}

/// Login mode at `https://localhost:8444`, with alice's and bob's sessions: their cookies.
async fn login(dir: &std::path::Path) -> (AppState, [String; 2]) {
    let settings = salsa_control::oidc::Settings {
        issuer: "https://127.0.0.1:9/dex".into(),
        client_id: "salsa".into(),
        client_secret: salsa_control::oidc::ClientSecret::new(b"s".to_vec()),
        scopes: vec!["openid".into()],
        extra_roots: Vec::new(),
    };
    let config = crate::EdgeConfig {
        web_root: Some(dir.to_path_buf()),
        state_dir: dir.join("state"),
        public_url: Some("https://localhost:8444".into()),
        targets: crate::config::Config {
            oidc: Some(crate::config::Oidc(Arc::new(settings))),
            // As without `[admin]` in login mode: neither alice nor bob has it at first.
            admin_roles: vec!["admin".into()],
            ..crate::config::Config::default()
        },
        dev: false,
        ..crate::EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = crate::test_state(config, supervisor).await;
    let cookies = state
        .db
        .run(|s| {
            let mut out = Vec::new();
            // dev-ssh, in the inventory, for role ops.
            let entry = salsa_control::inventory::TargetInput {
                group: None,
                client: false,
                client_of: None,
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
                name: "dev-ssh".into(),
                kind: salsa_control::inventory::TargetKind::Ssh,
                host: Some("127.0.0.1".into()),
                port: Some(22),
                url: None,
                headers: Vec::new(),
                user: "u".into(),
                host_key_sha256: Some(PIN.into()),
                host_ca: None,
                max_sessions: None,
                sudo_path: None,
                password_ref: None,
                osc52: None,
                osc8_schemes: None,
                roles: vec!["ops".into()],
                tags: Vec::new(),
            }
            .check()
            .map_err(|e| anyhow::anyhow!(e))?;
            s.add_target(&entry, false, 1)?;
            for sub in ["alice", "bob"] {
                // Both may use dev-ssh: what tells them apart is whose agent it is.
                s.grant(
                    &format!("{sub}@example.test"),
                    "ops",
                    salsa_control::store::now(),
                )?;
                let user = s.upsert_user(
                    &salsa_control::users::Identity {
                        issuer: "https://127.0.0.1:9/dex".into(),
                        subject: sub.into(),
                        email: Some(format!("{sub}@example.test")),
                        email_verified: true,
                        name: None,
                    },
                    salsa_control::store::now(),
                )?;
                let token = s.create_session(
                    &user,
                    salsa_control::sessions::Method::Oidc,
                    3600,
                    salsa_control::store::now(),
                )?;
                out.push(format!("__Host-salsa_session={}", token.expose()));
            }
            Ok(out)
        })
        .await
        .unwrap();
    (state, cookies.try_into().unwrap())
}

/// A page request as the cookie's user: its status and body.
async fn page(
    app: &Router,
    method: &str,
    uri: &str,
    cookie: &str,
    body: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "localhost:8444")
        .header("origin", "https://localhost:8444")
        .header("sec-fetch-site", "same-origin")
        .header("cookie", cookie);
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let body = body.map_or_else(Body::empty, |b| Body::from(b.to_owned()));
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// `agent_session_list`'s path; a session's lease is under it.
const SESSIONS: &str = "/api/v1/me/agent-sessions";

#[tokio::test]
async fn agents_sessions_and_leases_are_the_users_own() {
    let dir = tempfile::tempdir().unwrap();
    let (state, [alice, bob]) = login(dir.path()).await;
    let app = crate::http::router(state.clone());
    // Alice's connector token: her agent.
    let (status, minted) = page(
        &app,
        "POST",
        "/api/v1/me/connector-tokens",
        &alice,
        Some(r#"{"name": "demo", "tools": ["shell_run", "wait_event"], "targets": ["dev-ssh"], "ttl_s": 3600}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{minted}");
    let (_, agents) = page(&app, "GET", "/api/v1/me/connector-tokens", &alice, None).await;
    let ct = agents["items"][0]["agent"].as_str().unwrap().to_owned();
    assert!(ct.starts_with("ct-"), "{agents}");

    // Its sessions: an ssh session with tty jobs and a plain one, and a desktop; newest first.
    let (ssh, _) = state.agents.insert_fake(&ct, "", "dev-ssh");
    ssh.note_tty_job(
        "j-000000000000000000000001",
        &"x".repeat(250),
        salsa_ipc::TtySize { cols: 80, rows: 24 },
    );
    for i in 2..=10 {
        ssh.note_tty_job(
            &format!("j-0000000000000000000000{i:02}"),
            "bash -i",
            salsa_ipc::TtySize {
                cols: 100,
                rows: 30,
            },
        );
    }
    let (desk, _) = state.agents.insert_desk(&ct, "", "desk", false);
    // Someone else's session, which neither user lists.
    let (other, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    // `agent_session_list` (the old page's `GET /api/agents/sessions`), on one page: newest
    // first by the second each opened, then by handle (the old route's order was the opening
    // order; the contract's keys must be the items' own, for its cursor).
    let (status, body) = page(&app, "GET", SESSIONS, &alice, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["next_cursor"], Value::Null, "{body}");
    let sessions = body["items"].as_array().unwrap();
    assert_eq!(sessions.len(), 2, "{body}");
    let listed: Vec<&str> = sessions
        .iter()
        .map(|s| s["handle"].as_str().unwrap())
        .collect();
    let mut order = [&desk, &ssh];
    order.sort_by_key(|a| (std::cmp::Reverse(a.created), a.handle.clone()));
    assert_eq!(listed, order.map(|a| a.handle.as_str()), "{body}");
    let at = |handle: &str| sessions.iter().find(|s| s["handle"] == handle).unwrap();
    let created = |v: &Value| salsa_control::store::parse_rfc3339(v.as_str().unwrap()).is_some();
    let d = at(&desk.handle);
    assert!(created(&d["created"]));
    assert_eq!(
        d,
        &json!({"handle": desk.handle, "agent": ct, "agent_name": "demo", "target": "desk",
            "kind": "vnc", "created": d["created"], "lease": {"state": "agent", "epoch": 0},
            "watch": desk.handle, "jobs": [], "request": null, "suspended": false,
            "suspended_reason": null})
    );
    let s = at(&ssh.handle);
    let keys: Vec<&str> = s.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "handle",
            "agent",
            "agent_name",
            "target",
            "kind",
            "created",
            "lease",
            "watch",
            "jobs",
            "request",
            "suspended",
            "suspended_reason"
        ]
    );
    assert_eq!(s["handle"], ssh.handle);
    assert_eq!(s["kind"], "ssh");
    assert_eq!(s["watch"], Value::Null);
    // At most 8 tty jobs, newest first, each exactly its members.
    let jobs = s["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 8);
    assert_eq!(jobs[0]["job"], "j-000000000000000000000010");
    assert_eq!(jobs[7]["job"], "j-000000000000000000000003");
    let j = &jobs[0];
    assert!(created(&j["created"]));
    assert_eq!(
        j,
        &json!({"job": "j-000000000000000000000010", "command": "bash -i", "cols": 100,
            "rows": 30, "created": j["created"],
            "watch": format!("{}/j-000000000000000000000010", ssh.handle)})
    );
    // A long command is cut to 200 characters: its first 199 and an ellipsis.
    let (keep, _) = state.agents.insert_fake(&ct, "", "dev-ssh");
    keep.note_tty_job(
        "j-000000000000000000000001",
        &"x".repeat(250),
        salsa_ipc::TtySize { cols: 80, rows: 24 },
    );
    let (_, body) = page(&app, "GET", SESSIONS, &alice, None).await;
    let kept = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["handle"] == keep.handle)
        .unwrap();
    let command = kept["jobs"][0]["command"].as_str().unwrap();
    assert_eq!(command.chars().count(), 200);
    assert_eq!(command, format!("{}…", "x".repeat(199)));

    // Bob's list has none of them; his lease is 404, as for a handle that doesn't exist.
    let (_, body) = page(&app, "GET", SESSIONS, &bob, None).await;
    assert_eq!(body, json!({"items": [], "next_cursor": null}));
    for handle in [&desk.handle, &other.handle, "sh-000000000000000000000000"] {
        for who in [&bob, &alice] {
            if who == &alice && *handle == desk.handle {
                continue;
            }
            let (status, body) = page(
                &app,
                "POST",
                &format!("{SESSIONS}/{handle}/lease"),
                who,
                Some(r#"{"op": "pause"}"#),
            )
            .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{handle}: {body}");
            assert_eq!(body["code"], "not_found");
            assert_eq!(
                body["detail"],
                format!("no session {handle} of your agents")
            );
        }
    }
    assert_eq!(desk.lease.view().state, LeaseState::Agent);

    // The body's rules (`agent_session_lease`), each refusal naming its member.
    let lease_uri = format!("{SESSIONS}/{}/lease", desk.handle);
    let long = format!(r#"{{"op": "take_over", "viewer": "{}"}}"#, "v".repeat(129));
    for (bad, member) in [
        (r#"{"op": "take_over"}"#, "/viewer"),
        (r#"{"op": "pause", "viewer": "v"}"#, "/viewer"),
        (r#"{"op": "bogus"}"#, "/op"),
        (r#"{"op": "pause", "x": 1}"#, "/x"),
        (r#"{"op": "take_over", "viewer": ""}"#, "/viewer"),
        (r#"{"op": 1}"#, "/op"),
        ("[]", ""),
        ("nope", ""),
        (long.as_str(), "/viewer"),
    ] {
        let (status, body) = page(&app, "POST", &lease_uri, &alice, Some(bad)).await;
        problem(
            status,
            &body,
            StatusCode::BAD_REQUEST,
            "invalid_request",
            &[member],
        );
    }
    let huge = format!(r#"{{"op": "pause", "pad": "{}"}}"#, "x".repeat(5000));
    let (status, _) = page(&app, "POST", &lease_uri, &alice, Some(&huge)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);

    // Alice's ops: a pause, then a take-over by a viewer that isn't watching is 409.
    let (status, body) = page(&app, "POST", &lease_uri, &alice, Some(r#"{"op": "pause"}"#)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({"handle": desk.handle, "lease": {"state": "paused", "epoch": 1}, "request": null})
    );
    let (status, body) = page(
        &app,
        "POST",
        &lease_uri,
        &alice,
        Some(r#"{"op": "take_over", "viewer": "vw-x"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "precondition_failed");
    assert_eq!(
        body["detail"],
        format!("viewer vw-x isn't watching session {}", desk.handle)
    );
    watcher(&desk.lease, &["vw-x"], None);
    let (status, body) = page(
        &app,
        "POST",
        &lease_uri,
        &alice,
        Some(r#"{"op": "take_over", "viewer": "vw-x"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["lease"], json!({"state": "person", "epoch": 2}));
    // The audit names her.
    let entries = entries(&state, "session.lease").await;
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().all(|(actor, _, _)| actor.starts_with("u-")));
    // The launch of a watch id is hers alone.
    for (who, want) in [(&alice, StatusCode::OK), (&bob, StatusCode::NOT_FOUND)] {
        let body = json!({"join": desk.handle}).to_string();
        let (status, answer) = page(&app, "POST", "/api/v1/launches", who, Some(&body)).await;
        assert_eq!(status, want, "{answer}");
    }
}

/// A problem's status, code and the pointers its `errors` name.
fn problem(status: StatusCode, body: &Value, want: StatusCode, code: &str, pointers: &[&str]) {
    assert_eq!(status, want, "{body}");
    assert_eq!(body["code"], code, "{body}");
    let named: Vec<&str> = body["errors"]
        .as_array()
        .map(|errors| errors.iter().map(|e| e["name"].as_str().unwrap()).collect())
        .unwrap_or_default();
    assert_eq!(named, pointers, "{body}");
}

/// `agent_session_lease` is the old page's lease in the contract. Another's
/// session is 404, as one that doesn't exist; the body's rules name their member; a pause, a
/// take-over by a slot that watches (409 for one that doesn't) and a hand-back each answer the
/// lease and the open request, and are audited as the person.
#[tokio::test]
async fn the_lease_operation_is_the_person_s_own_agents_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let (state, [alice, bob]) = login(dir.path()).await;
    let app = crate::http::router(state.clone());
    let (status, minted) = page(
        &app,
        "POST",
        "/api/v1/me/connector-tokens",
        &alice,
        Some(r#"{"name": "demo", "tools": ["shell_run", "wait_event"], "targets": ["dev-ssh"], "ttl_s": 3600}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{minted}");
    let (_, agents) = page(&app, "GET", "/api/v1/me/connector-tokens", &alice, None).await;
    let ct = agents["items"][0]["agent"].as_str().unwrap().to_owned();
    let (desk, _) = state.agents.insert_desk(&ct, "", "desk", false);
    let (other, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    let uri = |h: &str| format!("/api/v1/me/agent-sessions/{h}/lease");

    // Bob's call on Alice's session, and anyone's on a session no agent of theirs has: 404.
    for (who, handle) in [
        (&bob, desk.handle.as_str()),
        (&alice, other.handle.as_str()),
        (&alice, "sh-000000000000000000000000"),
    ] {
        let (status, body) =
            page(&app, "POST", &uri(handle), who, Some(r#"{"op": "pause"}"#)).await;
        problem(status, &body, StatusCode::NOT_FOUND, "not_found", &[]);
        assert_eq!(
            body["detail"],
            format!("no session {handle} of your agents")
        );
    }
    assert_eq!(desk.lease.view().state, LeaseState::Agent);
    assert_eq!(other.lease.view().state, LeaseState::Agent);

    // The body's rules, each naming its member.
    let mine = uri(&desk.handle);
    for (bad, pointers) in [
        (r#"{"op": "take_over"}"#, &["/viewer"][..]),
        (r#"{"op": "pause", "viewer": "v"}"#, &["/viewer"]),
        (r#"{"op": "bogus"}"#, &["/op"]),
        (r#"{"op": "pause", "x": 1}"#, &["/x"]),
        (r#"{"op": "take_over", "viewer": ""}"#, &["/viewer"]),
        (r#"{"op": 1}"#, &["/op"]),
        ("[]", &[""]),
    ] {
        let (status, body) = page(&app, "POST", &mine, &alice, Some(bad)).await;
        problem(
            status,
            &body,
            StatusCode::BAD_REQUEST,
            "invalid_request",
            pointers,
        );
    }
    let long = format!(r#"{{"op": "take_over", "viewer": "{}"}}"#, "v".repeat(129));
    let (status, body) = page(&app, "POST", &mine, &alice, Some(&long)).await;
    problem(
        status,
        &body,
        StatusCode::BAD_REQUEST,
        "invalid_request",
        &["/viewer"],
    );
    let (status, body) = page(
        &app,
        "POST",
        &format!("{mine}?x=1"),
        &alice,
        Some(r#"{"op": "pause"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let huge = format!(r#"{{"op": "pause", "pad": "{}"}}"#, "x".repeat(5000));
    let (status, _) = page(&app, "POST", &mine, &alice, Some(&huge)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(desk.lease.view().state, LeaseState::Agent);

    // A pause; a take-over by a slot that doesn't watch is 409; one that does takes control.
    let (status, body) = page(&app, "POST", &mine, &alice, Some(r#"{"op": "pause"}"#)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"handle": desk.handle, "lease": {"state": "paused", "epoch": 1}, "request": null})
    );
    let take = r#"{"op": "take_over", "viewer": "vw-x"}"#;
    let (status, body) = page(&app, "POST", &mine, &alice, Some(take)).await;
    problem(
        status,
        &body,
        StatusCode::CONFLICT,
        "precondition_failed",
        &[],
    );
    assert_eq!(
        body["detail"],
        format!("viewer vw-x isn't watching session {}", desk.handle)
    );
    watcher(&desk.lease, &["vw-x"], None);
    let (status, body) = page(&app, "POST", &mine, &alice, Some(take)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["lease"], json!({"state": "person", "epoch": 2}));
    assert_eq!(desk.lease.view().holder.as_deref(), Some("vw-x"));
    let (status, body) = page(&app, "POST", &mine, &alice, Some(r#"{"op": "hand_back"}"#)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["lease"], json!({"state": "agent", "epoch": 3}));
    // Each change is audited as her.
    let entries = entries(&state, "session.lease").await;
    assert_eq!(entries.len(), 3, "{entries:?}");
    assert!(entries.iter().all(|(actor, _, _)| actor.starts_with("u-")));
}

/// Freezes or resumes a desktop session's input as its adapter's `recording` notice does.
fn freeze(agent: &crate::agent::Agent, frozen: bool) {
    agent.desk().unwrap().hub().frozen.send_replace(frozen);
}

const BEHIND: &str =
    "the session's recording is 10 s behind: actions are held until it catches up; try again";

/// While a `fail_closed` recording has frozen input, an act runs nothing
/// and is refused with `recording_behind`, retryable, over MCP and REST; execute-once doesn't
/// remember it; `observe` works; after the resume the same act runs.
#[tokio::test]
async fn act_is_refused_while_the_recording_is_frozen() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = dev_state(dir.path()).await;
    let token = TestAgent::dev(&mut state);
    let app = crate::http::router(state.clone());
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();
    let act = json!({"handle": h, "return": "none", "space": "screen",
        "actions": [{"type": "move", "x": 50, "y": 50}]});

    // The hub takes the adapter's notices: a blocked `recording` notice freezes, an allowed one
    // resumes.
    let (watched, played_hub) = state.agents.insert_watched_desk("dev", "desk");
    let frozen = || *watched.desk().unwrap().hub().frozen.borrow();
    for allowed in [false, true] {
        let notice = salsa_ipc::Notice {
            kind: "recording".into(),
            allowed,
            count: 1,
            detail: None,
            controller_only: false,
        };
        played_hub
            .events
            .send(crate::session::Event::Message(
                salsa_ipc::FromAdapter::Notice(notice),
            ))
            .await
            .unwrap();
        until("the hub took the notice", || frozen() == !allowed).await;
    }

    freeze(&agent, true);
    // MCP: a tool error, retryable, with its message.
    let result = call(&state, "act", act.clone()).await;
    let sc = refused(&result, "recording_behind");
    assert_eq!(sc["retryable"], true);
    assert_eq!(sc["message"], BEHIND);
    // REST: 503, retryable.
    let (status, body) = rest(
        &app,
        &token,
        "POST",
        &format!("/sessions/{h}/act"),
        Some(
            json!({"actions": [{"type": "move", "x": 50, "y": 50}], "return": "none",
            "space": "screen"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"]["code"], "recording_behind");
    assert_eq!(body["error"]["retryable"], true);
    assert_eq!(body["error"]["message"], BEHIND);
    // Nothing went to the adapter.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(played.take().is_empty());
    // observe is a read: it works.
    let sc = ok(&call(&state, "observe", json!({"handle": h})).await).clone();
    assert!(sc["image"].is_object(), "{sc}");

    // Resumed: the same act, with the same key, runs (it wasn't remembered).
    freeze(&agent, false);
    played.take();
    let result = call(&state, "act", act).await;
    let sc = ok(&result);
    assert_eq!(sc["replayed"], false, "{result}");
    assert_eq!(sc["actions"], 1);
    until("the move", || played.got().len() > 1).await;
    // The first act after the observation: checked, then run.
    assert_eq!(played.take(), [Got::Tiles, Got::P(50, 50, 0, None)]);
}

/// An act running when input freezes sends no further input, releases what
/// it holds, and is refused with `recording_behind`.
#[tokio::test]
async fn an_act_stops_when_the_recording_freezes() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    watcher(&agent.lease, &["v1"], None);
    let h = agent.handle.clone();
    // Shift, Tab and `a` held through a 5 s wait, then `b`.
    let act = {
        let (state, h) = (state.clone(), h.clone());
        tokio::spawn(async move {
            call(
                &state,
                "act",
                json!({"handle": h, "return": "none", "actions": [
                    {"type": "key_down", "key": "shift"}, {"type": "key_down", "key": "tab"},
                    {"type": "key_down", "key": "a"},
                    {"type": "wait", "ms": 5000}, {"type": "type", "text": "b"}]}),
            )
            .await
        })
    };
    for _ in 0..100 {
        if played.got().contains(&Got::K(u32::from('A'), true)) || act.is_finished() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!act.is_finished(), "{:?}", act.await);
    let started = std::time::Instant::now();
    freeze(&agent, true);
    let result = act.await.unwrap();
    let sc = refused(&result, "recording_behind");
    assert_eq!(sc["retryable"], true);
    assert_eq!(sc["message"], BEHIND);
    assert!(started.elapsed() < Duration::from_secs(2));
    // What it held was released, newest first, and `b` never went.
    assert_eq!(
        played.take(),
        [
            Got::K(SHIFT, true),
            Got::K(TAB, true),
            Got::K(u32::from('A'), true),
            Got::K(u32::from('A'), false),
            Got::K(TAB, false),
            Got::K(SHIFT, false),
        ]
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(played.take().is_empty());
    // While it stays frozen, the next act is refused at once.
    let result = call(
        &state,
        "act",
        json!({"handle": h, "return": "none", "actions": [{"type": "type", "text": "c"}]}),
    )
    .await;
    refused(&result, "recording_behind");
    assert!(played.take().is_empty());
}

/// A held call of `agent`'s for `approver`: a shell command, or with `png` a desktop act held on
/// a screen.
fn held(
    state: &AppState,
    approver: &str,
    agent: &str,
    command: &str,
    png: Option<&[u8]>,
) -> crate::approvals::Approval {
    use crate::approvals::{Approval, Binding, HeldScreen, ImageMeta, ScreenPng, Status};
    use salsa_control::policy::{Action, Call};
    let screen = png.map(|png| HeldScreen {
        bound: crate::desktop::Bound {
            step: "0.1.0".into(),
            screen: (1024, 768),
            tiles: vec![(0, 7)],
            whole: false,
            targets: vec![(200, 100)],
            blinks: Vec::new(),
        },
        frame: 3,
        image: Some(ImageMeta {
            width: 1024,
            height: 768,
            mime_type: "image/png",
            sha256: "ab".repeat(32),
            bytes: png.len(),
        }),
        targets: vec![(200, 100)],
        region: None,
        png: Some(ScreenPng(png.to_vec().into())),
    });
    state
        .approvals
        .create(Approval {
            id: String::new(),
            approver: approver.into(),
            user_label: None,
            binding: Binding {
                principal: agent.into(),
                run: String::new(),
                handle: String::new(),
                tool: if png.is_some() { "act" } else { "shell_run" },
                args: command.into(),
            },
            agent_kind: "connector",
            agent_name: "demo".into(),
            target: "dev-ssh".into(),
            tags: vec!["prod".into()],
            action: if png.is_some() {
                Action::Pointer
            } else {
                Action::ShellRun
            },
            call: Call {
                command: command.into(),
                ..Call::default()
            },
            setup: crate::policy::Setup::default(),
            justification: Some("<b>because</b>".into()),
            policies: vec!["confirm-prod".into()],
            policy: "0".repeat(64),
            safety_checks: screen.as_ref().map(|_| {
                vec![crate::desktop::SafetyCheck {
                    id: "cu_sc_1".into(),
                    code: None,
                    message: "<i>flagged</i>".into(),
                }]
            }),
            screen,
            based_on: None,
            grace_ms: None,
            status: Status::Pending,
            created_ms: 0,
            expires_ms: 0,
            decided_ms: None,
        })
        .unwrap()
}

/// A page's GET as the cookie's user: its status, content type and bytes.
async fn page_bytes(app: &Router, uri: &str, cookie: &str) -> (StatusCode, String, Vec<u8>) {
    let request = Request::builder()
        .uri(uri)
        .header("host", "localhost:8444")
        .header("sec-fetch-site", "same-origin")
        .header("cookie", cookie)
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let kind = response
        .headers()
        .get("content-type")
        .map(|v| v.to_str().unwrap().to_owned())
        .unwrap_or_default();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, kind, bytes.to_vec())
}

/// A person's confirmations through the contract. Each lists their
/// own pending ones, newest first; another's is 404 to read, to decide and for its screen, as one
/// that doesn't exist; a decision's body names `/decision`; a decided one is 412; a desktop act's
/// screen is its PNG while pending; each decision is audited as the person.
#[tokio::test]
async fn a_person_reads_and_decides_their_agents_confirmations() {
    let dir = tempfile::tempdir().unwrap();
    let (state, [alice, bob]) = login(dir.path()).await;
    let app = crate::http::router(state.clone());
    let (_, me) = page(&app, "GET", "/api/v1/me", &alice, None).await;
    let alice_id = me["id"].as_str().unwrap().to_owned();
    let (_, me) = page(&app, "GET", "/api/v1/me", &bob, None).await;
    let bob_id = me["id"].as_str().unwrap().to_owned();
    let agent = format!("ct-0123456789abcdef01234567/for:{alice_id}");
    let shell = held(&state, &alice_id, &agent, "uname -a", None);
    let png: &[u8] = b"\x89PNG\r\n\x1a\nscreen";
    let act = held(&state, &alice_id, &agent, "click 200,100", Some(png));
    let bobs = held(&state, &bob_id, "dev", "id", None);
    let ids = |body: &Value| -> Vec<String> {
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["id"].as_str().unwrap().to_owned())
            .collect()
    };

    // Each lists their own, newest first, a page at a time.
    let (status, body) = page(&app, "GET", "/api/v1/me/approvals", &alice, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(ids(&body), [act.id.clone(), shell.id.clone()]);
    assert_eq!(body["items"][0], crate::me_approvals_api::item(&act, true));
    assert_eq!(body["next_cursor"], Value::Null);
    let (_, first) = page(&app, "GET", "/api/v1/me/approvals?limit=1", &alice, None).await;
    assert_eq!(ids(&first), std::slice::from_ref(&act.id));
    let next = first["next_cursor"].as_str().unwrap();
    let (_, second) = page(
        &app,
        "GET",
        &format!("/api/v1/me/approvals?limit=1&cursor={next}"),
        &alice,
        None,
    )
    .await;
    assert_eq!(ids(&second), std::slice::from_ref(&shell.id));
    assert_eq!(second["next_cursor"], Value::Null);
    let (_, body) = page(&app, "GET", "/api/v1/me/approvals", &bob, None).await;
    assert_eq!(ids(&body), std::slice::from_ref(&bobs.id));
    let (status, body) = page(&app, "GET", "/api/v1/me/approvals?x=1", &alice, None).await;
    problem(
        status,
        &body,
        StatusCode::BAD_REQUEST,
        "invalid_request",
        &["x"],
    );

    // Another's, and one that doesn't exist: 404 to read, to decide, and for the screen.
    let one = |id: &str| format!("/api/v1/me/approvals/{id}");
    let confirm = Some(r#"{"decision": "confirm"}"#);
    for (who, id) in [
        (&bob, act.id.as_str()),
        (&alice, bobs.id.as_str()),
        (&alice, "ap-000000000000000000000000"),
    ] {
        let (status, body) = page(&app, "GET", &one(id), who, None).await;
        problem(status, &body, StatusCode::NOT_FOUND, "not_found", &[]);
        assert_eq!(body["detail"], format!("no confirmation {id} of yours"));
        let (status, body) = page(&app, "POST", &one(id), who, confirm).await;
        problem(status, &body, StatusCode::NOT_FOUND, "not_found", &[]);
        let (status, _, _) = page_bytes(&app, &format!("{}/screen", one(id)), who).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    assert_eq!(
        state.approvals.get(&act.id).unwrap().status.as_str(),
        "pending"
    );

    // One's own: the item, and an act's screen byte for byte; a shell call has none.
    let (status, body) = page(&app, "GET", &one(&act.id), &alice, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, crate::me_approvals_api::item(&act, true));
    assert_eq!(body["justification"], "<b>because</b>");
    // A model's safety check has every member: its code null when it gave none.
    assert_eq!(
        body["safety_checks"],
        json!([{"id": "cu_sc_1", "message": "<i>flagged</i>", "code": null}])
    );
    let (status, kind, bytes) = page_bytes(&app, &format!("{}/screen", one(&act.id)), &alice).await;
    assert_eq!(
        (status, kind.as_str(), &bytes[..]),
        (StatusCode::OK, "image/png", png)
    );
    let (status, _, _) = page_bytes(&app, &format!("{}/screen", one(&shell.id)), &alice).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A decision's body names its member; a query, and a large body, are refused too.
    for bad in [
        r#"{"decision": "maybe"}"#,
        r#"{"decision": "confirm", "x": 1}"#,
        r#"{}"#,
        "[]",
    ] {
        let (status, body) = page(&app, "POST", &one(&shell.id), &alice, Some(bad)).await;
        problem(
            status,
            &body,
            StatusCode::BAD_REQUEST,
            "invalid_request",
            &["/decision"],
        );
    }
    let (status, body) = page(
        &app,
        "POST",
        &format!("{}?x=1", one(&shell.id)),
        &alice,
        confirm,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let huge = format!(
        r#"{{"decision": "confirm", "pad": "{}"}}"#,
        "x".repeat(5000)
    );
    let (status, _) = page(&app, "POST", &one(&shell.id), &alice, Some(&huge)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);

    // Confirmed: the item, decided; again, 412; the list holds the other alone.
    let (status, body) = page(&app, "POST", &one(&shell.id), &alice, confirm).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (&body["id"], &body["status"]),
        (&json!(shell.id), &json!("confirmed"))
    );
    assert!(body["decided_at"].is_string());
    let (status, body) = page(
        &app,
        "POST",
        &one(&shell.id),
        &alice,
        Some(r#"{"decision": "decline"}"#),
    )
    .await;
    problem(status, &body, StatusCode::PRECONDITION_FAILED, "stale", &[]);
    let (_, body) = page(&app, "GET", "/api/v1/me/approvals", &alice, None).await;
    assert_eq!(ids(&body), std::slice::from_ref(&act.id));
    // Declined: its screen goes with it.
    let (status, body) = page(
        &app,
        "POST",
        &one(&act.id),
        &alice,
        Some(r#"{"decision": "decline"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "declined");
    let (status, _, _) = page_bytes(&app, &format!("{}/screen", one(&act.id)), &alice).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, body) = page(&app, "GET", &one(&act.id), &alice, None).await;
    assert_eq!(body["status"], "declined");

    // Each decision audited as her, through the page.
    let entries = entries(&state, "approval.decided").await;
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert!(
        entries
            .iter()
            .all(|(actor, _, d)| *actor == alice_id && d["via"] == "page")
    );
}

/// When `waiting_get` reads again while it waits with nothing changed here. Where the store's
/// commits can't be seen (the kill lane has no change counter: Postgres, or a test's state),
/// every second, as it always did. Where they are seen: at a commit, so an approval held
/// anywhere shows at once; at the earliest pending approval's expiry, which no commit tells
/// of; and not otherwise, so a person with nothing waiting costs the store nothing.
#[tokio::test]
async fn a_wait_reads_at_a_commit_and_at_an_expiry_and_every_second_where_commits_are_unseen() {
    let dir = tempfile::tempdir().unwrap();
    let (state, [alice, _bob]) = login(dir.path()).await;
    let app = crate::http::router(state.clone());
    let (_, me) = page(&app, "GET", "/api/v1/me", &alice, None).await;
    let alice_id = me["id"].as_str().unwrap().to_owned();
    let (_, first) = page(&app, "GET", "/api/v1/me/waiting", &alice, None).await;
    let version = first["version"].as_str().unwrap().to_owned();
    let wait = |version: &str, ms: u64| format!("/api/v1/me/waiting?after={version}&wait_ms={ms}");
    let looks = || state.changes.read().0;

    // Commits unseen: a read at the start and one each second of a 2.5 s wait.
    let before = looks();
    page(&app, "GET", &wait(&version, 2500), &alice, None).await;
    assert_eq!(looks() - before, 3, "a read each second");

    // Commits seen, and none lands: the one read at the start.
    state.db.looked(true, false);
    let before = looks();
    page(&app, "GET", &wait(&version, 2500), &alice, None).await;
    assert_eq!(looks() - before, 1, "no read without a commit");

    // A confirmation held meanwhile is read at its commit.
    let waiter = {
        let (app, alice, uri) = (app.clone(), alice.clone(), wait(&version, 20_000));
        tokio::spawn(async move { page(&app, "GET", &uri, &alice, None).await })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    let agent = format!("ct-0123456789abcdef01234567/for:{alice_id}");
    let shell = held(&state, &alice_id, &agent, "uname -a", None);
    let committed = std::time::Instant::now();
    // The kill lane's word, as its look at the commit gives it.
    state.db.looked(true, true);
    let (_, changed) = waiter.await.unwrap();
    assert!(
        committed.elapsed() < Duration::from_millis(500),
        "{:?}",
        committed.elapsed()
    );
    assert_eq!(
        changed["approvals"],
        json!([crate::me_approvals_api::item(&shell, true)])
    );
    let with_one = changed["version"].as_str().unwrap().to_owned();

    // It expires 1.5 s from now, and nothing is written when it does: the wait reads at that
    // instant, well inside the second a read each second took, and answers without it.
    let expires = i64::try_from(state.approvals.now()).unwrap() + 1500;
    let id = shell.id.clone();
    state
        .db
        .run(move |s| {
            s.execute_batch(&format!(
                "UPDATE approvals SET expires_ms = {expires} WHERE id = '{id}'"
            ))
        })
        .await
        .unwrap();
    // The page's version of the list has the new expiry.
    let (_, shorter) = page(&app, "GET", "/api/v1/me/waiting", &alice, None).await;
    assert_eq!(shorter["approvals"].as_array().unwrap().len(), 1);
    let with_shorter = shorter["version"].as_str().unwrap().to_owned();
    assert_ne!(with_shorter, with_one);
    let before = looks();
    let started = std::time::Instant::now();
    let (_, expired) = page(&app, "GET", &wait(&with_shorter, 20_000), &alice, None).await;
    let took = started.elapsed();
    assert_eq!(expired["approvals"], json!([]));
    assert!(
        took >= Duration::from_millis(1000) && took < Duration::from_millis(2500),
        "{took:?}"
    );
    assert_eq!(
        looks() - before,
        2,
        "the read at the start, and the one at the expiry"
    );

    // The lane loses its counter: every second again.
    state.db.looked(false, false);
    let version = expired["version"].as_str().unwrap().to_owned();
    let before = looks();
    page(&app, "GET", &wait(&version, 2500), &alice, None).await;
    assert_eq!(looks() - before, 3, "a read each second");
}

/// `waiting_get` is the app's one poll, what waits for
/// the person in one read. Without `after` it answers at once; with the version it gave, it waits
/// for a change and answers the lists as soon as one comes, or the version alone (the lists null)
/// at the end of `wait_ms`. Each person reads their own.
#[tokio::test]
async fn a_person_waits_for_what_waits_in_one_read() {
    let dir = tempfile::tempdir().unwrap();
    let (state, [alice, bob]) = login(dir.path()).await;
    let app = crate::http::router(state.clone());
    let (_, me) = page(&app, "GET", "/api/v1/me", &alice, None).await;
    let alice_id = me["id"].as_str().unwrap().to_owned();
    let (status, first) = page(&app, "GET", "/api/v1/me/waiting", &alice, None).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let version = first["version"].as_str().unwrap().to_owned();
    // Each list's hash, and a dot before the runs' digests: none here.
    assert_eq!(version.len(), 25, "{first}");
    assert!(version.ends_with('.'), "{first}");
    assert_eq!(
        (&first["approvals"], &first["sessions"], &first["runs"]),
        (&json!([]), &json!([]), &json!([]))
    );
    // And the cursor of the older ended runs, none here.
    assert_eq!(first["ended_cursor"], json!(null));
    let keys: Vec<&String> = first.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "version",
            "approvals",
            "sessions",
            "runs",
            "ended_cursor",
            "run_ids"
        ]
    );
    // Every run, so no ids to put them in order by.
    assert_eq!(first["run_ids"], json!(null));

    // Nothing changes: the version alone, after the wait.
    let started = std::time::Instant::now();
    let (status, same) = page(
        &app,
        "GET",
        &format!("/api/v1/me/waiting?after={version}&wait_ms=600"),
        &alice,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{same}");
    assert!(started.elapsed() >= Duration::from_millis(600));
    assert_eq!(
        same,
        json!({"version": version, "approvals": null, "sessions": null, "runs": null,
               "ended_cursor": null, "run_ids": null})
    );

    // A confirmation held meanwhile ends the wait with the lists.
    let waiter = {
        let (app, alice, version) = (app.clone(), alice.clone(), version.clone());
        tokio::spawn(async move {
            let uri = format!("/api/v1/me/waiting?after={version}&wait_ms=20000");
            let started = std::time::Instant::now();
            let answer = page(&app, "GET", &uri, &alice, None).await;
            (answer, started.elapsed())
        })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    let agent = format!("ct-0123456789abcdef01234567/for:{alice_id}");
    let shell = held(&state, &alice_id, &agent, "uname -a", None);
    let ((status, changed), took) = waiter.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert!(took < Duration::from_secs(10), "{took:?}");
    assert_ne!(changed["version"], json!(version));
    assert_eq!(
        changed["approvals"],
        json!([crate::me_approvals_api::item(&shell, true)])
    );
    // Only the approvals changed: the page has the other lists.
    assert_eq!(
        (&changed["sessions"], &changed["runs"], &changed["run_ids"]),
        (&json!(null), &json!(null), &json!(null))
    );
    // A version that isn't the current one answers at once.
    let (_, again) = page(
        &app,
        "GET",
        &format!("/api/v1/me/waiting?after={version}&wait_ms=20000"),
        &alice,
        None,
    )
    .await;
    assert_eq!(again, changed);
    // Bob's is his own.
    let (_, his) = page(&app, "GET", "/api/v1/me/waiting", &bob, None).await;
    assert_eq!(his["approvals"], json!([]));

    for (query, name) in [
        ("wait_ms=25001", "wait_ms"),
        ("wait_ms=soon", "wait_ms"),
        ("after=", "after"),
        ("x=1", "x"),
    ] {
        let (status, body) = page(
            &app,
            "GET",
            &format!("/api/v1/me/waiting?{query}"),
            &alice,
            None,
        )
        .await;
        problem(
            status,
            &body,
            StatusCode::BAD_REQUEST,
            "invalid_request",
            &[name],
        );
    }
}

/// A person's poll that waits reads their own rows alone, at most once a
/// second while nothing of theirs changes, however many sessions are open on the server: with a
/// thousand of another person's agents' sessions open it reads what it read with none, and a
/// change of another's doesn't wake it. A change of theirs does, at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_s_poll_reads_their_own_rows_however_many_sessions_are_open() {
    let dir = tempfile::tempdir().unwrap();
    let (state, [alice, bob]) = login(dir.path()).await;
    let app = crate::http::router(state.clone());
    let id_of = |who: &String| {
        let (app, who) = (app.clone(), who.clone());
        async move {
            let (_, me) = page(&app, "GET", "/api/v1/me", &who, None).await;
            me["id"].as_str().unwrap().to_owned()
        }
    };
    let (alice_id, bob_id) = (id_of(&alice).await, id_of(&bob).await);
    // One session of her own, so that each look reads a row of hers.
    let (status, minted) = page(
        &app,
        "POST",
        "/api/v1/me/connector-tokens",
        &alice,
        Some(r#"{"name": "demo", "tools": ["shell_run"], "targets": ["dev-ssh"], "ttl_s": 3600}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{minted}");
    let (_, tokens) = page(&app, "GET", "/api/v1/me/connector-tokens", &alice, None).await;
    let ct = tokens["items"][0]["agent"].as_str().unwrap().to_owned();
    let (hers, _) = state.agents.insert_for_test(&ct, "dev-ssh");

    // A wait of 2.5 s with nothing of hers changing: how many looks, and the rows they read.
    const WAIT_MS: u64 = 2500;
    let wait = |also: Option<String>| {
        let (app, alice, state) = (app.clone(), alice.clone(), state.clone());
        let hers = hers.handle.clone();
        async move {
            let (status, first) = page(&app, "GET", "/api/v1/me/waiting", &alice, None).await;
            assert_eq!(status, StatusCode::OK, "{first}");
            let handles: Vec<&str> = first["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["handle"].as_str().unwrap())
                .collect();
            assert_eq!(handles, [hers.as_str()]);
            let version = first["version"].as_str().unwrap().to_owned();
            let before = state.changes.read();
            // Another person's changes meanwhile, many: none wakes her poll.
            let noise = also.map(|other| {
                let changes = state.changes.clone();
                tokio::spawn(async move {
                    loop {
                        changes.changed(&other);
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                })
            });
            let (status, same) = page(
                &app,
                "GET",
                &format!("/api/v1/me/waiting?after={version}&wait_ms={WAIT_MS}"),
                &alice,
                None,
            )
            .await;
            if let Some(noise) = noise {
                noise.abort();
            }
            assert_eq!(status, StatusCode::OK, "{same}");
            assert_eq!(same["sessions"], json!(null), "{same}");
            let after = state.changes.read();
            (after.0 - before.0, after.1 - before.1)
        }
    };
    let (looks, rows) = wait(None).await;
    // Once at its start, then once a second, and not at its end: 3 in 2.5 s.
    assert!((1..=3).contains(&looks), "{looks} looks");
    assert_eq!(rows, looks, "one row a look, her session's card");

    // A thousand sessions of bob's agent open on the server, in memory and in the store.
    let (status, minted) = page(
        &app,
        "POST",
        "/api/v1/me/connector-tokens",
        &bob,
        Some(r#"{"name": "many", "tools": ["shell_run"], "targets": ["dev-ssh"], "ttl_s": 3600}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{minted}");
    let (_, tokens) = page(&app, "GET", "/api/v1/me/connector-tokens", &bob, None).await;
    let agent = tokens["items"][0]["agent"].as_str().unwrap().to_owned();
    let theirs: Vec<_> = (0..1000)
        .map(|_| state.agents.insert_for_test(&agent, "dev-ssh").0)
        .collect();
    let (_, his) = page(
        &app,
        "GET",
        "/api/v1/me/agent-sessions?limit=200",
        &bob,
        None,
    )
    .await;
    assert_eq!(his["items"].as_array().unwrap().len(), 200, "{his}");
    let cards = state
        .db
        .run({
            let bob_id = bob_id.clone();
            move |s| Ok(s.agent_cards(&bob_id)?.len())
        })
        .await
        .unwrap();
    assert_eq!(cards, 1000);
    let (many_looks, many_rows) = wait(Some(bob_id.clone())).await;
    assert!((1..=3).contains(&many_looks), "{many_looks} looks");
    assert_eq!(
        many_rows, many_looks,
        "her rows alone, whatever the sessions"
    );
    drop(theirs);

    // A change of hers ends the wait, not its next look. The store's commits are seen as they
    // land from here on, and none is said to land (`Db::looked`): the wait's next look is ten
    // seconds after its first, later than its own end, so an answer with her approval is one
    // her change woke, however slow the computer.
    state.db.looked(true, false);
    let (_, first) = page(&app, "GET", "/api/v1/me/waiting", &alice, None).await;
    let version = first["version"].as_str().unwrap().to_owned();
    let (looks, _) = state.changes.read();
    let waiter = {
        let (app, alice) = (app.clone(), alice.clone());
        tokio::spawn(async move {
            let uri = format!("/api/v1/me/waiting?after={version}&wait_ms=9000");
            page(&app, "GET", &uri, &alice, None).await
        })
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while state.changes.read().0 == looks {
        assert!(
            std::time::Instant::now() < deadline,
            "the wait never looked"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    held(&state, &alice_id, &ct, "uname -a", None);
    let (status, changed) = waiter.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(
        changed["approvals"].as_array().map(Vec::len),
        Some(1),
        "not woken by her change: {changed}"
    );
    assert_eq!(
        state.changes.read().0 - looks,
        2,
        "the wait's first look, and the one her change woke"
    );
}

/// An agent session's card in the store, what another node's Inbox lists of
/// it, is written at its open and again as its lease changes (a request for a person here), the
/// same as its own node's list has it; and each write wakes its person's poll, no one else's. A
/// change its person makes is there when it is answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_session_s_card_in_the_store_follows_its_lease() {
    let dir = tempfile::tempdir().unwrap();
    let (state, [alice, bob]) = login(dir.path()).await;
    let app = crate::http::router(state.clone());
    let (_, me) = page(&app, "GET", "/api/v1/me", &alice, None).await;
    let alice_id = me["id"].as_str().unwrap().to_owned();
    let (_, me) = page(&app, "GET", "/api/v1/me", &bob, None).await;
    let bob_id = me["id"].as_str().unwrap().to_owned();
    let (status, minted) = page(
        &app,
        "POST",
        "/api/v1/me/connector-tokens",
        &alice,
        Some(r#"{"name": "demo", "tools": ["shell_run"], "targets": ["dev-ssh"], "ttl_s": 3600}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{minted}");
    let (_, tokens) = page(&app, "GET", "/api/v1/me/connector-tokens", &alice, None).await;
    let ct = tokens["items"][0]["agent"].as_str().unwrap().to_owned();
    let stored = || {
        let (state, alice_id) = (state.clone(), alice_id.clone());
        async move {
            let cards = state
                .db
                .run(move |s| s.agent_cards(&alice_id))
                .await
                .unwrap();
            cards
                .iter()
                .map(|c| serde_json::from_str::<Value>(&c.card).unwrap())
                .collect::<Vec<_>>()
        }
    };

    let mut hers = state.changes.follow(&alice_id);
    let his = state.changes.follow(&bob_id);
    let (agent, _) = state.agents.insert_for_test(&ct, "dev-ssh");
    assert!(hers.has_changed().unwrap(), "the open wakes her poll");
    hers.borrow_and_update();
    let card = stored().await;
    assert_eq!(card, [crate::agents_api::card(&agent)]);
    assert_eq!(card[0]["lease"]["state"], "agent", "{card:?}");

    // A request for a person pauses it: its node writes the card again, then wakes her.
    agent
        .lease
        .request(
            &ct,
            salsa_proto::control::RequestKind::Login,
            "sign in",
            600_000,
        )
        .await
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !hers.has_changed().unwrap() {
        assert!(
            std::time::Instant::now() < deadline,
            "the request never woke her poll"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let card = stored().await;
    assert_eq!(card, [crate::agents_api::card(&agent)]);
    assert_eq!(card[0]["lease"]["state"], "paused", "{card:?}");
    assert_eq!(card[0]["request"]["state"], "pending", "{card:?}");
    assert!(!his.has_changed().unwrap(), "her session's change woke bob");

    // Her own pause and hand back: once one is answered, the store has it, since her page reads
    // the list next, through any node.
    let lease = format!("/api/v1/me/agent-sessions/{}/lease", agent.handle);
    for op in ["hand_back", "pause"].repeat(10) {
        let body = json!({ "op": op }).to_string();
        let (status, changed) = page(&app, "POST", &lease, &alice, Some(&body)).await;
        assert_eq!(status, StatusCode::OK, "{changed}");
        assert_eq!(stored().await[0]["lease"], changed["lease"], "{op}");
    }
}

/// `agent_session_list` lists the sessions the person's own agents
/// have open, newest first, a page at a time, as the old page's list has them; another's agents'
/// sessions are never theirs.
#[tokio::test]
async fn a_person_lists_their_own_agents_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let (state, [alice, bob]) = login(dir.path()).await;
    let app = crate::http::router(state.clone());
    let (status, minted) = page(
        &app,
        "POST",
        "/api/v1/me/connector-tokens",
        &alice,
        Some(r#"{"name": "demo", "tools": ["shell_run"], "targets": ["dev-ssh"], "ttl_s": 3600}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{minted}");
    let (_, agents) = page(&app, "GET", "/api/v1/me/connector-tokens", &alice, None).await;
    let ct = agents["items"][0]["agent"].as_str().unwrap().to_owned();
    let (desk, _) = state.agents.insert_desk(&ct, "", "desk", false);
    let (shell, _) = state.agents.insert_fake(&ct, "", "dev-ssh");
    let (_other, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    let handles = |body: &Value| -> Vec<String> {
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["handle"].as_str().unwrap().to_owned())
            .collect()
    };
    let (status, body) = page(&app, "GET", "/api/v1/me/agent-sessions", &alice, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut both = handles(&body);
    both.sort();
    let mut want = vec![desk.handle.clone(), shell.handle.clone()];
    want.sort();
    assert_eq!(both, want);
    let item = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["handle"] == json!(desk.handle))
        .unwrap();
    assert_eq!(
        (
            &item["agent"],
            &item["agent_name"],
            &item["target"],
            &item["watch"],
            &item["lease"]["state"]
        ),
        (
            &json!(ct),
            &json!("demo"),
            &json!("desk"),
            &json!(desk.handle),
            &json!("agent")
        )
    );
    let keys: Vec<&String> = item.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "handle",
            "agent",
            "agent_name",
            "target",
            "kind",
            "created",
            "lease",
            "watch",
            "jobs",
            "request",
            "suspended",
            "suspended_reason"
        ]
    );
    // A page at a time.
    let (_, first) = page(
        &app,
        "GET",
        "/api/v1/me/agent-sessions?limit=1",
        &alice,
        None,
    )
    .await;
    let next = first["next_cursor"].as_str().unwrap();
    let (_, second) = page(
        &app,
        "GET",
        &format!("/api/v1/me/agent-sessions?limit=1&cursor={next}"),
        &alice,
        None,
    )
    .await;
    let mut paged = [handles(&first), handles(&second)].concat();
    paged.sort();
    assert_eq!(paged, want);
    assert_eq!(second["next_cursor"], Value::Null);
    // Bob's agents have none open.
    let (status, body) = page(&app, "GET", "/api/v1/me/agent-sessions", &bob, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"items": [], "next_cursor": null}));
    let (status, body) = page(
        &app,
        "GET",
        "/api/v1/me/agent-sessions?bogus=1",
        &alice,
        None,
    )
    .await;
    problem(
        status,
        &body,
        StatusCode::BAD_REQUEST,
        "invalid_request",
        &["bogus"],
    );
}

/// A tty job whose shell ended (`FromAdapter::JobEnded`)
/// is no longer offered: the sessions' list leaves it out, its watch id launches as one that
/// doesn't exist, and its open watch session ends as a terminal whose shell exited, so no tab of
/// it says the agent's next request needs the person or takes a take-over. The job still running
/// is offered as before.
#[tokio::test]
async fn a_tty_job_whose_shell_ended_is_no_longer_offered() {
    let dir = tempfile::tempdir().unwrap();
    let (state, [alice, _bob]) = login(dir.path()).await;
    let app = crate::http::router(state.clone());
    let (status, minted) = page(
        &app,
        "POST",
        "/api/v1/me/connector-tokens",
        &alice,
        Some(r#"{"name": "demo", "tools": ["shell_run", "wait_event"], "targets": ["dev-ssh"], "ttl_s": 3600}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{minted}");
    let (_, agents) = page(&app, "GET", "/api/v1/me/connector-tokens", &alice, None).await;
    let ct = agents["items"][0]["agent"].as_str().unwrap().to_owned();
    let (ssh, _) = state.agents.insert_fake(&ct, "", "dev-ssh");
    let size = salsa_ipc::TtySize {
        cols: 100,
        rows: 30,
    };
    let (gone, live) = ("j-00000000000000000000000a", "j-00000000000000000000000b");
    ssh.note_tty_job(gone, "exec sh -l", size);
    ssh.note_tty_job(live, "exec sh -l", size);
    // A watch session of the job that ends, open: a hub whose commands the test reads.
    let mut cmds = crate::hub::Hub::register_detached(&state.sessions, "s-watch", "u-x");
    let hub = crate::hub::lookup(&state.sessions, "s-watch").unwrap();
    *ssh.watch_slot(gone).lock().await = Some(hub);

    let listed = |body: &Value| -> Vec<String> {
        body["items"][0]["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|j| j["job"].as_str().unwrap().to_owned())
            .collect()
    };
    let (_, body) = page(&app, "GET", SESSIONS, &alice, None).await;
    assert_eq!(listed(&body), [live, gone]);

    ssh.job_ended(gone);
    // An end of a job that is no tty job of the session changes nothing.
    ssh.job_ended("j-00000000000000000000000c");
    let cmd = tokio::time::timeout(std::time::Duration::from_secs(5), cmds.recv())
        .await
        .expect("the watch session hears the job's end")
        .unwrap();
    assert!(
        matches!(
            cmd,
            crate::hub::Cmd::End(salsa_proto::control::CloseReason::Exit)
        ),
        "{cmd:?}"
    );
    let (_, body) = page(&app, "GET", SESSIONS, &alice, None).await;
    assert_eq!(listed(&body), [live]);
    assert_eq!(
        body["items"][0]["jobs"][0]["watch"],
        format!("{}/{live}", ssh.handle)
    );
    for (job, want) in [(gone, StatusCode::NOT_FOUND), (live, StatusCode::OK)] {
        let body = json!({"join": format!("{}/{job}", ssh.handle)}).to_string();
        let (status, answer) = page(&app, "POST", "/api/v1/launches", &alice, Some(&body)).await;
        assert_eq!(status, want, "{job}: {answer}");
    }
}

/// Watching in depth: a take-over whose holder sends nothing for `--lease-idle` goes back to the
/// agent with the op `timed_out`, its actor the holder's person, a request it took `done`; the
/// holder's input puts it off; a hand-back first, or the session's end, leaves nothing to time out.
#[tokio::test(start_paused = true)]
async fn a_take_over_times_out_after_its_holder_s_inactivity() {
    use LeaseState::{Agent, Paused, Person};
    let dir = tempfile::tempdir().unwrap();
    let config = crate::EdgeConfig {
        web_root: Some(dir.path().to_path_buf()),
        state_dir: dir.path().join("state"),
        targets: crate::config::Config {
            targets: vec![target("dev-ssh")],
            ..crate::config::Config::default()
        },
        dev: true,
        lease_idle: Duration::from_secs(10),
        ..crate::EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = crate::test_state(config, supervisor).await;
    let (agent, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    let lease = &agent.lease;
    watcher(lease, &["v1"], None);

    // Taken over; the holder's input at 6 s puts the timeout off until 16 s.
    let v = lease.take_over("u-alice", "v1").await.unwrap();
    assert_eq!(at(&v), (Person, 1, Some("v1")));
    tokio::time::sleep(Duration::from_secs(6)).await;
    lease.touch();
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(at(&lease.view()), (Person, 1, Some("v1")));
    tokio::time::sleep(Duration::from_secs(5)).await;
    until("the lease went back to the agent", || {
        lease.view().epoch == 2
    })
    .await;
    assert_eq!(at(&lease.view()), (Agent, 2, None));
    assert!(lease.agents());

    // A request the person took is done when it times out.
    let asked = lease
        .request(
            "dev",
            salsa_proto::control::RequestKind::Login,
            "sign in",
            600_000,
        )
        .await
        .unwrap();
    assert_eq!(at(&asked.view), (Paused, 3, None));
    lease.take_over("u-alice", "v1").await.unwrap();
    assert_eq!(lease.open_request().unwrap().state, RequestState::Taken);
    tokio::time::sleep(Duration::from_secs(11)).await;
    until("the request's take-over timed out", || {
        lease.view().epoch == 5
    })
    .await;
    assert_eq!(at(&lease.view()), (Agent, 5, None));
    assert_eq!(lease.newest_request().unwrap().state, RequestState::Done);

    // Handed back first: nothing times out after.
    lease.take_over("u-alice", "v1").await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        at(&lease.op(Op::HandBack, "u-alice").await),
        (Agent, 7, None)
    );
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(at(&lease.view()), (Agent, 7, None));

    // Nor on a session that ended.
    lease.take_over("u-alice", "v1").await.unwrap();
    lease.session_ended();
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(at(&lease.view()), (Person, 8, Some("v1")));

    let got: Vec<(String, Value)> = entries(&state, "session.lease")
        .await
        .into_iter()
        .map(|(actor, _, detail)| (actor, detail["op"].clone()))
        .collect();
    let want: Vec<(String, Value)> = [
        ("u-alice", "take_over"),
        ("u-alice", "timed_out"),
        ("dev", "request"),
        ("u-alice", "take_over"),
        ("u-alice", "timed_out"),
        ("u-alice", "take_over"),
        ("u-alice", "hand_back"),
        ("u-alice", "take_over"),
    ]
    .iter()
    .map(|(a, op)| ((*a).to_owned(), json!(op)))
    .collect();
    assert_eq!(got, want);
}

/// Watching in depth: an admin watches and leases any agent's session, another person's agent's
/// and a service principal's, and a tty job of one on a target the admin may not use; the live
/// list names what a launch joins to watch each. Someone who isn't an admin still has none.
#[tokio::test]
async fn an_admin_watches_and_leases_any_agent_s_session() {
    let dir = tempfile::tempdir().unwrap();
    let (state, [alice, bob]) = login(dir.path()).await;
    let app = crate::http::router(state.clone());
    // Alice is an admin; bob's connector token is his agent.
    state
        .db
        .run(|s| {
            s.grant("alice@example.test", "admin", salsa_control::store::now())?;
            let locked = target_input("locked", &["nobody"])
                .check()
                .map_err(|e| anyhow::anyhow!(e))?;
            s.add_target(&locked, false, 1)?;
            Ok(())
        })
        .await
        .unwrap();
    let (status, minted) = page(
        &app,
        "POST",
        "/api/v1/me/connector-tokens",
        &bob,
        Some(r#"{"name": "bobs", "tools": ["shell_run"], "targets": ["dev-ssh"], "ttl_s": 3600}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{minted}");
    let (_, agents) = page(&app, "GET", "/api/v1/me/connector-tokens", &bob, None).await;
    let ct = agents["items"][0]["agent"].as_str().unwrap().to_owned();
    let (desk, _) = state.agents.insert_desk(&ct, "", "desk", false);
    let (ssh, _) = state.agents.insert_fake(&ct, "", "locked");
    let size = salsa_ipc::TtySize { cols: 80, rows: 24 };
    ssh.note_tty_job("j-000000000000000000000001", "bash -i", size);
    ssh.note_tty_job("j-000000000000000000000002", "bash -i", size);
    let (bare, _) = state.agents.insert_fake(&ct, "", "dev-ssh");
    let (service, _) = state
        .agents
        .insert_desk("sp-000000000000000000000000", "", "desk", false);
    let uri = |h: &str| format!("/api/v1/me/agent-sessions/{h}/lease");

    // Alice's (an admin's) lease of bob's agent's session and a service principal's.
    for agent in [&desk, &service] {
        let (status, body) = page(
            &app,
            "POST",
            &uri(&agent.handle),
            &alice,
            Some(r#"{"op": "pause"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["lease"], json!({"state": "paused", "epoch": 1}));
    }
    let lease = entries(&state, "session.lease").await;
    assert_eq!(lease.len(), 2, "{lease:?}");
    let alice_id = &lease[0].0;
    assert!(alice_id.starts_with("u-"), "{lease:?}");
    // Bob, who isn't an admin, may lease none of the service principal's.
    let (status, body) = page(
        &app,
        "POST",
        &uri(&service.handle),
        &bob,
        Some(r#"{"op": "hand_back"}"#),
    )
    .await;
    problem(status, &body, StatusCode::NOT_FOUND, "not_found", &[]);
    assert_eq!(service.lease.view().state, LeaseState::Paused);

    // What she watches: the desktops by their handles, a tty job on a target she may not use.
    // Bob watches his own agent's desktop, and neither of the others.
    let alice_p = Principal::User(alice_id.clone());
    let bob_id = state
        .db
        .run(|s| s.users_with_email("bob@example.test"))
        .await
        .unwrap()
        .remove(0);
    let bob_p = Principal::User(bob_id);
    let job = format!("{}/j-000000000000000000000002", ssh.handle);
    for (id, desktop, bobs) in [
        (&desk.handle, true, true),
        (&service.handle, true, false),
        (&job, false, false),
    ] {
        match crate::watch::find(&state, &alice_p, id).await {
            Some(crate::watch::Watch::Desktop(_)) if desktop => {}
            Some(crate::watch::Watch::Job(_, j, t)) if !desktop => {
                assert_eq!(
                    (j.job.as_str(), t.name.as_str()),
                    ("j-000000000000000000000002", "locked")
                );
            }
            _ => panic!("alice can't watch {id}"),
        }
        assert_eq!(
            crate::watch::find(&state, &bob_p, id).await.is_some(),
            bobs,
            "bob and {id}"
        );
    }

    // The live list: each agent session's watch.
    let (status, list) = page(&app, "GET", "/api/v1/live-sessions", &alice, None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let watch_of = |handle: &str| {
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["handle"] == handle)
            .map(|i| i["watch"].clone())
    };
    assert_eq!(watch_of(&desk.handle), Some(json!(desk.handle)));
    assert_eq!(watch_of(&ssh.handle), Some(json!(job)));
    assert_eq!(watch_of(&bare.handle), Some(Value::Null));
}

/// Edge-restart survival: a lease change is kept for the next edge before it is answered or the
/// watchers hear of it, so that a take-over its holder was told of goes on after a kill -9 of the
/// edge that comes right after (the flake of
/// `a_tty_job_s_watcher_resumes_its_watch_across_kill_9_of_the_edge`, which resumed as a viewer).
/// The session's task is played: the change waits for its answer to `Keep`.
#[tokio::test]
async fn a_lease_change_is_kept_before_anyone_hears_of_it() {
    use LeaseState::{Agent, Person};
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, mut task) = state.agents.insert_test_agent_with(
        "dev",
        "",
        "dev-ssh",
        crate::random_id::<12>("sh-"),
        None,
        None,
    );
    agent.keeps_for_test();
    let heard = watcher(&agent.lease, &["v1"], None);
    let lease = agent.lease.clone();
    let taking = tokio::spawn(async move { lease.take_over("dev", "v1").await });
    let asked = tokio::time::timeout(Duration::from_secs(5), task.recv())
        .await
        .expect("the take-over asks the session to keep it");
    let Some(crate::agent::Cmd::Keep { reply }) = asked else {
        panic!("the session was asked for something other than a keep");
    };
    // Not kept yet: no one has heard of it.
    assert!(!taking.is_finished(), "answered before it was kept");
    assert_eq!(heard.load(Ordering::SeqCst), 0, "a watcher heard of it");
    assert_eq!(at(&agent.lease.view()), (Agent, 0, None));
    reply.send(()).unwrap();
    let view = taking.await.unwrap().unwrap();
    assert_eq!(at(&view), (Person, 1, Some("v1")));
    until("the watchers heard of it", || {
        heard.load(Ordering::SeqCst) == 1
    })
    .await;
}

/// Edge-restart survival: what a session's record keeps of its lease is taken on as it was by
/// the edge that adopts it. A take-over goes on for its holder, and the steps carry its epoch;
/// what is withheld from the agent and the request the person took are still there. A holder
/// whose slot isn't attached after the grace releases it (paused), one whose is keeps it; and a
/// pending request whose time ran out while no edge ran expires at once.
#[tokio::test]
async fn a_kept_lease_is_taken_on_as_it_was_and_its_holder_has_the_grace() {
    use LeaseState::{Agent, Paused, Person};
    const GRACE: Duration = Duration::from_millis(300);
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    watcher(&agent.lease, &["v1"], Some("j-1"));
    let login = salsa_proto::control::RequestKind::Login;
    agent
        .lease
        .request("dev", login, "sign in", 600_000)
        .await
        .unwrap();
    let v = agent.lease.take_over("u-alice", "v1").await.unwrap();
    assert_eq!(at(&v), (Person, 2, Some("v1")));
    // The job's output from the take-over on is withheld from the agent.
    let withheld = agent.lease.withheld("j-1").await.unwrap();
    assert!(matches!(withheld[..], [(_, u64::MAX)]), "{withheld:?}");
    let kept: Kept =
        serde_json::from_value(serde_json::to_value(agent.lease.kept()).unwrap()).unwrap();
    assert_eq!(kept, agent.lease.kept());

    // Taken on by a session whose holder's page doesn't come back.
    let (gone, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    gone.lease.restore(kept.clone(), GRACE);
    assert_eq!(at(&gone.lease.view()), (Person, 2, Some("v1")));
    assert_eq!(gone.mcp.step(None), "2.0.0");
    assert!(
        gone.lease.admit(false).is_err(),
        "the agent acts while a person holds it"
    );
    assert_eq!(gone.lease.withheld("j-1").await.unwrap(), withheld);
    assert_eq!(
        gone.lease.open_request().unwrap().state,
        RequestState::Taken
    );
    until("the holder that didn't come back released it", || {
        gone.lease.view().epoch == 3
    })
    .await;
    assert_eq!(at(&gone.lease.view()), (Paused, 3, None));

    // And by one whose holder's page resumed its slot: it holds on.
    let (back, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    back.lease.restore(kept, GRACE);
    watcher(&back.lease, &["v1"], Some("j-1"));
    tokio::time::sleep(GRACE * 3).await;
    assert_eq!(at(&back.lease.view()), (Person, 2, Some("v1")));
    assert!(back.lease.holds("v1"));
    // Its hand-back ends the request, and the summary counts from the take-over.
    let v = back.lease.op(Op::HandBack, "u-alice").await;
    assert_eq!(at(&v), (Agent, 3, None));
    assert_eq!(
        back.lease.newest_request().unwrap().state,
        RequestState::Done
    );

    // A pending request kept past its expiry expires once taken on, and gives back the lease its
    // own request paused.
    let (asking, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    asking
        .lease
        .request("dev", login, "sign in", 600_000)
        .await
        .unwrap();
    let mut kept = asking.lease.kept();
    let request = kept.request.as_mut().unwrap();
    request.expires_at = Some(request.created - 1);
    let (late, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    late.lease.restore(kept, GRACE);
    until("the kept request expired", || late.lease.view().epoch == 2).await;
    assert_eq!(at(&late.lease.view()), (Agent, 2, None));
    assert_eq!(
        late.lease.newest_request().unwrap().state,
        RequestState::Expired
    );
}

/// What a tty job wrote while a person who took it over
/// for a login request held it is withheld from the reads of every session of the job's run, not
/// only the one they took over: another session's while they hold it and after they hand it back,
/// and a new session's after the server restarts on the same state. The store keeps the ranges
/// with the job's record.
#[tokio::test]
async fn what_a_person_typed_into_a_tty_job_stays_withheld_from_other_sessions_and_restarts() {
    use salsa_ipc::{JobRequest, JobView, WriteJob};
    const JOB: &str = "j-0123456789abcdef01234567";
    let read = || {
        JobRequest::Write(WriteJob {
            job: JOB.into(),
            chars: String::new(),
            eof: false,
            signal: None,
            offset: 0,
            yield_ms: 0,
            max_output_tokens: 100,
            view: JobView::Stream,
            withheld: Vec::new(),
        })
    };
    let dir = tempfile::tempdir().unwrap();
    {
        let state = dev_state(dir.path()).await;
        // The session that started the job, whose adapter's sizes are 100, 200…, and the job's
        // record, as its start made it.
        let (agent, _) = state.agents.insert_fake("dev", "r1", "dev-ssh");
        let owner = salsa_control::jobs::JobOwner {
            job: JOB.into(),
            target: "dev-ssh".into(),
            owner: "dev".into(),
            run: "r1".into(),
            created_at: salsa_control::store::now(),
        };
        state
            .db
            .run(move |s| s.record_job(&owner, &[]))
            .await
            .unwrap();
        watcher(&agent.lease, &["v1"], Some(JOB));
        let login = salsa_proto::control::RequestKind::Login;
        agent
            .lease
            .request("dev", login, "sign in", 600_000)
            .await
            .unwrap();
        agent.lease.take_over("u-alice", "v1").await.unwrap();

        // Another session of the run reads the job while the person holds it, and after.
        let (other, other_log) = state.agents.insert_fake("dev", "r1", "dev-ssh");
        let r = other.call(read()).await.unwrap();
        assert_eq!(r.withheld, [(100, u64::MAX)]);
        agent.lease.op(Op::HandBack, "u-alice").await;
        let r = other.call(read()).await.unwrap();
        assert_eq!(r.withheld, [(100, 200)]);
        assert_eq!(
            other_log.lock().unwrap().last().unwrap(),
            &format!("write {JOB} withheld [(100, 200)]")
        );
        assert_eq!(
            state.db.run(|s| s.job_withheld(JOB)).await.unwrap(),
            [(100, Some(200))]
        );
        state.shutdown.cancel();
    }

    // As `salsa serve` starts again on the same state: a new session of the run reads it.
    let state = dev_state(dir.path()).await;
    let (after, _) = state.agents.insert_fake("dev", "r1", "dev-ssh");
    assert!(after.lease.withheld("j-0").await.unwrap().is_empty());
    let r = after.call(read()).await.unwrap();
    assert_eq!(r.withheld, [(100, 200)]);
}
