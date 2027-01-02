//! Handles bound to their run and jobs bound to their owner, in
//! process: login mode with two service principals, and a stand-in adapter that opens sessions,
//! starts jobs (running, or queued when the command says `queue-me`) and answers polls.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use salsa_ipc::{FromAdapter, JobResult, JobStatus, ToAdapter};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::AppState;
use crate::oauth::testing::TestAgent;

const HOST: &str = "localhost:8444";
const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";
/// The job id in the stand-in's answers, which it replaces.
const PLACE: &str = "j-000000000000000000000000";
const H0: &str = "sh-000000000000000000000000";

/// A job reply's bytes after the request id, as postcard encodes them: the stand-in sends them
/// with its own id and job.
fn reply_tail(status: JobStatus) -> String {
    let result = JobResult {
        job: PLACE.into(),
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
    let encoded = salsa_ipc::encode(&FromAdapter::Job {
        id: 0,
        reply: Ok(result),
    })
    .unwrap();
    let job = salsa_ipc::tag::<FromAdapter>("Job");
    assert_eq!(&encoded[..2], [job, 0], "FromAdapter::Job, id 0");
    salsa_ipc::hex(&encoded[2..])
}

/// The stand-in adapter, and its log of every datagram it received (hex, one per line).
pub(crate) fn job_adapter(dir: &Path) -> (PathBuf, PathBuf) {
    let python = salsa_devkit::testenv::which("python3").expect("python3 is in the dev shell");
    let log = dir.join("received.log");
    let script = dir.join("job-adapter");
    std::fs::write(
        &script,
        format!(
            "#!{python} -I\n\
             import os, re, socket\n\
             ipc = socket.socket(fileno=3)\n\
             ipc.send(bytes([0, {version}]))\n\
             HELLO = bytes([0, {version}])\n\
             RUNNING = bytes.fromhex('{running}')\n\
             QUEUED = bytes.fromhex('{queued}')\n\
             def varint(b, i):\n\
             \x20   n = shift = 0\n\
             \x20   while True:\n\
             \x20       x = b[i]; i += 1; n |= (x & 0x7f) << shift; shift += 7\n\
             \x20       if x < 0x80: return n, i\n\
             def enc(n):\n\
             \x20   out = bytearray()\n\
             \x20   while True:\n\
             \x20       x = n & 0x7f; n >>= 7\n\
             \x20       if n: out.append(x | 0x80)\n\
             \x20       else: out.append(x); return bytes(out)\n\
             while True:\n\
             \x20   d = ipc.recv(1 << 20)\n\
             \x20   if not d:\n\
             \x20       break\n\
             \x20   with open({log:?}, 'a') as f:\n\
             \x20       f.write(d.hex() + '\\n')\n\
             \x20   if d == HELLO:\n\
             \x20       continue\n\
             \x20   if d[:2] == bytes([0, {open_exec}]):\n\
             \x20       ipc.send(bytes([0, {opened}]))\n\
             \x20   elif d[:2] == bytes([0, {job}]):\n\
             \x20       rid, i = varint(d, 2)\n\
             \x20       job = re.search(rb'j-[0-9a-f]{{24}}', d).group(0)\n\
             \x20       if d[i] == 0:\n\
             \x20           tail = QUEUED if b'queue-me' in d else RUNNING\n\
             \x20       else:\n\
             \x20           tail = RUNNING\n\
             \x20       ipc.send(bytes([0, {job_reply}]) + enc(rid) + tail.replace(b'{PLACE}', job))\n",
            python = python.display(),
            version = salsa_ipc::IPC_VERSION,
            open_exec = salsa_ipc::tag::<ToAdapter>("OpenExec"),
            opened = salsa_ipc::tag::<FromAdapter>("Opened"),
            job = salsa_ipc::tag::<ToAdapter>("Job"),
            job_reply = salsa_ipc::tag::<FromAdapter>("Job"),
            running = reply_tail(JobStatus::Running),
            queued = reply_tail(JobStatus::Queued),
            log = log.display().to_string(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    (script, log)
}

/// Login mode's state at `https://localhost:8444` on the stand-in `program`, its store in
/// `dir/state`.
async fn start(dir: &Path, program: PathBuf) -> (Router, AppState) {
    let settings = salsa_control::oidc::Settings {
        issuer: "https://127.0.0.1:9/dex".into(),
        client_id: "salsa".into(),
        client_secret: salsa_control::oidc::ClientSecret::new(b"s".to_vec()),
        scopes: vec!["openid".into()],
        extra_roots: Vec::new(),
    };
    let config = crate::EdgeConfig {
        web_root: Some(dir.to_path_buf()),
        state_dir: dir.join("state"),
        public_url: Some(format!("https://{HOST}")),
        targets: crate::config::Config {
            oidc: Some(crate::config::Oidc(Arc::new(settings))),
            ..crate::config::Config::default()
        },
        dev: false,
        ..crate::EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process(program).await;
    let state = crate::test_state(config, supervisor).await;
    (crate::http::router(state.clone()), state)
}

/// ops-box (ops) and lab-box (lab), and the principals ci (ops, lab) and cj (ops): their ids.
async fn provision(state: &AppState) -> (String, String) {
    state
        .db
        .run(|s| {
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
                    host: Some("127.0.0.1".into()),
                    port: Some(1),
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
            // Their registered keys go unused: tests' tokens come from the edge's own keys.
            let jwk = || {
                salsa_control::oauth::client::ClientKey::from_pkcs8(
                    &salsa_control::oauth::client::ClientKey::generate_pkcs8(),
                )
                .unwrap()
                .jwk()
                .clone()
            };
            let ci = s.add_principal("ci", &jwk(), &["ops".to_owned(), "lab".to_owned()], 1)?;
            let cj = s.add_principal("cj", &jwk(), &["ops".to_owned()], 1)?;
            Ok((ci, cj))
        })
        .await
        .unwrap()
}

struct Answer {
    status: StatusCode,
    body: Value,
}

/// A REST request as `agent`.
async fn rest(app: &Router, agent: &TestAgent, method: &str, path: &str, body: Value) -> Answer {
    let uri = format!("/api/v1{path}");
    let mut request = Request::builder()
        .method(method)
        .uri(&uri)
        .header("host", HOST)
        .header("content-type", "application/json");
    for (name, value) in agent.headers(method, HOST, &uri) {
        request = request.header(name, value);
    }
    let body = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    Answer {
        status,
        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    }
}

/// An MCP `tools/call` as `agent`, its JSON-RPC id `id`: whether it is a tool error, and its
/// structured content.
async fn tool_as(
    app: &Router,
    agent: &TestAgent,
    id: &str,
    tool: &str,
    arguments: Value,
) -> (bool, Value) {
    let body = json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {
        "name": tool, "arguments": arguments, "_meta": {
            "io.modelcontextprotocol/protocolVersion": crate::mcp::VERSION,
            "salsa/structuredContent": true, "io.modelcontextprotocol/clientCapabilities": {}}}});
    let mut request = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("host", HOST)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .header("mcp-protocol-version", crate::mcp::VERSION)
        .header("mcp-method", "tools/call")
        .header("mcp-name", tool);
    if let Some(handle) = arguments.get("handle").and_then(Value::as_str) {
        request = request.header("mcp-param-handle", handle);
    }
    for (name, value) in agent.headers("POST", HOST, "/mcp") {
        request = request.header(name, value);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let answer: Value = serde_json::from_slice(&bytes).unwrap();
    let result = &answer["result"];
    (
        result["isError"].as_bool().unwrap(),
        result["structuredContent"].clone(),
    )
}

async fn tool(app: &Router, agent: &TestAgent, tool: &str, arguments: Value) -> (bool, Value) {
    tool_as(app, agent, "1", tool, arguments).await
}

/// A tool call that must succeed: its structured content.
async fn ok(app: &Router, agent: &TestAgent, name: &str, arguments: Value) -> Value {
    let (error, sc) = tool(app, agent, name, arguments.clone()).await;
    assert!(!error, "{name} {arguments}: {sc}");
    sc
}

/// A tool call that must fail with `code`.
async fn refused(
    app: &Router,
    agent: &TestAgent,
    name: &str,
    arguments: Value,
    code: &str,
) -> Value {
    let (error, sc) = tool(app, agent, name, arguments.clone()).await;
    assert!(error, "{name} {arguments}: {sc}");
    assert_eq!(sc["code"], code, "{name} {arguments}: {sc}");
    sc
}

/// Whether the stand-in's log holds `text`'s bytes.
fn received(log: &Path, text: &str) -> bool {
    let hex = salsa_ipc::hex(text.as_bytes());
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .contains(&hex)
}

/// Waits up to 10 s for the stand-in's log to hold `text`.
async fn wait_received(log: &Path, text: &str) {
    let start = std::time::Instant::now();
    while !received(log, text) {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "the adapter never received {text}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn handles_are_bound_to_their_run() {
    use crate::agent::{run_of, valid_run_id};
    use crate::mcp::tools::parse;

    // The grammar: LANE or RUN/LANE, each part 1–64 characters of the token set.
    let (r64, l64) = ("r".repeat(64), "l".repeat(64));
    for good in [
        "a",
        "lane-1",
        "ra/main",
        "a.b:c_d-e/F.9",
        &format!("{r64}/{l64}"),
        &r64,
    ] {
        assert!(valid_run_id(good), "{good}");
    }
    let rule = "run_id must be LANE or RUN/LANE, each 1 to 64 characters of A-Z, a-z, 0-9, '.', \
                '_', ':' and '-'";
    for bad in [
        String::new(),
        "/x".into(),
        "a/".into(),
        "/".into(),
        "a/b/c".into(),
        "a b".into(),
        "a/b c".into(),
        "r".repeat(65),
        format!("{r64}/{}", "l".repeat(65)),
        format!("{}/{l64}", "r".repeat(65)),
    ] {
        assert!(!valid_run_id(&bad), "{bad}");
        for name in crate::mcp::tools::NAMES {
            let mut args = json!({"handle": H0, "target": "ops-box", "open_key": "k", "cmd": "true",
                "job": PLACE, "path": "/x", "run_id": bad});
            if name == "session_close" {
                args = json!({"handle": H0, "run_id": bad});
            }
            let e = parse(name, args.as_object().unwrap().clone()).unwrap_err();
            assert_eq!(e.code, crate::api::Code::InvalidRequest, "{name} {bad}");
            assert_eq!(e.message, rule, "{name} {bad}");
        }
    }
    assert_eq!(run_of(None), "");
    assert_eq!(run_of(Some("lane")), "");
    assert_eq!(run_of(Some("ra/main")), "ra");
    // session_close takes a run_id.
    let close = parse(
        "session_close",
        json!({"handle": H0, "run_id": "ra/x"})
            .as_object()
            .unwrap()
            .clone(),
    )
    .unwrap();
    assert_eq!(close.run_id.as_deref(), Some("ra/x"));

    let dir = tempfile::tempdir().unwrap();
    let (program, log) = job_adapter(dir.path());
    let (app, state) = start(dir.path(), program).await;
    let (ci_id, cj_id) = provision(&state).await;
    let ci = TestAgent::new(&state, &ci_id);
    let cj = TestAgent::new(&state, &cj_id);
    let (logs, _guard) = crate::testlog::Logs::capture();

    // A handle opened in run ra: `agent session open` logs its run.
    let sc = ok(
        &app,
        &ci,
        "session_open",
        json!({"target": "ops-box", "open_key": "k1", "run_id": "ra/main"}),
    )
    .await;
    assert_eq!(
        (&sc["created"], &sc["run_id"]),
        (&json!(true), &json!("ra/main"))
    );
    let h1 = sc["handle"].as_str().unwrap().to_owned();
    let text = logs.text();
    assert!(
        text.lines()
            .any(|l| l.contains("agent session open") && l.contains(&h1) && l.contains("run=ra")),
        "{text}"
    );

    // Its lanes: ra/main and ra/sub-1 each count their own steps.
    let run =
        |rid: &str, cmd: &str| json!({"handle": h1, "run_id": rid, "cmd": cmd, "yield_ms": 0});
    let sc = ok(&app, &ci, "shell_run", run("ra/main", "sleep 1")).await;
    assert_eq!(
        (&sc["run_id"], &sc["step"]),
        (&json!("ra/main"), &json!("0.0.1"))
    );
    let j1 = sc["job"].as_str().unwrap().to_owned();
    let sc = ok(&app, &ci, "shell_run", run("ra/sub-1", "sleep 2")).await;
    assert_eq!(
        (&sc["run_id"], &sc["step"]),
        (&json!("ra/sub-1"), &json!("0.0.1"))
    );
    let sc = ok(&app, &ci, "shell_run", run("ra/main", "sleep 3")).await;
    assert_eq!(sc["step"], "0.0.2");

    // Every other run, no run_id, and `ra` (a lane of the unnamed run) are session_expired, for
    // every tool; the session stays open.
    for rid in [Some("rb/main"), None, Some("ra")] {
        for (name, extra) in [
            ("shell_run", json!({"cmd": "true"})),
            ("shell_write", json!({"job": j1, "chars": "x"})),
            ("shell_write", json!({"job": j1})),
            ("fs_read", json!({"path": "/etc/hosts"})),
            (
                "fs_write",
                json!({"path": "/tmp/x", "if_match": "absent", "content": "x"}),
            ),
            ("wait_event", json!({"job": j1, "timeout_ms": 0})),
            ("session_close", json!({})),
        ] {
            let mut args = extra.clone();
            args["handle"] = json!(h1);
            if let Some(rid) = rid {
                args["run_id"] = json!(rid);
            }
            refused(&app, &ci, name, args, "session_expired").await;
        }
    }
    let sc = ok(
        &app,
        &ci,
        "wait_event",
        json!({"handle": h1, "job": j1, "run_id": "ra/x", "timeout_ms": 0}),
    )
    .await;
    assert_eq!(sc["status"], "running");
    // Another principal, in the same run, is refused too.
    refused(
        &app,
        &cj,
        "shell_run",
        run("ra/main", "true"),
        "session_expired",
    )
    .await;

    // The recording lookup: a call from another run is recorded in no session; one from the
    // session's run is.
    tool_as(
        &app,
        &ci,
        "marker-in-run-ra",
        "wait_event",
        json!({"handle": h1, "job": j1, "run_id": "ra/y", "timeout_ms": 0}),
    )
    .await;
    wait_received(&log, "marker-in-run-ra").await;
    tool_as(
        &app,
        &ci,
        "marker-in-run-rb",
        "wait_event",
        json!({"handle": h1, "job": j1, "run_id": "rb/y", "timeout_ms": 0}),
    )
    .await;
    tool_as(
        &app,
        &ci,
        "marker-in-no-run",
        "fs_read",
        json!({"handle": h1, "path": "/etc/hosts"}),
    )
    .await;
    tool_as(
        &app,
        &ci,
        "marker-after",
        "wait_event",
        json!({"handle": h1, "job": j1, "run_id": "ra/z", "timeout_ms": 0}),
    )
    .await;
    wait_received(&log, "marker-after").await;
    assert!(
        !received(&log, "marker-in-run-rb"),
        "another run's call was recorded"
    );
    assert!(
        !received(&log, "marker-in-no-run"),
        "the unnamed run's call was recorded"
    );

    // open_key per (principal, run).
    let open = |target: &str, rid: Option<&str>| {
        let mut a = json!({"target": target, "open_key": "k1"});
        if let Some(rid) = rid {
            a["run_id"] = json!(rid);
        }
        a
    };
    let sc = ok(&app, &ci, "session_open", open("ops-box", Some("rb/main"))).await;
    let h2 = sc["handle"].as_str().unwrap().to_owned();
    assert_eq!(sc["created"], true);
    assert_ne!(h2, h1);
    let sc = ok(&app, &ci, "session_open", open("ops-box", None)).await;
    let h3 = sc["handle"].as_str().unwrap().to_owned();
    assert_eq!(sc["created"], true);
    assert!(h3 != h1 && h3 != h2);
    let sc = ok(&app, &ci, "session_open", open("ops-box", Some("lane-x"))).await;
    assert_eq!((&sc["handle"], &sc["created"]), (&json!(h3), &json!(false)));
    let sc = ok(&app, &ci, "session_open", open("ops-box", Some("ra/other"))).await;
    assert_eq!((&sc["handle"], &sc["created"]), (&json!(h1), &json!(false)));
    refused(
        &app,
        &ci,
        "session_open",
        open("lab-box", Some("ra/main")),
        "precondition_failed",
    )
    .await;
    let sc = ok(&app, &ci, "session_open", open("lab-box", Some("rc/main"))).await;
    assert_eq!(sc["created"], true);
    // cj's k1 is its own.
    let sc = ok(&app, &cj, "session_open", open("ops-box", Some("ra/main"))).await;
    assert!(sc["created"] == true && sc["handle"] != json!(h1));

    // The unnamed run's handle refuses a named run, and takes a lane of its own.
    refused(
        &app,
        &ci,
        "shell_run",
        json!({"handle": h3, "run_id": "ra/main", "cmd": "true"}),
        "session_expired",
    )
    .await;
    ok(
        &app,
        &ci,
        "shell_run",
        json!({"handle": h3, "run_id": "lane-y", "cmd": "true", "yield_ms": 0}),
    )
    .await;
    // session_close by another lane of the session's run.
    let sc = ok(
        &app,
        &ci,
        "session_close",
        json!({"handle": h2, "run_id": "rb/other"}),
    )
    .await;
    assert_eq!(sc["closed"], true);
    refused(
        &app,
        &ci,
        "shell_run",
        json!({"handle": h2, "run_id": "rb/main", "cmd": "true"}),
        "session_expired",
    )
    .await;

    // REST is the unnamed run: a run's handle is session_expired on every route, and isn't
    // listed; a REST handle refuses a named run over MCP and takes none.
    for (method, path, body) in [
        (
            "POST",
            format!("/sessions/{h1}/jobs"),
            json!({"cmd": "true"}),
        ),
        ("POST", format!("/sessions/{h1}/jobs/{j1}"), json!({})),
        (
            "POST",
            format!("/sessions/{h1}/fs/read"),
            json!({"path": "/etc/hosts"}),
        ),
        (
            "POST",
            format!("/sessions/{h1}/fs/write"),
            json!({"path": "/tmp/x", "if_match": "absent", "content": "x"}),
        ),
        ("DELETE", format!("/sessions/{h1}"), Value::Null),
    ] {
        let answer = rest(&app, &ci, method, &path, body).await;
        assert_eq!(
            answer.status,
            StatusCode::GONE,
            "{method} {path}: {}",
            answer.body
        );
        assert_eq!(answer.body["error"]["code"], "session_expired");
    }
    let answer = rest(
        &app,
        &ci,
        "POST",
        "/sessions",
        json!({"target": "ops-box", "open_key": "s2"}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    let hr = answer.body["handle"].as_str().unwrap().to_owned();
    let listed = rest(&app, &ci, "GET", "/sessions", Value::Null).await;
    let handles: Vec<&str> = listed.body["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["handle"].as_str().unwrap())
        .collect();
    assert!(
        handles.contains(&hr.as_str()) && handles.contains(&h3.as_str()),
        "{handles:?}"
    );
    assert!(!handles.contains(&h1.as_str()), "{handles:?}");
    refused(
        &app,
        &ci,
        "shell_run",
        json!({"handle": hr, "run_id": "rs/main", "cmd": "true"}),
        "session_expired",
    )
    .await;
    ok(
        &app,
        &ci,
        "shell_run",
        json!({"handle": hr, "cmd": "true", "yield_ms": 0}),
    )
    .await;
    // The REST open with the unnamed run's key reuses the MCP session opened without a run.
    let answer = rest(
        &app,
        &ci,
        "POST",
        "/sessions",
        json!({"target": "ops-box", "open_key": "k1"}),
    )
    .await;
    assert_eq!(
        (answer.status, answer.body["handle"].as_str()),
        (StatusCode::OK, Some(h3.as_str()))
    );
}

#[tokio::test]
async fn jobs_are_bound_to_their_owner() {
    let dir = tempfile::tempdir().unwrap();
    let (program, log) = job_adapter(dir.path());
    let (app, state) = start(dir.path(), program.clone()).await;
    let (ci_id, cj_id) = provision(&state).await;
    let ci = TestAgent::new(&state, &ci_id);
    let cj = TestAgent::new(&state, &cj_id);
    let (logs, _guard) = crate::testlog::Logs::capture();
    let row = |state: &AppState, job: &str| {
        let (state, job) = (state.clone(), job.to_owned());
        async move { state.db.run(move |s| s.job_owner(&job)).await.unwrap() }
    };
    let message = |job: &str| {
        format!("job {job} doesn't exist on the target (or its spool directory was cleaned up)")
    };

    // The record of a running job (REST, the unnamed run) and a queued one, and of an MCP job in
    // run r1.
    let answer = rest(&app, &ci, "POST", "/sessions", json!({"target": "ops-box"})).await;
    let hci = answer.body["handle"].as_str().unwrap().to_owned();
    let answer = rest(
        &app,
        &ci,
        "POST",
        &format!("/sessions/{hci}/jobs"),
        json!({"cmd": "sleep 300", "yield_ms": 0}),
    )
    .await;
    assert_eq!(
        (answer.status, &answer.body["status"]),
        (StatusCode::CREATED, &json!("running"))
    );
    let j = answer.body["job"].as_str().unwrap().to_owned();
    let want = |job: &str, target: &str, run: &str| salsa_control::jobs::JobOwner {
        job: job.to_owned(),
        target: target.to_owned(),
        owner: ci_id.clone(),
        run: run.to_owned(),
        created_at: 0,
    };
    let got = row(&state, &j).await.unwrap();
    assert_eq!(
        salsa_control::jobs::JobOwner {
            created_at: 0,
            ..got.clone()
        },
        want(&j, "ops-box", "")
    );
    assert!((salsa_control::store::now() - got.created_at).abs() < 60);
    let answer = rest(
        &app,
        &ci,
        "POST",
        &format!("/sessions/{hci}/jobs"),
        json!({"cmd": "queue-me", "yield_ms": 0}),
    )
    .await;
    assert_eq!(answer.body["status"], "queued", "{}", answer.body);
    let jq = answer.body["job"].as_str().unwrap().to_owned();
    assert_eq!(row(&state, &jq).await.unwrap().owner, ci_id);
    let sc = ok(
        &app,
        &ci,
        "session_open",
        json!({"target": "ops-box", "open_key": "r", "run_id": "r1/main"}),
    )
    .await;
    let hr1 = sc["handle"].as_str().unwrap().to_owned();
    let sc = ok(
        &app,
        &ci,
        "shell_run",
        json!({"handle": hr1, "run_id": "r1/main", "cmd": "sleep 300", "yield_ms": 0}),
    )
    .await;
    let jr = sc["job"].as_str().unwrap().to_owned();
    assert_eq!(row(&state, &jr).await.unwrap().run, "r1");
    let sc = ok(
        &app,
        &ci,
        "shell_run",
        json!({"handle": hr1, "run_id": "r1/main", "cmd": "queue-me", "yield_ms": 0}),
    )
    .await;
    assert_eq!(sc["status"], "queued");
    let jrq = sc["job"].as_str().unwrap().to_owned();
    assert_eq!(row(&state, &jrq).await.unwrap().run, "r1");
    // Its owner's own polls reach it.
    let answer = rest(
        &app,
        &ci,
        "POST",
        &format!("/sessions/{hci}/jobs/{j}"),
        json!({"yield_ms": 0}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);

    // cj's handles, over REST and MCP: not_found with the adapter's message, before the adapter.
    let writes_before = std::fs::read_to_string(&log).unwrap().lines().count();
    let answer = rest(&app, &cj, "POST", "/sessions", json!({"target": "ops-box"})).await;
    let hcj = answer.body["handle"].as_str().unwrap().to_owned();
    for body in [
        json!({"yield_ms": 0}),
        json!({"signal": "KILL", "yield_ms": 0}),
        json!({"chars": "x"}),
    ] {
        let answer = rest(
            &app,
            &cj,
            "POST",
            &format!("/sessions/{hcj}/jobs/{j}"),
            body,
        )
        .await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{}", answer.body);
        assert_eq!(answer.body["error"]["code"], "not_found");
        assert_eq!(answer.body["error"]["message"], message(&j));
    }
    let sc = ok(
        &app,
        &cj,
        "session_open",
        json!({"target": "ops-box", "open_key": "m", "run_id": "w1"}),
    )
    .await;
    let hcjm = sc["handle"].as_str().unwrap().to_owned();
    for (name, args) in [
        (
            "wait_event",
            json!({"handle": hcjm, "job": j, "timeout_ms": 0}),
        ),
        (
            "shell_write",
            json!({"handle": hcjm, "job": j, "signal": "INT", "run_id": "w1", "call_id": "c1"}),
        ),
        ("shell_write", json!({"handle": hcjm, "job": j})),
    ] {
        let sc = refused(&app, &cj, name, args, "not_found").await;
        assert_eq!(sc["message"], message(&j));
    }
    // The refused acting shell_write took no lane: the lane w1 hasn't acted.
    let sc = ok(
        &app,
        &cj,
        "session_open",
        json!({"target": "ops-box", "open_key": "m", "run_id": "w1"}),
    )
    .await;
    assert_eq!(
        (&sc["created"], &sc["step"]),
        (&json!(false), &json!("0.0.0"))
    );
    // No job request reached the adapter (the calls' records did: they are recorded in cj's
    // sessions, as any call is).
    let after: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .skip(writes_before)
        .map(str::to_owned)
        .collect();
    assert!(
        !after
            .iter()
            .any(|l| l.starts_with("0010") && l.contains(&salsa_ipc::hex(j.as_bytes()))),
        "a refused call reached the adapter"
    );
    assert!(
        after
            .iter()
            .any(|l| !l.starts_with("0010") && l.contains(&salsa_ipc::hex(j.as_bytes()))),
        "the refused calls are recorded"
    );
    let text = logs.text();
    assert!(
        text.lines()
            .any(|l| l.contains("job refused") && l.contains(&j) && l.contains("reason=\"owner\"")),
        "{text}"
    );

    // The owner's handle on another target, and its other runs: target, run.
    let answer = rest(&app, &ci, "POST", "/sessions", json!({"target": "lab-box"})).await;
    let hcl = answer.body["handle"].as_str().unwrap().to_owned();
    let answer = rest(
        &app,
        &ci,
        "POST",
        &format!("/sessions/{hcl}/jobs/{j}"),
        json!({"yield_ms": 0}),
    )
    .await;
    assert_eq!(
        (answer.status, answer.body["error"]["message"].as_str()),
        (StatusCode::NOT_FOUND, Some(message(&j).as_str()))
    );
    assert!(
        logs.text().lines().any(|l| l.contains("job refused")
            && l.contains(&j)
            && l.contains("reason=\"target\""))
    );
    let sc = ok(
        &app,
        &ci,
        "session_open",
        json!({"target": "ops-box", "open_key": "r", "run_id": "r2/main"}),
    )
    .await;
    let hr2 = sc["handle"].as_str().unwrap().to_owned();
    let sc = refused(
        &app,
        &ci,
        "wait_event",
        json!({"handle": hr2, "job": jr, "run_id": "r2/main", "timeout_ms": 0}),
        "not_found",
    )
    .await;
    assert_eq!(sc["message"], message(&jr));
    assert!(
        logs.text()
            .lines()
            .any(|l| l.contains("job refused") && l.contains(&jr) && l.contains("reason=\"run\""))
    );
    let answer = rest(
        &app,
        &ci,
        "POST",
        &format!("/sessions/{hci}/jobs/{jr}"),
        json!({"yield_ms": 0}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    // The owner's other lane of the run reaches it, and the queued one.
    let sc = ok(
        &app,
        &ci,
        "wait_event",
        json!({"handle": hr1, "job": jr, "run_id": "r1/other", "timeout_ms": 0}),
    )
    .await;
    assert_eq!(sc["status"], "running");
    ok(
        &app,
        &ci,
        "wait_event",
        json!({"handle": hr1, "job": jrq, "run_id": "r1/x", "timeout_ms": 0}),
    )
    .await;
    // A job with no record: unknown.
    let nobodys = "j-0123456789abcdef01234567";
    let answer = rest(
        &app,
        &ci,
        "POST",
        &format!("/sessions/{hci}/jobs/{nobodys}"),
        json!({}),
    )
    .await;
    assert_eq!(
        (answer.status, answer.body["error"]["message"].as_str()),
        (StatusCode::NOT_FOUND, Some(message(nobodys).as_str()))
    );
    assert!(logs.text().lines().any(|l| l.contains("job refused")
        && l.contains(nobodys)
        && l.contains("reason=\"unknown\"")));

    // A restart on the same store: ci reaches its jobs from new sessions; cj and ci's other run
    // still can't.
    drop(app);
    drop(state);
    let (app, state) = start(dir.path(), program).await;
    let ci = TestAgent::new(&state, &ci_id);
    let cj = TestAgent::new(&state, &cj_id);
    let answer = rest(&app, &ci, "POST", "/sessions", json!({"target": "ops-box"})).await;
    let hci2 = answer.body["handle"].as_str().unwrap().to_owned();
    let answer = rest(
        &app,
        &ci,
        "POST",
        &format!("/sessions/{hci2}/jobs/{j}"),
        json!({"yield_ms": 0}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let sc = ok(
        &app,
        &ci,
        "session_open",
        json!({"target": "ops-box", "open_key": "r", "run_id": "r1/again"}),
    )
    .await;
    let hr1b = sc["handle"].as_str().unwrap().to_owned();
    ok(
        &app,
        &ci,
        "wait_event",
        json!({"handle": hr1b, "job": jr, "run_id": "r1/again", "timeout_ms": 0}),
    )
    .await;
    let answer = rest(&app, &cj, "POST", "/sessions", json!({"target": "ops-box"})).await;
    let hcj2 = answer.body["handle"].as_str().unwrap().to_owned();
    let answer = rest(
        &app,
        &cj,
        "POST",
        &format!("/sessions/{hcj2}/jobs/{j}"),
        json!({"yield_ms": 0}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    let sc = ok(
        &app,
        &ci,
        "session_open",
        json!({"target": "ops-box", "open_key": "r", "run_id": "r2/again"}),
    )
    .await;
    let hr2b = sc["handle"].as_str().unwrap().to_owned();
    refused(
        &app,
        &ci,
        "wait_event",
        json!({"handle": hr2b, "job": jr, "run_id": "r2/again", "timeout_ms": 0}),
        "not_found",
    )
    .await;

    // The purge: a record older than 60 days goes, a younger one stays.
    let now = salsa_control::store::now();
    let old = now - salsa_control::jobs::JOB_RECORD_TTL_S - 10;
    let young = now - salsa_control::jobs::JOB_RECORD_TTL_S + 3600;
    state
        .db
        .run(move |s| {
            s.execute_batch(&format!(
                "INSERT INTO jobs VALUES ('j-00000000000000000000000a', 'ops-box', 'x', '', {old});
                 INSERT INTO jobs VALUES ('j-00000000000000000000000b', 'ops-box', 'x', '', {young});"
            ))
        })
        .await
        .unwrap();
    crate::purge_jobs(&state.db).await.unwrap();
    assert!(row(&state, "j-00000000000000000000000a").await.is_none());
    assert!(row(&state, "j-00000000000000000000000b").await.is_some());
    assert!(row(&state, &j).await.is_some());

    // The record failing: internal, and `job not recorded`, before the job starts
    // (the record comes first).
    state
        .db
        .run(|s| s.execute_batch("DROP TABLE jobs"))
        .await
        .unwrap();
    let answer = rest(
        &app,
        &ci,
        "POST",
        &format!("/sessions/{hci2}/jobs"),
        json!({"cmd": "sleep 1", "yield_ms": 0}),
    )
    .await;
    assert_eq!(
        answer.status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "{}",
        answer.body
    );
    assert_eq!(
        answer.body["error"]["message"],
        "the job's owner couldn't be recorded, so it wasn't started"
    );
    let sc = refused(
        &app,
        &ci,
        "shell_run",
        json!({"handle": hr1b, "run_id": "r1/again", "cmd": "sleep 1", "yield_ms": 0}),
        "internal",
    )
    .await;
    assert_eq!(
        sc["message"],
        "the job's owner couldn't be recorded, so it wasn't started"
    );
    assert!(logs.text().contains("job not recorded"));
}
