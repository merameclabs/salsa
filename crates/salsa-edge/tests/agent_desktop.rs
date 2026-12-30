//! An agent's desktop sessions, against stand-ins for the
//! adapter and the display processes that answer by themselves: the adapter answers `OpenVnc`
//! with `Opened` and one display frame, `salsa frame` answers each display batch with `Done` and
//! each `Observe` with a small `Observation`, and `salsa encode` only listens. Each logs what it
//! gets, and the files in the test's directory steer them.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use salsa_control::audit::Entry;
use salsa_edge::config::Config;
use salsa_edge::{Edge, EdgeConfig};
use salsa_ipc::encode::ToEncode;
use salsa_ipc::frame::{FromFrame, Image, Observation, ToFrame};
use salsa_ipc::{DisplayOut, FromAdapter, ToAdapter};
use salsa_proto::display::{CODEC_ZSTD_RAW, Codec, DisplayMessage, EpochReason};
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(10);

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

fn display(messages: &[DisplayMessage]) -> Vec<DisplayOut> {
    messages
        .iter()
        .map(|m| DisplayOut {
            channel: 16,
            message: m.encode(),
        })
        .collect()
}

/// A desktop's opening and its first frame.
fn first_frame() -> Vec<DisplayMessage> {
    vec![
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
}

/// The three stand-ins, one script that plays `sys.argv[1]`'s role. While `DIR/no-display`
/// exists the adapter sends no display; once `DIR/adapter-exit` exists an open adapter sends
/// `Exited` (the target closed). Each process appends its pid to `DIR/ROLE.pids`.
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
    let shutdown = tag(datagram(&ToAdapter::Shutdown).await);
    let opened = datagram(&FromAdapter::Opened).await;
    let shown = datagram(&FromAdapter::Display(display(&first_frame()))).await;
    let exited = datagram(&FromAdapter::Exited {
        status: None,
        signal: None,
    })
    .await;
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
    // Done{frame} is its prefix, then the frame; an Observation its prefix, its id, its frame,
    // then the rest: a 1024 x 768 picture and a 4-byte image.
    // The frame is followed by the picture's size, the changed set and the refining
    // count: the datagram is split around the frame's byte.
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
    assert_eq!(
        &observation[2..4],
        [0, 0],
        "the id and the frame follow the tag"
    );
    let script = dir.join("stand-ins");
    std::fs::write(
        &script,
        format!(
            r#"#!{python} -I
import os, select, socket, sys, time
d = {dir:?}
role = sys.argv[1]
version = {{"adapter": {adapter}, "frame": {frame}, "encode": {encode}}}[role]
at = lambda name: os.path.join(d, name)
ipc = socket.socket(fileno=3)
open(at(role + ".pids"), "a").write(str(os.getpid()) + "\n")
ipc.send(bytes([0, version]))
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
opened, exited, frame, hello = False, False, 0, True
while True:
    if role == "adapter" and opened and not exited and os.path.exists(at("adapter-exit")):
        ipc.send(bytes.fromhex("{exited}")); exited = True
    ready, _, _ = select.select([ipc], [], [], 0.02)
    if not ready:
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
        if not opened and dg[1] == {open_vnc}:
            opened = True
            ipc.send(bytes.fromhex("{opened}"))
            if not os.path.exists(at("no-display")):
                ipc.send(bytes.fromhex("{shown}"))
        elif dg[:2] == bytes([0, {shutdown}]):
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
            exited = salsa_ipc::hex(&exited),
            opened = salsa_ipc::hex(&opened),
            shown = salsa_ipc::hex(&shown),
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

/// Every message `role` has received from the edge so far, after the hello.
fn received<T: serde::de::DeserializeOwned>(dir: &Path, role: &str) -> Vec<T> {
    let log = std::fs::read_to_string(dir.join(format!("{role}-received.log"))).unwrap_or_default();
    // Only the lines the stand-in has finished: Python writes a long datagram's line in several
    // writes, so a read meanwhile can end in part of one.
    let log = &log[..log.rfind('\n').map_or(0, |end| end + 1)];
    let mut r = salsa_ipc::Reassembler::default();
    let mut out = Vec::new();
    // The first datagram is the channel's hello (its version), not a message: the stand-in skips
    // it, and so does this. (Read as one, version 33 is a `ToAdapter` of its own.)
    for line in log.lines().skip(1) {
        let bytes: Vec<u8> = (0..line.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&line[i..i + 2], 16).unwrap())
            .collect();
        if let Some(m) = r.push(&bytes, false).unwrap()
            && let Ok(m) = postcard::from_bytes(&m)
        {
            out.push(m);
        }
    }
    out
}

/// Waits until `what` holds, for up to `within`.
async fn until(what: &str, within: Duration, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < within, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn pids(dir: &Path, role: &str) -> Vec<u32> {
    std::fs::read_to_string(dir.join(format!("{role}.pids")))
        .unwrap_or_default()
        .lines()
        .map(|l| l.parse().unwrap())
        .collect()
}

fn alive(pid: u32) -> bool {
    // Signal 0 checks the process exists; a zombie has no /proc/PID/cmdline left to read.
    nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid as i32), None).is_ok()
        && std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| !c.is_empty())
}

struct Running {
    url: String,
    state: PathBuf,
    _stop: tokio::sync::oneshot::Sender<()>,
}

/// An edge with `dev-vnc` on the stand-ins, and `extra` TOML (such as `[limits]`).
async fn edge(dir: &Path, extra: &str) -> Running {
    let targets = Config::parse(
        &format!(
            "{extra}\n[[target]]\nname = \"dev-vnc\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\n\
             port = 5999\n"
        ),
        dir,
    )
    .unwrap();
    let control =
        salsa_supervisor::in_process(salsa_supervisor::Adapters::new(stand_ins(dir).await))
            .unwrap();
    let supervisor = salsa_edge::Supervisor::connect(control).await.unwrap();
    let keys = salsa_edge::Keys::connect(salsa_keys::in_process(&dir.join("state")).unwrap())
        .await
        .unwrap();
    let edge = Edge::bind(
        EdgeConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            state_dir: dir.join("state"),
            web_root: Some(dir.to_path_buf()),
            targets,
            dev: true,
            // A person's desktop would end 1 s after its last viewer: an agent's doesn't.
            session_linger: Duration::from_secs(1),
            ..EdgeConfig::default()
        },
        supervisor,
        keys,
    )
    .await
    .unwrap();
    let addr = edge.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(edge.serve(async {
        let _ = stopped.await;
    }));
    Running {
        url: format!("https://{addr}"),
        state: dir.join("state"),
        _stop: stop,
    }
}

impl Running {
    /// An agent API request as the dev principal: its status and body.
    async fn api(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let path = format!("/api/v1{path}");
        let agent_file = self.state.join("dev-agent.json");
        let mut headers =
            salsa_devkit::agent::auth_headers(&agent_file, method, &format!("{}{path}", self.url))
                .await
                .unwrap();
        headers.push(("Content-Type".into(), "application/json".into()));
        self.request(method, &path, &headers, body).await
    }

    /// A request to the page's API, as `--dev`'s person.
    async fn page(&self, path: &str, body: Value) -> (u16, Value) {
        let headers = [
            ("Sec-Fetch-Site".to_owned(), "same-origin".to_owned()),
            ("Content-Type".to_owned(), "application/json".to_owned()),
        ];
        self.request("POST", path, &headers, Some(body)).await
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        headers: &[(String, String)],
        body: Option<Value>,
    ) -> (u16, Value) {
        let mut conn = salsa_devkit::agent::Conn::open(&self.url, None, true)
            .await
            .unwrap();
        let headers: Vec<(&str, &str)> = headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let body = body.map(|b| b.to_string());
        let response = conn
            .request(method, path, &headers, body.as_deref().map(str::as_bytes))
            .await
            .unwrap();
        (response.status, response.body_value())
    }

    async fn open(&self, key: &str, idle_ttl_ms: u64) -> (u16, Value) {
        self.api(
            "POST",
            "/sessions",
            Some(json!({"target": "dev-vnc", "open_key": key, "idle_ttl_ms": idle_ttl_ms})),
        )
        .await
    }

    fn entries(&self) -> Vec<Entry> {
        salsa_control::Store::open(&self.state)
            .unwrap()
            .audit_entries(0)
            .unwrap()
    }

    /// The session id of the agent session with `handle`, from its `session.opened`.
    async fn session_of(&self, handle: &str) -> String {
        let mut sid = None;
        until("a session.opened entry names the handle", WAIT, || {
            sid = self
                .entries()
                .into_iter()
                .find(|e| e.action == "session.opened" && e.detail["handle"] == handle)
                .map(|e| e.subject);
            sid.is_some()
        })
        .await;
        sid.unwrap()
    }

    /// Waits for the `session.closed` entry of session `sid`: its reason.
    async fn closed(&self, sid: &str) -> String {
        let mut reason = None;
        until("a session.closed entry", WAIT, || {
            reason = self
                .entries()
                .into_iter()
                .find(|e| e.action == "session.closed" && e.subject == sid)
                .map(|e| e.detail["reason"].as_str().unwrap_or("").to_owned());
            reason.is_some()
        })
        .await;
        reason.unwrap()
    }
}

#[tokio::test]
async fn agent_desktop_sessions_open_close_and_end() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let edge = edge(d, "").await;

    // The open waits for the first frame composed, then a quiet display, then observes.
    let started = Instant::now();
    let (status, body) = edge.open("a", 600_000).await;
    let took = started.elapsed();
    assert_eq!(status, 201, "{body}");
    assert_eq!(body["created"], true);
    let handle = body["handle"].as_str().unwrap().to_owned();
    assert!(took >= Duration::from_millis(150), "the open took {took:?}");
    // The adapter was opened in agent mode, the encoder encoding nothing from the start
    // (no rung starts before a watcher, so none is held either), and the first observation came
    // after the frame's Done.
    let opens: Vec<ToAdapter> = received(d, "adapter");
    assert!(
        matches!(opens.first(), Some(ToAdapter::OpenVnc { agent: true, .. })),
        "{:?}",
        opens.first()
    );
    let encodes: Vec<ToEncode> = received(d, "encode");
    assert!(
        !encodes.iter().any(|m| matches!(
            m,
            ToEncode::Start { .. } | ToEncode::Hold { held: false, .. } | ToEncode::Keyframe { .. }
        )),
        "{encodes:?}"
    );
    let frames: Vec<ToFrame> = received(d, "frame");
    let display = frames
        .iter()
        .position(|m| matches!(m, ToFrame::Display(_)))
        .unwrap();
    let observed = frames
        .iter()
        .position(|m| matches!(m, ToFrame::Observe(_)))
        .unwrap();
    assert!(display < observed, "{frames:?}");
    let sid = edge.session_of(&handle).await;
    let opened = edge
        .entries()
        .into_iter()
        .find(|e| e.action == "session.opened" && e.subject == sid)
        .unwrap();
    assert_eq!(
        opened.detail,
        json!({"kind": "agent", "target": "dev-vnc", "ssh_user": "", "handle": handle})
    );

    // No linger with no viewer: still open well past a person's linger.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let (status, seen) = edge
        .api("POST", &format!("/sessions/{handle}/observe"), None)
        .await;
    assert_eq!(status, 200, "{seen}");
    assert_eq!(seen["screen"], json!({"width": 1024, "height": 768}));
    assert_eq!(seen["frame"], 1);
    assert!(pids(d, "adapter").iter().all(|p| alive(*p)));

    // Close ends it, audited `closed`; its processes stop.
    let (status, _) = edge
        .api("DELETE", &format!("/sessions/{handle}"), None)
        .await;
    assert_eq!(status, 204);
    assert_eq!(edge.closed(&sid).await, "closed");
    until("the processes stop after the close", WAIT, || {
        ["adapter", "frame", "encode"]
            .iter()
            .all(|r| pids(d, r).iter().all(|p| !alive(*p)))
    })
    .await;
    let (status, body) = edge
        .api("POST", &format!("/sessions/{handle}/observe"), None)
        .await;
    assert_eq!(
        (status, &body["error"]["code"]),
        (410, &json!("session_expired"))
    );

    // The target closing suspends it, as its idle TTL would, audited `suspended`; the next call
    // reconnects it.
    let (status, body) = edge.open("b", 600_000).await;
    assert_eq!(status, 201, "{body}");
    let handle = body["handle"].as_str().unwrap().to_owned();
    let sid = edge.session_of(&handle).await;
    let opened = pids(d, "adapter").len();
    std::fs::write(d.join("adapter-exit"), "").unwrap();
    assert_eq!(edge.closed(&sid).await, "suspended");
    std::fs::remove_file(d.join("adapter-exit")).unwrap();
    let (status, body) = edge
        .api(
            "POST",
            &format!("/sessions/{handle}/act"),
            Some(json!({"actions": [{"type": "wait", "ms": 0}]})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(pids(d, "adapter").len(), opened + 1, "no new connection");
    let (status, body) = edge
        .api("DELETE", &format!("/sessions/{handle}"), None)
        .await;
    assert_eq!(status, 204, "{body}");

    // The idle TTL suspends it, audited `suspended`.
    let (status, body) = edge.open("c", 1000).await;
    assert_eq!(status, 201, "{body}");
    let handle = body["handle"].as_str().unwrap().to_owned();
    let sid = edge.session_of(&handle).await;
    assert_eq!(edge.closed(&sid).await, "suspended");
    // A suspended session keeps its handle until it is closed, at once, with no reconnect.
    let (status, body) = edge
        .api("DELETE", &format!("/sessions/{handle}"), None)
        .await;
    assert_eq!(status, 204, "{body}");

    // 10 s with no picture after Opened fails the open, and leaves no process.
    std::fs::write(d.join("no-display"), "").unwrap();
    let before = pids(d, "adapter").len();
    let started = Instant::now();
    let (status, body) = edge.open("d", 600_000).await;
    assert_eq!(status, 503, "{body}");
    assert_eq!(body["error"]["code"], "target_unavailable");
    assert_eq!(
        body["error"]["message"],
        "the desktop sent no picture within 10 s"
    );
    assert!(started.elapsed() >= Duration::from_secs(10));
    assert_eq!(pids(d, "adapter").len(), before + 1);
    until("the failed open's processes stop", WAIT, || {
        ["adapter", "frame", "encode"]
            .iter()
            .all(|r| pids(d, r).iter().all(|p| !alive(*p)))
    })
    .await;
    let (_, list) = edge.api("GET", "/sessions", None).await;
    assert_eq!(list["sessions"], json!([]));
}

#[tokio::test]
async fn agent_desktop_sessions_are_killed_and_counted() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let edge = edge(d, "[limits]\nsessions = 1\n").await;

    // [limits] sessions counts a desktop session.
    let (status, body) = edge.open("a", 600_000).await;
    assert_eq!(status, 201, "{body}");
    let handle = body["handle"].as_str().unwrap().to_owned();
    let sid = edge.session_of(&handle).await;
    let (status, body) = edge.open("b", 600_000).await;
    assert_eq!(
        (status, &body["error"]["code"]),
        (429, &json!("rate_limited"))
    );

    // An act in flight holds Shift; the kill releases it, ends the call and the session.
    let act = {
        let (url, state) = (edge.url.clone(), edge.state.clone());
        let handle = handle.clone();
        tokio::spawn(async move {
            let running = Running {
                url,
                state,
                _stop: tokio::sync::oneshot::channel().0,
            };
            running
                .api(
                    "POST",
                    &format!("/sessions/{handle}/act"),
                    Some(json!({"actions": [{"type": "key_down", "key": "shift"},
                        {"type": "wait", "ms": 8000}], "return": "none"})),
                )
                .await
        })
    };
    let shift = |down| ToAdapter::KeySym {
        keysym: 0xffe1,
        down,
        code: None,
    };
    until("the act pressed Shift", WAIT, || {
        received::<ToAdapter>(d, "adapter").contains(&shift(true))
    })
    .await;
    // The person's kill (`agent_kill`), answered once it is enforced.
    let (status, body) = edge.page("/api/v1/me/agents/dev/kill", json!({})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        (&body["agent"], &body["by"]),
        (&json!("dev"), &json!("dev"))
    );
    let (status, body) = act.await.unwrap();
    assert_eq!(
        (status, &body["error"]["code"]),
        (403, &json!("agent_killed"))
    );
    // Shift went up before the adapter was shut down. The stub logs what it receives in its own
    // time, so wait for either to show before reading their order.
    until("the adapter logged Shift up or its shutdown", WAIT, || {
        received::<ToAdapter>(d, "adapter")
            .iter()
            .any(|m| *m == shift(false) || *m == ToAdapter::Shutdown)
    })
    .await;
    let got: Vec<ToAdapter> = received(d, "adapter");
    let up = got.iter().position(|m| *m == shift(false));
    let shut = got.iter().position(|m| *m == ToAdapter::Shutdown);
    assert!(up.is_some() && (shut.is_none() || up < shut), "{got:?}");
    assert_eq!(edge.closed(&sid).await, "killed");
    until("the killed session's processes stop", WAIT, || {
        ["adapter", "frame", "encode"]
            .iter()
            .all(|r| pids(d, r).iter().all(|p| !alive(*p)))
    })
    .await;
    let (status, body) = edge
        .api("POST", &format!("/sessions/{handle}/observe"), None)
        .await;
    assert_eq!(
        (status, &body["error"]["code"]),
        (403, &json!("agent_killed"))
    );

    // Lifted, an open works: the budget's place came back with the session.
    let (status, body) = edge.page("/api/v1/me/agents/dev/lift", json!({})).await;
    assert_eq!(status, 204, "{body}");
    let (status, body) = edge.open("c", 600_000).await;
    assert_eq!(status, 201, "{body}");
}
