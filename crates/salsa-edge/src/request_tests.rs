//! Requests for a person: `request_human` and the lease, the request's
//! states, its expiry, its checks, `wait_event`'s `request`, SESSION's and the audit. Sessions are
//! stand-ins; a watcher is a played hub that answers who watches ([`super::tests::watcher`]).

use salsa_proto::control::LeaseState;
use serde_json::{Value, json};

use super::tests::{at, call, dev_state, entries, line, ok, refused, watcher};
use super::*;

/// `request_human` on `h` with `kind` and `reason`, and `extra` arguments.
async fn ask(state: &crate::AppState, h: &str, kind: &str, reason: &str, extra: Value) -> Value {
    let mut args = json!({"handle": h, "kind": kind, "reason": reason});
    for (k, v) in extra.as_object().unwrap() {
        args[k] = v.clone();
    }
    call(state, "request_human", args).await
}

/// The time `s`, RFC 3339, as seconds.
fn secs(s: &Value) -> i64 {
    salsa_control::store::parse_rfc3339(s.as_str().unwrap()).unwrap()
}

#[tokio::test]
async fn request_human_pauses_the_session_and_answers_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, _) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();

    // While agent: a new request, pending, and the request op pauses the lease.
    let before = salsa_control::store::now();
    let result = ask(&state, &h, "login", "<b>Sign in</b> to the bank", json!({})).await;
    let sc = ok(&result).clone();
    let keys: Vec<&String> = sc.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["handle", "request", "created", "lease", "run_id", "step"]
    );
    let request = &sc["request"];
    let keys: Vec<&String> = request.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["id", "kind", "reason", "state", "created", "expires_at"]
    );
    let id = request["id"].as_str().unwrap();
    assert!(salsa_control::is_id(id, "hr-"), "{id}");
    assert_eq!(
        (&request["kind"], &request["reason"], &request["state"]),
        (
            &json!("login"),
            &json!("<b>Sign in</b> to the bank"),
            &json!("pending")
        )
    );
    let created = secs(&request["created"]);
    assert!((before..=before + 2).contains(&created));
    assert_eq!(
        secs(&request["expires_at"]),
        created + 600,
        "600,000 ms by default"
    );
    assert_eq!(sc["created"], true);
    assert_eq!(sc["lease"], json!({"state": "paused", "epoch": 1}));
    assert_eq!(sc["run_id"], Value::Null);
    assert_eq!(sc["step"], "1.0.0", "the session's epoch");
    assert_eq!(
        line(&result),
        format!(
            "request={id} kind=login state=pending created=true lease=paused epoch=1 step=1.0.0"
        )
    );
    assert_eq!(at(&agent.lease.view()), (LeaseState::Paused, 1, None));
    let ops: Vec<Value> = entries(&state, "session.lease")
        .await
        .into_iter()
        .map(|(actor, _, d)| json!([actor, d["op"], d["state"], d["epoch"]]))
        .collect();
    assert_eq!(ops, [json!(["dev", "request", "paused", 1])]);
    // The agent's acting calls are paused; its observations aren't.
    let result = call(
        &state,
        "act",
        json!({"handle": h, "actions": [{"type": "click", "x": 1, "y": 1}]}),
    )
    .await;
    // The refusal names the request, not a person: no one paused the session, and the request's
    // expiry returns it too.
    assert_eq!(
        refused(&result, "paused")["message"],
        format!(
            "session {h} is paused for your request for a person ({id}): call wait_event with only the handle to wait until they hand it back or the request expires"
        )
    );
    ok(&call(&state, "observe", json!({"handle": h})).await);

    // While paused by a person: a new request changes no lease.
    let (ssh, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    ssh.lease.op(Op::Pause, "dev").await;
    let result = ask(
        &state,
        &ssh.handle,
        "other",
        "Look at this",
        json!({"timeout_ms": 10_000}),
    )
    .await;
    let sc = ok(&result);
    assert_eq!(sc["created"], true);
    assert_eq!(sc["lease"], json!({"state": "paused", "epoch": 1}));
    assert_eq!(
        secs(&sc["request"]["expires_at"]),
        secs(&sc["request"]["created"]) + 10
    );
    assert_eq!(at(&ssh.lease.view()), (LeaseState::Paused, 1, None));
    assert_eq!(
        entries(&state, "session.lease").await.len(),
        2,
        "no request op"
    );
    // That pause is the person's, and its refusal says so: only their hand-back ends it.
    let result = call(
        &state,
        "shell_run",
        json!({"handle": ssh.handle, "cmd": "true"}),
    )
    .await;
    assert_eq!(
        refused(&result, "paused")["message"],
        format!(
            "a person has paused session {}: call wait_event with only the handle to wait until they hand it back",
            ssh.handle
        )
    );
}

#[tokio::test]
async fn request_human_answers_an_open_request_again() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    let h = agent.handle.clone();
    let first = ok(&ask(&state, &h, "login", "Sign in", json!({})).await).clone();
    let again = ask(&state, &h, "captcha", "x", json!({"timeout_ms": 20_000})).await;
    let sc = ok(&again);
    assert_eq!(sc["created"], false);
    assert_eq!(
        sc["request"], first["request"],
        "the same id, kind and first reason"
    );
    assert_eq!(sc["lease"], json!({"state": "paused", "epoch": 1}));
    assert!(line(&again).contains("created=false"));
    assert_eq!(entries(&state, "session.human_request").await.len(), 1);
    assert_eq!(entries(&state, "session.lease").await.len(), 1);
}

#[tokio::test]
async fn a_request_is_taken_done_or_declined_by_the_person() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    let lease = &agent.lease;
    watcher(lease, &["v1"], None);
    let h = agent.handle.clone();
    let state_of = || lease.newest_request().map(|r| r.state.as_str());

    // pending + take_over: taken, and it stops expiring; taken + hand_back: done.
    ask(&state, &h, "2fa", "Enter the code", json!({})).await;
    lease.take_over("u-person", "v1").await.unwrap();
    assert_eq!(state_of(), Some("taken"));
    assert_eq!(
        lease.open_request().unwrap().json()["expires_at"],
        Value::Null
    );
    // A pause and a release change no request.
    lease.op(Op::Pause, "u-person").await;
    assert_eq!(state_of(), Some("taken"));
    lease.op(Op::HandBack, "u-person").await;
    assert_eq!(state_of(), Some("done"));
    let (_, summary) = lease.wait_returned(tokio::time::Instant::now()).await;
    let summary = summary.unwrap();
    assert_eq!(
        (&summary["by"], &summary["took_control"]),
        (&json!("u-person"), &json!(true)),
        "by: the first person after the request"
    );

    // pending + hand_back: declined.
    ask(&state, &h, "captcha", "Solve it", json!({})).await;
    lease.op(Op::HandBack, "u-other").await;
    assert_eq!(state_of(), Some("declined"));
    let (_, summary) = lease.wait_returned(tokio::time::Instant::now()).await;
    let summary = summary.unwrap();
    assert_eq!(
        (&summary["by"], &summary["took_control"]),
        (&json!("u-other"), &json!(false))
    );
    assert!(lease.open_request().is_none());

    // The session ends: an open request is closed.
    ask(&state, &h, "approval", "Approve it", json!({})).await;
    lease.session_ended();
    assert_eq!(state_of(), Some("closed"));
    assert!(lease.view().asked.is_none());
}

#[tokio::test]
async fn a_request_expires_and_returns_the_lease_it_paused() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    let lease = &agent.lease;
    watcher(lease, &["v1"], None);
    let h = agent.handle.clone();
    let id = |r: &Value| {
        r["structuredContent"]["request"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };

    // Its own pause, no op since: the expired op gives the lease back, by the agent; by=null.
    let r = ask(
        &state,
        &h,
        "login",
        "Sign in",
        json!({"timeout_ms": 10_000}),
    )
    .await;
    lease.expire(&id(&r)).await;
    assert_eq!(lease.newest_request().unwrap().state, RequestState::Expired);
    assert_eq!(at(&lease.view()), (LeaseState::Agent, 2, None));
    let (_, summary) = lease.wait_returned(tokio::time::Instant::now()).await;
    let summary = summary.unwrap();
    assert_eq!(
        (&summary["by"], &summary["took_control"]),
        (&Value::Null, &json!(false))
    );
    let ops: Vec<Value> = entries(&state, "session.lease")
        .await
        .into_iter()
        .map(|(actor, _, d)| json!([actor, d["op"], d["state"], d["epoch"]]))
        .collect();
    assert_eq!(
        ops,
        [
            json!(["dev", "request", "paused", 1]),
            json!(["dev", "expired", "agent", 2])
        ]
    );

    // A person paused it (here: a pause by a person before the request): the lease is left.
    lease.op(Op::Pause, "u-person").await;
    let r = ask(
        &state,
        &h,
        "login",
        "Sign in",
        json!({"timeout_ms": 10_000}),
    )
    .await;
    lease.expire(&id(&r)).await;
    assert_eq!(lease.newest_request().unwrap().state, RequestState::Expired);
    assert_eq!(at(&lease.view()), (LeaseState::Paused, 3, None));
    lease.op(Op::HandBack, "u-person").await;

    // An op since the request's own pause (a person's take-over and release): the lease is left.
    let r = ask(
        &state,
        &h,
        "login",
        "Sign in",
        json!({"timeout_ms": 10_000}),
    )
    .await;
    lease.take_over("u-person", "v1").await.unwrap();
    // A taken request never expires.
    lease.expire(&id(&r)).await;
    assert_eq!(lease.newest_request().unwrap().state, RequestState::Taken);
    lease.released("v1").await;
    assert_eq!(at(&lease.view()).0, LeaseState::Paused);
    lease.expire(&id(&r)).await;
    assert_eq!(lease.newest_request().unwrap().state, RequestState::Taken);
    assert_eq!(at(&lease.view()).0, LeaseState::Paused);
    lease.op(Op::HandBack, "u-person").await;
    assert_eq!(lease.newest_request().unwrap().state, RequestState::Done);

    // The timer: a request of 10 s expires by itself (the expiry above is the timer's work).
    let r = ask(&state, &h, "other", "Wait", json!({"timeout_ms": 10_000})).await;
    let rid = id(&r);
    let start = std::time::Instant::now();
    while lease
        .newest_request()
        .is_some_and(|q| q.id == rid && q.state == RequestState::Pending)
    {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(15),
            "never expired"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(start.elapsed() >= std::time::Duration::from_secs(9));
    assert_eq!(lease.newest_request().unwrap().state, RequestState::Expired);
    super::tests::until("the lease back", || lease.agents()).await;
}

#[tokio::test]
async fn request_human_validates_kind_reason_and_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    let h = agent.handle.clone();
    let reason_rule = "reason must be 1 to 500 bytes of text, without control characters";
    for (args, message) in [
        (
            json!({"kind": "sms", "reason": "x"}),
            "kind is \"sms\"; it must be captcha, 2fa, login, approval or other",
        ),
        (json!({"reason": "x"}), "kind is required"),
        (json!({"kind": "login"}), "reason is required"),
        (json!({"kind": "login", "reason": ""}), reason_rule),
        (
            json!({"kind": "login", "reason": "a".repeat(501)}),
            reason_rule,
        ),
        (json!({"kind": "login", "reason": "a\nb"}), reason_rule),
        (json!({"kind": "login", "reason": "tab\there"}), reason_rule),
        (json!({"kind": "login", "reason": "nul\u{0}"}), reason_rule),
        (json!({"kind": "login", "reason": "c1\u{85}"}), reason_rule),
        (
            json!({"kind": "login", "reason": 5}),
            "reason must be a string",
        ),
        (
            json!({"kind": "login", "reason": "x", "timeout_ms": 9_999}),
            "timeout_ms is 9999; it must be an integer from 10000 to 3600000",
        ),
        (
            json!({"kind": "login", "reason": "x", "timeout_ms": 3_600_001}),
            "timeout_ms is 3600001; it must be an integer from 10000 to 3600000",
        ),
        (
            json!({"kind": "login", "reason": "x", "timeout_ms": "60000"}),
            "timeout_ms is \"60000\"; it must be an integer from 10000 to 3600000",
        ),
        (
            json!({"kind": "login", "reason": "x", "extra": 1}),
            "request_human has no argument \"extra\"",
        ),
    ] {
        let mut args = args.clone();
        args["handle"] = json!(h);
        let result = call(&state, "request_human", args.clone()).await;
        let sc = refused(&result, "invalid_request");
        assert_eq!(sc["message"], message, "{args}");
    }
    // The bounds themselves pass: 500 bytes (multi-byte too), and 10,000 and 3,600,000 ms.
    let r = call(
        &state,
        "request_human",
        json!({"handle": h, "kind": "2fa", "reason": "é".repeat(250), "timeout_ms": 3_600_000}),
    )
    .await;
    ok(&r);
    assert!(agent.lease.open_request().is_some());
    assert!(entries(&state, "session.human_request").await.len() == 1);
}

#[tokio::test]
async fn request_human_while_a_person_holds_the_lease_is_control_revoked() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    watcher(&agent.lease, &["v1"], None);
    agent.lease.take_over("u-person", "v1").await.unwrap();
    let result = ask(&state, &agent.handle, "login", "Sign in", json!({})).await;
    refused(&result, "control_revoked");
    // Nothing remembered, nothing audited.
    assert!(agent.lease.newest_request().is_none());
    assert!(entries(&state, "session.human_request").await.is_empty());
    assert_eq!(
        entries(&state, "session.lease").await.len(),
        1,
        "the take-over only"
    );
    // The rule is the lease's own, read in its ops' turn, so no take-over comes between a
    // check and the request: a pending request under `person` can't be made.
    let own = agent
        .lease
        .request("dev", RequestKind::Login, "Sign in", 600_000)
        .await;
    assert_eq!(
        own.err().map(|e| e.code),
        Some(crate::api::Code::ControlRevoked)
    );
    assert!(agent.lease.newest_request().is_none());
    // Another run's session is session_expired, before the lease.
    let result = ask(
        &state,
        &agent.handle,
        "login",
        "Sign in",
        json!({"run_id": "other/lane"}),
    )
    .await;
    refused(&result, "session_expired");
}

#[tokio::test]
async fn wait_event_reports_the_newest_request() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    let lease = &agent.lease;
    watcher(lease, &["v1"], None);
    let h = agent.handle.clone();
    let wait = || {
        let (state, h) = (state.clone(), h.clone());
        async move { call(&state, "wait_event", json!({"handle": h, "timeout_ms": 0})).await }
    };
    // None yet: null.
    let r = wait().await;
    assert_eq!(ok(&r)["request"], Value::Null);
    let before_line = line(&r);
    assert!(
        before_line.starts_with("event=lease_returned lease=agent"),
        "{before_line}"
    );
    // Pending, then taken (the lease isn't the agent's: event=timeout), then done.
    let asked = ask(&state, &h, "login", "Sign in", json!({})).await;
    let id = ok(&asked)["request"]["id"].clone();
    let r = wait().await;
    assert_eq!(ok(&r)["event"], "timeout");
    assert_eq!(
        ok(&r)["request"],
        json!({"id": id, "kind": "login", "state": "pending"})
    );
    lease.take_over("u-person", "v1").await.unwrap();
    assert_eq!(ok(&wait().await)["request"]["state"], "taken");
    lease.op(Op::HandBack, "u-person").await;
    let r = wait().await;
    assert_eq!(
        ok(&r)["request"],
        json!({"id": id, "kind": "login", "state": "done"})
    );
    // The line is the lease's, unchanged.
    let l = line(&r);
    assert!(
        l.starts_with("event=lease_returned lease=agent epoch=3 by=u-person took_control=true"),
        "{l}"
    );
    assert!(!l.contains("request"), "{l}");
    // Declined, then expired.
    ask(&state, &h, "captcha", "Solve it", json!({})).await;
    lease.op(Op::HandBack, "u-person").await;
    assert_eq!(ok(&wait().await)["request"]["state"], "declined");
    let asked = ask(&state, &h, "other", "Help", json!({"timeout_ms": 10_000})).await;
    let rid = ok(&asked)["request"]["id"].as_str().unwrap().to_owned();
    lease.expire(&rid).await;
    let r = wait().await;
    assert_eq!(ok(&r)["request"]["state"], "expired");
    assert_eq!(ok(&r)["human_activity"]["by"], Value::Null);
}

/// A REST agent's wait for its lease: `POST /sessions/{handle}/wait`
/// answers `lease_returned` at once while the agent holds it, waits while a person has it, and
/// answers the hand-back with what they did and, on a desktop, the screen then. The lease's
/// refusals name it.
#[tokio::test]
async fn a_rest_agent_waits_for_its_lease_to_come_back() {
    use super::tests::rest;
    use axum::http::StatusCode;
    let dir = tempfile::tempdir().unwrap();
    let mut state = dev_state(dir.path()).await;
    let token = std::sync::Arc::new(crate::oauth::testing::TestAgent::dev(&mut state));
    let app = crate::http::router(state.clone());
    let (desk, played) = state.agents.insert_desk("dev", "", "desk", false);
    let (ssh, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    watcher(&desk.lease, &["v1"], None);
    let d = desk.handle.clone();
    let wait = |h: &str, body: Value| {
        let (app, token, path) = (app.clone(), token.clone(), format!("/sessions/{h}/wait"));
        async move { rest(&app, &token, "POST", &path, Some(body)).await }
    };

    // The agent holds it: lease_returned at once, nothing done, the screen; the members in order.
    let (status, body) = wait(&d, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let keys: Vec<&str> = body
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "event",
            "lease",
            "human_activity",
            "request",
            "observation",
            "handle"
        ]
    );
    assert_eq!(body["event"], "lease_returned");
    assert_eq!(body["lease"], json!({"state": "agent", "epoch": 0}));
    assert_eq!(body["human_activity"], Value::Null);
    assert_eq!(body["request"], Value::Null);
    assert_eq!(body["handle"], d);
    assert!(body["observation"]["image"]["data"].is_string(), "{body}");
    // On an ssh session there is no screen.
    let (status, body) = wait(&ssh.handle, json!({"timeout_ms": 0})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["event"], "lease_returned");
    assert_eq!(body["observation"], Value::Null);

    // Taken over: the agent's acts are refused, in REST's words; a wait times out.
    desk.lease.take_over("dev", "v1").await.unwrap();
    for _ in 0..3 {
        desk.lease.count(Press::Key);
    }
    desk.lease.count(Press::Pointer);
    let (status, body) = rest(
        &app,
        &token,
        "POST",
        &format!("/sessions/{d}/act"),
        Some(json!({"actions": [{"type": "click", "x": 1, "y": 1}]})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "control_revoked");
    assert_eq!(
        body["error"]["message"],
        format!(
            "a person has taken over session {d}: call wait_event (POST /api/v1/sessions/{{handle}}/wait) to wait until they hand it back"
        )
    );
    played.take();
    let started = std::time::Instant::now();
    let (status, body) = wait(&d, json!({"timeout_ms": 200})).await;
    assert!(started.elapsed() >= std::time::Duration::from_millis(190));
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["event"], "timeout");
    assert_eq!(body["lease"], json!({"state": "person", "epoch": 1}));
    assert_eq!(body["human_activity"], Value::Null);
    assert_eq!(body["observation"], Value::Null);

    // A wait that the hand-back ends: what the person did, and the screen then.
    let waiting = tokio::spawn(wait(&d, json!({"timeout_ms": 20_000})));
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(!waiting.is_finished(), "the wait didn't wait");
    desk.lease.op(Op::HandBack, "dev").await;
    let (status, body) = waiting.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["event"], "lease_returned");
    assert_eq!(body["lease"], json!({"state": "agent", "epoch": 2}));
    let activity = &body["human_activity"];
    assert_eq!(
        (
            &activity["by"],
            &activity["took_control"],
            &activity["key_presses"],
            &activity["pointer_presses"],
            &activity["pastes"],
        ),
        (&json!("dev"), &json!(true), &json!(3), &json!(1), &json!(0))
    );
    assert!(body["observation"]["frame"].is_u64(), "{body}");
    assert!(
        played
            .take()
            .iter()
            .any(|g| matches!(g, crate::desktop::testing::Got::Observe(..))),
        "the hand-back's screen is a new one"
    );

    // The body is checked first, then the handle.
    for bad in [
        json!({"timeout_ms": 300_001}),
        json!({"timeout_ms": -1}),
        json!({"handle": d}),
    ] {
        let (status, body) = wait(&d, bad.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
        assert_eq!(body["error"]["code"], "invalid_request");
    }
    let (status, body) = wait("sh-000000000000000000000000", json!({})).await;
    assert_eq!(status, StatusCode::GONE, "{body}");
}

/// A REST agent's request for a person: `POST
/// /sessions/{handle}/request-human` is MCP's `request_human`: it pauses the session, is
/// answered again while open, is refused while a person holds the lease, and the wait hears it
/// end.
#[tokio::test]
async fn a_rest_agent_asks_for_a_person() {
    use super::tests::rest;
    use axum::http::StatusCode;
    let dir = tempfile::tempdir().unwrap();
    let mut state = dev_state(dir.path()).await;
    let token = crate::oauth::testing::TestAgent::dev(&mut state);
    let app = crate::http::router(state.clone());
    let (ssh, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    watcher(&ssh.lease, &["v1"], Some("j-111111111111111111111111"));
    let h = ssh.handle.clone();
    let path = format!("/sessions/{h}/request-human");

    // Its checks, before the handle and before anything changes.
    let cases = [
        (
            json!({"kind": "sms", "reason": "x"}),
            "kind is \"sms\"; it must be captcha, 2fa, login, approval or other",
        ),
        (
            json!({"kind": "login", "reason": "a\u{7}b"}),
            "reason must be 1 to 500 bytes of text, without control characters",
        ),
        (
            json!({"kind": "login", "reason": "x".repeat(501)}),
            "reason must be 1 to 500 bytes of text, without control characters",
        ),
        (
            json!({"kind": "login", "reason": "x", "timeout_ms": 9_999}),
            "timeout_ms is 9999; it must be an integer from 10000 to 3600000",
        ),
    ];
    for (bad, message) in &cases {
        let (status, body) = rest(&app, &token, "POST", &path, Some(bad.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
        assert_eq!(body["error"]["message"], *message, "{bad}");
    }
    for bad in [
        json!({"kind": "login"}),
        json!({"kind": "login", "reason": "x", "run_id": "r"}),
    ] {
        let (status, body) = rest(&app, &token, "POST", &path, Some(bad.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
    }
    let (status, _) = rest(&app, &token, "POST", &path, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "an empty body");
    assert_eq!(at(&ssh.lease.view()), (LeaseState::Agent, 0, None));

    // A new request: pending, the session paused by it, audited as the agent.
    let ask_body = json!({"kind": "2fa", "reason": "Enter the code", "timeout_ms": 60_000});
    let (status, body) = rest(&app, &token, "POST", &path, Some(ask_body.clone())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let keys: Vec<&str> = body
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, ["handle", "request", "created", "lease"]);
    assert_eq!(body["handle"], h);
    assert_eq!(body["created"], true);
    assert_eq!(body["lease"], json!({"state": "paused", "epoch": 1}));
    let request = &body["request"];
    let id = request["id"].as_str().unwrap().to_owned();
    assert!(salsa_control::is_id(&id, "hr-"), "{id}");
    assert_eq!(
        (&request["kind"], &request["reason"], &request["state"]),
        (&json!("2fa"), &json!("Enter the code"), &json!("pending"))
    );
    assert_eq!(secs(&request["expires_at"]), secs(&request["created"]) + 60);
    let asked: Vec<(String, Value)> = entries(&state, "session.human_request")
        .await
        .into_iter()
        .map(|(actor, _, d)| (actor, d["request"].clone()))
        .collect();
    assert_eq!(asked, [("dev".to_owned(), json!(id))]);
    // The agent's acting calls are paused, and the refusal says why in REST's words.
    let (status, body) = rest(
        &app,
        &token,
        "POST",
        &format!("/sessions/{h}/jobs"),
        Some(json!({"cmd": "id"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "paused");
    assert_eq!(
        body["error"]["message"],
        format!(
            "session {h} is paused for your request for a person ({id}): call wait_event (POST /api/v1/sessions/{{handle}}/wait) to wait until they hand it back or the request expires"
        )
    );
    // Asked again: the open request, nothing changed.
    let (status, body) = rest(&app, &token, "POST", &path, Some(ask_body.clone())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["created"], false);
    assert_eq!(body["request"]["id"], id.as_str());
    assert_eq!(at(&ssh.lease.view()), (LeaseState::Paused, 1, None));
    // The wait sees it pending.
    let wait_path = format!("/sessions/{h}/wait");
    let (_, body) = rest(
        &app,
        &token,
        "POST",
        &wait_path,
        Some(json!({"timeout_ms": 0})),
    )
    .await;
    assert_eq!(body["event"], "timeout");
    assert_eq!(
        body["request"],
        json!({"id": id, "kind": "2fa", "state": "pending"})
    );

    // A person takes it: the request is taken, and a request now is control_revoked.
    ssh.lease.take_over("u-person", "v1").await.unwrap();
    let (status, body) = rest(&app, &token, "POST", &path, Some(ask_body)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "control_revoked");
    assert_eq!(body["error"]["retryable"], true);
    // Handed back: the wait hears it, with who came and the request done.
    ssh.lease.op(Op::HandBack, "u-person").await;
    let (status, body) = rest(&app, &token, "POST", &wait_path, Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["event"], "lease_returned");
    assert_eq!(body["lease"], json!({"state": "agent", "epoch": 3}));
    assert_eq!(body["human_activity"]["by"], "u-person");
    assert_eq!(body["human_activity"]["job"], "j-111111111111111111111111");
    assert_eq!(
        body["request"],
        json!({"id": id, "kind": "2fa", "state": "done"})
    );

    // An unknown handle, once the body is right.
    let (status, body) = rest(
        &app,
        &token,
        "POST",
        "/sessions/sh-000000000000000000000000/request-human",
        Some(json!({"kind": "login", "reason": "x"})),
    )
    .await;
    assert_eq!(status, StatusCode::GONE, "{body}");
}
