//! The app API's operations under the conventions and the `session` scheme,
//! through the router: login mode with alice (ops), bob (lab) and a service
//! principal `ci` (ops); `--dev` with its browser and its dev principal.

use std::path::Path;

use axum::Router;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use salsa_control::store::rfc3339;
use salsa_control::ticket::claims_unverified;
use salsa_devkit::ticket::PopKey;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::oauth::testing::TestAgent;
use crate::{AppState, EdgeConfig};

pub(crate) const PUBLIC: &str = "https://localhost:8444";
pub(crate) const LOGIN_HOST: &str = "localhost:8444";
pub(crate) const DEV_HOST: &str = "127.0.0.1:8443";
pub(crate) const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";
const SESSION: &str = "s-000000000000000000000001";
pub(crate) const SO: (&str, &str) = ("sec-fetch-site", "same-origin");

/// A response: its status, `Content-Type`, `Retry-After` and body as JSON (or null).
#[derive(Debug)]
pub(crate) struct Answer {
    pub(crate) status: StatusCode,
    pub(crate) ctype: String,
    pub(crate) www: Option<String>,
    /// The `ETag` header.
    pub(crate) etag: Option<String>,
    pub(crate) json: Value,
}

pub(crate) async fn call(
    app: &Router,
    method: &str,
    uri: &str,
    headers: &[(&str, String)],
    body: Option<String>,
) -> Answer {
    let mut request = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        request = request.header(*k, v.as_str());
    }
    let body = match body {
        Some(b) => {
            request = request.header("content-type", "application/json");
            axum::body::Body::from(b)
        }
        None => axum::body::Body::empty(),
    };
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .map(|v| v.to_str().unwrap().to_owned())
    };
    let ctype = header("content-type").unwrap_or_default();
    let www = header("www-authenticate");
    let etag = header("etag");
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    Answer {
        status,
        ctype,
        www,
        etag,
        json: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    }
}

/// Owned headers from pairs.
pub(crate) fn h(pairs: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
    pairs.iter().map(|(k, v)| (*k, (*v).to_owned())).collect()
}

/// One owned header.
pub(crate) fn header(name: &'static str, value: &str) -> (&'static str, String) {
    (name, value.to_owned())
}

/// The answer is the contract's problem details with `status` and `code`; for `invalid_request`,
/// `errors` names `(in, name)` among its entries.
pub(crate) fn problem(a: &Answer, status: u16, code: &str, names: &[(&str, &str)]) {
    assert_eq!(a.status.as_u16(), status, "{a:?}");
    assert!(a.ctype.starts_with("application/problem+json"), "{a:?}");
    let j = &a.json;
    let keys: Vec<&str> = j.as_object().unwrap().keys().map(String::as_str).collect();
    let mut sorted = keys.clone();
    sorted.sort_unstable();
    assert_eq!(
        sorted,
        [
            "code",
            "detail",
            "errors",
            "retryable",
            "status",
            "title",
            "type"
        ],
        "{a:?}"
    );
    assert_eq!(j["type"], "about:blank");
    assert_eq!(j["status"], status);
    assert_eq!(j["code"], code, "{a:?}");
    let title = match status {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        410 => "Gone",
        412 => "Precondition Failed",
        413 => "Content Too Large",
        428 => "Precondition Required",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => panic!("a problem with the status {status}, which has no title here"),
    };
    assert_eq!(j["title"], title);
    assert!(j["detail"].as_str().is_some_and(|d| !d.is_empty()), "{a:?}");
    assert_eq!(
        j["retryable"],
        matches!(code, "busy" | "rate_limited" | "target_unavailable"),
        "{a:?}"
    );
    if code == "invalid_request" {
        let errors = j["errors"].as_array().expect("errors for invalid_request");
        assert!(!errors.is_empty());
        for e in errors {
            assert_eq!(e.as_object().unwrap().len(), 3, "{e}");
            assert!(e["detail"].as_str().is_some_and(|d| !d.is_empty()));
        }
        for (place, name) in names {
            assert!(
                errors
                    .iter()
                    .any(|e| e["in"] == *place && e["name"] == *name),
                "no error naming {place} {name:?}: {a:?}"
            );
        }
    } else {
        assert_eq!(j["errors"], Value::Null, "{a:?}");
    }
}

/// The envelope with `code`.
fn envelope(a: &Answer, status: u16, code: &str) {
    assert_eq!(a.status.as_u16(), status, "{a:?}");
    assert!(a.ctype.starts_with("application/json"), "{a:?}");
    assert_eq!(a.json["error"]["code"], code, "{a:?}");
}

pub(crate) fn ok(a: &Answer) -> &Value {
    assert_eq!(a.status, StatusCode::OK, "{a:?}");
    assert!(a.ctype.starts_with("application/json"), "{a:?}");
    &a.json
}

pub(crate) fn target_input(
    name: &str,
    kind: &str,
    roles: &[&str],
) -> salsa_control::inventory::TargetInput {
    let kind = salsa_control::inventory::TargetKind::parse(kind).unwrap();
    let ssh = kind == salsa_control::inventory::TargetKind::Ssh;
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
        kind,
        host: Some("127.0.0.1".into()),
        port: Some(1),
        url: None,
        headers: Vec::new(),
        user: if ssh { "u".into() } else { String::new() },
        host_key_sha256: ssh.then(|| PIN.into()),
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

/// Login mode: targets dev-ssh (ops), lab-ssh (lab) and ops-vnc (ops); the service principal
/// `ci` (ops, then lab), whose id is returned with the state.
pub(crate) async fn login_state() -> (AppState, tempfile::TempDir, String) {
    let root = tempfile::tempdir().unwrap();
    let settings = salsa_control::oidc::Settings {
        issuer: "https://127.0.0.1:9/dex".into(),
        client_id: "salsa".into(),
        client_secret: salsa_control::oidc::ClientSecret::new(b"s".to_vec()),
        scopes: vec!["openid".into()],
        extra_roots: Vec::new(),
    };
    let config = EdgeConfig {
        web_root: Some(root.path().to_path_buf()),
        state_dir: root.path().join("state"),
        public_url: Some(PUBLIC.into()),
        targets: crate::config::Config {
            oidc: Some(crate::config::Oidc(std::sync::Arc::new(settings))),
            ..crate::config::Config::default()
        },
        dev: false,
        ..EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = crate::test_state(config, supervisor).await;
    let sp = state
        .db
        .run(|s| {
            for (name, kind, roles) in [
                ("dev-ssh", "ssh", &["ops"][..]),
                ("lab-ssh", "ssh", &["lab"][..]),
                ("ops-vnc", "vnc", &["ops"][..]),
            ] {
                let entry = target_input(name, kind, roles)
                    .check()
                    .map_err(|e| anyhow::anyhow!(e))?;
                s.add_target(&entry, false, 1)?;
            }
            let jwk = salsa_control::oauth::client::ClientKey::from_pkcs8(
                &salsa_control::oauth::client::ClientKey::generate_pkcs8(),
            )
            .unwrap()
            .jwk()
            .clone();
            Ok(s.add_principal("ci", &jwk, &["ops".to_owned(), "lab".to_owned()], 1)?)
        })
        .await
        .unwrap();
    (state, root, sp)
}

/// A sign-in session for `sub` (`sub@example.test`) holding `roles`: the cookie header and the
/// user's id.
pub(crate) async fn signed_in(
    state: &AppState,
    sub: &str,
    roles: &[&str],
) -> ((&'static str, String), String) {
    let sub = sub.to_owned();
    let roles: Vec<String> = roles.iter().map(|r| (*r).to_owned()).collect();
    let (token, user) = state
        .db
        .run(move |s| {
            let now = salsa_control::store::now();
            let email = format!("{sub}@example.test");
            s.grant_roles(&email, &roles, now)?;
            let user = s.upsert_user(
                &salsa_control::users::Identity {
                    issuer: "https://127.0.0.1:9/dex".into(),
                    subject: sub.clone(),
                    email: Some(email),
                    email_verified: true,
                    name: Some(format!("{sub} name")),
                },
                now,
            )?;
            let token =
                s.create_session(&user, salsa_control::sessions::Method::Oidc, 3600, now)?;
            Ok((token.expose().to_owned(), user))
        })
        .await
        .unwrap();
    (("cookie", format!("__Host-salsa_session={token}")), user)
}

/// `--dev`: dev-ssh, dev-vnc and the given extra ssh targets; its dev principal.
pub(crate) async fn dev_state(extra: &[String]) -> (AppState, tempfile::TempDir, TestAgent) {
    let dir = tempfile::tempdir().unwrap();
    let mut text = String::new();
    for name in ["dev-ssh"]
        .iter()
        .map(|s| (*s).to_owned())
        .chain(extra.iter().cloned())
    {
        text.push_str(&format!(
            "[[target]]\nname = \"{name}\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = 1\n\
             user = \"u\"\nhost_key_sha256 = \"{PIN}\"\n"
        ));
    }
    text.push_str(
        "[[target]]\nname = \"dev-vnc\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\nport = 1\n",
    );
    let targets = crate::config::Config::parse(&text, Path::new("/")).unwrap();
    let config = EdgeConfig {
        dev: true,
        targets,
        web_root: Some(dir.path().to_path_buf()),
        state_dir: dir.path().join("state"),
        ..EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let mut state = crate::test_state(config, supervisor).await;
    let agent = TestAgent::dev(&mut state);
    (state, dir, agent)
}

/// DPoP headers for `agent`'s request, with `host`.
pub(crate) fn dpop(
    agent: &TestAgent,
    method: &str,
    host: &str,
    uri: &str,
) -> Vec<(&'static str, String)> {
    let mut headers = vec![("host", host.to_owned())];
    headers.extend(agent.headers(method, host, uri));
    headers
}

pub(crate) fn with(
    base: &[(&'static str, String)],
    more: &[(&'static str, String)],
) -> Vec<(&'static str, String)> {
    base.iter().chain(more).cloned().collect()
}

fn jwk_of(key: &PopKey) -> Value {
    key.jwk()
}

#[tokio::test]
async fn the_conventions_operations_answer_problem_details() {
    let (state, _root, _) = login_state().await;
    let (cookie, _) = signed_in(&state, "alice", &["ops"]).await;
    let launches = state.launches.clone();
    let db = state.db.clone();
    let app = crate::http::router(state);
    let base = h(&[("host", LOGIN_HOST), SO]);
    let alice = with(&base, &[cookie]);
    // 401 and 403, for each of the five.
    for (method, uri, body) in [
        ("GET", "/api/v1/me", None),
        ("GET", "/api/v1/targets", None),
        ("GET", "/api/v1/targets/dev-ssh", None),
        ("POST", "/api/v1/launches", Some(r#"{"target":"dev-ssh"}"#)),
    ] {
        let body = body.map(str::to_owned);
        problem(
            &call(&app, method, uri, &base, body.clone()).await,
            401,
            "unauthenticated",
            &[],
        );
        let foreign = with(&alice, &h(&[("origin", "https://evil.example")]));
        problem(
            &call(&app, method, uri, &foreign, body.clone()).await,
            403,
            "forbidden",
            &[],
        );
        let cross = h(&[("host", LOGIN_HOST), ("sec-fetch-site", "cross-site")]);
        let cross = with(&cross, &[alice[2].clone()]);
        problem(
            &call(&app, method, uri, &cross, body).await,
            403,
            "forbidden",
            &[],
        );
    }
    let redeem = Some(json!({"code": "c-x", "jwk": jwk_of(&PopKey::generate())}).to_string());
    problem(
        &call(&app, "POST", "/api/v1/tickets", &base, redeem.clone()).await,
        401,
        "unauthenticated",
        &[],
    );
    let cross = h(&[("host", LOGIN_HOST), ("sec-fetch-site", "cross-site")]);
    problem(
        &call(&app, "POST", "/api/v1/tickets", &cross, redeem).await,
        403,
        "forbidden",
        &[],
    );

    // 400: each parameter or member that breaks its rule is named.
    let a = call(
        &app,
        "GET",
        "/api/v1/targets?limit=0&kind=telnet&bogus=1",
        &alice,
        None,
    )
    .await;
    problem(
        &a,
        400,
        "invalid_request",
        &[("query", "limit"), ("query", "kind"), ("query", "bogus")],
    );
    assert_eq!(a.json["errors"].as_array().unwrap().len(), 3, "{a:?}");
    let launch = |body: &str| {
        call(
            &app,
            "POST",
            "/api/v1/launches",
            &alice,
            Some(body.to_owned()),
        )
    };
    problem(
        &launch(r#"{"target":""}"#).await,
        400,
        "invalid_request",
        &[("body", "/target")],
    );
    problem(
        &launch(r#"{"target":"dev-ssh","pad":1}"#).await,
        400,
        "invalid_request",
        &[("body", "/pad")],
    );
    problem(
        &launch(r#"{"target":"dev-ssh","join":"s-x"}"#).await,
        400,
        "invalid_request",
        &[("body", "")],
    );
    problem(
        &launch("nope").await,
        400,
        "invalid_request",
        &[("body", "")],
    );
    problem(&launch("[]").await, 400, "invalid_request", &[("body", "")]);
    // With the page's key the launch is redeemed at once: its answer has the ticket
    // `ticket_redeem` would give, bound to that key, and its code is spent. A key that isn't a
    // P-256 public key is named, and nothing is launched.
    let key = jwk_of(&PopKey::generate());
    let a = launch(&json!({"target": "dev-ssh", "jwk": key}).to_string()).await;
    let launched = ok(&a);
    let mut members: Vec<&str> = launched
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    members.sort_unstable();
    assert_eq!(members, ["code", "expires_at", "ticket"], "{a:?}");
    let ticket = &launched["ticket"];
    assert!(
        ticket["ticket"].as_str().unwrap().starts_with("v4.public."),
        "{a:?}"
    );
    assert!(ticket["url"].as_str().unwrap().ends_with("/swp"), "{a:?}");
    for member in ["edge", "expires_at", "fallback_url", "webtransport"] {
        assert!(ticket.get(member).is_some(), "{member}: {a:?}");
    }
    let spent = json!({"code": launched["code"], "jwk": key}).to_string();
    problem(
        &call(&app, "POST", "/api/v1/tickets", &alice, Some(spent)).await,
        401,
        "unauthenticated",
        &[],
    );
    // Without one, as ever: a code to redeem, and no ticket.
    let a = launch(r#"{"target":"dev-ssh"}"#).await;
    assert!(ok(&a)["ticket"].is_null(), "{a:?}");
    assert_eq!(ok(&a).as_object().unwrap().len(), 3, "{a:?}");
    problem(
        &launch(r#"{"target":"dev-ssh","jwk":{"kty":"RSA"}}"#).await,
        400,
        "invalid_request",
        &[("body", "/jwk")],
    );
    let a = call(
        &app,
        "POST",
        "/api/v1/launches?x=1",
        &alice,
        Some(r#"{"target":"dev-ssh"}"#.into()),
    )
    .await;
    problem(&a, 400, "invalid_request", &[("query", "x")]);
    // A query on an operation that takes none is 400 naming each parameter, for `me` and
    // `target_get` as for the launch (the conventions' filters rule).
    for uri in ["/api/v1/me?x=1", "/api/v1/targets/dev-ssh?x=1"] {
        problem(
            &call(&app, "GET", uri, &alice, None).await,
            400,
            "invalid_request",
            &[("query", "x")],
        );
    }
    // 413: the whole body.
    let big = json!({"target": "dev-ssh", "pad": "a".repeat(5000)}).to_string();
    problem(&launch(&big).await, 413, "invalid_request", &[("body", "")]);
    let redeem = |body: String| call(&app, "POST", "/api/v1/tickets", &base, Some(body));
    let bad_jwk =
        json!({"code": "c-x", "jwk": {"kty": "EC", "crv": "P-384", "x": "AA", "y": "AA"}});
    problem(
        &redeem(bad_jwk.to_string()).await,
        400,
        "invalid_request",
        &[("body", "/jwk")],
    );
    problem(
        &redeem(json!({"jwk": jwk_of(&PopKey::generate())}).to_string()).await,
        400,
        "invalid_request",
        &[("body", "/code")],
    );
    problem(
        &redeem("a".repeat(5000)).await,
        413,
        "invalid_request",
        &[("body", "")],
    );
    // 404, for what the caller may not use.
    problem(
        &call(&app, "GET", "/api/v1/targets/lab-ssh", &alice, None).await,
        404,
        "not_found",
        &[],
    );
    problem(
        &launch(r#"{"target":"lab-ssh"}"#).await,
        404,
        "not_found",
        &[],
    );
    problem(&launch(r#"{"join":"s-none"}"#).await, 404, "not_found", &[]);
    // 503 busy, retryable: too many launches outstanding. Launch codes are the store's,
    // so the cap is filled there in one transaction: one issue at a time is a
    // commit each, minutes for ten thousand.
    let ends_at = salsa_control::store::now() + salsa_control::ticket::LAUNCH_CODE_TTL_S;
    db.run(move |s| {
        s.execute_batch(&format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {}) \
             INSERT INTO held (kind, id, body, ends_at) \
             SELECT 'launch', randomblob(32), x'00', {ends_at} FROM n",
            salsa_control::ticket::MAX_LAUNCHES
        ))
    })
    .await
    .unwrap();
    let full = launches.issue(salsa_control::ticket::Launch {
        principal: salsa_control::Principal::Dev,
        attachment: salsa_control::ticket::Attachment::Open {
            target: "dev-ssh".into(),
        },
        login: None,
        unlisted: false,
    });
    assert!(full.is_err(), "the cap is reached");
    problem(&launch(r#"{"target":"dev-ssh"}"#).await, 503, "busy", &[]);
    // The agent API keeps its envelope, and so does an unknown path.
    envelope(
        &call(&app, "GET", "/api/v1/sessions", &base, None).await,
        401,
        "unauthenticated",
    );
    envelope(
        &call(&app, "GET", "/api/v1/nowhere", &base, None).await,
        401,
        "unauthenticated",
    );
}

#[tokio::test]
async fn a_browser_session_reaches_only_the_operations_that_name_it() {
    let (state, _root, _) = login_state().await;
    let (cookie, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let app = crate::http::router(state);
    let so = with(
        &h(&[("host", LOGIN_HOST), SO]),
        std::slice::from_ref(&cookie),
    );
    let none = with(
        &h(&[("host", LOGIN_HOST), ("sec-fetch-site", "none")]),
        std::slice::from_ref(&cookie),
    );
    let missing = with(&h(&[("host", LOGIN_HOST)]), std::slice::from_ref(&cookie));
    let cross = with(
        &h(&[("host", LOGIN_HOST), ("sec-fetch-site", "same-site")]),
        std::slice::from_ref(&cookie),
    );
    // The cookie from a same-origin page reaches the four session operations as alice.
    assert_eq!(
        ok(&call(&app, "GET", "/api/v1/me", &so, None).await)["id"],
        alice_id.as_str()
    );
    let list = call(&app, "GET", "/api/v1/targets", &so, None).await;
    assert_eq!(
        ok(&list)["items"],
        json!([
            {"name": "dev-ssh", "kind": "ssh", "host": "127.0.0.1", "group": null},
            {"name": "ops-vnc", "kind": "vnc", "host": "127.0.0.1", "group": null}
        ])
    );
    ok(&call(&app, "GET", "/api/v1/targets/dev-ssh", &so, None).await);
    let launch = Some(r#"{"target":"dev-ssh"}"#.to_owned());
    ok(&call(&app, "POST", "/api/v1/launches", &so, launch.clone()).await);
    // A GET also from a typed URL (none); a POST only from a page; missing is cross-site.
    ok(&call(&app, "GET", "/api/v1/me", &none, None).await);
    problem(
        &call(&app, "POST", "/api/v1/launches", &none, launch.clone()).await,
        403,
        "forbidden",
        &[],
    );
    for headers in [&missing, &cross] {
        problem(
            &call(&app, "GET", "/api/v1/me", headers, None).await,
            403,
            "forbidden",
            &[],
        );
        problem(
            &call(&app, "POST", "/api/v1/launches", headers, launch.clone()).await,
            403,
            "forbidden",
            &[],
        );
    }
    // A cookie that names no live session.
    let stale = h(&[
        ("host", LOGIN_HOST),
        SO,
        ("cookie", "__Host-salsa_session=nope"),
    ]);
    problem(
        &call(&app, "GET", "/api/v1/me", &stale, None).await,
        401,
        "unauthenticated",
        &[],
    );
    // The cookie on an agent operation is 401, the envelope's.
    let a = call(&app, "GET", "/api/v1/sessions", &so, None).await;
    envelope(&a, 401, "unauthenticated");
    let a = call(
        &app,
        "POST",
        "/api/v1/sessions",
        &so,
        Some(r#"{"target":"dev-ssh"}"#.into()),
    )
    .await;
    envelope(&a, 401, "unauthenticated");
    // An Authorization header never falls back to the cookie.
    let bearer = with(&so, &h(&[("authorization", "Bearer x")]));
    let a = call(&app, "GET", "/api/v1/me", &bearer, None).await;
    problem(&a, 401, "unauthenticated", &[]);
    assert!(a.www.is_some(), "a DPoP challenge: {a:?}");
    let dpop_x = with(&so, &h(&[("authorization", "DPoP x")]));
    problem(
        &call(&app, "POST", "/api/v1/launches", &dpop_x, launch.clone()).await,
        401,
        "unauthenticated",
        &[],
    );
    problem(
        &call(&app, "GET", "/api/v1/targets", &dpop_x, None).await,
        401,
        "unauthenticated",
        &[],
    );

    // --dev: no credentials is the dev user for the session operations, and 401 for the agent
    // ones; a foreign Origin is 403.
    let (state, _dir, agent) = dev_state(&[]).await;
    let app = crate::http::router(state);
    let plain = h(&[("host", DEV_HOST)]);
    let me = call(&app, "GET", "/api/v1/me", &plain, None).await;
    assert_eq!(ok(&me)["method"], "dev");
    ok(&call(&app, "GET", "/api/v1/targets", &plain, None).await);
    ok(&call(&app, "GET", "/api/v1/targets/dev-vnc", &plain, None).await);
    ok(&call(&app, "POST", "/api/v1/launches", &plain, launch.clone()).await);
    envelope(
        &call(&app, "GET", "/api/v1/sessions", &plain, None).await,
        401,
        "unauthenticated",
    );
    envelope(
        &call(
            &app,
            "POST",
            "/api/v1/embed/tickets",
            &plain,
            Some("{}".into()),
        )
        .await,
        401,
        "unauthenticated",
    );
    let foreign = h(&[("host", DEV_HOST), ("origin", "https://evil.example")]);
    problem(
        &call(&app, "GET", "/api/v1/me", &foreign, None).await,
        403,
        "forbidden",
        &[],
    );
    let same = h(&[("host", DEV_HOST), ("origin", "https://127.0.0.1:8443")]);
    ok(&call(&app, "GET", "/api/v1/me", &same, None).await);
    // The dev principal by DPoP is an agent: its token reaches the agent operations too, and
    // never launch_create.
    let headers = dpop(&agent, "GET", DEV_HOST, "/api/v1/sessions");
    ok(&call(&app, "GET", "/api/v1/sessions", &headers, None).await);
    let headers = dpop(&agent, "POST", DEV_HOST, "/api/v1/launches");
    problem(
        &call(&app, "POST", "/api/v1/launches", &headers, launch).await,
        401,
        "unauthenticated",
        &[],
    );
}

#[tokio::test]
async fn me_describes_the_caller() {
    let (state, _root, sp) = login_state().await;
    let (cookie, alice_id) = signed_in(&state, "alice", &["ops", "lab"]).await;
    let agent = TestAgent::new(&state, &sp);
    let app = crate::http::router(state);
    // A login session.
    let so = with(&h(&[("host", LOGIN_HOST), SO]), &[cookie]);
    let me = call(&app, "GET", "/api/v1/me", &so, None).await;
    let me = ok(&me);
    assert!(alice_id.starts_with("u-"));
    assert_eq!(me["id"], alice_id.as_str());
    assert_eq!(me["kind"], "user");
    assert_eq!(me["name"], "alice name");
    assert_eq!(me["email"], "alice@example.test");
    assert_eq!(me["roles"], json!(["lab", "ops"]));
    assert_eq!(me["method"], "oidc");
    assert!(
        me["expires_at"].as_str().is_some_and(|t| t.ends_with('Z')),
        "{me}"
    );
    // This server names no [admin] roles. Nor is she an auditor.
    assert_eq!(me["admin"], false);
    assert_eq!(me["auditor"], false);
    // Admin roles: nor a sysadmin.
    assert_eq!(me["sysadmin"], false);
    assert_eq!(me.as_object().unwrap().len(), 10);
    // A service principal.
    let me = call(
        &app,
        "GET",
        "/api/v1/me",
        &dpop(&agent, "GET", LOGIN_HOST, "/api/v1/me"),
        None,
    )
    .await;
    assert_eq!(
        ok(&me),
        &json!({"id": sp, "kind": "service", "name": "ci", "email": null, "roles": ["lab", "ops"],
                "method": "dpop", "expires_at": null, "admin": false, "auditor": false,
                "sysadmin": false})
    );
    // --dev's browser, and its principal by DPoP.
    let (state, _dir, agent) = dev_state(&[]).await;
    let app = crate::http::router(state);
    let me = call(&app, "GET", "/api/v1/me", &h(&[("host", DEV_HOST)]), None).await;
    assert_eq!(
        ok(&me),
        &json!({"id": "dev", "kind": "dev", "name": "dev", "email": null, "roles": [],
                "method": "dev", "expires_at": null, "admin": true, "auditor": true,
                "sysadmin": false})
    );
    let me = call(
        &app,
        "GET",
        "/api/v1/me",
        &dpop(&agent, "GET", DEV_HOST, "/api/v1/me"),
        None,
    )
    .await;
    assert_eq!(
        ok(&me),
        &json!({"id": "dev", "kind": "dev", "name": "dev", "email": null, "roles": [],
                "method": "dpop", "expires_at": null, "admin": true, "auditor": true,
                "sysadmin": false})
    );
}

#[tokio::test]
async fn target_list_filters_and_pages_with_a_cursor() {
    let extra: Vec<String> = (0..12).map(|i| format!("box-{i:02}")).collect();
    let (state, _dir, _) = dev_state(&extra).await;
    let app = crate::http::router(state);
    let plain = h(&[("host", DEV_HOST)]);
    let get = |q: String| {
        let app = app.clone();
        let plain = plain.clone();
        async move { call(&app, "GET", &format!("/api/v1/targets{q}"), &plain, None).await }
    };
    let names = |v: &Value| -> Vec<String> {
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let mut every: Vec<String> = extra.clone();
    every.extend(["dev-ssh".to_owned(), "dev-vnc".to_owned()]);
    every.sort();
    // The default page holds them all; limit's bounds.
    let all = get(String::new()).await;
    assert_eq!(names(ok(&all)), every);
    assert_eq!(all.json["next_cursor"], Value::Null);
    ok(&get("?limit=1".into()).await);
    ok(&get("?limit=200".into()).await);
    for bad in [
        "?limit=0",
        "?limit=201",
        "?limit=-1",
        "?limit=1.5",
        "?limit=",
        "?limit=%2B2",
    ] {
        problem(
            &get(bad.into()).await,
            400,
            "invalid_request",
            &[("query", "limit")],
        );
    }
    // Following next_cursor from limit=2 yields each usable target once, in name order.
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..20 {
        let q = match &cursor {
            Some(c) => format!("?limit=2&cursor={c}"),
            None => "?limit=2".to_owned(),
        };
        let page = get(q).await;
        let page = ok(&page).clone();
        let got = names(&page);
        assert!(got.len() <= 2);
        seen.extend(got);
        match page["next_cursor"].as_str() {
            Some(c) => {
                assert!(c.len() <= 512);
                cursor = Some(c.to_owned());
            }
            None => break,
        }
    }
    assert_eq!(seen, every);
    // q (ASCII case-insensitive) and kind, alone and together.
    assert_eq!(names(ok(&get("?q=BOX-0".into()).await)).len(), 10);
    assert_eq!(names(ok(&get("?kind=vnc".into()).await)), ["dev-vnc"]);
    assert_eq!(names(ok(&get("?q=dev&kind=ssh".into()).await)), ["dev-ssh"]);
    assert!(names(ok(&get("?q=zzz".into()).await)).is_empty());
    for bad in ["?q=", &format!("?q={}", "a".repeat(129))] {
        problem(
            &get(bad.to_string()).await,
            400,
            "invalid_request",
            &[("query", "q")],
        );
    }
    problem(
        &get("?kind=telnet".into()).await,
        400,
        "invalid_request",
        &[("query", "kind")],
    );
    // A cursor with another q or kind, an unknown or repeated parameter, a cursor not ours.
    let first = get("?q=box&limit=2".into()).await;
    let c = ok(&first)["next_cursor"].as_str().unwrap().to_owned();
    ok(&get(format!("?q=box&limit=2&cursor={c}")).await);
    ok(&get(format!("?limit=5&q=box&cursor={c}")).await);
    for bad in [
        format!("?q=bo&cursor={c}"),
        format!("?cursor={c}"),
        format!("?q=box&kind=ssh&cursor={c}"),
        "?cursor=garbage".to_owned(),
        format!("?cursor={}", "A".repeat(513)),
    ] {
        problem(
            &get(bad).await,
            400,
            "invalid_request",
            &[("query", "cursor")],
        );
    }
    problem(
        &get("?bogus=1".into()).await,
        400,
        "invalid_request",
        &[("query", "bogus")],
    );
    problem(
        &get("?q=a&q=b".into()).await,
        400,
        "invalid_request",
        &[("query", "q")],
    );
}

#[tokio::test]
async fn target_get_hides_what_the_caller_may_not_use() {
    let (state, _root, _) = login_state().await;
    let (cookie, _) = signed_in(&state, "alice", &["ops"]).await;
    let app = crate::http::router(state);
    let so = with(&h(&[("host", LOGIN_HOST), SO]), &[cookie]);
    assert_eq!(
        ok(&call(&app, "GET", "/api/v1/targets/ops-vnc", &so, None).await),
        &json!({"name": "ops-vnc", "kind": "vnc", "files": "both"})
    );
    // An ssh target says its file transfers; a desktop moves none.
    assert_eq!(
        ok(&call(&app, "GET", "/api/v1/targets/dev-ssh", &so, None).await),
        &json!({"name": "dev-ssh", "kind": "ssh", "files": "both"})
    );
    let other = call(&app, "GET", "/api/v1/targets/lab-ssh", &so, None).await;
    let unknown = call(&app, "GET", "/api/v1/targets/no-such-target", &so, None).await;
    problem(&other, 404, "not_found", &[]);
    problem(&unknown, 404, "not_found", &[]);
    // Alike, but for the name.
    assert_eq!(
        other.json["detail"]
            .as_str()
            .unwrap()
            .replace("lab-ssh", "X"),
        unknown.json["detail"]
            .as_str()
            .unwrap()
            .replace("no-such-target", "X")
    );
    let long = format!("/api/v1/targets/{}", "a".repeat(129));
    problem(
        &call(&app, "GET", &long, &so, None).await,
        404,
        "not_found",
        &[],
    );
    // A name percent-encoded in the path.
    ok(&call(&app, "GET", "/api/v1/targets/ops%2Dvnc", &so, None).await);
    problem(
        &call(&app, "GET", "/api/v1/targets/ops%zz", &so, None).await,
        404,
        "not_found",
        &[],
    );
}

#[tokio::test]
async fn a_launch_and_its_redeem_hand_off_a_ticket() {
    let (state, _root, _) = login_state().await;
    let (cookie, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    // A session of alice's, for a join and a resume.
    let _rx = crate::hub::Hub::register_embed(&state.sessions, SESSION, &alice_id, None);
    let edge = state.tickets.edge().to_owned();
    let app = crate::http::router(state);
    let so = with(&h(&[("host", LOGIN_HOST), SO]), &[cookie]);
    let redeem_headers = h(&[("host", LOGIN_HOST), SO]);
    let key = PopKey::generate();
    for (body, act) in [
        (json!({"target": "dev-ssh"}), "open"),
        (json!({"join": SESSION}), "join"),
        (json!({"resume": SESSION, "viewer": "v-1"}), "resume"),
    ] {
        let launched = call(
            &app,
            "POST",
            "/api/v1/launches",
            &so,
            Some(body.to_string()),
        )
        .await;
        let launched = ok(&launched).clone();
        // A code to redeem, when it ends, and no ticket: the launch gave no key.
        assert_eq!(launched.as_object().unwrap().len(), 3, "{launched}");
        assert!(launched["ticket"].is_null(), "{launched}");
        assert!(launched["expires_at"].as_str().is_some());
        let code = launched["code"].as_str().unwrap().to_owned();
        let redeem = json!({"code": code, "jwk": jwk_of(&key)}).to_string();
        // A bad JWK is 400 and spends nothing.
        let bad = json!({"code": code, "jwk": {"kty": "EC", "crv": "P-256", "x": "AA", "y": "AA"}});
        problem(
            &call(
                &app,
                "POST",
                "/api/v1/tickets",
                &redeem_headers,
                Some(bad.to_string()),
            )
            .await,
            400,
            "invalid_request",
            &[("body", "/jwk")],
        );
        // The redeem takes no cookie: the code is the credential.
        let ticket = call(
            &app,
            "POST",
            "/api/v1/tickets",
            &redeem_headers,
            Some(redeem.clone()),
        )
        .await;
        let ticket = ok(&ticket).clone();
        let mut keys: Vec<&str> = ticket
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "edge",
                "expires_at",
                "fallback_url",
                "ticket",
                "url",
                "webtransport"
            ]
        );
        assert_eq!(ticket["url"], "wss://localhost:8444/swp");
        assert_eq!(ticket["edge"], edge.as_str());
        assert_eq!(ticket["webtransport"], Value::Null);
        let claims = claims_unverified(ticket["ticket"].as_str().unwrap());
        assert_eq!(claims["sub"], alice_id.as_str());
        assert_eq!(claims["act"], act);
        assert_eq!(claims["cnf"]["jwk"], jwk_of(&key));
        assert!(claims.get("embed").is_none());
        match act {
            "open" => assert_eq!(claims["target"], "dev-ssh"),
            "join" => assert_eq!(claims["sid"], SESSION),
            _ => {
                assert_eq!(claims["sid"], SESSION);
                assert_eq!(claims["vid"], "v-1");
            }
        }
        // A code redeemed twice is 401.
        problem(
            &call(
                &app,
                "POST",
                "/api/v1/tickets",
                &redeem_headers,
                Some(redeem),
            )
            .await,
            401,
            "unauthenticated",
            &[],
        );
    }
    // An Authorization header on the redeem is 401, whatever it is.
    let launched = call(
        &app,
        "POST",
        "/api/v1/launches",
        &so,
        Some(r#"{"target":"dev-ssh"}"#.into()),
    )
    .await;
    let code = ok(&launched)["code"].as_str().unwrap().to_owned();
    let redeem = json!({"code": code, "jwk": jwk_of(&key)}).to_string();
    let bearer = with(&redeem_headers, &h(&[("authorization", "Bearer x")]));
    problem(
        &call(
            &app,
            "POST",
            "/api/v1/tickets",
            &bearer,
            Some(redeem.clone()),
        )
        .await,
        401,
        "unauthenticated",
        &[],
    );
    // ...and spent nothing: the code still redeems.
    ok(&call(
        &app,
        "POST",
        "/api/v1/tickets",
        &redeem_headers,
        Some(redeem),
    )
    .await);

    // --dev: the URL is where the browser reached the server.
    let (state, _dir, _) = dev_state(&[]).await;
    let app = crate::http::router(state);
    let plain = h(&[("host", DEV_HOST)]);
    let launched = call(
        &app,
        "POST",
        "/api/v1/launches",
        &plain,
        Some(r#"{"target":"dev-vnc"}"#.into()),
    )
    .await;
    let code = ok(&launched)["code"].as_str().unwrap().to_owned();
    let redeem = json!({"code": code, "jwk": jwk_of(&key)}).to_string();
    let ticket = call(&app, "POST", "/api/v1/tickets", &plain, Some(redeem)).await;
    assert_eq!(ok(&ticket)["url"], "wss://127.0.0.1:8443/swp");
    let claims = claims_unverified(ticket.json["ticket"].as_str().unwrap());
    assert_eq!(claims["sub"], "dev");
    assert_eq!(claims["target"], "dev-vnc");
}

/// Each status a code answers with has its own reason phrase as the problem's title: a 409 (the
/// lease's watcher that doesn't watch) once read "Internal Server Error".
#[test]
fn every_status_a_code_answers_has_its_own_title() {
    for (status, phrase) in [
        (400, "Bad Request"),
        (401, "Unauthorized"),
        (403, "Forbidden"),
        (404, "Not Found"),
        (409, "Conflict"),
        (410, "Gone"),
        (412, "Precondition Failed"),
        (413, "Content Too Large"),
        (428, "Precondition Required"),
        (429, "Too Many Requests"),
        (500, "Internal Server Error"),
        (502, "Bad Gateway"),
        (503, "Service Unavailable"),
    ] {
        let status = StatusCode::from_u16(status).expect("a status");
        assert_eq!(super::title(status), phrase, "{status}");
    }
}

/// `recent_target_list` answers the targets the caller opened last, from the
/// audit log's `session.opened` (a person's own terminal and desktop sessions), newest first, each
/// once, and only those the caller may use now.
#[tokio::test]
async fn recent_targets_are_the_callers_own_that_it_may_use() {
    let (state, _root, ci) = login_state().await;
    let (alice_cookie, alice) = signed_in(&state, "alice", &["ops"]).await;
    let (bob_cookie, bob) = signed_in(&state, "bob", &["ops", "lab"]).await;
    let ci_agent = TestAgent::new(&state, &ci);
    let open = |actor: &str, kind: &'static str, target: &str, at: i64| {
        let (actor, target) = (actor.to_owned(), target.to_owned());
        let state = state.clone();
        async move {
            let event = salsa_control::audit::Event::SessionOpened {
                kind,
                target,
                ssh_user: "u".into(),
                handle: None,
                user: None,
            };
            state
                .db
                .run(move |s| s.audit_append(&actor, "s-0", &event, at))
                .await
                .unwrap();
        }
    };
    let day = 1_795_000_000;
    open(&alice, "terminal", "dev-ssh", day).await;
    open(&alice, "terminal", "lab-ssh", day + 1).await;
    open(&alice, "desktop", "ops-vnc", day + 2).await;
    open(&alice, "agent", "ops-vnc", day + 3).await;
    open(&bob, "terminal", "lab-ssh", day + 4).await;
    open(&alice, "terminal", "dev-ssh", day + 5).await;
    open(&alice, "terminal", "gone-ssh", day + 6).await;
    let app = crate::http::router(state.clone());
    let base = h(&[("host", LOGIN_HOST), SO]);
    let alice_h = with(&base, &[alice_cookie]);
    const R: &str = "/api/v1/me/recent-targets";
    // Newest first, each once at its newest open; lab-ssh (not alice's to use), gone-ssh (no such
    // target), an agent's session and bob's aren't there.
    let a = call(&app, "GET", R, &alice_h, None).await;
    assert_eq!(
        ok(&a),
        &json!({"items": [
            {"name": "dev-ssh", "kind": "ssh", "host": "127.0.0.1", "opened_at": rfc3339(day + 5),
             "group": null},
            {"name": "ops-vnc", "kind": "vnc", "host": "127.0.0.1", "opened_at": rfc3339(day + 2),
             "group": null},
        ]})
    );
    let a = call(&app, "GET", &format!("{R}?limit=1"), &alice_h, None).await;
    assert_eq!(ok(&a)["items"].as_array().unwrap().len(), 1);
    // Granted lab, alice sees lab-ssh again, at its own open.
    state
        .db
        .run(|s| {
            s.grant_roles(
                "alice@example.test",
                &["ops".to_owned(), "lab".to_owned()],
                1,
            )
        })
        .await
        .unwrap();
    let a = call(&app, "GET", R, &alice_h, None).await;
    let names: Vec<&str> = ok(&a)["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["dev-ssh", "ops-vnc", "lab-ssh"]);
    // bob's are his own.
    let a = call(&app, "GET", R, &with(&base, &[bob_cookie]), None).await;
    assert_eq!(ok(&a)["items"][0]["name"], "lab-ssh");
    assert_eq!(ok(&a)["items"].as_array().unwrap().len(), 1);
    // The query's rules.
    for (query, name) in [
        ("?limit=0", "limit"),
        ("?limit=51", "limit"),
        ("?limit=+1", "limit"),
        ("?limit=x", "limit"),
        ("?limit=1&limit=2", "limit"),
        ("?q=dev", "q"),
    ] {
        let a = call(&app, "GET", &format!("{R}{query}"), &alice_h, None).await;
        problem(&a, 400, "invalid_request", &[("query", name)]);
    }
    ok(&call(&app, "GET", &format!("{R}?limit=50"), &alice_h, None).await);
    // The session scheme alone: a DPoP token is 401, and no cookie is 401.
    let a = call(&app, "GET", R, &dpop(&ci_agent, "GET", LOGIN_HOST, R), None).await;
    problem(&a, 401, "unauthenticated", &[]);
    problem(
        &call(&app, "GET", R, &base, None).await,
        401,
        "unauthenticated",
        &[],
    );
}
