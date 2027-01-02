//! `salsa-dev mcp call` and `salsa-dev mcp token` (salsa_dev::mcp) against real servers: a held
//! confirmation as `--dev`'s dev agent on a target tagged prod, confirmed and made again; and on a
//! login-mode server with the test IdP, a person's connector token, made by signing in, whose call
//! is held for them.

mod common;

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

use salsa_control::Store;
use salsa_control::inventory::TargetInput;
use salsa_dev::mcp::{self, Auth, Client};
use salsa_dev::testenv::Sshd;
use serde_json::{Map, Value, json};

fn args(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        other => panic!("not an object: {other}"),
    }
}

/// The approval a held call's result names; panics unless it is `approval_required`.
fn approval(result: &Value) -> String {
    assert_eq!(result["isError"], true, "{result}");
    assert_eq!(
        result["structuredContent"]["code"], "approval_required",
        "{result}"
    );
    result["structuredContent"]["approval"]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn dev_call_is_held_then_runs_once_confirmed() {
    let sshd = Sshd::start().expect("starting the test sshd");
    let info = sshd.info().clone();
    info.allow("dev-ssh").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("salsa.toml");
    std::fs::write(
        &config,
        format!(
            "{}tags = [\"prod\"]\n",
            info.target_toml("dev-ssh", &info.pin())
        ),
    )
    .unwrap();
    let (mut server, _stdout, startup) = common::serve_dev(dir.path(), &config, |_| {});
    let state = dir.path().join("state");
    info.trust_state(&state).unwrap();
    let url = startup["url"].as_str().unwrap().trim_end_matches('/');

    // --dev's agent file, as the CLI finds it.
    let file = mcp::dev_agent_file(Some(&state)).unwrap();
    let agent = salsa_dev::agent::AgentFile::read(&file).unwrap();
    let run = || async {
        let mut client = Client::connect(url, Auth::Agent(agent.clone()), None, true)
            .await
            .unwrap();
        let key = mcp::open_key("dev-ssh");
        mcp::call(
            &mut client,
            Some(("dev-ssh", &key)),
            "shell_run",
            args(json!({"cmd": "echo mcp-call-ran"})),
        )
        .await
        .unwrap()
    };

    // Held, and the same call again finds the same session and approval.
    let first = run().await;
    assert!(first.opened);
    let id = approval(&first.result);
    let again = run().await;
    assert_eq!(again.handle, first.handle);
    assert_eq!(approval(&again.result), id);

    // The dev user confirms it (as the app does, same-origin, by `approval_decide`), and the call
    // runs.
    let origin = url.to_owned();
    let (status, body) = salsa_dev::client::http_request(
        url,
        "POST",
        &format!("/api/v1/me/approvals/{id}"),
        &[
            ("Sec-Fetch-Site", "same-origin"),
            ("Origin", &origin),
            ("Content-Type", "application/json"),
        ],
        Some(br#"{"decision":"confirm"}"#),
        true,
    )
    .await
    .unwrap();
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let ran = run().await;
    assert_eq!(ran.result["isError"], false, "{}", ran.result);
    let sc = &ran.result["structuredContent"];
    assert_eq!(sc["exit_code"], 0, "{sc}");
    assert!(
        sc["head"].as_str().unwrap().contains("mcp-call-ran"),
        "{sc}"
    );

    // A call the server refuses is an error, not a result.
    let mut client = Client::connect(url, Auth::Agent(agent.clone()), None, true)
        .await
        .unwrap();
    let e = client.call("no_such_tool", Map::new()).await.unwrap_err();
    assert!(e.to_string().contains("Unknown tool"), "{e:#}");
    // So is a token the server doesn't know.
    let mut client = Client::connect(url, Auth::Token("salsa_ct_nope".into()), None, true)
        .await
        .unwrap();
    let e = client.discover().await.unwrap_err();
    assert!(e.to_string().contains("HTTP 401"), "{e:#}");

    let _ = server.kill();
    let _ = server.wait();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connector_token_made_by_signing_in_is_held_for_its_person() {
    let sshd = Sshd::start().expect("starting the test sshd");
    let info = sshd.info().clone();
    info.allow("prod-ssh").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let mut store = Store::open(&state).unwrap();
    let entry = TargetInput {
        group: None,
        client: false,
        client_of: None,
        name: "prod-ssh".into(),
        kind: salsa_control::inventory::TargetKind::Ssh,
        host: Some("127.0.0.1".into()),
        port: Some(i64::from(info.port)),
        url: None,
        headers: Vec::new(),
        user: info.user.clone(),
        host_key_sha256: Some(info.host_key_sha256.clone()),
        host_ca: None,
        max_sessions: None,
        sudo_path: None,
        password_ref: None,
        osc52: None,
        osc8_schemes: None,
        roles: vec!["ops".into()],
        tags: vec!["prod".into()],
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
    }
    .check()
    .unwrap();
    store.add_target(&entry, false, 1).unwrap();
    store.grant("alice@example.test", "ops", 1).unwrap();
    drop(store);

    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let public = format!("https://localhost:{port}");
    let idp = salsa_dev::idp::Idp::start(&format!("{public}/auth/oidc/callback"), None)
        .await
        .expect("starting the test IdP (Dex, from the dev shell)");
    let i = idp.info();
    let config = dir.path().join("salsa.toml");
    std::fs::write(
        &config,
        format!(
            "[oidc]\nissuer = {}\nclient_id = {}\nclient_secret_file = {}\nca_file = {}\n\n\
             [dialer]\nallow_loopback = true\n",
            i["issuer"], i["client_id"], i["client_secret_file"], i["ca_file"]
        ),
    )
    .unwrap();
    let web = dir.path().join("web");
    std::fs::create_dir_all(web.join("app")).unwrap();
    std::fs::write(
        web.join("app/index.html"),
        "<div data-testid=\"app\"></div>",
    )
    .unwrap();
    let mut server = Command::new(env!("CARGO_BIN_EXE_salsa"))
        .args(["serve", "--listen", &format!("127.0.0.1:{port}")])
        .args(["--public-url", &public, "--state-dir"])
        .arg(&state)
        .arg("--web-root")
        .arg(&web)
        .arg("--config")
        .arg(&config)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(server.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert!(line.contains("\"listening\""), "{line:?}");
    info.trust_state(&state).unwrap();

    let request = |email: &str, password: &str| mcp::TokenRequest {
        url: public.clone(),
        email: email.into(),
        password: password.into(),
        name: "mcp-call-test".into(),
        tools: vec!["shell_run".into()],
        targets: vec!["prod-ssh".into()],
        ttl_s: 600,
    };
    // A wrong password, and a user without the target's role, make no token.
    let e = mcp::connector_token(&request("alice@example.test", "nope"))
        .await
        .unwrap_err();
    assert!(e.to_string().contains("refused"), "{e:#}");
    let e = mcp::connector_token(&request("bob@example.test", "password"))
        .await
        .unwrap_err();
    assert!(e.to_string().contains("HTTP 400"), "{e:#}");

    let made = mcp::connector_token(&request("alice@example.test", "password"))
        .await
        .unwrap();
    let token = made["token"].as_str().unwrap().to_owned();
    assert!(token.starts_with("salsa_ct_"), "{made}");

    let run = || async {
        let mut client = Client::connect(&public, Auth::Token(token.clone()), None, true)
            .await
            .unwrap();
        let key = mcp::open_key("prod-ssh");
        mcp::call(
            &mut client,
            Some(("prod-ssh", &key)),
            "shell_run",
            args(json!({"cmd": "date"})),
        )
        .await
        .unwrap()
    };
    let first = run().await;
    let id = approval(&first.result);
    let message = first.result["structuredContent"]["message"]
        .as_str()
        .unwrap();
    assert!(message.contains("mcp-call-test (connector)"), "{message}");
    assert_eq!(approval(&run().await.result), id);

    let _ = server.kill();
    let _ = server.wait();
    idp.stop();
}
