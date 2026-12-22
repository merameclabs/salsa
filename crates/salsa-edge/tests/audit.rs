//! The edge's audit entries, with a stand-in adapter: a terminal and an
//! agent session opened and closed, a recording played, and shutdown closing what is open. The
//! entries are read from `salsa.db` through `salsa_control`'s store.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use salsa_control::audit::Entry;
use salsa_devkit::client::{Client, Event};
use salsa_edge::config::Config;
use salsa_edge::{Edge, EdgeConfig};
use salsa_ipc::{FromAdapter, ToAdapter};
use salsa_proto::control::{CloseReason, ControlMessage, Open};
use serde_json::{Value, json};

/// The datagram that carries `message`, as an adapter sends it.
async fn datagram(message: &FromAdapter) -> String {
    let (ours, theirs) = salsa_ipc::IpcSocket::pair().unwrap();
    let theirs = salsa_ipc::IpcSocket::from_owned(theirs).unwrap();
    theirs.send(message).await.unwrap();
    let mut buf = [0u8; 256];
    let n = ours.recv_datagram(&mut buf).await.unwrap();
    buf[..n].iter().map(|b| format!("{b:02x}")).collect()
}

/// A stand-in adapter: it answers `Open` and `OpenExec` with `Opened`; a terminal session then
/// exits with status 0 when `DIR/exit` exists, and stays open otherwise.
async fn stand_in(dir: &Path) -> PathBuf {
    let python = salsa_devkit::testenv::which("python3").expect("python3 is in the dev shell");
    let opened = datagram(&FromAdapter::Opened).await;
    let exited = datagram(&FromAdapter::Exited {
        status: Some(0),
        signal: None,
    })
    .await;
    let script = dir.join("stand-in");
    std::fs::write(
        &script,
        format!(
            "#!{python} -I\n\
             import os, socket, time\n\
             ipc = socket.socket(fileno=3)\n\
             ipc.send(bytes([0, {version}]))\n\
             while True:\n\
             \x20   datagram = ipc.recv(65536)\n\
             \x20   if not datagram:\n\
             \x20       break\n\
             \x20   if datagram[:2] in (bytes([0, {open}]), bytes([0, {open_exec}])):\n\
             \x20       ipc.send(bytes.fromhex('{opened}'))\n\
             \x20       if datagram[:2] == bytes([0, {open}]) and os.path.exists({exit:?}):\n\
             \x20           time.sleep(0.2)\n\
             \x20           ipc.send(bytes.fromhex('{exited}'))\n\
             \x20   elif datagram[:2] == bytes([0, {shutdown}]):\n\
             \x20       break\n",
            python = python.display(),
            version = salsa_ipc::IPC_VERSION,
            open = salsa_ipc::tag::<ToAdapter>("Open"),
            open_exec = salsa_ipc::tag::<ToAdapter>("OpenExec"),
            shutdown = salsa_ipc::tag::<ToAdapter>("Shutdown"),
            exit = dir.join("exit").display().to_string(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

struct Running {
    url: String,
    stop: tokio::sync::oneshot::Sender<()>,
    served: tokio::task::JoinHandle<anyhow::Result<()>>,
}

async fn edge(dir: &Path, adapter: PathBuf) -> Running {
    let targets = Config::parse(
        "[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = 22\n\
         user = \"dev\"\n\
         host_key_sha256 = \"SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"\n",
        dir,
    )
    .unwrap();
    let control = salsa_supervisor::in_process(salsa_supervisor::Adapters::new(adapter)).unwrap();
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
            ..EdgeConfig::default()
        },
        supervisor,
        keys,
    )
    .await
    .unwrap();
    let addr = edge.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let served = tokio::spawn(edge.serve(async {
        let _ = stopped.await;
    }));
    Running {
        url: format!("https://{addr}"),
        stop,
        served,
    }
}

/// Opens a terminal session over SWP: the client, once the session is open, and its id.
async fn terminal(url: &str) -> (Client, String) {
    let swp = format!("{}/swp", url.replacen("https://", "wss://", 1));
    let what = salsa_devkit::ticket::Launch::Open("dev-ssh".into());
    let mut client = Client::attach(&swp, true, &what).await.unwrap();
    client
        .send(&ControlMessage::Open(Open {
            target: "dev-ssh".into(),
            cols: Some(80),
            rows: Some(24),
            ..Open::default()
        }))
        .await
        .unwrap();
    loop {
        if let ControlMessage::Opened { session_id, .. } = next_message(&mut client).await {
            return (client, session_id);
        }
    }
}

/// The next control message that isn't heartbeat traffic.
async fn next_message(client: &mut Client) -> ControlMessage {
    loop {
        match client.recv().await.unwrap() {
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            Event::Message(ControlMessage::Pong { .. }) => {}
            Event::Message(m) => return m,
            _ => {}
        }
    }
}

fn entries(state: &Path) -> Vec<Entry> {
    salsa_control::Store::open(state)
        .unwrap()
        .audit_entries(0)
        .unwrap()
}

/// Waits up to 10 s for an entry with `action` about `subject`.
async fn entry(state: &Path, action: &str, subject: &str) -> Entry {
    entry_where(state, &format!("{action} entry for {subject}"), |e| {
        e.action == action && e.subject == subject
    })
    .await
}

/// Waits up to 10 s for an entry that `matches`: the writer task appends entries after the
/// requests that cause them.
async fn entry_where(state: &Path, what: &str, matches: impl Fn(&Entry) -> bool) -> Entry {
    let start = Instant::now();
    loop {
        if let Some(e) = entries(state).into_iter().find(&matches) {
            return e;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "no {what}: {:?}",
            entries(state)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// One request to the edge with `headers`: its status and body.
async fn request(
    url: &str,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    body: Option<&str>,
) -> (u16, Value) {
    let mut conn = salsa_devkit::agent::Conn::open(url, None, true)
        .await
        .unwrap();
    let headers: Vec<(&str, &str)> = headers
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let response = conn
        .request(method, path, &headers, body.map(str::as_bytes))
        .await
        .unwrap();
    (response.status, response.body_value())
}

#[tokio::test]
async fn sessions_and_playback_are_audited() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let adapter = stand_in(dir.path()).await;
    let running = edge(dir.path(), adapter).await;
    let url = running.url.clone();

    // A terminal session that exits: opened, then closed with `exit`, by its owner.
    std::fs::write(dir.path().join("exit"), "").unwrap();
    let (mut client, t1) = terminal(&url).await;
    loop {
        if let ControlMessage::Closed(c) = next_message(&mut client).await {
            assert_eq!(c.reason, CloseReason::Exit);
            break;
        }
    }
    let opened = entry(&state, "session.opened", &t1).await;
    assert_eq!(opened.actor, "dev");
    assert_eq!(
        opened.detail,
        json!({"kind": "terminal", "target": "dev-ssh", "ssh_user": "dev", "handle": null})
    );
    let closed = entry(&state, "session.closed", &t1).await;
    assert_eq!(closed.actor, "dev");
    assert_eq!(closed.detail, json!({"kind": "terminal", "reason": "exit"}));
    assert!(closed.seq > opened.seq);

    // Its recording played through the API (`recording_cast`).
    let (status, _) = request(
        &url,
        "GET",
        &format!("/api/v1/recordings/{t1}/cast"),
        &[("Sec-Fetch-Site".into(), "same-origin".into())],
        None,
    )
    .await;
    assert_eq!(status, 200);
    let played = entry(&state, "recording.played", &t1).await;
    assert_eq!(
        (played.actor.as_str(), played.detail.clone()),
        ("dev", json!({"format": "cast"}))
    );

    // An agent session, opened and closed through the API by the dev principal.
    let agent_file = state.join("dev-agent.json");
    let sessions = format!("{url}/api/v1/sessions");
    let headers = salsa_devkit::agent::auth_headers(&agent_file, "POST", &sessions)
        .await
        .unwrap();
    let mut with_type = headers.clone();
    with_type.push(("Content-Type".into(), "application/json".into()));
    let (status, body) = request(
        &url,
        "POST",
        "/api/v1/sessions",
        &with_type,
        Some(r#"{"target": "dev-ssh"}"#),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    let handle = body["handle"].as_str().unwrap().to_owned();
    let opened = entry_where(&state, "session.opened entry for the agent session", |e| {
        e.action == "session.opened" && e.detail["handle"] == handle.as_str()
    })
    .await;
    let a1 = opened.subject.clone();
    assert!(a1.starts_with("s-") && a1 != t1, "{a1}");
    assert_eq!(opened.actor, "dev");
    assert_eq!(
        opened.detail,
        json!({"kind": "agent", "target": "dev-ssh", "ssh_user": "dev", "handle": handle})
    );
    let one = format!("{sessions}/{handle}");
    let headers = salsa_devkit::agent::auth_headers(&agent_file, "DELETE", &one)
        .await
        .unwrap();
    let (status, _) = request(
        &url,
        "DELETE",
        &format!("/api/v1/sessions/{handle}"),
        &headers,
        None,
    )
    .await;
    assert_eq!(status, 204);
    let closed = entry(&state, "session.closed", &a1).await;
    assert_eq!(
        (closed.actor.as_str(), closed.detail.clone()),
        ("dev", json!({"kind": "agent", "reason": "closed"}))
    );

    // A terminal session still open at shutdown, and an agent session: each closed with
    // `shutdown`, written before serve returns.
    std::fs::remove_file(dir.path().join("exit")).unwrap();
    let (_client2, t2) = terminal(&url).await;
    entry(&state, "session.opened", &t2).await;
    let headers = salsa_devkit::agent::auth_headers(&agent_file, "POST", &sessions)
        .await
        .unwrap();
    let mut with_type = headers.clone();
    with_type.push(("Content-Type".into(), "application/json".into()));
    let (status, body) = request(
        &url,
        "POST",
        "/api/v1/sessions",
        &with_type,
        Some(r#"{"target": "dev-ssh"}"#),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    let handle2 = body["handle"].as_str().unwrap().to_owned();
    let stopped_at = Instant::now();
    let _ = running.stop.send(());
    running.served.await.unwrap().unwrap();
    assert!(
        stopped_at.elapsed() < Duration::from_secs(2),
        "{:?}",
        stopped_at.elapsed()
    );
    let all = entries(&state);
    let closed: Vec<&Entry> = all
        .iter()
        .filter(|e| e.action == "session.closed" && e.subject == t2)
        .collect();
    assert_eq!(closed.len(), 1, "{all:?}");
    assert_eq!(
        closed[0].detail,
        json!({"kind": "terminal", "reason": "shutdown"})
    );
    let a2 = all
        .iter()
        .find(|e| e.action == "session.opened" && e.detail["handle"] == handle2.as_str())
        .expect("the second agent session's session.opened")
        .subject
        .clone();
    let closed: Vec<&Entry> = all
        .iter()
        .filter(|e| e.action == "session.closed" && e.subject == a2)
        .collect();
    assert_eq!(closed.len(), 1, "{all:?}");
    assert_eq!(
        closed[0].detail,
        json!({"kind": "agent", "reason": "shutdown"})
    );

    // Exactly one opened and one closed per session, and the chain holds.
    for id in [&t1, &a1, &t2, &a2] {
        let actions: Vec<&str> = all
            .iter()
            .filter(|e| e.subject == **id && e.action.starts_with("session."))
            .map(|e| e.action.as_str())
            .collect();
        assert_eq!(actions, ["session.opened", "session.closed"], "{id}");
    }
    let store = salsa_control::Store::open(&state).unwrap();
    assert_eq!(
        store.audit_verify().unwrap().unwrap().last_seq(),
        all.len() as u64
    );
}

#[tokio::test]
async fn audit_entries_wait_out_a_locked_store() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let adapter = stand_in(dir.path()).await;
    let running = edge(dir.path(), adapter).await;

    // Another process holds salsa.db's write lock past the busy timeout while a session opens
    // and exits: its entries wait for the lock, in order, rather than being lost.
    let (locked, is_locked) = std::sync::mpsc::channel();
    let holder = {
        let state = state.clone();
        std::thread::spawn(move || {
            let store = salsa_control::Store::open(&state).unwrap();
            store.execute_batch("BEGIN IMMEDIATE").unwrap();
            locked.send(()).unwrap();
            std::thread::sleep(salsa_control::store::BUSY_TIMEOUT + Duration::from_secs(2));
            store.execute_batch("COMMIT").unwrap();
        })
    };
    is_locked.recv().unwrap();
    std::fs::write(dir.path().join("exit"), "").unwrap();
    let (mut client, t1) = terminal(&running.url).await;
    loop {
        if let ControlMessage::Closed(c) = next_message(&mut client).await {
            assert_eq!(c.reason, CloseReason::Exit);
            break;
        }
    }
    tokio::task::spawn_blocking(move || holder.join().unwrap())
        .await
        .unwrap();
    let opened = entry(&state, "session.opened", &t1).await;
    let closed = entry(&state, "session.closed", &t1).await;
    assert!(closed.seq > opened.seq);
    let _ = running.stop.send(());
    running.served.await.unwrap().unwrap();
}
