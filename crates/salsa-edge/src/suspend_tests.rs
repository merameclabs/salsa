//! Idle suspend and resume, against stand-ins for the adapter and the
//! display processes that answer by themselves: the adapter answers its open with `Opened` (a
//! desktop's with one display frame too) and each job with an exited job; `salsa frame` answers
//! each display batch with `Done` and each `Observe` with a small observation; `salsa encode`
//! only listens. Each logs what it gets, and files in the test's directory steer them: `refuse`
//! makes the adapter answer its open `Failed` with the code the file names, and `linger` makes it
//! stay 30 s after `Shutdown`, as one whose recording ends on a busy disk. Two drop its target's
//! connection, as an adapter whose SSH or VNC connection closed says (`Failed` `target_closed`,
//! then it exits): `drop-PID`, taken by the adapter PID within 50 ms (with the code it names, if
//! any), and `drop-on-job`, which makes each adapter do so in place of answering a job.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use salsa_control::Principal;
use salsa_ipc::frame::{FromFrame, Image, Observation, ToFrame};
use salsa_ipc::{DisplayOut, FailCode, FromAdapter, JobResult, JobStatus, ToAdapter};
use salsa_proto::display::{CODEC_ZSTD_RAW, Codec, DisplayMessage, EpochReason};
use serde_json::{Value, json};

use crate::AppState;
use crate::lease::tests::{call, line, ok, refused};

/// The datagram that carries `message`, as a process sends it.
async fn datagram<M: salsa_ipc::Message>(message: &M) -> Vec<u8> {
    let (ours, theirs) = salsa_ipc::IpcSocket::pair().unwrap();
    let theirs = salsa_ipc::IpcSocket::from_owned(theirs).unwrap();
    theirs.send(message).await.unwrap();
    let mut buf = vec![0u8; 65536];
    let n = ours.recv_datagram(&mut buf).await.unwrap();
    buf.truncate(n);
    buf
}

/// A desktop's opening and its first frame.
fn first_frame() -> Vec<DisplayOut> {
    [
        DisplayMessage::Epoch {
            epoch: 1,
            reason: EpochReason::Start,
        },
        DisplayMessage::CreateSurface {
            surface: 1,
            width: 1024,
            height: 768,
        },
        DisplayMessage::FrameBegin { frame: 1 },
        DisplayMessage::Codec(Codec {
            surface: 1,
            codec: CODEC_ZSTD_RAW,
            x: 0,
            y: 0,
            width: 1,
            height: 1,
            payload: vec![1; 3],
        }),
        DisplayMessage::FrameEnd { frame: 1 },
    ]
    .iter()
    .map(|m| DisplayOut {
        channel: 16,
        message: m.encode(),
    })
    .collect()
}

/// The stand-ins' program, in `dir`.
async fn stand_ins(dir: &Path) -> PathBuf {
    let python = salsa_devkit::testenv::which("python3").expect("python3 is in the dev shell");
    let tag = |d: Vec<u8>| d[1];
    let open_vnc = tag(datagram(&ToAdapter::OpenVnc {
        websocket: None,
        target: salsa_ipc::VncTarget {
            host: String::new(),
            port: 0,
            user: String::new(),
            cert: None,
        },
        viewer_id: String::new(),
        password: None,
        recording: None,
        agent: true,
        clipboard: salsa_ipc::ClipboardPolicy::default(),
    })
    .await);
    let job = tag(datagram(&ToAdapter::Job {
        id: 0,
        request: salsa_ipc::JobRequest::Run {
            job: salsa_ipc::new_job_id(),
            run: salsa_ipc::RunJob {
                cmd: String::new(),
                workdir: None,
                env: Vec::new(),
                login: false,
                shell: None,
                stdin: false,
                yield_ms: 0,
                timeout_ms: None,
                max_output_tokens: 0,
                tty: None,
                view: salsa_ipc::JobView::Stream,
                sudo: None,
            },
        },
    })
    .await);
    let pointer = tag(datagram(&ToAdapter::Pointer(salsa_ipc::PointerInput {
        x: 0,
        y: 0,
        buttons: 0,
        wheel: None,
        relative: None,
    }))
    .await);
    let shutdown = tag(datagram(&ToAdapter::Shutdown).await);
    let opened = datagram(&FromAdapter::Opened).await;
    let shown = datagram(&FromAdapter::Display(first_frame())).await;
    let mut failed = String::new();
    for (name, code) in [
        ("target_unavailable", FailCode::TargetUnreachable),
        ("auth_failed", FailCode::AuthFailed),
        ("host_key_mismatch", FailCode::CertificateMismatch),
        ("target_denied", FailCode::TargetDenied),
        ("target_closed", FailCode::TargetClosed),
        ("signed_in_elsewhere", FailCode::SignedInElsewhere),
    ] {
        let d = datagram(&FromAdapter::Failed {
            code,
            message: format!("refused: {name}"),
        })
        .await;
        failed.push_str(&format!("{name:?}: {:?}, ", salsa_ipc::hex(&d)));
    }
    // A job's reply: its prefix, its id, then the exited job.
    let reply = datagram(&FromAdapter::Job {
        id: 0,
        reply: Ok(JobResult {
            job: "j-000000000000000000000000".into(),
            status: JobStatus::Exited,
            exit_code: Some(0),
            timed_out: false,
            offset: 0,
            next_offset: 3,
            head: "ran".into(),
            tail: String::new(),
            omitted: None,
            screen: None,
            withheld: Vec::new(),
        }),
    })
    .await;
    assert_eq!(reply[2], 0, "the id follows the tag");
    let to_display = tag(datagram(&ToFrame::Display(vec![vec![0]])).await);
    let observe = tag(
        datagram(&ToFrame::Observe(salsa_ipc::frame::ObserveRequest {
            id: 0,
            region: None,
            box_width: 1,
            box_height: 1,
            cursor: None,
            max_bytes: 1,
            unless_frame: None,
            blank: Vec::new(),
            inks: Vec::new(),
        }))
        .await,
    );
    let done_of = |frame| FromFrame::Done {
        frame,
        width: 1024,
        height: 768,
        changed: Vec::new(),
        refining: 0,
        blank: false,
    };
    let (zero, one) = (datagram(&done_of(0)).await, datagram(&done_of(1)).await);
    let at = (0..zero.len())
        .find(|&i| zero[i] != one[i])
        .expect("the frame's byte");
    let (done, done_rest) = (&zero[..at], &zero[at + 1..]);
    let observation = datagram(&FromFrame::Observation(Observation {
        id: 0,
        frame: 0,
        width: 1024,
        height: 768,
        region: None,
        age_ms: 0,
        image: Some(Image {
            width: 1024,
            height: 768,
            format: salsa_ipc::frame::ImageFormat::Png,
            data: b"\x89PNG".to_vec(),
        }),
        omitted: None,
        tiles: Vec::new(),
        cells: Vec::new(),
        inks: Vec::new(),
    }))
    .await;
    assert_eq!(&observation[2..4], [0, 0]);
    let script = dir.join("stand-ins");
    std::fs::write(
        &script,
        format!(
            r#"#!{python} -I
import os, re, select, socket, sys, time
d = {dir:?}
role = sys.argv[1]
version = {{"adapter": {adapter}, "frame": {frame}, "encode": {encode}}}[role]
at = lambda name: os.path.join(d, name)
ipc = socket.socket(fileno=3)
open(at(role + ".pids"), "a").write(str(os.getpid()) + "\n")
ipc.send(bytes([0, version]))
failed = {{{failed}}}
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
opened, frame, hello = False, 0, True
def lost(why):
    ipc.send(bytes.fromhex(failed[why or "target_closed"]))
    sys.exit(0)
while True:
    if not select.select([ipc], [], [], 0.05)[0]:
        if role == "adapter" and opened and os.path.exists(at("drop-%d" % os.getpid())):
            why = open(at("drop-%d" % os.getpid())).read()
            os.remove(at("drop-%d" % os.getpid()))
            lost(why)
        continue
    dg = ipc.recv(65536)
    if not dg:
        break
    with open(at(role + "-received.log"), "a") as f:
        f.write(dg.hex() + "\n")
    if hello:
        hello = False
        continue
    if role == "adapter":
        if not opened:
            opened = True
            if os.path.exists(at("refuse")):
                ipc.send(bytes.fromhex(failed[open(at("refuse")).read().strip()]))
                continue
            ipc.send(bytes.fromhex("{opened}"))
            if dg[1] == {open_vnc}:
                ipc.send(bytes.fromhex("{shown}"))
        elif dg[:2] == bytes([0, {job}]):
            if os.path.exists(at("drop-on-job")):
                lost("")
            i, _ = varint(dg, 2)
            # A run carries its job's id, which the edge made; a write names its job.
            named = re.search(rb"j-[0-9a-f]{{24}}", dg)
            job = named.group(0) if named else ("j-" + os.urandom(12).hex()).encode()
            rest = "{reply_rest}".replace("{job_hex}", job.hex())
            ipc.send(bytes.fromhex("{reply_head}") + enc(i) + bytes.fromhex(rest))
        elif dg[:2] == bytes([0, {pointer}]):
            open(at("pointer"), "a").write("1\n")
        elif dg[:2] == bytes([0, {shutdown}]):
            if os.path.exists(at("linger")):
                time.sleep(30)
            break
    elif role == "frame":
        if dg[:2] == bytes([0, {to_display}]):
            frame += 1
            ipc.send(bytes.fromhex("{done}") + enc(frame) + bytes.fromhex("{done_rest}"))
        elif dg[:2] == bytes([0, {observe}]):
            i, _ = varint(dg, 2)
            ipc.send(bytes.fromhex("{obs_head}") + enc(i) + enc(frame) + bytes.fromhex("{obs_rest}"))
"#,
            python = python.display(),
            dir = dir.display().to_string(),
            adapter = salsa_ipc::IPC_VERSION,
            frame = salsa_ipc::frame::FRAME_IPC_VERSION,
            encode = salsa_ipc::encode::ENCODE_IPC_VERSION,
            opened = salsa_ipc::hex(&opened),
            shown = salsa_ipc::hex(&shown),
            reply_head = salsa_ipc::hex(&reply[..2]),
            reply_rest = salsa_ipc::hex(&reply[3..]),
            job_hex = salsa_ipc::hex(b"j-000000000000000000000000"),
            done = salsa_ipc::hex(done),
            done_rest = salsa_ipc::hex(done_rest),
            obs_head = salsa_ipc::hex(&observation[..2]),
            obs_rest = salsa_ipc::hex(&observation[4..]),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

/// `--dev` with `dev-ssh` and the desktops `desk` and `desk2`, on the stand-ins.
async fn state(dir: &Path) -> AppState {
    let pin = format!("SHA256:{}", "A".repeat(43));
    let config = crate::EdgeConfig {
        web_root: Some(dir.to_path_buf()),
        state_dir: dir.join("state"),
        targets: crate::config::Config::parse(
            &format!(
                "[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = 22\n\
                 user = \"u\"\nhost_key_sha256 = \"{pin}\"\n\
                 [[target]]\nname = \"desk\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\nport = 5999\n\
                 [[target]]\nname = \"desk2\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\nport = 5998\n"
            ),
            dir,
        )
        .unwrap(),
        dev: true,
        ..crate::EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process(stand_ins(dir).await).await;
    crate::test_state(config, supervisor).await
}

/// Waits up to 10 s for `f`.
async fn until(what: &str, f: impl Fn() -> bool) {
    let start = std::time::Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(10), "never: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn pids(dir: &Path, role: &str) -> Vec<i32> {
    std::fs::read_to_string(dir.join(format!("{role}.pids")))
        .unwrap_or_default()
        .lines()
        .map(|l| l.parse().unwrap())
        .collect()
}

fn alive(pid: i32) -> bool {
    nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok()
        && std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| !c.is_empty())
}

/// The audit's entries with `action` about the handle `handle`: their subjects, oldest first.
async fn subjects(state: &AppState, action: &str, handle: &str) -> Vec<String> {
    crate::lease::tests::entries(state, action)
        .await
        .into_iter()
        .filter(|(_, _, detail)| detail["handle"] == handle)
        .map(|(_, subject, _)| subject)
        .collect()
}

/// The reason of the audit's `session.closed` for session `sid`, once it is there.
async fn closed(state: &AppState, sid: &str) -> String {
    for _ in 0..500 {
        let found = crate::lease::tests::entries(state, "session.closed")
            .await
            .into_iter()
            .find(|(_, subject, _)| subject == sid)
            .map(|(_, _, detail)| detail["reason"].as_str().unwrap_or("").to_owned());
        if let Some(reason) = found {
            return reason;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no session.closed for {sid}");
}

/// Opens `target` with `idle_ttl_ms` over MCP: the session.
async fn open(
    state: &AppState,
    target: &str,
    key: &str,
    idle_ttl_ms: u64,
) -> Arc<crate::agent::Agent> {
    let result = call(
        state,
        "session_open",
        json!({"target": target, "open_key": key, "idle_ttl_ms": idle_ttl_ms}),
    )
    .await;
    let handle = ok(&result)["handle"].as_str().unwrap().to_owned();
    state.agents.by_handle(&handle).unwrap()
}

/// Whether a result says it resumed: `"resumed": true` last, and ` resumed=true` at its line's
/// end; or, with `false`, neither.
fn says_resumed(result: &Value, yes: bool) {
    let sc = ok(result).as_object().unwrap();
    if yes {
        assert_eq!(
            sc.keys().next_back().map(String::as_str),
            Some("resumed"),
            "{result}"
        );
        assert_eq!(sc["resumed"], true);
        assert!(line(result).ends_with(" resumed=true"), "{}", line(result));
    } else {
        assert!(!sc.contains_key("resumed"), "{result}");
        assert!(!line(result).contains("resumed"), "{}", line(result));
    }
}

fn shell(handle: &str) -> Value {
    json!({"handle": handle, "cmd": "true", "login": false})
}

/// A suspended session runs nothing: its jobs went with its adapter, which says no more of them,
/// so its owner's count of running jobs drops them.
#[tokio::test(flavor = "multi_thread")]
async fn a_suspended_session_counts_no_running_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path()).await;
    let ssh = open(&state, "dev-ssh", "k1", 1000).await;
    ssh.set_running_for_test(2);
    assert_eq!(state.agents.running("dev"), 2);
    until("the ssh session suspends", || ssh.suspended()).await;
    until("its jobs count no more", || {
        state.agents.running("dev") == 0
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_sessions_suspend_and_keep_their_handle() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let state = state(d).await;

    // An ssh session.
    let ssh = open(&state, "dev-ssh", "k1", 1000).await;
    let sid = ssh.session_id();
    let lease = ssh.lease.clone();
    let adapter = *pids(d, "adapter").last().unwrap();
    // A request for a person, declined: the page still shows it after the suspend.
    ok(&call(
        &state,
        "request_human",
        json!({"handle": ssh.handle, "kind": "login", "reason": "r", "timeout_ms": 10_000}),
    )
    .await);
    ssh.lease.op(crate::lease::Op::HandBack, "dev").await;
    let request = ssh.lease.newest_request().expect("its request").id;
    let step = ssh.mcp.step(None);
    until("the ssh session suspends", || ssh.suspended()).await;
    until("its adapter stops", || !alive(adapter)).await;
    assert_eq!(closed(&state, &sid).await, "suspended");
    // No adapter has its session id: the recordings list shows that recording complete, not
    // live.
    assert!(state.agents.by_session_id(&sid).is_none());
    let kept = state
        .agents
        .by_handle(&ssh.handle)
        .expect("its handle stays");
    assert!(Arc::ptr_eq(&kept, &ssh));
    assert!(Arc::ptr_eq(&kept.lease, &lease), "its lease stays");
    assert_eq!(kept.mcp.step(None), step, "its steps stay");
    assert_eq!(
        kept.lease.newest_request().map(|r| r.id),
        Some(request),
        "its request stays"
    );
    // Its place in [limits] sessions stays.
    assert_eq!(state.agents.count("dev"), 1);

    // A desktop: its processes stop and its frame-budget place goes.
    let budget = |state: &AppState| state.budget.json()["desktops"]["used"].clone();
    let before = budget(&state);
    let desk = open(&state, "desk", "k2", 1000).await;
    let dsid = desk.session_id();
    assert_ne!(budget(&state), before, "the open took a place");
    let (adapter, frame) = (
        *pids(d, "adapter").last().unwrap(),
        *pids(d, "frame").last().unwrap(),
    );
    until("the desktop suspends", || desk.suspended()).await;
    until("its processes stop", || !alive(adapter) && !alive(frame)).await;
    assert_eq!(closed(&state, &dsid).await, "suspended");
    assert!(state.agents.by_session_id(&dsid).is_none());
    until("its place goes", || budget(&state) == before).await;
    assert!(state.agents.by_handle(&desk.handle).is_some());
    assert_eq!(state.agents.count("dev"), 2);
    // GET /sessions lists both, as before.
    let listed = state.agents.list(&Principal::Dev, "");
    assert_eq!(listed.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_call_resumes_and_says_so_once() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let state = state(d).await;
    let ssh = open(&state, "dev-ssh", "k1", 1000).await;
    let h = ssh.handle.clone();
    let first = ssh.session_id();
    until("it suspends", || ssh.suspended()).await;

    // shell_run resumes it: resumed once, a new session id, session.opened with the handle.
    let result = call(&state, "shell_run", shell(&h)).await;
    says_resumed(&result, true);
    assert_eq!(ok(&result)["head"], "ran");
    assert!(!ssh.suspended());
    let second = ssh.session_id();
    assert_ne!(second, first);
    // The new connection's session id is live; the old one's isn't.
    assert!(state.agents.by_session_id(&second).is_some());
    assert!(state.agents.by_session_id(&first).is_none());
    assert_eq!(
        subjects(&state, "session.opened", &h).await,
        [first.clone(), second.clone()]
    );
    says_resumed(&call(&state, "shell_run", shell(&h)).await, false);

    // Other tools resume it too: wait_event, and the open's reuse.
    for (tool, args) in [
        ("wait_event", json!({"handle": h, "timeout_ms": 0})),
        (
            "session_open",
            json!({"target": "dev-ssh", "open_key": "k1", "idle_ttl_ms": 1000}),
        ),
    ] {
        until("it suspends again", || ssh.suspended()).await;
        let before = subjects(&state, "session.opened", &h).await.len();
        let result = call(&state, tool, args).await;
        assert!(!ssh.suspended(), "{tool} didn't resume it");
        assert_eq!(
            subjects(&state, "session.opened", &h).await.len(),
            before + 1,
            "{tool}"
        );
        // A tool whose call fails at the stand-in still resumed; a success says it.
        if result["isError"] == false {
            says_resumed(&result, true);
        }
        let _ = ssh.take_resumed();
    }

    // Concurrent calls share one resume, and one result says it.
    until("it suspends again", || ssh.suspended()).await;
    let before = subjects(&state, "session.opened", &h).await.len();
    let (a, b, c) = tokio::join!(
        call(&state, "shell_run", shell(&h)),
        call(&state, "shell_run", shell(&h)),
        call(&state, "shell_run", shell(&h)),
    );
    let said = [&a, &b, &c]
        .iter()
        .filter(|r| ok(r).get("resumed").is_some())
        .count();
    assert_eq!(said, 1, "{a}\n{b}\n{c}");
    assert_eq!(
        subjects(&state, "session.opened", &h).await.len(),
        before + 1
    );

    // session_close doesn't resume it: it ends it, with no new connection.
    until("it suspends again", || ssh.suspended()).await;
    let before = subjects(&state, "session.opened", &h).await.len();
    let adapters = pids(d, "adapter").len();
    ok(&call(&state, "session_close", json!({"handle": h})).await);
    assert!(state.agents.by_handle(&h).is_none());
    assert_eq!(subjects(&state, "session.opened", &h).await.len(), before);
    assert_eq!(pids(d, "adapter").len(), adapters);
    refused(
        &call(&state, "shell_run", shell(&h)).await,
        "session_expired",
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_act_from_before_a_resume_is_stale() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let state = state(d).await;
    let result = call(
        &state,
        "session_open",
        json!({"target": "desk", "open_key": "k1", "idle_ttl_ms": 1000}),
    )
    .await;
    let step = ok(&result)["step"].as_str().unwrap().to_owned();
    let h = ok(&result)["handle"].as_str().unwrap().to_owned();
    let desk = state.agents.by_handle(&h).unwrap();
    until("it suspends", || desk.suspended()).await;
    let act = json!({"handle": h, "step": step, "actions": [{"type": "click", "x": 10, "y": 10}], "return": "none"});
    let result = call(&state, "act", act.clone()).await;
    let sc = refused(&result, "stale_observation");
    assert_eq!(
        sc["message"],
        format!("session {h} resumed since that observation: observe, then act")
    );
    // It resumed, and nothing reached the desktop.
    assert!(!desk.suspended());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !d.join("pointer").exists(),
        "the stale act reached the desktop"
    );
    // The next success says resumed; an act on a fresh observation isn't stale.
    let seen = call(&state, "observe", json!({"handle": h})).await;
    says_resumed(&seen, true);
    let step = ok(&seen)["step"].as_str().unwrap().to_owned();
    let act = json!({"handle": h, "step": step, "actions": [{"type": "wait", "ms": 0}], "return": "none"});
    ok(&call(&state, "act", act).await);
}

/// A played hub with an attached watcher, which `lease` counts until the returned task is
/// aborted (the hub then ends, and its watcher with it).
fn watcher(lease: &crate::lease::Lease) -> tokio::task::JoinHandle<()> {
    let (hub, mut rx) = crate::hub::Hub::played("dev", false);
    lease.add_hub(hub);
    tokio::spawn(async move {
        while let Some(cmd) = rx.recv().await {
            if let crate::hub::Cmd::Attached { reply } = cmd {
                let _ = reply.send(true);
            }
        }
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn watchers_keep_a_session_from_suspending() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let state = state(d).await;
    // A desktop with a page's watcher, then a live view's, on its own hub: the real hub counts
    // attached connections; the played ones here stand for them.
    let desk = open(&state, "desk", "k1", 1000).await;
    let page = watcher(&desk.lease);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(!desk.suspended(), "a watched desktop suspended");
    page.abort();
    let live = watcher(&desk.lease);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(!desk.suspended(), "a desktop with a live view suspended");
    live.abort();
    until("it suspends once its watchers left", || desk.suspended()).await;

    // An ssh session whose tty job is watched.
    let ssh = open(&state, "dev-ssh", "k2", 1000).await;
    let job = watcher(&ssh.lease);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(
        !ssh.suspended(),
        "a session with a watched tty job suspended"
    );
    job.abort();
    until("it suspends once the job's watcher left", || {
        ssh.suspended()
    })
    .await;
}

/// What `GET /me/agent-sessions` says of the session `handle`: why it is suspended, its SESSION's
/// `suspended_reason`, `None` while `suspended` is false.
async fn listed_suspended(state: &AppState, handle: &str) -> Option<String> {
    let uri: axum::http::Uri = "/api/v1/me/agent-sessions".parse().unwrap();
    let answer = crate::me_approvals_api::sessions(state, &Principal::Dev, &uri)
        .await
        .unwrap();
    let body = axum::body::to_bytes(answer.into_body(), usize::MAX)
        .await
        .unwrap();
    let list: Value = serde_json::from_slice(&body).unwrap();
    let session = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["handle"] == handle)
        .unwrap_or_else(|| panic!("{handle} isn't listed: {list}"));
    let reason = session["suspended_reason"].as_str().map(str::to_owned);
    assert_eq!(session["suspended"], json!(reason.is_some()), "{session}");
    assert!(
        session["suspended_reason"].is_null() || reason.is_some(),
        "{session}"
    );
    reason
}

#[tokio::test(flavor = "multi_thread")]
async fn a_persons_join_resumes_a_suspended_session() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let state = state(d).await;
    let (logs, _guard) = crate::testlog::Logs::capture();

    // A desktop: the Join resumes it, with a new session id, and joins its new hub.
    let desk = open(&state, "desk", "k1", 1000).await;
    let first = desk.session_id();
    assert_eq!(listed_suspended(&state, &desk.handle).await, None);
    until("it suspends", || desk.suspended()).await;
    // SESSION says so, for the Inbox's row.
    assert_eq!(
        listed_suspended(&state, &desk.handle).await.as_deref(),
        Some("idle")
    );
    let hub = crate::watch::join_hub(&state, &Principal::Dev, &desk.handle)
        .await
        .expect("the Join's hub");
    assert!(!desk.suspended());
    assert_eq!(listed_suspended(&state, &desk.handle).await, None);
    assert_ne!(desk.session_id(), first);
    assert!(!hub.is_closed());
    assert_eq!(
        subjects(&state, "session.opened", &desk.handle).await.len(),
        2
    );
    // The agent's next result says it resumed.
    says_resumed(
        &call(&state, "observe", json!({"handle": desk.handle})).await,
        true,
    );

    // A tty job of an ssh session: the Join of HANDLE/JOB resumes the session.
    let ssh = open(&state, "dev-ssh", "k2", 1000).await;
    let job = "j-000000000000000000000001";
    ssh.note_tty_job(job, "top", salsa_ipc::TtySize { cols: 80, rows: 24 });
    until("it suspends", || ssh.suspended()).await;
    assert_eq!(
        listed_suspended(&state, &ssh.handle).await.as_deref(),
        Some("idle")
    );
    let id = format!("{}/{job}", ssh.handle);
    let _ = tokio::time::timeout(
        Duration::from_secs(10),
        crate::watch::join_hub(&state, &Principal::Dev, &id),
    )
    .await;
    assert!(
        !ssh.suspended(),
        "the tty job's Join didn't resume its session"
    );
    assert_eq!(listed_suspended(&state, &ssh.handle).await, None);
    assert_eq!(
        subjects(&state, "session.opened", &ssh.handle).await.len(),
        2
    );

    // A Join whose resume fails is unknown_session, logged, and the session stays suspended.
    until("the desktop suspends again", || desk.suspended()).await;
    std::fs::write(d.join("refuse"), "target_unavailable").unwrap();
    let refused = crate::watch::join_hub(&state, &Principal::Dev, &desk.handle).await;
    assert_eq!(refused.err().as_deref(), Some("unknown_session"));
    assert!(desk.suspended());
    assert_eq!(
        listed_suspended(&state, &desk.handle).await.as_deref(),
        Some("idle")
    );
    assert!(logs.text().contains("resume failed"), "{}", logs.text());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_resume_leaves_the_session_suspended() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let state = state(d).await;
    let desk = open(&state, "desk", "k1", 1000).await;
    let h = desk.handle.clone();
    until("it suspends", || desk.suspended()).await;
    // Each code fails the call, and the session stays suspended; the next call tries again.
    for code in [
        "target_unavailable",
        "auth_failed",
        "host_key_mismatch",
        "target_denied",
    ] {
        std::fs::write(d.join("refuse"), code).unwrap();
        let tries = pids(d, "adapter").len();
        refused(&call(&state, "observe", json!({"handle": h})).await, code);
        assert!(desk.suspended(), "{code}");
        assert_eq!(pids(d, "adapter").len(), tries + 1, "{code}: no new try");
        assert!(state.agents.by_handle(&h).is_some());
    }
    // A full frame budget: rate_limited, as an open.
    std::fs::remove_file(d.join("refuse")).unwrap();
    let mut held = Vec::new();
    while let Ok(place) = state.budget.admit("dev") {
        held.push(place);
    }
    let result = call(&state, "observe", json!({"handle": h})).await;
    assert_eq!(
        refused(&result, "rate_limited")["limit"],
        "desktops",
        "{result}"
    );
    assert!(desk.suspended());
    drop(held);
    // Then it resumes.
    says_resumed(&call(&state, "observe", json!({"handle": h})).await, true);

    // Its target removed: the next call ends it, session_expired.
    until("it suspends again", || desk.suspended()).await;
    state.db.run(|s| s.remove_target("desk")).await.unwrap();
    refused(
        &call(&state, "observe", json!({"handle": h})).await,
        "session_expired",
    );
    until("it ends", || state.agents.by_handle(&h).is_none()).await;
    refused(
        &call(&state, "observe", json!({"handle": h})).await,
        "session_expired",
    );
}

/// Drops the connection of the session `agent`'s adapter, as a sandbox paused by its provider
/// does, and waits for it to suspend: its adapter gone, `session.closed` `suspended`.
async fn drop_connection(state: &AppState, dir: &Path, agent: &crate::agent::Agent) {
    drop_as(state, dir, agent, "").await;
}

/// [`drop_connection`], with the code `why`.
async fn drop_as(state: &AppState, dir: &Path, agent: &crate::agent::Agent, why: &str) {
    let sid = agent.session_id();
    let adapter = *pids(dir, "adapter").last().unwrap();
    let (new, drop) = (dir.join("drop-new"), dir.join(format!("drop-{adapter}")));
    std::fs::write(&new, why).unwrap();
    std::fs::rename(new, drop).unwrap();
    until("the session suspends", || agent.suspended()).await;
    until("its adapter is gone", || !alive(adapter)).await;
    assert_eq!(closed(state, &sid).await, "suspended");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_connection_suspends_and_the_next_call_reconnects() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let state = state(d).await;
    // Each call its own command: the same call again would be a replay of its answer.
    let n = std::sync::atomic::AtomicU32::new(0);
    let shell = |h: &str| {
        let n = n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        json!({"handle": h, "cmd": format!("true {n}"), "login": false})
    };

    // An ssh session, its idle timer far off: its target drops the connection.
    let ssh = open(&state, "dev-ssh", "k1", 600_000).await;
    let h = ssh.handle.clone();
    let first = ssh.session_id();
    drop_connection(&state, d, &ssh).await;
    // The person's list says why.
    assert_eq!(listed_suspended(&state, &h).await.as_deref(), Some("lost"));
    // It keeps its handle; the next call reconnects it and says so, as after an idle suspend.
    assert!(Arc::ptr_eq(&state.agents.by_handle(&h).unwrap(), &ssh));
    let result = call(&state, "shell_run", shell(&h)).await;
    says_resumed(&result, true);
    assert_eq!(ok(&result)["head"], "ran");
    assert!(!ssh.suspended());
    assert_eq!(listed_suspended(&state, &h).await, None);
    assert_ne!(ssh.session_id(), first);
    assert_eq!(
        subjects(&state, "session.opened", &h).await,
        [first, ssh.session_id()]
    );
    says_resumed(&call(&state, "shell_run", shell(&h)).await, false);

    // Dropped while still unreachable: each call is target_unavailable and it stays suspended,
    // until the target answers again.
    drop_connection(&state, d, &ssh).await;
    std::fs::write(d.join("refuse"), "target_unavailable").unwrap();
    for _ in 0..2 {
        refused(
            &call(&state, "shell_run", shell(&h)).await,
            "target_unavailable",
        );
        assert!(ssh.suspended());
    }
    std::fs::remove_file(d.join("refuse")).unwrap();
    says_resumed(&call(&state, "shell_run", shell(&h)).await, true);

    // Dropped during a call: that call is target_unavailable, not session_expired, and the
    // next one reconnects.
    std::fs::write(d.join("drop-on-job"), "").unwrap();
    let during = call(&state, "shell_run", shell(&h)).await;
    let sc = refused(&during, "target_unavailable");
    assert!(
        sc["message"]
            .as_str()
            .unwrap()
            .contains("next call reconnects"),
        "{during}"
    );
    until("it suspends", || ssh.suspended()).await;
    std::fs::remove_file(d.join("drop-on-job")).unwrap();
    let result = call(&state, "shell_run", shell(&h)).await;
    says_resumed(&result, true);
    assert_eq!(ok(&result)["head"], "ran");

    // A desktop: its place in the frame budget goes with the connection, and the next observe
    // reconnects it; an act from before is stale, as after an idle suspend.
    let budget = |state: &AppState| state.budget.json()["desktops"]["used"].clone();
    let before = budget(&state);
    let opened = call(
        &state,
        "session_open",
        json!({"target": "desk", "open_key": "k2", "idle_ttl_ms": 600_000}),
    )
    .await;
    let step = ok(&opened)["step"].as_str().unwrap().to_owned();
    let desk = state
        .agents
        .by_handle(ok(&opened)["handle"].as_str().unwrap())
        .unwrap();
    let dh = desk.handle.clone();
    let dfirst = desk.session_id();
    // An act waiting for its turn when the connection drops is target_unavailable, not
    // session_expired.
    let turn = desk.desk().expect("a desktop").acting().await;
    let waiting = tokio::spawn({
        let (state, act) = (
            state.clone(),
            json!({"handle": dh, "step": step, "actions": [{"type": "wait", "ms": 0}], "return": "none"}),
        );
        async move { call(&state, "act", act).await }
    });
    until("the act waits for its turn", || {
        desk.desk().is_some_and(|desk| desk.busy())
    })
    .await;
    drop_connection(&state, d, &desk).await;
    assert_eq!(listed_suspended(&state, &dh).await.as_deref(), Some("lost"));
    drop(turn);
    let waited = waiting.await.unwrap();
    let sc = refused(&waited, "target_unavailable");
    assert!(
        sc["message"]
            .as_str()
            .unwrap()
            .contains("next call reconnects"),
        "{waited}"
    );
    until("its place goes", || budget(&state) == before).await;
    let act = json!({"handle": dh, "step": step, "actions": [{"type": "click", "x": 10, "y": 10}], "return": "none"});
    refused(&call(&state, "act", act).await, "stale_observation");
    assert!(!desk.suspended());
    assert_ne!(desk.session_id(), dfirst);
    says_resumed(&call(&state, "observe", json!({"handle": dh})).await, true);
    assert_eq!(subjects(&state, "session.opened", &dh).await.len(), 2);
    assert_eq!(listed_suspended(&state, &dh).await, None);

    // One whose connection was lost, then reconnected, and that idles out says it idled: the
    // reason is its last suspend's.
    let idler = open(&state, "dev-ssh", "k3", 2000).await;
    drop_connection(&state, d, &idler).await;
    assert_eq!(
        listed_suspended(&state, &idler.handle).await.as_deref(),
        Some("lost")
    );
    says_resumed(&call(&state, "shell_run", shell(&idler.handle)).await, true);
    until("it idles out", || idler.suspended()).await;
    assert_eq!(
        listed_suspended(&state, &idler.handle).await.as_deref(),
        Some("idle")
    );
}

/// A person signs in to the account of an agent's desktop, which ends the agent's session there
/// (Windows gives an account one desktop at a time): no call of the agent's signs in again and
/// puts them out, until they hand it back.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_elsewhere_waits_for_the_person_s_hand_back() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let state = state(d).await;
    let desk = open(&state, "desk", "k1", 600_000).await;
    let h = desk.handle.clone();
    drop_as(&state, d, &desk, "signed_in_elsewhere").await;
    // It asks for a person, in the words of what happened.
    let view = desk.lease.view().json();
    assert_eq!(view["state"], "paused", "{view}");
    let request = desk.lease.open_request().unwrap().json();
    assert_eq!(request["kind"], "other", "{request}");
    let reason = request["reason"].as_str().unwrap();
    assert!(reason.contains("one desktop at a time"), "{reason}");
    let tries = pids(d, "adapter").len();
    for tool in ["observe", "act"] {
        let args = match tool {
            "act" => {
                json!({"handle": h, "actions": [{"type": "wait", "ms": 0}], "return": "none"})
            }
            _ => json!({"handle": h}),
        };
        refused(&call(&state, tool, args).await, "paused");
    }
    // Its wait for the hand-back leaves the desktop to them too.
    let waited = call(&state, "wait_event", json!({"handle": h, "timeout_ms": 0})).await;
    assert_eq!(ok(&waited)["event"], "timeout", "{waited}");
    assert!(desk.suspended());
    assert_eq!(pids(d, "adapter").len(), tries, "it signed in again");

    // Handed back, the wait signs in again and answers with the new screen.
    let waiting = tokio::spawn({
        let (state, args) = (state.clone(), json!({"handle": h, "timeout_ms": 10_000}));
        async move { call(&state, "wait_event", args).await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    desk.lease.op(crate::lease::Op::HandBack, "dev").await;
    let returned = waiting.await.unwrap();
    assert_eq!(ok(&returned)["event"], "lease_returned", "{returned}");
    assert!(ok(&returned)["observation"].is_object(), "{returned}");
    assert!(!desk.suspended());
    assert_eq!(pids(d, "adapter").len(), tries + 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_open_answers_before_its_adapter_exits() {
    // The dialer's refusal is known at once, and the answer says it then (within 1 s).
    // It doesn't wait for the adapter to exit, which ends its recording and on a busy disk took
    // seconds (the 09.dialer.policy flake); the adapter still goes, killed after KILL_AFTER.
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let state = state(d).await;
    std::fs::write(d.join("refuse"), "target_denied").unwrap();
    std::fs::write(d.join("linger"), "").unwrap();
    let result = call(
        &state,
        "session_open",
        json!({"target": "dev-ssh", "open_key": "k1"}),
    )
    .await;
    refused(&result, "target_denied");
    let adapter = *pids(d, "adapter")
        .last()
        .expect("the open started an adapter");
    assert!(alive(adapter), "the answer waited for the adapter to exit");
    assert!(state.agents.list(&Principal::Dev, "").is_empty());
    until("the lingering adapter is killed", || !alive(adapter)).await;
}

#[tokio::test(start_paused = true)]
async fn a_session_suspended_for_a_day_ends() {
    let dir = tempfile::tempdir().unwrap();
    let state = crate::lease::tests::dev_state(dir.path()).await;
    let (logs, _guard) = crate::testlog::Logs::capture();
    let ttl = Duration::from_secs(1);
    let (agent, _played) = state.agents.insert_desk_task("dev", "desk", ttl);
    let h = agent.handle.clone();
    // An ephemeral sandbox target, as session_open{ephemeral} registers it: it goes with the
    // session.
    let sandbox = crate::sandboxes::Ephemeral {
        target: "sbx-day".into(),
        owner: "dev".into(),
        kind: salsa_control::inventory::TargetKind::Vnc,
        url: "tcp://127.0.0.1:5900".into(),
        expires_at: salsa_control::store::now() + 7 * 86_400,
        user: None,
        new: true,
    };
    crate::sandboxes::testing::register(&state, &sandbox).await;
    state.agents.mark_ephemeral(&h, &sandbox);
    tokio::time::sleep(ttl * 2).await;
    assert!(agent.suspended());
    tokio::time::sleep(crate::agent::SUSPENDED_FOR - Duration::from_secs(60)).await;
    assert!(
        state.agents.by_handle(&h).is_some(),
        "it ended before the day passed"
    );
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert!(state.agents.by_handle(&h).is_none(), "it outlived its day");
    refused(
        &call(&state, "observe", json!({"handle": h})).await,
        "session_expired",
    );
    assert!(
        logs.text()
            .contains("agent session suspended for 24h; ending it")
    );
    for _ in 0..100 {
        if crate::sandboxes::testing::row(&state, "sbx-day")
            .await
            .is_none()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        crate::sandboxes::testing::row(&state, "sbx-day")
            .await
            .is_none(),
        "its ephemeral target stayed"
    );
}

const DEV_HOST: &str = "127.0.0.1:8443";

/// A REST call as `agent`: its status, whether it carried `Salsa-Resumed: true` (and no other
/// value of it), and its body.
async fn rest(
    app: &axum::Router,
    agent: &crate::oauth::testing::TestAgent,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, bool, Value) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let uri = format!("/api/v1{path}");
    let mut request = axum::http::Request::builder()
        .method(method)
        .uri(&uri)
        .header("host", DEV_HOST)
        .header("content-type", "application/json");
    for (name, value) in agent.headers(method, DEV_HOST, &uri) {
        request = request.header(name, value);
    }
    let body = body.map_or_else(axum::body::Body::empty, |b| {
        axum::body::Body::from(b.to_string())
    });
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status().as_u16();
    let said: Vec<String> = response
        .headers()
        .get_all("salsa-resumed")
        .iter()
        .map(|v| v.to_str().unwrap().to_owned())
        .collect();
    assert!(
        said.len() <= 1 && said.iter().all(|v| v == "true"),
        "{said:?}"
    );
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        !said.is_empty(),
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// REST's `Salsa-Resumed`: the first 2xx answer for a session after it
/// resumed carries it, and no other; REST and MCP share the flag; an error leaves it for the next
/// success; `session_open`'s reuse of a suspended session's `open_key` carries it.
#[tokio::test(flavor = "multi_thread")]
async fn rest_results_say_resumed_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = state(dir.path()).await;
    let _ = state.public.set(format!("https://{DEV_HOST}"));
    let agent = crate::oauth::testing::TestAgent::dev(&mut state);
    let app = crate::http::router(state.clone());
    let open = json!({"target": "dev-ssh", "open_key": "rest-1", "idle_ttl_ms": 1000});
    let (status, said, body) = rest(&app, &agent, "POST", "/sessions", Some(open.clone())).await;
    assert_eq!((status, said), (201, false), "{body}");
    let h = body["handle"].as_str().unwrap().to_owned();
    let ssh = state.agents.by_handle(&h).unwrap();
    let jobs = format!("/sessions/{h}/jobs");
    let job = json!({"cmd": "true", "login": false});

    // A job call resumes it: the first answer says so, the next doesn't.
    until("it suspends", || ssh.suspended()).await;
    let (status, said, body) = rest(&app, &agent, "POST", &jobs, Some(job.clone())).await;
    assert_eq!((status, said), (201, true), "{body}");
    assert!(!ssh.suspended());
    let (status, said, _) = rest(&app, &agent, "POST", &jobs, Some(job.clone())).await;
    assert_eq!((status, said), (201, false));

    // MCP answers first after a resume: it says so, and REST's next success doesn't.
    until("it suspends again", || ssh.suspended()).await;
    says_resumed(&call(&state, "shell_run", shell(&h)).await, true);
    let (status, said, _) = rest(&app, &agent, "POST", &jobs, Some(job.clone())).await;
    assert_eq!((status, said), (201, false));
    // REST answers first: MCP's next result doesn't say it.
    until("it suspends again", || ssh.suspended()).await;
    let (status, said, _) = rest(&app, &agent, "POST", &jobs, Some(job.clone())).await;
    assert_eq!((status, said), (201, true));
    says_resumed(&call(&state, "shell_run", shell(&h)).await, false);

    // A failing first call after a resume (a job no one started) doesn't say it; the next
    // success does.
    until("it suspends again", || ssh.suspended()).await;
    let unknown = format!("/sessions/{h}/jobs/j-{}", "0".repeat(24));
    let (status, said, body) = rest(&app, &agent, "POST", &unknown, Some(json!({}))).await;
    assert_eq!((status, said), (404, false), "{body}");
    assert!(!ssh.suspended(), "the failing call didn't resume it");
    let (status, said, _) = rest(&app, &agent, "POST", &jobs, Some(job.clone())).await;
    assert_eq!((status, said), (201, true));

    // session_open's reuse of the suspended session's open_key: 200, and it says so.
    until("it suspends again", || ssh.suspended()).await;
    let (status, said, body) = rest(&app, &agent, "POST", "/sessions", Some(open)).await;
    assert_eq!((status, said), (200, true), "{body}");
    assert_eq!(body["handle"], h.as_str());
    let (status, said, _) = rest(&app, &agent, "POST", &jobs, Some(job.clone())).await;
    assert_eq!((status, said), (201, false));

    // session_close never says it, and the list never does.
    until("it suspends again", || ssh.suspended()).await;
    let (status, said, _) = rest(&app, &agent, "GET", "/sessions", None).await;
    assert_eq!((status, said), (200, false));
    let (status, said, _) = rest(&app, &agent, "DELETE", &format!("/sessions/{h}"), None).await;
    assert_eq!((status, said), (204, false));
}

/// The outage model: a fenced node resumes nothing, and `session_open`'s reuse of a suspended
/// session's `open_key` is a resume. It is refused as the session's next call is,
/// `target_unavailable`, with the session still suspended and no adapter started; the reuse of
/// a session that is connected attaches nothing, and goes on. Once the kill log is read again,
/// the reuse resumes it.
#[tokio::test(flavor = "multi_thread")]
async fn a_fenced_node_resumes_no_suspended_session_an_open_would_reuse() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let state = state(d).await;
    crate::node::start(&state).await;
    let ssh = open(&state, "dev-ssh", "k1", 1000).await;
    let connected = open(&state, "dev-ssh", "k2", 600_000).await;
    until("it suspends", || ssh.suspended()).await;
    assert!(!connected.suspended());

    assert!(state.node.cut(Some(Duration::from_secs(300))));
    let adapters = pids(d, "adapter").len();
    let reuse = json!({"target": "dev-ssh", "open_key": "k1", "idle_ttl_ms": 1000});
    for (tool, args) in [
        ("session_open", reuse.clone()),
        ("shell_run", shell(&ssh.handle)),
    ] {
        let result = call(&state, tool, args).await;
        refused(&result, "target_unavailable");
        assert!(line(&result).contains("revocations"), "{}", line(&result));
        assert!(ssh.suspended(), "{tool} resumed it on a fenced node");
        assert_eq!(pids(d, "adapter").len(), adapters, "{tool}");
    }
    let result = call(
        &state,
        "session_open",
        json!({"target": "dev-ssh", "open_key": "k2", "idle_ttl_ms": 600_000}),
    )
    .await;
    assert_eq!(ok(&result)["handle"], connected.handle.as_str());

    // The kill log is read again: the fence lifts, and the reuse resumes it.
    state.node.cut(None);
    state.node.read(0);
    let result = call(&state, "session_open", reuse).await;
    says_resumed(&result, true);
    assert!(!ssh.suspended());
    state.shutdown.cancel();
}
