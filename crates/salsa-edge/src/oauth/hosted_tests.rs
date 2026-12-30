//! The MCP authorization server in process: `/oauth/authorize` and the consent API, the
//! token endpoint's grants, client tokens at `/mcp`, and the bounded CIMD fetch.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::Router;
use axum::http::StatusCode;
use salsa_control::oidc::pkce_challenge;
use serde_json::{Value, json};

use super::tests::{Answer, LOGIN_HOST, dev_state, login_state, now, send, token_for};
use crate::AppState;

const PUBLIC: &str = "https://localhost:8444";
const RES: &str = "https://localhost:8444/mcp";
const ISS_Q: &str = "https%3A%2F%2Flocalhost%3A8444";
const LOOP: &str = "http://127.0.0.1:43210/callback";
const HB: &str = "https://app-b.example/cb";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

/// A signed-in user `sub` (`sub@example.test`) with `roles`: their session token and id.
pub(super) async fn user(state: &AppState, sub: &str, roles: &[&str]) -> (String, String) {
    let sub = sub.to_owned();
    let roles: Vec<String> = roles.iter().map(|r| (*r).to_owned()).collect();
    state
        .db
        .run(move |s| {
            let email = format!("{sub}@example.test");
            for role in &roles {
                s.grant(&email, role, now())?;
            }
            let user = s.upsert_user(
                &salsa_control::users::Identity {
                    issuer: "https://127.0.0.1:9/dex".into(),
                    subject: sub.clone(),
                    email: Some(email),
                    email_verified: true,
                    name: None,
                },
                now(),
            )?;
            let token =
                s.create_session(&user, salsa_control::sessions::Method::Oidc, 3600, now())?;
            Ok((token.expose().to_owned(), user))
        })
        .await
        .unwrap()
}

/// Registers the client `name` with `redirect_uris`: its `mc-…` id.
pub(super) async fn client(
    state: &AppState,
    name: &str,
    display: &str,
    redirect_uris: &[&str],
) -> String {
    let (name, display) = (name.to_owned(), display.to_owned());
    let uris: Vec<String> = redirect_uris.iter().map(|r| (*r).to_owned()).collect();
    state
        .db
        .run(move |s| Ok(s.add_client(&name, &display, &uris, now())?))
        .await
        .unwrap()
}

/// `GET /oauth/authorize?QUERY`, as a client's link: cross-site, with a cookie it never reads.
pub(super) async fn authorize(app: &Router, query: &str) -> Answer {
    let uri = format!("/oauth/authorize?{query}");
    send(
        app,
        "GET",
        &uri,
        &[
            ("host", LOGIN_HOST),
            ("sec-fetch-site", "cross-site"),
            ("cookie", "__Host-salsa_session=AAAA"),
        ],
        b"",
    )
    .await
}

/// A request's query: the defaults, with `changes` (a `None` value leaves one out).
pub(super) fn query(
    client_id: &str,
    redirect_uri: &str,
    changes: &[(&str, Option<&str>)],
) -> String {
    let challenge = pkce_challenge(VERIFIER);
    let mut params: Vec<(&str, String)> = vec![
        ("response_type", "code".into()),
        ("client_id", client_id.into()),
        ("redirect_uri", redirect_uri.into()),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256".into()),
        ("state", "st4te".into()),
        ("scope", "mcp offline_access".into()),
        ("resource", RES.into()),
    ];
    for (name, value) in changes {
        params.retain(|(n, _)| n != name);
        if let Some(v) = value {
            params.push((name, (*v).to_owned()));
        }
    }
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in &params {
        q.append_pair(k, v);
    }
    q.finish()
}

/// The request id of a 303 to the app's consent page, `/app/consent/ID`.
pub(super) fn request_id(answer: &Answer) -> String {
    assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
    let location = answer.headers["location"].to_str().unwrap();
    let id = location.strip_prefix("/app/consent/").unwrap();
    assert_eq!(id.len(), 43, "{location}");
    id.to_owned()
}

/// The contract's `authorization_request_get` (no decision) or `authorization_request_decide` for
/// `id`, as the user with session `token`.
pub(super) async fn consent_api(
    app: &Router,
    token: &str,
    id: &str,
    decision: Option<&str>,
) -> Answer {
    let cookie = format!("__Host-salsa_session={token}");
    let uri = format!("/api/v1/me/authorization-requests/{id}");
    let mut h = vec![
        ("host", LOGIN_HOST),
        ("sec-fetch-site", "same-origin"),
        ("cookie", cookie.as_str()),
    ];
    match decision {
        None => send(app, "GET", &uri, &h, b"").await,
        Some(body) => {
            h.push(("content-type", "application/json"));
            send(app, "POST", &uri, &h, body.as_bytes()).await
        }
    }
}

pub(super) fn allow() -> Option<&'static str> {
    Some(r#"{"decision": "allow"}"#)
}

/// The contract's problem details: their status and code, with a reason.
pub(super) fn api_error(answer: &Answer, status: StatusCode, code: &str) {
    assert_eq!(answer.status, status, "{}", answer.body);
    let body = answer.json();
    assert_eq!(body["code"], code, "{}", answer.body);
    assert_eq!(body["status"], status.as_u16(), "{}", answer.body);
    assert!(
        body["detail"].as_str().is_some_and(|d| !d.is_empty()),
        "{}",
        answer.body
    );
}

/// The consent request is no longer there (unknown, expired, decided or another user's): the
/// contract's 404, which the old page's route answered as 410 `authorization_expired`.
pub(super) fn gone(answer: &Answer) {
    api_error(answer, StatusCode::NOT_FOUND, "not_found");
    assert!(
        answer.json()["detail"]
            .as_str()
            .unwrap()
            .contains("unknown, expired or already decided"),
        "{}",
        answer.body
    );
}

/// The client's refusal (`invalid_client`, `invalid_redirect_uri`): the consent page's `refused`
/// state, which the old page's route answered as a 400 of that code. Its detail.
fn refused(answer: &Answer, code: &str) -> String {
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let body = answer.json();
    assert_eq!(
        (body["state"].as_str(), body["code"].as_str()),
        (Some("refused"), Some(code)),
        "{}",
        answer.body
    );
    body["detail"].as_str().unwrap().to_owned()
}

/// A location's query parameters, in order.
fn params_of(location: &str) -> Vec<(String, String)> {
    url::Url::parse(location)
        .unwrap()
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

/// A consent API redirect answer with `error`, `state` and `iss`.
fn redirect_error(answer: &Answer, redirect: &str, error: &str) {
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let body = answer.json();
    assert_eq!(body["state"], "redirect", "{body}");
    let location = body["location"].as_str().unwrap();
    assert!(location.starts_with(&format!("{redirect}?")), "{location}");
    let names: Vec<String> = params_of(location).into_iter().map(|(k, _)| k).collect();
    assert_eq!(
        names,
        ["error", "error_description", "state", "iss"],
        "{location}"
    );
    assert_eq!(params_of(location)[0].1, error);
    assert!(
        location.ends_with(&format!("&state=st4te&iss={ISS_Q}")),
        "{location}"
    );
}

/// The code in a success location, after checking its parameters' order.
pub(super) fn code_of(location: &str, redirect: &str) -> String {
    assert!(
        location.starts_with(&format!("{redirect}?code=")),
        "{location}"
    );
    assert!(
        location.ends_with(&format!("&state=st4te&iss={ISS_Q}")),
        "{location}"
    );
    let params = params_of(location);
    let names: Vec<&str> = params.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(names, ["code", "state", "iss"]);
    assert_eq!(params[0].1.len(), 43);
    params[0].1.clone()
}

/// A whole authorization as `token`'s user: the code.
pub(super) async fn code_for(app: &Router, token: &str, client_id: &str, redirect: &str) -> String {
    let id = request_id(&authorize(app, &query(client_id, redirect, &[])).await);
    let answer = consent_api(app, token, &id, None).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let location = match answer.json()["state"].as_str() {
        Some("consent") => {
            let decided = consent_api(app, token, &id, allow()).await;
            assert_eq!(decided.status, StatusCode::OK, "{}", decided.body);
            decided.json()["location"].as_str().unwrap().to_owned()
        }
        _ => answer.json()["location"].as_str().unwrap().to_owned(),
    };
    code_of(&location, redirect)
}

#[tokio::test]
async fn authorization_endpoint_follows_the_rules() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _, _) = login_state(dir.path()).await;
    let (alice, _) = user(&state, "alice", &["ops"]).await;
    let (bob, _) = user(&state, "bob", &["lab"]).await;
    client(&state, "app-a", "App A", &["http://127.0.0.1/callback"]).await;
    client(&state, "app-b", "App B", &[HB]).await;
    let app = crate::http::router(state.clone());

    // /oauth/authorize's own refusals: 400 text, never a redirect.
    for (q, why) in [
        (
            query("app-a", LOOP, &[("client_id", None)]),
            "client_id is missing",
        ),
        (
            query("app-a", LOOP, &[("redirect_uri", None)]),
            "redirect_uri is missing",
        ),
        (
            format!("{}&state=again", query("app-a", LOOP, &[])),
            "state is sent more than once",
        ),
        (query("App A", LOOP, &[]), "client_id"),
        (query("http://doc.test/c.json", LOOP, &[]), "client_id"),
        (query("https://doc.test", LOOP, &[]), "client_id"),
        (query("app-a", "http://example.com/cb", &[]), "redirect URI"),
        (
            query("app-a", "https://app-b.example/cb#f", &[]),
            "fragment",
        ),
        (
            query("app-a", "https://u@app-b.example/cb", &[]),
            "userinfo",
        ),
    ] {
        let answer = authorize(&app, &q).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{q}");
        assert!(
            answer.headers["content-type"]
                .to_str()
                .unwrap()
                .starts_with("text/plain"),
            "{q}"
        );
        assert!(
            answer.body.starts_with("invalid authorization request: ") && answer.body.contains(why),
            "{q}: {}",
            answer.body
        );
        assert!(answer.headers.get("location").is_none());
    }
    // A well-formed one is held: 303 to the consent page, with no cookie set or read.
    let answer = authorize(&app, &query("app-a", LOOP, &[])).await;
    let id = request_id(&answer);
    assert!(answer.headers.get("set-cookie").is_none());
    assert_eq!(answer.headers["cache-control"], "no-store");

    // The contract's `authorization_request_get` and `_decide`, in order. 1: an unknown request
    // is 404.
    let unknown = consent_api(&app, &alice, &"A".repeat(43), None).await;
    gone(&unknown);
    // 2: an unknown client is invalid_client, and the request is dropped.
    let nosuch = request_id(&authorize(&app, &query("nosuch", HB, &[])).await);
    let answer = consent_api(&app, &alice, &nosuch, None).await;
    assert_eq!(
        refused(&answer, "invalid_client"),
        "the app's client_id can't be used (unknown): no app is registered as nosuch"
    );
    let again = consent_api(&app, &alice, &nosuch, None).await;
    gone(&again);
    // A CIMD client needs the egress: this state has none.
    let cimd = request_id(&authorize(&app, &query("https://doc.test/c.json", HB, &[])).await);
    let answer = consent_api(&app, &alice, &cimd, None).await;
    assert!(refused(&answer, "invalid_client").contains("(unreachable)"));
    // 3: a redirect URI the client didn't register: invalid_redirect_uri, dropped. A loopback
    // one matches with any port, but not another path; https never by port.
    for (client_id, redirect) in [
        ("app-b", "https://evil.example/cb"),
        ("app-b", "https://app-b.example:8443/cb"),
        ("app-a", "http://127.0.0.1:5/other"),
        ("app-a", "http://localhost:5/callback"),
    ] {
        let rid = request_id(&authorize(&app, &query(client_id, redirect, &[])).await);
        let answer = consent_api(&app, &alice, &rid, None).await;
        refused(&answer, "invalid_redirect_uri");
        let again = consent_api(&app, &alice, &rid, None).await;
        gone(&again);
    }
    // 4: from here errors redirect, with state and iss, and drop the request.
    let challenge = pkce_challenge(VERIFIER);
    for (changes, error) in [
        (
            vec![("response_type", Some("token"))],
            "unsupported_response_type",
        ),
        (vec![("response_type", None)], "unsupported_response_type"),
        (vec![("code_challenge", None)], "invalid_request"),
        (vec![("code_challenge", Some("short"))], "invalid_request"),
        (
            vec![("code_challenge_method", Some("plain"))],
            "invalid_request",
        ),
        (vec![("code_challenge_method", None)], "invalid_request"),
        (
            vec![("resource", Some("https://other.example/mcp"))],
            "invalid_target",
        ),
        (
            vec![("resource", Some("https://localhost:8444/mcp/"))],
            "invalid_target",
        ),
        // 6: prompt=none without a remembered consent.
        (vec![("prompt", Some("none"))], "consent_required"),
    ] {
        let rid = request_id(&authorize(&app, &query("app-b", HB, &changes)).await);
        let answer = consent_api(&app, &alice, &rid, None).await;
        redirect_error(&answer, HB, error);
        gone(&consent_api(&app, &alice, &rid, None).await);
    }
    assert_eq!(challenge.len(), 43);

    // 7: the consent answer, exactly; the same again for this user, 404 for another.
    let want = json!({"state": "consent",
        "client": {"client_id": "app-a", "kind": "registered", "name": "App A", "host": null,
                   "redirect_host": "127.0.0.1:43210", "loopback": true},
        "assurance": "loopback", "user": {"email": "alice@example.test"},
        "targets": ["ops-box"], "scope": "mcp"});
    let answer = consent_api(&app, &alice, &id, None).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    assert_eq!(answer.json(), want);
    assert_eq!(consent_api(&app, &alice, &id, None).await.json(), want);
    gone(&consent_api(&app, &bob, &id, None).await);
    gone(&consent_api(&app, &bob, &id, allow()).await);
    // The decision's body: exactly {"decision": "allow" | "deny"}, or an allow with 1–32
    // distinct targets of the consent answer's. A refused one leaves the
    // request waiting.
    for bad in [
        r#"{"decision": "maybe"}"#,
        r#"{"decision": "allow", "x": 1}"#,
        r#"{"decision": "allow", "targets": []}"#,
        r#"{"decision": "allow", "targets": ["lab-box"]}"#,
        r#"{"decision": "allow", "targets": ["ops-box", "ops-box"]}"#,
        r#"{"decision": "allow", "targets": null}"#,
        r#"{"decision": "deny", "targets": ["ops-box"]}"#,
        "[]",
        "{}",
    ] {
        let answer = consent_api(&app, &alice, &id, Some(bad)).await;
        api_error(&answer, StatusCode::BAD_REQUEST, "invalid_request");
        assert_eq!(
            consent_api(&app, &alice, &id, None).await.json(),
            want,
            "{bad}"
        );
    }
    // Allow: the redirect URI with code, state and iss, in order; then the request is gone.
    let decided = consent_api(&app, &alice, &id, allow()).await;
    assert_eq!(decided.status, StatusCode::OK, "{}", decided.body);
    assert_eq!(decided.json().as_object().unwrap().len(), 1);
    code_of(decided.json()["location"].as_str().unwrap(), LOOP);
    gone(&consent_api(&app, &alice, &id, allow()).await);
    gone(&consent_api(&app, &alice, &id, None).await);

    // Deny: access_denied, with state and iss.
    let rid = request_id(&authorize(&app, &query("app-b", HB, &[])).await);
    assert_eq!(
        consent_api(&app, &alice, &rid, None).await.json()["state"],
        "consent"
    );
    let denied = consent_api(&app, &alice, &rid, Some(r#"{"decision": "deny"}"#)).await;
    assert_eq!(denied.status, StatusCode::OK);
    let location = denied.json()["location"].as_str().unwrap().to_owned();
    assert_eq!(
        params_of(&location)[0],
        ("error".into(), "access_denied".into())
    );
    assert!(
        location.ends_with(&format!("&state=st4te&iss={ISS_Q}")),
        "{location}"
    );

    // 5: a remembered consent. app-b's first allow makes the grant; the next request gets its
    // code at once, with prompt absent or none; prompt=consent asks again; a loopback redirect
    // always asks.
    code_for(&app, &alice, "app-b", HB).await;
    for prompt in [None, Some("none")] {
        let rid = request_id(&authorize(&app, &query("app-b", HB, &[("prompt", prompt)])).await);
        let answer = consent_api(&app, &alice, &rid, None).await;
        assert_eq!(answer.json()["state"], "redirect", "{prompt:?}");
        code_of(answer.json()["location"].as_str().unwrap(), HB);
        gone(&consent_api(&app, &alice, &rid, None).await);
    }
    let rid =
        request_id(&authorize(&app, &query("app-b", HB, &[("prompt", Some("consent"))])).await);
    assert_eq!(
        consent_api(&app, &alice, &rid, None).await.json()["state"],
        "consent"
    );
    let rid = request_id(&authorize(&app, &query("app-a", LOOP, &[])).await);
    assert_eq!(
        consent_api(&app, &alice, &rid, None).await.json()["state"],
        "consent"
    );
    // Another user has no grant of their own.
    let rid = request_id(&authorize(&app, &query("app-b", HB, &[])).await);
    let answer = consent_api(&app, &bob, &rid, None).await;
    assert_eq!(answer.json()["state"], "consent");
    assert_eq!(answer.json()["targets"], json!(["lab-box"]));
    assert_eq!(answer.json()["user"], json!({"email": "bob@example.test"}));
    // An uppercase resource host is the same resource.
    let rid = request_id(
        &authorize(
            &app,
            &query(
                "app-b",
                HB,
                &[("resource", Some("HTTPS://LOCALHOST:8444/mcp"))],
            ),
        )
        .await,
    );
    assert_eq!(
        consent_api(&app, &alice, &rid, None).await.json()["state"],
        "redirect"
    );
    assert_eq!(PUBLIC, "https://localhost:8444");
}

/// The token endpoint's answer to `form`.
pub(super) async fn token(app: &Router, form: &[(&str, &str)], extra: &[(&str, &str)]) -> Answer {
    let mut body = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in form {
        body.append_pair(k, v);
    }
    let mut h = vec![
        ("host", LOGIN_HOST),
        ("content-type", "application/x-www-form-urlencoded"),
    ];
    h.extend_from_slice(extra);
    send(app, "POST", "/oauth/token", &h, body.finish().as_bytes()).await
}

fn oauth_error(answer: &Answer, status: StatusCode, error: &str) {
    assert_eq!(answer.status, status, "{}", answer.body);
    let body = answer.json();
    let keys: Vec<&String> = body.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["error", "error_description"], "{body}");
    assert_eq!(body["error"], error, "{body}");
    assert_eq!(answer.headers["cache-control"], "no-store");
}

pub(super) fn code_form<'a>(
    code: &'a str,
    client_id: &'a str,
    redirect: &'a str,
) -> Vec<(&'a str, &'a str)> {
    vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect),
        ("code_verifier", VERIFIER),
        ("client_id", client_id),
        ("resource", RES),
    ]
}

fn with<'a>(
    form: &[(&'a str, &'a str)],
    name: &'a str,
    value: Option<&'a str>,
) -> Vec<(&'a str, &'a str)> {
    let mut form: Vec<_> = form.iter().filter(|(k, _)| *k != name).copied().collect();
    if let Some(v) = value {
        form.push((name, v));
    }
    form
}

#[tokio::test]
async fn token_endpoint_issues_client_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _, _) = login_state(dir.path()).await;
    let (alice, alice_id) = user(&state, "alice", &["ops"]).await;
    let b = client(&state, "app-b", "App B", &[HB]).await;
    client(&state, "app-a", "App A", &["https://app-a.example/cb"]).await;
    let app = crate::http::router(state.clone());

    // A code, exchanged: exactly the answer's members, in order, with its headers.
    let code = code_for(&app, &alice, "app-b", HB).await;
    let answer = token(&app, &code_form(&code, "app-b", HB), &[("dpop", "ignored")]).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    assert_eq!(answer.headers["cache-control"], "no-store");
    assert!(
        answer.headers["content-type"]
            .to_str()
            .unwrap()
            .starts_with("application/json")
    );
    let body = answer.json();
    let keys: Vec<&String> = body.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "access_token",
            "token_type",
            "expires_in",
            "scope",
            "refresh_token"
        ]
    );
    assert_eq!(
        (&body["token_type"], &body["expires_in"], &body["scope"]),
        (&json!("Bearer"), &json!(600), &json!("mcp"))
    );
    assert_eq!(body["refresh_token"].as_str().unwrap().len(), 43);
    let claims =
        salsa_control::oauth::access::claims_unverified(body["access_token"].as_str().unwrap());
    let grant = claims["grant"].as_str().unwrap().to_owned();
    assert_eq!(
        (
            &claims["aud"],
            &claims["sub"],
            &claims["act"],
            &claims["client"],
            &claims["assurance"]
        ),
        (
            &json!(RES),
            &json!(alice_id),
            &json!({"sub": "app-b"}),
            &json!(b),
            &json!("registered")
        )
    );
    let refresh = body["refresh_token"].as_str().unwrap().to_owned();

    // The authorization_code checks, in order.
    let code = code_for(&app, &alice, "app-b", HB).await;
    let good = code_form(&code, "app-b", HB);
    // 1: client_id, and no client authentication; the code isn't taken.
    oauth_error(
        &token(&app, &with(&good, "client_id", None), &[]).await,
        StatusCode::BAD_REQUEST,
        "invalid_request",
    );
    for (form, extra) in [
        (with(&good, "client_secret", Some("s")), vec![]),
        (with(&good, "client_assertion", Some("x")), vec![]),
        (good.clone(), vec![("authorization", "Basic YXBwLWI6eA==")]),
    ] {
        oauth_error(
            &token(&app, &form, &extra).await,
            StatusCode::UNAUTHORIZED,
            "invalid_client",
        );
    }
    assert_eq!(token(&app, &good, &[]).await.status, StatusCode::OK);
    // 2: an unknown code.
    let unknown = "A".repeat(43);
    oauth_error(
        &token(&app, &code_form(&unknown, "app-b", HB), &[]).await,
        StatusCode::BAD_REQUEST,
        "invalid_grant",
    );
    // 3–6: each binding, refused when it differs.
    for (name, value, error) in [
        ("client_id", "app-a", "invalid_grant"),
        ("redirect_uri", "https://app-b.example/cb/", "invalid_grant"),
        (
            "code_verifier",
            "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXK",
            "invalid_grant",
        ),
        ("code_verifier", "short", "invalid_grant"),
        ("resource", "https://other.example/mcp", "invalid_target"),
    ] {
        let code = code_for(&app, &alice, "app-b", HB).await;
        let form = with(&code_form(&code, "app-b", HB), name, Some(value));
        oauth_error(
            &token(&app, &form, &[]).await,
            StatusCode::BAD_REQUEST,
            error,
        );
    }
    // An absent resource is the cell's.
    let code = code_for(&app, &alice, "app-b", HB).await;
    let form = with(&code_form(&code, "app-b", HB), "resource", None);
    assert_eq!(token(&app, &form, &[]).await.status, StatusCode::OK);

    // 2b: a replayed code revokes its grant, and its refresh tokens with it.
    let code = code_for(&app, &alice, "app-b", HB).await;
    let form = code_form(&code, "app-b", HB);
    assert_eq!(token(&app, &form, &[]).await.status, StatusCode::OK);
    oauth_error(
        &token(&app, &form, &[]).await,
        StatusCode::BAD_REQUEST,
        "invalid_grant",
    );
    let refreshed = token(
        &app,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &refresh),
            ("client_id", "app-b"),
        ],
        &[],
    )
    .await;
    oauth_error(&refreshed, StatusCode::BAD_REQUEST, "invalid_grant");
    let gone = {
        let (grant, user, client) = (grant.clone(), alice_id.clone(), b.clone());
        state
            .db
            .run(move |s| s.live_grant(&grant, &user, &client))
            .await
            .unwrap()
    };
    assert!(gone.is_none());

    // 7: a code whose grant was revoked after it was issued.
    let code = code_for(&app, &alice, "app-b", HB).await;
    {
        let user = alice_id.clone();
        let client_id = b.clone();
        state
            .db
            .run(move |s| {
                let g = s.grant_of(&user, &client_id)?.unwrap();
                s.revoke_grant(
                    &g.id,
                    None,
                    salsa_control::oauth::clients::Revocation::User,
                    now(),
                )
            })
            .await
            .unwrap();
    }
    oauth_error(
        &token(&app, &code_form(&code, "app-b", HB), &[]).await,
        StatusCode::BAD_REQUEST,
        "invalid_grant",
    );

    // Refresh: each use rotates; its checks; a replay revokes the grant.
    let code = code_for(&app, &alice, "app-b", HB).await;
    let r0 = token(&app, &code_form(&code, "app-b", HB), &[])
        .await
        .json()["refresh_token"]
        .as_str()
        .unwrap()
        .to_owned();
    let refresh_form = |t: &str| {
        vec![
            ("grant_type", "refresh_token".to_owned()),
            ("refresh_token", t.to_owned()),
            ("client_id", "app-b".to_owned()),
        ]
    };
    let send_refresh = |form: Vec<(&'static str, String)>| {
        let app = app.clone();
        async move {
            let form: Vec<(&str, &str)> = form.iter().map(|(k, v)| (*k, v.as_str())).collect();
            token(&app, &form, &[]).await
        }
    };
    let mut f = refresh_form(&r0);
    f.retain(|(k, _)| *k != "client_id");
    oauth_error(
        &send_refresh(f).await,
        StatusCode::BAD_REQUEST,
        "invalid_request",
    );
    let mut f = refresh_form(&r0);
    f.push(("client_secret", "s".into()));
    oauth_error(
        &send_refresh(f).await,
        StatusCode::UNAUTHORIZED,
        "invalid_client",
    );
    oauth_error(
        &send_refresh(refresh_form(&"A".repeat(43))).await,
        StatusCode::BAD_REQUEST,
        "invalid_grant",
    );
    let mut f = refresh_form(&r0);
    f[2].1 = "app-a".into();
    oauth_error(
        &send_refresh(f).await,
        StatusCode::BAD_REQUEST,
        "invalid_grant",
    );
    let mut f = refresh_form(&r0);
    f.push(("resource", "https://other.example/mcp".into()));
    oauth_error(
        &send_refresh(f).await,
        StatusCode::BAD_REQUEST,
        "invalid_target",
    );
    let mut f = refresh_form(&r0);
    f.push(("resource", RES.into()));
    let rotated = send_refresh(f).await;
    assert_eq!(rotated.status, StatusCode::OK, "{}", rotated.body);
    let body = rotated.json();
    let keys: Vec<&String> = body.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "access_token",
            "token_type",
            "expires_in",
            "scope",
            "refresh_token"
        ]
    );
    let r1 = body["refresh_token"].as_str().unwrap().to_owned();
    assert_ne!(r1, r0);
    let r2 = send_refresh(refresh_form(&r1)).await.json()["refresh_token"]
        .as_str()
        .unwrap()
        .to_owned();
    oauth_error(
        &send_refresh(refresh_form(&r0)).await,
        StatusCode::BAD_REQUEST,
        "invalid_grant",
    );
    oauth_error(
        &send_refresh(refresh_form(&r2)).await,
        StatusCode::BAD_REQUEST,
        "invalid_grant",
    );

    // Unsupported grants, and --dev refusing both.
    oauth_error(
        &token(&app, &[("grant_type", "password")], &[]).await,
        StatusCode::BAD_REQUEST,
        "unsupported_grant_type",
    );
    let dev_dir = tempfile::tempdir().unwrap();
    let (dev, _) = dev_state(dev_dir.path()).await;
    let dev_app = crate::http::router(dev);
    for grant_type in ["authorization_code", "refresh_token"] {
        let answer = send(
            &dev_app,
            "POST",
            "/oauth/token",
            &[
                ("host", "127.0.0.1:8443"),
                ("content-type", "application/x-www-form-urlencoded"),
            ],
            format!("grant_type={grant_type}&code=x&refresh_token=x&client_id=x").as_bytes(),
        )
        .await;
        oauth_error(&answer, StatusCode::BAD_REQUEST, "unsupported_grant_type");
    }
}

/// A JSON-RPC request to `/mcp` with `authorization` values.
pub(super) async fn mcp(
    app: &Router,
    authorization: &[&str],
    method: &str,
    params: Value,
) -> Answer {
    mcp_as(app, "salsa-test", authorization, method, params).await
}

/// [`mcp`], from the MCP client whose `clientInfo.name` is `client`.
async fn mcp_as(
    app: &Router,
    client: &str,
    authorization: &[&str],
    method: &str,
    params: Value,
) -> Answer {
    let mut params = params;
    params["_meta"] = json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "salsa/structuredContent": true, "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": {"name": client, "version": "19"}});
    let name = params["name"].as_str().unwrap_or("").to_owned();
    let handle = params["arguments"]["handle"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let mut h = vec![
        ("host", LOGIN_HOST),
        ("content-type", "application/json"),
        ("accept", "application/json, text/event-stream"),
        ("mcp-protocol-version", "2026-07-28"),
        ("mcp-method", method),
    ];
    if !name.is_empty() {
        h.push(("mcp-name", &name));
    }
    if !handle.is_empty() {
        h.push(("mcp-param-handle", &handle));
    }
    h.extend(authorization.iter().map(|a| ("authorization", *a)));
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    send(app, "POST", "/mcp", &h, body.to_string().as_bytes()).await
}

/// A tool call's structured content, and whether it is an error.
pub(super) fn tool_result(answer: &Answer) -> (bool, Value) {
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let result = &answer.json()["result"];
    (
        result["isError"].as_bool().unwrap_or(false),
        result["structuredContent"].clone(),
    )
}

/// Whether a close reaches a test session within 2 s.
pub(super) async fn closes(flag: &std::sync::atomic::AtomicBool) -> bool {
    let start = std::time::Instant::now();
    while !flag.load(Ordering::SeqCst) && start.elapsed() < std::time::Duration::from_secs(2) {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    flag.load(Ordering::SeqCst)
}

pub(super) fn www(answer: &Answer) -> Vec<String> {
    answer
        .headers
        .get_all("www-authenticate")
        .iter()
        .map(|v| v.to_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn mcp_takes_client_tokens_for_their_user_and_client() {
    let dir = tempfile::tempdir().unwrap();
    let (state, key, sp) = login_state(dir.path()).await;
    let (alice, alice_id) = user(&state, "alice", &["ops"]).await;
    let (bob, _) = user(&state, "bob", &["lab"]).await;
    let a = client(&state, "app-a", "App A", &[HB]).await;
    client(&state, "app-b", "App B", &[HB]).await;
    let app = crate::http::router(state.clone());
    let bearer = |code: String, client_id: &'static str| {
        let app = app.clone();
        async move {
            let answer = token(&app, &code_form(&code, client_id, HB), &[]).await;
            format!("Bearer {}", answer.json()["access_token"].as_str().unwrap())
        }
    };
    let ta = bearer(code_for(&app, &alice, "app-a", HB).await, "app-a").await;
    let tb = bearer(code_for(&app, &alice, "app-b", HB).await, "app-b").await;
    let tab = bearer(code_for(&app, &bob, "app-a", HB).await, "app-a").await;

    // A client token drives /mcp, as its user's client.
    let answer = mcp(&app, &[&ta], "server/discover", json!({})).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);

    // The token's checks, each refused with its challenge.
    let prm = format!("{PUBLIC}/.well-known/oauth-protected-resource/mcp");
    let b0 = vec![
        format!("Bearer resource_metadata=\"{prm}\", scope=\"mcp\""),
        "DPoP algs=\"ES256\"".to_owned(),
    ];
    let bt = vec![format!(
        "Bearer error=\"invalid_token\", resource_metadata=\"{prm}\""
    )];
    let tokens = &state.authz.as_ref().unwrap().client_tokens;
    let claims = |f: &dyn Fn(&mut Value)| {
        let mut c = salsa_control::oauth::access::claims_unverified(&ta[7..]);
        f(&mut c);
        format!("Bearer {}", tokens.sign_claims(&c))
    };
    let mut changed = ta.clone();
    let at = changed.len() / 2;
    let ch = if &changed[at..=at] == "A" { "B" } else { "A" };
    changed.replace_range(at..=at, ch);
    let other_grant = claims(&|c| c["grant"] = json!("g-000000000000000000000000"));
    let other_actor = claims(&|c| c["act"] = json!({"sub": "app-b"}));
    let other_client = claims(&|c| c["client"] = json!("mc-000000000000000000000000"));
    let extra = claims(&|c| c["extra"] = json!(1));
    let expired = claims(&|c| {
        c["iat"] = json!(salsa_control::store::rfc3339(now() - 700));
        c["exp"] = json!(salsa_control::store::rfc3339(now() - 100));
    });
    let audience = claims(&|c| c["aud"] = json!("https://other.example/mcp"));
    let access = format!("Bearer {}", token_for(&state, &sp, &key));
    for (auth, want, what) in [
        (vec![], &b0, "missing"),
        (vec![ta.as_str(), ta.as_str()], &b0, "two"),
        (vec!["Basic dXNlcjpwYXNz"], &b0, "scheme"),
        (vec!["Bearer x"], &bt, "malformed"),
        (vec![changed.as_str()], &bt, "signature"),
        (vec![access.as_str()], &bt, "an access token"),
        (vec![extra.as_str()], &bt, "claims"),
        (vec![expired.as_str()], &bt, "expired"),
        (vec![audience.as_str()], &bt, "audience"),
        (vec![other_grant.as_str()], &bt, "another grant"),
        (vec![other_actor.as_str()], &bt, "another actor"),
        (vec![other_client.as_str()], &bt, "another client"),
    ] {
        let answer = mcp(&app, &auth, "server/discover", json!({})).await;
        assert_eq!(
            answer.status,
            StatusCode::UNAUTHORIZED,
            "{what}: {}",
            answer.body
        );
        assert_eq!(&www(&answer), want, "{what}");
        assert_eq!(answer.json()["error"]["code"], -32600, "{what}");
    }
    // A client token with the DPoP scheme fails DPoP's checks.
    let dpop = format!("DPoP {}", &ta[7..]);
    let answer = mcp(&app, &[&dpop], "server/discover", json!({})).await;
    assert_eq!(
        www(&answer),
        ["DPoP error=\"invalid_token\", algs=\"ES256\""]
    );

    // The composite principal owns its sessions: app-a for alice finds its own, and nobody else
    // does, not app-b for alice, app-a for bob, the service principal or alice's browser.
    let owner = format!("{a}/for:{alice_id}");
    let (agent, closed) = state.agents.insert_for_test(&owner, "ops-box");
    let run =
        |handle: &str| json!({"name": "shell_run", "arguments": {"handle": handle, "cmd": "true"}});
    for (auth, who) in [(&tb, "app-b for alice"), (&tab, "app-a for bob")] {
        let (error, sc) = tool_result(&mcp(&app, &[auth], "tools/call", run(&agent.handle)).await);
        assert!(error, "{who}");
        assert_eq!(sc["code"], "session_expired", "{who}");
    }
    assert!(
        state
            .agents
            .get(
                &salsa_control::Principal::Service(sp.clone()),
                "",
                &agent.handle
            )
            .is_none()
    );
    assert!(
        state
            .agents
            .get(
                &salsa_control::Principal::User(alice_id.clone()),
                "",
                &agent.handle
            )
            .is_none()
    );
    assert_eq!(
        state
            .agents
            .list(&salsa_control::Principal::User(alice_id.clone()), "")
            .len(),
        0
    );
    // Its own token finds it: the composite is the owner.
    let (own, own_closed) = state.agents.insert_for_test(&owner, "ops-box");
    let close = json!({"name": "session_close", "arguments": {"handle": own.handle}});
    let (error, sc) = tool_result(&mcp(&app, &[&ta], "tools/call", close).await);
    assert!(!error, "{sc}");
    assert_eq!(sc, json!({"handle": own.handle, "closed": true}));
    assert!(closes(&own_closed).await);
    // The cap: sudo_secret_ref is forbidden, before anything runs or the handle is looked up.
    let sudo = json!({"name": "shell_run", "arguments": {"handle": agent.handle, "cmd": "true",
        "sudo": true, "sudo_secret_ref": "dev-sudo"}});
    let (error, sc) = tool_result(&mcp(&app, &[&ta], "tools/call", sudo).await);
    assert!(error);
    assert_eq!(sc["code"], "forbidden");
    assert_eq!(
        sc["message"],
        "sudo_secret_ref isn't available to hosted MCP clients"
    );
    let (error, sc) = tool_result(
        &mcp(
            &app,
            &[&ta],
            "tools/call",
            json!({"name": "session_open", "arguments": {"target": "lab-box", "open_key": "k1"}}),
        )
        .await,
    );
    assert!(error);
    assert_eq!(sc["code"], "not_found", "lab-box isn't alice's");
    assert!(!closed.load(Ordering::SeqCst));
    // The grant's targets are read with it at every request: narrowed to
    // lab-box, which alice hasn't, ops-box goes too; widened again, it comes back.
    let grant_id = salsa_control::oauth::access::claims_unverified(&ta[7..])["grant"]
        .as_str()
        .unwrap()
        .to_owned();
    let set_targets = |targets: &'static str| {
        let (state, grant_id) = (state.clone(), grant_id.clone());
        async move {
            state
                .db
                .run(move |s| {
                    s.execute_batch(&format!(
                        "UPDATE oauth_grants SET targets = {targets} WHERE id = '{grant_id}'"
                    ))
                })
                .await
                .unwrap();
        }
    };
    let open_ops =
        json!({"name": "session_open", "arguments": {"target": "ops-box", "open_key": "k2"}});
    set_targets("'[\"lab-box\"]'").await;
    let (error, sc) = tool_result(&mcp(&app, &[&ta], "tools/call", open_ops.clone()).await);
    assert!(error);
    assert_eq!(sc["code"], "not_found", "the grant names only lab-box");
    set_targets("NULL").await;
    let (error, sc) = tool_result(&mcp(&app, &[&ta], "tools/call", open_ops).await);
    assert!(error, "the test's adapter never starts");
    assert_ne!(sc["code"], "not_found", "{sc}");

    // Revoking the grant (`app_revoke`, as Your agents does): its token is refused (grant), and its sessions
    // closed.
    let grant = salsa_control::oauth::access::claims_unverified(&ta[7..])["grant"]
        .as_str()
        .unwrap()
        .to_owned();
    let cookie = format!("__Host-salsa_session={alice}");
    let answer = send(
        &app,
        "DELETE",
        &format!("/api/v1/me/apps/{grant}"),
        &[
            ("host", LOGIN_HOST),
            ("sec-fetch-site", "same-origin"),
            ("cookie", &cookie),
            ("if-match", "*"),
        ],
        b"",
    )
    .await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.body);
    let answer = mcp(&app, &[&ta], "server/discover", json!({})).await;
    assert_eq!(www(&answer), bt);
    assert!(closes(&closed).await, "the session was closed");
    assert!(
        state
            .agents
            .list(
                &salsa_control::Principal::Client(Box::new(salsa_control::ClientPrincipal::new(
                    salsa_control::oauth::client_token::Subject {
                        user: alice_id.clone(),
                        client_id: "app-a".into(),
                        client: a.clone(),
                        grant: grant.clone(),
                        assurance: salsa_control::oauth::Assurance::Registered,
                    },
                    None
                ))),
                ""
            )
            .is_empty()
    );
    // The other grants are untouched.
    assert_eq!(
        mcp(&app, &[&tb], "server/discover", json!({})).await.status,
        StatusCode::OK
    );
    assert_eq!(
        mcp(&app, &[&tab], "server/discover", json!({}))
            .await
            .status,
        StatusCode::OK
    );
    drop(Arc::clone(&agent));
}

/// The next command a test adapter gets other than a call's touch.
async fn job_cmd(
    adapter: &mut tokio::sync::mpsc::Receiver<crate::agent::Cmd>,
) -> Option<crate::agent::Cmd> {
    loop {
        match adapter.recv().await? {
            crate::agent::Cmd::Touch => {}
            cmd => return Some(cmd),
        }
    }
}

/// Login mode takes `[[mcp.client]]`: a hosted client's held call waits
/// at most its row's cap, which replaces a built-in one; another client waits what it asked, up
/// to the absolute 25 s.
#[tokio::test]
async fn login_mode_caps_a_hosted_clients_waits_by_its_mcp_client_row() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = super::tests::login_config(dir.path());
    config.targets.mcp_clients = crate::config::Config::parse_mode(
        "[[mcp.client]]\nname = \"slow-host\"\nmax_wait_ms = 2000\n\n\
         [[mcp.client]]\nname = \"mcp\"\nmax_wait_ms = 12000\n",
        dir.path(),
        crate::config::Mode::Login,
    )
    .unwrap()
    .mcp_clients;
    let (state, _, _) = super::tests::login_state_with(config).await;
    let (alice, alice_id) = user(&state, "alice", &["ops"]).await;
    let a = client(&state, "app-a", "App A", &[HB]).await;
    let app = crate::http::router(state.clone());
    let code = code_for(&app, &alice, "app-a", HB).await;
    let answer = token(&app, &code_form(&code, "app-a", HB), &[]).await;
    let bearer = format!("Bearer {}", answer.json()["access_token"].as_str().unwrap());
    let (agent, mut adapter) = state.agents.insert_test_agent_with(
        &format!("{a}/for:{alice_id}"),
        "",
        "ops-box",
        crate::random_id::<12>("sh-"),
        None,
        None,
    );
    let result = |job: String, status| salsa_ipc::JobResult {
        job,
        status,
        exit_code: None,
        timed_out: false,
        offset: 0,
        next_offset: 0,
        head: String::new(),
        tail: String::new(),
        omitted: None,
        screen: None,
        withheld: Vec::new(),
    };
    for (host, waits) in [("slow-host", 2_000), ("mcp", 12_000), ("other", 25_000)] {
        let call = json!({"name": "shell_run", "arguments": {"handle": agent.handle,
            "cmd": format!("sleep 60 # {host}"), "yield_ms": 25_000}});
        let (app, bearer) = (app.clone(), bearer.clone());
        let called =
            tokio::spawn(async move { mcp_as(&app, host, &[&bearer], "tools/call", call).await });
        // The adapter starts the job, then is asked to wait on it: for the cap, at most.
        let Some(crate::agent::Cmd::Job {
            request: salsa_ipc::JobRequest::Run { job, run },
            reply,
            ..
        }) = job_cmd(&mut adapter).await
        else {
            panic!("{host}: the adapter got no run");
        };
        assert_eq!(run.yield_ms, 0, "{host}");
        reply
            .send(Ok(result(job.clone(), salsa_ipc::JobStatus::Running)))
            .unwrap();
        let Some(crate::agent::Cmd::Job {
            request: salsa_ipc::JobRequest::Write(poll),
            reply,
            ..
        }) = job_cmd(&mut adapter).await
        else {
            panic!("{host}: the adapter got no wait");
        };
        assert_eq!(
            (poll.job.as_str(), poll.yield_ms),
            (job.as_str(), waits),
            "{host}"
        );
        reply
            .send(Ok(result(job, salsa_ipc::JobStatus::Running)))
            .unwrap();
        let (error, sc) = tool_result(&called.await.unwrap());
        assert!(!error, "{host}: {sc}");
        assert_eq!(sc["status"], "running", "{host}");
    }
}

// ---------------------------------------------------------------------------------------------
// The CIMD fetch

/// An egress that connects anywhere, loopback included: the fetch's own bounds, alone.
struct Loopback;

impl super::cimd::Egress for Loopback {
    fn dial<'a>(&'a self, host: &'a str, port: u16) -> super::cimd::Dialing<'a> {
        Box::pin(async move {
            tokio::net::TcpStream::connect((host, port))
                .await
                .map_err(|e| super::cimd::Refused {
                    reason: "unreachable",
                    detail: e.to_string(),
                })
        })
    }
}

/// How the test server answers a path: its status line's code, headers, body, and a stall.
#[derive(Clone)]
struct Reply {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
    stall: bool,
    chunked: bool,
}

fn reply(body: Vec<u8>) -> Reply {
    Reply {
        status: 200,
        headers: vec![("Content-Type", "application/json".into())],
        body,
        stall: false,
        chunked: false,
    }
}

/// The test server's answers by path, and the requests it was sent (their heads).
type Replies = Arc<std::sync::Mutex<std::collections::HashMap<String, Reply>>>;
type Seen = Arc<std::sync::Mutex<Vec<String>>>;

/// A TLS server on 127.0.0.1 with `cert`, answering each path as its entry in the replies says
/// (404 without one): its port, its replies, and the requests it was sent.
async fn tls_server(cert: rcgen::Certificate, key: rcgen::KeyPair) -> (u16, Replies, Seen) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![cert.der().clone()],
        rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into()),
    )
    .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (replies, seen): (Replies, Seen) = (Arc::default(), Arc::default());
    let (answers, log) = (replies.clone(), seen.clone());
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let (acceptor, log, answers) = (acceptor.clone(), log.clone(), answers.clone());
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if tls.read(&mut byte).await.unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("").to_owned();
                log.lock().unwrap().push(head.clone());
                let found = answers.lock().unwrap().get(&path).cloned();
                let r = found.unwrap_or(Reply {
                    status: 404,
                    ..reply(b"{}".to_vec())
                });
                if r.stall {
                    tokio::time::sleep(std::time::Duration::from_secs(8)).await;
                }
                let mut out = format!("HTTP/1.1 {} X\r\nConnection: close\r\n", r.status);
                for (k, v) in &r.headers {
                    out.push_str(&format!("{k}: {v}\r\n"));
                }
                if r.chunked {
                    out.push_str("Transfer-Encoding: chunked\r\n\r\n");
                    let _ = tls.write_all(out.as_bytes()).await;
                    for chunk in r.body.chunks(1000) {
                        let _ = tls
                            .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
                            .await;
                        let _ = tls.write_all(chunk).await;
                        let _ = tls.write_all(b"\r\n").await;
                    }
                    let _ = tls.write_all(b"0\r\n\r\n").await;
                } else {
                    out.push_str(&format!("Content-Length: {}\r\n\r\n", r.body.len()));
                    let _ = tls.write_all(out.as_bytes()).await;
                    let _ = tls.write_all(&r.body).await;
                }
                let _ = tls.shutdown().await;
            });
        }
    });
    (port, replies, seen)
}

/// A valid document for `url`, of exactly `size` bytes when given.
fn document(url: &str, size: Option<usize>) -> Vec<u8> {
    let mut doc = json!({"client_id": url, "client_name": "Doc App",
        "redirect_uris": ["https://app.example/cb"], "pad": ""});
    if let Some(size) = size {
        let len = doc.to_string().len();
        doc["pad"] = json!("x".repeat(size - len));
    }
    let text = doc.to_string().into_bytes();
    if let Some(size) = size {
        assert_eq!(text.len(), size);
    }
    text
}

#[tokio::test]
async fn client_metadata_fetch_is_bounded() {
    let ca = salsa_devkit::cert::TestCa::new("Salsa test CA", None).unwrap();
    let (cert, key) = ca.server_cert(&["localhost".into()], &[], None).unwrap();
    let (port, replies, seen) = tls_server(cert, key).await;
    let url = |p: &str| format!("https://localhost:{port}{p}");
    let typed = |t: Option<&str>, path: &str| Reply {
        headers: t
            .map(|t| ("Content-Type", t.to_owned()))
            .into_iter()
            .collect(),
        ..reply(document(&url(path), None))
    };
    let json_with = |extra: (&'static str, &str), path: &str| Reply {
        headers: vec![
            ("Content-Type", "application/json".into()),
            (extra.0, extra.1.to_owned()),
        ],
        ..reply(document(&url(path), None))
    };
    {
        let mut r = replies.lock().unwrap();
        r.insert(
            "/exact.json".into(),
            reply(document(&url("/exact.json"), Some(5120))),
        );
        r.insert(
            "/big.json".into(),
            reply(document(&url("/big.json"), Some(5121))),
        );
        r.insert(
            "/chunked.json".into(),
            Reply {
                chunked: true,
                ..reply(document(&url("/chunked.json"), Some(9000)))
            },
        );
        r.insert(
            "/moved.json".into(),
            Reply {
                status: 302,
                ..json_with(("Location", "/landing.json"), "/moved.json")
            },
        );
        r.insert(
            "/landing.json".into(),
            reply(document(&url("/landing.json"), None)),
        );
        r.insert("/html.json".into(), typed(Some("text/html"), "/html.json"));
        r.insert("/none.json".into(), typed(None, "/none.json"));
        r.insert(
            "/vnd.json".into(),
            typed(
                Some("application/vnd.example+json; charset=utf-8"),
                "/vnd.json",
            ),
        );
        r.insert(
            "/upper.json".into(),
            typed(Some("APPLICATION/JSON"), "/upper.json"),
        );
        r.insert(
            "/gzip.json".into(),
            json_with(("Content-Encoding", "gzip"), "/gzip.json"),
        );
        r.insert(
            "/identity.json".into(),
            json_with(("Content-Encoding", "identity"), "/identity.json"),
        );
        r.insert(
            "/stall.json".into(),
            Reply {
                stall: true,
                ..reply(document(&url("/stall.json"), None))
            },
        );
        r.insert("/bad.json".into(), reply(b"{\"client_id\": 1}".to_vec()));
    }
    let fetcher =
        super::cimd::Fetcher::new(Arc::new(Loopback), &[ca.cert.der().clone()], "test").unwrap();
    let fetch = |path: &str| {
        let u = url::Url::parse(&url(path)).unwrap();
        let fetcher = &fetcher;
        async move { fetcher.document(&u).await }
    };
    // 200 and 5,120 bytes: accepted, and the request is the decided one.
    let doc = fetch("/exact.json").await.unwrap();
    assert_eq!(doc.client_name, "Doc App");
    let request = seen.lock().unwrap()[0].to_ascii_lowercase();
    assert!(
        request.starts_with("get /exact.json http/1.1\r\n"),
        "{request}"
    );
    for header in [
        format!("host: localhost:{port}\r\n"),
        "accept: application/json\r\n".to_owned(),
        "user-agent: salsa/test\r\n".to_owned(),
        "connection: close\r\n".to_owned(),
    ] {
        assert!(request.contains(&header), "{header}: {request}");
    }
    assert!(!request.contains("accept-encoding"), "{request}");
    // Each refusal, with its reason.
    for (path, reason) in [
        ("/big.json", "too_large"),
        ("/chunked.json", "too_large"),
        ("/moved.json", "redirect"),
        ("/missing.json", "status"),
        ("/html.json", "content_type"),
        ("/none.json", "content_type"),
        ("/gzip.json", "content_type"),
        ("/bad.json", "invalid_document"),
    ] {
        let refused = fetch(path).await.unwrap_err();
        assert_eq!(refused.reason, reason, "{path}: {}", refused.detail);
    }
    // The 302's target was never requested.
    assert!(
        !seen.lock().unwrap().iter().any(|r| r.contains("landing")),
        "the redirect was followed"
    );
    // JSON types in any case, with parameters, and the identity encoding are accepted.
    for path in ["/vnd.json", "/upper.json", "/identity.json"] {
        assert!(fetch(path).await.is_ok(), "{path}");
    }
    // A stall: refused at 5 s.
    let started = std::time::Instant::now();
    let refused = fetch("/stall.json").await.unwrap_err();
    assert_eq!(refused.reason, "timeout");
    let took = started.elapsed();
    assert!(
        took >= std::time::Duration::from_millis(4900) && took < std::time::Duration::from_secs(7),
        "{took:?}"
    );
    // A certificate from a CA the fetcher doesn't trust: tls, and nothing requested.
    let other = salsa_devkit::cert::TestCa::new("Another CA", None).unwrap();
    let (cert, key) = other.server_cert(&["localhost".into()], &[], None).unwrap();
    let (bad_port, _, bad_seen) = tls_server(cert, key).await;
    let u = url::Url::parse(&format!("https://localhost:{bad_port}/c.json")).unwrap();
    let refused = fetcher.document(&u).await.unwrap_err();
    assert_eq!(refused.reason, "tls", "{}", refused.detail);
    assert!(bad_seen.lock().unwrap().is_empty());
}
