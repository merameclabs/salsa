//! The edge's side of the adapter IPC and lifecycle, with stand-in adapters: scripts that speak
//! (or mis-speak) the IPC on fd 3. The supervisor runs in-process and starts them.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use salsa_devkit::client::{Client, Event};
use salsa_edge::config::Config;
use salsa_edge::{Edge, EdgeConfig};
use salsa_proto::control::{CloseReason, ControlMessage, Open};

/// A stand-in adapter: a Python script that records its pid, sends `hello` (raw datagram
/// bytes) on fd 3, logs every datagram it receives as hex, and ignores everything else for 30 s.
fn fake_adapter(dir: &Path, hello: &[u8]) -> (PathBuf, PathBuf, PathBuf) {
    let python = salsa_devkit::testenv::which("python3").expect("python3 is in the dev shell");
    let pid_file = dir.join("adapter.pid");
    let log = dir.join("received.log");
    let script = dir.join("fake-adapter");
    std::fs::write(
        &script,
        format!(
            "#!{python} -I\n\
             import os, socket, time\n\
             ipc = socket.socket(fileno=3)\n\
             open({pid:?}, 'w').write(str(os.getpid()))\n\
             ipc.send(bytes({hello:?}))\n\
             deadline = time.time() + 30\n\
             while time.time() < deadline:\n\
             \x20   datagram = ipc.recv(65536)\n\
             \x20   if not datagram:\n\
             \x20       time.sleep(deadline - time.time())\n\
             \x20       break\n\
             \x20   with open({log:?}, 'a') as f:\n\
             \x20       f.write(datagram.hex() + '\\n')\n",
            python = python.display(),
            pid = pid_file.display().to_string(),
            log = log.display().to_string(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    (script, pid_file, log)
}

/// An edge whose supervisor's adapter program is `adapter`, with one target, `dev-ssh`.
async fn edge(dir: &Path, adapter: PathBuf) -> (String, tokio::sync::oneshot::Sender<()>) {
    let keys = salsa_keys::in_process(&dir.join("state")).unwrap();
    edge_with(dir, adapter, keys, EdgeConfig::default().heartbeat).await
}

/// [`edge`], with this keys socket and heartbeat.
async fn edge_with(
    dir: &Path,
    adapter: PathBuf,
    keys: salsa_ipc::IpcSocket,
    heartbeat: Duration,
) -> (String, tokio::sync::oneshot::Sender<()>) {
    let targets = Config::parse(
        "[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = 22\n\
         user = \"dev\"\n\
         host_key_sha256 = \"SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"\n",
        dir,
    )
    .unwrap();
    let control = salsa_supervisor::in_process(salsa_supervisor::Adapters::new(adapter)).unwrap();
    let supervisor = salsa_edge::Supervisor::connect(control).await.unwrap();
    let keys = salsa_edge::Keys::connect(keys).await.unwrap();
    let edge = Edge::bind(
        EdgeConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            state_dir: dir.join("state"),
            web_root: Some(dir.to_path_buf()),
            targets,
            // These tests are about the adapter channel, not sign-in.
            dev: true,
            heartbeat,
            ..EdgeConfig::default()
        },
        supervisor,
        keys,
    )
    .await
    .unwrap();
    let url = format!("wss://{}/swp", edge.local_addr().unwrap());
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(edge.serve(async {
        let _ = stopped.await;
    }));
    (url, stop)
}

async fn open(url: &str) -> Client {
    let what = salsa_devkit::ticket::Launch::Open("dev-ssh".into());
    let mut client = Client::attach(url, true, &what).await.unwrap();
    client
        .send(&ControlMessage::Open(Open {
            target: "dev-ssh".into(),
            cols: Some(80),
            rows: Some(24),
            ..Open::default()
        }))
        .await
        .unwrap();
    client
}

/// The next control message that isn't heartbeat traffic (pings are answered).
async fn next_message(client: &mut Client) -> ControlMessage {
    loop {
        match client.recv().await.unwrap() {
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            Event::Message(ControlMessage::Pong { .. }) => {}
            Event::Message(m) => return m,
            other => panic!("unexpected {other:?}"),
        }
    }
}

fn alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

async fn wait_for_pid(pid_file: &Path) -> u32 {
    let start = Instant::now();
    loop {
        if let Some(pid) = std::fs::read_to_string(pid_file)
            .ok()
            .and_then(|s| s.parse().ok())
        {
            return pid;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "the stand-in never started"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn ipc_version_mismatch_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    // flags 0, then postcard IpcHello { ipc_version: 1 }: the edge speaks 8.
    let (script, pid_file, _) = fake_adapter(dir.path(), &[0, 1]);
    let (url, stop) = edge(dir.path(), script).await;
    let mut client = open(&url).await;
    match next_message(&mut client).await {
        ControlMessage::Error { code, .. } => assert_eq!(code, "internal"),
        other => panic!("expected Error, got {other:?}"),
    }

    // The edge killed and reaped the adapter rather than waiting out its sleep.
    let pid = wait_for_pid(&pid_file).await;
    let start = Instant::now();
    while alive(pid) && start.elapsed() < Duration::from_secs(2) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!alive(pid), "the mismatched adapter is still running");

    // The connection stays open.
    client
        .send(&ControlMessage::Ping { nonce: 9 })
        .await
        .unwrap();
    loop {
        match client.recv().await.unwrap() {
            Event::Message(ControlMessage::Pong { nonce: 9 }) => break,
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            other => panic!("expected Pong, got {other:?}"),
        }
    }
    let _ = stop.send(());
}

#[tokio::test]
async fn an_adapter_that_ignores_shutdown_is_killed_after_3_s() {
    let dir = tempfile::tempdir().unwrap();
    // flags 0, then postcard IpcHello { ipc_version }: one byte while the version is under 128.
    let version = u8::try_from(salsa_ipc::IPC_VERSION).unwrap();
    let (script, pid_file, log) = fake_adapter(dir.path(), &[0, version]);
    let (url, stop) = edge(dir.path(), script).await;
    let mut client = open(&url).await;
    let pid = wait_for_pid(&pid_file).await;

    // It never answers Open; the client gives up with Close.
    tokio::time::sleep(Duration::from_millis(200)).await;
    client.send(&ControlMessage::Close).await.unwrap();
    let closed_at = Instant::now();
    match next_message(&mut client).await {
        ControlMessage::Closed(c) => assert_eq!(c.reason, CloseReason::ClientClosed),
        other => panic!("expected Closed, got {other:?}"),
    }

    // It got Shutdown, ignored it, and survives the grace period.
    tokio::time::sleep(Duration::from_millis(2000).saturating_sub(closed_at.elapsed())).await;
    assert!(alive(pid), "killed before the 3 s grace period ended");
    let received = std::fs::read_to_string(&log).unwrap();
    let datagrams: Vec<&str> = received.lines().collect();
    assert_eq!(
        datagrams.first(),
        Some(&format!("00{version:02x}").as_str()),
        "IpcHello first: {received}"
    );
    assert!(datagrams[1].starts_with("0000"), "then Open: {received}");
    assert_eq!(datagrams.last(), Some(&"0003"), "then Shutdown: {received}");

    // Then SIGKILL, and the edge reaps it.
    while alive(pid) && closed_at.elapsed() < Duration::from_secs(5) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !alive(pid),
        "still running {:?} after Close",
        closed_at.elapsed()
    );
    assert!(closed_at.elapsed() >= Duration::from_millis(2900));
    let _ = stop.send(());
}

/// A keys socket for [`edge_with`]: the in-process keys service, behind a relay that answers the
/// edge's handshake at once and holds every later reply for `hold`.
async fn slow_keys(state: &Path, hold: Duration) -> salsa_ipc::IpcSocket {
    use salsa_ipc::keys::{FromKeys, ToKeys};
    use std::os::fd::AsFd as _;
    let keys = salsa_keys::in_process(state).unwrap();
    let (edge, ours) = salsa_ipc::IpcSocket::pair().unwrap();
    let ours = salsa_ipc::IpcSocket::from_owned(ours).unwrap();
    tokio::spawn(async move {
        keys.hello(salsa_ipc::Channel::Keys).await.unwrap();
        ours.hello(salsa_ipc::Channel::Keys).await.unwrap();
        let mut replies = 0;
        while let Ok(Some(request)) = ours.recv::<ToKeys>().await {
            keys.send(&request).await.unwrap();
            let Ok(Some((reply, fds))) = keys.recv_fds::<FromKeys>().await else {
                return;
            };
            // The first reply is the handshake's user CA.
            if replies > 0 {
                tokio::time::sleep(hold).await;
            }
            replies += 1;
            let fds: Vec<_> = fds.iter().map(|fd| fd.as_fd()).collect();
            if ours.send_fds(&reply, &fds).await.is_err() {
                return;
            }
        }
    });
    edge
}

/// Handling the client's `Open` took 1 s, ten heartbeats, while the keys process was slow; the
/// client sent nothing because the server sent no Ping meanwhile. The connection stays open, and
/// the client hears how the open ended (a 5 s fsync under load closed alice's terminal with
/// 4002).
#[tokio::test]
async fn a_slow_open_is_not_the_clients_silence() {
    let dir = tempfile::tempdir().unwrap();
    // flags 0, then postcard IpcHello { ipc_version: 1 }: the edge answers Error internal.
    let (script, _, _) = fake_adapter(dir.path(), &[0, 1]);
    let keys = slow_keys(&dir.path().join("state"), Duration::from_secs(1)).await;
    let (url, stop) = edge_with(dir.path(), script, keys, Duration::from_millis(100)).await;
    let mut client = open(&url).await;
    let started = Instant::now();
    match next_message(&mut client).await {
        ControlMessage::Error { code, .. } => assert_eq!(code, "internal"),
        other => panic!("expected Error, got {other:?}"),
    }
    assert!(
        started.elapsed() >= Duration::from_millis(900),
        "the open wasn't slow: {:?}",
        started.elapsed()
    );
    let _ = stop.send(());
}

/// Answers the server's Pings for `period`, and fails if the connection closes meanwhile.
async fn answer_pings_for(client: &mut Client, period: Duration) -> u32 {
    let deadline = tokio::time::Instant::now() + period;
    let mut pings = 0;
    loop {
        match tokio::time::timeout_at(deadline, client.recv()).await {
            Err(_) => return pings,
            Ok(Ok(Event::Message(ControlMessage::Ping { nonce }))) => {
                pings += 1;
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            Ok(Ok(Event::Message(ControlMessage::Pong { .. }))) => {}
            Ok(Ok(Event::Closed(code, reason))) => {
                panic!("the server closed the connection: {code:?} {reason}")
            }
            Ok(other) => panic!("unexpected {other:?}"),
        }
    }
}

/// The edge's process stopped for ten heartbeats, as when the host pauses the machine (README
/// §11), and sent no Ping meanwhile, so its client had nothing to answer: the pause isn't the
/// client's silence. A client that answers the Pings that follow stays connected (such pauses
/// closed healthy clients with 4002).
#[tokio::test]
async fn a_paused_edge_is_not_the_clients_silence() {
    let dir = tempfile::tempdir().unwrap();
    let (script, _, _) = fake_adapter(dir.path(), &[0, 1]);
    let keys = salsa_keys::in_process(&dir.path().join("state")).unwrap();
    let (url, stop) = edge_with(dir.path(), script, keys, Duration::from_millis(100)).await;
    let what = salsa_devkit::ticket::Launch::Open("dev-ssh".into());
    let mut client = Client::attach(&url, true, &what).await.unwrap();
    assert!(answer_pings_for(&mut client, Duration::from_millis(350)).await >= 2);
    // The test's runtime runs the edge too: blocking its thread stops both, as a paused machine
    // stops every process.
    std::thread::sleep(Duration::from_secs(1));
    assert!(answer_pings_for(&mut client, Duration::from_secs(1)).await >= 5);
    let _ = stop.send(());
}

/// A client that pings every heartbeat, as the browser does for its round trip, gets a Pong for
/// each and no Ping of the server's: an idle session carries one exchange a heartbeat, not two.
/// Once it stops pinging, the server's Pings resume and
/// keep it connected.
#[tokio::test]
async fn a_client_that_pings_gets_no_pings_of_the_servers() {
    let dir = tempfile::tempdir().unwrap();
    let (script, _, _) = fake_adapter(dir.path(), &[0, 1]);
    let keys = salsa_keys::in_process(&dir.path().join("state")).unwrap();
    let (url, stop) = edge_with(dir.path(), script, keys, Duration::from_millis(400)).await;
    let what = salsa_devkit::ticket::Launch::Open("dev-ssh".into());
    let mut client = Client::attach(&url, true, &what).await.unwrap();
    answer_pings_for(&mut client, Duration::from_millis(450)).await;
    // Pings a quarter of a heartbeat apart: the server's would wait 1.5 heartbeats after each.
    let (mut pings, mut pongs) = (0, 0);
    for nonce in 1..=10u64 {
        client.send(&ControlMessage::Ping { nonce }).await.unwrap();
        let next = tokio::time::Instant::now() + Duration::from_millis(100);
        loop {
            match tokio::time::timeout_at(next, client.recv()).await {
                Err(_) => break,
                Ok(Ok(Event::Message(ControlMessage::Ping { nonce }))) => {
                    pings += 1;
                    client.send(&ControlMessage::Pong { nonce }).await.unwrap();
                }
                Ok(Ok(Event::Message(ControlMessage::Pong { nonce: n }))) => {
                    assert_eq!(n, nonce);
                    pongs += 1;
                }
                Ok(other) => panic!("unexpected {other:?}"),
            }
        }
    }
    assert_eq!((pings, pongs), (0, 10));
    // Its Pings stopped: the server's own go out again, and answered, keep the connection.
    assert!(answer_pings_for(&mut client, Duration::from_millis(1500)).await >= 2);
    let _ = stop.send(());
}

/// A client that stops answering is still gone after three heartbeats, with 4002, while the edge
/// runs.
#[tokio::test]
async fn a_silent_client_is_still_closed_after_three_heartbeats() {
    let dir = tempfile::tempdir().unwrap();
    let (script, _, _) = fake_adapter(dir.path(), &[0, 1]);
    let keys = salsa_keys::in_process(&dir.path().join("state")).unwrap();
    let (url, stop) = edge_with(dir.path(), script, keys, Duration::from_millis(100)).await;
    let what = salsa_devkit::ticket::Launch::Open("dev-ssh".into());
    let mut client = Client::attach(&url, true, &what).await.unwrap();
    answer_pings_for(&mut client, Duration::from_millis(250)).await;
    let silent = Instant::now();
    let closed = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Event::Closed(code, reason) = client.recv().await.unwrap() {
                return (code, reason);
            }
        }
    })
    .await
    .expect("the silent client was never closed");
    assert_eq!(closed, (Some(4002), "heartbeat timeout".to_string()));
    let after = silent.elapsed();
    assert!(
        after >= Duration::from_millis(150) && after < Duration::from_millis(700),
        "closed after {after:?}"
    );
    let _ = stop.send(());
}
