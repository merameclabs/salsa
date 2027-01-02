//! Integration tests of login mode: `salsa serve` without `--dev`, with users and
//! sessions made through the store (no IdP is contacted), against a throwaway sshd.

use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::process::{Child, Command, Stdio};

use salsa_control::Store;
use salsa_control::inventory::TargetInput;
use salsa_control::users::Identity;
use salsa_dev::client::{Client, Event};
use salsa_dev::term::{Term, TermEvent};
use salsa_dev::testenv::Sshd;
use salsa_dev::ticket::{Launch, PopKey, process_key};
use salsa_proto::control::{ControlMessage, Open, Role};

mod common;
use common::{PROMPT, STEP, refused};

/// A login-mode server with targets dev-ssh (role ops) and lab-ssh (role lab) on a test sshd,
/// and alice (ops) and bob (lab) signed in.
struct Login {
    _sshd: Sshd,
    server: Child,
    /// `wss://localhost:PORT/swp`.
    swp: String,
    public: String,
    alice: String,
    bob: String,
    /// `salsa serve`'s state directory, whose store the tests change while it runs.
    state: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

impl Drop for Login {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

fn start() -> Login {
    let sshd = Sshd::start().expect("starting the test sshd");
    let info = sshd.info().clone();
    for target in ["dev-ssh", "lab-ssh"] {
        info.allow(target).unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let mut store = Store::open(&state).unwrap();
    for (name, role) in [("dev-ssh", "ops"), ("lab-ssh", "lab")] {
        let entry = TargetInput {
            group: None,
            client: false,
            client_of: None,
            name: name.into(),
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
            roles: vec![role.into()],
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
        }
        .check()
        .unwrap();
        store.add_target(&entry, false, 1).unwrap();
    }
    store.grant("alice@example.test", "ops", 1).unwrap();
    store.grant("bob@example.test", "lab", 1).unwrap();
    let now = salsa_control::store::now();
    let mut session = |sub: &str, email: &str| {
        let user = store
            .upsert_user(
                &Identity {
                    issuer: "https://127.0.0.1:9/dex".into(),
                    subject: sub.into(),
                    email: Some(email.into()),
                    email_verified: true,
                    name: None,
                },
                now,
            )
            .unwrap();
        store
            .create_session(&user, salsa_control::sessions::Method::Oidc, 3600, now)
            .unwrap()
            .expose()
            .to_owned()
    };
    let alice = session("a", "alice@example.test");
    let bob = session("b", "bob@example.test");
    drop(store);

    let secret = dir.path().join("client-secret");
    std::fs::write(&secret, "s\n").unwrap();
    std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
    let config = dir.path().join("salsa.toml");
    std::fs::write(
        &config,
        format!(
            "[oidc]\nissuer = \"https://127.0.0.1:9/dex\"\nclient_id = \"salsa\"\n\
             client_secret_file = {:?}\n\n[dialer]\nallow_loopback = true\n",
            secret.display().to_string()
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
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let public = format!("https://localhost:{port}");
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
    // Sessions log in with certificates from the server's user CA.
    info.trust_state(&state).unwrap();
    Login {
        _sshd: sshd,
        server,
        swp: format!("wss://localhost:{port}/swp"),
        public,
        alice,
        bob,
        state,
        _dir: dir,
    }
}

impl Login {
    /// A connection for `what`, launched by the user signed in with `token`, with the process's
    /// key, after the handshake.
    async fn client(&self, token: &str, what: Launch) -> Client {
        self.attach(token, what, process_key()).await.unwrap()
    }

    /// [`Login::client`] with `key`, or the refusal.
    async fn attach(
        &self,
        token: &str,
        what: Launch,
        key: &PopKey,
    ) -> Result<Client, salsa_dev::term::OpenError> {
        let cookie = format!("__Host-salsa_session={token}");
        let headers = [
            ("Cookie", cookie.as_str()),
            ("Origin", self.public.as_str()),
        ];
        Client::attach_with(&self.swp, true, &what, &headers, key)
            .await
            .map(|(client, _)| client)
            .map_err(salsa_dev::term::other)
    }
}

fn open(target: &str) -> Launch {
    Launch::Open(target.into())
}

fn join(session: &str) -> Launch {
    Launch::Join(session.into())
}

fn resume(session: &str, viewer: &str) -> Launch {
    Launch::Resume {
        session: session.into(),
        viewer: viewer.into(),
    }
}

#[tokio::test]
async fn swp_open_join_resume_follow_ownership_and_roles() {
    let env = start();

    // A target outside the user's roles is unknown_target, exactly as a missing one is: the
    // launch is refused.
    for target in ["lab-ssh", "no-such-target"] {
        let launched = env.attach(&env.alice, open(target), process_key()).await;
        assert_eq!(refused(launched), "unknown_target", "{target}");
    }
    let launched = env.attach(&env.bob, open("dev-ssh"), process_key()).await;
    assert_eq!(refused(launched), "unknown_target");

    // Alice opens dev-ssh.
    let client = env.client(&env.alice, open("dev-ssh")).await;
    let mut term = Term::open_on(client, "dev-ssh", 80, 24).await.unwrap();
    term.wait_text(PROMPT, STEP).await.unwrap();
    let (session, viewer) = (term.session_id.clone(), term.viewer_id.clone());

    // Bob can't launch a Join or a Resume of her session: unknown_session, as if it didn't
    // exist.
    let launched = env.attach(&env.bob, join(&session), process_key()).await;
    assert_eq!(refused(launched), "unknown_session");
    let launched = env
        .attach(&env.bob, resume(&session, &viewer), process_key())
        .await;
    assert_eq!(refused(launched), "unknown_session");

    // Her own Join works, as a viewer; and so does her Resume of her controller slot.
    let client = env.client(&env.alice, join(&session)).await;
    let mut viewer_term = Term::join_on(client, &session).await.unwrap();
    assert_eq!(viewer_term.session_id, session);
    viewer_term.wait_text(PROMPT, STEP).await.unwrap();
    let (model, last_seq) = term.drop_connection();
    let client = env.client(&env.alice, resume(&session, &viewer)).await;
    let mut resumed = Term::resume_on(client, &session, &viewer, last_seq, Some(model))
        .await
        .unwrap();
    resumed.type_text("echo owner-ok\r").await.unwrap();
    resumed.wait_text("owner-ok", STEP).await.unwrap();

    // Without a session cookie, the upgrade works (/swp is public), but without a ticket the
    // connection is refused.
    let mut bare = Client::connect_with(&env.swp, true, &[("Origin", &env.public)])
        .await
        .unwrap();
    bare.hello(salsa_proto::SUPPORTED_VERSIONS, None)
        .await
        .unwrap();
    assert_eq!(
        bare.recv().await.unwrap(),
        Event::Message(ControlMessage::Error {
            code: "ticket_refused".into(),
            message: None
        })
    );
    assert!(matches!(
        bare.recv().await.unwrap(),
        Event::Closed(Some(4003), _)
    ));
}

/// The answer to one `Open`, `Join`, `Resume` or `Close` on `client`: the message's name and,
/// for an `Error`, its code; pings are answered and terminal messages skipped.
async fn answer(client: &mut Client, message: ControlMessage) -> (String, Option<Role>) {
    client.send(&message).await.unwrap();
    loop {
        let event = tokio::time::timeout(STEP, client.recv())
            .await
            .unwrap()
            .unwrap();
        match event {
            Event::Message(ControlMessage::Error { code, .. }) => return (code, None),
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            Event::Message(ControlMessage::Opened { .. }) => {
                return ("Opened".into(), Some(Role::Controller));
            }
            Event::Message(ControlMessage::Joined { role, .. })
            | Event::Message(ControlMessage::Resumed { role, .. }) => {
                return (
                    message
                        .name()
                        .replace("Join", "Joined")
                        .replace("Resume", "Resumed"),
                    Some(role),
                );
            }
            Event::Message(ControlMessage::Closed(_)) => return ("Closed".into(), None),
            Event::Terminal(_)
            | Event::Message(ControlMessage::Pong { .. } | ControlMessage::Watchers(_)) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
}

fn open_msg(target: &str) -> ControlMessage {
    ControlMessage::Open(Open {
        target: target.into(),
        cols: Some(80),
        rows: Some(24),
        ..Open::default()
    })
}

fn join_msg(session: &str) -> ControlMessage {
    ControlMessage::Join {
        session_id: session.into(),
        egress: None,
        audio: None,
        pack: None,
        video: Some(salsa_proto::video::VideoCodecs::ALL),
    }
}

fn resume_msg(session: &str, viewer: &str) -> ControlMessage {
    ControlMessage::Resume {
        session_id: session.into(),
        viewer_id: viewer.into(),
        last_seq: 0,
        egress: None,
        display_seq: None,
        audio: None,
        pack: None,
        video: Some(salsa_proto::video::VideoCodecs::ALL),
    }
}

fn code(answer: (String, Option<Role>)) -> String {
    answer.0
}

#[tokio::test]
async fn swp_attachment_follows_the_ticket() {
    let env = start();
    let (ka, kb) = (PopKey::generate(), PopKey::generate());
    let other_session = "s-000000000000000000000000";

    // The order of the checks on an open ticket's connection: another target or a Join is
    // ticket_mismatch, which leaves the attachment to make; the ticket's Open opens; then
    // session_limit while the session is open, and ticket_used once it is closed.
    let mut c = env.attach(&env.alice, open("dev-ssh"), &ka).await.unwrap();
    assert_eq!(
        code(answer(&mut c, open_msg("lab-ssh")).await),
        "ticket_mismatch"
    );
    assert_eq!(
        code(answer(&mut c, join_msg(other_session)).await),
        "ticket_mismatch"
    );
    assert_eq!(code(answer(&mut c, open_msg("dev-ssh")).await), "Opened");
    assert_eq!(
        code(answer(&mut c, open_msg("dev-ssh")).await),
        "session_limit"
    );
    assert_eq!(
        code(answer(&mut c, open_msg("lab-ssh")).await),
        "session_limit"
    );
    assert_eq!(code(answer(&mut c, ControlMessage::Close).await), "Closed");
    assert_eq!(
        code(answer(&mut c, open_msg("dev-ssh")).await),
        "ticket_used"
    );
    assert_eq!(
        code(answer(&mut c, open_msg("lab-ssh")).await),
        "ticket_used"
    );

    // Open re-checks the inventory: a grant revoked after the launch is unknown_target, and
    // the refusal uses the connection up.
    let mut c = env.attach(&env.alice, open("dev-ssh"), &ka).await.unwrap();
    let mut store = Store::open(&env.state).unwrap();
    store.revoke("alice@example.test", "ops").unwrap();
    assert_eq!(
        code(answer(&mut c, open_msg("dev-ssh")).await),
        "unknown_target"
    );
    store.grant("alice@example.test", "ops", 1).unwrap();
    assert_eq!(
        code(answer(&mut c, open_msg("dev-ssh")).await),
        "ticket_used"
    );
    drop(store);

    // Alice opens a session with key A.
    let c = env.attach(&env.alice, open("dev-ssh"), &ka).await.unwrap();
    let mut a = Term::open_on(c, "dev-ssh", 80, 24).await.unwrap();
    a.wait_text(PROMPT, STEP).await.unwrap();
    let (session, controller) = (a.session_id.clone(), a.viewer_id.clone());

    // A join ticket joins its own session only, as a viewer; it can't Open or Resume.
    let mut j = env.attach(&env.alice, join(&session), &kb).await.unwrap();
    assert_eq!(
        code(answer(&mut j, join_msg(other_session)).await),
        "ticket_mismatch"
    );
    assert_eq!(
        code(answer(&mut j, open_msg("dev-ssh")).await),
        "ticket_mismatch"
    );
    assert_eq!(
        code(answer(&mut j, resume_msg(&session, &controller)).await),
        "ticket_mismatch"
    );
    let mut b = Term::join_on(j, &session).await.unwrap();
    assert_eq!(b.role, Role::Viewer);
    let viewer = b.viewer_id.clone();
    b.wait_text(PROMPT, STEP).await.unwrap();

    // An open ticket can't Join.
    let mut c = env.attach(&env.alice, open("dev-ssh"), &ka).await.unwrap();
    assert_eq!(
        code(answer(&mut c, join_msg(&session)).await),
        "ticket_mismatch"
    );

    // The controller's connection drops. A resume ticket from another key gets unknown_viewer,
    // as for a slot that doesn't exist; and that uses the connection up.
    a.into_client().drop_connection();
    let mut r = env
        .attach(&env.alice, resume(&session, &controller), &kb)
        .await
        .unwrap();
    assert_eq!(
        code(answer(&mut r, resume_msg(&session, &controller)).await),
        "unknown_viewer"
    );
    assert_eq!(
        code(answer(&mut r, resume_msg(&session, &controller)).await),
        "ticket_used"
    );

    // From the slot's key: another viewer id is ticket_mismatch, then the slot resumes as the
    // controller.
    let mut r = env
        .attach(&env.alice, resume(&session, &controller), &ka)
        .await
        .unwrap();
    assert_eq!(
        code(answer(&mut r, resume_msg(&session, &viewer)).await),
        "ticket_mismatch"
    );
    assert_eq!(
        code(answer(&mut r, join_msg(&session)).await),
        "ticket_mismatch"
    );
    assert_eq!(
        answer(&mut r, resume_msg(&session, &controller)).await,
        ("Resumed".into(), Some(Role::Controller))
    );

    // The slot keeps its key across resumes: after a second drop, key B still can't, and key
    // A still can.
    r.drop_connection();
    let mut r = env
        .attach(&env.alice, resume(&session, &controller), &kb)
        .await
        .unwrap();
    assert_eq!(
        code(answer(&mut r, resume_msg(&session, &controller)).await),
        "unknown_viewer"
    );
    let r = env
        .attach(&env.alice, resume(&session, &controller), &ka)
        .await
        .unwrap();
    let mut a = Term::resume_on(r, &session, &controller, 0, None)
        .await
        .unwrap();
    assert_eq!(a.role, Role::Controller);
    a.type_text("echo still-mine\r").await.unwrap();
    a.wait_text("still-mine", STEP).await.unwrap();

    // The joiner's slot is bound to the joiner's key.
    b.into_client().drop_connection();
    let mut r = env
        .attach(&env.alice, resume(&session, &viewer), &ka)
        .await
        .unwrap();
    assert_eq!(
        code(answer(&mut r, resume_msg(&session, &viewer)).await),
        "unknown_viewer"
    );
    let r = env
        .attach(&env.alice, resume(&session, &viewer), &kb)
        .await
        .unwrap();
    let mut b = Term::resume_on(r, &session, &viewer, 0, None)
        .await
        .unwrap();
    assert_eq!(b.role, Role::Viewer);
    assert!(matches!(
        tokio::time::timeout(STEP, b.next()).await.unwrap().unwrap(),
        TermEvent::Diff(_)
    ));
}

/// A service principal named `name` with `roles`, added to the running server's store, and its
/// agent file for the public URL: the file, and the principal's id.
fn principal(login: &Login, name: &str, roles: &[&str]) -> (std::path::PathBuf, String) {
    let dir = login.state.parent().unwrap();
    let key_file = dir.join(format!("{name}.pem"));
    let key = PopKey::load_or_create(&key_file).unwrap();
    let jwk = salsa_control::ticket::Jwk::from_value(&key.jwk()).unwrap();
    let roles: Vec<String> = roles.iter().map(|r| (*r).to_owned()).collect();
    let id = Store::open(&login.state)
        .unwrap()
        .add_principal(name, &jwk, &roles, salsa_control::store::now())
        .unwrap();
    let file = dir.join(format!("{name}.json"));
    std::fs::write(
        &file,
        serde_json::json!({
            "url": login.public,
            "principal": name,
            "key_file": key_file,
            "ca_file": login.state.join("tls/cert.pem"),
        })
        .to_string(),
    )
    .unwrap();
    (file, id)
}

/// `METHOD path` on the agent API as the principal of `agent_file`, with a new token and a
/// fresh proof: the status and the JSON body (null if empty).
async fn as_agent(
    login: &Login,
    agent_file: &std::path::Path,
    method: &str,
    path: &str,
    body: Option<&serde_json::Value>,
    extra: &[(&str, &str)],
) -> (u16, serde_json::Value) {
    let url = format!("{}{path}", login.public);
    let auth = salsa_dev::agent::auth_headers(agent_file, method, &url)
        .await
        .unwrap();
    let mut headers: Vec<(&str, &str)> =
        auth.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
    headers.push(("Content-Type", "application/json"));
    headers.extend_from_slice(extra);
    let body = body.map(serde_json::Value::to_string);
    let (status, bytes) = salsa_dev::client::http_request(
        &login.public,
        method,
        path,
        &headers,
        body.as_deref().map(str::as_bytes),
        true,
    )
    .await
    .unwrap();
    let json = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| panic!("{path}: {}", String::from_utf8_lossy(&bytes)))
    };
    (status, json)
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_sessions_are_bound_to_their_principal() {
    use serde_json::json;
    let login = start();
    // Two principals of one role, ops: dev-ssh's.
    let (ci, ci_id) = principal(&login, "ci", &["ops"]);
    let (ci2, _) = principal(&login, "ci2", &["ops"]);
    assert!(ci_id.starts_with("sp-"));

    // One open_key gives each principal a session of its own; the same key again reuses one's
    // own.
    let open = json!({"target": "dev-ssh", "open_key": "agent:shared"});
    let (status, mine) = as_agent(&login, &ci, "POST", "/api/v1/sessions", Some(&open), &[]).await;
    assert_eq!(status, 201, "{mine}");
    let h1 = mine["handle"].as_str().unwrap().to_owned();
    let (status, theirs) =
        as_agent(&login, &ci2, "POST", "/api/v1/sessions", Some(&open), &[]).await;
    assert_eq!(status, 201, "{theirs}");
    let h2 = theirs["handle"].as_str().unwrap().to_owned();
    assert_ne!(h1, h2);
    let (status, again) = as_agent(&login, &ci, "POST", "/api/v1/sessions", Some(&open), &[]).await;
    assert_eq!((status, again["handle"].as_str()), (200, Some(h1.as_str())));

    // GET /sessions lists only one's own.
    for (file, own, other) in [(&ci, &h1, &h2), (&ci2, &h2, &h1)] {
        let (status, listed) = as_agent(&login, file, "GET", "/api/v1/sessions", None, &[]).await;
        assert_eq!(status, 200);
        let handles: Vec<&str> = listed["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["handle"].as_str().unwrap())
            .collect();
        assert!(handles.contains(&own.as_str()), "{listed}");
        assert!(!handles.contains(&other.as_str()), "{listed}");
    }

    // Another principal's handle is as if it didn't exist: session_expired for a job, fs_read
    // and DELETE, and from MCP's shell_run.
    let expired = |(status, body): (u16, serde_json::Value)| {
        assert_eq!(status, 410, "{body}");
        assert_eq!(body["error"]["code"], "session_expired", "{body}");
    };
    expired(
        as_agent(
            &login,
            &ci2,
            "POST",
            &format!("/api/v1/sessions/{h1}/jobs"),
            Some(&json!({"cmd": "echo stolen", "login": false})),
            &[],
        )
        .await,
    );
    expired(
        as_agent(
            &login,
            &ci2,
            "POST",
            &format!("/api/v1/sessions/{h1}/fs/read"),
            Some(&json!({"path": "/etc/hostname"})),
            &[],
        )
        .await,
    );
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "salsa/structuredContent": true, "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": {"name": "salsa-test", "version": "13"},
    });
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
        "name": "shell_run",
        "arguments": {"handle": h1, "cmd": "echo stolen", "login": false},
        "_meta": meta,
    }});
    let mcp_headers = [
        ("Accept", "application/json, text/event-stream"),
        ("MCP-Protocol-Version", "2026-07-28"),
        ("Mcp-Method", "tools/call"),
        ("Mcp-Name", "shell_run"),
        ("Mcp-Param-Handle", h1.as_str()),
    ];
    let (status, answer) = as_agent(&login, &ci2, "POST", "/mcp", Some(&call), &mcp_headers).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["result"]["isError"], true, "{answer}");
    assert_eq!(
        answer["result"]["structuredContent"]["code"], "session_expired",
        "{answer}"
    );
    expired(
        as_agent(
            &login,
            &ci2,
            "DELETE",
            &format!("/api/v1/sessions/{h1}"),
            None,
            &[],
        )
        .await,
    );

    // The owner's session is untouched, and still works.
    let (status, ran) = as_agent(
        &login,
        &ci,
        "POST",
        &format!("/api/v1/sessions/{h1}/jobs"),
        Some(&json!({"cmd": "echo mine", "login": false})),
        &[],
    )
    .await;
    assert_eq!(status, 201, "{ran}");
    assert_eq!(ran["head"], "mine\n");

    // A target outside the principal's roles is not_found, like an unknown one.
    for target in ["lab-ssh", "no-such-target"] {
        let (status, body) = as_agent(
            &login,
            &ci,
            "POST",
            "/api/v1/sessions",
            Some(&json!({"target": target})),
            &[],
        )
        .await;
        assert_eq!(status, 404, "{body}");
        assert_eq!(body["error"]["code"], "not_found");
        assert_eq!(
            body["error"]["message"],
            format!(
                "no target is named {target:?}. You may open: dev-ssh (ssh) (your roles: ops). An admin sees what is missing on \
                 the server with: salsa principal check ci --target {target}"
            )
        );
    }
}
