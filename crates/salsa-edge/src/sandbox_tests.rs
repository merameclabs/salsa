//! Agents' sandbox targets over REST.

use std::path::Path;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use salsa_control::Principal;
use salsa_control::inventory::TargetInput;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::*;
use crate::oauth::testing::TestAgent;
use crate::sandboxes::testing::row;
use crate::testlog::Logs;

const HOST: &str = "localhost:8444";
const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";
const SANDBOXES: &str = "[sandboxes]\ndomains = [\"*.sbx.test\"]\ncidrs = [\"127.0.0.1/32\", \"11.0.1.0/24\"]\nmax_ttl_s = 7200\n";

/// A `--dev` edge whose config is `toml`, with the fake job adapter: its router and state.
async fn dev_edge(dir: &Path, toml: &str) -> (Router, AppState, TestAgent) {
    let (program, _) = crate::binding_tests::job_adapter(dir);
    let config = crate::EdgeConfig {
        web_root: Some(dir.to_path_buf()),
        state_dir: dir.join("state"),
        targets: crate::config::Config::parse(toml, Path::new(".")).unwrap(),
        dev: true,
        ..crate::EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process(program).await;
    let mut state = crate::test_state(config, supervisor).await;
    let agent = TestAgent::dev(&mut state);
    (crate::http::router(state.clone()), state, agent)
}

/// A REST call as `agent`: the status and the JSON body (null for none).
async fn rest(
    app: &Router,
    agent: &TestAgent,
    method: &str,
    path: &str,
    body: Value,
) -> (StatusCode, Value) {
    let uri = format!("/api/v1{path}");
    let mut request = Request::builder()
        .method(method)
        .uri(&uri)
        .header("host", HOST)
        .header("content-type", "application/json");
    for (name, value) in agent.headers(method, HOST, &uri) {
        request = request.header(name, value);
    }
    let body = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn code(body: &Value) -> &str {
    body["error"]["code"].as_str().unwrap_or_default()
}

fn vnc(name: &str) -> Value {
    json!({"name": name, "kind": "vnc", "url": "wss://a.sbx.test/websockify",
           "headers": {"e2b-traffic-access-token": "tok-xyzzy-held"}, "password": "pw-xyzzy-held"})
}

fn ssh(name: &str) -> Value {
    json!({"name": name, "kind": "ssh", "url": "tcp://127.0.0.1:2222", "user": "u", "host_key_sha256": PIN})
}

/// The audit's entries for `action` on `subject`.
fn audited(state: &AppState, action: &str, subject: &str) -> Vec<salsa_control::audit::Entry> {
    salsa_control::Store::open(&state.config.state_dir)
        .unwrap()
        .audit_entries(0)
        .unwrap()
        .into_iter()
        .filter(|e| e.action == action && e.subject == subject)
        .collect()
}

/// 201, 200, 204 and 404; the answer exactly, with `principal` and `user_ca`
/// for ssh; the audit and the logs.
#[tokio::test(flavor = "current_thread")]
async fn agents_register_replace_and_remove_sandbox_targets() {
    let (logs, _guard) = Logs::capture();
    let dir = tempfile::tempdir().unwrap();
    let (app, state, agent) = dev_edge(dir.path(), SANDBOXES).await;
    let before = salsa_control::store::now();
    let (status, body) = rest(&app, &agent, "POST", "/targets", vnc("sbx-v")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let keys: Vec<&String> = body.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["name", "kind", "url", "expires_at", "principal", "user_ca"]
    );
    assert_eq!(
        (
            &body["name"],
            &body["kind"],
            &body["url"],
            &body["principal"],
            &body["user_ca"]
        ),
        (
            &json!("sbx-v"),
            &json!("vnc"),
            &json!("wss://a.sbx.test/websockify"),
            &Value::Null,
            &Value::Null
        )
    );
    let expires =
        salsa_control::store::parse_rfc3339(body["expires_at"].as_str().unwrap()).unwrap();
    assert!(
        (before + 3600..=before + 3602).contains(&expires),
        "the default TTL: {expires}"
    );
    let t = row(&state, "sbx-v").await.unwrap();
    let sandbox = t.sandbox.as_ref().unwrap();
    assert_eq!(
        (sandbox.owner.as_str(), sandbox.expires_at),
        ("dev", expires)
    );
    assert_eq!(
        t.websocket.as_ref().unwrap().headers[0].secret,
        None,
        "held, not a ref"
    );
    assert_eq!(t.ssh.host, "a.sbx.test");
    // An ssh sandbox: its principal and the user CA.
    let (status, body) = rest(&app, &agent, "POST", "/targets", ssh("sbx-s")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["principal"], "sbx-s/u");
    assert_eq!(body["user_ca"], state.keys.user_ca());
    assert_eq!(body["url"], "tcp://127.0.0.1:2222");
    // Again: replaced, from now, with the new TTL.
    let mut again = vnc("sbx-v");
    again["ttl_ms"] = json!(60_000);
    let (status, body) = rest(&app, &agent, "POST", "/targets", again).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let expires =
        salsa_control::store::parse_rfc3339(body["expires_at"].as_str().unwrap()).unwrap();
    assert!((before + 60..=before + 62).contains(&expires), "{expires}");
    // The audit: added twice (the second replaced), as its owner, with owner and expiry.
    let added = audited(&state, "target.added", "sbx-v");
    assert_eq!(added.len(), 2);
    assert_eq!(added[0].actor, "dev");
    assert_eq!(added[1].detail["replaced"], true);
    assert_eq!(added[1].detail["owner"], "dev");
    assert_eq!(added[1].detail["url"], "wss://a.sbx.test/websockify");
    assert_eq!(
        added[1].detail["headers"],
        json!(["e2b-traffic-access-token"])
    );
    assert_eq!(
        added[1].detail["expires_at"],
        salsa_control::store::rfc3339(expires)
    );
    // DELETE: 204, then 404.
    let (status, _) = rest(&app, &agent, "DELETE", "/targets/sbx-v", Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = rest(&app, &agent, "DELETE", "/targets/sbx-v", Value::Null).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "not_found"));
    assert_eq!(
        body["error"]["message"],
        "no sandbox target of yours is named sbx-v"
    );
    assert!(row(&state, "sbx-v").await.is_none());
    assert!(!state.keys.holds("sbx-v"), "its held values are forgotten");
    let removed = audited(&state, "target.removed", "sbx-v");
    assert_eq!(removed.len(), 1);
    assert_eq!(
        (removed[0].actor.as_str(), &removed[0].detail),
        ("dev", &json!({"reason": "removed"}))
    );
    // A CLI target isn't a sandbox target: DELETE can't reach it.
    let (status, _) = rest(&app, &agent, "DELETE", "/targets/dev-ssh", Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The logs.
    let registered = logs.lines("sandbox target registered");
    assert_eq!(registered.len(), 3, "{}", logs.text());
    for field in [
        "name=sbx-v",
        "owner=dev",
        "kind=vnc",
        "host=a.sbx.test",
        "expires_at=",
    ] {
        assert!(registered[0].contains(field), "{field}: {}", registered[0]);
    }
    let removed = logs.lines("sandbox target removed");
    assert_eq!(removed.len(), 1);
    for field in ["name=sbx-v", "owner=dev", "reason=removed"] {
        assert!(removed[0].contains(field), "{field}: {}", removed[0]);
    }
}

/// Each row of the table, and the checks' order (the body, the principal,
/// the destination, a name another target has, the cap).
#[tokio::test(flavor = "current_thread")]
async fn registration_validates_every_field() {
    let refused = |body: Value| {
        parse(
            body.as_object().unwrap().clone(),
            Form::Rest,
            7200,
            String::new,
        )
        .map(|_| ())
        .unwrap_err()
    };
    let ok = |body: Value| {
        parse(
            body.as_object().unwrap().clone(),
            Form::Rest,
            7200,
            String::new,
        )
        .unwrap()
    };
    let with = |base: Value, key: &str, v: Value| {
        let mut b = base;
        b[key] = v;
        b
    };
    let without = |base: Value, key: &str| {
        let mut b = base;
        b.as_object_mut().unwrap().remove(key);
        b
    };
    assert_eq!(ok(vnc("sbx-v")).ttl_ms, 3_600_000);
    assert_eq!(
        ok(ssh("sbx-s")).address,
        Address::Tcp("127.0.0.1".into(), 2222)
    );
    for (body, why) in [
        // name
        (without(vnc("x"), "name"), "name is required"),
        (vnc("box-1"), "must match ^sbx-"),
        (vnc("sbx-"), "must match ^sbx-"),
        (vnc("sbx--a"), "must match ^sbx-"),
        (vnc(&format!("sbx-{}", "a".repeat(60))), "must match ^sbx-"),
        (
            with(vnc("sbx-v"), "name", json!(5)),
            "name must be a string",
        ),
        // kind
        (
            with(vnc("sbx-v"), "kind", json!("rdp")),
            "kind must be ssh or vnc",
        ),
        (without(vnc("sbx-v"), "kind"), "kind is required"),
        // url
        (without(vnc("sbx-v"), "url"), "url is required"),
        (
            with(vnc("sbx-v"), "url", json!("ws://a.sbx.test/")),
            "its scheme must be wss",
        ),
        (
            with(vnc("sbx-v"), "url", json!("wss://u@a.sbx.test/")),
            "a user or password",
        ),
        (
            with(ssh("sbx-s"), "url", json!("tcp://h")),
            "the port is required",
        ),
        (
            with(ssh("sbx-s"), "url", json!("tcp://h:22/x")),
            "nothing may follow",
        ),
        (
            with(
                vnc("sbx-v"),
                "url",
                json!(format!("wss://h/{}", "a".repeat(2048))),
            ),
            "more than 2048",
        ),
        // user and host_key_sha256: ssh's, required; vnc's, refused
        (without(ssh("sbx-s"), "user"), "an ssh sandbox needs user"),
        (with(ssh("sbx-s"), "user", json!("a b")), "user"),
        (
            without(ssh("sbx-s"), "host_key_sha256"),
            "needs host_key_sha256",
        ),
        (
            with(ssh("sbx-s"), "host_key_sha256", json!("SHA256:short")),
            "^SHA256:",
        ),
        (
            with(vnc("sbx-v"), "user", json!("u")),
            "user is for ssh sandboxes",
        ),
        (
            with(vnc("sbx-v"), "host_key_sha256", json!(PIN)),
            "host_key_sha256 is for ssh",
        ),
        // cert_sha256: wss's
        (
            with(vnc("sbx-v"), "cert_sha256", json!("AB".repeat(32))),
            "^[0-9a-f]{64}$",
        ),
        (
            with(ssh("sbx-s"), "cert_sha256", json!("ab".repeat(32))),
            "cert_sha256 is for a wss:// url",
        ),
        // headers: wss's; at most 8; a token name; not reserved; printable values
        (
            with(ssh("sbx-s"), "headers", json!({"x": "y"})),
            "headers are for a wss:// url",
        ),
        (
            with(vnc("sbx-v"), "headers", json!("x")),
            "headers must be an object",
        ),
        (
            with(vnc("sbx-v"), "headers", json!({"Host": "h"})),
            "upgrade's own",
        ),
        (
            with(
                vnc("sbx-v"),
                "headers",
                json!({"Sec-WebSocket-Protocol": "x"}),
            ),
            "upgrade's own",
        ),
        (
            with(vnc("sbx-v"), "headers", json!({"a b": "x"})),
            "an HTTP token",
        ),
        (
            with(
                vnc("sbx-v"),
                "headers",
                json!(
                    (0..9)
                        .map(|i| (format!("x-{i}"), json!("v")))
                        .collect::<serde_json::Map<_, _>>()
                ),
            ),
            "at most 8",
        ),
        (
            with(vnc("sbx-v"), "headers", json!({"x": "a\nb"})),
            "printable ASCII",
        ),
        (
            with(vnc("sbx-v"), "headers", json!({"x": ""})),
            "printable ASCII",
        ),
        (
            with(vnc("sbx-v"), "headers", json!({"x": 1})),
            "must be a string",
        ),
        // password: vnc's
        (
            with(ssh("sbx-s"), "password", json!("p")),
            "password is for vnc sandboxes",
        ),
        (
            with(vnc("sbx-v"), "password", json!("é")),
            "password must be",
        ),
        (
            with(vnc("sbx-v"), "password", json!("x".repeat(1025))),
            "password must be",
        ),
        // ttl_ms: 10,000 to max_ttl_s
        (
            with(vnc("sbx-v"), "ttl_ms", json!(9_999)),
            "ttl_ms must be an integer from 10000 to 7200000",
        ),
        (
            with(vnc("sbx-v"), "ttl_ms", json!(7_200_001)),
            "ttl_ms must be",
        ),
        (
            with(vnc("sbx-v"), "ttl_ms", json!("10000")),
            "ttl_ms must be",
        ),
        // closed
        (
            with(vnc("sbx-v"), "bogus", json!(1)),
            "unknown field \"bogus\"",
        ),
    ] {
        let e = refused(body.clone());
        assert_eq!(e.code, Code::InvalidRequest, "{body}");
        assert!(
            e.message.contains(why),
            "{body}: {} (want {why})",
            e.message
        );
    }
    // A name holding a curl-style `NAME: VALUE` is refused without quoting it: the value is
    // often a token, and the message reaches the caller and the server's log.
    let e = refused(with(
        vnc("sbx-v"),
        "headers",
        json!({"x-token: xyzzy-secret": "v"}),
    ));
    assert_eq!(e.code, Code::InvalidRequest);
    assert!(e.message.contains("an HTTP token"), "{}", e.message);
    assert!(!e.message.contains("xyzzy"), "{}", e.message);
    // The limits that hold.
    assert_eq!(
        ok(with(vnc("sbx-v"), "ttl_ms", json!(10_000))).ttl_ms,
        10_000
    );
    assert_eq!(
        ok(with(vnc("sbx-v"), "ttl_ms", json!(7_200_000))).ttl_ms,
        7_200_000
    );
    let eight = (0..8)
        .map(|i| (format!("x-{i}"), json!("v")))
        .collect::<serde_json::Map<_, _>>();
    assert_eq!(
        ok(with(vnc("sbx-v"), "headers", json!(eight)))
            .headers
            .len(),
        8
    );
    assert_eq!(ok(vnc(&format!("sbx-{}", "a".repeat(59)))).name.len(), 63);
    // The default TTL under a lower max_ttl_s is the maximum.
    let low = parse(
        vnc("sbx-v").as_object().unwrap().clone(),
        Form::Rest,
        120,
        String::new,
    )
    .unwrap();
    assert_eq!(low.ttl_ms, 120_000);
    // ephemeral's form takes no headers and no password, and names itself.
    let eph = |b: Value| {
        parse(
            b.as_object().unwrap().clone(),
            Form::Ephemeral,
            7200,
            || "sbx-0123456789abcdef".into(),
        )
    };
    assert!(
        eph(vnc("sbx-v"))
            .unwrap_err()
            .message
            .contains("unknown field")
    );
    let named = eph(without(without(vnc("x"), "headers"), "password")).unwrap_err();
    assert!(
        named.message.contains("must match"),
        "a given name keeps the rule"
    );
    let unnamed = eph(json!({"kind": "vnc", "url": "wss://a.sbx.test/"})).unwrap();
    assert_eq!(unnamed.name, "sbx-0123456789abcdef");

    // The order over REST: the body, then the principal.
    let dir = tempfile::tempdir().unwrap();
    let (app, state, agent) = dev_edge(dir.path(), SANDBOXES).await;
    let (status, body) = rest(&app, &agent, "POST", "/targets", json!({"name": "box"})).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "invalid_request")
    );
    let connector = Principal::Connector(Box::new(salsa_control::ConnectorPrincipal::new(
        salsa_control::oauth::connector::ConnectorToken {
            id: "ct-0000000000000000000000a2".into(),
            user_id: "u-0000000000000000000000a3".into(),
            name: "demo".into(),
            audience: "https://localhost:8444".into(),
            tools: vec!["session_open".into()],
            targets: vec!["dev-ssh".into()],
            created_at: 0,
            expires_at: i64::MAX,
            last_used_at: None,
        },
    )));
    let r = || {
        parse(
            vnc("sbx-o").as_object().unwrap().clone(),
            Form::Rest,
            7200,
            String::new,
        )
        .unwrap()
    };
    assert_eq!(
        register(&state, &connector, r()).await.unwrap_err().code,
        Code::Forbidden
    );
    // The destination before the name: an unlisted address is target_denied even for a taken name.
    let mut far = r();
    far.address = Address::Wss(salsa_ipc::ws::parse_wss("wss://11.0.0.6/").unwrap());
    far.name = "sbx-o".into();
    assert_eq!(
        register(&state, &Principal::Dev, far)
            .await
            .unwrap_err()
            .code,
        Code::TargetDenied
    );
    // A name another target has: 409, before the cap.
    let mut taken = r();
    taken.name = "sbx-taken".into();
    salsa_control::Store::open(&state.config.state_dir)
        .unwrap()
        .register_sandbox_target(&target_of(&taken, "sp-other", i64::MAX), 1)
        .unwrap();
    let e = register(&state, &Principal::Dev, taken).await.unwrap_err();
    assert_eq!(
        (e.code, e.message.as_str()),
        (Code::PreconditionFailed, "a target named sbx-taken exists")
    );
    // Without [sandboxes]: target_denied, after the body and the principal.
    let dir = tempfile::tempdir().unwrap();
    let (app, _, agent) = dev_edge(dir.path(), "").await;
    let (status, body) = rest(&app, &agent, "POST", "/targets", vnc("sbx-v")).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, "target_denied")
    );
    assert_eq!(body["error"]["message"], crate::dialer::allow::NO_SANDBOXES);
}

/// Store-level ownership: `usable_target`, `usable_targets` (what
/// `target_list` lists) for the owner, another service principal, a user with every role, and
/// `dev`; and `target_list` from `--dev`'s browser.
#[tokio::test(flavor = "current_thread")]
async fn a_sandbox_target_is_its_owners_alone() {
    let dir = tempfile::tempdir().unwrap();
    let state_dir = dir.path().join("state");
    let mut store = salsa_control::Store::open(&state_dir).unwrap();
    let mut cli = TargetInput {
        group: None,
        client: false,
        client_of: None,
        name: "plain".into(),
        kind: salsa_control::inventory::TargetKind::Ssh,
        host: Some("10.0.0.1".into()),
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
    };
    store
        .add_target(&cli.clone().check().unwrap(), false, 1)
        .unwrap();
    cli.name = "other".into();
    let r = parse(
        ssh("sbx-a").as_object().unwrap().clone(),
        Form::Rest,
        7200,
        String::new,
    )
    .unwrap();
    store
        .register_sandbox_target(&target_of(&r, "sp-aaaa", i64::MAX), 1)
        .unwrap();
    // The sandbox target has no roles, and even a role on it wouldn't let anyone else use it.
    store
        .execute_batch("INSERT INTO target_roles (target, role) VALUES ('sbx-a', 'ops')")
        .unwrap();
    let owner = Principal::Service("sp-aaaa".into());
    let other = Principal::Service("sp-bbbb".into());
    let user = Principal::User("u-cccc".into());
    store
        .execute_batch(
            "INSERT INTO principal_roles (principal, role) VALUES ('sp-aaaa', 'ops'), ('sp-bbbb', 'ops');",
        )
        .ok();
    let names = |store: &salsa_control::Store, p: &Principal| -> Vec<String> {
        store
            .usable_targets(p)
            .unwrap()
            .into_iter()
            .map(|(n, _)| n)
            .collect()
    };
    assert!(store.usable_target(&owner, "sbx-a").unwrap().is_some());
    assert!(store.usable_target(&other, "sbx-a").unwrap().is_none());
    assert!(store.usable_target(&user, "sbx-a").unwrap().is_none());
    assert!(
        store
            .usable_target(&Principal::Dev, "sbx-a")
            .unwrap()
            .is_none(),
        "not dev's"
    );
    assert!(names(&store, &owner).contains(&"sbx-a".to_owned()));
    assert!(!names(&store, &other).contains(&"sbx-a".to_owned()));
    assert!(!names(&store, &user).contains(&"sbx-a".to_owned()));
    assert_eq!(names(&store, &Principal::Dev), ["plain"]);
    // dev's own sandbox is dev's.
    let r = parse(
        vnc("sbx-d").as_object().unwrap().clone(),
        Form::Rest,
        7200,
        String::new,
    )
    .unwrap();
    store
        .register_sandbox_target(&target_of(&r, "dev", i64::MAX), 1)
        .unwrap();
    assert!(
        store
            .usable_target(&Principal::Dev, "sbx-d")
            .unwrap()
            .is_some()
    );
    assert_eq!(names(&store, &Principal::Dev), ["plain", "sbx-d"]);
    assert!(store.usable_target(&owner, "sbx-d").unwrap().is_none());
    drop(store);

    // target_list in --dev, as the app asks.
    let dir = tempfile::tempdir().unwrap();
    let (app, _, agent) = dev_edge(dir.path(), SANDBOXES).await;
    let (status, _) = rest(&app, &agent, "POST", "/targets", ssh("sbx-page")).await;
    assert_eq!(status, StatusCode::CREATED);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/targets")
                .header("host", HOST)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let listed: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(listed.to_string().contains("sbx-page"), "{listed}");
}

/// A connector token, and a hosted client whose grant names targets, are
/// `forbidden`; a hosted client without a target limit registers.
#[tokio::test(flavor = "current_thread")]
async fn registration_refuses_connector_tokens_and_limited_clients() {
    let subject = || salsa_control::oauth::client_token::Subject {
        user: "u-0000000000000000000000a3".into(),
        client_id: "https://client.example/meta.json".into(),
        client: "mc-0000000000000000000000a4".into(),
        grant: "g-0000000000000000000000a5".into(),
        assurance: salsa_control::oauth::clients::Assurance::Cimd,
    };
    let limited = Principal::Client(Box::new(salsa_control::ClientPrincipal::new(
        subject(),
        Some(vec!["dev-ssh".into()]),
    )));
    let open = Principal::Client(Box::new(salsa_control::ClientPrincipal::new(
        subject(),
        None,
    )));
    let connector = Principal::Connector(Box::new(salsa_control::ConnectorPrincipal::new(
        salsa_control::oauth::connector::ConnectorToken {
            id: "ct-0000000000000000000000a2".into(),
            user_id: "u-0000000000000000000000a3".into(),
            name: "demo".into(),
            audience: "https://localhost:8444".into(),
            tools: vec!["session_open".into()],
            targets: vec!["dev-ssh".into()],
            created_at: 0,
            expires_at: i64::MAX,
            last_used_at: None,
        },
    )));
    for p in [&limited, &connector] {
        let e = may_register(p).unwrap_err();
        assert_eq!(e.code, Code::Forbidden);
        assert_eq!(
            e.message,
            format!("{} opens only the targets its grant names", p.id())
        );
    }
    may_register(&open).unwrap();
    may_register(&Principal::Dev).unwrap();
    may_register(&Principal::Service("sp-1".into())).unwrap();
    // And the hosted client's registration is its own.
    let dir = tempfile::tempdir().unwrap();
    let (_, state, _) = dev_edge(dir.path(), SANDBOXES).await;
    let r = parse(
        vnc("sbx-hosted").as_object().unwrap().clone(),
        Form::Rest,
        7200,
        String::new,
    )
    .unwrap();
    let (_, _, added) = register(&state, &open, r).await.unwrap();
    assert_eq!(added, Added::Added);
    assert_eq!(
        row(&state, "sbx-hosted")
            .await
            .unwrap()
            .sandbox
            .unwrap()
            .owner,
        open.id()
    );
    let r = parse(
        vnc("sbx-c").as_object().unwrap().clone(),
        Form::Rest,
        7200,
        String::new,
    )
    .unwrap();
    assert_eq!(
        register(&state, &connector, r).await.unwrap_err().code,
        Code::Forbidden
    );
}

/// The 17th is `precondition_failed`; another principal's count is apart;
/// a removal frees a place.
#[tokio::test(flavor = "current_thread")]
async fn a_principal_holds_at_most_16_sandbox_targets() {
    let dir = tempfile::tempdir().unwrap();
    let (_, state, _) = dev_edge(dir.path(), SANDBOXES).await;
    let a = Principal::Service("sp-aaaa".into());
    let b = Principal::Service("sp-bbbb".into());
    let reg = |name: &str| {
        parse(
            ssh(name).as_object().unwrap().clone(),
            Form::Rest,
            7200,
            String::new,
        )
        .unwrap()
    };
    for i in 1..=16 {
        register(&state, &a, reg(&format!("sbx-a{i}")))
            .await
            .unwrap();
    }
    let e = register(&state, &a, reg("sbx-a17")).await.unwrap_err();
    assert_eq!(e.code, Code::PreconditionFailed);
    assert_eq!(
        e.message,
        "sp-aaaa already has 16 sandbox targets: remove one first"
    );
    // Replacing one of the 16 isn't a 17th.
    assert_eq!(
        register(&state, &a, reg("sbx-a3")).await.unwrap().2,
        Added::Replaced
    );
    // Another principal's are apart.
    register(&state, &b, reg("sbx-b1")).await.unwrap();
    // A removal frees a place.
    assert!(
        remove(
            &state,
            "sbx-a1",
            SandboxRow::Owners("sp-aaaa".into()),
            Reason::Removed
        )
        .await
        .unwrap()
    );
    register(&state, &a, reg("sbx-a17")).await.unwrap();
    // Another's DELETE reaches nothing.
    assert!(
        !remove(
            &state,
            "sbx-a2",
            SandboxRow::Owners("sp-bbbb".into()),
            Reason::Removed
        )
        .await
        .unwrap()
    );
}

/// At expiry, and at removal, the target's agent sessions end with their
/// reasons, later calls are `session_expired`, and its held values are forgotten.
#[tokio::test(flavor = "current_thread")]
async fn sandbox_targets_expire_and_end_their_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let (app, state, agent) = dev_edge(dir.path(), SANDBOXES).await;
    for name in ["sbx-e", "sbx-r"] {
        let mut body = ssh(name);
        body["url"] = json!("wss://127.0.0.1:2222/");
        body["headers"] = json!({"x-token": "tok-xyzzy-1"});
        let (status, b) = rest(&app, &agent, "POST", "/targets", body).await;
        assert_eq!(status, StatusCode::CREATED, "{b}");
    }
    let open = |name: &str| json!({"target": name, "open_key": name});
    let (status, e) = rest(&app, &agent, "POST", "/sessions", open("sbx-e")).await;
    assert_eq!(status, StatusCode::CREATED, "{e}");
    let (status, r) = rest(&app, &agent, "POST", "/sessions", open("sbx-r")).await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    let (he, hr) = (e["handle"].as_str().unwrap(), r["handle"].as_str().unwrap());
    // sbx-e's time comes: its expiry (the registration's own) finds it.
    let due = row(&state, "sbx-e").await.unwrap().sandbox.unwrap();
    expire_later(&state, "sbx-e", due.clone(), due.expires_at as u64 * 1000);
    let gone = |h: &str| {
        let h = h.to_owned();
        let state = state.clone();
        async move {
            for _ in 0..200 {
                if state.agents.by_handle(&h).is_none() {
                    return true;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            false
        }
    };
    assert!(gone(he).await, "the session on the expired target ended");
    assert!(row(&state, "sbx-e").await.is_none());
    assert!(!state.keys.holds("sbx-e"));
    let (status, body) = rest(
        &app,
        &agent,
        "POST",
        &format!("/sessions/{he}/jobs"),
        json!({"cmd": "true"}),
    )
    .await;
    assert_eq!((status, code(&body)), (StatusCode::GONE, "session_expired"));
    assert_eq!(
        audited(&state, "target.removed", "sbx-e")[0].detail,
        json!({"reason": "expired"})
    );
    // A removal ends sbx-r's.
    let (status, _) = rest(&app, &agent, "DELETE", "/targets/sbx-r", Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(gone(hr).await);
    // The sessions' closes, with their reasons.
    let reasons = || -> Vec<String> {
        salsa_control::Store::open(&state.config.state_dir)
            .unwrap()
            .audit_entries(0)
            .unwrap()
            .into_iter()
            .filter(|e| e.action == "session.closed")
            .map(|e| e.detail["reason"].as_str().unwrap_or_default().to_owned())
            .collect()
    };
    for _ in 0..200 {
        if reasons().len() == 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(reasons(), ["target_expired", "target_removed"]);
    // A target registered again (within the second, with the same TTL, too) isn't removed by its
    // first registration's expiry.
    let (status, _) = rest(&app, &agent, "POST", "/targets", ssh("sbx-long")).await;
    assert_eq!(status, StatusCode::CREATED);
    let first = row(&state, "sbx-long").await.unwrap().sandbox.unwrap();
    let (status, _) = rest(&app, &agent, "POST", "/targets", ssh("sbx-long")).await;
    assert_eq!(status, StatusCode::OK);
    assert_ne!(
        row(&state, "sbx-long").await.unwrap().sandbox.unwrap(),
        first
    );
    expire_later(
        &state,
        "sbx-long",
        first.clone(),
        first.expires_at as u64 * 1000,
    );
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(row(&state, "sbx-long").await.is_some());
    assert!(state.keys.holds("sbx-long"));
}

/// An admin's `salsa target remove` deletes a sandbox
/// target's row from another process; the edge's sweep then forgets (zeroizes) its held values,
/// logged `held values forgotten`, and keeps every other registration's. The name registered
/// again is served the new values only.
#[tokio::test(flavor = "current_thread")]
async fn an_admins_removal_forgets_the_held_values() {
    let (logs, _guard) = Logs::capture();
    let dir = tempfile::tempdir().unwrap();
    let (app, state, agent) = dev_edge(dir.path(), SANDBOXES).await;
    for name in ["sbx-admin", "sbx-kept"] {
        let (status, b) = rest(&app, &agent, "POST", "/targets", vnc(name)).await;
        assert_eq!(status, StatusCode::CREATED, "{b}");
    }
    assert!(
        crate::sandboxes::sweep_once(&state.db, &state.keys)
            .await
            .is_empty()
    );
    assert!(
        salsa_control::Store::open(&state.config.state_dir)
            .unwrap()
            .remove_target("sbx-admin")
            .unwrap()
    );
    assert_eq!(
        crate::sandboxes::sweep_once(&state.db, &state.keys).await,
        ["sbx-admin"]
    );
    assert!(!state.keys.holds("sbx-admin"));
    assert!(state.keys.holds("sbx-kept"));
    let line = logs.lines("held values forgotten");
    assert_eq!(line.len(), 1, "{}", logs.text());
    assert!(line[0].contains("name=sbx-admin"), "{}", line[0]);
    // Registered again without a header: the old value is gone, and the row has none.
    let mut again = vnc("sbx-admin");
    again.as_object_mut().unwrap().remove("headers");
    let (status, b) = rest(&app, &agent, "POST", "/targets", again).await;
    assert_eq!(status, StatusCode::CREATED, "{b}");
    let row = row(&state, "sbx-admin").await.unwrap();
    assert!(state.keys.held(&row).unwrap().headers.is_empty());
    assert!(!logs.text().contains("xyzzy"));
}

/// Every `agent` row goes before the edge serves, audited `restart`; CLI and
/// config rows stay.
#[tokio::test(flavor = "current_thread")]
async fn sandbox_targets_go_when_the_server_starts() {
    let (logs, _guard) = Logs::capture();
    let dir = tempfile::tempdir().unwrap();
    let state_dir = dir.path().join("state");
    {
        let mut store = salsa_control::Store::open(&state_dir).unwrap();
        for (name, owner) in [("sbx-1", "dev"), ("sbx-2", "sp-aaaa")] {
            let r = parse(
                vnc(name).as_object().unwrap().clone(),
                Form::Rest,
                7200,
                String::new,
            )
            .unwrap();
            store
                .register_sandbox_target(&target_of(&r, owner, i64::MAX), 1)
                .unwrap();
        }
    }
    // An edge starting on that state directory, with a config target.
    let (_, state, _) = dev_edge(
        dir.path(),
        &format!("{SANDBOXES}[[target]]\nname = \"cfg\"\nkind = \"vnc\"\nhost = \"h\"\nport = 1\n"),
    )
    .await;
    let cli = TargetInput {
        group: None,
        client: false,
        client_of: None,
        name: "cli".into(),
        kind: salsa_control::inventory::TargetKind::Vnc,
        host: Some("h".into()),
        port: Some(1),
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
    };
    salsa_control::Store::open(&state_dir)
        .unwrap()
        .add_target(&cli.check().unwrap(), false, 1)
        .unwrap();
    let r = parse(
        vnc("sbx-3").as_object().unwrap().clone(),
        Form::Rest,
        7200,
        String::new,
    )
    .unwrap();
    salsa_control::Store::open(&state_dir)
        .unwrap()
        .register_sandbox_target(&target_of(&r, "dev", i64::MAX), 1)
        .unwrap();
    assert_eq!(
        remove_at_start(&state.db, &state.identity.name)
            .await
            .unwrap(),
        1 + 2 * usize::from(row(&state, "sbx-1").await.is_some())
    );
    let store = salsa_control::Store::open(&state_dir).unwrap();
    let names: Vec<String> = store
        .list_targets()
        .unwrap()
        .into_iter()
        .map(|e| e.target.name)
        .collect();
    assert!(names.contains(&"cli".to_owned()), "{names:?}");
    assert!(names.iter().all(|n| !n.starts_with("sbx-")), "{names:?}");
    for name in ["sbx-1", "sbx-2", "sbx-3"] {
        let removed = audited(&state, "target.removed", name);
        assert_eq!(removed.len(), 1, "{name}");
        assert_eq!(removed[0].detail, json!({"reason": "restart"}));
    }
    assert_eq!(
        audited(&state, "target.removed", "sbx-2")[0].actor,
        "sp-aaaa"
    );
    assert_eq!(logs.count("sandbox target removed"), 3, "{}", logs.text());
}

/// Every file under `dir`, with its bytes.
fn files(dir: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(files(&path));
        } else if let Ok(bytes) = std::fs::read(&path) {
            out.push((path, bytes));
        }
    }
    out
}

/// After registrations (one refused), sessions, a failure and the
/// removals, the held values are in no log line, no audit entry, no row, no file of the state
/// directory (the store, its journal, the recordings) and no error message.
#[tokio::test(flavor = "current_thread")]
async fn held_values_reach_no_log_audit_or_store() {
    let (logs, _guard) = Logs::capture();
    let dir = tempfile::tempdir().unwrap();
    let (app, state, agent) = dev_edge(dir.path(), SANDBOXES).await;
    let mut body = ssh("sbx-h");
    body["url"] = json!("wss://127.0.0.1:2222/");
    body["headers"] = json!({"x-token": "tok-xyzzy-held"});
    let (status, _) = rest(&app, &agent, "POST", "/targets", body.clone()).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, v) = rest(&app, &agent, "POST", "/targets", vnc("sbx-hv")).await;
    assert_eq!(status, StatusCode::CREATED, "{v}");
    // A refused one: its answer names no value.
    let mut refused = vnc("sbx-hv");
    refused["url"] = json!("wss://11.0.0.6/");
    let (status, answer) = rest(&app, &agent, "POST", "/targets", refused).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!answer.to_string().contains("xyzzy"));
    // A session on it, and a job; then a session that fails (a desktop over the fake adapter).
    let (status, opened) = rest(
        &app,
        &agent,
        "POST",
        "/sessions",
        json!({"target": "sbx-h", "open_key": "h"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{opened}");
    let handle = opened["handle"].as_str().unwrap();
    let (_, job) = rest(
        &app,
        &agent,
        "POST",
        &format!("/sessions/{handle}/jobs"),
        json!({"cmd": "true"}),
    )
    .await;
    assert!(!job.to_string().contains("xyzzy"));
    let (_, failed) = rest(
        &app,
        &agent,
        "POST",
        "/sessions",
        json!({"target": "sbx-hv", "open_key": "hv"}),
    )
    .await;
    assert!(!failed.to_string().contains("xyzzy"), "{failed}");
    for name in ["sbx-h", "sbx-hv"] {
        let (status, _) = rest(
            &app,
            &agent,
            "DELETE",
            &format!("/targets/{name}"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let text = logs.text();
    assert!(!text.contains("xyzzy"), "a log line holds a value: {text}");
    let audit = salsa_control::Store::open(&state.config.state_dir)
        .unwrap()
        .audit_entries(0)
        .unwrap();
    assert!(
        audit
            .iter()
            .all(|e| !e.to_value().to_string().contains("xyzzy"))
    );
    for (path, bytes) in files(&state.config.state_dir) {
        assert!(
            !bytes.windows(5).any(|w| w == b"xyzzy"),
            "{} holds a value",
            path.display()
        );
    }
}
