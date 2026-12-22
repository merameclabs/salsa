//! Sign-ins by Guacamole's encrypted JSON, through the router: a blob posted to `/api/tokens`,
//! its token spent by a browser at `/?token=`, a blob in `/?data=`, each refusal and its audit
//! entry, the connections refused by name, and what the sign-in may reach.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderValue, Request};
use http_body_util::BodyExt;
use salsa_control::guacamole::json::{Key, seal};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::app_api::tests::{LOGIN_HOST, PIN, PUBLIC, SO, call, signed_in, target_input};
use crate::config::guacamole_json::{GuacamoleJson, SharedKey};
use crate::dialer::allow::{Cidr, Sandboxes};
use crate::{AppState, EdgeConfig};

const KEY: &str = "4c0b569e4c96df157eee1b65dd0e4d41";
const OTHER_KEY: &str = "00112233445566778899aabbccddeeff";
/// An OpenSSH host key, as a Guacamole connection's `host-key` holds it.
const HOST_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";

/// Login mode with `[guacamole_json]` (its connections may reach 10.0.0.0/8, from
/// `trusted_networks`), a target `dev-ssh` of role ops, and alice, an admin with ops.
async fn world(trusted: &[&str]) -> (AppState, Router, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    let (state, app) = node(&root, trusted, None).await;
    (state, app, root)
}

/// [`world`]'s node in `root`, on the store of `shared` (a node named `name`, as two nodes of a
/// cluster share one store) or its own.
async fn node(
    root: &tempfile::TempDir,
    trusted: &[&str],
    shared: Option<(&str, &std::path::Path)>,
) -> (AppState, Router) {
    let mut destinations = Sandboxes::default();
    destinations.cidrs.push(Cidr::parse("10.0.0.0/8").unwrap());
    let state_dir = match shared {
        Some((name, _)) => root.path().join(name).join("state"),
        None => root.path().join("state"),
    };
    let mut config = EdgeConfig {
        web_root: Some(root.path().to_path_buf()),
        state_dir,
        public_url: Some(PUBLIC.into()),
        targets: crate::config::Config {
            admin_roles: vec!["admin".into()],
            guacamole_json: Some(GuacamoleJson {
                key: Some(SharedKey(Arc::new(Key::from_hex(KEY).unwrap()))),
                trusted_networks: trusted.iter().map(|t| Cidr::parse(t).unwrap()).collect(),
                destinations,
                allow_no_expiry: false,
            }),
            ..crate::config::Config::default()
        },
        dev: false,
        ..EdgeConfig::default()
    };
    if let Some((name, store)) = shared {
        config.targets.store.location = Some(salsa_control::store::Location::File(store.into()));
        config.targets.node.name = Some(name.to_owned());
    }
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = crate::test_state(config, supervisor).await;
    if shared.is_some_and(|(name, _)| name != "a") {
        let app = crate::http::router(state.clone());
        return (state, app);
    }
    state
        .db
        .run(|s| {
            let entry = target_input("dev-ssh", "ssh", &["ops"])
                .check()
                .map_err(|e| anyhow::anyhow!(e))?;
            s.add_target(&entry, false, 1)?;
            Ok(())
        })
        .await
        .unwrap();
    let app = crate::http::router(state.clone());
    (state, app)
}

fn now_ms() -> i64 {
    salsa_control::store::now_ms() as i64
}

/// A JSON for `username` with an ssh connection `Web 1` at 10.0.0.5, pinned, its `expires`
/// given (or none), and `more` connections beside it.
fn json_of(username: &str, expires: Option<i64>, more: Value) -> String {
    let mut connections = json!({
        "Web 1": {"protocol": "ssh", "parameters": {
            "hostname": "10.0.0.5", "port": "22", "username": "deploy",
            "password": "s3cret-pass-1", "host-key": HOST_KEY,
        }},
    });
    for (k, v) in more.as_object().unwrap() {
        connections[k] = v.clone();
    }
    let mut j = json!({"username": username, "connections": connections});
    if let Some(expires) = expires {
        j["expires"] = json!(expires);
    }
    j.to_string()
}

fn blob(key: &str, json: &str) -> String {
    seal(&Key::from_hex(key).unwrap(), json.as_bytes())
}

/// `data=BLOB`, form-encoded.
fn form(blob: &str) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .append_pair("data", blob)
        .finish()
}

/// A plain answer: its status, its `Location` and `Set-Cookie`, and its body as JSON.
struct Plain {
    status: u16,
    location: Option<String>,
    cookie: Option<String>,
    json: Value,
}

async fn send(
    app: &Router,
    method: &str,
    uri: &str,
    body: Option<String>,
    cookie: Option<&str>,
) -> Plain {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("host", LOGIN_HOST);
    if body.is_some() {
        request = request.header("content-type", "application/x-www-form-urlencoded");
    }
    if let Some(cookie) = cookie {
        request = request.header("cookie", format!("__Host-salsa_session={cookie}"));
    }
    let response = app
        .clone()
        .oneshot(
            request
                .body(body.map_or_else(Body::empty, Body::from))
                .unwrap(),
        )
        .await
        .unwrap();
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .map(|v| v.to_str().unwrap().to_owned())
    };
    let location = header("location");
    let cookie = header("set-cookie").and_then(|c| {
        c.strip_prefix("__Host-salsa_session=")
            .map(|rest| rest.split(';').next().unwrap().to_owned())
    });
    let status = response.status().as_u16();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    Plain {
        status,
        location,
        cookie,
        json: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    }
}

async fn post(app: &Router, blob: &str) -> Plain {
    send(app, "POST", "/api/tokens", Some(form(blob)), None).await
}

/// The audit entries after the first `from`: actor, action, subject and detail.
async fn audited(state: &AppState, from: usize) -> Vec<(String, String, String, Value)> {
    state.audit.written().await;
    let all = state.db.run(|s| s.audit_entries(0)).await.unwrap();
    all.into_iter()
        .skip(from)
        .map(|e| (e.actor, e.action, e.subject, e.detail))
        .collect()
}

async fn audit_len(state: &AppState) -> usize {
    state.audit.written().await;
    state.db.run(|s| s.audit_entries(0)).await.unwrap().len()
}

/// Guacamole's failed sign-in.
fn invalid_login(a: &Plain) {
    assert_eq!(a.status, 403, "{:?}", a.json);
    assert_eq!(a.json["type"], "INVALID_CREDENTIALS", "{:?}", a.json);
    assert!(a.json.get("authToken").is_none());
}

/// A blob made by Guacamole's recipe gives a token, answered as Guacamole answers; a browser
/// that opens Salsa with it is signed in with Salsa's own cookie and lands in the connection's
/// workspace, as the JSON's username; the token is spent at its first use.
#[tokio::test]
async fn a_posted_blob_signs_a_browser_in() {
    let (state, app, _root) = world(&[]).await;
    let start = audit_len(&state).await;
    let made = post(
        &app,
        &blob(KEY, &json_of("carol", Some(now_ms() + 60_000), json!({}))),
    )
    .await;
    assert_eq!(made.status, 200, "{:?}", made.json);
    let token = made.json["authToken"].as_str().unwrap().to_owned();
    assert_eq!(made.json["username"], "carol");
    assert_eq!(made.json["dataSource"], "json");
    assert_eq!(made.json["availableDataSources"], json!(["json"]));
    let target = made.json["salsa"]["connections"]["Web 1"]["target"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        target.starts_with("gj-") && target.ends_with("-web-1"),
        "{target}"
    );
    assert_eq!(made.json["salsa"]["refused"], json!({}));
    // No secret in the answer, nor in the audit log.
    assert!(!made.json.to_string().contains("s3cret"));

    // The target: owned by the sign-in, ending with it, its password a vault secret of its own.
    let t = target.clone();
    let row = state.db.run(move |s| s.target(&t)).await.unwrap().unwrap();
    let owner = row.sandbox.as_ref().unwrap().owner.clone();
    assert!(
        salsa_control::guacamole::json::is_sign_in(&owner),
        "{owner}"
    );
    assert_eq!(row.ssh.host, "10.0.0.5");
    assert_eq!(
        row.password_ref.as_deref(),
        Some(salsa_control::guacamole::json::secret_name(&target).as_str())
    );
    let secrets = state.keys.secrets(&target).await.unwrap();
    assert_eq!(secrets.len(), 1);
    assert_eq!(secrets[0].value.expose(), b"s3cret-pass-1");

    let got = audited(&state, start).await;
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(
        got[0],
        (
            owner.clone(),
            "login.signed_in".into(),
            owner.clone(),
            json!({"method": "guacamole_json", "address": "unknown", "username": "carol",
                   "key": Key::from_hex(KEY).unwrap().id(),
                   "connections": {"Web 1": target}, "joins": {}, "refused": {}})
        )
    );

    // Live, the recordings and the audit log name it by its username and key.
    let names = crate::recording::names(&state, vec![owner.clone()])
        .await
        .unwrap();
    assert_eq!(
        names[&owner],
        format!(
            "carol (Guacamole JSON, {})",
            Key::from_hex(KEY).unwrap().id()
        )
    );

    // The browser: its cookie, and the one connection's workspace.
    let opened = send(&app, "GET", &format!("/?token={token}"), None, None).await;
    assert_eq!(opened.status, 303);
    assert_eq!(
        opened.location.as_deref(),
        Some(format!("/app/targets/{target}").as_str())
    );
    let cookie = opened.cookie.expect("a session cookie");
    let me = call(
        &app,
        "GET",
        "/api/v1/me",
        &[
            ("host", LOGIN_HOST.into()),
            (SO.0, SO.1.into()),
            ("cookie", format!("__Host-salsa_session={cookie}")),
        ],
        None,
    )
    .await;
    assert_eq!(me.status, 200, "{me:?}");
    assert_eq!(me.json["kind"], "guacamole_json");
    assert_eq!(me.json["id"], owner.as_str());
    assert_eq!(me.json["method"], "guacamole_json");
    assert!(
        me.json["name"].as_str().unwrap().starts_with("carol "),
        "{me:?}"
    );
    assert_eq!(
        (&me.json["admin"], &me.json["roles"]),
        (&json!(false), &json!([]))
    );

    // Spent: a second use opens nothing, and is a login.failed.
    let start = audit_len(&state).await;
    let again = send(&app, "GET", &format!("/?token={token}"), None, None).await;
    assert_eq!(again.status, 303);
    assert_eq!(
        again.location.as_deref(),
        Some("/app/sign-in?login_error=login_failed")
    );
    assert!(again.cookie.is_none());
    let got = audited(&state, start).await;
    assert_eq!(
        (got[0].1.as_str(), got[0].0.as_str()),
        ("login.failed", "anonymous")
    );
    assert_eq!(got[0].3["method"], "guacamole_json");
    assert_eq!(got[0].3["reason"], "token_spent", "{got:?}");

    // Signing out ends the sign-in, its target and its password.
    let out = call(
        &app,
        "POST",
        "/auth/logout",
        &[
            ("host", LOGIN_HOST.into()),
            (SO.0, SO.1.into()),
            ("cookie", format!("__Host-salsa_session={cookie}")),
        ],
        None,
    )
    .await;
    assert_eq!(out.status, 204, "{out:?}");
    let t = target.clone();
    assert!(state.db.run(move |s| s.target(&t)).await.unwrap().is_none());
    assert!(state.keys.secrets(&target).await.unwrap().is_empty());
    let got = audited(&state, start + 1).await;
    assert_eq!(
        (got[0].0.as_str(), got[0].1.as_str(), &got[0].3["reason"]),
        (owner.as_str(), "login.ended", &json!("signed_out"))
    );
}

/// `/?data=BLOB` signs the browser in as a token does; a blob with an ssh and a vnc connection
/// lands on the list of both.
#[tokio::test]
async fn a_blob_in_the_address_signs_a_browser_in() {
    let (state, app, _root) = world(&[]).await;
    let json = json_of(
        "dave",
        Some(now_ms() + 60_000),
        json!({"Desk": {"protocol": "vnc", "parameters": {"hostname": "10.0.0.6", "port": "5901"}}}),
    );
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("data", &blob(KEY, &json))
        .finish();
    let opened = send(&app, "GET", &format!("/?{query}"), None, None).await;
    assert_eq!(opened.status, 303);
    assert_eq!(opened.location.as_deref(), Some("/app/"));
    let cookie = opened.cookie.expect("a session cookie");
    let list = call(
        &app,
        "GET",
        "/api/v1/targets",
        &[
            ("host", LOGIN_HOST.into()),
            (SO.0, SO.1.into()),
            ("cookie", format!("__Host-salsa_session={cookie}")),
        ],
        None,
    )
    .await;
    assert_eq!(list.status, 200, "{list:?}");
    let names: Vec<String> = list.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(
        names.iter().any(|n| n.ends_with("-desk")) && names.iter().any(|n| n.ends_with("-web-1")),
        "{names:?}"
    );
    drop(state);
}

/// Each refusal answers as Guacamole's failed sign-in, makes no sign-in, and is a
/// `login.failed` with its reason: no `[guacamole_json]`-less server is tried here, but a
/// tampered blob, another key's, an expired one, one with no `expires`, and one posted from
/// outside `trusted_networks`.
#[tokio::test]
async fn refused_blobs_open_nothing() {
    let (state, app, _root) = world(&["192.0.2.0/24"]).await;
    // Each from an address of its own: like refusals from one address are counted in one entry.
    let peer = |ip: &str| crate::Peer(std::net::SocketAddr::new(ip.parse().unwrap(), 5000));
    let inside = peer("192.0.2.7");
    let good = json_of("erin", Some(now_ms() + 60_000), json!({}));
    let mut tampered =
        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, blob(KEY, &good))
            .unwrap();
    tampered[40] ^= 1;
    let tampered = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, tampered);
    for (blob, peer, reason) in [
        (tampered, peer("192.0.2.1"), "bad_signature"),
        (blob(OTHER_KEY, &good), peer("192.0.2.2"), "bad_signature"),
        (
            blob(KEY, &json_of("erin", Some(now_ms() - 1_000), json!({}))),
            peer("192.0.2.3"),
            "expired",
        ),
        (
            blob(KEY, &json_of("erin", None, json!({}))),
            peer("192.0.2.4"),
            "no_expiry",
        ),
        (blob(KEY, &good), peer("198.51.100.7"), "untrusted_network"),
        ("%%%".to_owned(), peer("192.0.2.5"), "bad_base64"),
    ] {
        let start = audit_len(&state).await;
        let a = crate::PEER.scope(peer, post(&app, &blob)).await;
        invalid_login(&a);
        let got = audited(&state, start).await;
        assert_eq!(got.len(), 1, "{reason}: {got:?}");
        assert_eq!(got[0].1, "login.failed", "{reason}");
        assert_eq!(got[0].3["reason"], reason, "{got:?}");
        assert_eq!(got[0].3["method"], "guacamole_json");
    }
    let made = state
        .db
        .run(|s| Ok(s.sandbox_targets()?.len()))
        .await
        .unwrap();
    assert_eq!(made, 0);
    let none: i64 = state
        .db
        .run(|s| {
            s.guacamole_json_find("gj-000000000000000000000000")
                .map(|f| i64::from(f.is_some()))
        })
        .await
        .unwrap();
    assert_eq!(none, 0);
    // The good blob, from inside, signs in.
    let a = crate::PEER
        .scope(inside, post(&app, &blob(KEY, &good)))
        .await;
    assert_eq!(a.status, 200, "{:?}", a.json);
    // No data at all is a bad request, not a sign-in tried.
    let a = send(&app, "POST", "/api/tokens", Some(String::new()), None).await;
    assert_eq!(a.status, 400);
}

/// Without `[guacamole_json]`, every blob is refused.
#[tokio::test]
async fn a_server_without_the_table_refuses_every_blob() {
    let (state, _root, _) = crate::app_api::tests::login_state().await;
    let app = crate::http::router(state.clone());
    let start = audit_len(&state).await;
    let a = post(
        &app,
        &blob(KEY, &json_of("f", Some(now_ms() + 60_000), json!({}))),
    )
    .await;
    invalid_login(&a);
    let got = audited(&state, start).await;
    assert_eq!(got[0].1, "login.failed");
}

/// A connection without its pin, or to an address `domains` and `cidrs` don't list, or of a
/// protocol Salsa doesn't serve, is refused by name, in the answer and the audit; the blob's
/// other connections open.
#[tokio::test]
async fn refused_connections_are_named_and_the_others_open() {
    let (state, app, _root) = world(&[]).await;
    let json = json_of(
        "gina",
        Some(now_ms() + 60_000),
        json!({
            "No pin": {"protocol": "ssh", "parameters": {"hostname": "10.0.0.7", "username": "u"}},
            "Win": {"protocol": "rdp", "parameters": {"hostname": "10.0.0.8", "ignore-cert": "true"}},
            "Away": {"protocol": "ssh", "parameters": {"hostname": "192.168.1.9", "username": "u", "host-key": HOST_KEY}},
            "Tel": {"protocol": "telnet", "parameters": {"hostname": "10.0.0.9"}},
        }),
    );
    let start = audit_len(&state).await;
    let made = post(&app, &blob(KEY, &json)).await;
    assert_eq!(made.status, 200, "{:?}", made.json);
    let refused = made.json["salsa"]["refused"].as_object().unwrap();
    let names: Vec<&str> = refused.keys().map(String::as_str).collect();
    assert_eq!(names, ["Away", "No pin", "Tel", "Win"]);
    assert!(refused["No pin"].as_str().unwrap().contains("host-key"));
    assert!(
        refused["Win"]
            .as_str()
            .unwrap()
            .contains("cert-fingerprints")
    );
    assert!(
        refused["Away"].as_str().unwrap().contains("cidrs"),
        "{refused:?}"
    );
    assert!(refused["Tel"].as_str().unwrap().contains("telnet"));
    let opened = made.json["salsa"]["connections"].as_object().unwrap();
    assert_eq!(opened.keys().collect::<Vec<_>>(), ["Web 1"]);
    let got = audited(&state, start).await;
    assert_eq!(got[0].3["refused"], made.json["salsa"]["refused"]);
    // Only the one target is there.
    let owner = got[0].0.clone();
    let owned = state
        .db
        .run(move |s| s.guacamole_json_connections(&owner))
        .await
        .unwrap();
    assert_eq!(owned.values().collect::<Vec<_>>(), ["Web 1"]);
}

/// An rdp connection pinned and with an account's password opens, its password a vault secret
/// bound to it, as `salsa import guacamole` keeps one.
#[tokio::test]
async fn an_rdp_connection_with_a_password_opens() {
    let (state, app, _root) = world(&[]).await;
    let json = json_of(
        "hana",
        Some(now_ms() + 60_000),
        json!({"Win": {"protocol": "rdp", "parameters": {
            "hostname": "10.0.0.8", "port": "3389", "username": "salsa",
            "password": "rdp-pass-0123456789abcdef",
            "cert-fingerprints": format!("sha256:{}", "ab".repeat(32)),
        }}}),
    );
    let made = post(&app, &blob(KEY, &json)).await;
    assert_eq!(made.status, 200, "{:?}", made.json);
    assert_eq!(made.json["salsa"]["refused"], json!({}));
    let target = made.json["salsa"]["connections"]["Win"]["target"]
        .as_str()
        .unwrap()
        .to_owned();
    let t = target.clone();
    let row = state.db.run(move |s| s.target(&t)).await.unwrap().unwrap();
    assert_eq!(
        row.password_ref.as_deref(),
        Some(salsa_control::guacamole::json::secret_name(&target).as_str())
    );
    let secrets = state.keys.secrets(&target).await.unwrap();
    assert_eq!(secrets.len(), 1);
    assert_eq!(secrets[0].value.expose(), b"rdp-pass-0123456789abcdef");
}

/// A JSON user reaches its own targets and nothing else, even named as an admin's email: no
/// other target, no admin operation, no other operation of a person's.
#[tokio::test]
async fn a_json_user_reaches_its_own_alone() {
    let (state, app, _root) = world(&[]).await;
    let (_alice, _) = signed_in(&state, "alice", &["admin", "ops"]).await;
    let made = post(
        &app,
        &blob(
            KEY,
            &json_of("alice@example.test", Some(now_ms() + 60_000), json!({})),
        ),
    )
    .await;
    let token = made.json["authToken"].as_str().unwrap().to_owned();
    let mine = made.json["salsa"]["connections"]["Web 1"]["target"]
        .as_str()
        .unwrap()
        .to_owned();
    let cookie = send(&app, "GET", &format!("/?token={token}"), None, None)
        .await
        .cookie
        .unwrap();
    let browser = [
        ("host", LOGIN_HOST.to_owned()),
        (SO.0, SO.1.to_owned()),
        ("cookie", format!("__Host-salsa_session={cookie}")),
    ];
    let list = call(&app, "GET", "/api/v1/targets", &browser, None).await;
    let names: Vec<&str> = list.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, [mine.as_str()]);
    let other = call(&app, "GET", "/api/v1/targets/dev-ssh", &browser, None).await;
    assert_eq!(other.status, 404, "{other:?}");
    let own = call(
        &app,
        "GET",
        &format!("/api/v1/targets/{mine}"),
        &browser,
        None,
    )
    .await;
    assert_eq!(own.status, 200, "{own:?}");
    for (method, path) in [
        ("GET", "/api/v1/admin/targets"),
        ("GET", "/api/v1/admin/users"),
        ("GET", "/api/v1/live-sessions"),
        ("GET", "/api/v1/audit"),
        ("GET", "/api/v1/recordings"),
        ("GET", "/api/v1/runs"),
        ("GET", "/api/v1/me/passkeys"),
        ("PUT", "/api/v1/me/preferences"),
    ] {
        let a = call(&app, method, path, &browser, Some("{}".into())).await;
        assert_eq!(a.status, 403, "{method} {path}: {a:?}");
    }
    // Nor a step-up, which is a person's.
    let step = call(&app, "POST", "/auth/step-up/start", &browser, None).await;
    assert_eq!(step.status, 403, "{step:?}");
    let _ = PIN;
}

/// `token=TOKEN` posted to `/api/tokens`, as Guacamole's page posts the token in its address:
/// the token is spent, and the answer's `authToken` is the
/// sign-in's session, which the iframe page sends as `Authorization: Guacamole SESSION` to open
/// its connections, and for nothing else. No cookie is set.
#[tokio::test]
async fn a_posted_token_gives_the_page_its_session() {
    let (state, app, _root) = world(&[]).await;
    let made = post(
        &app,
        &blob(
            KEY,
            &json_of(
                "carol",
                Some(now_ms() + 60_000),
                json!({"Desk": {"protocol": "vnc", "parameters": {
                    "hostname": "10.0.0.6", "port": "5900"}}}),
            ),
        ),
    )
    .await;
    let token = made.json["authToken"].as_str().unwrap().to_owned();
    let web = made.json["salsa"]["connections"]["Web 1"]["target"].clone();
    let desk = made.json["salsa"]["connections"]["Desk"]["target"].clone();
    let body = |token: &str| {
        url::form_urlencoded::Serializer::new(String::new())
            .append_pair("token", token)
            .finish()
    };

    let page = send(&app, "POST", "/api/tokens", Some(body(&token)), None).await;
    assert_eq!(page.status, 200, "{:?}", page.json);
    assert!(page.cookie.is_none());
    let session = page.json["authToken"].as_str().unwrap().to_owned();
    assert_ne!(session, token);
    assert_eq!(page.json["username"], "carol");
    assert_eq!(page.json["dataSource"], "json");
    assert_eq!(
        page.json["salsa"]["connections"],
        json!({"Web 1": {"target": web, "kind": "ssh"}, "Desk": {"target": desk, "kind": "vnc"}})
    );

    // The session opens the sign-in's own connection: its launch's ticket names the sign-in.
    let guacamole = |session: &str| {
        vec![
            ("host", LOGIN_HOST.to_owned()),
            (SO.0, SO.1.to_owned()),
            ("authorization", format!("Guacamole {session}")),
        ]
    };
    let launch = |target: &Value| Some(json!({"target": target}).to_string());
    let code = call(
        &app,
        "POST",
        "/api/v1/launches",
        &guacamole(&session),
        launch(&web),
    )
    .await;
    assert_eq!(code.status, 200, "{code:?}");
    let key = salsa_devkit::ticket::PopKey::generate();
    let ticket = call(
        &app,
        "POST",
        "/api/v1/tickets",
        &[("host", LOGIN_HOST.into()), (SO.0, SO.1.into())],
        Some(json!({"code": code.json["code"], "jwk": key.jwk()}).to_string()),
    )
    .await;
    assert_eq!(ticket.status, 200, "{ticket:?}");
    let claims = salsa_control::ticket::claims_unverified(ticket.json["ticket"].as_str().unwrap());
    let owner = state
        .db
        .run({
            let web = web.as_str().unwrap().to_owned();
            move |s| s.target(&web)
        })
        .await
        .unwrap()
        .unwrap()
        .sandbox
        .unwrap()
        .owner;
    assert_eq!(claims["login"], owner.as_str());

    // Another's target is not found to it, and it calls nothing but a launch.
    let other = call(
        &app,
        "POST",
        "/api/v1/launches",
        &guacamole(&session),
        launch(&json!("dev-ssh")),
    )
    .await;
    assert_eq!(other.status, 404, "{other:?}");
    for (method, path) in [("GET", "/api/v1/me"), ("GET", "/api/v1/targets")] {
        let a = call(&app, method, path, &guacamole(&session), None).await;
        assert_eq!(a.status, 401, "{method} {path}: {a:?}");
    }
    // A session that isn't one, or a person's cookie sent as one, opens nothing.
    let (alice, _) = signed_in(&state, "alice", &["ops"]).await;
    let alice = alice.1.split_once('=').unwrap().1.to_owned();
    for wrong in ["nothing", alice.as_str()] {
        let a = call(
            &app,
            "POST",
            "/api/v1/launches",
            &guacamole(wrong),
            launch(&json!("dev-ssh")),
        )
        .await;
        assert_eq!(a.status, 401, "{a:?}");
    }
    // From anything but Salsa's own page, the session launches nothing.
    for site in [None, Some("cross-site"), Some("none")] {
        let mut headers = vec![
            ("host", LOGIN_HOST.to_owned()),
            ("authorization", format!("Guacamole {session}")),
        ];
        headers.extend(site.map(|s| (SO.0, s.to_owned())));
        let a = call(&app, "POST", "/api/v1/launches", &headers, launch(&web)).await;
        assert_eq!(a.status, 403, "{site:?}: {a:?}");
    }

    // The token is spent.
    let start = audit_len(&state).await;
    let again = send(&app, "POST", "/api/tokens", Some(body(&token)), None).await;
    invalid_login(&again);
    let got = audited(&state, start).await;
    assert_eq!(got[0].3["reason"], "token_spent", "{got:?}");
}

/// `/guacamole/api/tokens`, Guacamole's own address, answers as `/api/tokens` does: a blob, a
/// refused blob, no blob, a token and a spent one.
#[tokio::test]
async fn guacamole_s_address_answers_as_api_tokens() {
    let (_state, app, _root) = world(&[]).await;
    let good = blob(KEY, &json_of("carol", Some(now_ms() + 60_000), json!({})));
    let tampered = blob(
        OTHER_KEY,
        &json_of("carol", Some(now_ms() + 60_000), json!({})),
    );
    // Each blob makes a sign-in of its own: the answers are the same but for their own names.
    let same = |a: &Plain, b: &Plain| {
        assert_eq!(a.status, b.status, "{:?} {:?}", a.json, b.json);
        let shape = |p: &Plain| {
            let mut j = p.json.clone();
            if let Some(o) = j.as_object_mut() {
                o.remove("authToken");
            }
            let mut text = j.to_string();
            if let Some(t) = p.json["salsa"]["connections"]["Web 1"]["target"].as_str() {
                text = text.replace(t, "TARGET");
            }
            text
        };
        assert_eq!(shape(a), shape(b));
    };
    let mut tokens = Vec::new();
    for body in [
        Some(form(&good)),
        Some(form(&tampered)),
        None,
        Some("data=".into()),
    ] {
        let a = send(&app, "POST", "/api/tokens", body.clone(), None).await;
        let b = send(&app, "POST", "/guacamole/api/tokens", body, None).await;
        same(&a, &b);
        if a.status == 200 {
            tokens.extend([a, b].map(|p| p.json["authToken"].as_str().unwrap().to_owned()));
        }
    }
    assert_eq!(tokens.len(), 2);
    let token_form = |token: &str| {
        url::form_urlencoded::Serializer::new(String::new())
            .append_pair("token", token)
            .finish()
    };
    // Each spends its token, and then neither takes it.
    for _ in 0..2 {
        let a = send(
            &app,
            "POST",
            "/api/tokens",
            Some(token_form(&tokens[0])),
            None,
        )
        .await;
        let b = send(
            &app,
            "POST",
            "/guacamole/api/tokens",
            Some(token_form(&tokens[1])),
            None,
        )
        .await;
        same(&a, &b);
    }
}

/// `/guacamole/` is the iframe page, which only `[embed] origins` may frame, and `/guacamole`
/// sends a browser there.
#[tokio::test]
async fn guacamole_s_page_is_the_iframe_page() {
    let (state, _app, root) = world(&[]).await;
    std::fs::create_dir_all(root.path().join("app")).unwrap();
    std::fs::write(root.path().join("app/frame.html"), "<title>frame</title>").unwrap();
    let mut config = (*state.config).clone();
    config.targets.embed = Some(crate::config::Embed {
        origins: vec!["https://portal.example".into()],
        principals: vec![],
    });
    let mut state = state;
    state.config = Arc::new(config);
    let app = crate::http::router(state);
    let get = |uri: &'static str| {
        let app = app.clone();
        async move {
            let response = app
                .oneshot(
                    Request::get(uri)
                        .header("host", LOGIN_HOST)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status().as_u16();
            let headers = response.headers().clone();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            (status, headers, String::from_utf8_lossy(&body).into_owned())
        }
    };
    let (status, headers, _) = get("/guacamole").await;
    assert_eq!(
        (status, &headers["location"]),
        (308, &HeaderValue::from_static("/guacamole/"))
    );
    let (status, headers, body) = get("/guacamole/").await;
    assert_eq!((status, body.as_str()), (200, "<title>frame</title>"));
    let csp = headers["content-security-policy"].to_str().unwrap();
    assert!(
        csp.contains("; frame-ancestors https://portal.example; "),
        "{csp}"
    );
    // The app's pages are framed by no one.
    let (_, headers, _) = get("/app/").await;
    assert!(
        headers["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("frame-ancestors 'none'")
    );
}

/// The headers of a browser signed in by `cookie`, from Salsa's own page.
fn browser(cookie: &str) -> Vec<(&'static str, String)> {
    vec![
        ("host", LOGIN_HOST.to_owned()),
        (SO.0, SO.1.to_owned()),
        ("cookie", format!("__Host-salsa_session={cookie}")),
    ]
}

/// `connection`, an ssh connection at 10.0.0.5 as [`json_of`]'s `Web 1`, with `more` members.
fn ssh_with(more: Value) -> Value {
    let mut c = json!({"protocol": "ssh", "parameters": {
        "hostname": "10.0.0.5", "port": "22", "username": "deploy", "host-key": HOST_KEY,
    }});
    for (k, v) in more.as_object().unwrap() {
        c[k] = v.clone();
    }
    c
}

/// A connection with `join` watches the session the connection with that `id` has open, under
/// the same key: the answer and the audit log say it is a watcher's, read-only, where Guacamole
/// would let it type. With no session open, the browser is refused with why, and the sign-in
/// ends; with one, the browser lands on that session's page, which joins it.
#[tokio::test]
async fn a_join_opens_the_session_its_id_has_open_or_says_why() {
    let (state, app, _root) = world(&[]).await;
    let expires = now_ms() + 60_000;
    let teacher = blob(
        KEY,
        &json!({"username": "teacher", "expires": expires, "connections": {
            "Watch": {"join": "student-1", "parameters": {}},
        }})
        .to_string(),
    );
    let start = audit_len(&state).await;
    let made = post(&app, &teacher).await;
    assert_eq!(made.status, 200, "{:?}", made.json);
    let note = made.json["salsa"]["connections"]["Watch"]["notes"][0]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        made.json["salsa"]["connections"]["Watch"]["join"],
        "student-1"
    );
    assert!(
        note.starts_with("changed: ") && note.contains("as a watcher, read-only"),
        "{note}"
    );
    let got = audited(&state, start).await;
    assert_eq!(got[0].1, "login.signed_in");
    assert_eq!(got[0].3["joins"], json!({"Watch": note}));
    assert_eq!(got[0].3["connections"], json!({}));

    // No session has the id open: refused, with why, and the sign-in ends.
    let token = made.json["authToken"].as_str().unwrap().to_owned();
    let start = audit_len(&state).await;
    let opened = send(&app, "GET", &format!("/?token={token}"), None, None).await;
    assert_eq!(
        opened.location.as_deref(),
        Some("/app/sign-in?login_error=join_not_open")
    );
    assert!(opened.cookie.is_none());
    let got = audited(&state, start).await;
    let mut actions: Vec<_> = got
        .iter()
        .map(|(_, action, _, d)| (action.as_str(), d["reason"].as_str().unwrap_or("")))
        .collect();
    actions.sort_unstable();
    assert_eq!(
        actions,
        [
            ("login.ended", "signed_out"),
            ("login.failed", "join_not_open")
        ]
    );

    // The student signs in with a connection of that id, and opens it.
    let student = post(
        &app,
        &blob(
            KEY,
            &json!({"username": "student", "expires": expires, "connections": {
                "Desk": ssh_with(json!({"id": "student-1"})),
            }})
            .to_string(),
        ),
    )
    .await;
    assert_eq!(student.status, 200, "{:?}", student.json);
    let desk = student.json["salsa"]["connections"]["Desk"]["target"]
        .as_str()
        .unwrap()
        .to_owned();
    let student_token = student.json["authToken"].as_str().unwrap().to_owned();
    send(&app, "GET", &format!("/?token={student_token}"), None, None).await;
    let t = desk.clone();
    let owner = state
        .db
        .run(move |s| s.target(&t))
        .await
        .unwrap()
        .unwrap()
        .sandbox
        .unwrap()
        .owner;
    state.audit.append(
        &owner,
        "s-1",
        salsa_control::audit::Event::SessionOpened {
            kind: "terminal",
            target: desk.clone(),
            ssh_user: "deploy".into(),
            handle: None,
            user: None,
        },
    );
    state.audit.written().await;

    // The teacher's blob again: it lands on the student's session.
    let again = post(&app, &teacher).await;
    let token = again.json["authToken"].as_str().unwrap().to_owned();
    let opened = send(&app, "GET", &format!("/?token={token}"), None, None).await;
    assert_eq!(opened.status, 303);
    assert_eq!(
        opened.location.as_deref(),
        Some("/app/sessions/s-1?kind=terminal")
    );
    let cookie = opened.cookie.expect("a session cookie");
    // Its own targets: none.
    let list = call(&app, "GET", "/api/v1/targets", &browser(&cookie), None).await;
    assert_eq!(list.json["items"], json!([]), "{list:?}");
}

/// A `singleUse` blob signs in once, and a `singleUse` connection opens once, spending its blob:
/// a second try is refused with why, also through another node of the same store.
#[tokio::test(flavor = "multi_thread")]
async fn a_single_use_is_refused_the_second_time_on_every_node() {
    let root = tempfile::tempdir().unwrap();
    let store = root
        .path()
        .join("a/state")
        .join(salsa_control::store::DB_FILE);
    let (a, app_a) = node(&root, &[], Some(("a", &store))).await;
    let (b, app_b) = node(&root, &[], Some(("b", &store))).await;
    let expires = now_ms() + 60_000;
    let refused_as = |state: &AppState, start: usize, reason: &'static str| {
        let state = state.clone();
        async move {
            let got = audited(&state, start).await;
            assert_eq!(
                (got[0].1.as_str(), got[0].3["reason"].as_str()),
                ("login.failed", Some(reason)),
                "{got:?}"
            );
        }
    };

    // A singleUse blob: it signs in once; posted again to either node, or opened in an address,
    // it is refused.
    let once = blob(
        KEY,
        &json!({"username": "u", "expires": expires, "singleUse": true, "connections": {
            "Web 1": ssh_with(json!({})),
        }})
        .to_string(),
    );
    assert_eq!(post(&app_a, &once).await.status, 200);
    for (state, app) in [(&a, &app_a), (&b, &app_b)] {
        let start = audit_len(state).await;
        invalid_login(&post(app, &once).await);
        refused_as(state, start, "single_use_spent").await;
    }
    // (A like refusal soon after is counted into the first's entry: the audit log is bounded.)
    let data: String = url::form_urlencoded::byte_serialize(once.as_bytes()).collect();
    let opened = send(&app_b, "GET", &format!("/?data={data}"), None, None).await;
    assert_eq!(
        opened.location.as_deref(),
        Some("/app/sign-in?login_error=login_failed")
    );
    assert!(opened.cookie.is_none());
    // A singleUse blob needs its expires, until which it is kept spent.
    let start = audit_len(&a).await;
    invalid_login(
        &post(
            &app_a,
            &blob(
                KEY,
                &json!({"username": "u", "singleUse": true, "connections": {}}).to_string(),
            ),
        )
        .await,
    );
    refused_as(&a, start, "no_expiry").await;

    // A singleUse connection: it opens once, through either node.
    let desk = blob(
        KEY,
        &json!({"username": "v", "expires": expires, "connections": {
            "Desk": ssh_with(json!({"singleUse": true})),
            "Web 1": ssh_with(json!({})),
        }})
        .to_string(),
    );
    let made = post(&app_a, &desk).await;
    assert_eq!(made.status, 200, "{:?}", made.json);
    let target = |name: &str| made.json["salsa"]["connections"][name]["target"].clone();
    let notes = made.json["salsa"]["connections"]["Desk"]["notes"].to_string();
    assert!(notes.contains("single use: it opens once"), "{notes}");
    let token = made.json["authToken"].as_str().unwrap().to_owned();
    let cookie = send(&app_a, "GET", &format!("/?token={token}"), None, None)
        .await
        .cookie
        .unwrap();
    let launch = |app: &Router, name: &str| {
        let (app, body) = (
            app.clone(),
            Some(json!({"target": target(name)}).to_string()),
        );
        let headers = browser(&cookie);
        async move { call(&app, "POST", "/api/v1/launches", &headers, body).await }
    };
    let first = launch(&app_a, "Desk").await;
    assert_eq!(first.status, 200, "{first:?}");
    for app in [&app_b, &app_a] {
        let again = launch(app, "Desk").await;
        assert_eq!(again.status, 403, "{again:?}");
        assert!(
            again.json["detail"]
                .as_str()
                .unwrap()
                .contains("singleUse and was opened before"),
            "{again:?}"
        );
    }
    // Its other connection opens again, and again.
    for app in [&app_b, &app_a] {
        assert_eq!(launch(app, "Web 1").await.status, 200);
    }
    // Its blob is spent: posted again to the other node, it is refused.
    invalid_login(&post(&app_b, &desk).await);
    a.shutdown.cancel();
    b.shutdown.cancel();
}
