//! `return_to`, through the router, against a fake IdP
//! (discovery, a JWKS of salsa-control's RSA test key, and a token endpoint that signs an ID
//! token for the flow's nonce).

use std::sync::Mutex;

use axum::Router;
use axum::body::Body;
use axum::http::Request;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use salsa_control::oidc::http::{Http, Request as IdpRequest, Response as IdpResponse};
use serde_json::json;
use tower::ServiceExt;

use super::*;
use crate::EdgeConfig;

const ISSUER: &str = "https://idp.test/dex";
const PUBLIC: &str = "https://localhost:8444";
const HOST: &str = "localhost:8444";

/// The fake IdP: whether discovery works, and the nonce of the flow its token endpoint signs for.
struct Idp {
    discovery_ok: bool,
    nonce: Mutex<Option<String>>,
}

struct FakeHttp(Arc<Idp>);

fn key() -> RsaKeyPair {
    RsaKeyPair::from_der(include_bytes!("../../salsa-control/testdata/rsa-2048.der")).unwrap()
}

fn id_token(nonce: &str) -> String {
    let key = key();
    let now = store::now();
    let header = json!({"alg": "RS256", "typ": "JWT", "kid": "k1"});
    let claims = json!({
        "iss": ISSUER, "sub": "alice-sub", "aud": "salsa", "exp": now + 3600, "iat": now,
        "nonce": nonce, "email": "alice@example.test", "email_verified": true, "name": "Alice",
    });
    let signed = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let mut sig = vec![0; key.public().modulus_len()];
    key.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        signed.as_bytes(),
        &mut sig,
    )
    .unwrap();
    format!("{signed}.{}", URL_SAFE_NO_PAD.encode(sig))
}

impl Http for FakeHttp {
    fn send(
        &self,
        request: IdpRequest,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<IdpResponse, String>> + Send + '_>> {
        let idp = self.0.clone();
        Box::pin(async move {
            let url = request.url.to_string();
            let (status, body) = if request.post.is_some() {
                let nonce = idp.nonce.lock().unwrap().clone().unwrap_or_default();
                (
                    200,
                    json!({"access_token": "at", "token_type": "bearer",
                           "id_token": id_token(&nonce)}),
                )
            } else if url == format!("{ISSUER}/.well-known/openid-configuration")
                && idp.discovery_ok
            {
                (
                    200,
                    json!({
                        "issuer": ISSUER,
                        "authorization_endpoint": format!("{ISSUER}/auth"),
                        "token_endpoint": format!("{ISSUER}/token"),
                        "jwks_uri": format!("{ISSUER}/keys"),
                        "response_types_supported": ["code"],
                        "id_token_signing_alg_values_supported": ["RS256"],
                        "code_challenge_methods_supported": ["S256"],
                    }),
                )
            } else if url == format!("{ISSUER}/keys") {
                let c: ring::rsa::PublicKeyComponents<Vec<u8>> = key().public().into();
                (
                    200,
                    json!({"keys": [{"kty": "RSA", "use": "sig", "alg": "RS256", "kid": "k1",
                                     "n": URL_SAFE_NO_PAD.encode(&c.n),
                                     "e": URL_SAFE_NO_PAD.encode(&c.e)}]}),
                )
            } else {
                (500, json!({}))
            };
            Ok(IdpResponse {
                status,
                body: Zeroizing::new(body.to_string().into_bytes()),
            })
        })
    }
}

/// Login mode's router, its OIDC client talking to the fake IdP.
async fn login_app(discovery_ok: bool) -> (Router, Arc<Idp>, tempfile::TempDir) {
    let (state, idp, root) = login_world(discovery_ok).await;
    (crate::http::router(state), idp, root)
}

/// [`login_app`]'s state.
async fn login_world(discovery_ok: bool) -> (AppState, Arc<Idp>, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    let idp = Arc::new(Idp {
        discovery_ok,
        nonce: Mutex::new(None),
    });
    let state = login_node(root.path(), None, idp.clone()).await;
    (state, idp, root)
}

/// A node in `root`, its OIDC client talking to `idp`: on its own store, or another node's
/// (`store`, its own name), its flows held in the store as `salsa serve`'s are.
async fn login_node(
    root: &std::path::Path,
    store: Option<(&std::path::Path, &str)>,
    idp: Arc<Idp>,
) -> AppState {
    let settings = Arc::new(oidc::Settings {
        issuer: ISSUER.into(),
        client_id: "salsa".into(),
        client_secret: oidc::ClientSecret::new(b"s".to_vec()),
        scopes: vec!["openid".into(), "email".into()],
        extra_roots: Vec::new(),
    });
    let mut targets = crate::config::Config {
        oidc: Some(crate::config::Oidc(settings.clone())),
        ..crate::config::Config::default()
    };
    if let Some((store, name)) = store {
        targets.store.location = Some(salsa_control::store::Location::File(store.to_path_buf()));
        targets.node.name = Some(name.to_owned());
    }
    let config = EdgeConfig {
        web_root: Some(root.to_path_buf()),
        state_dir: root.join("state"),
        public_url: Some(PUBLIC.into()),
        targets,
        dev: false,
        ..EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let mut state = crate::test_state(config, supervisor).await;
    let login = Login::with_http(PUBLIC, Some((settings, Box::new(FakeHttp(idp)))), 3600)
        .unwrap()
        .on(Arc::new(state.db.clone()));
    state.login = Some(Arc::new(login));
    state
}

/// An answer: its status, `Location`, `Set-Cookie`s and body.
struct Answer {
    status: StatusCode,
    location: String,
    cookies: Vec<String>,
    body: String,
    ctype: String,
}

async fn get(app: &Router, uri: &str, cookie: Option<&str>) -> Answer {
    let mut request = Request::get(uri)
        .header("host", HOST)
        .header("sec-fetch-site", "same-origin");
    if let Some(c) = cookie {
        request = request.header("cookie", c);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let headers = response.headers().clone();
    let text = |name| {
        headers
            .get(name)
            .map(|v: &HeaderValue| v.to_str().unwrap().to_owned())
            .unwrap_or_default()
    };
    let (location, ctype) = (text(LOCATION), text(CONTENT_TYPE));
    let cookies = headers
        .get_all(SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap().to_owned())
        .collect();
    let status = response.status();
    let bytes = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes();
    Answer {
        status,
        location,
        cookies,
        body: String::from_utf8_lossy(&bytes).into_owned(),
        ctype,
    }
}

/// The value the answer's `Set-Cookie` gives `name`, and the whole header.
fn set(answer: &Answer, name: &str) -> Option<(String, String)> {
    answer.cookies.iter().find_map(|c| {
        let value = c.strip_prefix(&format!("{name}="))?;
        Some((value.split(';').next().unwrap().to_owned(), c.clone()))
    })
}

/// A started sign-in's authorization request parameters.
fn params(location: &str) -> std::collections::HashMap<String, String> {
    url::Url::parse(location)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

/// `/auth/oidc/start` with `query`, then the callback with the flow's state (or `state`); the
/// callback's answer, and the start's.
async fn sign_in(
    app: &Router,
    idp: &Idp,
    query: &str,
    tamper: impl Fn(&str) -> Option<String>,
    state: Option<&str>,
) -> (Answer, Answer) {
    let started = get(app, &format!("/auth/oidc/start{query}"), None).await;
    assert_eq!(started.status, StatusCode::SEE_OTHER, "{}", started.body);
    assert!(started.location.starts_with(&format!("{ISSUER}/auth?")));
    let p = params(&started.location);
    *idp.nonce.lock().unwrap() = Some(p["nonce"].clone());
    let (login, _) = set(&started, LOGIN_COOKIE).unwrap();
    let mut cookie = format!("{LOGIN_COOKIE}={login}");
    let back = set(&started, RETURN_COOKIE).map(|(v, _)| v);
    if let Some(value) = tamper(back.as_deref().unwrap_or("")).or(back) {
        cookie.push_str(&format!("; {RETURN_COOKIE}={value}"));
    }
    let state = state.map_or_else(|| p["state"].clone(), str::to_owned);
    let callback = get(
        app,
        &format!("/auth/oidc/callback?state={state}&code=the-code"),
        Some(&cookie),
    )
    .await;
    (callback, started)
}

fn cleared(answer: &Answer) -> bool {
    answer
        .cookies
        .iter()
        .any(|c| c == "__Host-salsa_return=; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=0")
}

#[test]
fn return_to_is_a_path_under_app() {
    for ok in [
        "/app/",
        "/app/targets/dev-ssh",
        "/app/targets/dev-ssh?x=1&y=%2F",
        "/app/?q=a..b",
        "/app/a.b/c..d",
        "/app/x?next=/../y",
    ] {
        assert!(valid_return_to(ok), "{ok}");
    }
    let long = format!("/app/{}", "a".repeat(1020));
    for bad in [
        "",
        "/app",
        "/apps/",
        "/",
        "app/",
        "//evil.example/app/",
        "https://evil.example/app/",
        "/app//x",
        "/app/x#y",
        "/app/x\\y",
        "/app/a b",
        "/app/\u{e9}",
        "/app/../index.html",
        "/app/./x",
        "/app/x/..",
        "/app/%2e%2e/x",
        "/app/.%2E/x",
        "/app/%2E/x",
        "/app/%2F%2Fevil.example",
        "/app/%2f/x",
        "/app/x%5Cy",
        "/app/x%5c",
        "/app/\u{7f}",
        long.as_str(),
    ] {
        assert!(!valid_return_to(bad), "{bad:?}");
    }
    assert!(valid_return_to(&format!("/app/{}", "a".repeat(1019))));
}

#[tokio::test]
async fn oidc_return_to_brings_the_browser_back_to_the_app() {
    let (app, idp, _root) = login_app(true).await;
    // A bad return_to is 400, plain text, and starts nothing.
    for bad in [
        "",
        "%2F%2Fevil.example%2Fapp%2F",
        "https%3A%2F%2Fevil.example%2Fapp%2F",
        "%2Fapp",
        "%2Fapp%2F..%2Findex.html",
        "%2Fapp%2Fx%5Cy",
        "%2Fapp%2F%2F",
        "%2Fapp%2Fa+b",
        "%2Fapp%2F%252F%252Fevil.example",
    ] {
        let a = get(&app, &format!("/auth/oidc/start?return_to={bad}"), None).await;
        assert_eq!(a.status, StatusCode::BAD_REQUEST, "{bad}");
        assert!(a.ctype.starts_with("text/plain"), "{bad}");
        assert_eq!(a.body, "return_to must be a path under /app/");
        assert!(a.cookies.is_empty(), "{bad}");
    }

    // A valid one: the return cookie, then success to its path, the cookie cleared.
    let path = "/app/targets/dev-ssh?x=1";
    let none = |_: &str| None;
    let (done, started) = sign_in(
        &app,
        &idp,
        "?return_to=%2Fapp%2Ftargets%2Fdev-ssh%3Fx%3D1&other=1",
        none,
        None,
    )
    .await;
    let (value, header) = set(&started, RETURN_COOKIE).expect("the return cookie");
    assert_eq!(URL_SAFE_NO_PAD.decode(&value).unwrap(), path.as_bytes());
    assert_eq!(
        header,
        format!("{RETURN_COOKIE}={value}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=3600")
    );
    assert_eq!(done.status, StatusCode::SEE_OTHER);
    assert_eq!(done.location, path);
    assert!(set(&done, SESSION_COOKIE).is_some_and(|(v, _)| !v.is_empty()));
    assert!(cleared(&done));

    // A failure goes to the app's sign-in with its code, and clears the cookie.
    let (failed, _) = sign_in(&app, &idp, "?return_to=%2Fapp%2F", none, Some("wrong")).await;
    assert_eq!(failed.status, StatusCode::SEE_OTHER);
    assert_eq!(failed.location, "/app/sign-in?login_error=login_expired");
    assert!(cleared(&failed));
    assert!(set(&failed, SESSION_COOKIE).is_none());

    // A cookie that is no longer a valid path is as none, and is cleared.
    let evil = |_: &str| Some(URL_SAFE_NO_PAD.encode("//evil.example/"));
    let (done, _) = sign_in(&app, &idp, "?return_to=%2Fapp%2F", evil, None).await;
    assert_eq!(
        (done.status, done.location.as_str()),
        (StatusCode::SEE_OTHER, "/")
    );
    assert!(cleared(&done));
    let garbage = |_: &str| Some("%%%".to_owned());
    let (failed, _) = sign_in(&app, &idp, "?return_to=%2Fapp%2F", garbage, Some("x")).await;
    assert_eq!(failed.location, "/?login_error=login_expired");
    assert!(cleared(&failed));

    // Without return_to, everything is as before: no return cookie, success to /, a failure to
    // /?login_error=CODE.
    let (done, started) = sign_in(&app, &idp, "", none, None).await;
    assert!(set(&started, RETURN_COOKIE).is_none());
    assert_eq!(
        (done.status, done.location.as_str()),
        (StatusCode::SEE_OTHER, "/")
    );
    assert!(!cleared(&done));
    let (failed, _) = sign_in(&app, &idp, "", none, Some("x")).await;
    assert_eq!(failed.location, "/?login_error=login_expired");
    assert!(!cleared(&failed));

    // The start's own failure (discovery), with a valid return_to: to the app's sign-in.
    let (app, _idp, _root) = login_app(false).await;
    let a = get(&app, "/auth/oidc/start?return_to=%2Fapp%2F", None).await;
    assert_eq!(a.status, StatusCode::SEE_OTHER);
    assert_eq!(a.location, "/app/sign-in?login_error=login_failed");
    let a = get(&app, "/auth/oidc/start", None).await;
    assert_eq!(a.location, "/?login_error=login_failed");
}

/// A passkey sign-in with `soft`: the finish's answer.
async fn passkey_sign_in(
    app: &Router,
    soft: &mut salsa_control::passkey::soft::SoftPasskey,
) -> crate::app_api::tests::Answer {
    use crate::app_api::tests::call;
    let so = [
        ("host", HOST.to_owned()),
        ("sec-fetch-site", "same-origin".to_owned()),
    ];
    let started = call(app, "POST", "/auth/passkey/start", &so, Some("{}".into())).await;
    let assertion = soft.sign_in(&started.json["publicKey"]);
    let body = json!({"ceremony": started.json["ceremony"], "credential": assertion});
    call(
        app,
        "POST",
        "/auth/passkey/finish",
        &so,
        Some(body.to_string()),
    )
    .await
}

/// While alice is turned off she has no roles and no session, her OIDC
/// sign-in fails with `login_disabled` and makes no session, her passkey's verified sign-in is
/// 403 with no cookie, and her hosted client's grant and her connector token are refused. Turned
/// on again, she signs in both ways, and her roles and her agents' access are back.
#[tokio::test]
async fn a_user_turned_off_has_no_roles_no_session_and_no_sign_in() {
    use salsa_control::Store;
    use salsa_control::oauth::clients::Assurance;
    use salsa_control::oauth::connector::{ConnectorTokens, Mint, Reason};
    use salsa_control::people::UserSettings;
    let (state, idp, _root) = login_world(true).await;
    let app = crate::http::router(state.clone());
    state
        .db
        .run(|s| {
            let entry = crate::app_api::tests::target_input("dev-ssh", "ssh", &["ops"])
                .check()
                .map_err(|e| anyhow!(e))?;
            s.add_target(&entry, false, 1)?;
            s.grant("alice@example.test", "ops", 1)
        })
        .await
        .unwrap();

    // alice signs in through the IdP, and adds a passkey.
    let (callback, _) = sign_in(&app, &idp, "?return_to=/app/", |_| None, None).await;
    assert_eq!(callback.location, "/app/");
    let (token, _) = set(&callback, SESSION_COOKIE).unwrap();
    let cookie = format!("{SESSION_COOKIE}={token}");
    let browser = [
        ("host", HOST.to_owned()),
        ("sec-fetch-site", "same-origin".to_owned()),
        ("cookie", cookie.clone()),
    ];
    let started = crate::app_api::tests::call(
        &app,
        "POST",
        "/api/v1/me/passkeys/registrations",
        &browser,
        None,
    )
    .await;
    let (mut soft, credential) =
        salsa_control::passkey::soft::SoftPasskey::register(&started.json["publicKey"], PUBLIC);
    let body = json!({"ceremony": started.json["ceremony"], "credential": credential});
    let created = crate::app_api::tests::call(
        &app,
        "POST",
        "/api/v1/me/passkeys",
        &browser,
        Some(body.to_string()),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
    // Her agents: a hosted client's grant, and a connector token.
    let connectors = Arc::new(ConnectorTokens::new(
        Arc::new(oidc::SystemClock),
        &format!("{PUBLIC}/mcp"),
    ));
    let mint = Mint {
        name: "demo".into(),
        tools: vec!["session_open".into()],
        targets: vec!["dev-ssh".into()],
        ttl_s: 3600,
    };
    let c = connectors.clone();
    let (alice, grant, connector) = state
        .db
        .run(move |s| {
            let alice = s
                .list_users()?
                .into_iter()
                .find(|(u, _)| u.email.as_deref() == Some("alice@example.test"))
                .unwrap()
                .0
                .id;
            let client = s
                .add_client(
                    "demo-app",
                    "Demo",
                    &["https://app.example/cb".to_owned()],
                    1,
                )
                .map_err(|e| anyhow!("{e:?}"))?;
            let (grant, _) = s.consent(&alice, &client, Assurance::Registered, None, 1)?;
            let minted = c.mint(s, &alice, &mint)?.map_err(|e| anyhow!("{e:?}"))?;
            Ok((alice, grant, minted.token))
        })
        .await
        .unwrap();
    let (a, g, t, c) = (
        alice.clone(),
        grant.clone(),
        connector.clone(),
        connectors.clone(),
    );
    let access = move |s: &mut Store| -> anyhow::Result<(Vec<String>, bool, Result<(), Reason>)> {
        Ok((
            s.roles_of(&a)?,
            s.live_grant(&g.id, &a, &g.client)?.is_some(),
            c.check(s, &t)?.map(|_| ()).map_err(|r| r.reason),
        ))
    };
    let check = access.clone();
    assert_eq!(
        state.db.run(move |s| check(s)).await.unwrap(),
        (vec!["ops".to_owned()], true, Ok(()))
    );

    // Turned off.
    let set_off = |disabled: bool| {
        let alice = alice.clone();
        move |s: &mut Store| {
            Ok(s.put_user_settings(
                &alice,
                &UserSettings {
                    roles: vec!["ops".into()],
                    disabled,
                },
                "u-admin",
                None,
                store::now(),
                |_, _| Ok::<(), ()>(()),
            )?
            .unwrap())
        }
    };
    state.db.run(set_off(true)).await.unwrap();
    let check = access.clone();
    assert_eq!(
        state.db.run(move |s| check(s)).await.unwrap(),
        (vec![], false, Err(Reason::Disabled))
    );
    let t = token.clone();
    assert!(
        state
            .db
            .run(move |s| s.session(&t, store::now()))
            .await
            .unwrap()
            .is_none()
    );
    let me = crate::app_api::tests::call(&app, "GET", "/api/v1/me", &browser, None).await;
    assert_eq!(me.status, StatusCode::UNAUTHORIZED);
    // The OIDC sign-in: login_disabled, no session (her row is updated).
    let (callback, _) = sign_in(&app, &idp, "?return_to=/app/", |_| None, None).await;
    assert_eq!(callback.location, "/app/sign-in?login_error=login_disabled");
    assert!(
        set(&callback, SESSION_COOKIE).is_none(),
        "{:?}",
        callback.cookies
    );
    let (callback, _) = sign_in(&app, &idp, "", |_| None, None).await;
    assert_eq!(callback.location, "/?login_error=login_disabled");
    // The passkey sign-in: 403, no cookie.
    let finished = passkey_sign_in(&app, &mut soft).await;
    assert_eq!(finished.status, StatusCode::FORBIDDEN, "{finished:?}");
    assert_eq!(
        finished.json["error"]["message"],
        "an admin has turned off this account"
    );

    // On again: both sign-ins work, and the roles and the agents' access are back.
    state.db.run(set_off(false)).await.unwrap();
    let (callback, _) = sign_in(&app, &idp, "?return_to=/app/", |_| None, None).await;
    assert_eq!(callback.location, "/app/");
    assert!(set(&callback, SESSION_COOKIE).is_some());
    let before = state
        .db
        .run({
            let alice = alice.clone();
            move |s| Ok(s.user(&alice)?.unwrap().last_login_at)
        })
        .await
        .unwrap();
    let finished = passkey_sign_in(&app, &mut soft).await;
    assert_eq!(finished.status, StatusCode::NO_CONTENT, "{finished:?}");
    let after = state
        .db
        .run({
            let alice = alice.clone();
            move |s| Ok(s.user(&alice)?.unwrap().last_login_at)
        })
        .await
        .unwrap();
    assert!(after >= before, "a passkey sign-in sets last_login_at");
    let check = access.clone();
    assert_eq!(
        state.db.run(move |s| check(s)).await.unwrap(),
        (vec!["ops".to_owned()], true, Ok(()))
    );
}

/// The audit log's entries from `from` on: actor, action, subject and detail.
async fn audited(
    state: &AppState,
    from: usize,
) -> Vec<(String, String, String, serde_json::Value)> {
    state.audit.written().await;
    let all = state.db.run(|s| s.audit_entries(0)).await.unwrap();
    all.into_iter()
        .skip(from)
        .map(|e| (e.actor, e.action, e.subject, e.detail))
        .collect()
}

/// Through the router, from the addresses the requests came from, an
/// OIDC sign-in, a failed one, a passkey added, a passkey sign-in, failed ones (bounded), a
/// step-up confirmed and one that failed, an expired session, a sign-out and a passkey removed
/// each leave their entry, and the chain verifies with them.
#[tokio::test]
async fn sign_ins_sign_outs_and_passkeys_are_audited_with_their_address() {
    use crate::app_api::tests::call;
    let (state, idp, _root) = login_world(true).await;
    let app = crate::http::router(state.clone());
    let from = |ip: &str| crate::Peer(std::net::SocketAddr::new(ip.parse().unwrap(), 50_000));
    let start = state.db.run(|s| s.audit_entries(0)).await.unwrap().len();

    // An OIDC sign-in, and one whose state isn't the flow's.
    let (callback, _) = crate::PEER
        .scope(from("192.0.2.10"), sign_in(&app, &idp, "", |_| None, None))
        .await;
    let (token, _) = set(&callback, SESSION_COOKIE).unwrap();
    let (bad, _) = crate::PEER
        .scope(
            from("192.0.2.11"),
            sign_in(&app, &idp, "", |_| None, Some("not-the-flows")),
        )
        .await;
    assert_eq!(bad.location, "/?login_error=login_expired");
    let got = audited(&state, start).await;
    assert_eq!(got.len(), 2, "{got:?}");
    let alice = got[0].0.clone();
    assert!(alice.starts_with("u-"), "{got:?}");
    let session = got[0].2.clone();
    assert!(session.starts_with("ls-"), "{got:?}");
    assert_eq!(
        got[0],
        (
            alice.clone(),
            "login.signed_in".into(),
            session.clone(),
            json!({"method": "oidc", "address": "192.0.2.10"})
        )
    );
    let (actor, action, subject, detail) = got[1].clone();
    assert_eq!(
        (actor.as_str(), action.as_str(), subject.as_str()),
        ("anonymous", "login.failed", "192.0.2.11")
    );
    assert_eq!(
        (&detail["method"], &detail["address"], &detail["tries"]),
        (&json!("oidc"), &json!("192.0.2.11"), &json!(1))
    );
    assert!(
        detail["reason"].as_str().is_some_and(|r| !r.is_empty()),
        "{detail}"
    );

    // A passkey added, and a sign-in with it.
    let browser = [
        ("host", HOST.to_owned()),
        ("sec-fetch-site", "same-origin".to_owned()),
        ("cookie", format!("{SESSION_COOKIE}={token}")),
    ];
    let at = |ip: &'static str| from(ip);
    let started = crate::PEER
        .scope(
            at("192.0.2.10"),
            call(
                &app,
                "POST",
                "/api/v1/me/passkeys/registrations",
                &browser,
                None,
            ),
        )
        .await;
    let (mut soft, credential) =
        salsa_control::passkey::soft::SoftPasskey::register(&started.json["publicKey"], PUBLIC);
    let body = json!({"ceremony": started.json["ceremony"], "credential": credential});
    let created = crate::PEER
        .scope(
            at("192.0.2.10"),
            call(
                &app,
                "POST",
                "/api/v1/me/passkeys",
                &browser,
                Some(body.to_string()),
            ),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
    let passkey = created.json["id"].as_str().unwrap().to_owned();
    // The edge's queue writes its entries; the store writes a sign-in's with its session. Each is
    // written before the next of the other kind, so that the log's order is the requests'.
    state.audit.written().await;
    let finished = crate::PEER
        .scope(at("192.0.2.12"), passkey_sign_in(&app, &mut soft))
        .await;
    assert_eq!(finished.status, StatusCode::NO_CONTENT, "{finished:?}");
    // Ten failed tries in a row from one address: one entry now (the rest are counted into one
    // more when the run's window ends: `audit::tests`).
    let so = [
        ("host", HOST.to_owned()),
        ("sec-fetch-site", "same-origin".to_owned()),
    ];
    for _ in 0..10 {
        let body = json!({"ceremony": "nope", "credential": {}}).to_string();
        let a = crate::PEER
            .scope(
                at("192.0.2.13"),
                call(&app, "POST", "/auth/passkey/finish", &so, Some(body)),
            )
            .await;
        assert_eq!(a.status, StatusCode::UNAUTHORIZED, "{a:?}");
    }
    let got = audited(&state, start + 2).await;
    assert_eq!(got.len(), 3, "{got:?}");
    assert_eq!(
        got[0],
        (
            alice.clone(),
            "passkey.added".into(),
            passkey.clone(),
            json!({"address": "192.0.2.10"})
        )
    );
    assert_eq!(
        (got[1].0.as_str(), got[1].1.as_str(), &got[1].3),
        (
            alice.as_str(),
            "login.signed_in",
            &json!({"method": "passkey", "address": "192.0.2.12"})
        )
    );
    assert_eq!(
        got[2],
        (
            "anonymous".into(),
            "login.failed".into(),
            "192.0.2.13".into(),
            json!({"method": "passkey", "address": "192.0.2.13",
                   "reason": "no such sign-in in progress", "tries": 1})
        )
    );

    // A step-up confirmed, and one that fails.
    let a = call(&app, "POST", "/auth/step-up/start", &browser, None).await;
    let credential = soft.sign_in(&a.json["publicKey"]);
    let body = json!({"ceremony": a.json["ceremony"], "credential": credential}).to_string();
    let done = crate::PEER
        .scope(
            at("192.0.2.10"),
            call(&app, "POST", "/auth/step-up/finish", &browser, Some(body)),
        )
        .await;
    assert_eq!(done.status, StatusCode::NO_CONTENT, "{done:?}");
    let body = json!({"ceremony": "nope", "credential": {}}).to_string();
    let refused = crate::PEER
        .scope(
            at("192.0.2.10"),
            call(&app, "POST", "/auth/step-up/finish", &browser, Some(body)),
        )
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{refused:?}");
    state.audit.written().await;

    // A session that expired, found by its next request; then the sign-out, and the passkey's
    // removal.
    let (old, old_id) = state
        .db
        .run({
            let alice = alice.clone();
            move |s| {
                let then = store::now() - 400;
                let token = s.sign_in(None, &alice, Method::Passkey, 300, then, "192.0.2.14")?;
                let id = salsa_control::sessions::login_session_id(
                    &<sha2::Sha256 as sha2::Digest>::digest(token.expose().as_bytes()),
                );
                Ok((token.expose().to_owned(), id))
            }
        })
        .await
        .unwrap();
    let stale = [
        ("host", HOST.to_owned()),
        ("sec-fetch-site", "same-origin".to_owned()),
        ("cookie", format!("{SESSION_COOKIE}={old}")),
    ];
    let a = call(&app, "GET", "/api/v1/me", &stale, None).await;
    assert_eq!(a.status, StatusCode::UNAUTHORIZED, "{a:?}");
    let removed = crate::PEER
        .scope(
            at("192.0.2.10"),
            call(
                &app,
                "DELETE",
                &format!("/api/v1/me/passkeys/{passkey}"),
                &with_if_match(&browser),
                None,
            ),
        )
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{removed:?}");
    state.audit.written().await;
    let out = call(&app, "POST", "/auth/logout", &browser, None).await;
    assert_eq!(out.status, StatusCode::NO_CONTENT, "{out:?}");
    let got = audited(&state, start + 5).await;
    let want = [
        (
            alice.clone(),
            "step_up.confirmed".to_owned(),
            passkey.clone(),
            json!({"address": "192.0.2.10"}),
        ),
        (
            alice.clone(),
            "step_up.failed".to_owned(),
            "192.0.2.10".to_owned(),
            json!({"reason": "no such step-up in progress", "address": "192.0.2.10", "tries": 1}),
        ),
        (
            alice.clone(),
            "login.signed_in".to_owned(),
            old_id.clone(),
            json!({"method": "passkey", "address": "192.0.2.14"}),
        ),
        (
            alice.clone(),
            "login.ended".to_owned(),
            old_id,
            json!({"reason": "expired", "method": "passkey", "address": "192.0.2.14"}),
        ),
        (
            alice.clone(),
            "passkey.removed".to_owned(),
            passkey,
            json!({"address": "192.0.2.10"}),
        ),
        (
            alice.clone(),
            "login.ended".to_owned(),
            session,
            json!({"reason": "signed_out", "method": "oidc", "address": "192.0.2.10"}),
        ),
    ];
    assert_eq!(got, want);
    assert!(state.db.run(|s| s.audit_verify()).await.unwrap().is_ok());
}

/// `headers` with `If-Match: *`.
fn with_if_match(headers: &[(&'static str, String)]) -> Vec<(&'static str, String)> {
    let mut all = headers.to_vec();
    all.push(("if-match", "*".to_owned()));
    all
}

/// A sign-in started at one node finishes at another (each request of it may
/// reach any node behind a load balancer), and its login session is good at the first.
#[tokio::test]
async fn a_sign_in_started_at_one_node_finishes_at_another() {
    let root = tempfile::tempdir().unwrap();
    let idp = Arc::new(Idp {
        discovery_ok: true,
        nonce: Mutex::new(None),
    });
    let one = login_node(&root.path().join("1"), None, idp.clone()).await;
    let store = one.identity.store.file().unwrap().to_path_buf();
    let two = login_node(&root.path().join("2"), Some((&store, "n2")), idp.clone()).await;
    let (a1, a2) = (crate::http::router(one), crate::http::router(two));

    let started = get(&a1, "/auth/oidc/start?return_to=%2Fapp%2F", None).await;
    assert_eq!(started.status, StatusCode::SEE_OTHER, "{}", started.body);
    let p = params(&started.location);
    *idp.nonce.lock().unwrap() = Some(p["nonce"].clone());
    let (login, _) = set(&started, LOGIN_COOKIE).unwrap();
    let back = set(&started, RETURN_COOKIE).unwrap().0;
    let cookie = format!("{LOGIN_COOKIE}={login}; {RETURN_COOKIE}={back}");
    let callback = format!("/auth/oidc/callback?state={}&code=the-code", p["state"]);
    let done = get(&a2, &callback, Some(&cookie)).await;
    assert_eq!(
        (done.status, done.location.as_str()),
        (StatusCode::SEE_OTHER, "/app/"),
        "{}",
        done.body
    );
    let (session, _) = set(&done, SESSION_COOKIE).expect("signed in");
    let me = get(
        &a1,
        "/api/v1/me",
        Some(&format!("{SESSION_COOKIE}={session}")),
    )
    .await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.body);
    // The flow is spent: its callback again, at the first node, is refused.
    let again = get(&a1, &callback, Some(&cookie)).await;
    assert_eq!(again.location, "/app/sign-in?login_error=login_expired");
}
