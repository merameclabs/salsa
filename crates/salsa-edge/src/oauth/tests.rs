//! The token endpoint and agent authentication, in process. Proofs and
//! assertions are signed by `salsa_devkit::agent`, a client that shares no code with the edge.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use http_body_util::BodyExt;
use salsa_devkit::agent::{ASSERTION_TYPE, assertion, ath, jws, proof, random_jti};
use salsa_devkit::ticket::PopKey;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::{AppState, EdgeConfig};

const DEV_HOST: &str = "127.0.0.1:8443";
pub(super) const LOGIN_HOST: &str = "localhost:8444";
const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";

const W0: &str = r#"DPoP algs="ES256""#;
const WT: &str = r#"DPoP error="invalid_token", algs="ES256""#;
const WP: &str = r#"DPoP error="invalid_dpop_proof", algs="ES256""#;

pub(super) fn now() -> i64 {
    salsa_control::store::now()
}

fn jwk_of(key: &PopKey) -> salsa_control::ticket::Jwk {
    salsa_control::ticket::Jwk::from_value(&key.jwk()).unwrap()
}

/// Two targets, ops-box (role ops) and lab-box (role lab), whose adapter never starts.
fn targets() -> crate::config::Config {
    let target = |name: &str| {
        format!(
            "[[target]]\nname = \"{name}\"\nkind = \"ssh\"\nhost = \"10.9.8.7\"\nport = 22\n\
             user = \"u\"\nhost_key_sha256 = \"{PIN}\"\n"
        )
    };
    crate::config::Config::parse(
        &format!("{}{}", target("ops-box"), target("lab-box")),
        std::path::Path::new("/"),
    )
    .unwrap()
}

/// `--dev`'s state, with its dev principal's key.
pub(super) async fn dev_state(dir: &std::path::Path) -> (AppState, PopKey) {
    let config = EdgeConfig {
        web_root: Some(dir.to_path_buf()),
        state_dir: dir.join("state"),
        targets: targets(),
        dev: true,
        ..EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let mut state = crate::test_state(config, supervisor).await;
    let key = PopKey::generate();
    state.dev_principal = Some(jwk_of(&key));
    (state, key)
}

/// Another node of an instance: login mode as [`login_state`]'s, in `dir`, on
/// the store at `store`, named `name`.
pub(crate) async fn login_node(
    dir: &std::path::Path,
    store: &std::path::Path,
    name: &str,
) -> AppState {
    let mut config = login_config(dir);
    config.targets.store.location = Some(salsa_control::store::Location::File(store.to_path_buf()));
    config.targets.node.name = Some(name.to_owned());
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    crate::test_state(config, supervisor).await
}

/// [`login_state`]'s settings.
pub(crate) fn login_config(dir: &std::path::Path) -> EdgeConfig {
    let settings = salsa_control::oidc::Settings {
        issuer: "https://127.0.0.1:9/dex".into(),
        client_id: "salsa".into(),
        client_secret: salsa_control::oidc::ClientSecret::new(b"s".to_vec()),
        scopes: vec!["openid".into()],
        extra_roots: Vec::new(),
    };
    EdgeConfig {
        web_root: Some(dir.to_path_buf()),
        state_dir: dir.join("state"),
        public_url: Some(format!("https://{LOGIN_HOST}")),
        targets: crate::config::Config {
            oidc: Some(crate::config::Oidc(Arc::new(settings))),
            ..crate::config::Config::default()
        },
        dev: false,
        ..EdgeConfig::default()
    }
}

/// Login mode's state at `https://localhost:8444`, with ops-box and lab-box in the inventory,
/// and the principal ci (role ops): its key and id.
pub(super) async fn login_state(dir: &std::path::Path) -> (AppState, PopKey, String) {
    login_state_with(login_config(dir)).await
}

/// [`login_state`], with `config` in place of its settings ([`login_config`]'s, changed).
pub(super) async fn login_state_with(config: EdgeConfig) -> (AppState, PopKey, String) {
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = crate::test_state(config, supervisor).await;
    let (key, id) = furnish(&state).await;
    (state, key, id)
}

/// ops-box and lab-box in `state`'s inventory, and the principal ci (role ops): its key and id.
pub(super) async fn furnish(state: &AppState) -> (PopKey, String) {
    let key = PopKey::generate();
    let jwk = jwk_of(&key);
    let id = state
        .db
        .run(move |s| {
            for (target, role) in [("ops-box", "ops"), ("lab-box", "lab")] {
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
                    name: target.into(),
                    kind: salsa_control::inventory::TargetKind::Ssh,
                    host: Some("10.9.8.7".into()),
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
                    roles: vec![role.into()],
                    tags: Vec::new(),
                }
                .check()
                .map_err(|e| anyhow::anyhow!(e))?;
                s.add_target(&entry, false, 1)?;
            }
            Ok(s.add_principal("ci", &jwk, &["ops".to_owned()], 1)?)
        })
        .await
        .unwrap();
    (key, id)
}

pub(super) struct Answer {
    pub(super) status: StatusCode,
    pub(super) headers: HeaderMap,
    pub(super) body: String,
}

impl Answer {
    pub(super) fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| panic!("not JSON: {}", self.body))
    }

    fn www(&self) -> &str {
        self.headers
            .get("www-authenticate")
            .map_or("", |v| v.to_str().unwrap())
    }
}

pub(super) async fn send(
    app: &Router,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Answer {
    let mut request = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        request = request.header(*k, *v);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body.to_vec())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    Answer {
        status,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    }
}

// ---------------------------------------------------------------------------------------------
// The token endpoint

/// A token request's parts, each changeable.
pub(super) struct TokenRequest<'a> {
    host: &'a str,
    principal: &'a str,
    key: &'a PopKey,
    proof_key: &'a PopKey,
    grant_type: Option<&'a str>,
    pub(super) assertion: Option<String>,
    proof: Option<String>,
    extra: Vec<(&'a str, String)>,
}

impl<'a> TokenRequest<'a> {
    pub(super) fn new(host: &'a str, principal: &'a str, key: &'a PopKey) -> Self {
        Self {
            host,
            principal,
            key,
            proof_key: key,
            grant_type: Some("client_credentials"),
            assertion: None,
            proof: None,
            extra: Vec::new(),
        }
    }

    fn endpoint(&self) -> String {
        format!("https://{}/oauth/token", self.host)
    }

    pub(super) fn assertion(&self) -> String {
        self.assertion.clone().unwrap_or_else(|| {
            assertion(
                self.key,
                self.principal,
                &self.endpoint(),
                now(),
                now() + 60,
                &random_jti(),
            )
        })
    }

    fn proof(&self) -> String {
        self.proof.clone().unwrap_or_else(|| {
            proof(
                self.proof_key,
                "POST",
                &self.endpoint(),
                now(),
                &random_jti(),
                None,
            )
        })
    }

    fn body(&self) -> String {
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        if let Some(g) = self.grant_type {
            form.append_pair("grant_type", g);
        }
        form.append_pair("client_assertion_type", ASSERTION_TYPE);
        form.append_pair("client_assertion", &self.assertion());
        for (k, v) in &self.extra {
            form.append_pair(k, v);
        }
        form.finish()
    }

    pub(super) async fn send(&self, app: &Router) -> Answer {
        let proof = self.proof();
        let mut h = vec![
            ("host", self.host),
            ("content-type", "application/x-www-form-urlencoded"),
        ];
        if !proof.is_empty() {
            h.push(("dpop", proof.as_str()));
        }
        send(app, "POST", "/oauth/token", &h, self.body().as_bytes()).await
    }
}

/// An OAuth error answer: the status, exactly `{"error", "error_description"}`, and the headers
/// every answer carries.
fn oauth_error(answer: &Answer, status: u16, error: &str) {
    assert_eq!(answer.status.as_u16(), status, "{}", answer.body);
    let body = answer.json();
    let keys: Vec<&String> = body.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["error", "error_description"], "{body}");
    assert_eq!(body["error"], error, "{body}");
    assert!(!body["error_description"].as_str().unwrap().is_empty());
    stored_never(answer);
}

fn stored_never(answer: &Answer) {
    assert_eq!(
        answer.headers["cache-control"], "no-store",
        "{}",
        answer.body
    );
    assert!(
        answer.headers["content-type"]
            .to_str()
            .unwrap()
            .starts_with("application/json"),
        "{:?}",
        answer.headers
    );
}

#[tokio::test]
async fn token_endpoint_follows_the_rules() {
    for dev in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (state, key, sub, name, host) = if dev {
            let (state, key) = dev_state(dir.path()).await;
            (state, key, "dev".to_owned(), "dev", DEV_HOST)
        } else {
            let (state, key, id) = login_state(dir.path()).await;
            (state, key, id, "ci", LOGIN_HOST)
        };
        let edge = state.tickets.edge().to_owned();
        let app = crate::http::router(state);
        let request = || TokenRequest::new(host, name, &key);

        // 200: exactly the token, its type and its life, never stored; the token's claims, bound
        // to the proof's key, which needn't be the assertion's.
        let other = PopKey::generate();
        let answer = TokenRequest {
            proof_key: &other,
            ..request()
        }
        .send(&app)
        .await;
        assert_eq!(answer.status, StatusCode::OK, "{dev}: {}", answer.body);
        stored_never(&answer);
        let body = answer.json();
        let keys: Vec<&String> = body.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["access_token", "token_type", "expires_in"]);
        assert_eq!(
            (&body["token_type"], &body["expires_in"]),
            (&json!("DPoP"), &json!(600))
        );
        let token = body["access_token"].as_str().unwrap();
        let claims = salsa_control::oauth::access::claims_unverified(token);
        assert_eq!(claims["aud"], edge.as_str());
        assert_eq!(claims["sub"], sub.as_str());
        assert_eq!(claims["cnf"], json!({"jkt": other.thumbprint()}));
        let time =
            |c: &str| salsa_control::store::parse_rfc3339(claims[c].as_str().unwrap()).unwrap();
        assert_eq!(time("exp") - time("iat"), 600);
        assert!((time("iat") - now()).abs() <= 2);
        assert_eq!(claims["jti"].as_str().unwrap().len(), 22);

        // 405 for any other method, and still never stored.
        for method in ["GET", "PUT", "DELETE"] {
            let answer = send(&app, method, "/oauth/token", &[("host", host)], b"").await;
            oauth_error(&answer, 405, "invalid_request");
            assert_eq!(answer.headers["allow"], "POST");
        }

        // The order. 1: the body, over 8 KiB (413), or not a form, or a parameter twice (400),
        // whatever else is wrong.
        let mut big = TokenRequest {
            grant_type: Some("password"),
            proof: Some(String::new()),
            ..request()
        };
        big.extra.push(("pad", "a".repeat(8300)));
        oauth_error(&big.send(&app).await, 413, "invalid_request");
        let h = [("host", host)];
        oauth_error(
            &send(&app, "POST", "/oauth/token", &h, b"\xff\xfe").await,
            400,
            "invalid_request",
        );
        let mut twice = TokenRequest {
            proof: Some(String::new()),
            ..request()
        };
        twice
            .extra
            .push(("grant_type", "client_credentials".into()));
        oauth_error(&twice.send(&app).await, 400, "invalid_request");
        // 2: the grant: none is invalid_request, another unsupported_grant_type.
        let no_grant = TokenRequest {
            grant_type: None,
            assertion: Some("bad".into()),
            proof: Some(String::new()),
            ..request()
        };
        oauth_error(&no_grant.send(&app).await, 400, "invalid_request");
        let password = TokenRequest {
            grant_type: Some("password"),
            assertion: Some("bad".into()),
            proof: Some(String::new()),
            ..request()
        };
        oauth_error(&password.send(&app).await, 400, "unsupported_grant_type");
        // Login mode's grants for hosted MCP clients reach their own checks, which
        // refuse any client authentication; --dev has neither.
        for grant in ["authorization_code", "refresh_token"] {
            let hosted = TokenRequest {
                grant_type: Some(grant),
                proof: Some(String::new()),
                ..request()
            };
            let answer = hosted.send(&app).await;
            if dev {
                oauth_error(&answer, 400, "unsupported_grant_type");
            } else {
                oauth_error(&answer, 401, "invalid_client");
            }
        }
        // 3: the assertion, before the proof: 401 invalid_client.
        for assertion in [
            "bad".to_owned(),
            assertion(
                &key,
                "nobody",
                &request().endpoint(),
                now(),
                now() + 60,
                &random_jti(),
            ),
            assertion(
                &other,
                name,
                &request().endpoint(),
                now(),
                now() + 60,
                &random_jti(),
            ),
            assertion(
                &key,
                name,
                "https://evil.example/oauth/token",
                now(),
                now() + 60,
                &random_jti(),
            ),
            assertion(
                &key,
                name,
                &request().endpoint(),
                now() - 200,
                now() - 120,
                &random_jti(),
            ),
            assertion(
                &key,
                name,
                &request().endpoint(),
                now(),
                now() + 400,
                &random_jti(),
            ),
        ] {
            let r = TokenRequest {
                assertion: Some(assertion),
                proof: Some(String::new()),
                ..request()
            };
            oauth_error(&r.send(&app).await, 401, "invalid_client");
        }
        let mut cid = request();
        cid.extra.push(("client_id", "someone-else".into()));
        oauth_error(&cid.send(&app).await, 401, "invalid_client");
        let mut cid = request();
        cid.extra.push(("client_id", name.into()));
        assert_eq!(cid.send(&app).await.status, StatusCode::OK);
        // Without client_assertion_type: missing.
        let bare = format!(
            "grant_type=client_credentials&client_assertion={}",
            request().assertion()
        );
        let p = request().proof();
        let answer = send(
            &app,
            "POST",
            "/oauth/token",
            &[("host", host), ("dpop", &p)],
            bare.as_bytes(),
        )
        .await;
        oauth_error(&answer, 401, "invalid_client");
        // The same assertion twice: replayed.
        let once = request().assertion();
        let first = TokenRequest {
            assertion: Some(once.clone()),
            ..request()
        };
        assert_eq!(first.send(&app).await.status, StatusCode::OK);
        let again = TokenRequest {
            assertion: Some(once),
            ..request()
        };
        oauth_error(&again.send(&app).await, 401, "invalid_client");
        // Each mode's principals only: --dev accepts dev alone, login mode refuses dev.
        let wrong_mode = if dev { "ci" } else { "dev" };
        let r = TokenRequest::new(host, wrong_mode, &key);
        oauth_error(&r.send(&app).await, 401, "invalid_client");

        // 4: the proof: none, two, another method or URL, a replay, a bad header: 400
        // invalid_dpop_proof.
        let endpoint = request().endpoint();
        let replayed = proof(&key, "POST", &endpoint, now(), "gate-jti", None);
        assert_eq!(
            TokenRequest {
                proof: Some(replayed.clone()),
                ..request()
            }
            .send(&app)
            .await
            .status,
            StatusCode::OK
        );
        for bad in [
            String::new(),
            "not a proof".to_owned(),
            proof(&key, "GET", &endpoint, now(), &random_jti(), None),
            proof(
                &key,
                "POST",
                "https://evil.example/oauth/token",
                now(),
                &random_jti(),
                None,
            ),
            proof(&key, "POST", &endpoint, now() - 120, &random_jti(), None),
            replayed,
            jws(
                &key,
                &json!({"typ": "JWT", "alg": "ES256", "jwk": key.jwk()}),
                &json!({"jti": random_jti(), "htm": "POST", "htu": endpoint, "iat": now()}),
            ),
        ] {
            let r = TokenRequest {
                proof: Some(bad),
                ..request()
            };
            oauth_error(&r.send(&app).await, 400, "invalid_dpop_proof");
        }
        let r = request();
        let (p1, p2) = (r.proof(), r.proof());
        let answer = send(
            &app,
            "POST",
            "/oauth/token",
            &[("host", host), ("dpop", &p1), ("dpop", &p2)],
            r.body().as_bytes(),
        )
        .await;
        oauth_error(&answer, 400, "invalid_dpop_proof");
        // An ath at the token endpoint is ignored.
        let with_ath = jws(
            &key,
            &json!({"typ": "dpop+jwt", "alg": "ES256", "jwk": key.jwk()}),
            &json!({"jti": random_jti(), "htm": "POST", "htu": endpoint, "iat": now(), "ath": "x"}),
        );
        let r = TokenRequest {
            proof: Some(with_ath),
            ..request()
        };
        assert_eq!(r.send(&app).await.status, StatusCode::OK);

        // The URL is the request's Host's: in login mode another authority is 421 first.
        if !dev {
            let r = TokenRequest::new("127.0.0.1:8444", name, &key);
            assert_eq!(r.send(&app).await.status, StatusCode::MISDIRECTED_REQUEST);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Agent requests

/// How a route answers a refusal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Api,
    Mcp,
    Probe,
}

const MCP_BODY: &str = r#"{"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{},"io.modelcontextprotocol/clientInfo":{"name":"salsa-test","version":"13"}}}}"#;

/// A route to try: its method, path, kind and body.
fn route(kind: Kind) -> (&'static str, &'static str, &'static [u8]) {
    match kind {
        Kind::Api => ("GET", "/api/v1/sessions", b""),
        Kind::Mcp => ("POST", "/mcp", MCP_BODY.as_bytes()),
        Kind::Probe => (
            "POST",
            "/api/dev/sessions/s-000000000000000000000000/probe",
            br#"{"op":"unshare"}"#,
        ),
    }
}

/// A request to the route of `kind` with `authorization` and `dpop` values (each repeatable)
/// and `extra` headers.
async fn agent_request(
    app: &Router,
    host: &str,
    kind: Kind,
    authorization: &[&str],
    dpop: &[&str],
    extra: &[(&str, &str)],
) -> Answer {
    let (method, path, body) = route(kind);
    let mut h = vec![
        ("host", host),
        ("content-type", "application/json"),
        ("accept", "application/json, text/event-stream"),
        ("mcp-protocol-version", "2026-07-28"),
        ("mcp-method", "server/discover"),
    ];
    h.extend(authorization.iter().map(|a| ("authorization", *a)));
    h.extend(dpop.iter().map(|d| ("dpop", *d)));
    h.extend_from_slice(extra);
    send(app, method, path, &h, body).await
}

/// A refusal: 401 with `www`, in the route's form.
fn refused(answer: &Answer, kind: Kind, www: &str, what: &str) {
    assert_eq!(
        answer.status,
        StatusCode::UNAUTHORIZED,
        "{kind:?} {what}: {}",
        answer.body
    );
    match kind {
        Kind::Api => {
            assert_eq!(answer.www(), www, "{kind:?} {what}");
            let body = answer.json();
            assert_eq!(body["error"]["code"], "unauthenticated", "{what}");
            assert!(!body["error"]["message"].as_str().unwrap().is_empty());
        }
        Kind::Mcp => {
            assert_eq!(answer.www(), www, "{kind:?} {what}");
            let body = answer.json();
            assert_eq!(body["error"]["code"], -32600, "{what}");
            assert!(body.get("id").is_none(), "{what}: {body}");
        }
        Kind::Probe => {
            assert!(!answer.body.is_empty(), "{what}");
            assert!(!answer.body.starts_with('{'), "plain text: {}", answer.body);
        }
    }
}

/// An access token for `sub`, by `state`'s keys, bound to `key`.
pub(super) fn token_for(state: &AppState, sub: &str, key: &PopKey) -> String {
    state
        .oauth
        .tokens
        .mint(sub, &key.thumbprint())
        .token
        .to_string()
}

#[tokio::test]
async fn agent_requests_need_a_dpop_bound_token() {
    let dir = tempfile::tempdir().unwrap();
    let (state, key) = dev_state(dir.path()).await;
    let token = token_for(&state, "dev", &key);
    // Tokens the checks refuse, each signed by this edge's access keys but the foreign one.
    let claims = |sub: &str, iat: i64, aud: &str| {
        json!({"aud": aud, "sub": sub, "jti": random_jti(),
               "iat": salsa_control::store::rfc3339(iat),
               "exp": salsa_control::store::rfc3339(iat + 600),
               "cnf": {"jkt": key.thumbprint()}})
    };
    let edge = state.tickets.edge().to_owned();
    let bad_claims =
        state
            .oauth
            .tokens
            .sign_claims(&claims("sp-0123456789abcdef01234567", now(), &edge));
    let expired = state
        .oauth
        .tokens
        .sign_claims(&claims("dev", now() - 700, &edge));
    let other_edge =
        state
            .oauth
            .tokens
            .sign_claims(&claims("dev", now(), "e-ffffffffffffffffffffffff"));
    // Another server's: another instance, on a store of its own. (Another node of this one, on
    // this store, is this server: its tokens are taken.)
    let elsewhere = tempfile::tempdir().unwrap();
    let foreign = {
        let other = dev_state(elsewhere.path()).await.0;
        token_for(&other, "dev", &key)
    };
    let mut changed = token.clone();
    changed.replace_range(40..41, if &token[40..41] == "A" { "B" } else { "A" });
    let app = crate::http::router(state);
    let thief = PopKey::generate();
    let url = |kind: Kind| format!("https://{DEV_HOST}{}", route(kind).1);
    let fresh = |kind: Kind, token: &str| {
        proof(
            &key,
            route(kind).0,
            &url(kind),
            now(),
            &random_jti(),
            Some(&ath(token)),
        )
    };

    for kind in [Kind::Api, Kind::Mcp, Kind::Probe] {
        let (method, _, _) = route(kind);
        let dpop = |t: &str| format!("DPoP {t}");
        let ok_auth = dpop(&token);
        // A valid token and proof reach the handler, as the dev principal.
        let answer = agent_request(
            &app,
            DEV_HOST,
            kind,
            &[&ok_auth],
            &[&fresh(kind, &token)],
            &[],
        )
        .await;
        match kind {
            Kind::Api => {
                assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
                assert_eq!(answer.json(), json!({"sessions": []}));
            }
            Kind::Mcp => {
                assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
                assert!(answer.json()["result"].is_object(), "{}", answer.body);
            }
            Kind::Probe => assert_eq!(
                (answer.status, answer.body.as_str()),
                (StatusCode::NOT_FOUND, "no such session")
            ),
        }

        // The token's checks, each with a fresh proof over the token sent.
        let checks: Vec<(Vec<String>, &str, &str)> = vec![
            (vec![], W0, "no Authorization"),
            (vec![ok_auth.clone(), ok_auth.clone()], W0, "two"),
            (vec![format!("Bearer {token}")], W0, "a Bearer token"),
            (vec![token.clone()], W0, "no scheme"),
            (vec![dpop("garbage")], WT, "garbage"),
            (vec![dpop(&changed)], WT, "a changed token"),
            (vec![dpop(&foreign)], WT, "another server's token"),
            (vec![dpop(&bad_claims)], WT, "a principal's sub in --dev"),
            (vec![dpop(&expired)], WT, "an expired token"),
            (vec![dpop(&other_edge)], WT, "another edge's aud"),
        ];
        for (auth, www, what) in checks {
            let sent = auth
                .first()
                .map_or("", |a| a.split_once(' ').map_or(a.as_str(), |(_, t)| t));
            let p = fresh(kind, sent);
            let auth: Vec<&str> = auth.iter().map(String::as_str).collect();
            let answer = agent_request(&app, DEV_HOST, kind, &auth, &[&p], &[]).await;
            refused(&answer, kind, www, what);
        }

        // The proof's checks, with the valid token.
        let header = json!({"typ": "dpop+jwt", "alg": "ES256", "jwk": key.jwk()});
        let payload = |htm: &str, htu: &str, iat: i64, ath: Option<String>| {
            let mut p = json!({"jti": random_jti(), "htm": htm, "htu": htu, "iat": iat});
            if let Some(a) = ath {
                p["ath"] = a.into();
            }
            p
        };
        let good_ath = Some(ath(&token));
        let mut padded = fresh(kind, &token);
        padded.push('=');
        let mut over = header.clone();
        over["pad"] = "x".repeat(9000).into();
        let mut with_d = key.jwk();
        with_d["d"] = "AAAA".into();
        let replay = fresh(kind, &token);
        assert_ne!(
            agent_request(&app, DEV_HOST, kind, &[&ok_auth], &[&replay], &[])
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );
        let proofs: Vec<(Vec<String>, &str)> = vec![
            (vec![], "missing"),
            (vec![fresh(kind, &token), fresh(kind, &token)], "two"),
            (vec!["garbage".into()], "malformed"),
            (vec![padded], "padding"),
            (
                vec![jws(
                    &key,
                    &over,
                    &payload(method, &url(kind), now(), good_ath.clone()),
                )],
                "over 8 KiB",
            ),
            (
                vec![jws(
                    &key,
                    &json!({"typ": "JWT", "alg": "ES256", "jwk": key.jwk()}),
                    &payload(method, &url(kind), now(), good_ath.clone()),
                )],
                "typ JWT",
            ),
            (
                vec![jws(
                    &key,
                    &json!({"typ": "dpop+jwt", "alg": "ES256", "jwk": with_d}),
                    &payload(method, &url(kind), now(), good_ath.clone()),
                )],
                "a jwk with d",
            ),
            (
                vec![jws(
                    &key,
                    &json!({"typ": "dpop+jwt", "alg": "ES256", "jwk": thief.jwk()}),
                    &payload(method, &url(kind), now(), good_ath.clone()),
                )],
                "a signature by another key than its jwk",
            ),
            (
                vec![jws(
                    &key,
                    &header,
                    &payload(method, &url(kind), now(), None),
                )],
                "no ath",
            ),
            (
                vec![jws(
                    &key,
                    &header,
                    &payload("PUT", &url(kind), now(), good_ath.clone()),
                )],
                "htm",
            ),
            (
                vec![jws(
                    &key,
                    &header,
                    &payload(
                        method,
                        &format!("https://{DEV_HOST}/api/v1/other"),
                        now(),
                        good_ath.clone(),
                    ),
                )],
                "htu",
            ),
            (
                vec![jws(
                    &key,
                    &header,
                    &payload(method, &url(kind), now() + 75, good_ath.clone()),
                )],
                "iat ahead",
            ),
            (
                vec![jws(
                    &key,
                    &header,
                    &payload(method, &url(kind), now() - 75, good_ath.clone()),
                )],
                "iat behind",
            ),
            (
                vec![jws(
                    &key,
                    &header,
                    &payload(method, &url(kind), now(), Some(ath("another"))),
                )],
                "ath",
            ),
            (
                vec![proof(
                    &thief,
                    method,
                    &url(kind),
                    now(),
                    &random_jti(),
                    good_ath.as_deref(),
                )],
                "another key: a stolen token",
            ),
            (vec![replay], "replayed"),
        ];
        for (dpop, what) in proofs {
            let dpop: Vec<&str> = dpop.iter().map(String::as_str).collect();
            let answer = agent_request(&app, DEV_HOST, kind, &[&ok_auth], &dpop, &[]).await;
            refused(&answer, kind, WP, what);
        }

        // A foreign Origin is refused before any token check: 403, token or not.
        for auth in [vec![], vec![ok_auth.as_str()]] {
            let p = fresh(kind, &token);
            let answer = agent_request(
                &app,
                DEV_HOST,
                kind,
                &auth,
                &[&p],
                &[("origin", "https://evil.example")],
            )
            .await;
            assert_eq!(
                answer.status,
                StatusCode::FORBIDDEN,
                "{kind:?}: {}",
                answer.body
            );
        }
    }
    // GET /mcp is still 405, before anything.
    let answer = send(&app, "GET", "/mcp", &[("host", DEV_HOST)], b"").await;
    assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED);

    // Login mode: the token's principal, with its roles; a removed principal's token is refused
    // (reason principal), its proof fresh.
    let dir = tempfile::tempdir().unwrap();
    let (state, key, sp) = login_state(dir.path()).await;
    let token = token_for(&state, &sp, &key);
    let db = state.db.clone();
    let app = crate::http::router(state);
    let auth = format!("DPoP {token}");
    let sessions = format!("https://{LOGIN_HOST}/api/v1/sessions");
    let open = |target: &str| {
        let p = proof(
            &key,
            "POST",
            &sessions,
            now(),
            &random_jti(),
            Some(&ath(&token)),
        );
        let body = json!({"target": target}).to_string();
        let (app, auth) = (app.clone(), auth.clone());
        async move {
            send(
                &app,
                "POST",
                "/api/v1/sessions",
                &[("host", LOGIN_HOST), ("authorization", &auth), ("dpop", &p)],
                body.as_bytes(),
            )
            .await
        }
    };
    // lab-box isn't ci's: not_found. ops-box is: the open gets as far as starting its adapter,
    // which doesn't exist here.
    let answer = open("lab-box").await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND, "{}", answer.body);
    let answer = open("ops-box").await;
    assert_eq!(
        answer.status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "{}",
        answer.body
    );
    assert_eq!(answer.json()["error"]["code"], "internal");
    // A dev token isn't a login-mode token.
    let dev_token = format!("DPoP {}", {
        let tokens = salsa_control::oauth::AccessTokens::new(
            Arc::new(salsa_control::shared::Memory::default()),
            Arc::new(salsa_control::oidc::SystemClock),
            "e-0123456789abcdef01234567",
            true,
        );
        tokens.mint("dev", &key.thumbprint()).token.to_string()
    });
    let p = proof(
        &key,
        "GET",
        &sessions,
        now(),
        &random_jti(),
        Some(&ath(&dev_token[5..])),
    );
    let answer = agent_request(&app, LOGIN_HOST, Kind::Api, &[&dev_token], &[&p], &[]).await;
    refused(&answer, Kind::Api, WT, "a dev token in login mode");
    // Login mode's /mcp: no token, two, or another scheme get the Bearer
    // challenge, then the DPoP one; a bad Bearer token gets Bearer's invalid_token; a DPoP refusal
    // keeps its own challenge, and a service principal's token and proof still reach the handler.
    let prm = format!("https://{LOGIN_HOST}/.well-known/oauth-protected-resource/mcp");
    let b0 = format!("Bearer resource_metadata=\"{prm}\", scope=\"mcp\"");
    let bt = format!("Bearer error=\"invalid_token\", resource_metadata=\"{prm}\"");
    let mcp_url = format!("https://{LOGIN_HOST}/mcp");
    let mcp_proof = |token: &str| {
        proof(
            &key,
            "POST",
            &mcp_url,
            now(),
            &random_jti(),
            Some(&ath(token)),
        )
    };
    for (auth, want, what) in [
        (vec![], vec![b0.as_str(), W0], "no Authorization"),
        (
            vec!["Bearer a", "Bearer b"],
            vec![b0.as_str(), W0],
            "two Authorization headers",
        ),
        (
            vec!["Basic dXNlcjpwYXNz"],
            vec![b0.as_str(), W0],
            "another scheme",
        ),
        (
            vec!["Bearer garbage"],
            vec![bt.as_str()],
            "a bad Bearer token",
        ),
        (
            vec!["bearer garbage"],
            vec![bt.as_str()],
            "bearer in lower case",
        ),
        (vec!["DPoP garbage"], vec![WT], "a bad DPoP token"),
    ] {
        let p = mcp_proof("garbage");
        let answer = agent_request(&app, LOGIN_HOST, Kind::Mcp, &auth, &[&p], &[]).await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{what}");
        let www: Vec<&str> = answer
            .headers
            .get_all("www-authenticate")
            .iter()
            .map(|v| v.to_str().unwrap())
            .collect();
        assert_eq!(www, want, "{what}");
        let body = answer.json();
        assert_eq!(body["error"]["code"], -32600, "{what}");
        assert!(body.get("id").is_none(), "{what}: {body}");
    }
    let answer = agent_request(
        &app,
        LOGIN_HOST,
        Kind::Mcp,
        &[&auth],
        &[&mcp_proof(&token)],
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    // /api/v1 never takes a Bearer token: the scheme refusal.
    let answer = agent_request(&app, LOGIN_HOST, Kind::Api, &["Bearer garbage"], &[], &[]).await;
    refused(&answer, Kind::Api, W0, "a Bearer token at /api/v1");
    assert_eq!(answer.headers.get_all("www-authenticate").iter().count(), 1);
    // Removed: refused, though the proof is fresh.
    db.run(|s| s.remove_principal("ci")).await.unwrap();
    for kind in [Kind::Api, Kind::Mcp] {
        let p = proof(
            &key,
            route(kind).0,
            &format!("https://{LOGIN_HOST}{}", route(kind).1),
            now(),
            &random_jti(),
            Some(&ath(&token)),
        );
        let answer = agent_request(&app, LOGIN_HOST, kind, &[&auth], &[&p], &[]).await;
        refused(&answer, kind, WT, "a removed principal");
    }
}

/// An agent's refused credential is audited as `credential.refused`,
/// with the check, why, the principal once the token's signature verified, and the address;
/// repeats are bounded, and a token that is missing or merely expired isn't audited.
#[tokio::test]
async fn refused_credentials_are_audited_and_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let (state, key) = dev_state(dir.path()).await;
    let token = token_for(&state, "dev", &key);
    let expired = {
        let claims = json!({"aud": state.tickets.edge(), "sub": "dev", "jti": random_jti(),
               "iat": salsa_control::store::rfc3339(now() - 700),
               "exp": salsa_control::store::rfc3339(now() - 100),
               "cnf": {"jkt": key.thumbprint()}});
        state.oauth.tokens.sign_claims(&claims)
    };
    let app = crate::http::router(state.clone());
    let peer = crate::Peer("198.51.100.7:40000".parse().unwrap());
    let auth = format!("DPoP {token}");
    // A valid token, three times with a proof that isn't one; then garbage for a token, and an
    // expired token, and no Authorization at all.
    for _ in 0..3 {
        let a = crate::PEER
            .scope(
                peer,
                agent_request(&app, DEV_HOST, Kind::Api, &[&auth], &["x.y.z"], &[]),
            )
            .await;
        assert_eq!(a.status, StatusCode::UNAUTHORIZED, "{}", a.body);
    }
    let fresh = |t: &str| {
        proof(
            &key,
            "GET",
            &format!("https://{DEV_HOST}/api/v1/sessions"),
            now(),
            &random_jti(),
            Some(&ath(t)),
        )
    };
    for (auth, t) in [
        ("DPoP garbage", "garbage"),
        (&*format!("DPoP {expired}"), &*expired),
    ] {
        let a = crate::PEER
            .scope(
                peer,
                agent_request(&app, DEV_HOST, Kind::Api, &[auth], &[&fresh(t)], &[]),
            )
            .await;
        assert_eq!(a.status, StatusCode::UNAUTHORIZED, "{}", a.body);
    }
    let a = agent_request(&app, DEV_HOST, Kind::Mcp, &[], &[], &[]).await;
    assert_eq!(a.status, StatusCode::UNAUTHORIZED, "{}", a.body);
    state.audit.written().await;
    let refused: Vec<(String, String, Value)> = state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "credential.refused")
        .map(|e| (e.actor, e.subject, e.detail))
        .collect();
    assert_eq!(
        refused,
        [
            (
                "dev".to_owned(),
                "198.51.100.7".to_owned(),
                json!({"check": "dpop", "reason": "malformed", "address": "198.51.100.7", "tries": 1})
            ),
            (
                "anonymous".to_owned(),
                "198.51.100.7".to_owned(),
                json!({"check": "token", "reason": "malformed", "address": "198.51.100.7", "tries": 1})
            ),
        ]
    );
}

/// At the token endpoint, a refused client assertion whose signature
/// verified and a refused proof are each audited as the principal's id (`sp-…`, not its name), as
/// every agent's entry is; one that names no principal as `anonymous`.
#[tokio::test]
async fn refused_client_assertions_are_audited_as_the_principals_id() {
    let dir = tempfile::tempdir().unwrap();
    let (state, key, id) = login_state(dir.path()).await;
    assert!(id.starts_with("sp-"), "{id}");
    let app = crate::http::router(state.clone());
    let request = || TokenRequest::new(LOGIN_HOST, "ci", &key);
    // The same assertion twice: replayed, after its signature verified.
    let once = request().assertion();
    let first = TokenRequest {
        assertion: Some(once.clone()),
        ..request()
    };
    assert_eq!(first.send(&app).await.status, StatusCode::OK);
    let again = TokenRequest {
        assertion: Some(once),
        ..request()
    };
    oauth_error(&again.send(&app).await, 401, "invalid_client");
    // A good assertion with no proof; then a principal that doesn't exist.
    let unproven = TokenRequest {
        proof: Some(String::new()),
        ..request()
    };
    oauth_error(&unproven.send(&app).await, 400, "invalid_dpop_proof");
    let nobody = TokenRequest::new(LOGIN_HOST, "nobody", &key);
    oauth_error(&nobody.send(&app).await, 401, "invalid_client");
    state.audit.written().await;
    let refused: Vec<(String, String, String)> = state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "credential.refused")
        .map(|e| {
            let check = e.detail["check"].as_str().unwrap_or_default().to_owned();
            let reason = e.detail["reason"].as_str().unwrap_or_default().to_owned();
            (e.actor, check, reason)
        })
        .collect();
    assert_eq!(
        refused,
        [
            (id.clone(), "client".to_owned(), "replayed".to_owned()),
            (id, "dpop".to_owned(), "missing".to_owned()),
            (
                "anonymous".to_owned(),
                "client".to_owned(),
                "client".to_owned()
            ),
        ]
    );
}

/// While the store is away, so that a proof's use can't be recorded,
/// an agent's call is refused 503 `store_away`, retryable, over REST, MCP and the dev probe, and a
/// token request 503 `temporarily_unavailable`: never 401, and nothing audited as a refused
/// credential. A store that failed otherwise is 500. Once it is back, the agent's next call works
/// with the token it had.
#[tokio::test]
async fn an_agent_s_call_while_the_store_is_away_is_store_away_not_unauthenticated() {
    a_call_while_the_store_cant_say(salsa_control::shared::Fault::Away).await;
}

/// The same while the store is busy, its write lock
/// held past the busy timeout (a commit stalled on the disk, a burst of writers): the agent's
/// call is told to try again, 503 `store_away` and `temporarily_unavailable`, never 500
/// `internal` or `server_error`, which say not to; and the same token works a moment later.
#[tokio::test]
async fn an_agent_s_call_while_the_store_is_busy_is_told_to_retry_not_internal() {
    a_call_while_the_store_cant_say(salsa_control::shared::Fault::Busy).await;
}

/// An agent's calls and its token request while the store fails as `fault` (away, or busy), which
/// passes: refused as that, retryable, and working again once the store does.
async fn a_call_while_the_store_cant_say(fault: salsa_control::shared::Fault) {
    use salsa_control::shared::{Fault, Faulty};
    assert_ne!(fault, Fault::Other, "a fault that passes");
    let dir = tempfile::tempdir().unwrap();
    let (mut state, key) = dev_state(dir.path()).await;
    let shared = Arc::new(Faulty::default());
    state.oauth = Arc::new(salsa_control::oauth::Oauth::on(
        shared.clone(),
        Arc::new(salsa_control::oidc::SystemClock),
        state.tickets.edge(),
        true,
    ));
    let token = token_for(&state, "dev", &key);
    let auth = format!("DPoP {token}");
    let app = crate::http::router(state.clone());
    let call = |kind: Kind| {
        let (method, path, _) = route(kind);
        let p = proof(
            &key,
            method,
            &format!("https://{DEV_HOST}{path}"),
            now(),
            &random_jti(),
            Some(&ath(&token)),
        );
        let (app, auth) = (app.clone(), auth.clone());
        async move { agent_request(&app, DEV_HOST, kind, &[&auth], &[&p], &[]).await }
    };

    shared.fail(Some(fault));
    for kind in [Kind::Api, Kind::Mcp, Kind::Probe] {
        let a = call(kind).await;
        assert_eq!(
            a.status,
            StatusCode::SERVICE_UNAVAILABLE,
            "{kind:?}: {}",
            a.body
        );
        assert_eq!(a.www(), "", "{kind:?}: no challenge");
        let body = a.json();
        let (code, retryable) = match kind {
            Kind::Mcp => {
                assert_eq!(body["error"]["code"], -32603, "{body}");
                (
                    &body["error"]["data"]["code"],
                    &body["error"]["data"]["retryable"],
                )
            }
            _ => (&body["error"]["code"], &body["error"]["retryable"]),
        };
        assert_eq!(
            (code, retryable),
            (&json!("store_away"), &json!(true)),
            "{kind:?}: {body}"
        );
        assert_eq!(
            body["error"]["message"],
            crate::api::STORE_AWAY,
            "{kind:?}: {body}"
        );
    }
    let answer = TokenRequest::new(DEV_HOST, "dev", &key).send(&app).await;
    oauth_error(&answer, 503, "temporarily_unavailable");

    // A store that failed otherwise: 500, not 401, and not retryable.
    shared.fail(Some(Fault::Other));
    let a = call(Kind::Api).await;
    assert_eq!(a.status, StatusCode::INTERNAL_SERVER_ERROR, "{}", a.body);
    assert_eq!(a.json()["error"]["code"], "internal");
    let answer = TokenRequest::new(DEV_HOST, "dev", &key).send(&app).await;
    oauth_error(&answer, 500, "server_error");

    // Back: the same token works, and a new one is issued.
    shared.fail(None);
    let a = call(Kind::Api).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    let a = call(Kind::Mcp).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    let answer = TokenRequest::new(DEV_HOST, "dev", &key).send(&app).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);

    state.audit.written().await;
    let refused = state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "credential.refused")
        .count();
    assert_eq!(
        refused, 0,
        "a store that couldn't say isn't a refused credential"
    );
}

/// Two nodes on one store. An agent's token minted on
/// node A, its call landing on node B, which never read A's key, while the store is away: B
/// can't tell whether A's key signed it, so the call is refused 503 `store_away`, retryable,
/// over REST, MCP and the dev probe, never 401, and nothing is audited as a refused credential.
/// With the store back, the same token works on B.
#[tokio::test]
async fn another_node_s_token_while_the_store_is_away_is_store_away_not_unauthenticated() {
    use salsa_control::shared::{Fault, Faulty};
    let dir = tempfile::tempdir().unwrap();
    let (mut state, key) = dev_state(dir.path()).await;
    let shared = Arc::new(Faulty::default());
    let clock = Arc::new(salsa_control::oidc::SystemClock);
    let node_a = salsa_control::oauth::Oauth::on(shared.clone(), clock.clone(), "e-nodea", true);
    // Node B: this edge, on the same store.
    state.oauth = Arc::new(salsa_control::oauth::Oauth::on(
        shared.clone(),
        clock,
        state.tickets.edge(),
        true,
    ));
    let token = node_a
        .tokens
        .mint("dev", &key.thumbprint())
        .token
        .to_string();
    let auth = format!("DPoP {token}");
    let app = crate::http::router(state.clone());
    let call = |kind: Kind| {
        let (method, path, _) = route(kind);
        let p = proof(
            &key,
            method,
            &format!("https://{DEV_HOST}{path}"),
            now(),
            &random_jti(),
            Some(&ath(&token)),
        );
        let (app, auth) = (app.clone(), auth.clone());
        async move { agent_request(&app, DEV_HOST, kind, &[&auth], &[&p], &[]).await }
    };

    shared.fail(Some(Fault::Away));
    for kind in [Kind::Api, Kind::Mcp, Kind::Probe] {
        let a = call(kind).await;
        assert_eq!(
            a.status,
            StatusCode::SERVICE_UNAVAILABLE,
            "{kind:?}: {}",
            a.body
        );
        assert_eq!(a.www(), "", "{kind:?}: no challenge");
        let body = a.json();
        let (code, retryable) = match kind {
            Kind::Mcp => (
                &body["error"]["data"]["code"],
                &body["error"]["data"]["retryable"],
            ),
            _ => (&body["error"]["code"], &body["error"]["retryable"]),
        };
        assert_eq!(
            (code, retryable),
            (&json!("store_away"), &json!(true)),
            "{kind:?}: {body}"
        );
    }

    // Back: the same token works on B.
    shared.fail(None);
    for kind in [Kind::Api, Kind::Mcp] {
        let a = call(kind).await;
        assert_eq!(a.status, StatusCode::OK, "{kind:?}: {}", a.body);
    }

    state.audit.written().await;
    let refused = state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "credential.refused")
        .count();
    assert_eq!(
        refused, 0,
        "a store that couldn't say isn't a refused credential"
    );
}

/// The store away on a cluster, a hosted client's token at `/mcp` in login mode: a
/// client token node A signed, sent to node B, which never read A's key, while the store is away,
/// is refused 503 `store_away`, retryable, with no Bearer challenge and nothing audited. With the
/// store back, B verifies it, and only then refuses it for its grant (none in B's store).
#[tokio::test]
async fn another_node_s_client_token_while_the_store_is_away_is_store_away_not_unauthenticated() {
    use salsa_control::oauth::client_token::{ClientTokens, Subject};
    use salsa_control::oauth::clients::Assurance;
    use salsa_control::shared::{Fault, Faulty};
    let dir = tempfile::tempdir().unwrap();
    let (mut state, _, _) = login_state(dir.path()).await;
    let shared = Arc::new(Faulty::default());
    let clock = Arc::new(salsa_control::oidc::SystemClock);
    let node_a = salsa_control::oauth::Oauth::on(shared.clone(), clock.clone(), "e-nodea", false);
    let resource = state.authz.as_ref().unwrap().resource.clone();
    // Node B: this edge's authorization server, on the same store.
    let node_b = salsa_control::oauth::Oauth::on(shared.clone(), clock.clone(), "e-nodeb", false);
    state.authz = Some(Arc::new(super::server::Server::new(
        &format!("https://{LOGIN_HOST}"),
        false,
        None,
        node_b.tokens.ring(),
        shared.clone(),
        clock.clone(),
    )));
    let subject = Subject {
        user: "u-0123456789abcdef01234567".into(),
        client_id: "app-b".into(),
        client: "mc-0123456789abcdef01234567".into(),
        grant: "g-0123456789abcdef01234567".into(),
        assurance: Assurance::Loopback,
    };
    let token = ClientTokens::new(clock, node_a.tokens.ring(), &resource)
        .mint(&subject)
        .token
        .to_string();
    let bearer = format!("Bearer {token}");
    let app = crate::http::router(state.clone());

    shared.fail(Some(Fault::Away));
    let a = super::hosted_tests::mcp(&app, &[&bearer], "tools/list", json!({})).await;
    assert_eq!(a.status, StatusCode::SERVICE_UNAVAILABLE, "{}", a.body);
    assert_eq!(a.www(), "", "no challenge");
    let body = a.json();
    assert_eq!(
        (
            &body["error"]["data"]["code"],
            &body["error"]["data"]["retryable"]
        ),
        (&json!("store_away"), &json!(true)),
        "{body}"
    );
    state.audit.written().await;
    let refused = state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "credential.refused")
        .count();
    assert_eq!(
        refused, 0,
        "a store that couldn't say isn't a refused credential"
    );

    // Back: B verifies A's signature, and refuses the token for its grant, not as a bad one.
    shared.fail(None);
    let a = super::hosted_tests::mcp(&app, &[&bearer], "tools/list", json!({})).await;
    assert_eq!(a.status, StatusCode::UNAUTHORIZED, "{}", a.body);
    assert!(a.body.contains("grant was revoked"), "{}", a.body);
}
