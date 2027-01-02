//! The admin API through the router: login
//! mode with `[admin] roles = ["admin"]`, alice (ops), carol (admin), the service principals `ci`
//! (ops) and `boss` (admin); `--dev` with its browser, its config targets and its own vault.

use std::path::Path;

use axum::Router;
use salsa_control::Principal;
use serde_json::{Value, json};

use crate::app_api::tests::{
    Answer, DEV_HOST, LOGIN_HOST, PIN, PUBLIC, SO, call, dpop, h, header, problem, signed_in,
    target_input, with,
};
use crate::oauth::testing::TestAgent;
use crate::{AppState, EdgeConfig};

const HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// Login mode with `[admin] roles = ["admin"]`, its own vault, dev-ssh (ops) from the CLI, and
/// the service principals `ci` (ops) and `boss` (admin): their ids.
pub(crate) async fn admin_state() -> (AppState, tempfile::TempDir, String, String) {
    let root = tempfile::tempdir().unwrap();
    let settings = salsa_control::oidc::Settings {
        issuer: "https://127.0.0.1:9/dex".into(),
        client_id: "salsa".into(),
        client_secret: salsa_control::oidc::ClientSecret::new(b"s".to_vec()),
        scopes: vec!["openid".into()],
        extra_roots: Vec::new(),
    };
    let state_dir = root.path().join("state");
    let config = EdgeConfig {
        web_root: Some(root.path().to_path_buf()),
        state_dir: state_dir.clone(),
        public_url: Some(PUBLIC.into()),
        targets: crate::config::Config {
            oidc: Some(crate::config::Oidc(std::sync::Arc::new(settings))),
            admin_roles: vec!["admin".into()],
            ..crate::config::Config::default()
        },
        dev: false,
        ..EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let keys = crate::keys::in_process_at(&state_dir).await;
    let state = crate::test_state_with(config, supervisor, keys).await;
    let (ci, boss) = state
        .db
        .run(|s| {
            let entry = target_input("dev-ssh", "ssh", &["ops"])
                .check()
                .map_err(|e| anyhow::anyhow!(e))?;
            s.add_target(&entry, false, 1)?;
            let jwk = || {
                salsa_control::oauth::client::ClientKey::from_pkcs8(
                    &salsa_control::oauth::client::ClientKey::generate_pkcs8(),
                )
                .unwrap()
                .jwk()
                .clone()
            };
            let ci = s.add_principal("ci", &jwk(), &["ops".to_owned()], 1)?;
            let boss = s.add_principal("boss", &jwk(), &["admin".to_owned()], 1)?;
            Ok((ci, boss))
        })
        .await
        .unwrap();
    (state, root, ci, boss)
}

/// `--dev` with dev-ssh and dev-vnc from its config file, its own vault, and its dev principal.
pub(crate) async fn dev_admin_state() -> (AppState, tempfile::TempDir, TestAgent) {
    let dir = tempfile::tempdir().unwrap();
    let text = format!(
        "[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = 1\n\
         user = \"u\"\nhost_key_sha256 = \"{PIN}\"\n\
         [[target]]\nname = \"dev-vnc\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\nport = 1\n"
    );
    let targets = crate::config::Config::parse(&text, Path::new("/")).unwrap();
    let state_dir = dir.path().join("state");
    let config = EdgeConfig {
        dev: true,
        targets,
        web_root: Some(dir.path().to_path_buf()),
        state_dir: state_dir.clone(),
        ..EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let keys = crate::keys::in_process_at(&state_dir).await;
    let mut state = crate::test_state_with(config, supervisor, keys).await;
    let config_targets = state.config.targets.targets.clone();
    state
        .db
        .run(move |s| s.provision(&config_targets, 1))
        .await
        .unwrap();
    let agent = TestAgent::dev(&mut state);
    (state, dir, agent)
}

/// --dev's browser: same-origin, no credentials.
pub(crate) fn browser() -> Vec<(&'static str, String)> {
    h(&[("host", DEV_HOST), SO])
}

fn ssh_doc(name: &str, roles: &[&str]) -> Value {
    json!({"name": name, "kind": "ssh",
           "address": {"type": "tcp", "host": "192.0.2.10", "port": 22}, "user": "u",
           "host_trust": {"type": "pin", "sha256": PIN}, "password_ref": null,
           "max_sessions": 10, "sudo_path": "/usr/bin/sudo", "osc52": "deny",
           "osc8_schemes": ["http", "https"], "files": "both", "roles": roles, "tags": []})
}

fn rdp_doc(name: &str) -> Value {
    json!({"name": name, "kind": "rdp",
           "address": {"type": "tcp", "host": "win1.corp.example", "port": 3389},
           "cert_sha256": HEX,
           "login": {"auth": {"type": "kerberos", "realm": "CORP.EXAMPLE",
                              "kdc": "tcp://kdc.corp.example", "kdc_cert_sha256": null,
                              "spn_host": null},
                     "credentials": {"type": "vault", "user": "svc", "password_ref": "win-pw"},
                     "logon": "restricted-admin"},
           "clipboard": {"mode": "both", "max_bytes": 1048576, "formats": "text-html-image", "max_image_bytes": 8388608}, "audio": "on", "class": "full", "session_hosts": [], "roles": [],
           "tags": []})
}

/// A vnc target with a user: macOS Screen Sharing, over Apple Remote Desktop authentication.
fn vnc_doc(name: &str) -> Value {
    json!({"name": name, "kind": "vnc",
           "address": {"type": "tcp", "host": "192.0.2.11", "port": 5900},
           "user": "ec2-user", "password_ref": "mac-pw", "cert_sha256": null, "cert_ca": null,
           "clipboard": {"mode": "both", "max_bytes": 1048576, "formats": "text-html-image", "max_image_bytes": 8388608},
           "files": "both", "files_via": null, "roles": [], "tags": []})
}

fn changed(mut doc: Value, pointer: &str, value: Value) -> Value {
    *doc.pointer_mut(pointer).unwrap() = value;
    doc
}

/// A call with a JSON body, or none.
pub(crate) async fn send(
    app: &Router,
    method: &str,
    uri: &str,
    headers: &[(&'static str, String)],
    body: Option<&Value>,
) -> Answer {
    call(app, method, uri, headers, body.map(Value::to_string)).await
}

/// A tagged answer: `status`, and its `ETag` header equals its `etag` member.
pub(crate) fn tagged(a: &Answer, status: u16) -> String {
    assert_eq!(a.status.as_u16(), status, "{a:?}");
    let tag = a.json["etag"].as_str().unwrap_or_default().to_owned();
    assert_eq!(a.etag.as_deref(), Some(tag.as_str()), "{a:?}");
    assert!(
        tag.len() == 34 && tag.starts_with('"') && tag.ends_with('"'),
        "{tag}"
    );
    tag
}

/// Every write of the seven, with a valid body and precondition, on names that don't exist.
/// An operation's method, path, body, and a precondition header.
type Call = (
    &'static str,
    &'static str,
    Option<Value>,
    (&'static str, String),
);

fn writes() -> Vec<Call> {
    vec![
        ("GET", "/api/v1/admin/targets", None, header("x-none", "")),
        (
            "GET",
            "/api/v1/admin/targets/dev-ssh",
            None,
            header("x-none", ""),
        ),
        (
            "PUT",
            "/api/v1/admin/targets/adm-x",
            Some(ssh_doc("adm-x", &["ops"])),
            header("if-none-match", "*"),
        ),
        (
            "DELETE",
            "/api/v1/admin/targets/dev-ssh",
            None,
            header("if-match", "*"),
        ),
        ("GET", "/api/v1/admin/secrets", None, header("x-none", "")),
        (
            "PUT",
            "/api/v1/admin/secrets/adm-x-pw",
            Some(json!({"value": "hunter2-xyz", "targets": ["adm-x"]})),
            header("if-none-match", "*"),
        ),
        (
            "DELETE",
            "/api/v1/admin/secrets/adm-x-pw",
            None,
            header("if-match", "*"),
        ),
        // The mail server, its password and its test.
        ("GET", "/api/v1/admin/mail", None, header("x-none", "")),
        (
            "PUT",
            "/api/v1/admin/mail",
            Some(
                json!({"host": "smtp.example.com", "security": "starttls", "user": "me",
                        "password": "hunter2-mail", "from": "salsa@example.com"}),
            ),
            header("if-none-match", "*"),
        ),
        (
            "DELETE",
            "/api/v1/admin/mail",
            None,
            header("if-match", "*"),
        ),
        (
            "POST",
            "/api/v1/admin/mail/test",
            None,
            header("x-none", ""),
        ),
        // Enrolment keys and the computers that wait.
        (
            "GET",
            "/api/v1/admin/client-keys",
            None,
            header("x-none", ""),
        ),
        (
            "POST",
            "/api/v1/admin/client-keys",
            Some(
                json!({"folder": "floor-3", "offers": "desktop", "shell_user": null,
                        "admit": false, "cap": 10, "per_minute": 10, "ttl_s": 3600}),
            ),
            header("x-none", ""),
        ),
        (
            "POST",
            "/api/v1/admin/client-keys/ek-000000000000/revoke",
            None,
            header("x-none", ""),
        ),
        (
            "GET",
            "/api/v1/admin/waiting-computers",
            None,
            header("x-none", ""),
        ),
        (
            "POST",
            "/api/v1/admin/targets/pc-1/client/admit",
            None,
            header("x-none", ""),
        ),
        (
            "POST",
            "/api/v1/admin/targets/pc-1/client/refuse",
            None,
            header("x-none", ""),
        ),
    ]
}

#[tokio::test]
async fn the_admin_roles_make_an_admin() {
    let (state, _root, ci, boss) = admin_state().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (carol, carol_id) = signed_in(&state, "carol", &["admin"]).await;
    // The admin rule, for each kind of principal.
    let client = Principal::Client(Box::new(salsa_control::ClientPrincipal::new(
        salsa_control::oauth::client_token::Subject {
            user: carol_id.clone(),
            client_id: "https://client.example/meta.json".into(),
            client: "mc-0000000000000000000000a4".into(),
            grant: "g-0000000000000000000000a5".into(),
            assurance: salsa_control::oauth::clients::Assurance::Cimd,
        },
        None,
    )));
    let connector = Principal::Connector(Box::new(salsa_control::ConnectorPrincipal::new(
        salsa_control::oauth::connector::ConnectorToken {
            id: "ct-0000000000000000000000a2".into(),
            user_id: carol_id.clone(),
            name: "demo".into(),
            audience: PUBLIC.into(),
            tools: vec!["session_open".into()],
            targets: vec!["dev-ssh".into()],
            created_at: 0,
            expires_at: i64::MAX,
            last_used_at: None,
        },
    )));
    for (principal, admin) in [
        (Principal::Dev, true),
        (Principal::User(alice_id.clone()), false),
        (Principal::User(carol_id.clone()), true),
        (Principal::Service(ci.clone()), false),
        (Principal::Service(boss.clone()), true),
        (client, false),
        (connector, false),
    ] {
        assert_eq!(
            super::is_admin(&state, &principal).await.unwrap(),
            admin,
            "{principal:?}"
        );
    }

    // me says so: alice not, carol and boss yes; and a grant counts from the next request.
    let app = crate::http::router(state.clone());
    let me = |cookie: &(&'static str, String)| {
        with(
            &h(&[("host", LOGIN_HOST), SO]),
            std::slice::from_ref(cookie),
        )
    };
    let a = call(&app, "GET", "/api/v1/me", &me(&alice), None).await;
    assert_eq!(a.json["admin"], false, "{a:?}");
    let a = call(&app, "GET", "/api/v1/me", &me(&carol), None).await;
    assert_eq!(a.json["admin"], true, "{a:?}");
    let agent = TestAgent::new(&state, &boss);
    let a = call(
        &app,
        "GET",
        "/api/v1/me",
        &dpop(&agent, "GET", LOGIN_HOST, "/api/v1/me"),
        None,
    )
    .await;
    assert_eq!(a.json["admin"], true, "{a:?}");
    state
        .db
        .run(|s| s.grant_roles("alice@example.test", &["admin".into()], 2))
        .await
        .unwrap();
    let a = call(&app, "GET", "/api/v1/me", &me(&alice), None).await;
    assert_eq!(a.json["admin"], true, "{a:?}");
    let a = call(&app, "GET", "/api/v1/admin/targets", &me(&alice), None).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");

    // [admin]: login mode's, 1–16 role names each once; --dev refuses it.
    let dir = tempfile::tempdir().unwrap();
    let oidc = "[oidc]\nissuer = \"https://127.0.0.1:5556/dex\"\nclient_id = \"salsa\"\n\
                client_secret_file = \"secret\"\n";
    std::fs::write(dir.path().join("secret"), "s\n").unwrap();
    std::fs::set_permissions(
        dir.path().join("secret"),
        std::os::unix::fs::PermissionsExt::from_mode(0o600),
    )
    .unwrap();
    let login = |admin: &str| {
        crate::config::Config::parse_mode(
            &format!("{oidc}{admin}"),
            dir.path(),
            crate::config::Mode::Login,
        )
    };
    assert_eq!(
        login("[admin]\nroles = [\"admin\", \"ops-lead\"]\n")
            .unwrap()
            .admin_roles,
        ["admin", "ops-lead"]
    );
    // Without the table, login mode's default.
    assert_eq!(login("").unwrap().admin_roles, ["admin"]);
    for (bad, why) in [
        ("[admin]\nroles = []\n", "1 to 16"),
        ("[admin]\nroles = [\"a\", \"a\"]\n", "twice"),
        ("[admin]\nroles = [\"Admin\"]\n", "must match"),
        ("[admin]\nroles = \"admin\"\n", "a list"),
        ("[admin]\nusers = [\"x\"]\n", "no key"),
        ("[admin]\n", "needs roles"),
    ] {
        let e = format!("{:#}", login(bad).unwrap_err());
        assert!(e.contains(why), "{bad}: {e}");
    }
    let e = crate::config::Config::parse_mode(
        "[admin]\nroles = [\"admin\"]\n",
        dir.path(),
        crate::config::Mode::Dev,
    )
    .unwrap_err();
    assert!(
        format!("{e:#}")
            .contains("[admin] is for login mode: --dev's user and principal are admins"),
        "{e:#}"
    );
}

#[tokio::test]
async fn the_admin_operations_refuse_a_caller_who_isnt_an_admin() {
    let (state, root, ci, boss) = admin_state().await;
    let (alice, _) = signed_in(&state, "alice", &["ops"]).await;
    let app = crate::http::router(state.clone());
    let ci_agent = TestAgent::new(&state, &ci);
    for (method, uri, body, pre) in writes() {
        // A user without the role.
        let headers = with(
            &h(&[("host", LOGIN_HOST), SO]),
            &[alice.clone(), pre.clone()],
        );
        let a = send(&app, method, uri, &headers, body.as_ref()).await;
        problem(&a, 403, "forbidden", &[]);
        assert_eq!(
            a.json["detail"], "you aren't an admin of this server",
            "{a:?}"
        );
        // A service principal without the role.
        let path = uri;
        let headers = with(
            &dpop(&ci_agent, method, LOGIN_HOST, path),
            std::slice::from_ref(&pre),
        );
        let a = send(&app, method, uri, &headers, body.as_ref()).await;
        problem(&a, 403, "forbidden", &[]);
    }
    // A hosted client never is, whatever its user's roles: refused before anything is read.
    let (_, carol_id) = signed_in(&state, "carol", &["admin"]).await;
    let client = Principal::Client(Box::new(salsa_control::ClientPrincipal::new(
        salsa_control::oauth::client_token::Subject {
            user: carol_id,
            client_id: "https://client.example/meta.json".into(),
            client: "mc-0000000000000000000000a4".into(),
            grant: "g-0000000000000000000000a5".into(),
            assurance: salsa_control::oauth::clients::Assurance::Cimd,
        },
        None,
    )));
    for op in [
        super::AdminOp::TargetList,
        super::AdminOp::TargetPut("adm-x".into()),
        super::AdminOp::SecretPut("adm-x-pw".into()),
        super::AdminOp::SecretDelete("adm-x-pw".into()),
    ] {
        let uri: axum::http::Uri = "/api/v1/admin/targets".parse().unwrap();
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("if-none-match", "*".parse().unwrap());
        let body = axum::body::Body::from(ssh_doc("adm-x", &["ops"]).to_string());
        let e = super::serve(&state, &op, client.clone(), &uri, &headers, body)
            .await
            .unwrap_err();
        assert_eq!(e.code.as_str(), "forbidden", "{op:?}");
    }
    // Nothing was written: the inventory and the vault are as they were.
    let names: Vec<String> = state
        .db
        .run(|s| s.list_targets())
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.target.name)
        .collect();
    assert_eq!(names, ["dev-ssh"]);
    assert!(state.db.run(|s| s.mail_server()).await.unwrap().is_none());
    assert!(state.db.run(|s| s.client_keys()).await.unwrap().is_empty());
    let vault = root.path().join("state/keys/vault");
    // No secret, and (Agents in the app) no provider's key in its own directory, nor
    // a mail password in its own.
    let mut entries: Vec<String> = std::fs::read_dir(&vault)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort();
    assert_eq!(entries, ["mail", "providers"]);
    for dir in ["mail", "providers"] {
        assert_eq!(std::fs::read_dir(vault.join(dir)).unwrap().count(), 0);
    }
    // boss, by its role alone, reaches them.
    let boss_agent = TestAgent::new(&state, &boss);
    let a = call(
        &app,
        "GET",
        "/api/v1/admin/targets",
        &dpop(&boss_agent, "GET", LOGIN_HOST, "/api/v1/admin/targets"),
        None,
    )
    .await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
}

#[tokio::test]
async fn each_settings_rule_is_refused_at_its_pointer() {
    let (state, _dir, _agent) = dev_admin_state().await;
    let app = crate::http::router(state);
    let none = with(&browser(), &[header("if-none-match", "*")]);
    let ws = json!({"type": "websocket", "url": "wss://a.example/ssh",
                    "headers": [{"name": "x-token", "secret_ref": "tok-1"}], "cert_sha256": null});
    let ssh_ws = changed(ssh_doc("r", &[]), "/address", ws);
    let ssh_ca = |key: &str| {
        changed(
            ssh_doc("r", &[]),
            "/host_trust",
            json!({"type": "ca", "public_key": key}),
        )
    };
    let ntlm_vault = changed(
        rdp_doc("r"),
        "/login",
        json!({"auth": {"type": "ntlm"},
               "credentials": {"type": "vault", "user": "svc", "password_ref": "p"},
               "logon": null}),
    );
    let cases: Vec<(Value, &str)> = vec![
        // The schema's rules.
        (changed(ssh_doc("r", &[]), "/name", json!("other")), "/name"),
        (
            changed(ssh_doc("r", &[]), "/kind", json!("telnet")),
            "/kind",
        ),
        (
            changed(ssh_doc("r", &[]), "/address/type", json!("udp")),
            "/address/type",
        ),
        (
            changed(ssh_doc("r", &[]), "/address/host", json!("")),
            "/address/host",
        ),
        (
            changed(ssh_doc("r", &[]), "/address/port", json!(70000)),
            "/address/port",
        ),
        (
            changed(ssh_doc("r", &[]), "/address/port", json!("22")),
            "/address/port",
        ),
        (
            changed(ssh_ws.clone(), "/address/url", json!("ws://a.example/x")),
            "/address/url",
        ),
        (
            changed(
                ssh_ws.clone(),
                "/address/headers",
                json!(
                    (0..9)
                        .map(|i| json!({"name": format!("h{i}"), "secret_ref": "t"}))
                        .collect::<Vec<_>>()
                ),
            ),
            "/address/headers",
        ),
        (
            changed(
                ssh_ws.clone(),
                "/address/headers/0/name",
                json!("bad header"),
            ),
            "/address/headers",
        ),
        (
            changed(
                ssh_ws.clone(),
                "/address/headers/0/secret_ref",
                json!("Bad"),
            ),
            "/address/headers",
        ),
        (
            changed(ssh_ws.clone(), "/address/cert_sha256", json!("zz")),
            "/address/cert_sha256",
        ),
        (changed(ssh_doc("r", &[]), "/user", json!("a b")), "/user"),
        (
            changed(ssh_doc("r", &[]), "/host_trust/sha256", json!("MD5:00")),
            "/host_trust/sha256",
        ),
        (
            changed(ssh_doc("r", &[]), "/password_ref", json!("Bad Ref")),
            "/password_ref",
        ),
        (
            changed(ssh_doc("r", &[]), "/max_sessions", json!(1)),
            "/max_sessions",
        ),
        (
            changed(ssh_doc("r", &[]), "/sudo_path", json!("sudo")),
            "/sudo_path",
        ),
        (
            changed(ssh_doc("r", &[]), "/osc52", json!("allow")),
            "/osc52",
        ),
        (
            changed(ssh_doc("r", &[]), "/osc8_schemes", json!(["javascript"])),
            "/osc8_schemes",
        ),
        (
            changed(ssh_doc("r", &[]), "/osc8_schemes", json!(["http", "http"])),
            "/osc8_schemes",
        ),
        (
            changed(ssh_doc("r", &[]), "/roles", json!(["Ops"])),
            "/roles",
        ),
        (
            changed(ssh_doc("r", &[]), "/roles", json!(["ops", "ops"])),
            "/roles",
        ),
        (
            changed(
                ssh_doc("r", &[]),
                "/tags",
                json!((0..17).map(|i| format!("t{i}")).collect::<Vec<_>>()),
            ),
            "/tags",
        ),
        (
            changed(rdp_doc("r"), "/cert_sha256", json!("0".repeat(63))),
            "/cert_sha256",
        ),
        (
            changed(rdp_doc("r"), "/address/type", json!("websocket")),
            "/address/type",
        ),
        (
            changed(rdp_doc("r"), "/clipboard/mode", json!("all")),
            "/clipboard/mode",
        ),
        (
            changed(rdp_doc("r"), "/clipboard/max_bytes", json!(0)),
            "/clipboard/max_bytes",
        ),
        (
            changed(rdp_doc("r"), "/login/auth/realm", json!(".CORP")),
            "/login/auth/realm",
        ),
        (
            changed(
                rdp_doc("r"),
                "/login/auth/kdc",
                json!("ftp://kdc.corp.example"),
            ),
            "/login/auth/kdc",
        ),
        (
            changed(rdp_doc("r"), "/login/auth/spn_host", json!("bad host!")),
            "/login/auth/spn_host",
        ),
        (
            changed(rdp_doc("r"), "/login/credentials/user", json!("")),
            "/login/credentials/user",
        ),
        (
            changed(
                rdp_doc("r"),
                "/login/credentials/password_ref",
                json!("Bad"),
            ),
            "/login/credentials/password_ref",
        ),
        (
            changed(rdp_doc("r"), "/login/logon", json!("full")),
            "/login/logon",
        ),
        // The server-only rules.
        (
            changed(
                ssh_ws.clone(),
                "/address/url",
                json!("wss://user@a.example/ssh"),
            ),
            "/address/url",
        ),
        (
            changed(
                ssh_ws.clone(),
                "/address/url",
                json!("wss://a.example/ssh#frag"),
            ),
            "/address/url",
        ),
        (
            changed(
                ssh_ws.clone(),
                "/address/headers",
                json!([{"name": "X-T", "secret_ref": "a1"}, {"name": "x-t", "secret_ref": "a2"}]),
            ),
            "/address/headers",
        ),
        (
            changed(
                ssh_ws,
                "/address/headers",
                json!([{"name": "Sec-WebSocket-Key", "secret_ref": "a1"}]),
            ),
            "/address/headers",
        ),
        (
            ssh_ca("ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAAAgQC7"),
            "/host_trust/public_key",
        ),
        (ssh_ca("not a key"), "/host_trust/public_key"),
        (
            changed(
                rdp_doc("r"),
                "/login/auth/kdc",
                json!("tcp://kdc.corp.example/path"),
            ),
            "/login/auth/kdc",
        ),
        (
            changed(
                rdp_doc("r"),
                "/login/auth/kdc",
                json!("https://kdcproxy.corp.example/KdcProxy"),
            ),
            "/login/auth/kdc_cert_sha256",
        ),
        (
            changed(rdp_doc("r"), "/login/auth/kdc_cert_sha256", json!(HEX)),
            "/login/auth/kdc_cert_sha256",
        ),
        (
            changed(rdp_doc("r"), "/login/auth/spn_host", json!("192.0.2.1")),
            "/login/auth/spn_host",
        ),
        (
            changed(rdp_doc("r"), "/address/host", json!("192.0.2.12")),
            "/login/auth/spn_host",
        ),
        (
            changed(
                rdp_doc("r"),
                "/login/credentials/user",
                json!("svc@OTHER.EXAMPLE"),
            ),
            "/login/credentials/user",
        ),
        (
            changed(ntlm_vault, "/login/credentials/user", json!("\\svc")),
            "/login/credentials/user",
        ),
        // A vnc target's user (ARD): 1–63 bytes, and only with a password.
        (changed(vnc_doc("r"), "/user", json!("")), "/user"),
        (
            changed(vnc_doc("r"), "/user", json!("u".repeat(64))),
            "/user",
        ),
        (changed(vnc_doc("r"), "/password_ref", json!(null)), "/user"),
    ];
    for (doc, pointer) in cases {
        let a = send(&app, "PUT", "/api/v1/admin/targets/r", &none, Some(&doc)).await;
        problem(&a, 400, "invalid_request", &[("body", pointer)]);
        assert_eq!(a.json["errors"][0]["name"], pointer, "{doc}: {a:?}");
        assert!(
            a.json["errors"][0]["detail"]
                .as_str()
                .is_some_and(|d| d.contains(pointer.split('/').nth(1).unwrap())),
            "{a:?}"
        );
    }
    // A vnc target's user is stored and answered; null is none.
    let mac = vnc_doc("mac");
    let a = send(&app, "PUT", "/api/v1/admin/targets/mac", &none, Some(&mac)).await;
    tagged(&a, 201);
    assert_eq!(a.json["settings"], mac);
    let plain = changed(vnc_doc("desk"), "/user", json!(null));
    let a = send(
        &app,
        "PUT",
        "/api/v1/admin/targets/desk",
        &none,
        Some(&plain),
    )
    .await;
    tagged(&a, 201);
    assert_eq!(a.json["settings"], plain);
    // A body that isn't JSON, and one over 65,536 bytes.
    let a = call(
        &app,
        "PUT",
        "/api/v1/admin/targets/r",
        &none,
        Some("{".into()),
    )
    .await;
    problem(&a, 400, "invalid_request", &[("body", "")]);
    let big = json!({"pad": "a".repeat(70_000)});
    let a = send(&app, "PUT", "/api/v1/admin/targets/r", &none, Some(&big)).await;
    problem(&a, 413, "invalid_request", &[("body", "")]);
    // The path's name: 400 for a PUT, naming the path; 404 for a GET.
    let a = send(
        &app,
        "PUT",
        "/api/v1/admin/targets/Bad_Name",
        &none,
        Some(&ssh_doc("Bad_Name", &[])),
    )
    .await;
    problem(&a, 400, "invalid_request", &[("path", "name")]);
    let a = call(
        &app,
        "GET",
        "/api/v1/admin/targets/Bad_Name",
        &browser(),
        None,
    )
    .await;
    problem(&a, 404, "not_found", &[]);
    // Nothing of these was written.
    let a = call(&app, "GET", "/api/v1/admin/targets?q=r", &browser(), None).await;
    assert!(
        a.json["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["settings"]["name"] != "r"),
        "{a:?}"
    );
}

#[tokio::test]
async fn target_edits_take_an_etag_and_never_lose_an_update() {
    let (state, _dir, _agent) = dev_admin_state().await;
    let app = crate::http::router(state);
    let b = browser();
    let uri = "/api/v1/admin/targets/web-1";
    let doc = ssh_doc("web-1", &["ops"]);
    let none = with(&b, &[header("if-none-match", "*")]);
    let if_match = |tag: &str| with(&b, &[header("if-match", tag)]);

    // No precondition: 428, an If-None-Match other than * included; If-Match on nothing: 404.
    let a = send(&app, "PUT", uri, &b, Some(&doc)).await;
    problem(&a, 428, "precondition_required", &[]);
    let a = send(
        &app,
        "PUT",
        uri,
        &with(&b, &[header("if-none-match", "\"x\"")]),
        Some(&doc),
    )
    .await;
    problem(&a, 428, "precondition_required", &[]);
    let a = send(&app, "PUT", uri, &if_match("*"), Some(&doc)).await;
    problem(&a, 404, "not_found", &[]);
    let a = send(&app, "PUT", uri, &if_match("\"0123\""), Some(&doc)).await;
    problem(&a, 404, "not_found", &[]);

    // Made: 201, its ETag its etag; then 412 exists.
    let a = send(&app, "PUT", uri, &none, Some(&doc)).await;
    let t1 = tagged(&a, 201);
    assert_eq!(a.json["settings"], doc);
    assert_eq!(a.json["source"], "api");
    assert_eq!(a.json["principal"], "web-1/u");
    let a = send(&app, "PUT", uri, &none, Some(&doc)).await;
    problem(&a, 412, "exists", &[]);
    // If-Match counts when both come.
    let both = with(&b, &[header("if-match", &t1), header("if-none-match", "*")]);
    let a = send(&app, "PUT", uri, &both, Some(&doc)).await;
    assert_eq!(
        tagged(&a, 200),
        t1,
        "a write that changes nothing keeps its tag"
    );
    let a = call(&app, "GET", uri, &b, None).await;
    assert_eq!(tagged(&a, 200), t1);
    // A GET ignores If-None-Match: never a 304.
    let a = call(
        &app,
        "GET",
        uri,
        &with(&b, &[header("if-none-match", &t1)]),
        None,
    )
    .await;
    assert_eq!(tagged(&a, 200), t1);

    // Replaced by its tag; the old tag, a weak one and a list are stale.
    let doc2 = changed(doc.clone(), "/tags", json!(["edited"]));
    let a = send(&app, "PUT", uri, &if_match(&t1), Some(&doc2)).await;
    let t2 = tagged(&a, 200);
    assert_ne!(t1, t2);
    for stale in [t1.clone(), format!("W/{t2}"), format!("{t2}, {t1}")] {
        let a = send(&app, "PUT", uri, &if_match(&stale), Some(&doc)).await;
        problem(&a, 412, "stale", &[]);
    }
    let a = call(&app, "GET", uri, &b, None).await;
    assert_eq!(a.json["settings"], doc2);

    // Two writers with one tag: one wins, the other is stale, and no update is lost.
    let w1 = changed(doc2.clone(), "/max_sessions", json!(4));
    let w2 = changed(doc2.clone(), "/max_sessions", json!(5));
    let (h1, h2) = (if_match(&t2), if_match(&t2));
    let (a1, a2) = tokio::join!(
        send(&app, "PUT", uri, &h1, Some(&w1)),
        send(&app, "PUT", uri, &h2, Some(&w2)),
    );
    let mut statuses = [a1.status.as_u16(), a2.status.as_u16()];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 412], "{a1:?} {a2:?}");
    let winner = if a1.status.as_u16() == 200 { &w1 } else { &w2 };
    let a = call(&app, "GET", uri, &b, None).await;
    assert_eq!(&a.json["settings"], winner);
    let t3 = tagged(&a, 200);

    // Deleted: 428 without If-Match (If-None-Match isn't one), 412 stale, then 204, then 404.
    let a = call(&app, "DELETE", uri, &b, None).await;
    problem(&a, 428, "precondition_required", &[]);
    let a = call(
        &app,
        "DELETE",
        uri,
        &with(&b, &[header("if-none-match", "*")]),
        None,
    )
    .await;
    problem(&a, 428, "precondition_required", &[]);
    let a = call(&app, "DELETE", uri, &if_match(&t2), None).await;
    problem(&a, 412, "stale", &[]);
    let a = call(&app, "DELETE", uri, &if_match(&t3), None).await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    let a = call(&app, "DELETE", uri, &if_match(&t3), None).await;
    problem(&a, 404, "not_found", &[]);
    let a = call(&app, "GET", uri, &b, None).await;
    problem(&a, 404, "not_found", &[]);
    // A query on an operation that takes none.
    let a = call(&app, "GET", "/api/v1/admin/targets/dev-ssh?x=1", &b, None).await;
    problem(&a, 400, "invalid_request", &[("query", "x")]);
}

/// An ssh target a desktop's files go over: the desktop is refused without it, at its member, and
/// it can't be deleted or made a desktop while one names it, which the refusal says.
#[tokio::test]
async fn an_ssh_target_that_moves_a_desktops_files_is_held() {
    let (state, _dir, _agent) = dev_admin_state().await;
    let app = crate::http::router(state.clone());
    let b = browser();
    let none = with(&b, &[header("if-none-match", "*")]);
    let any = with(&b, &[header("if-match", "*")]);
    let at = |name: &str| format!("/api/v1/admin/targets/{name}");
    let desk = changed(vnc_doc("desk"), "/files_via", json!("host"));
    let a = send(&app, "PUT", &at("desk"), &none, Some(&desk)).await;
    problem(&a, 400, "invalid_request", &[("body", "/files_via")]);
    let a = send(&app, "PUT", &at("host"), &none, Some(&ssh_doc("host", &[]))).await;
    tagged(&a, 201);
    let a = send(&app, "PUT", &at("desk"), &none, Some(&desk)).await;
    tagged(&a, 201);
    assert_eq!(a.json["settings"], desk);

    let replaced = send(&app, "PUT", &at("host"), &any, Some(&vnc_doc("host"))).await;
    let deleted = call(&app, "DELETE", &at("host"), &any, None).await;
    for a in [replaced, deleted] {
        problem(&a, 403, "forbidden", &[]);
        let said = a.json["detail"].as_str().unwrap();
        assert!(said.starts_with("host moves the files of desk: "), "{said}");
    }
    // A client that knows neither member keeps both as an admin set them; null takes one off.
    let off = changed(desk.clone(), "/files", json!("off"));
    let a = send(&app, "PUT", &at("desk"), &any, Some(&off)).await;
    tagged(&a, 200);
    let mut old = vnc_doc("desk");
    for member in ["files", "files_via"] {
        old.as_object_mut().unwrap().remove(member);
    }
    let a = send(&app, "PUT", &at("desk"), &any, Some(&old)).await;
    tagged(&a, 200);
    assert_eq!(a.json["settings"], off);
    let none_named = changed(off, "/files_via", json!(null));
    let a = send(&app, "PUT", &at("desk"), &any, Some(&none_named)).await;
    tagged(&a, 200);
    assert_eq!(a.json["settings"], none_named);
    let a = call(&app, "DELETE", &at("host"), &any, None).await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
}

/// Deleting a target unbinds its secrets with it, so a
/// new target of its name, made later for another host, is sent none of them. One bound to it
/// alone is removed; one bound to others too stays theirs; the audit entry names both.
#[tokio::test]
async fn deleting_a_target_unbinds_its_secrets_so_a_new_one_of_its_name_has_none() {
    let (state, _dir, _agent) = dev_admin_state().await;
    let app = crate::http::router(state.clone());
    let b = browser();
    let none = with(&b, &[header("if-none-match", "*")]);
    let any = with(&b, &[header("if-match", "*")]);
    let uri = "/api/v1/admin/targets/web-1";
    let a = send(&app, "PUT", uri, &none, Some(&ssh_doc("web-1", &["ops"]))).await;
    tagged(&a, 201);
    for (name, targets) in [
        ("web-1-password", json!(["web-1"])),
        ("shared-pw", json!(["web-1", "web-2"])),
        ("web-2-pw", json!(["web-2"])),
    ] {
        let a = send(
            &app,
            "PUT",
            &format!("/api/v1/admin/secrets/{name}"),
            &none,
            Some(&json!({"value": "a-long-enough-value", "targets": targets})),
        )
        .await;
        tagged(&a, 201);
    }

    let a = call(&app, "DELETE", uri, &any, None).await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    let a = call(&app, "GET", "/api/v1/admin/secrets", &b, None).await;
    let listed: Vec<(String, Value)> = a.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["name"].as_str().unwrap().to_owned(), s["targets"].clone()))
        .collect();
    assert_eq!(
        listed,
        [
            ("shared-pw".to_owned(), json!(["web-2"])),
            ("web-2-pw".to_owned(), json!(["web-2"])),
        ]
    );
    let entries = state.db.run(|s| s.audit_entries(0)).await.unwrap();
    let removed = entries
        .iter()
        .rfind(|e| e.action == "target.removed" && e.subject == "web-1")
        .unwrap();
    assert_eq!(
        removed.detail,
        json!({"secrets_unbound": ["shared-pw"], "secrets_removed": ["web-1-password"]})
    );

    // A new web-1, for another host: no secret is bound to it, and the vault sends it none.
    let a = send(&app, "PUT", uri, &none, Some(&ssh_doc("web-1", &["ops"]))).await;
    tagged(&a, 201);
    let a = call(&app, "GET", "/api/v1/admin/secrets?target=web-1", &b, None).await;
    assert_eq!(a.json["items"], json!([]), "{a:?}");
    assert!(state.keys.secrets("web-1").await.unwrap().is_empty());
}

/// A DELETE ends the sessions open on its target here
/// as it answers, saying the target was removed, with no access sweep's pass; another target's go
/// on.
#[tokio::test]
async fn deleting_a_target_ends_its_sessions_here_at_once_saying_it_was_removed() {
    use crate::hub::{Cmd, Hub};
    use salsa_proto::control::CloseReason;
    let (state, _dir, _agent) = dev_admin_state().await;
    let app = crate::http::router(state.clone());
    let b = browser();
    let uri = "/api/v1/admin/targets/web-1";
    let none = with(&b, &[header("if-none-match", "*")]);
    let a = send(&app, "PUT", uri, &none, Some(&ssh_doc("web-1", &["ops"]))).await;
    tagged(&a, 201);
    let mut gone = Hub::register_live(&state.sessions, "s-gone", "dev", "web-1", 1, Vec::new());
    let mut kept = Hub::register_live(&state.sessions, "s-kept", "dev", "dev-ssh", 1, Vec::new());

    let a = call(
        &app,
        "DELETE",
        uri,
        &with(&b, &[header("if-match", "*")]),
        None,
    )
    .await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    assert!(
        matches!(gone.try_recv(), Ok(Cmd::End(CloseReason::TargetRemoved))),
        "web-1's session wasn't ended as the DELETE answered"
    );
    assert!(kept.try_recv().is_err());
}

/// A target renamed keeps its secrets (the vault sends them to its new name), its
/// roles and its folder; its sessions end as a removed target's; its audit entries are found by
/// its new name. A name in use, an invalid one or its own is refused,
/// saying why, and nothing changes.
#[tokio::test]
async fn renaming_a_target_keeps_its_secrets_and_ends_its_sessions() {
    use crate::hub::{Cmd, Hub};
    use salsa_proto::control::CloseReason;
    let (state, _dir, _agent) = dev_admin_state().await;
    let app = crate::http::router(state.clone());
    let b = browser();
    let none = with(&b, &[header("if-none-match", "*")]);
    let uri = "/api/v1/admin/targets/web-1";
    let a = send(&app, "PUT", uri, &none, Some(&ssh_doc("web-1", &["ops"]))).await;
    let tag = tagged(&a, 201);
    let a = send(
        &app,
        "PUT",
        "/api/v1/admin/targets/db",
        &none,
        Some(&ssh_doc("db", &[])),
    )
    .await;
    tagged(&a, 201);
    let a = send(
        &app,
        "POST",
        &format!("{uri}/group"),
        &b,
        Some(&json!({"group": "floor-3"})),
    )
    .await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let tag = a.json["etag"].as_str().map_or(tag, str::to_owned);
    for (name, targets) in [
        ("web-1-password", json!(["web-1"])),
        ("shared-pw", json!(["db", "web-1"])),
    ] {
        let a = send(
            &app,
            "PUT",
            &format!("/api/v1/admin/secrets/{name}"),
            &none,
            Some(&json!({"value": "a-long-enough-value", "targets": targets})),
        )
        .await;
        tagged(&a, 201);
    }
    let mut open = Hub::register_live(&state.sessions, "s-open", "dev", "web-1", 1, Vec::new());
    let rename = format!("{uri}/rename");

    // Refused where the name is given, saying why.
    let a = send(&app, "POST", &rename, &b, Some(&json!({"name": "Web 1"}))).await;
    problem(&a, 400, "invalid_request", &[("body", "/name")]);
    let a = send(&app, "POST", &rename, &b, Some(&json!({"name": "web-1"}))).await;
    problem(&a, 400, "invalid_request", &[("body", "/name")]);
    assert!(
        a.json["errors"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("already"),
        "{a:?}"
    );
    let a = send(&app, "POST", &rename, &b, Some(&json!({"name": "sbx-x"}))).await;
    problem(&a, 400, "invalid_request", &[("body", "/name")]);
    let a = send(
        &app,
        "POST",
        &rename,
        &b,
        Some(&json!({"name": "app", "x": 1})),
    )
    .await;
    problem(&a, 400, "invalid_request", &[("body", "/x")]);
    let a = send(&app, "POST", &rename, &b, Some(&json!({"name": "db"}))).await;
    problem(&a, 412, "exists", &[]);
    assert!(a.json["detail"].as_str().unwrap().contains("db"), "{a:?}");
    let a = send(
        &app,
        "POST",
        "/api/v1/admin/targets/nosuch/rename",
        &b,
        Some(&json!({"name": "app"})),
    )
    .await;
    problem(&a, 404, "not_found", &[]);
    assert!(open.try_recv().is_err(), "a refused rename ended a session");
    assert_eq!(state.keys.secrets("web-1").await.unwrap().len(), 2);

    let a = send(&app, "POST", &rename, &b, Some(&json!({"name": "app"}))).await;
    let renamed = tagged(&a, 200);
    assert_ne!(renamed, tag);
    assert_eq!(a.json["settings"]["name"], "app", "{a:?}");
    assert_eq!(a.json["settings"]["roles"], json!(["ops"]));
    assert_eq!(a.json["group"], "floor-3");
    assert!(
        matches!(open.try_recv(), Ok(Cmd::End(CloseReason::TargetRemoved))),
        "web-1's session wasn't ended as the rename answered"
    );
    let a = call(&app, "GET", uri, &b, None).await;
    problem(&a, 404, "not_found", &[]);
    let a = call(&app, "GET", "/api/v1/admin/targets/app", &b, None).await;
    assert_eq!(tagged(&a, 200), renamed);

    // Its secrets: bound to its new name, sent to its sessions there, none left to the old one.
    let a = call(&app, "GET", "/api/v1/admin/secrets", &b, None).await;
    let listed: Vec<(String, Value)> = a.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["name"].as_str().unwrap().to_owned(), s["targets"].clone()))
        .collect();
    assert_eq!(
        listed,
        [
            ("shared-pw".to_owned(), json!(["app", "db"])),
            ("web-1-password".to_owned(), json!(["app"])),
        ]
    );
    let sent = state.keys.secrets("app").await.unwrap();
    assert_eq!(sent.len(), 2);
    assert!(state.keys.secrets("web-1").await.unwrap().is_empty());

    // Its audit entries, by its new name: those made under the old one too.
    let a = call(&app, "GET", "/api/v1/audit?subject=app", &b, None).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let actions: Vec<&str> = a.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    assert_eq!(actions, ["target.renamed", "target.moved", "target.added"]);
    let detail = &a.json["items"][0]["detail"];
    assert_eq!(
        detail,
        &json!({"to": "app", "secrets": ["shared-pw", "web-1-password"]})
    );
}

#[tokio::test]
async fn config_and_sandbox_targets_are_not_the_admin_apis() {
    let (state, _dir, _agent) = dev_admin_state().await;
    // An agent's sandbox target, registered as the dev principal.
    let sandbox = salsa_control::inventory::Target::vnc(
        "sbx-a".into(),
        "a.sbx.invalid".into(),
        443,
        None,
        Vec::new(),
    )
    .with_websocket(Some(salsa_control::inventory::WebSocket {
        url: "wss://a.sbx.invalid/websockify".into(),
        headers: Vec::new(),
        cert_sha256: None,
    }));
    let sandbox = salsa_control::inventory::Target {
        sandbox: Some(salsa_control::inventory::Sandbox {
            owner: "dev".into(),
            expires_at: i64::MAX,
        }),
        ..sandbox
    };
    state
        .db
        .run(move |s| Ok(s.register_sandbox_target(&sandbox, 1).map(|_| ()).ok()))
        .await
        .unwrap()
        .unwrap();
    let app = crate::http::router(state);
    let b = browser();
    // Config targets: listed and read, with their source; never written or deleted here.
    let a = call(&app, "GET", "/api/v1/admin/targets", &b, None).await;
    let listed: Vec<(&str, &str)> = a.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["settings"]["name"].as_str().unwrap(),
                t["source"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(listed, [("dev-ssh", "config"), ("dev-vnc", "config")]);
    let a = call(&app, "GET", "/api/v1/admin/targets/dev-ssh", &b, None).await;
    let tag = tagged(&a, 200);
    let settings = a.json["settings"].clone();
    for pre in ["*", tag.as_str()] {
        let headers = with(&b, &[header("if-match", pre)]);
        let a = send(
            &app,
            "PUT",
            "/api/v1/admin/targets/dev-ssh",
            &headers,
            Some(&changed(settings.clone(), "/tags", json!(["x"]))),
        )
        .await;
        problem(&a, 403, "forbidden", &[]);
        assert_eq!(
            a.json["detail"],
            "dev-ssh comes from --dev's config file: change it there"
        );
        let a = call(
            &app,
            "DELETE",
            "/api/v1/admin/targets/dev-ssh",
            &headers,
            None,
        )
        .await;
        problem(&a, 403, "forbidden", &[]);
    }
    let a = send(
        &app,
        "PUT",
        "/api/v1/admin/targets/dev-ssh",
        &with(&b, &[header("if-none-match", "*")]),
        Some(&settings),
    )
    .await;
    problem(&a, 412, "exists", &[]);
    // A sandbox target: in no list, 404 to read or delete, and its name refused for a write.
    let a = call(&app, "GET", "/api/v1/admin/targets?q=sbx", &b, None).await;
    assert_eq!(a.json["items"], json!([]), "{a:?}");
    let a = call(&app, "GET", "/api/v1/admin/targets/sbx-a", &b, None).await;
    problem(&a, 404, "not_found", &[]);
    let a = call(
        &app,
        "DELETE",
        "/api/v1/admin/targets/sbx-a",
        &with(&b, &[header("if-match", "*")]),
        None,
    )
    .await;
    problem(&a, 404, "not_found", &[]);
    let a = send(
        &app,
        "PUT",
        "/api/v1/admin/targets/sbx-a",
        &with(&b, &[header("if-none-match", "*")]),
        Some(&ssh_doc("sbx-a", &[])),
    )
    .await;
    problem(&a, 400, "invalid_request", &[("path", "name")]);
    // The agent API's own paths aren't shadowed: DELETE /targets/{name} is still the sandbox's.
    let a = call(&app, "DELETE", "/api/v1/targets/sbx-none", &b, None).await;
    assert_ne!(a.status.as_u16(), 405, "{a:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_desktops_secret_may_be_short() {
    // A Mac account's password can be a few bytes, which ARD sends as it is: a secret bound to
    // vnc targets alone may be 1 to 7 bytes. One bound to an ssh target, or to a target that
    // doesn't exist yet, needs 8, which an agent's jobs' output can mask.
    let (state, dir, _agent) = dev_admin_state().await;
    let app = crate::http::router(state.clone());
    let b = browser();
    let put = |name: &'static str, value: &'static str, targets: &'static [&'static str]| {
        let app = app.clone();
        let b = b.clone();
        async move {
            send(
                &app,
                "PUT",
                &format!("/api/v1/admin/secrets/{name}"),
                &with(&b, &[header("if-none-match", "*")]),
                Some(&json!({"value": value, "targets": targets})),
            )
            .await
        }
    };
    for (name, targets) in [
        ("ssh-pw", &["dev-ssh"][..]),
        ("both-pw", &["dev-vnc", "dev-ssh"][..]),
        ("later-pw", &["dev-vnc", "not-yet"][..]),
    ] {
        let a = put(name, "bob12", targets).await;
        problem(&a, 400, "invalid_request", &[("body", "/value")]);
        assert!(!a.json.to_string().contains("bob12"), "{a:?}");
        assert!(a.json.to_string().contains("vnc or rdp"), "{a:?}");
    }
    for (name, value) in [("mac-pw", "bob12"), ("one-pw", "k")] {
        let a = put(name, value, &["dev-vnc"]).await;
        tagged(&a, 201);
        let file = dir.path().join(format!("state/keys/vault/{name}.json"));
        let held: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(held["value"], value);
    }
    // The empty value is still refused, for desktops too.
    let a = put("empty-pw", "", &["dev-vnc"]).await;
    problem(&a, 400, "invalid_request", &[("body", "/value")]);
}

#[tokio::test(flavor = "current_thread")]
async fn no_secret_value_leaves_the_vault() {
    let (state, dir, _agent) = dev_admin_state().await;
    let app = crate::http::router(state.clone());
    let b = browser();
    // A first round before the capture registers the log lines' callsites: an event is dropped
    // while another thread (a test beside this one) registers its callsite, so the lines this
    // test reads must have been registered before it reads them.
    let a = send(
        &app,
        "PUT",
        "/api/v1/admin/secrets/warm-up",
        &with(&b, &[header("if-none-match", "*")]),
        Some(&json!({"value": "warm-up-value", "targets": ["web-1"]})),
    )
    .await;
    let warm = tagged(&a, 201);
    let a = call(
        &app,
        "DELETE",
        "/api/v1/admin/secrets/warm-up",
        &with(&b, &[header("if-match", &warm)]),
        None,
    )
    .await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    let (logs, _guard) = crate::testlog::Logs::capture();
    let uri = "/api/v1/admin/secrets/web-pw";
    let (v1, v2) = ("hunter2-first-value", "hunter2-second-value");
    let mut answers = Vec::new();
    let a = send(
        &app,
        "PUT",
        uri,
        &with(&b, &[header("if-none-match", "*")]),
        Some(&json!({"value": v1, "targets": ["web-1"]})),
    )
    .await;
    let s1 = tagged(&a, 201);
    assert_eq!(
        a.json.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["name", "targets", "updated_at", "etag"]
    );
    answers.push(a.json.to_string());
    // A rebinding without the value is refused, naming /value.
    let a = send(
        &app,
        "PUT",
        uri,
        &with(&b, &[header("if-match", &s1)]),
        Some(&json!({"targets": ["web-1", "web-2"]})),
    )
    .await;
    problem(&a, 400, "invalid_request", &[("body", "/value")]);
    answers.push(a.json.to_string());
    // Refusals of the value's rules hold no value.
    for (body, pointer) in [
        (json!({"value": "hunter2", "targets": ["web-1"]}), "/value"),
        (
            json!({"value": "hunter2-\nline", "targets": ["web-1"]}),
            "/value",
        ),
        (json!({"value": v2, "targets": ["Web"]}), "/targets/0"),
        (json!({"value": v2, "targets": []}), "/targets"),
        (json!({"value": v2, "targets": ["w", "w"]}), "/targets"),
        (json!({"value": v2, "targets": ["w"], "x": 1}), "/x"),
        (json!({"value": 12_345_678, "targets": ["w"]}), "/value"),
    ] {
        let a = send(
            &app,
            "PUT",
            uri,
            &with(&b, &[header("if-match", &s1)]),
            Some(&body),
        )
        .await;
        problem(&a, 400, "invalid_request", &[("body", pointer)]);
        assert!(!a.json.to_string().contains("hunter2"), "{a:?}");
        answers.push(a.json.to_string());
    }
    let a = send(
        &app,
        "PUT",
        uri,
        &with(&b, &[header("if-match", &s1)]),
        Some(&json!({"value": v2, "targets": ["web-2", "web-1"]})),
    )
    .await;
    let s2 = tagged(&a, 200);
    assert_eq!(a.json["targets"], json!(["web-1", "web-2"]));
    answers.push(a.json.to_string());
    let a = call(&app, "GET", "/api/v1/admin/secrets", &b, None).await;
    assert_eq!(a.json["items"][0]["etag"], s2.as_str());
    answers.push(a.json.to_string());
    // The file holds it, 0600, and nothing else does.
    let file = dir.path().join("state/keys/vault/web-pw.json");
    let held: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(held["value"], v2);
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions())
            & 0o777,
        0o600
    );
    let audit = state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .iter()
        .map(|e| e.to_value().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(audit.contains("secret.set"), "{audit}");
    let a = call(
        &app,
        "DELETE",
        uri,
        &with(&b, &[header("if-match", &s2)]),
        None,
    )
    .await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    let db = std::fs::read(dir.path().join("state/salsa.db")).unwrap_or_default();
    let ipc = format!(
        "{:?}",
        salsa_ipc::keys::ToKeys::PutSecret {
            id: 1,
            name: "web-pw".into(),
            targets: vec!["web-1".into()],
            value: salsa_ipc::Secret::new(v1.as_bytes().to_vec()),
            precondition: salsa_ipc::keys::Precondition::Absent,
        }
    );
    assert!(ipc.contains("value_len: 19"), "{ipc}");
    let text = logs.text();
    assert!(text.contains("admin: secret written"), "{text}");
    assert!(
        text.contains("secret written"),
        "the keys process's line: {text}"
    );
    for value in [v1, v2] {
        for (what, haystack) in [
            ("an answer", answers.join("\n")),
            ("a log line", text.clone()),
            ("the audit log", audit.clone()),
            ("the IPC's Debug", ipc.clone()),
        ] {
            assert!(
                !haystack.contains(value),
                "{what} holds the value: {haystack}"
            );
        }
        assert!(
            !db.windows(value.len()).any(|w| w == value.as_bytes()),
            "salsa.db holds the value"
        );
    }
}

#[tokio::test]
async fn admin_lists_page_with_a_cursor() {
    let (state, _dir, _agent) = dev_admin_state().await;
    let app = crate::http::router(state.clone());
    let b = browser();
    let none = with(&b, &[header("if-none-match", "*")]);
    for i in 0..7 {
        let name = format!("lst-{i}");
        let a = send(
            &app,
            "PUT",
            &format!("/api/v1/admin/targets/{name}"),
            &none,
            Some(&ssh_doc(&name, &[])),
        )
        .await;
        tagged(&a, 201);
        let a = send(
            &app,
            "PUT",
            &format!("/api/v1/admin/secrets/{name}-pw"),
            &none,
            Some(
                &json!({"value": "abcdefgh", "targets": [if i % 2 == 0 { "even" } else { "odd" }]}),
            ),
        )
        .await;
        tagged(&a, 201);
    }
    // Every page in turn: each item once, in name order, each with its GET's tag.
    let walk = async |first: &str| -> Vec<String> {
        let mut names = Vec::new();
        let mut uri = first.to_owned();
        loop {
            let a = call(&app, "GET", &uri, &b, None).await;
            assert_eq!(a.status.as_u16(), 200, "{a:?}");
            for item in a.json["items"].as_array().unwrap() {
                let name = item["settings"]["name"]
                    .as_str()
                    .or(item["name"].as_str())
                    .unwrap()
                    .to_owned();
                names.push(name);
            }
            match a.json["next_cursor"].as_str() {
                None => return names,
                Some(c) => {
                    let base = first.split('?').next().unwrap();
                    let filters: Vec<&str> = first
                        .split_once('?')
                        .map_or("", |(_, q)| q)
                        .split('&')
                        .filter(|p| !p.is_empty() && !p.starts_with("cursor="))
                        .collect();
                    uri = format!("{base}?{}&cursor={c}", filters.join("&"));
                }
            }
        }
    };
    let all = walk("/api/v1/admin/targets?limit=3").await;
    assert_eq!(
        all,
        [
            "dev-ssh", "dev-vnc", "lst-0", "lst-1", "lst-2", "lst-3", "lst-4", "lst-5", "lst-6"
        ]
    );
    assert_eq!(
        walk("/api/v1/admin/targets?limit=2&q=LST").await,
        [
            "lst-0", "lst-1", "lst-2", "lst-3", "lst-4", "lst-5", "lst-6"
        ]
    );
    assert_eq!(walk("/api/v1/admin/targets?kind=vnc").await, ["dev-vnc"]);
    let secrets = walk("/api/v1/admin/secrets?limit=2").await;
    assert_eq!(
        secrets,
        (0..7).map(|i| format!("lst-{i}-pw")).collect::<Vec<_>>()
    );
    assert_eq!(
        walk("/api/v1/admin/secrets?limit=1&target=odd").await,
        ["lst-1-pw", "lst-3-pw", "lst-5-pw"]
    );
    // An item's tag is its GET's.
    let a = call(&app, "GET", "/api/v1/admin/targets?q=lst-3", &b, None).await;
    let listed = a.json["items"][0]["etag"].clone();
    let a = call(&app, "GET", "/api/v1/admin/targets/lst-3", &b, None).await;
    assert_eq!(listed, a.json["etag"]);
    // limit's bounds, filters' rules, and a cursor used with another filter.
    for (uri, name) in [
        ("/api/v1/admin/targets?limit=0", "limit"),
        ("/api/v1/admin/targets?limit=201", "limit"),
        ("/api/v1/admin/targets?kind=telnet", "kind"),
        ("/api/v1/admin/targets?q=", "q"),
        ("/api/v1/admin/targets?bogus=1", "bogus"),
        ("/api/v1/admin/targets?q=a&q=b", "q"),
        ("/api/v1/admin/secrets?limit=0", "limit"),
        ("/api/v1/admin/secrets?target=Bad", "target"),
        ("/api/v1/admin/secrets?q=x", "q"),
    ] {
        let a = call(&app, "GET", uri, &b, None).await;
        problem(&a, 400, "invalid_request", &[("query", name)]);
    }
    let a = call(&app, "GET", "/api/v1/admin/targets?limit=200", &b, None).await;
    assert_eq!(a.status.as_u16(), 200);
    let a = call(&app, "GET", "/api/v1/admin/targets?limit=1&q=lst", &b, None).await;
    let cursor = a.json["next_cursor"].as_str().unwrap().to_owned();
    let a = call(
        &app,
        "GET",
        &format!("/api/v1/admin/targets?limit=1&q=dev&cursor={cursor}"),
        &b,
        None,
    )
    .await;
    problem(&a, 400, "invalid_request", &[("query", "cursor")]);
    let a = call(
        &app,
        "GET",
        "/api/v1/admin/secrets?limit=1&target=odd",
        &b,
        None,
    )
    .await;
    let cursor = a.json["next_cursor"].as_str().unwrap().to_owned();
    let a = call(
        &app,
        "GET",
        &format!("/api/v1/admin/secrets?limit=1&target=even&cursor={cursor}"),
        &b,
        None,
    )
    .await;
    problem(&a, 400, "invalid_request", &[("query", "cursor")]);
}

#[tokio::test]
async fn every_admin_write_is_audited_as_its_caller() {
    let (state, _root, _ci, boss) = admin_state().await;
    let (carol, carol_id) = signed_in(&state, "carol", &["admin"]).await;
    let app = crate::http::router(state.clone());
    let session = |more: &[(&'static str, String)]| {
        with(
            &with(
                &h(&[("host", LOGIN_HOST), SO]),
                std::slice::from_ref(&carol),
            ),
            more,
        )
    };
    let a = send(
        &app,
        "PUT",
        "/api/v1/admin/targets/aud-1",
        &session(&[header("if-none-match", "*")]),
        Some(&ssh_doc("aud-1", &["ops"])),
    )
    .await;
    let t = tagged(&a, 201);
    let a = call(
        &app,
        "DELETE",
        "/api/v1/admin/targets/aud-1",
        &session(&[header("if-match", &t)]),
        None,
    )
    .await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    let a = send(
        &app,
        "PUT",
        "/api/v1/admin/secrets/aud-pw",
        &session(&[header("if-none-match", "*")]),
        Some(&json!({"value": "abcdefgh-1", "targets": ["aud-1"]})),
    )
    .await;
    let s = tagged(&a, 201);
    let a = call(
        &app,
        "DELETE",
        "/api/v1/admin/secrets/aud-pw",
        &session(&[header("if-match", &s)]),
        None,
    )
    .await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    // A service principal's write, by DPoP.
    let agent = TestAgent::new(&state, &boss);
    let uri = "/api/v1/admin/targets/aud-2";
    let headers = with(
        &dpop(&agent, "PUT", LOGIN_HOST, uri),
        &[header("if-none-match", "*")],
    );
    let a = send(&app, "PUT", uri, &headers, Some(&ssh_doc("aud-2", &[]))).await;
    tagged(&a, 201);
    // A refused write is never audited.
    let headers = with(
        &dpop(&agent, "PUT", LOGIN_HOST, uri),
        &[header("if-none-match", "*")],
    );
    let a = send(&app, "PUT", uri, &headers, Some(&ssh_doc("aud-2", &[]))).await;
    problem(&a, 412, "exists", &[]);
    let entries: Vec<(String, String, String, Value)> = state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .iter()
        .map(|e| {
            let v = e.to_value();
            (
                v["actor"].as_str().unwrap_or_default().to_owned(),
                v["action"].as_str().unwrap_or_default().to_owned(),
                v["subject"].as_str().unwrap_or_default().to_owned(),
                v["detail"].clone(),
            )
        })
        .filter(|(_, _, subject, _)| subject.starts_with("aud-"))
        .collect();
    let shown: Vec<(&str, &str, &str)> = entries
        .iter()
        .map(|(a, b, c, _)| (a.as_str(), b.as_str(), c.as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            (carol_id.as_str(), "target.added", "aud-1"),
            (carol_id.as_str(), "target.removed", "aud-1"),
            (carol_id.as_str(), "secret.set", "aud-pw"),
            (carol_id.as_str(), "secret.removed", "aud-pw"),
            (boss.as_str(), "target.added", "aud-2"),
        ]
    );
    assert_eq!(entries[0].3["replaced"], false);
    assert_eq!(
        entries[2].3,
        json!({"targets": ["aud-1"], "replaced": false})
    );
}

/// A client target's `AdminTarget` says where its enrolment stands (`client`,
/// null for any other target), and `admin_target_client_code` makes it a code with what its
/// computer needs: the server's URL, its certificate's pin and the client builds offered. A
/// target that isn't a client's has no code (404), and the code is audited, never logged.
#[tokio::test]
async fn a_client_target_shows_its_enrolment_and_makes_codes() {
    let (mut state, dir, _agent) = dev_admin_state().await;
    let downloads = dir.path().join("downloads");
    std::fs::create_dir(&downloads).unwrap();
    for file in [
        "salsa-client-linux-x86_64",
        "salsa-client-linux-aarch64",
        "README",
    ] {
        std::fs::write(downloads.join(file), "x").unwrap();
    }
    let mut config = (*state.config).clone();
    config.targets.client_downloads = Some(downloads);
    state.config = std::sync::Arc::new(config);
    state.public.set("https://127.0.0.1:8443".into()).unwrap();
    let pin = crate::tls::test_served(dir.path(), &state);
    let app = crate::http::router(state.clone());
    let none = with(&browser(), &[header("if-none-match", "*")]);
    let desk = changed(vnc_doc("desk"), "/address", json!({"type": "client"}));
    let a = send(
        &app,
        "PUT",
        "/api/v1/admin/targets/desk",
        &none,
        Some(&desk),
    )
    .await;
    tagged(&a, 201);
    let not_yet = json!({"hostname": null, "enrolled_at": null, "connected": false,
                         "code_expires_at": null, "key": null, "waiting": false,
                         "version": null, "build": null});
    assert_eq!(a.json["client"], not_yet, "{a:?}");
    let a = send(
        &app,
        "PUT",
        "/api/v1/admin/targets/mac",
        &none,
        Some(&vnc_doc("mac")),
    )
    .await;
    tagged(&a, 201);
    assert_eq!(a.json["client"], Value::Null, "{a:?}");

    let code = send(
        &app,
        "POST",
        "/api/v1/admin/targets/desk/client/code",
        &browser(),
        None,
    )
    .await;
    assert_eq!(code.status.as_u16(), 201, "{code:?}");
    let shown = code.json["code"].as_str().unwrap().to_owned();
    assert_eq!(shown.len(), 24, "{shown}");
    assert_eq!(code.json["url"], "https://127.0.0.1:8443");
    assert_eq!(code.json["pin"], pin);
    assert_eq!(
        code.json["downloads"],
        json!(["salsa-client-linux-aarch64", "salsa-client-linux-x86_64"])
    );
    let expires = code.json["expires_at"].clone();
    // The target now shows the code's end; the list shows the same.
    let a = send(&app, "GET", "/api/v1/admin/targets/desk", &browser(), None).await;
    assert_eq!(a.json["client"]["code_expires_at"], expires, "{a:?}");
    let list = send(&app, "GET", "/api/v1/admin/targets", &browser(), None).await;
    let items = list.json["items"].as_array().unwrap();
    let of = |name: &str| {
        items
            .iter()
            .find(|t| t["settings"]["name"] == name)
            .unwrap()["client"]
            .clone()
    };
    assert_eq!(of("desk")["code_expires_at"], expires);
    assert_eq!(of("dev-vnc"), Value::Null);

    // Enrolled: its host name and time; connected only while its link is open.
    let enrolled = state
        .db
        .run(move |s| s.enrol_client(&shown, "pc-1", salsa_control::store::now()))
        .await
        .unwrap()
        .unwrap();
    let a = send(&app, "GET", "/api/v1/admin/targets/desk", &browser(), None).await;
    assert_eq!(a.json["client"]["hostname"], "pc-1", "{a:?}");
    assert!(a.json["client"]["enrolled_at"].is_string(), "{a:?}");
    assert_eq!(a.json["client"]["connected"], false);
    assert_eq!(a.json["client"]["code_expires_at"], Value::Null);
    drop(enrolled);

    // No code for a target that isn't a client's, or none at all; nor with a query.
    for (uri, status) in [
        ("/api/v1/admin/targets/mac/client/code", 404),
        ("/api/v1/admin/targets/nope/client/code", 404),
        ("/api/v1/admin/targets/desk/client/code?x=1", 400),
    ] {
        let a = send(&app, "POST", uri, &browser(), None).await;
        assert_eq!(a.status.as_u16(), status, "{uri}: {a:?}");
    }
    // The code is audited as its maker, by its end.
    let entries = state.db.run(|s| s.audit_entries(0)).await.unwrap();
    assert!(
        entries.iter().any(|e| e.action == "client.code"
            && e.subject == "desk"
            && e.detail["expires_at"].is_string()),
        "{entries:?}"
    );
}

/// An enrolment key made (shown once, with the URL, the pin and the
/// downloads), listed with its maker and its count, and revoked; a computer it enrolled with
/// admission waits (listed, `client.waiting` on its target, in no folder), then is admitted into
/// the key's folder with its shell, or refused (its targets removed); each change audited as the
/// caller.
#[tokio::test]
async fn enrolment_keys_are_made_listed_and_revoked_and_waiting_computers_admitted_or_refused() {
    let (state, dir, _agent) = dev_admin_state().await;
    state.public.set("https://127.0.0.1:8443".into()).unwrap();
    let pin = crate::tls::test_served(dir.path(), &state);
    let app = crate::http::router(state.clone());
    let keys = "/api/v1/admin/client-keys";
    let input = json!({"folder": "floor-3", "offers": "both", "shell_user": "ops", "admit": true,
                       "cap": 2, "per_minute": 60, "ttl_s": 3600});

    // Each rule refused at its member.
    for (pointer, value) in [
        ("/folder", json!("Floor 3")),
        ("/offers", json!("all")),
        ("/shell_user", json!(null)),
        ("/admit", json!("yes")),
        ("/cap", json!(0)),
        ("/per_minute", json!(10_001)),
        ("/ttl_s", json!(31_536_001)),
    ] {
        let a = send(
            &app,
            "POST",
            keys,
            &browser(),
            Some(&changed(input.clone(), pointer, value)),
        )
        .await;
        assert_eq!(a.status.as_u16(), 400, "{pointer}: {a:?}");
        assert_eq!(a.json["errors"][0]["name"], pointer, "{a:?}");
    }
    let desktop_with_user = changed(input.clone(), "/offers", json!("desktop"));
    let a = send(&app, "POST", keys, &browser(), Some(&desktop_with_user)).await;
    assert_eq!(a.json["errors"][0]["name"], "/shell_user", "{a:?}");
    let a = send(
        &app,
        "POST",
        &format!("{keys}?x=1"),
        &browser(),
        Some(&input),
    )
    .await;
    assert_eq!(a.status.as_u16(), 400, "{a:?}");
    let mut extra = input.clone();
    extra["bogus"] = json!(1);
    let a = send(&app, "POST", keys, &browser(), Some(&extra)).await;
    assert_eq!(a.status.as_u16(), 400, "{a:?}");
    assert!(state.db.run(|s| s.client_keys()).await.unwrap().is_empty());

    // Made: the key this once, and what each computer needs.
    let a = send(&app, "POST", keys, &browser(), Some(&input)).await;
    assert_eq!(a.status.as_u16(), 201, "{a:?}");
    let key = a.json["key"].as_str().unwrap().to_owned();
    assert!(key.starts_with("sek_") && key.len() == 47, "{key}");
    assert_eq!(a.json["url"], "https://127.0.0.1:8443");
    assert_eq!(a.json["pin"], pin);
    assert_eq!(a.json["downloads"], json!([]));
    let made = a.json["client_key"].clone();
    let id = made["id"].as_str().unwrap().to_owned();
    assert_eq!(
        (
            &made["folder"],
            &made["offers"],
            &made["shell_user"],
            &made["admit"],
            &made["cap"],
            &made["enrolled"],
            &made["made_by"],
            &made["who"],
            &made["state"],
            &made["revoked_at"],
        ),
        (
            &json!("floor-3"),
            &json!("both"),
            &json!("ops"),
            &json!(true),
            &json!(2),
            &json!(0),
            &json!("dev"),
            &json!("dev"),
            &json!("live"),
            &json!(null),
        ),
        "{made}"
    );
    // Listed, the newest first, never with the key.
    let list = send(&app, "GET", keys, &browser(), None).await;
    assert_eq!(list.json["items"], json!([made]), "{list:?}");
    assert!(!list.json.to_string().contains(&key));

    // Two computers enrol with it; each waits.
    let enrol = |hostname: &'static str| {
        let (app, key) = (app.clone(), key.clone());
        async move {
            let body = json!({"key": key, "hostname": hostname, "host_key": PIN});
            let headers = h(&[("content-type", "application/json")]);
            let a = call(
                &app,
                "POST",
                "/client/enrol",
                &headers,
                Some(body.to_string()),
            )
            .await;
            assert_eq!(a.status.as_u16(), 200, "{a:?}");
            assert_eq!(a.json["waiting"], true, "{a:?}");
            a.json["target"].as_str().unwrap().to_owned()
        }
    };
    assert_eq!(enrol("PC-1").await, "pc-1");
    assert_eq!(enrol("PC-2").await, "pc-2");
    let a = send(&app, "GET", "/api/v1/admin/targets/pc-1", &browser(), None).await;
    assert_eq!(a.json["group"], Value::Null, "{a:?}");
    assert_eq!(a.json["client"]["waiting"], true, "{a:?}");
    assert_eq!(a.json["client"]["key"], id.as_str(), "{a:?}");
    let waiting = send(
        &app,
        "GET",
        "/api/v1/admin/waiting-computers",
        &browser(),
        None,
    )
    .await;
    let items = waiting.json["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{waiting:?}");
    assert_eq!(
        (
            &items[0]["name"],
            &items[0]["shell"],
            &items[0]["hostname"],
            &items[0]["key"],
            &items[0]["folder"]
        ),
        (
            &json!("pc-1"),
            &json!("pc-1-shell"),
            &json!("PC-1"),
            &json!(id),
            &json!("floor-3")
        )
    );
    let page = send(
        &app,
        "GET",
        "/api/v1/admin/waiting-computers?limit=1",
        &browser(),
        None,
    )
    .await;
    assert!(page.json["next_cursor"].is_string(), "{page:?}");

    // Admitted: it and its shell in floor-3, waiting no more.
    let a = send(
        &app,
        "POST",
        "/api/v1/admin/targets/pc-1/client/admit",
        &browser(),
        None,
    )
    .await;
    tagged(&a, 200);
    assert_eq!(a.json["group"], "floor-3", "{a:?}");
    assert_eq!(a.json["client"]["waiting"], false, "{a:?}");
    let shell = send(
        &app,
        "GET",
        "/api/v1/admin/targets/pc-1-shell",
        &browser(),
        None,
    )
    .await;
    assert_eq!(shell.json["group"], "floor-3", "{shell:?}");
    // Refused: its targets removed.
    let a = send(
        &app,
        "POST",
        "/api/v1/admin/targets/pc-2/client/refuse",
        &browser(),
        None,
    )
    .await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    for name in ["pc-2", "pc-2-shell"] {
        let a = send(
            &app,
            "GET",
            &format!("/api/v1/admin/targets/{name}"),
            &browser(),
            None,
        )
        .await;
        assert_eq!(a.status.as_u16(), 404, "{name}: {a:?}");
    }
    // Neither again, nor a target that never waited, nor with a query.
    for (uri, status) in [
        ("/api/v1/admin/targets/pc-1/client/admit", 404),
        ("/api/v1/admin/targets/pc-1/client/refuse", 404),
        ("/api/v1/admin/targets/pc-2/client/admit", 404),
        ("/api/v1/admin/targets/dev-vnc/client/refuse", 404),
        ("/api/v1/admin/targets/Bad_Name/client/admit", 404),
        ("/api/v1/admin/targets/pc-1/client/admit?x=1", 400),
    ] {
        let a = send(&app, "POST", uri, &browser(), None).await;
        assert_eq!(a.status.as_u16(), status, "{uri}: {a:?}");
    }
    let waiting = send(
        &app,
        "GET",
        "/api/v1/admin/waiting-computers",
        &browser(),
        None,
    )
    .await;
    assert_eq!(waiting.json["items"], json!([]), "{waiting:?}");

    // The key is at its cap; revoked, it says so, and again changes nothing.
    let list = send(&app, "GET", keys, &browser(), None).await;
    assert_eq!(list.json["items"][0]["enrolled"], 2, "{list:?}");
    assert_eq!(list.json["items"][0]["state"], "full", "{list:?}");
    let revoke = format!("{keys}/{id}/revoke");
    let a = send(&app, "POST", &revoke, &browser(), None).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    assert_eq!(a.json["state"], "revoked", "{a:?}");
    let at = a.json["revoked_at"].clone();
    assert!(at.is_string(), "{a:?}");
    let again = send(&app, "POST", &revoke, &browser(), None).await;
    assert_eq!(again.json["revoked_at"], at, "{again:?}");
    for (uri, status) in [
        (format!("{keys}/ek-000000000000/revoke"), 404),
        (format!("{revoke}?x=1"), 400),
    ] {
        let a = send(&app, "POST", &uri, &browser(), None).await;
        assert_eq!(a.status.as_u16(), status, "{uri}: {a:?}");
    }

    // Each change audited as its caller, once.
    let entries = state.db.run(|s| s.audit_entries(0)).await.unwrap();
    let by = |action: &str| {
        entries
            .iter()
            .filter(|e| e.action == action)
            .map(|e| (e.actor.as_str(), e.subject.as_str()))
            .collect::<Vec<_>>()
    };
    assert_eq!(by("client_key.made"), [("dev", id.as_str())]);
    assert_eq!(by("client_key.revoked"), [("dev", id.as_str())]);
    assert_eq!(by("client.admitted"), [("dev", "pc-1")]);
    assert_eq!(by("client.refused"), [("dev", "pc-2")]);
    assert!(!entries.iter().any(|e| e.detail.to_string().contains(&key)));
}

#[tokio::test]
async fn an_admin_reads_the_ssh_user_ca_as_salsa_ca_show_prints_it() {
    // The line the keys process holds, its fingerprint; an admin's only.
    let (state, root, _, _) = admin_state().await;
    let (carol, _) = signed_in(&state, "carol", &["admin"]).await;
    let (alice, _) = signed_in(&state, "alice", &["ops"]).await;
    let app = crate::http::router(state.clone());
    let as_ = |cookie: &(&'static str, String)| {
        with(
            &h(&[("host", LOGIN_HOST), SO]),
            std::slice::from_ref(cookie),
        )
    };
    let uri = "/api/v1/admin/ssh-user-ca";

    let a = send(&app, "GET", uri, &as_(&carol), None).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let (store, _) = salsa_keys::FileKeyStore::open(&root.path().join("state")).unwrap();
    assert_eq!(
        a.json,
        json!({"public_key": store.public_line(), "fingerprint": store.fingerprint()})
    );
    assert!(
        std::fs::read_to_string(root.path().join("state/keys/ssh-user-ca.pub"))
            .unwrap()
            .starts_with(a.json["public_key"].as_str().unwrap()),
        "{a:?}"
    );

    problem(
        &send(&app, "GET", uri, &as_(&alice), None).await,
        403,
        "forbidden",
        &[],
    );
    problem(
        &send(&app, "GET", &format!("{uri}?x=1"), &as_(&carol), None).await,
        400,
        "invalid_request",
        &[("query", "x")],
    );
}
