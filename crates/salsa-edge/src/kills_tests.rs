//! The in-process tests of kills: through the kill lane, the agents API, and the budgets.
//! Sessions open through a stand-in adapter ([`stand_in`]) that holds every job request and
//! answers a kill with the ids it was given.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use salsa_control::Principal;
use salsa_control::jobs::JobOwner;
use salsa_control::kills::{Killed, Lifted, Outcome};
use salsa_control::store::now;
use salsa_ipc::{FromAdapter, ToAdapter};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::AppState;
use crate::approvals::{Approval, Binding, Status};
use crate::mcp::confirm::Retry;
use crate::mcp::tools::{self, Ctx, Reply};
use crate::oauth::testing::TestAgent;

const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";
const DEV_URL: &str = "https://127.0.0.1:8443";
const DEV_HOST: &str = "127.0.0.1:8443";
const SP: &str = "sp-0000000000000000000000a1";
const CT: &str = "ct-0000000000000000000000a2/for:u-0000000000000000000000a3";

/// A message's datagram, as the IPC sends it, in hex.
async fn datagram<M: salsa_ipc::Message>(message: &M) -> Vec<u8> {
    let (ours, theirs) = salsa_ipc::IpcSocket::pair().unwrap();
    let theirs = salsa_ipc::IpcSocket::from_owned(theirs).unwrap();
    theirs.send(message).await.unwrap();
    let mut buf = [0u8; 512];
    let n = ours.recv_datagram(&mut buf).await.unwrap();
    buf[..n].to_vec()
}

/// A stand-in adapter that logs to `DIR/log`: it answers `OpenExec` with `Opened` (after 800 ms
/// while `DIR/slow` exists), holds every job request (`job`; while `DIR/admit` exists, it reports
/// `Running` with one more job first, as an adapter does when it admits a run; while
/// `DIR/stopped` exists, it answers a job request at once: `exited 143`, a job stopped, for the
/// kinds of request the file lists (`run`, `write`), else `running`), answers `Kill`
/// with `Killed`, every id it was given stopped (`kill IDS`), and exits at `Shutdown`
/// (`shutdown`).
async fn stand_in(dir: &Path) -> PathBuf {
    let python = salsa_devkit::testenv::which("python3").expect("python3 is in the dev shell");
    // The variants' numbers, from their encodings.
    let tag = |d: Vec<u8>| d[1];
    let open_exec = tag(datagram(&ToAdapter::OpenExec {
        websocket: None,
        target: salsa_ipc::SshTarget {
            host: String::new(),
            port: 0,
            user: String::new(),
            host_trust: salsa_ipc::HostTrust::Pin(String::new()),
        },
        job_ttl_s: 0,
        max_sessions: 0,
        sudo_path: String::new(),
        secrets: Vec::new(),
        password: None,
        recording: None,
    })
    .await);
    let job_write = datagram(&ToAdapter::Job {
        id: 0,
        request: salsa_ipc::JobRequest::Write(salsa_ipc::WriteJob {
            job: String::new(),
            chars: String::new(),
            eof: false,
            signal: None,
            offset: 0,
            yield_ms: 0,
            max_output_tokens: 0,
            view: salsa_ipc::JobView::Stream,
            withheld: Vec::new(),
        }),
    })
    .await;
    let job = tag(job_write.clone());
    let kill = datagram(&ToAdapter::Kill {
        id: 300,
        jobs: vec!["ab".into()],
        grace_ms: 1000,
    })
    .await;
    // Kill { id: varint, jobs: [len, (len, bytes)…], grace_ms: varint }.
    assert_eq!(&kill[2..], [0xac, 0x02, 1, 2, b'a', b'b', 0xe8, 0x07]);
    let killed = datagram(&FromAdapter::Killed {
        id: 300,
        stopped: vec!["ab".into()],
        forced: Vec::new(),
        error: None,
    })
    .await;
    assert_eq!(&killed[2..], [0xac, 0x02, 1, 2, b'a', b'b', 0, 0]);
    // A job's answers, their id 0 (one byte) left out: a stopped job's, and a running one's.
    let answer = async |status, exit_code| {
        let reply = datagram(&FromAdapter::Job {
            id: 0,
            reply: Ok(salsa_ipc::JobResult {
                job: J1.into(),
                status,
                exit_code,
                timed_out: false,
                offset: 0,
                next_offset: 0,
                head: String::new(),
                tail: String::new(),
                omitted: None,
                screen: None,
                withheld: Vec::new(),
            }),
        })
        .await;
        (reply[1], hex(&reply[3..]))
    };
    let (job_reply, stopped_job) = answer(salsa_ipc::JobStatus::Exited, Some(143)).await;
    let (_, running_job) = answer(salsa_ipc::JobStatus::Running, None).await;
    let opened = datagram(&FromAdapter::Opened).await;
    let running = datagram(&FromAdapter::Running { count: 5 }).await;
    assert_eq!(&running[2..], [5]);
    let shutdown = tag(datagram(&ToAdapter::Shutdown).await);
    let script = dir.join("stand-in");
    std::fs::write(
        &script,
        format!(
            r#"#!{python} -I
import os, socket, time
ipc = socket.socket(fileno=3)
ipc.send(bytes([0, {version}]))
log = open({log:?}, "a", buffering=1)
admitted = 0
def varint(b, i):
    n, shift = 0, 0
    while True:
        c = b[i]; i += 1
        n |= (c & 0x7f) << shift; shift += 7
        if c < 0x80: return n, i
def enc(n):
    out = bytearray()
    while True:
        c = n & 0x7f; n >>= 7
        if n: out.append(c | 0x80)
        else:
            out.append(c); return bytes(out)
while True:
    d = ipc.recv(65536)
    if not d: break
    # The edge's hello is two bytes, its version: not a message.
    if d == bytes([0, {version}]): continue
    if d[1] == {open_exec}:
        if os.path.exists({slow:?}): time.sleep(0.8)
        log.write("open\n")
        ipc.send(bytes.fromhex("{opened}"))
    elif d[1] == {job}:
        if os.path.exists({admit:?}):
            admitted += 1
            ipc.send(bytes([0, {running_tag}, admitted]))
        log.write("job\n")
        if os.path.exists({stopped:?}):
            rid, i = varint(d, 2)
            kind = "write" if d[i] == {write_tag} else "run"
            ended = kind in open({stopped:?}).read().split()
            ipc.send(bytes([0, {job_reply}]) + enc(rid)
                     + bytes.fromhex("{stopped_job}" if ended else "{running_job}"))
    elif d[1] == {kill_tag}:
        rid, i = varint(d, 2)
        n, i = varint(d, i)
        jobs = []
        for _ in range(n):
            k, i = varint(d, i)
            jobs.append(d[i:i + k]); i += k
        log.write("kill " + ",".join(j.decode() for j in jobs) + "\n")
        reply = bytes([0, {killed_tag}]) + enc(rid) + enc(len(jobs))
        for j in jobs: reply += enc(len(j)) + j
        ipc.send(reply + bytes([0, 0]))
    elif d[1] == {shutdown}:
        log.write("shutdown\n")
        break
"#,
            python = python.display(),
            version = salsa_ipc::IPC_VERSION,
            log = dir.join("log").display().to_string(),
            slow = dir.join("slow").display().to_string(),
            admit = dir.join("admit").display().to_string(),
            stopped = dir.join("stopped").display().to_string(),
            write_tag = job_write[3],
            running_tag = running[1],
            opened = hex(&opened),
            kill_tag = kill[1],
            killed_tag = killed[1],
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The stand-ins' log lines.
fn log(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn target(name: &str) -> crate::config::Target {
    salsa_control::inventory::TargetInput {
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
        name: name.into(),
        kind: salsa_control::inventory::TargetKind::Ssh,
        host: Some("127.0.0.1".into()),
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
        roles: Vec::new(),
        tags: Vec::new(),
    }
    .check()
    .unwrap()
    .target
}

/// `--dev` with dev-ssh, lab-ssh and q-ssh, its adapters `adapter`, its state in `state`.
async fn dev_state(dir: &Path, state: &Path, adapter: PathBuf) -> AppState {
    let config = crate::EdgeConfig {
        web_root: Some(dir.to_path_buf()),
        state_dir: state.to_path_buf(),
        targets: crate::config::Config {
            targets: ["dev-ssh", "lab-ssh", "q-ssh"].map(target).to_vec(),
            ..crate::config::Config::default()
        },
        dev: true,
        ..crate::EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process(adapter).await;
    let state = crate::test_state(config, supervisor).await;
    let _ = state.public.set(DEV_URL.into());
    state
}

/// `--dev` with dev-ssh alone and `limits`, its adapters `adapter`, its state in `dir/state`.
async fn limited_state(dir: &Path, adapter: PathBuf, limits: crate::config::Limits) -> AppState {
    let config = crate::EdgeConfig {
        web_root: Some(dir.to_path_buf()),
        state_dir: dir.join("state"),
        targets: crate::config::Config {
            targets: vec![target("dev-ssh")],
            limits,
            ..crate::config::Config::default()
        },
        dev: true,
        ..crate::EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process(adapter).await;
    crate::test_state(config, supervisor).await
}

pub(crate) fn ctx(state: &AppState, principal: Principal) -> Ctx {
    Ctx {
        state: state.clone(),
        principal,
        cap: tools::MAX_WAIT,
        tracker: Arc::new(Mutex::new(tools::Track::default())),
        opened: None,
        call: None,
        elicit: None,
        retry: Retry::default(),
        authority: "127.0.0.1:8443".into(),
        metered: true,
    }
}

/// An MCP call as `principal`: its `structuredContent`, and whether it is an error.
pub(crate) async fn call(
    state: &AppState,
    principal: Principal,
    tool: &'static str,
    args: Value,
) -> (Value, bool) {
    let c = ctx(state, principal);
    match tools::call(&c, tool, args.as_object().unwrap().clone()).await {
        Reply::Complete(v) => (v["structuredContent"].clone(), v["isError"] == true),
        other => panic!("not a complete result: {other:?}"),
    }
}

/// A REST call as `agent`: its status and body.
async fn rest(app: &Router, agent: &TestAgent, method: &str, path: &str) -> (StatusCode, Value) {
    let uri = format!("/api/v1{path}");
    let mut request = Request::builder()
        .method(method)
        .uri(&uri)
        .header("host", DEV_HOST);
    for (name, value) in agent.headers(method, DEV_HOST, &uri) {
        request = request.header(name, value);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// The audit's `session.closed` reasons, by session id.
async fn closed(state: &AppState) -> Vec<(String, String)> {
    state.audit.written().await;
    state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "session.closed")
        .map(|e| (e.subject, e.detail["reason"].as_str().unwrap().to_owned()))
        .collect()
}

/// Waits up to 5 s for `ready`.
async fn until(what: &str, mut ready: impl AsyncFnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !ready().await {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn record(state: &AppState, job: &str, target: &str, owner: &str) {
    record_in(&state.config.state_dir, job, target, owner);
}

fn record_in(state_dir: &Path, job: &str, target: &str, owner: &str) {
    salsa_control::Store::open(state_dir)
        .unwrap()
        .record_job(
            &JobOwner {
                job: job.into(),
                target: target.into(),
                owner: owner.into(),
                run: String::new(),
                created_at: now(),
            },
            &[],
        )
        .unwrap();
}

/// A CLI kill of SP made while the edge was down, with no `done_at`, and SP's job J1 on dev-ssh.
fn kill_while_down(state_dir: &Path) {
    salsa_control::Store::open(state_dir)
        .unwrap()
        .kill(SP, "cli:1000", "", now())
        .unwrap();
    record_in(state_dir, J1, "dev-ssh", SP);
}

fn pending_approval(principal: &str) -> Approval {
    Approval {
        id: String::new(),
        approver: "dev".into(),
        user_label: None,
        binding: Binding {
            principal: principal.into(),
            run: String::new(),
            handle: String::new(),
            tool: "session_open",
            args: "0".repeat(64),
        },
        agent_kind: "dev",
        agent_name: "dev".into(),
        target: "dev-ssh".into(),
        tags: Vec::new(),
        action: salsa_control::policy::Action::SessionOpen,
        call: salsa_control::policy::Call::default(),
        setup: crate::policy::Setup::default(),
        justification: None,
        policies: Vec::new(),
        policy: "0".repeat(64),
        screen: None,
        safety_checks: None,
        based_on: None,
        grace_ms: None,
        status: Status::Pending,
        created_ms: 0,
        expires_ms: 0,
        decided_ms: None,
    }
}

const J1: &str = "j-0000000000000000000000b1";
const J2: &str = "j-0000000000000000000000b2";

#[tokio::test]
async fn kills_close_sessions_end_calls_and_refuse() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = stand_in(dir.path()).await;
    let mut state = dev_state(dir.path(), &dir.path().join("state"), adapter.clone()).await;
    let agent = TestAgent::dev(&mut state);
    let app = crate::http::router(state.clone());
    tokio::spawn(crate::kills::poll(state.clone()));

    // dev's sessions in two runs, and another agent's, opened through the stand-in.
    let open = |principal: Principal, run: &'static str, t: &'static str| {
        let state = state.clone();
        async move {
            let t = target(t);
            state
                .agents
                .open(
                    &principal,
                    run,
                    &t,
                    None,
                    Duration::from_secs(600),
                    None,
                    None,
                )
                .await
                .unwrap()
                .0
        }
    };
    let s1 = open(Principal::Dev, "", "dev-ssh").await;
    let s2 = open(Principal::Dev, "r1", "lab-ssh").await;
    let other = open(Principal::Service(SP.into()), "", "dev-ssh").await;
    // Jobs its records name: one on dev-ssh (s1's adapter stops it), one on q-ssh, where it has
    // no session (a kill session stops it).
    record(&state, J1, "dev-ssh", "dev");
    record(&state, J2, "q-ssh", "dev");
    // Calls in flight: shell_runs, the first of which the stand-in holds.
    let mut flying = Vec::new();
    for i in 0..3 {
        let state = state.clone();
        let handle = s1.handle.clone();
        flying.push(tokio::spawn(async move {
            call(
                &state,
                Principal::Dev,
                "shell_run",
                json!({"handle": handle, "cmd": format!("sleep {i}"), "call_id": format!("c{i}")}),
            )
            .await
        }));
    }
    // Acting calls on a session take turns: one reaches the adapter, two wait for it.
    until("the stand-in holds a job", async || {
        log(dir.path()).iter().filter(|l| *l == "job").count() == 1
    })
    .await;
    // A pending approval, and another agent's.
    let mine = state.approvals.create(pending_approval("dev")).unwrap();
    let theirs = state.approvals.create(pending_approval(SP)).unwrap();
    // An open in progress when the kill lands.
    std::fs::write(dir.path().join("slow"), "").unwrap();
    let opening = {
        let state = state.clone();
        tokio::spawn(async move {
            call(
                &state,
                Principal::Dev,
                "session_open",
                json!({"target": "dev-ssh", "open_key": "slow"}),
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;

    // The page's kill: the sessions in both runs closed, the records' jobs stopped on both
    // targets: J1, J2, and the held shell_run's, which the edge recorded before the request
    // reached the stand-in.
    let (row, new) = crate::kills::kill_as(&state, "dev", "dev", "")
        .await
        .unwrap();
    assert!(new);
    assert_eq!(
        row.outcome,
        Some(Outcome {
            sessions: 2,
            jobs: 3,
            unreached: Vec::new()
        })
    );
    assert!(row.done_at.is_some());
    let lines = log(dir.path());
    // s1's adapter stops J1 and the held shell_run's job.
    assert!(
        lines.iter().any(|l| l.starts_with("kill ")
            && l.split(' ').nth(1).is_some_and(|ids| {
                let ids: Vec<&str> = ids.split(',').collect();
                ids.len() == 2 && ids.contains(&J1)
            })),
        "{lines:?}"
    );
    assert!(lines.contains(&format!("kill {J2}")), "{lines:?}");
    assert!(
        lines.contains(&"kill ".to_owned()),
        "s2's adapter: {lines:?}"
    );
    // The calls in flight ended with the refusal.
    for flight in flying {
        let (sc, error) = flight.await.unwrap();
        assert!(error && sc["code"] == "agent_killed", "{sc}");
        assert_eq!(sc["retryable"], false);
    }
    let (sc, error) = opening.await.unwrap();
    assert!(error && sc["code"] == "agent_killed", "{sc}");
    // No call finds the sessions; the other agent's is there.
    assert!(state.agents.list(&Principal::Dev, "").is_empty());
    assert!(state.agents.list(&Principal::Dev, "r1").is_empty());
    assert!(
        state
            .agents
            .get(&Principal::Service(SP.into()), "", &other.handle)
            .is_some()
    );
    assert_eq!(
        state.approvals.get(&mine.id).unwrap().status,
        Status::Expired
    );
    assert_eq!(
        state.approvals.get(&theirs.id).unwrap().status,
        Status::Pending
    );
    // Each session ended `killed`; the open in progress was closed as soon as it opened.
    until("the open in progress closed", async || {
        let closed = closed(&state).await;
        closed.iter().filter(|(_, r)| r == "killed").count() == 3
    })
    .await;
    let reasons = closed(&state).await;
    for s in [&s1, &s2] {
        assert!(
            reasons.contains(&(s.session_id(), "killed".into())),
            "{reasons:?}"
        );
    }
    assert!(state.agents.list(&Principal::Dev, "").is_empty());
    // No job request reached an adapter after the kill.
    let lines = log(dir.path());
    let first_kill = lines.iter().position(|l| l.starts_with("kill")).unwrap();
    assert!(
        !lines[first_kill..].contains(&"job".to_owned()),
        "{lines:?}"
    );

    // Later calls are refused first: MCP, REST before routing.
    let (sc, error) = call(
        &state,
        Principal::Dev,
        "session_open",
        json!({"target": "dev-ssh"}),
    )
    .await;
    assert!(error && sc["code"] == "agent_killed");
    assert_eq!(
        sc.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["code", "message", "retryable"]
    );
    let message = sc["message"].as_str().unwrap();
    assert!(
        message.starts_with("agent dev was killed at ")
            && message.ends_with("; its calls are refused until a person lifts the kill"),
        "{message}"
    );
    for path in ["/sessions", "/no-such-route"] {
        let (status, body) = rest(&app, &agent, "GET", path).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(body["error"]["code"], "agent_killed", "{path}");
        assert_eq!(
            body["error"]
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>(),
            ["code", "message", "retryable"]
        );
    }
    // A second kill answers the first, and stores nothing.
    let (again, new) = crate::kills::kill_as(&state, "dev", "dev", "")
        .await
        .unwrap();
    assert!(!new);
    assert_eq!(again.seq, row.seq);

    // The other agent's calls work.
    let (sc, error) = call(
        &state,
        Principal::Service(SP.into()),
        "session_close",
        json!({"handle": other.handle}),
    )
    .await;
    assert!(!error, "{sc}");

    // A CLI row, applied by the poll: a connector token's kill, refused before may_call (its
    // token may call fs_read only).
    let connector = Principal::Connector(Box::new(salsa_control::ConnectorPrincipal::new(
        salsa_control::oauth::connector::ConnectorToken {
            id: "ct-0000000000000000000000a2".into(),
            user_id: "u-0000000000000000000000a3".into(),
            name: "demo".into(),
            audience: DEV_URL.into(),
            tools: vec!["fs_read".into()],
            targets: vec!["dev-ssh".into()],
            created_at: 0,
            expires_at: i64::MAX,
            last_used_at: None,
        },
    )));
    assert_eq!(connector.id(), CT);
    let (sc, _) = call(&state, connector.clone(), "shell_run", json!({})).await;
    assert_eq!(sc["code"], "forbidden", "may_call refuses before the kill");
    let Killed::New(cli) = salsa_control::Store::open(&state.config.state_dir)
        .unwrap()
        .kill(CT, "cli:1000", "by the CLI", now())
        .unwrap()
    else {
        panic!("a new kill");
    };
    until("the poll applied the CLI's kill", async || {
        state.kills.in_force(CT).is_some()
    })
    .await;
    let (sc, _) = call(&state, connector.clone(), "shell_run", json!({})).await;
    assert_eq!(sc["code"], "agent_killed", "{sc}");
    assert!(sc["message"].as_str().unwrap().contains("(by the CLI);"));
    until("the CLI's kill enforced", async || {
        let seq = cli.seq;
        state
            .db
            .run(move |s| s.kill_row(seq))
            .await
            .unwrap()
            .unwrap()
            .done_at
            .is_some()
    })
    .await;

    // The lift: calls are served again, and nothing restarts.
    std::fs::remove_file(dir.path().join("slow")).unwrap();
    assert!(matches!(
        crate::kills::lift_as(&state, "dev", "dev", true)
            .await
            .unwrap(),
        Lifted::Lifted { .. }
    ));
    assert!(state.kills.in_force("dev").is_none());
    let (status, _) = rest(&app, &agent, "GET", "/sessions").await;
    assert_eq!(status, StatusCode::OK);
    let (sc, error) = call(
        &state,
        Principal::Dev,
        "session_open",
        json!({"target": "dev-ssh", "open_key": "after"}),
    )
    .await;
    assert!(!error, "{sc}");
    assert_eq!(state.agents.list(&Principal::Dev, "").len(), 1);
    assert_eq!(
        state.approvals.get(&mine.id).unwrap().status,
        Status::Expired
    );
    // The connector's CLI kill is the page's to see, not to lift.
    assert!(matches!(
        crate::kills::lift_as(&state, CT, "u-0000000000000000000000a3", true)
            .await
            .unwrap(),
        Lifted::NotTheirs(_)
    ));

    // A kill made while the edge was down, with no done_at, is enforced at the next start: its
    // records' jobs through a kill session.
    let other_state = dir.path().join("state2");
    kill_while_down(&other_state);
    let restarted = dev_state(dir.path(), &other_state, adapter).await;
    assert!(
        restarted.kills.in_force(SP).is_some(),
        "loaded before serving"
    );
    until("the kill without done_at enforced at start", async || {
        let row = restarted
            .db
            .run(|s| s.kill_in_force(SP))
            .await
            .unwrap()
            .unwrap();
        row.outcome
            == Some(Outcome {
                sessions: 0,
                jobs: 1,
                unreached: Vec::new(),
            })
    })
    .await;
}

/// A kill made while the edge was down asks the supervisor for its kill session's adapter only
/// after the edge's `Ready`: the supervisor takes no `Spawn` before it, and a `salsa serve` that
/// got one would stop at start.
#[tokio::test]
async fn undone_kills_wait_for_ready() {
    use salsa_ipc::control::ToSupervisor;
    use salsa_ipc::{Channel, IpcSocket};

    let dir = tempfile::tempdir().unwrap();
    let state_dir = dir.path().join("state");
    kill_while_down(&state_dir);
    // The test plays the supervisor.
    let (edge_end, ours) = IpcSocket::pair().unwrap();
    let ours = IpcSocket::from_owned(ours).unwrap();
    let (supervisor, hello) = tokio::join!(
        crate::supervisor::Supervisor::connect(edge_end),
        ours.hello(Channel::Control)
    );
    hello.unwrap();
    let config = crate::EdgeConfig {
        web_root: Some(dir.path().to_path_buf()),
        state_dir,
        targets: crate::config::Config {
            targets: vec![target("dev-ssh")],
            ..crate::config::Config::default()
        },
        dev: true,
        ..crate::EdgeConfig::default()
    };
    let state = AppState::new(
        Arc::new(config),
        supervisor.unwrap(),
        crate::keys::in_process().await,
        None,
    )
    .unwrap();
    state.prepare_store().await.unwrap();
    assert!(state.kills.in_force(SP).is_some(), "loaded before serving");
    let early = tokio::time::timeout(Duration::from_millis(500), ours.recv::<ToSupervisor>()).await;
    assert!(
        early.is_err(),
        "the supervisor heard {early:?} before Ready"
    );

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _edge = crate::Edge::with_state(state, listener, None)
        .await
        .unwrap();
    assert!(matches!(
        ours.recv::<ToSupervisor>().await.unwrap(),
        Some(ToSupervisor::Ready)
    ));
    let spawn = tokio::time::timeout(Duration::from_secs(5), ours.recv::<ToSupervisor>()).await;
    assert!(
        matches!(
            &spawn,
            Ok(Ok(Some(ToSupervisor::Spawn { target, recording: false, .. }))) if target == "dev-ssh"
        ),
        "the undone kill's kill session: {spawn:?}"
    );
}

/// A kill session reaches a sandbox target the killed agent owns, and never one another principal
/// registered under a name the agent's jobs' records name:
/// that one is unreached, as a target gone from the inventory is.
#[tokio::test]
async fn a_kill_reaches_only_the_agents_own_sandbox_targets() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = stand_in(dir.path()).await;
    let state = dev_state(dir.path(), &dir.path().join("state"), adapter).await;
    let register = |name: &str, owner: &str| {
        // `target` checks a CLI target, whose name may not start sbx-.
        let mut t = target("stand-in");
        t.name = name.into();
        t.sandbox = Some(salsa_control::inventory::Sandbox {
            owner: owner.into(),
            expires_at: now() + 3600,
        });
        salsa_control::Store::open(&state.config.state_dir)
            .unwrap()
            .register_sandbox_target(&t, now())
            .unwrap();
    };
    // dev's own sandbox, and one of that name SP registered after dev's went: dev's jobs'
    // records name both.
    register("sbx-mine", "dev");
    register("sbx-theirs", SP);
    record(&state, J1, "sbx-mine", "dev");
    record(&state, J2, "sbx-theirs", "dev");

    let (row, _) = crate::kills::kill_as(&state, "dev", "dev", "")
        .await
        .unwrap();
    assert_eq!(
        row.outcome,
        Some(Outcome {
            sessions: 0,
            jobs: 1,
            unreached: vec!["sbx-theirs".into()],
        })
    );
    let lines = log(dir.path());
    assert!(lines.contains(&format!("kill {J1}")), "{lines:?}");
    assert!(
        !lines.iter().any(|l| l.contains(J2)),
        "no kill session on SP's sandbox: {lines:?}"
    );
    assert_eq!(
        lines.iter().filter(|l| *l == "open").count(),
        1,
        "one kill session, on dev's own sandbox: {lines:?}"
    );
}

/// A kill of an agent whose ssh session suspended with a job running: the
/// session doesn't reconnect, but a kill session stops the job before the session ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kill_stops_a_suspended_sessions_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = stand_in(dir.path()).await;
    let state = dev_state(dir.path(), &dir.path().join("state"), adapter).await;
    let (session, _) = state
        .agents
        .open(
            &Principal::Dev,
            "",
            &target("dev-ssh"),
            None,
            Duration::from_secs(1),
            None,
            None,
        )
        .await
        .unwrap();
    record(&state, J1, "dev-ssh", "dev");
    until("the session suspends", async || session.suspended()).await;
    // The session suspends, then its task sends its adapter Shutdown, which the stand-in logs.
    until("its adapter stops", async || {
        log(dir.path()).contains(&"shutdown".to_owned())
    })
    .await;

    let (row, _) = crate::kills::kill_as(&state, "dev", "dev", "")
        .await
        .unwrap();
    assert_eq!(
        row.outcome,
        Some(Outcome {
            sessions: 1,
            jobs: 1,
            unreached: Vec::new(),
        })
    );
    let lines = log(dir.path());
    assert!(lines.contains(&format!("kill {J1}")), "{lines:?}");
    assert_eq!(
        lines.iter().filter(|l| *l == "open").count(),
        2,
        "the session's own open, then the kill session's: {lines:?}"
    );
    assert!(
        state.agents.list(&Principal::Dev, "").is_empty(),
        "the session is gone"
    );
}

/// An open whose call ends first (its client went away) goes on in a task of its own: it keeps
/// its place in the sessions budget until its session is open, and an open that shares its
/// open_key gets that session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_abandoned_open_keeps_its_place() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = stand_in(dir.path()).await;
    // Each open takes 800 ms.
    std::fs::write(dir.path().join("slow"), "").unwrap();
    let state = limited_state(
        dir.path(),
        adapter,
        crate::config::Limits {
            sessions: 1,
            ..crate::config::Limits::default()
        },
    )
    .await;
    let open = |key: &str| {
        let state = state.clone();
        let args = json!({"target": "dev-ssh", "open_key": key});
        async move { call(&state, Principal::Dev, "session_open", args).await }
    };
    let (limits, agents) = (state.limits.clone(), state.agents.clone());

    let abandoned = tokio::spawn(open("a"));
    // In progress: its task has started. (The call takes its place before the policy decides
    // it; a call abandoned in between never started an open, and its place goes with it.)
    until("the open holds its place", async || {
        limits.sessions(&agents, "dev") == 1 && agents.would_reuse("dev", "", Some("a"))
    })
    .await;
    abandoned.abort();
    assert!(abandoned.await.unwrap_err().is_cancelled());
    assert_eq!(agents.count("dev"), 0, "the open is still in progress");
    assert_eq!(
        limits.sessions(&agents, "dev"),
        1,
        "the place left with the call"
    );
    let (sc, error) = open("b").await;
    assert!(error && sc["code"] == "rate_limited", "{sc}");
    // The same open_key waits for the abandoned open, and gets its session.
    let shared = tokio::spawn(open("a"));
    until("the shared open answered", async || shared.is_finished()).await;
    let (sc, error) = shared.await.unwrap();
    assert!(!error && sc["created"] == false, "{sc}");
    assert_eq!(agents.count("dev"), 1);
    assert_eq!(limits.sessions(&agents, "dev"), 1);
}

/// A run's job counts once in the jobs budget: its place goes when the adapter's `Running` count
/// holds the job, which comes before the run's answer (a real adapter's launch takes about 15
/// ms). Counted twice, a concurrent run was refused with room to spare (22.limits.edge's concurrent
/// runs).
#[tokio::test]
async fn a_run_counts_once() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = stand_in(dir.path()).await;
    std::fs::write(dir.path().join("admit"), "").unwrap();
    let state = limited_state(
        dir.path(),
        adapter,
        crate::config::Limits {
            jobs: 3,
            ..crate::config::Limits::default()
        },
    )
    .await;
    let (sc, error) = call(
        &state,
        Principal::Dev,
        "session_open",
        json!({"target": "dev-ssh", "open_key": "a"}),
    )
    .await;
    assert!(!error, "{sc}");
    let handle = sc["handle"].as_str().unwrap().to_owned();
    let (limits, agents) = (state.limits.clone(), state.agents.clone());
    let run = |i: u32| {
        let state = state.clone();
        let handle = handle.clone();
        tokio::spawn(async move {
            call(
                &state,
                Principal::Dev,
                "shell_run",
                json!({"handle": handle, "cmd": "sleep 9", "run_id": format!("lane{i}")}),
            )
            .await
        })
    };
    // The stand-in admits each run and holds its answer: each counts once, so three fit.
    let mut held = Vec::new();
    for i in 1..=3 {
        held.push(run(i));
        until(&format!("run {i} counted once"), async || {
            log(dir.path()).iter().filter(|l| *l == "job").count() == i as usize
                && limits.jobs(&agents, "dev") == i
        })
        .await;
    }
    let (sc, error) = run(4).await.unwrap();
    assert!(
        error && sc["code"] == "rate_limited" && sc["limit"] == "jobs",
        "{sc}"
    );
    assert!(held.iter().all(|r| !r.is_finished()));
}

const PUBLIC: &str = "https://localhost:8444";

/// Login mode, with no adapters.
async fn login_state(dir: &Path) -> AppState {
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
        public_url: Some(PUBLIC.into()),
        targets: crate::config::Config {
            oidc: Some(crate::config::Oidc(Arc::new(settings))),
            ..crate::config::Config::default()
        },
        dev: false,
        ..crate::EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    crate::test_state(config, supervisor).await
}

/// A user, made at the first call, and a session cookie of theirs.
fn user(state: &AppState, sub: &str) -> (String, String) {
    let mut store = salsa_control::Store::open(&state.config.state_dir).unwrap();
    let id = store
        .upsert_user(
            &salsa_control::users::Identity {
                issuer: "https://127.0.0.1:9/dex".into(),
                subject: sub.into(),
                email: Some(format!("{sub}@example.test")),
                email_verified: true,
                name: None,
            },
            now(),
        )
        .unwrap();
    let token = store
        .create_session(&id, salsa_control::sessions::Method::Oidc, 3600, now())
        .unwrap();
    (id, format!("__Host-salsa_session={}", token.expose()))
}

/// A page request: its status and body. `cookie` is "" in `--dev`.
async fn page(
    app: &Router,
    cookie: &str,
    method: &str,
    path: &str,
    body: &str,
) -> (StatusCode, Value) {
    page_with(app, cookie, method, path, body, &[]).await
}

/// [`page`], with `headers` too.
async fn page_with(
    app: &Router,
    cookie: &str,
    method: &str,
    path: &str,
    body: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "localhost:8444")
        .header("sec-fetch-site", "same-origin")
        .header("origin", PUBLIC)
        .header("content-type", "application/json");
    if !cookie.is_empty() {
        request = request.header("cookie", cookie);
    }
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body.to_owned())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

/// A hosted app's tty job on its own sandbox target is watched by the app's
/// user, though no person may use that target; not by another user, and not on a sandbox target
/// another principal owns.
#[tokio::test]
async fn a_hosted_apps_sandbox_job_is_watched_by_its_user() {
    let dir = tempfile::tempdir().unwrap();
    let state = login_state(dir.path()).await;
    let (alice, _) = user(&state, "alice");
    let (bob, _) = user(&state, "bob");
    let mut store = salsa_control::Store::open(&state.config.state_dir).unwrap();
    let client = store
        .add_client(
            "app-s",
            "App S",
            &["https://app-s.example/cb".to_owned()],
            now(),
        )
        .unwrap();
    let (grant, _) = store
        .consent(
            &alice,
            &client,
            salsa_control::oauth::clients::Assurance::Registered,
            None,
            now(),
        )
        .unwrap();
    let app = grant.principal();
    for (name, owner) in [("sbx-app", app.as_str()), ("sbx-sp", SP)] {
        // `target` checks a CLI target, whose name may not start sbx-.
        let mut t = target("stand-in");
        t.name = name.into();
        t.sandbox = Some(salsa_control::inventory::Sandbox {
            owner: owner.into(),
            expires_at: now() + 3600,
        });
        store.register_sandbox_target(&t, now()).unwrap();
    }
    drop(store);
    let job = "j-0123456789abcdef01234567";
    let size = salsa_ipc::TtySize { cols: 80, rows: 24 };
    let (own, _) = state.agents.insert_fake(&app, "", "sbx-app");
    own.note_tty_job(job, "bash -i", size);
    let (others, _) = state.agents.insert_fake(&app, "", "sbx-sp");
    others.note_tty_job(job, "bash -i", size);

    let alice = Principal::User(alice);
    assert!(
        crate::api::usable_target(&state, &alice, "sbx-app")
            .await
            .is_err(),
        "the person may not use the app's sandbox"
    );
    match crate::watch::find(&state, &alice, &format!("{}/{job}", own.handle)).await {
        Some(crate::watch::Watch::Job(_, tty, target)) => {
            assert_eq!((tty.job.as_str(), target.name.as_str()), (job, "sbx-app"));
        }
        _ => panic!("alice watches her app's job on its sandbox"),
    }
    assert!(
        crate::watch::find(
            &state,
            &Principal::User(bob),
            &format!("{}/{job}", own.handle)
        )
        .await
        .is_none(),
        "bob doesn't act through alice's app"
    );
    assert!(
        crate::watch::find(&state, &alice, &format!("{}/{job}", others.handle))
            .await
            .is_none(),
        "a sandbox the app doesn't own"
    );
}

#[tokio::test]
async fn agents_api_follows_the_rules() {
    let dir = tempfile::tempdir().unwrap();
    let state = login_state(dir.path()).await;
    let app = crate::http::router(state.clone());
    let (alice, alice_cookie) = user(&state, "alice");
    let (bob, bob_cookie) = user(&state, "bob");
    // Alice's agents: an app she granted, and two connector tokens, the second newer; bob's
    // token.
    let mut store = salsa_control::Store::open(&state.config.state_dir).unwrap();
    let client = store
        .add_client(
            "app-k",
            "App K",
            &["https://app-k.example/cb".to_owned()],
            now(),
        )
        .unwrap();
    let (grant, _) = store
        .consent(
            &alice,
            &client,
            salsa_control::oauth::clients::Assurance::Registered,
            None,
            now(),
        )
        .unwrap();
    let token = |id: &str, user: &str, name: &str, created: i64| {
        format!(
            "INSERT INTO connector_tokens VALUES ('{id}', randomblob(32), '{user}', '{name}', \
             '{PUBLIC}/mcp', '[\"shell_run\"]', '[\"dev-ssh\"]', {created}, 4102444800, NULL);"
        )
    };
    let t1 = "ct-0000000000000000000000c1";
    let t2 = "ct-0000000000000000000000c2";
    let tb = "ct-0000000000000000000000c3";
    store
        .execute_batch(&format!(
            "{}{}{}",
            token(t1, &alice, "first", now() - 10),
            token(t2, &alice, "second", now() - 5),
            token(tb, &bob, "bobs", now())
        ))
        .unwrap();
    drop(store);
    let (gp, p1, p2, pb) = (
        grant.principal(),
        format!("{t1}/for:{alice}"),
        format!("{t2}/for:{alice}"),
        format!("{tb}/for:{bob}"),
    );
    // A session of the first token's, with 2 jobs running.
    let (session, _) = state.agents.insert_for_test(&p1, "dev-ssh");
    session.set_running_for_test(2);

    // The person's agents, in the contract's two lists (the old page's `GET /api/agents` was one):
    // `app_list` has the grants, `connector_token_list` the tokens, newest first, each with its
    // agent's id, load and kill.
    const APPS: &str = "/api/v1/me/apps";
    const TOKENS: &str = "/api/v1/me/connector-tokens";
    let agent_uri =
        |id: &str, op: &str| format!("/api/v1/me/agents/{}/{op}", id.replace('/', "%2F"));
    let (status, apps) = page(&app, &alice_cookie, "GET", APPS, "").await;
    assert_eq!(status, StatusCode::OK);
    let (status, tokens) = page(&app, &alice_cookie, "GET", TOKENS, "").await;
    assert_eq!(status, StatusCode::OK);
    for list in [&apps, &tokens] {
        assert_eq!(keys(list), ["items", "next_cursor"]);
        assert_eq!(list["next_cursor"], Value::Null);
    }
    let (apps, tokens) = (
        apps["items"].as_array().unwrap().clone(),
        tokens["items"].as_array().unwrap().clone(),
    );
    let agents: Vec<&Value> = apps.iter().chain(tokens.iter()).collect();
    assert_eq!(
        agents
            .iter()
            .map(|a| a["agent"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [gp.as_str(), &p2, &p1]
    );
    for a in &agents {
        assert_eq!(a["killed"], Value::Null);
    }
    assert_eq!(
        apps.iter()
            .map(|a| a["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["App K"]
    );
    assert_eq!(
        tokens
            .iter()
            .map(|a| a["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["second", "first"]
    );
    assert_eq!(
        (agents[2]["sessions"].clone(), agents[2]["jobs"].clone()),
        (json!(1), json!(2))
    );
    assert_eq!(
        (agents[0]["sessions"].clone(), agents[0]["jobs"].clone()),
        (json!(0), json!(0))
    );
    let (_, body) = page(&app, &bob_cookie, "GET", TOKENS, "").await;
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["agent"], pb.as_str());
    let (_, body) = page(&app, &bob_cookie, "GET", APPS, "").await;
    assert_eq!(body, json!({"items": [], "next_cursor": null}));
    // No session: 401.
    for uri in [APPS, TOKENS] {
        let (status, body) = page(&app, "", "GET", uri, "").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
        assert_eq!(body["code"], "unauthenticated", "{uri}");
    }

    // A kill's body: nothing, or exactly {"reason": "…"} (`KillRequest`), else 400 naming what
    // is wrong; over 4 KiB, 413. (The old page's routes took {"id": ID}: the id is in the path
    // now, and a lift takes no body.)
    for (raw, name, detail) in [
        (r#"{"reason": 5}"#, "/reason", "must be a string"),
        (
            r#"{"reason": "x", "y": 1}"#,
            "/y",
            "isn't a member of KillRequest",
        ),
        ("not json", "", "the body must be JSON"),
        ("[]", "", "must be an object"),
    ] {
        let (status, body) = page(&app, &alice_cookie, "POST", &agent_uri(&p1, "kill"), raw).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}: {body}");
        assert_eq!(body["code"], "invalid_request", "{raw}");
        let errors = body["errors"].as_array().unwrap();
        assert_eq!(errors.len(), 1, "{raw}: {body}");
        assert_eq!(errors[0]["name"], name, "{raw}: {body}");
        assert!(
            errors[0]["detail"].as_str().unwrap().starts_with(detail),
            "{raw}: {body}"
        );
    }
    let big = json!({"reason": "x".repeat(5000)}).to_string();
    let (status, _) = page(&app, &alice_cookie, "POST", &agent_uri(&p1, "kill"), &big).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);

    // Only the caller's agents: anyone else's is 404, whether it exists or not.
    for (cookie, id) in [
        (&bob_cookie, p1.as_str()),
        (&bob_cookie, gp.as_str()),
        (&alice_cookie, pb.as_str()),
        (&alice_cookie, "dev"),
        (&alice_cookie, "sp-000000000000000000000000"),
    ] {
        for op in ["kill", "lift"] {
            let (status, body) = page(&app, cookie, "POST", &agent_uri(id, op), "").await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{op} {id}");
            assert_eq!(body["code"], "not_found", "{op} {id}");
            assert_eq!(body["detail"], format!("no agent {id} acts for you"));
        }
    }
    // A lift of what isn't killed: 204, and nothing changes (the old page's route was 409).
    let (status, body) = page(&app, &alice_cookie, "POST", &agent_uri(&p1, "lift"), "").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let rows = || {
        salsa_control::Store::open(&state.config.state_dir)
            .unwrap()
            .kill_rows_after(0)
            .unwrap()
            .len()
    };
    assert_eq!(rows(), 0, "nothing refused stored a row");

    // The kill: `AdminKill`, once enforced.
    let (status, kill) = page(&app, &alice_cookie, "POST", &agent_uri(&p1, "kill"), "").await;
    assert_eq!(status, StatusCode::OK, "{kill}");
    assert_eq!(
        keys(&kill),
        [
            "agent",
            "kind",
            "name",
            "kill",
            "at",
            "by",
            "by_who",
            "reason",
            "done_at",
            "sessions",
            "jobs",
            "unreached"
        ]
    );
    assert_eq!(
        (&kill["agent"], &kill["kind"], &kill["name"]),
        (&json!(p1), &json!("connector"), &json!("first"))
    );
    assert_eq!(kill["by"], alice.as_str());
    assert_eq!(kill["reason"], "");
    assert!(kill["done_at"].is_string());
    assert_eq!(kill["sessions"], 1);
    // The test's session has no adapter, and dev-ssh no inventory row for a kill session.
    assert_eq!(kill["unreached"], json!(["dev-ssh"]));
    // The agent now: no session or job, and the kill, which its person may lift.
    let (_, body) = page(&app, &alice_cookie, "GET", TOKENS, "").await;
    let item = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["agent"] == p1.as_str())
        .unwrap()
        .clone();
    assert_eq!(
        (item["sessions"].clone(), item["jobs"].clone()),
        (json!(0), json!(0))
    );
    assert_eq!(
        keys(&item["killed"]),
        ["kill", "at", "by", "by_who", "reason", "liftable"]
    );
    assert_eq!(item["killed"]["kill"], kill["kill"]);
    assert_eq!(item["killed"]["at"], kill["at"]);
    assert_eq!(item["killed"]["liftable"], true);
    // A second kill answers the first, and stores nothing.
    let (status, again) = page(&app, &alice_cookie, "POST", &agent_uri(&p1, "kill"), "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(again, kill);
    assert_eq!(rows(), 1);
    // Bob's list is untouched.
    let (_, body) = page(&app, &bob_cookie, "GET", TOKENS, "").await;
    assert_eq!(body["items"][0]["killed"], Value::Null);

    // An administrator's kill: shown, not liftable from the person's app (403).
    salsa_control::Store::open(&state.config.state_dir)
        .unwrap()
        .kill(&gp, "cli:1000", "admin", now())
        .unwrap();
    // The app doesn't wait for the poll: the API reads the store's kill when it lifts.
    let (status, body) = page(&app, &alice_cookie, "POST", &agent_uri(&gp, "lift"), "").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "forbidden");
    assert_eq!(
        body["detail"],
        "an admin killed this agent: only an admin can lift it"
    );

    // The lift: 204, the agent's kill gone; again, 204 and nothing more.
    let (status, body) = page(&app, &alice_cookie, "POST", &agent_uri(&p1, "lift"), "").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (_, body) = page(&app, &alice_cookie, "GET", TOKENS, "").await;
    assert!(
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["killed"] == Value::Null),
        "{body}"
    );
    let lifted = rows();
    let (status, _) = page(&app, &alice_cookie, "POST", &agent_uri(&p1, "lift"), "").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(rows(), lifted, "a lift of what isn't killed stores nothing");

    // --dev: dev, with no credentials. The person's lists are a signed-in person's (403); the
    // kills in force (`admin_kill_list`, the dev user's too) show dev's kill and its lift.
    let dev_dir = tempfile::tempdir().unwrap();
    let dev = dev_state(
        dev_dir.path(),
        &dev_dir.path().join("state"),
        "/nonexistent".into(),
    )
    .await;
    let app = crate::http::router(dev.clone());
    const KILLS: &str = "/api/v1/admin/kills";
    for uri in [APPS, TOKENS] {
        let (status, _) = page(&app, "", "GET", uri, "").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri}");
    }
    let (status, body) = page(&app, "", "GET", KILLS, "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"items": [], "next_cursor": null}));
    let (status, body) = page(&app, "", "POST", &agent_uri("dev", "kill"), "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (&body["agent"], &body["by"]),
        (&json!("dev"), &json!("dev"))
    );
    let (_, kills) = page(&app, "", "GET", KILLS, "").await;
    assert_eq!(kills["items"].as_array().unwrap().len(), 1, "{kills}");
    assert_eq!(
        (&kills["items"][0]["agent"], &kills["items"][0]["kill"]),
        (&json!("dev"), &body["kill"])
    );
    let (status, _) = page(
        &app,
        "",
        "POST",
        &agent_uri("sp-000000000000000000000000", "kill"),
        "",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = page(&app, "", "POST", &agent_uri("dev", "lift"), "").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = page(&app, "", "GET", KILLS, "").await;
    assert_eq!(body, json!({"items": [], "next_cursor": null}));
}

#[tokio::test]
async fn budgets_count_sessions_and_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = stand_in(dir.path()).await;
    let mut state = limited_state(
        dir.path(),
        adapter,
        crate::config::Limits {
            calls_per_minute: 1000,
            sessions: 2,
            jobs: 3,
            ..crate::config::Limits::default()
        },
    )
    .await;
    let agent = TestAgent::dev(&mut state);
    let app = crate::http::router(state.clone());
    let open = |key: &str| {
        let state = state.clone();
        let args = json!({"target": "dev-ssh", "open_key": key});
        async move { call(&state, Principal::Dev, "session_open", args).await }
    };
    let (limits, agents) = (state.limits.clone(), state.agents.clone());

    // Sessions: two open; a third is refused, a reuse by open_key isn't.
    let (a, error) = open("a").await;
    assert!(!error, "{a}");
    assert!(!open("b").await.1);
    assert_eq!(limits.sessions(&agents, "dev"), 2);
    let (sc, error) = open("c").await;
    assert!(error);
    assert_eq!(
        keys(&sc),
        ["code", "message", "retryable", "retry_after", "limit"]
    );
    assert_eq!(
        (
            sc["code"].clone(),
            sc["retryable"].clone(),
            sc["retry_after"].clone(),
            sc["limit"].clone()
        ),
        (
            json!("rate_limited"),
            json!(true),
            json!(5),
            json!("sessions")
        )
    );
    assert_eq!(
        sc["message"],
        "agent dev has 2 open sessions, its limit ([limits] sessions): close one with \
         session_close, or retry after 5 s"
    );
    let (again, error) = open("a").await;
    assert!(!error && again["handle"] == a["handle"], "{again}");
    // REST's shape: 429, Retry-After, and the envelope's three members.
    let uri = "/api/v1/sessions";
    let mut request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("host", DEV_HOST);
    for (name, value) in agent.headers("POST", DEV_HOST, uri) {
        request = request.header(name, value);
    }
    let response = app
        .clone()
        .oneshot(
            request
                .header("content-type", "application/json")
                .body(Body::from(json!({"target": "dev-ssh"}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(response.headers()["retry-after"], "5");
    let body: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(keys(&body["error"]), ["code", "message", "retryable"]);
    assert_eq!(body["error"]["code"], "rate_limited");
    // An open in progress holds a place; a close frees one.
    let (b, _) = agents
        .list(&Principal::Dev, "")
        .into_iter()
        .partition::<Vec<_>, _>(|s| s.open_key.as_deref() == Some("b"));
    assert!(agents.close(&Principal::Dev, "", &b[0].handle, None));
    assert_eq!(limits.sessions(&agents, "dev"), 1);
    let place = limits.open(&agents, "dev").unwrap();
    assert_eq!(limits.sessions(&agents, "dev"), 2);
    assert!(limits.open(&agents, "dev").is_err());
    drop(place);
    // Concurrent opens are held to the budget: one place left, four opens.
    let opens: Vec<_> = (0..4)
        .map(|i| tokio::spawn(open(&format!("t{i}"))))
        .collect();
    let mut codes = Vec::new();
    for o in opens {
        let (sc, error) = o.await.unwrap();
        codes.push(if error {
            sc["code"].as_str().unwrap().to_owned()
        } else {
            "ok".into()
        });
    }
    codes.sort();
    assert_eq!(
        codes,
        ["ok", "rate_limited", "rate_limited", "rate_limited"]
    );
    assert_eq!(limits.sessions(&agents, "dev"), 2);

    // Jobs: what the adapters report, plus the runs in progress.
    let sessions = agents.list(&Principal::Dev, "");
    sessions[0].set_running_for_test(1);
    assert_eq!(limits.jobs(&agents, "dev"), 1);
    // Concurrent runs, on lanes of their own, which the stand-in holds: two places left.
    let runs: Vec<_> = (0..4)
        .map(|i| {
            let state = state.clone();
            let handle = sessions[0].handle.clone();
            tokio::spawn(async move {
                call(
                    &state,
                    Principal::Dev,
                    "shell_run",
                    json!({"handle": handle, "cmd": "sleep 9", "run_id": format!("lane{i}")}),
                )
                .await
            })
        })
        .collect();
    until("two runs held, two refused", async || {
        runs.iter().filter(|r| r.is_finished()).count() == 2
    })
    .await;
    assert_eq!(limits.jobs(&agents, "dev"), 3);
    let (sc, error) = call(
        &state,
        Principal::Dev,
        "shell_run",
        json!({"handle": sessions[0].handle, "cmd": "true", "run_id": "lane9"}),
    )
    .await;
    assert!(error && sc["limit"] == "jobs", "{sc}");
    assert_eq!(
        sc["message"],
        "agent dev has 3 running or queued jobs, its limit ([limits] jobs): wait for one to end, \
         or retry after 5 s"
    );
    // A session's end drops its jobs from the count, and its runs in progress end.
    for s in &sessions {
        agents.close(&Principal::Dev, "", &s.handle, None);
    }
    for r in runs {
        let (sc, error) = r.await.unwrap();
        assert!(error, "{sc}");
    }
    until("the places freed", async || {
        limits.jobs(&agents, "dev") == 0
    })
    .await;
    assert_eq!(limits.sessions(&agents, "dev"), 0);
}

/// The outage model: the node's view of the kill log is as old as the kill lane's last reading
/// of it. While the lane reads, the view stays fresh; a store whose kill log can't be read ages it
/// (which is what fences the node at T), and a reading that succeeds again makes it fresh, with
/// the log read to its end.
#[tokio::test]
async fn an_unreadable_kill_log_ages_the_node_s_view() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = stand_in(dir.path()).await;
    let state = dev_state(dir.path(), &dir.path().join("state"), adapter).await;
    assert!(state.node.status().is_none(), "no view before the start");
    crate::node::start(&state).await;
    tokio::spawn(crate::kills::poll(state.clone()));
    let stale = || state.node.status().unwrap().stale;
    let until = |what: &'static str, done: Box<dyn Fn() -> bool>| async move {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(
                std::time::Instant::now() < deadline,
                "{what}: not within 10 s"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    // Read every 100 ms: fresh.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(stale() < Duration::from_millis(350), "{:?}", stale());
    assert_eq!(state.node.fenced(), None);

    // The kill log goes: no reading succeeds, and the view ages for as long as that lasts.
    state
        .db
        .run(|s| s.execute_batch("ALTER TABLE kills RENAME TO kills_gone"))
        .await
        .unwrap();
    let node = state.node.clone();
    until(
        "the view ages",
        Box::new(move || node.status().unwrap().stale >= Duration::from_millis(600)),
    )
    .await;
    assert!(!state.node.status().unwrap().fenced, "T is five minutes");

    // It is back, with a kill written meanwhile: fresh again, and read to the log's end.
    state
        .db
        .run(|s| {
            s.execute_batch("ALTER TABLE kills_gone RENAME TO kills")?;
            s.kill("sp-0123456789abcdef01234567", "cli:1000", "", now())?;
            Ok(())
        })
        .await
        .unwrap();
    let node = state.node.clone();
    until(
        "the view is fresh again",
        Box::new(move || {
            let s = node.status().unwrap();
            s.stale < Duration::from_millis(350) && s.applied == 1
        }),
    )
    .await;
    state.shutdown.cancel();
}

/// A SQLite store that no connection commits to is looked at ten times a second (its change
/// counter) and read once: the node's view stays as fresh as the looks, and a row the CLI writes
/// (another connection's commit, as another process's is) is read at the next look, within
/// what a reading every 100 ms gave.
#[tokio::test]
async fn a_still_store_is_looked_at_and_seldom_read() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = stand_in(dir.path()).await;
    let state = dev_state(dir.path(), &dir.path().join("state"), adapter).await;
    crate::node::start(&state).await;
    tokio::spawn(crate::kills::poll(state.clone()));
    let stale = || state.node.status().unwrap().stale;
    // The first look reads.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let calls = state.db.calls();
    // Six looks or so, and nothing written: at most the one reading a second is due.
    tokio::time::sleep(Duration::from_millis(600)).await;
    let read = state.db.calls() - calls;
    assert!(stale() < Duration::from_millis(350), "{:?}", stale());
    if state.db.watch().await.is_some() {
        assert!(read <= 1, "{read} store calls over 600 ms of a still store");
        // Still read every second, which is what proves the store readable.
        let calls = state.db.calls();
        tokio::time::sleep(Duration::from_millis(2500)).await;
        let read = state.db.calls() - calls;
        assert!(
            (2..=4).contains(&read),
            "{read} store calls over 2.5 s of a still store"
        );
        assert!(stale() < Duration::from_millis(350), "{:?}", stale());
    } else {
        // A store elsewhere (these tests on Postgres) shows nothing without a read: every look
        // reads it.
        assert!(read >= 4, "{read} store calls over 600 ms");
    }

    // The CLI's kill, through a connection of its own: the counter moves, and the next look
    // reads it.
    const AGENT: &str = "sp-0123456789abcdef0123456b";
    let written = std::time::Instant::now();
    salsa_control::Store::open(&state.config.state_dir)
        .unwrap()
        .kill(AGENT, "cli:1000", "", now())
        .unwrap();
    until("the CLI's kill is in force", async || {
        state.kills.in_force(AGENT).is_some()
    })
    .await;
    // Looked at every 100 ms, as it was read: a look, a reading and this test's own 20 ms steps,
    // far under the second a store left unread would take.
    assert!(
        written.elapsed() < Duration::from_millis(400),
        "{:?}",
        written.elapsed()
    );
    state.shutdown.cancel();
}

/// A cluster's kill: another node can apply a CLI's row and record its
/// `done_at` before this node's poll reads it. This node lands it all the same (its calls are
/// refused, its sessions end), and a lift so applied lifts it here too.
#[tokio::test]
async fn a_row_another_node_applied_first_is_applied_here_too() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = stand_in(dir.path()).await;
    let state = dev_state(dir.path(), &dir.path().join("state"), adapter).await;
    tokio::spawn(crate::kills::poll(state.clone()));
    const AGENT: &str = "sp-0123456789abcdef0123456a";
    // The row and its done_at in one store call: the poll can't read it undone.
    state
        .db
        .run(|s| {
            let Killed::New(row) = s.kill(AGENT, "cli:1000", "on node 1", now())? else {
                panic!("a new kill");
            };
            assert!(s.kill_done(row.seq, now(), Some(&Outcome::default()))?);
            Ok(())
        })
        .await
        .unwrap();
    until("the kill node 1 applied, here", async || {
        state.kills.in_force(AGENT).is_some()
    })
    .await;
    let refused = state.kills.refusal(AGENT).unwrap();
    assert_eq!(refused.code.as_str(), "agent_killed");
    state
        .db
        .run(|s| {
            let Lifted::Lifted { lift, .. } = s.lift(AGENT, "cli:1000", None, now())? else {
                panic!("a lift");
            };
            assert!(s.kill_done(lift.seq, now(), None)?);
            Ok(())
        })
        .await
        .unwrap();
    until("the lift node 1 applied, here", async || {
        state.kills.in_force(AGENT).is_none()
    })
    .await;
    state.shutdown.cancel();
}

/// A kill node 1 applied, its row with its `done_at`, which this node hasn't read: its poll isn't
/// running.
async fn killed_on_node_1(state: &AppState) {
    state
        .db
        .run(|s| {
            let Killed::New(row) = s.kill("dev", "cli:1000", "", now())? else {
                panic!("a new kill");
            };
            assert!(s.kill_done(row.seq, now(), Some(&Outcome::default()))?);
            Ok(())
        })
        .await
        .unwrap();
}

/// node 1 enforces a kill, and stops dev's job on node 2's session,
/// before node 2's poll has read the kill. The call it ends, whichever way it waited on the job,
/// is answered `agent_killed`, not with the job's end by the signal, and the kill is in node 2's
/// memory at once. A job that ended by a signal while dev isn't killed is answered as it ended.
#[tokio::test]
async fn a_job_another_nodes_kill_stopped_answers_agent_killed() {
    // The call, and which of the stand-in's answers to it are a stopped job's.
    let cases: [(&str, &str); 4] = [
        // shell_run, waiting on its job: the cluster's case.
        ("mcp shell_run, waiting", "write"),
        ("mcp shell_run, the run itself", "run write"),
        ("mcp shell_write", "write"),
        ("rest write", "write"),
    ];
    for (case, stopped) in cases {
        let dir = tempfile::tempdir().unwrap();
        let adapter = stand_in(dir.path()).await;
        let mut state = dev_state(dir.path(), &dir.path().join("state"), adapter).await;
        let agent = TestAgent::dev(&mut state);
        let app = crate::http::router(state.clone());
        let (session, _) = state
            .agents
            .open(
                &Principal::Dev,
                "",
                &target("dev-ssh"),
                None,
                Duration::from_secs(600),
                None,
                None,
            )
            .await
            .unwrap();
        let handle = session.handle.clone();
        record(&state, J1, "dev-ssh", "dev");
        std::fs::write(dir.path().join("stopped"), stopped).unwrap();
        let run = |call_id: &str| {
            call(
                &state,
                Principal::Dev,
                "shell_run",
                json!({"handle": handle, "cmd": "sleep 30", "yield_ms": 5000, "call_id": call_id}),
            )
        };
        if case == "mcp shell_run, waiting" {
            let (sc, error) = run("c1").await;
            assert!(!error && sc["exit_code"] == 143, "{case}, not killed: {sc}");
        }
        killed_on_node_1(&state).await;
        assert!(state.kills.in_force("dev").is_none(), "{case}");
        let (code, answer) = match case {
            "rest write" => {
                let path = format!("/sessions/{handle}/jobs/{J1}");
                let (status, body) = rest(&app, &agent, "POST", &path).await;
                (status.as_u16(), body)
            }
            "mcp shell_write" => {
                let (sc, error) = call(
                    &state,
                    Principal::Dev,
                    "shell_write",
                    json!({"handle": handle, "job": J1, "chars": "x"}),
                )
                .await;
                (u16::from(error), sc)
            }
            _ => {
                let (sc, error) = run("c2").await;
                (u16::from(error), sc)
            }
        };
        let refused = answer["code"] == "agent_killed" || answer["error"]["code"] == "agent_killed";
        assert!(
            refused && code != 0 && code != 200,
            "{case}: {code} {answer}"
        );
        assert!(state.kills.in_force("dev").is_some(), "{case}");
        state.shutdown.cancel();
    }
}

/// A connector token's principal of `user`'s, for in-process sessions.
fn connector(token: &str, user: &str) -> Principal {
    Principal::Connector(Box::new(salsa_control::ConnectorPrincipal::new(
        salsa_control::oauth::connector::ConnectorToken {
            id: token.into(),
            user_id: user.into(),
            name: "gate".into(),
            audience: format!("{DEV_URL}/mcp"),
            tools: vec!["shell_run".into()],
            targets: vec!["dev-ssh".into(), "q-ssh".into()],
            created_at: now(),
            expires_at: now() + 3600,
            last_used_at: None,
        },
    )))
}

/// An admin turns a person off: their connector
/// token's agent stops as a kill stops it, before the answer. Its session here stops its job and
/// ends `revoked`; the job its records name on a target where this node has no session of it (as
/// when another node holds the session, or it ended) stops through a kill session. A target that
/// can't be reached is named in the answer, as a kill's answer names it, so the admin knows to
/// stop the job there. The audit log says what stopped it, as the admin; another person's agent
/// goes on.
#[tokio::test]
async fn turning_a_person_off_stops_their_agents_jobs() {
    a_person_gone_stops_their_agents_jobs(false).await;
}

/// The same for removing the person.
#[tokio::test]
async fn removing_a_person_stops_their_agents_jobs() {
    a_person_gone_stops_their_agents_jobs(true).await;
}

async fn a_person_gone_stops_their_agents_jobs(remove: bool) {
    let dir = tempfile::tempdir().unwrap();
    let adapter = stand_in(dir.path()).await;
    let state = dev_state(dir.path(), &dir.path().join("state"), adapter).await;
    let app = crate::http::router(state.clone());
    let (alice, _) = user(&state, "alice");
    let (bob, _) = user(&state, "bob");
    let hers = connector("ct-0000000000000000000000c1", &alice);
    let his = connector("ct-0000000000000000000000c2", &bob);
    let open = |principal: &Principal| {
        let (state, principal) = (state.clone(), principal.clone());
        async move {
            state
                .agents
                .open(
                    &principal,
                    "",
                    &target("dev-ssh"),
                    None,
                    Duration::from_secs(600),
                    None,
                    None,
                )
                .await
                .unwrap()
                .0
        }
    };
    let session = open(&hers).await;
    let other = open(&his).await;
    // Her job on dev-ssh, where her session is; one on q-ssh, where this node has none; one on a
    // target no longer in the inventory, which no kill session reaches; bob's.
    const J3: &str = "j-0000000000000000000000b3";
    const J4: &str = "j-0000000000000000000000b4";
    record(&state, J1, "dev-ssh", hers.id());
    record(&state, J2, "q-ssh", hers.id());
    record(&state, J3, "q-ssh", his.id());
    record(&state, J4, "gone-ssh", hers.id());

    let uri = format!("/api/v1/admin/users/{alice}");
    let t0 = tokio::time::Instant::now();
    let answer = if remove {
        let (status, body) = page_with(&app, "", "DELETE", &uri, "", &[("if-match", "*")]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(keys(&body), ["unreached"]);
        body
    } else {
        let body = json!({"roles": [], "disabled": true}).to_string();
        let (status, body) = page_with(&app, "", "PUT", &uri, &body, &[("if-match", "*")]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["settings"]["disabled"], true);
        body
    };
    // What couldn't be stopped is said, as a kill's answer says it.
    assert_eq!(answer["unreached"], json!(["gone-ssh"]), "{answer}");
    assert!(t0.elapsed() < Duration::from_secs(crate::kills::KILL_TARGET_TIMEOUT_S));
    // Stopped before the answer: her session's adapter stopped J1, a kill session J2.
    let lines = log(dir.path());
    assert!(lines.contains(&format!("kill {J1}")), "{lines:?}");
    assert!(lines.contains(&format!("kill {J2}")), "{lines:?}");
    assert!(!lines.iter().any(|l| l.contains(J3)), "{lines:?}");
    assert!(state.agents.list(&hers, "").is_empty());
    assert!(state.agents.get(&his, "", &other.handle).is_some());
    let reasons = closed(&state).await;
    assert_eq!(reasons, [(session.session_id(), "revoked".to_owned())]);
    // What stopped it, as dev, the admin here; no kill is left in force.
    let because = if remove {
        "user.removed"
    } else {
        "user.disabled"
    };
    let stopped: Vec<_> = state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "agent.stopped")
        .map(|e| (e.actor, e.subject, e.detail))
        .collect();
    assert_eq!(
        stopped,
        [(
            "dev".to_owned(),
            hers.id().to_owned(),
            json!({"because": because, "sessions": 1, "jobs": 2, "unreached": ["gone-ssh"]})
        )]
    );
    assert!(state.kills.in_force(hers.id()).is_none());
}
