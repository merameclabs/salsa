//! The app's consent page's two operations through the router:
//! `authorization_request_get` and
//! `authorization_request_decide` under `/api/v1/me/`, as the app calls them.

use axum::Router;
use axum::http::StatusCode;
use serde_json::{Value, json};

use super::hosted_tests::{authorize, client, consent_api, query, request_id, user};
use super::tests::{Answer, LOGIN_HOST, login_state, send};

const HB: &str = "https://app-b.example/cb";
const LOOP: &str = "http://127.0.0.1:43210/callback";

/// The app's call as the user with session `token`: `GET`, or `POST` with `body`.
async fn me(app: &Router, token: &str, uri: &str, body: Option<&str>) -> Answer {
    let cookie = format!("__Host-salsa_session={token}");
    let h = [
        ("host", LOGIN_HOST),
        ("sec-fetch-site", "same-origin"),
        ("cookie", cookie.as_str()),
        ("content-type", "application/json"),
    ];
    match body {
        None => send(app, "GET", uri, &h, b"").await,
        Some(body) => send(app, "POST", uri, &h, body.as_bytes()).await,
    }
}

fn path(id: &str) -> String {
    format!("/api/v1/me/authorization-requests/{id}")
}

/// A problem's status and code, and the pointers its `errors` name.
fn problem(a: &Answer, status: StatusCode, code: &str, pointers: &[&str]) {
    assert_eq!(a.status, status, "{}", a.body);
    let ctype = a.headers["content-type"].to_str().unwrap();
    assert!(ctype.starts_with("application/problem+json"), "{ctype}");
    let j = a.json();
    assert_eq!(j["code"], code, "{j}");
    let named: Vec<&str> = j["errors"]
        .as_array()
        .map(|errors| errors.iter().map(|e| e["name"].as_str().unwrap()).collect())
        .unwrap_or_default();
    assert_eq!(named, pointers, "{j}");
}

/// A location's query parameter `name`.
fn param(location: &str, name: &str) -> Option<String> {
    url::Url::parse(location)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
}

#[tokio::test]
async fn the_app_reads_and_decides_an_authorization_request() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _, _) = login_state(dir.path()).await;
    let (alice, _) = user(&state, "alice", &["ops", "lab"]).await;
    let (bob, _) = user(&state, "bob", &["lab"]).await;
    client(&state, "app-b", "App B", &[HB]).await;
    client(&state, "app-a", "App A", &["http://127.0.0.1/callback"]).await;
    let app = crate::http::router(state.clone());

    // /oauth/authorize sends the browser to the app's page.
    let held = authorize(&app, &query("app-b", HB, &[])).await;
    assert_eq!(
        held.headers["location"].to_str().unwrap(),
        format!("/app/consent/{}", request_id(&held))
    );
    let id = request_id(&held);

    // The API's steps, then a query, then the caller, then the request.
    let a = me(&app, &alice, &format!("{}?x=1", path(&id)), None).await;
    problem(&a, StatusCode::BAD_REQUEST, "invalid_request", &["x"]);
    let a = me(&app, "AAAA", &path(&id), None).await;
    problem(&a, StatusCode::UNAUTHORIZED, "unauthenticated", &[]);
    let a = me(&app, &alice, &path(&"A".repeat(43)), None).await;
    problem(&a, StatusCode::NOT_FOUND, "not_found", &[]);

    // The consent answer, as the old page's.
    let a = me(&app, &alice, &path(&id), None).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    let answer = a.json();
    assert_eq!(answer["state"], "consent");
    assert_eq!(answer["client"]["client_id"], "app-b");
    assert_eq!(answer["client"]["name"], "App B");
    assert_eq!(answer["client"]["kind"], "registered");
    assert_eq!(answer["client"]["redirect_host"], "app-b.example");
    assert_eq!(answer["client"]["loopback"], false);
    assert_eq!(answer["targets"], json!(["lab-box", "ops-box"]));
    assert_eq!(answer["user"]["email"], "alice@example.test");
    // Read again, by either route, it answers the same; another person's is 404.
    assert_eq!(me(&app, &alice, &path(&id), None).await.json(), answer);
    assert_eq!(consent_api(&app, &alice, &id, None).await.json(), answer);
    let a = me(&app, &bob, &path(&id), None).await;
    problem(&a, StatusCode::NOT_FOUND, "not_found", &[]);
    let a = me(&app, &bob, &path(&id), Some(r#"{"decision": "allow"}"#)).await;
    problem(&a, StatusCode::NOT_FOUND, "not_found", &[]);

    // Each refused decision names its members, and the request still waits.
    for (raw, pointers) in [
        ("[]", vec![""]),
        (r#"{"x": 1}"#, vec!["/x", "/decision"]),
        (r#"{"decision": "maybe"}"#, vec!["/decision"]),
        (r#"{"decision": "allow", "targets": []}"#, vec!["/targets"]),
        (
            r#"{"decision": "allow", "targets": ["ops-box", "ops-box"]}"#,
            vec!["/targets"],
        ),
        (
            r#"{"decision": "deny", "targets": ["ops-box"]}"#,
            vec!["/targets"],
        ),
        (
            r#"{"decision": "allow", "targets": ["nope-box"]}"#,
            vec!["/targets"],
        ),
    ] {
        let a = me(&app, &alice, &path(&id), Some(raw)).await;
        problem(&a, StatusCode::BAD_REQUEST, "invalid_request", &pointers);
        assert_eq!(
            me(&app, &alice, &path(&id), None).await.json(),
            answer,
            "{raw}"
        );
    }
    let big = format!(r#"{{"decision": "allow", "x": "{}"}}"#, "a".repeat(5000));
    let a = me(&app, &alice, &path(&id), Some(&big)).await;
    problem(&a, StatusCode::PAYLOAD_TOO_LARGE, "invalid_request", &[""]);

    // Allowed, narrowed to ops-box: a code for the client, then the request is gone.
    let a = me(
        &app,
        &alice,
        &path(&id),
        Some(r#"{"decision": "allow", "targets": ["ops-box"]}"#),
    )
    .await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    let location = a.json()["location"].as_str().unwrap().to_owned();
    assert!(location.starts_with(&format!("{HB}?code=")), "{location}");
    assert_eq!(param(&location, "state").as_deref(), Some("st4te"));
    let a = me(&app, &alice, &path(&id), None).await;
    problem(&a, StatusCode::NOT_FOUND, "not_found", &[]);
    let alice_grants = me(&app, &alice, "/api/v1/me/apps", None).await.json()["items"].clone();
    assert_eq!(alice_grants[0]["client_id"], "app-b");
    assert_eq!(alice_grants[0]["targets"], json!(["ops-box"]));

    // A remembered consent: redirect at once, with a code.
    let id = request_id(&authorize(&app, &query("app-b", HB, &[])).await);
    let a = me(&app, &alice, &path(&id), None).await;
    assert_eq!(a.json()["state"], "redirect", "{}", a.body);
    let location = a.json()["location"].as_str().unwrap().to_owned();
    assert!(param(&location, "code").is_some(), "{location}");

    // Denied: access_denied for the client.
    let id = request_id(&authorize(&app, &query("app-b", HB, &[])).await);
    assert_eq!(
        me(&app, &bob, &path(&id), None).await.json()["state"],
        "consent"
    );
    let a = me(&app, &bob, &path(&id), Some(r#"{"decision": "deny"}"#)).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    let location = a.json()["location"].as_str().unwrap().to_owned();
    assert_eq!(param(&location, "error").as_deref(), Some("access_denied"));
    assert_eq!(param(&location, "code"), None);

    // A loopback redirect: its warning, and never remembered.
    let id = request_id(&authorize(&app, &query("app-a", LOOP, &[])).await);
    let a = me(&app, &alice, &path(&id), None).await;
    assert_eq!(a.json()["client"]["loopback"], true, "{}", a.body);
    assert_eq!(a.json()["assurance"], "loopback");

    // The client's refusal is a state of its own, and ends the request.
    let id = request_id(&authorize(&app, &query("nosuch", HB, &[])).await);
    let a = me(&app, &alice, &path(&id), None).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    assert_eq!(
        a.json(),
        json!({
            "state": "refused",
            "code": "invalid_client",
            "detail": "the app's client_id can't be used (unknown): no app is registered as nosuch",
        })
    );
    let a = me(&app, &alice, &path(&id), None).await;
    problem(&a, StatusCode::NOT_FOUND, "not_found", &[]);
    let id = request_id(&authorize(&app, &query("app-b", "https://evil.example/cb", &[])).await);
    let a = me(&app, &alice, &path(&id), None).await;
    assert_eq!(a.json()["state"], "refused");
    assert_eq!(a.json()["code"], "invalid_redirect_uri");

    // An error for the client redirects, as the old page's.
    let id = request_id(
        &authorize(
            &app,
            &query("app-b", HB, &[("code_challenge_method", Some("plain"))]),
        )
        .await,
    );
    let a = me(&app, &bob, &path(&id), None).await;
    assert_eq!(a.json()["state"], "redirect");
    let location = a.json()["location"].as_str().unwrap().to_owned();
    assert_eq!(
        param(&location, "error").as_deref(),
        Some("invalid_request")
    );
}

#[tokio::test]
async fn a_request_read_on_one_page_is_decided_on_the_other() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _, _) = login_state(dir.path()).await;
    let (alice, _) = user(&state, "alice", &["ops"]).await;
    client(&state, "app-b", "App B", &[HB]).await;
    let app = crate::http::router(state.clone());

    // The old page's consent API is gone: the two pages are two of
    // the app's, each calling the contract (`consent_api` is the same call as `me`). Read on one,
    // decided on the other; the first then finds it decided, to a read and to a decision.
    let id = request_id(&authorize(&app, &query("app-b", HB, &[])).await);
    assert_eq!(
        consent_api(&app, &alice, &id, None).await.json()["state"],
        "consent"
    );
    let a = me(&app, &alice, &path(&id), Some(r#"{"decision": "allow"}"#)).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    let again = consent_api(&app, &alice, &id, None).await;
    problem(&again, StatusCode::NOT_FOUND, "not_found", &[]);
    let again = consent_api(&app, &alice, &id, Some(r#"{"decision": "allow"}"#)).await;
    problem(&again, StatusCode::NOT_FOUND, "not_found", &[]);
    for (method, uri) in [
        ("GET", format!("/api/oauth/requests/{id}")),
        ("POST", format!("/api/oauth/requests/{id}")),
    ] {
        let cookie = format!("__Host-salsa_session={alice}");
        let h = [
            ("host", LOGIN_HOST),
            ("sec-fetch-site", "same-origin"),
            ("cookie", cookie.as_str()),
        ];
        let old = send(&app, method, &uri, &h, br#"{"decision": "allow"}"#).await;
        assert_eq!(
            old.status,
            StatusCode::NOT_FOUND,
            "{method} {uri}: {}",
            old.body
        );
    }

    // A decision before any read is 404: the request isn't bound to anyone yet.
    let id =
        request_id(&authorize(&app, &query("app-b", HB, &[("prompt", Some("consent"))])).await);
    let a = me(&app, &alice, &path(&id), Some(r#"{"decision": "deny"}"#)).await;
    problem(&a, StatusCode::NOT_FOUND, "not_found", &[]);
    // The other page's decision on this one's read.
    assert_eq!(
        me(&app, &alice, &path(&id), None).await.json()["state"],
        "consent"
    );
    let a = consent_api(&app, &alice, &id, Some(r#"{"decision": "deny"}"#)).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    let location: Value = a.json()["location"].clone();
    assert_eq!(
        param(location.as_str().unwrap(), "error").as_deref(),
        Some("access_denied")
    );
}
