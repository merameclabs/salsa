//! Login mode without an identity provider, and first run through the router.

use std::path::Path;

use axum::Router;
use serde_json::{Value, json};

use crate::app_api::tests::{Answer, LOGIN_HOST, PUBLIC, SO, call, h, signed_in};
use crate::config::{Config, Mode};
use crate::{AppState, EdgeConfig};

/// Login mode on `config`, in a state directory of its own.
pub(crate) async fn state_with(config: Config) -> (AppState, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    let edge = EdgeConfig {
        web_root: Some(root.path().to_path_buf()),
        state_dir: root.path().join("state"),
        public_url: Some(PUBLIC.into()),
        targets: config,
        dev: false,
        ..EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = crate::test_state(edge, supervisor).await;
    // As the edge's start does: the code it prints is the instance's.
    crate::first_run::announce(&state).await.unwrap();
    (state, root)
}

/// The browser's same-origin headers.
fn browser() -> Vec<(&'static str, String)> {
    h(&[("host", LOGIN_HOST), SO])
}

/// The answer's envelope code and message.
fn envelope(a: &Answer) -> (u16, &str, &str) {
    (
        a.status.as_u16(),
        a.json["error"]["code"].as_str().unwrap_or_default(),
        a.json["error"]["message"].as_str().unwrap_or_default(),
    )
}

async fn post(app: &Router, uri: &str, body: &str) -> Answer {
    call(app, "POST", uri, &browser(), Some(body.to_owned())).await
}

/// A redirect's `Location`.
async fn location(app: &Router, uri: &str) -> (u16, String) {
    use tower::ServiceExt;
    let response = app
        .clone()
        .oneshot(
            axum::http::Request::get(uri)
                .header("host", LOGIN_HOST)
                .header("sec-fetch-site", "same-origin")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let to = response
        .headers()
        .get("location")
        .map(|v| v.to_str().unwrap().to_owned())
        .unwrap_or_default();
    (response.status().as_u16(), to)
}

async fn methods(app: &Router) -> Value {
    let a = call(app, "GET", "/auth/methods", &browser(), None).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    a.json
}

fn setup_body(code: &str, email: &str, name: &str) -> String {
    json!({"code": code, "email": email, "name": name}).to_string()
}

/// No `--config`, and a config without `[oidc]`, parse in login
/// mode; such a server says `oidc: false`, and its OIDC routes send the browser to sign-in with
/// `login_unavailable`.
#[tokio::test]
async fn login_mode_starts_without_an_identity_provider() {
    // No --config is an empty file; a config with other tables but no [oidc] parses too.
    let none = Config::login_without_file();
    assert_eq!(none.oidc, None);
    assert_eq!(
        none,
        Config::parse_mode("", Path::new("/"), Mode::Login).unwrap()
    );
    let text = "[login]\nsession_ttl_s = 600\n[oauth]\ncimd = false\n";
    let partial = Config::parse_mode(text, Path::new("/"), Mode::Login).unwrap();
    assert_eq!((partial.oidc.is_none(), partial.session_ttl_s), (true, 600));
    // --dev's tables are still refused, each by name.
    let err = Config::parse_mode("[jobs]\nttl_s = 60\n", Path::new("/"), Mode::Login).unwrap_err();
    assert_eq!(err.to_string(), "[jobs] needs --dev");

    let (state, _root) = state_with(none).await;
    assert!(state.login.as_ref().unwrap().provider.is_none());
    let app = crate::http::router(state);
    assert_eq!(
        methods(&app).await,
        json!({"oidc": false, "first_run": true})
    );
    assert_eq!(
        location(&app, "/auth/oidc/start?return_to=/app/targets").await,
        (
            303,
            "/app/sign-in?login_error=login_unavailable&return_to=%2Fapp%2Ftargets".to_owned()
        )
    );
    assert_eq!(
        location(&app, "/auth/oidc/start").await,
        (303, "/app/sign-in?login_error=login_unavailable".to_owned())
    );
    assert_eq!(
        location(&app, "/auth/oidc/callback?code=x&state=y").await,
        (303, "/app/sign-in?login_error=login_unavailable".to_owned())
    );
    // A return_to that isn't the app's is refused as before.
    assert_eq!(
        location(&app, "/auth/oidc/start?return_to=https://evil.example/")
            .await
            .0,
        400
    );
    // The routes don't change with the config.
    let a = call(
        &app,
        "GET",
        "/auth/methods",
        &h(&[("host", LOGIN_HOST)]),
        None,
    )
    .await;
    assert_eq!(
        envelope(&a).0,
        403,
        "a missing Sec-Fetch-Site is cross-site"
    );
}

/// `[admin] roles` is `["admin"]` in login mode without the table, the table's own
/// list with it, and none in `--dev`, which refuses the table; a granted `admin` is an admin.
#[tokio::test]
async fn login_mode_names_admin_the_admin_role_by_default() {
    let base = Path::new("/");
    assert_eq!(
        Config::parse_mode("", base, Mode::Login)
            .unwrap()
            .admin_roles,
        ["admin"]
    );
    assert_eq!(Config::login_without_file().admin_roles, ["admin"]);
    let boss = "[admin]\nroles = [\"boss\", \"root\"]\n";
    assert_eq!(
        Config::parse_mode(boss, base, Mode::Login)
            .unwrap()
            .admin_roles,
        ["boss", "root"]
    );
    assert!(
        Config::parse_mode("", base, Mode::Dev)
            .unwrap()
            .admin_roles
            .is_empty()
    );
    assert_eq!(
        Config::parse_mode(boss, base, Mode::Dev)
            .unwrap_err()
            .to_string(),
        crate::config::ADMIN_NEEDS_LOGIN
    );

    // Through the API: with the default, a user granted admin is an admin; ops isn't.
    let (state, _root) = state_with(Config::login_without_file()).await;
    let (root, _) = signed_in(&state, "root", &["admin"]).await;
    let (alice, _) = signed_in(&state, "alice", &["ops"]).await;
    let app = crate::http::router(state);
    for (cookie, admin) in [(root, true), (alice, false)] {
        let mut headers = browser();
        headers.push(cookie);
        let me = call(&app, "GET", "/api/v1/me", &headers, None).await;
        assert_eq!(me.json["admin"], json!(admin), "{me:?}");
        let list = call(&app, "GET", "/api/v1/admin/targets", &headers, None).await;
        assert_eq!(
            list.status.as_u16(),
            if admin { 200 } else { 403 },
            "{list:?}"
        );
    }
}

/// `/auth/setup/start`'s steps in order (413, 400, 404 once closed, 403 for a wrong
/// code, the right one normalized, 400 for the email and the name, each naming its member); the
/// options for the right code; the line's shape; no code in a log line; and a finish that
/// doesn't verify takes its ceremony.
#[tokio::test]
async fn the_first_run_code_is_checked_before_a_ceremony_starts() {
    let (logs, _guard) = crate::testlog::Logs::capture();
    let (state, _root) = state_with(Config::login_without_file()).await;
    let code = state.login.as_ref().unwrap().first_run.display();
    let plain: String = code.chars().filter(|c| *c != '-').collect();
    let db = state.db.clone();
    let line = salsa_control::first_run::line(PUBLIC, &state.login.as_ref().unwrap().first_run);
    let re = regex_lite(&line);
    assert!(re, "the line: {}", line.as_str());
    // state_with announced it, as the edge's start does.
    let app = crate::http::router(state);

    // 1. The size: 413 before anything else.
    let big = json!({"pad": "a".repeat(5000)}).to_string();
    assert_eq!(
        envelope(&post(&app, "/auth/setup/start", &big).await).0,
        413
    );
    // 2. The shape.
    for body in [
        "{}".to_owned(),
        "[]".to_owned(),
        "not json".to_owned(),
        json!({"code": 1, "email": "root@example.test", "name": "Root"}).to_string(),
        json!({"code": "x", "email": "root@example.test", "name": "Root", "more": 1}).to_string(),
        json!({"code": "x", "email": "root@example.test"}).to_string(),
    ] {
        let a = post(&app, "/auth/setup/start", &body).await;
        assert_eq!(
            envelope(&a),
            (
                400,
                "invalid_request",
                r#"the body must be {"code", "email", "name"}, each a string"#
            ),
            "{body}"
        );
    }
    // 4. A wrong code, before the email and the name are read.
    let a = post(
        &app,
        "/auth/setup/start",
        &setup_body("AAAA-AAAA-AAAA-AAAA-AAAA", "bad", ""),
    )
    .await;
    assert_eq!(
        envelope(&a),
        (403, "forbidden", "that isn't this server's first-run code")
    );
    // 5. The email and the name, each naming its member; the right code without hyphens,
    // lowercased, is the code.
    let lower = plain.to_ascii_lowercase();
    let a = post(
        &app,
        "/auth/setup/start",
        &setup_body(&lower, "nobody", "Root"),
    )
    .await;
    let (status, code_, message) = envelope(&a);
    assert_eq!((status, code_), (400, "invalid_request"));
    assert!(message.starts_with("email: "), "{message}");
    let a = post(
        &app,
        "/auth/setup/start",
        &setup_body(&code, "root@example.test", ""),
    )
    .await;
    assert_eq!(
        envelope(&a),
        (
            400,
            "invalid_request",
            "name: it must be 1 to 128 characters, with no control character"
        )
    );
    let a = post(
        &app,
        "/auth/setup/start",
        &setup_body(&code, "root@example.test", "a\u{7}"),
    )
    .await;
    assert!(envelope(&a).2.starts_with("name: "));
    // 7. The options, for the email lowercased.
    let a = post(
        &app,
        "/auth/setup/start",
        &setup_body(&lower, "Root@Example.TEST", "Root"),
    )
    .await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let keys: Vec<&String> = a.json.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["ceremony", "publicKey"]);
    let ceremony = a.json["ceremony"].as_str().unwrap().to_owned();
    assert_eq!(ceremony.len(), 43);
    let pk = &a.json["publicKey"];
    assert_eq!(pk["rp"], json!({"name": "Salsa", "id": "localhost"}));
    assert_eq!(pk["user"]["name"], "root@example.test");
    assert_eq!(pk["user"]["displayName"], "Root");
    assert_eq!(pk["authenticatorSelection"]["residentKey"], "required");
    assert_eq!(pk["authenticatorSelection"]["userVerification"], "required");
    assert!(
        pk.get("excludeCredentials")
            .is_none_or(|e| e.as_array().is_some_and(Vec::is_empty)),
        "{pk}"
    );
    // A finish whose credential doesn't verify is 401, and takes the ceremony.
    let finish = json!({"ceremony": ceremony, "credential": {}}).to_string();
    for _ in 0..2 {
        let a = post(&app, "/auth/setup/finish", &finish).await;
        assert_eq!(
            envelope(&a),
            (
                401,
                "unauthenticated",
                "the first-run passkey couldn't be registered"
            )
        );
    }
    // The finish's own 413 and 400.
    let big = json!({"ceremony": "c", "credential": {"pad": "a".repeat(70_000)}}).to_string();
    assert_eq!(
        envelope(&post(&app, "/auth/setup/finish", &big).await).0,
        413
    );
    assert_eq!(
        envelope(&post(&app, "/auth/setup/finish", r#"{"ceremony": "c"}"#).await).0,
        400
    );
    // Cross-site: 403 for both.
    for uri in ["/auth/setup/start", "/auth/setup/finish"] {
        let a = call(
            &app,
            "POST",
            uri,
            &h(&[("host", LOGIN_HOST), ("sec-fetch-site", "cross-site")]),
            Some(setup_body(&code, "root@example.test", "Root")),
        )
        .await;
        assert_eq!(envelope(&a).0, 403, "{uri}");
    }

    // 3. Closed by a CLI grant of the admin role: 404 before the code is read.
    db.run(|s| s.grant("me@example.test", "admin", 1))
        .await
        .unwrap();
    assert_eq!(
        methods(&app).await,
        json!({"oidc": false, "first_run": false})
    );
    let a = post(&app, "/auth/setup/start", &setup_body("wrong", "x", "")).await;
    assert_eq!(
        envelope(&a),
        (404, "not_found", "this server is set up: sign in")
    );

    // No log line holds the code, in either form.
    let text = logs.text();
    assert_eq!(
        logs.count("first run is open: the first-run link is on stderr"),
        1
    );
    assert!(
        !text.contains(code.as_str()) && !text.contains(&plain),
        "{text}"
    );
    assert!(!text.contains(&ceremony));
}

/// The line is exactly the documented one, with a code of five groups of four symbols.
fn regex_lite(line: &str) -> bool {
    let Some(rest) = line.strip_prefix(&format!(
        "salsa serve: first run: open {PUBLIC}/app/setup#code="
    )) else {
        return false;
    };
    let Some(code) = rest.strip_suffix(" to make the first admin") else {
        return false;
    };
    let groups: Vec<&str> = code.split('-').collect();
    groups.len() == 5
        && groups.iter().all(|g| {
            g.len() == 4
                && g.bytes()
                    .all(|b| salsa_control::first_run::ALPHABET.contains(&b))
        })
}

/// The `Set-Cookie` of a call, with its status.
async fn cookie_of(app: &Router, uri: &str, body: &str) -> (u16, Option<String>) {
    use tower::ServiceExt;
    let response = app
        .clone()
        .oneshot(
            axum::http::Request::post(uri)
                .header("host", LOGIN_HOST)
                .header("sec-fetch-site", "same-origin")
                .header("content-type", "application/json")
                .body(axum::body::Body::from(body.to_owned()))
                .unwrap(),
        )
        .await
        .unwrap();
    let cookie = response
        .headers()
        .get("set-cookie")
        .map(|v| v.to_str().unwrap().to_owned());
    (response.status().as_u16(), cookie)
}

/// A finish with a credential that verifies makes the local admin, signs them in
/// (`me`: an admin, `passkey`), and closes first run: a second ceremony's finish is 404.
#[tokio::test]
async fn a_first_run_completes_once_and_signs_the_admin_in() {
    use salsa_control::passkey::soft::SoftPasskey;
    let (state, _root) = state_with(Config::login_without_file()).await;
    let code = state.login.as_ref().unwrap().first_run.display();
    let db = state.db.clone();
    let app = crate::http::router(state);
    let start = |email: &str| setup_body(&code, email, "Root");
    let a = post(&app, "/auth/setup/start", &start("root@example.test")).await;
    let (_, first) = SoftPasskey::register(&a.json["publicKey"], PUBLIC);
    let first = json!({"ceremony": a.json["ceremony"], "credential": first}).to_string();
    // A second ceremony, started while first run is still open.
    let b = post(&app, "/auth/setup/start", &start("two@example.test")).await;
    let (_, second) = SoftPasskey::register(&b.json["publicKey"], PUBLIC);
    let second = json!({"ceremony": b.json["ceremony"], "credential": second}).to_string();

    let (status, cookie) = cookie_of(&app, "/auth/setup/finish", &first).await;
    assert_eq!(status, 204);
    let cookie = cookie.unwrap();
    assert!(cookie.starts_with("__Host-salsa_session=") && cookie.contains("SameSite=Strict"));
    let token = cookie.split(';').next().unwrap().to_owned();
    let mut headers = browser();
    headers.push(("cookie", token));
    let me = call(&app, "GET", "/api/v1/me", &headers, None).await;
    assert_eq!(
        (
            &me.json["email"],
            &me.json["method"],
            &me.json["admin"],
            &me.json["roles"]
        ),
        (
            &json!("root@example.test"),
            &json!("passkey"),
            &json!(true),
            &json!(["admin"])
        ),
        "{me:?}"
    );
    assert_eq!(
        methods(&app).await,
        json!({"oidc": false, "first_run": false})
    );

    // The second finish: 404, no cookie, and nothing written.
    let users = db.run(|s| s.list_users()).await.unwrap().len();
    let (status, cookie) = cookie_of(&app, "/auth/setup/finish", &second).await;
    assert_eq!((status, cookie), (404, None));
    assert_eq!(db.run(|s| s.list_users()).await.unwrap().len(), users);
    let a = post(&app, "/auth/setup/start", &start("three@example.test")).await;
    assert_eq!(
        envelope(&a),
        (404, "not_found", "this server is set up: sign in")
    );
}

/// Plain HTTP on loopback (the quick start's fix): `http://localhost:PORT` with no certificate.
mod plain_http {
    use std::io::{Read, Write};

    use serde_json::{Value, json};

    use crate::config::Config;
    use crate::{AppState, Edge, EdgeConfig};

    /// Login mode on `listener`'s port of 127.0.0.1, with `--public-url http://localhost:PORT`.
    async fn plain_state(
        listener: &std::net::TcpListener,
        config: Config,
    ) -> (AppState, String, tempfile::TempDir) {
        let root = tempfile::tempdir().unwrap();
        let port = listener.local_addr().unwrap().port();
        let public = format!("http://localhost:{port}");
        let edge = EdgeConfig {
            web_root: Some(root.path().to_path_buf()),
            state_dir: root.path().join("state"),
            public_url: Some(public.clone()),
            targets: config,
            dev: false,
            ..EdgeConfig::default()
        };
        let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
        (crate::test_state(edge, supervisor).await, public, root)
    }

    /// One HTTP/1.1 request over plain TCP, as a browser at `public` sends it: its status, its
    /// `Set-Cookie` lines and its body.
    fn request(
        port: u16,
        method: &str,
        path: &str,
        public: &str,
        cookie: Option<&str>,
        body: Option<&str>,
    ) -> (u16, Vec<String>, String) {
        let mut tcp = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nhost: localhost:{port}\r\norigin: {public}\r\n\
             sec-fetch-site: same-origin\r\nconnection: close\r\n"
        );
        if let Some(cookie) = cookie {
            head.push_str(&format!("cookie: {cookie}\r\n"));
        }
        let body = body.unwrap_or("");
        head.push_str(&format!(
            "content-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        ));
        tcp.write_all(head.as_bytes()).unwrap();
        let mut answer = String::new();
        tcp.read_to_string(&mut answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        let cookies = head
            .lines()
            .filter_map(|l| l.split_once(':'))
            .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
            .map(|(_, v)| v.trim().to_owned())
            .collect();
        (status, cookies, body.to_owned())
    }

    /// First run over plain HTTP: the edge answers without TLS, its session cookie has no prefix
    /// and no `Secure` (which Safari drops on http://localhost), it signs the admin in, and the
    /// HTTPS name of the cookie isn't taken. Tickets name `ws://`.
    #[tokio::test]
    async fn first_run_signs_in_over_plain_http_with_plain_cookies() {
        use salsa_control::passkey::soft::SoftPasskey;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (state, public, _root) = plain_state(&listener, Config::login_without_file()).await;
        assert_eq!(state.ws_scheme(), "ws");
        let code = state.login.as_ref().unwrap().first_run.display();
        let edge = Edge::with_state(state, listener, None).await.unwrap();
        tokio::spawn(edge.serve(std::future::pending()));

        let public2 = public.clone();
        let call = move |method: &'static str,
                         path: &'static str,
                         cookie: Option<String>,
                         body: Option<String>| {
            let public = public2.clone();
            tokio::task::spawn_blocking(move || {
                request(
                    port,
                    method,
                    path,
                    &public,
                    cookie.as_deref(),
                    body.as_deref(),
                )
            })
        };
        let start = json!({"code": code, "email": "root@example.test", "name": "Root"});
        let (status, _, body) = call("POST", "/auth/setup/start", None, Some(start.to_string()))
            .await
            .unwrap();
        assert_eq!(status, 200, "{body}");
        let started: Value = serde_json::from_str(&body).unwrap();
        let (_, credential) = SoftPasskey::register(&started["publicKey"], &public);
        let finish = json!({"ceremony": started["ceremony"], "credential": credential});
        let (status, cookies, body) =
            call("POST", "/auth/setup/finish", None, Some(finish.to_string()))
                .await
                .unwrap();
        assert_eq!(status, 204, "{body}");
        let [cookie] = &cookies[..] else {
            panic!("one Set-Cookie: {cookies:?}")
        };
        assert!(cookie.starts_with("salsa_session="), "{cookie}");
        assert!(
            cookie.ends_with("; Path=/; HttpOnly; SameSite=Strict; Max-Age=43200"),
            "{cookie}"
        );
        let token = cookie.split(';').next().unwrap().to_owned();
        let (status, _, body) = call("GET", "/api/v1/me", Some(token.clone()), None)
            .await
            .unwrap();
        assert_eq!(status, 200, "{body}");
        let me: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            (&me["email"], &me["admin"]),
            (&json!("root@example.test"), &json!(true))
        );
        // The same token under the HTTPS name isn't this edge's cookie.
        let host_named = token.replacen("salsa_session=", "__Host-salsa_session=", 1);
        let (status, _, _) = call("GET", "/api/v1/me", Some(host_named), None)
            .await
            .unwrap();
        assert_eq!(status, 401);
        // Signing out clears the plain cookie.
        let (status, cookies, _) = call("POST", "/auth/logout", Some(token.clone()), None)
            .await
            .unwrap();
        assert_eq!(status, 204);
        assert_eq!(
            cookies,
            ["salsa_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0"]
        );
        let (status, _, _) = call("GET", "/api/v1/me", Some(token), None).await.unwrap();
        assert_eq!(status, 401);
    }

    /// With `container`, plain HTTP on a listener beyond loopback, served to
    /// loopback (and the container's gateway), and to a connection from the address it reached
    /// (rootless Podman's pasta); refused to a peer of another address, as to a
    /// connection from the network.
    #[tokio::test]
    async fn container_serves_plain_http_to_the_host_alone() {
        let wide = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let port = wide.local_addr().unwrap().port();
        let root = tempfile::tempdir().unwrap();
        let edge = EdgeConfig {
            web_root: Some(root.path().to_path_buf()),
            state_dir: root.path().join("state"),
            public_url: Some(format!("http://localhost:{port}")),
            targets: Config::login_without_file(),
            container: true,
            ..EdgeConfig::default()
        };
        let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
        let state = crate::test_state(edge, supervisor).await;
        let edge = Edge::with_state(state, wide, None).await.unwrap();
        tokio::spawn(edge.serve(std::future::pending()));
        // A GET from `from` (any address, when None) to `to`.
        let get = move |from: Option<std::net::IpAddr>, to: std::net::IpAddr| {
            tokio::task::spawn_blocking(move || {
                let to = std::net::SocketAddr::from((to, port));
                let socket = socket2::Socket::new(
                    socket2::Domain::for_address(to),
                    socket2::Type::STREAM,
                    None,
                )
                .unwrap();
                if let Some(from) = from {
                    socket
                        .bind(&std::net::SocketAddr::from((from, 0)).into())
                        .unwrap();
                }
                socket.connect(&to.into()).unwrap();
                let mut tcp = std::net::TcpStream::from(socket);
                tcp.write_all(
                    b"GET /healthz HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n",
                )
                .unwrap();
                let mut answer = String::new();
                let _ = tcp.read_to_string(&mut answer);
                answer
            })
        };
        let loopback = std::net::IpAddr::from([127, 0, 0, 1]);
        let answer = get(None, loopback).await.unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        // This machine's own address on its default route, when it has one: neither loopback nor
        // a gateway. From it to loopback, a peer beyond the address reached: refused. From it to
        // itself, as pasta brings the host's connection to the container: served.
        let own = std::net::UdpSocket::bind("0.0.0.0:0")
            .and_then(|udp| udp.connect("192.0.2.1:9").map(|()| udp))
            .and_then(|udp| udp.local_addr())
            .map(|addr| addr.ip());
        if let Ok(ip) = own
            && !ip.is_loopback()
            && !ip.is_unspecified()
            && !crate::container::HostPeers::read().admits(ip, loopback)
        {
            assert_eq!(
                get(Some(ip), loopback).await.unwrap(),
                "",
                "{ip} is refused"
            );
            let answer = get(Some(ip), ip).await.unwrap();
            assert!(
                answer.starts_with("HTTP/1.1 200"),
                "{ip} to itself: {answer}"
            );
        }
    }

    /// Plain HTTP only on loopback, and never with `[tls]`.
    #[tokio::test]
    async fn plain_http_needs_loopback_and_no_tls() {
        // A listener beyond loopback: the state is made for its port, then the edge refuses it.
        let wide = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let (state, public, _root) = plain_state(&wide, Config::login_without_file()).await;
        let err = Edge::with_state(state, wide, None).await.err().unwrap();
        let addr = format!("0.0.0.0:{}", public.rsplit(':').next().unwrap());
        assert_eq!(
            err.to_string(),
            format!(
                "the public URL {public} is plain HTTP, which the edge serves only on a loopback \
                 address, and it listens on {addr}"
            )
        );
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut config = Config::login_without_file();
        config.tls = Some(crate::config::TlsFiles {
            cert_file: "/nonexistent/cert.pem".into(),
            key_file: "/nonexistent/key.pem".into(),
        });
        let (state, public, _root) = plain_state(&listener, config).await;
        let err = Edge::with_state(state, listener, None).await.err().unwrap();
        assert_eq!(
            err.to_string(),
            format!(
                "[tls] is for an https public URL, and {public} is plain HTTP: remove [tls] from \
                 the config, or give an https --public-url"
            )
        );
    }
}

/// Three nodes of one instance, each request to another, as a load balancer may
/// send them. First run with the code node 1 printed (nodes 2 and 3 print none: node 1, up, made
/// the instance's), its ceremony started at node 2 and finished at node 3; then the admin adds a
/// passkey (started at node 1, finished at node 2) and signs in with it (started at node 3,
/// finished at node 1).
#[tokio::test]
async fn first_run_and_passkeys_cross_the_nodes() {
    use salsa_control::passkey::soft::SoftPasskey;
    let (one, _r1) = state_with(Config::login_without_file()).await;
    let code = one.login.as_ref().unwrap().first_run.display();
    let store = one.identity.store.file().unwrap().to_path_buf();
    let node = |name: &str| {
        let mut config = Config::login_without_file();
        config.store.location = Some(salsa_control::store::Location::File(store.clone()));
        config.node.name = Some(name.to_owned());
        state_with(config)
    };
    let (two, _r2) = node("n2").await;
    let (three, _r3) = node("n3").await;
    let theirs = two.login.as_ref().unwrap().first_run.display();
    let [a1, a2, a3] = [one, two, three].map(crate::http::router);
    // Node 2's own code isn't the instance's.
    let a = post(
        &a3,
        "/auth/setup/start",
        &setup_body(&theirs, "root@example.test", "Root"),
    )
    .await;
    assert_eq!(envelope(&a).0, 403, "{a:?}");

    let a = post(
        &a2,
        "/auth/setup/start",
        &setup_body(&code, "root@example.test", "Root"),
    )
    .await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let (_, credential) = SoftPasskey::register(&a.json["publicKey"], PUBLIC);
    let finish = json!({"ceremony": a.json["ceremony"], "credential": credential}).to_string();
    let (status, cookie) = cookie_of(&a3, "/auth/setup/finish", &finish).await;
    assert_eq!(status, 204);
    let session = cookie.unwrap().split(';').next().unwrap().to_owned();
    let mut signed_in = browser();
    signed_in.push(("cookie", session));

    // A passkey added: started at node 1, finished at node 2.
    let a = call(
        &a1,
        "POST",
        "/api/v1/me/passkeys/registrations",
        &signed_in,
        None,
    )
    .await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let (mut soft, credential) = SoftPasskey::register(&a.json["publicKey"], PUBLIC);
    let body = json!({"ceremony": a.json["ceremony"], "credential": credential}).to_string();
    let a = call(&a2, "POST", "/api/v1/me/passkeys", &signed_in, Some(body)).await;
    assert_eq!(a.status.as_u16(), 201, "{a:?}");

    // Signed in with it: started at node 3, finished at node 1.
    let a = post(&a3, "/auth/passkey/start", "").await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let assertion = soft.sign_in(&a.json["publicKey"]);
    let finish = json!({"ceremony": a.json["ceremony"], "credential": assertion}).to_string();
    let (status, cookie) = cookie_of(&a1, "/auth/passkey/finish", &finish).await;
    assert_eq!(status, 204);
    let session = cookie.unwrap().split(';').next().unwrap().to_owned();
    let mut headers = browser();
    headers.push(("cookie", session));
    let me = call(&a2, "GET", "/api/v1/me", &headers, None).await;
    assert_eq!(
        (&me.json["email"], &me.json["method"]),
        (&json!("root@example.test"), &json!("passkey")),
        "{me:?}"
    );
    // The ceremony is spent: its finish again, at node 3, is refused.
    let (status, cookie) = cookie_of(&a3, "/auth/passkey/finish", &finish).await;
    assert_eq!((status, cookie), (401, None));
}
