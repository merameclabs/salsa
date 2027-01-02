//! The frame-budget tests at the agents' API: an agent's desktop open beyond `[budget]
//! desktops` is `rate_limited` (MCP and REST), after the policy's decision and before any spawn.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use salsa_control::Principal;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::AppState;
use crate::mcp::confirm::Retry;
use crate::mcp::tools::{self, Ctx, Reply};
use crate::oauth::testing::TestAgent;

const DEV_URL: &str = "https://127.0.0.1:8443";
const DEV_HOST: &str = "127.0.0.1:8443";

/// A vnc target named `name`, with `tags`.
fn vnc(name: &str, tags: &[&str]) -> crate::config::Target {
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
        kind: salsa_control::inventory::TargetKind::Vnc,
        host: Some("127.0.0.1".into()),
        port: Some(5999),
        url: None,
        headers: Vec::new(),
        user: String::new(),
        host_key_sha256: None,
        host_ca: None,
        max_sessions: None,
        sudo_path: None,
        password_ref: None,
        osc52: None,
        osc8_schemes: None,
        roles: Vec::new(),
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
    }
    .check()
    .unwrap()
    .target
}

/// `--dev` with the vnc targets `desk` and `pci-desk` (tagged pci), and room for one desktop.
async fn budget_state(dir: &std::path::Path) -> AppState {
    let config = crate::EdgeConfig {
        web_root: Some(dir.to_path_buf()),
        state_dir: dir.join("state"),
        targets: crate::config::Config {
            targets: vec![vnc("desk", &[]), vnc("pci-desk", &["pci"])],
            budget: crate::config::Budget {
                desktops: 1,
                encode_units: 36,
                lean_launch: true,
            },
            ..crate::config::Config::default()
        },
        dev: true,
        ..crate::EdgeConfig::default()
    };
    // No adapter can start: an open that got past the budget would fail `internal`.
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = crate::test_state(config, supervisor).await;
    let _ = state.public.set(DEV_URL.into());
    state
}

async fn mcp(state: &AppState, tool: &'static str, args: Value) -> (Value, bool) {
    let c = Ctx {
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
    match tools::call(&c, tool, args.as_object().unwrap().clone()).await {
        Reply::Complete(v) => (v["structuredContent"].clone(), v["isError"] == true),
        other => panic!("not a complete result: {other:?}"),
    }
}

/// The audit's `policy.decided` entries: (subject, detail).
async fn decisions(state: &AppState) -> Vec<(String, Value)> {
    state.audit.written().await;
    state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "policy.decided")
        .map(|e| (e.subject, e.detail))
        .collect()
}

#[tokio::test]
async fn an_agent_desktop_open_beyond_the_budget_is_rate_limited() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = budget_state(dir.path()).await;
    let agent = TestAgent::dev(&mut state);
    let app = crate::http::router(state.clone());
    // A person's desktop holds the one place.
    let held = state.budget.admit("u-1").unwrap();
    assert!(state.budget.admit("u-1").is_err());

    // MCP: rate_limited, with the budget's limit and its message.
    let (sc, error) = mcp(
        &state,
        "session_open",
        json!({"target": "desk", "open_key": "k1"}),
    )
    .await;
    assert!(error, "{sc}");
    assert_eq!(
        (
            sc["code"].clone(),
            sc["retryable"].clone(),
            sc["retry_after"].clone(),
            sc["limit"].clone()
        ),
        (
            json!("rate_limited"),
            json!(true),
            json!(5),
            json!("desktops")
        )
    );
    assert_eq!(
        sc["message"],
        "the server runs its most desktop sessions at once ([budget] desktops = 1); retry after \
         5 s"
    );
    // After the policy's decision: the open was decided, and allowed.
    let decided = decisions(&state).await;
    let last = decided.last().expect("decided");
    assert_eq!(
        (last.0.as_str(), &last.1["action"], &last.1["decision"]),
        ("desk", &json!("session.open"), &json!("allow"))
    );
    // A policy that forbids the open answers first.
    crate::policy_tests::set_policy(
        &state,
        "@id(\"no-pci\") forbid (principal, action == Salsa::Action::\"session.open\", resource) \
         when { resource.tags.contains(\"pci\") };",
    );
    let (sc, error) = mcp(
        &state,
        "session_open",
        json!({"target": "pci-desk", "open_key": "k2"}),
    )
    .await;
    assert!(error);
    assert_eq!(sc["code"], "policy_denied", "{sc}");

    // REST: 429 with Retry-After: 5.
    let uri = "/api/v1/sessions";
    let mut request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("host", DEV_HOST);
    for (name, value) in agent.headers("POST", DEV_HOST, uri) {
        request = request.header(name, value);
    }
    let response = app
        .clone()
        .oneshot(
            request
                .header("content-type", "application/json")
                .body(Body::from(json!({"target": "desk"}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(response.headers()["retry-after"], "5");
    let body: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["error"]["code"], "rate_limited");
    assert_eq!(
        body["error"]["message"],
        "the server runs its most desktop sessions at once ([budget] desktops = 1); retry after \
         5 s"
    );

    // Nothing was spawned: the place freed, an open gets as far as the spawn, which fails here.
    assert_eq!(state.budget.json()["desktops"]["used"], 1);
    drop(held);
    assert_eq!(state.budget.json()["desktops"]["used"], 0);
    let (sc, error) = mcp(
        &state,
        "session_open",
        json!({"target": "desk", "open_key": "k3"}),
    )
    .await;
    assert!(error);
    assert_eq!(sc["code"], "internal", "{sc}");
    assert_eq!(
        state.budget.json()["desktops"]["used"],
        0,
        "a failed spawn frees its place"
    );
}

/// An agent's open of `target` over REST through `app`, relayed and placed here by another node:
/// its status and JSON body.
async fn placed_open(
    app: &axum::Router,
    agent: &TestAgent,
    target: &str,
    open_key: &str,
) -> (StatusCode, axum::http::HeaderMap, Value) {
    let uri = "/api/v1/sessions";
    let mut request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("host", DEV_HOST)
        .header(crate::relay::RELAY_HEADER, "192.0.2.7:4321")
        .header(crate::placement::PLACE_HEADER, "1");
    for (name, value) in agent.headers("POST", DEV_HOST, uri) {
        request = request.header(name, value);
    }
    let response = app
        .clone()
        .oneshot(
            request
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"target": target, "open_key": open_key}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let (status, headers) = (response.status(), response.headers().clone());
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// An open another node placed here holds a desktop's place as it arrives,
/// before its credentials are checked, and its open (in a task of its own) takes that place, not
/// a second one: with room for one, it gets as far as the spawn. With none left, it is answered
/// 503 `salsa-no-room` for that node to try the next, and holds nothing.
#[tokio::test]
async fn an_open_placed_here_takes_the_place_held_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = budget_state(dir.path()).await;
    let agent = TestAgent::dev(&mut state);
    let app = crate::http::router(state.clone());
    let (status, headers, body) = placed_open(&app, &agent, "desk", "p1").await;
    assert!(!crate::placement::no_room(&headers));
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(
        body["error"]["code"], "internal",
        "the spawn, not the budget: {body}"
    );
    assert_eq!(
        state.budget.json()["desktops"]["used"],
        0,
        "a failed spawn frees the place held for it"
    );
    // A person's desktop holds the one place: the placed open is refused for room alone.
    let held = state.budget.admit("u-1").unwrap();
    let (status, headers, body) = placed_open(&app, &agent, "desk", "p2").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(crate::placement::no_room(&headers));
    assert_eq!(body["error"], "at_capacity");
    assert_eq!(state.budget.json()["desktops"]["used"], 1);
    drop(held);
}
