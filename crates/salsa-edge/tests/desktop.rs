//! The edge's desktop sessions, with stand-ins for the
//! adapter and the display processes: a script that sends what this test writes for it, step by
//! step, and logs what the edge sends it.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use salsa_devkit::client::{Client, Event};
use salsa_devkit::ticket::Launch;
use salsa_edge::config::Config;
use salsa_edge::{Edge, EdgeConfig};
use salsa_ipc::encode::{FromEncode, Rung, ToEncode};
use salsa_ipc::frame::ToFrame;
use salsa_ipc::{DisplayOut, FromAdapter, ToAdapter};
use salsa_proto::control::{CloseReason, ControlMessage, Egress, Open, Role};
use salsa_proto::cursor::{CursorMessage, CursorShape};
use salsa_proto::display::{CODEC_ZSTD_RAW, Codec, DisplayMessage, EpochReason};
use salsa_proto::files::FilesMessage;
use salsa_proto::video::VideoMessage;

const WAIT: Duration = Duration::from_secs(10);

/// A stand-in for a desktop session's three processes: the supervisor starts it as
/// `adapter`, `frame` and `encode`, and each plays ROLE. It sends its channel's `IpcHello`, then,
/// for each N from 0, waits for DIR/ROLE-step-N.bin and sends its datagrams (each a 4-byte
/// big-endian length, then the bytes). It logs every datagram it receives, as hex, to
/// DIR/ROLE-received.log (each line in one write, so a kill leaves no part of one for the next
/// process's first line to follow), and its pid to DIR/ROLE.pid. While DIR/ROLE-stall exists it reads
/// nothing, and once DIR/ROLE-exit exists it exits with status 3.
fn fake_adapter(dir: &Path) -> PathBuf {
    let python = salsa_devkit::testenv::which("python3").expect("python3 is in the dev shell");
    let script = dir.join("fake-adapter");
    std::fs::write(
        &script,
        format!(
            "#!{python} -I\n\
             import os, select, socket, struct, sys, time\n\
             d = {dir:?}\n\
             role = sys.argv[1]\n\
             version = {{'adapter': {adapter}, 'frame': {frame}, 'encode': {encode}}}[role]\n\
             at = lambda name: os.path.join(d, role + name)\n\
             ipc = socket.socket(fileno=3)\n\
             open(at('.pid'), 'w').write(str(os.getpid()))\n\
             ipc.send(bytes([0, version]))\n\
             step = 0\n\
             deadline = time.time() + 60\n\
             while time.time() < deadline:\n\
             \x20   if os.path.exists(at('-exit')):\n\
             \x20       sys.exit(3)\n\
             \x20   reading = [] if os.path.exists(at('-stall')) else [ipc]\n\
             \x20   ready, _, _ = select.select(reading, [], [], 0.01)\n\
             \x20   if ready:\n\
             \x20       datagram = ipc.recv(65536)\n\
             \x20       if not datagram:\n\
             \x20           break\n\
             \x20       with open(at('-received.log'), 'ab', buffering=0) as f:\n\
             \x20           f.write(datagram.hex().encode() + b'\\n')\n\
             \x20   path = at('-step-%d.bin' % step)\n\
             \x20   if os.path.exists(path):\n\
             \x20       data = open(path, 'rb').read()\n\
             \x20       i = 0\n\
             \x20       while i < len(data):\n\
             \x20           n = struct.unpack('>I', data[i:i + 4])[0]\n\
             \x20           ipc.send(data[i + 4:i + 4 + n])\n\
             \x20           i += 4 + n\n\
             \x20       step += 1\n",
            python = python.display(),
            dir = dir.display().to_string(),
            adapter = salsa_ipc::IPC_VERSION,
            frame = salsa_ipc::frame::FRAME_IPC_VERSION,
            encode = salsa_ipc::encode::ENCODE_IPC_VERSION,
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

/// Writes `role`'s step `n`: it sends `messages`.
fn step_as<T: serde::Serialize>(dir: &Path, role: &str, n: u32, messages: &[T]) {
    let mut bytes = Vec::new();
    for m in messages {
        let encoded = salsa_ipc::encode(m).unwrap();
        for d in salsa_ipc::datagrams(&encoded) {
            bytes.extend_from_slice(&(d.len() as u32).to_be_bytes());
            bytes.extend_from_slice(&d);
        }
    }
    let tmp = dir.join(format!(".{role}-step-{n}.tmp"));
    std::fs::write(&tmp, bytes).unwrap();
    std::fs::rename(tmp, dir.join(format!("{role}-step-{n}.bin"))).unwrap();
}

/// Writes the adapter's step `n`.
fn step(dir: &Path, n: u32, messages: &[FromAdapter]) {
    step_as(dir, "adapter", n, messages);
}

/// Every message `role` has received from the edge so far, after the hello.
fn received_all<T: serde::de::DeserializeOwned>(dir: &Path, role: &str) -> Vec<T> {
    let log = std::fs::read_to_string(dir.join(format!("{role}-received.log"))).unwrap_or_default();
    let mut r = salsa_ipc::Reassembler::default();
    let mut out = Vec::new();
    for (i, line) in complete_lines(&log).enumerate() {
        let datagram = unhex(line);
        if let Some(m) = r.push(&datagram, false).unwrap()
            && i > 0
        {
            out.push(postcard::from_bytes(&m).unwrap());
        }
    }
    out
}

/// The messages of `role`'s processes, one after another, that decode as a `T`: each process's
/// hello, and what isn't a `T`, passed over.
fn received_by_any<T: serde::de::DeserializeOwned>(dir: &Path, role: &str) -> Vec<T> {
    let log = std::fs::read_to_string(dir.join(format!("{role}-received.log"))).unwrap_or_default();
    let mut r = salsa_ipc::Reassembler::default();
    complete_lines(&log)
        .filter_map(|line| r.push(&unhex(line), false).ok().flatten())
        .filter_map(|m| postcard::from_bytes(&m).ok())
        .collect()
}

/// The lines the stand-in has finished writing: a read during a long line's write may end in part
/// of one (an odd number of hex digits).
fn complete_lines(log: &str) -> std::str::Lines<'_> {
    log[..log.rfind('\n').map_or(0, |end| end + 1)].lines()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// Waits until `role` has received a message that `matches`.
async fn received_where<T: serde::de::DeserializeOwned + std::fmt::Debug>(
    dir: &Path,
    role: &str,
    what: &str,
    matches: impl Fn(&T) -> bool,
) -> T {
    let start = Instant::now();
    loop {
        let all = received_all::<T>(dir, role);
        if let Some(m) = all.into_iter().find(&matches) {
            return m;
        }
        assert!(
            start.elapsed() < WAIT,
            "{role} never got {what}: {:?}",
            received_all::<T>(dir, role)
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Waits until the stand-in adapter has received `message` from the edge.
async fn received(dir: &Path, message: &ToAdapter) {
    received_where::<ToAdapter>(dir, "adapter", &format!("{message:?}"), |m| m == message).await;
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

fn cursor(width: u16) -> DisplayOut {
    DisplayOut {
        channel: 4,
        message: CursorMessage::CursorShape(CursorShape {
            width,
            height: 1,
            hot_x: 0,
            hot_y: 0,
            pixels: vec![255; usize::from(width) * 4],
        })
        .encode(),
    }
}

fn epoch(epoch: u64, reason: EpochReason) -> [DisplayMessage; 2] {
    [
        DisplayMessage::Epoch { epoch, reason },
        DisplayMessage::CreateSurface {
            surface: 1,
            width: 64,
            height: 48,
        },
    ]
}

fn frame(n: u64) -> [DisplayMessage; 3] {
    [
        DisplayMessage::FrameBegin { frame: n },
        DisplayMessage::Codec(Codec {
            surface: 1,
            codec: CODEC_ZSTD_RAW,
            x: 0,
            y: 0,
            width: 1,
            height: 1,
            // Any bytes: the edge never decompresses.
            payload: vec![n as u8; 3],
        }),
        DisplayMessage::FrameEnd { frame: n },
    ]
}

/// What a client hears of the desktop.
#[derive(Debug, PartialEq)]
enum Heard {
    Display(DisplayMessage),
    Cursor(u16),
    Closed(CloseReason),
}

/// The client's next desktop event, answering pings; any other control message is returned.
async fn next(client: &mut Client) -> Result<Heard, Box<ControlMessage>> {
    loop {
        let event = tokio::time::timeout(WAIT, client.recv())
            .await
            .expect("an event in time")
            .unwrap();
        match event {
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            // The participant list, which these tests don't follow.
            Event::Message(ControlMessage::Pong { .. } | ControlMessage::Watchers(_)) => {}
            // The pointer's position, after pointer input; this test doesn't follow it.
            Event::Cursor(CursorMessage::CursorPosition { .. }) => {}
            Event::Message(ControlMessage::Closed(c)) => return Ok(Heard::Closed(c.reason)),
            Event::Message(m) => return Err(Box::new(m)),
            Event::Display(m, _) => return Ok(Heard::Display(m)),
            Event::Cursor(CursorMessage::CursorShape(s)) => return Ok(Heard::Cursor(s.width)),
            other => panic!("unexpected {other:?}"),
        }
    }
}

async fn heard(client: &mut Client, n: usize) -> Vec<Heard> {
    let mut got = Vec::new();
    for _ in 0..n {
        got.push(
            next(client)
                .await
                .unwrap_or_else(|m| panic!("unexpected {m:?}")),
        );
    }
    got
}

fn displayed(messages: &[DisplayMessage]) -> Vec<Heard> {
    messages.iter().cloned().map(Heard::Display).collect()
}

fn alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

#[tokio::test]
async fn desktop_viewers_start_at_an_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let targets = Config::parse(
        "[[target]]\nname = \"dev-vnc\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\nport = 5999\n",
        d,
    )
    .unwrap();
    let control =
        salsa_supervisor::in_process(salsa_supervisor::Adapters::new(fake_adapter(d))).unwrap();
    let supervisor = salsa_edge::Supervisor::connect(control).await.unwrap();
    let keys = salsa_edge::Keys::connect(salsa_keys::in_process(&d.join("state")).unwrap())
        .await
        .unwrap();
    let edge = Edge::bind(
        EdgeConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            state_dir: d.join("state"),
            web_root: Some(d.to_path_buf()),
            targets,
            dev: true,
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

    // The opener: Opened on channel 16, then the first Epoch and everything after it.
    let mut a = Client::attach(&url, true, &Launch::Open("dev-vnc".into()))
        .await
        .unwrap();
    // Over rects.
    a.send(&ControlMessage::Open(Open {
        video: Some(salsa_proto::video::VideoCodecs::ALL),
        target: "dev-vnc".into(),
        egress: Some(Egress::Rects),
        ..Open::default()
    }))
    .await
    .unwrap();
    let mut first = epoch(1, EpochReason::Start).to_vec();
    first.extend(frame(1));
    let mut batch = display(&first);
    batch.push(cursor(1));
    step(d, 0, &[FromAdapter::Opened, FromAdapter::Display(batch)]);
    let (session, a_viewer) = match next(&mut a).await.map_err(|m| *m) {
        Err(ControlMessage::Opened {
            session_id,
            channel,
            viewer_id,
        }) => {
            assert_eq!(channel, 16);
            (session_id, viewer_id)
        }
        other => panic!("expected Opened, got {other:?}"),
    };
    // Over WSS the cursor's channel goes ahead of the display's, as on WebTransport
    // (`src/wss.rs`).
    let mut want = vec![Heard::Cursor(1)];
    want.extend(displayed(&first));
    assert_eq!(heard(&mut a, 6).await, want);

    // A viewer joins: nothing of the display before the next Epoch, but cursors at once.
    let mut b = Client::attach(&url, true, &Launch::Join(session.clone()))
        .await
        .unwrap();
    b.send(&ControlMessage::Join {
        session_id: session.clone(),
        egress: Some(Egress::Rects),
        audio: None,
        pack: None,
        video: Some(salsa_proto::video::VideoCodecs::ALL),
    })
    .await
    .unwrap();
    let b_viewer = match next(&mut b).await.map_err(|m| *m) {
        Err(ControlMessage::Joined {
            channel,
            role,
            viewer_id,
            ..
        }) => {
            assert_eq!((channel, role), (16, Role::Viewer));
            viewer_id
        }
        other => panic!("expected Joined, got {other:?}"),
    };
    received(
        d,
        &ToAdapter::AddViewer {
            viewer_id: b_viewer,
        },
    )
    .await;
    let mut batch = display(&frame(2));
    batch.push(cursor(2));
    step(d, 1, &[FromAdapter::Display(batch)]);
    let mut want = vec![Heard::Cursor(2)];
    want.extend(displayed(&frame(2)));
    assert_eq!(heard(&mut a, 4).await, want);
    let mut refresh = epoch(2, EpochReason::Refresh).to_vec();
    refresh.extend(frame(3));
    step(d, 2, &[FromAdapter::Display(display(&refresh))]);
    let mut want = vec![Heard::Cursor(2)];
    want.extend(displayed(&refresh));
    assert_eq!(
        heard(&mut b, 6).await,
        want,
        "the viewer starts at the refresh"
    );
    assert_eq!(heard(&mut a, 5).await, displayed(&refresh));

    // The opener's connection drops, and it resumes: again nothing before the next Epoch.
    a.drop_connection();
    received(
        d,
        &ToAdapter::Detach {
            viewer_id: a_viewer.clone(),
        },
    )
    .await;
    let resume = Launch::Resume {
        session: session.clone(),
        viewer: a_viewer.clone(),
    };
    let mut a = Client::attach(&url, true, &resume).await.unwrap();
    a.send(&ControlMessage::Resume {
        session_id: session.clone(),
        viewer_id: a_viewer.clone(),
        last_seq: 0,
        egress: Some(Egress::Rects),
        display_seq: None,
        audio: None,
        pack: None,
        video: Some(salsa_proto::video::VideoCodecs::ALL),
    })
    .await
    .unwrap();
    match next(&mut a).await.map_err(|m| *m) {
        Err(ControlMessage::Resumed { channel, role, .. }) => {
            assert_eq!((channel, role), (16, Role::Controller));
        }
        other => panic!("expected Resumed, got {other:?}"),
    }
    received(
        d,
        &ToAdapter::Resume {
            viewer_id: a_viewer,
            last_seq: 0,
        },
    )
    .await;
    step(d, 3, &[FromAdapter::Display(display(&frame(4)))]);
    assert_eq!(heard(&mut b, 3).await, displayed(&frame(4)));
    let refresh = epoch(3, EpochReason::Refresh);
    step(d, 4, &[FromAdapter::Display(display(&refresh))]);
    assert_eq!(heard(&mut a, 2).await, displayed(&refresh));
    assert_eq!(heard(&mut b, 2).await, displayed(&refresh));

    // A display message that doesn't decode: the adapter is killed, and the session ends
    // adapter_failed for everyone.
    let pid: u32 = std::fs::read_to_string(d.join("adapter.pid"))
        .unwrap()
        .parse()
        .unwrap();
    let broken = DisplayOut {
        channel: 16,
        message: vec![2, 1, 1, 0],
    };
    step(d, 5, &[FromAdapter::Display(vec![broken])]);
    assert_eq!(
        heard(&mut a, 1).await,
        [Heard::Closed(CloseReason::AdapterFailed)]
    );
    assert_eq!(
        heard(&mut b, 1).await,
        [Heard::Closed(CloseReason::AdapterFailed)]
    );
    let start = Instant::now();
    while alive(pid) && start.elapsed() < Duration::from_secs(2) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!alive(pid), "the broken adapter is still running");
    let _ = stop.send(());
}

/// An edge with a `dev-vnc` and a `dev-rdp` target whose processes are [`fake_adapter`]s in
/// `d`: its SWP URL, and what stops it. `dev-rdp`'s vaulted password is in the vault.
async fn start_edge(d: &Path) -> (String, tokio::sync::oneshot::Sender<()>) {
    start_edge_with(d, |_| {}).await
}

/// [`start_edge`], with `tweak` applied to the edge's settings. It also has the terminal target
/// `dev-ssh`.
async fn start_edge_with(
    d: &Path,
    tweak: impl FnOnce(&mut EdgeConfig),
) -> (String, tokio::sync::oneshot::Sender<()>) {
    start_edge_targets(d, "", tweak).await
}

/// [`start_edge_with`], with `policy` (TOML keys, such as a clipboard policy) in the tables of
/// `dev-vnc` and `dev-rdp`.
async fn start_edge_targets(
    d: &Path,
    policy: &str,
    tweak: impl FnOnce(&mut EdgeConfig),
) -> (String, tokio::sync::oneshot::Sender<()>) {
    let targets = Config::parse(
        &format!(
            "[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = 22\n\
             user = \"dev\"\n\
             host_key_sha256 = \"SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"\n\n\
             [[target]]\nname = \"dev-vnc\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\nport = 5999\n\
             {policy}\n\
             [[target]]\nname = \"dev-rdp\"\nkind = \"rdp\"\nhost = \"127.0.0.1\"\nport = 3999\n\
             user = \"salsa\"\npassword_ref = \"dev-rdp-pw\"\nauth = \"ntlm\"\n\
             cert_sha256 = \"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"\n\
             {policy}\n"
        ),
        d,
    )
    .unwrap();
    salsa_keys::vault::FileSecretStore::open(&d.join("state"))
        .unwrap()
        .set(
            "dev-rdp-pw",
            &["dev-rdp".to_owned()],
            &salsa_ipc::Secret::new(b"rdp-password".to_vec()),
            true,
            0,
        )
        .unwrap();
    let control =
        salsa_supervisor::in_process(salsa_supervisor::Adapters::new(fake_adapter(d))).unwrap();
    let supervisor = salsa_edge::Supervisor::connect(control).await.unwrap();
    let keys = salsa_edge::Keys::connect(salsa_keys::in_process(&d.join("state")).unwrap())
        .await
        .unwrap();
    let mut config = EdgeConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        state_dir: d.join("state"),
        web_root: Some(d.to_path_buf()),
        targets,
        dev: true,
        ..EdgeConfig::default()
    };
    tweak(&mut config);
    let edge = Edge::bind(config, supervisor, keys).await.unwrap();
    let url = format!("wss://{}/swp", edge.local_addr().unwrap());
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(edge.serve(async {
        let _ = stopped.await;
    }));
    (url, stop)
}

/// Opens `dev-vnc` with `egress`, has the adapter open it with a first frame, and returns the
/// client, the session id and its viewer id.
async fn open_desktop(url: &str, d: &Path, egress: Option<Egress>) -> (Client, String, String) {
    open_target(url, d, "dev-vnc", egress, true).await
}

/// Opens `target` with `egress`, has the adapter open it with a first frame and, with `shape`, a
/// cursor, and returns the client, the session id and its viewer id.
async fn open_target(
    url: &str,
    d: &Path,
    target: &str,
    egress: Option<Egress>,
    shape: bool,
) -> (Client, String, String) {
    let mut a = Client::attach(url, true, &Launch::Open(target.into()))
        .await
        .unwrap();
    let (session_id, viewer_id) = open_target_on(&mut a, d, target, egress, shape).await;
    (a, session_id, viewer_id)
}

/// [`open_target`] on a `client` that is past `Welcome`: the session id and the viewer id.
async fn open_target_on(
    client: &mut Client,
    d: &Path,
    target: &str,
    egress: Option<Egress>,
    shape: bool,
) -> (String, String) {
    let open = Open {
        video: Some(salsa_proto::video::VideoCodecs::ALL),
        target: target.into(),
        egress,
        ..Open::default()
    };
    open_with(client, d, open, shape).await
}

/// Sends `open` on a `client` that is past `Welcome`, and plays the adapter's opening: the
/// session id and the viewer id.
async fn open_with(client: &mut Client, d: &Path, open: Open, shape: bool) -> (String, String) {
    client.send(&ControlMessage::Open(open)).await.unwrap();
    let mut first = epoch(1, EpochReason::Start).to_vec();
    first.extend(frame(1));
    let mut batch = display(&first);
    if shape {
        batch.push(cursor(1));
    }
    step(d, 0, &[FromAdapter::Opened, FromAdapter::Display(batch)]);
    match next(client).await.map_err(|m| *m) {
        Err(ControlMessage::Opened {
            session_id,
            channel,
            viewer_id,
        }) => {
            assert_eq!(channel, 16);
            (session_id, viewer_id)
        }
        other => panic!("expected Opened, got {other:?}"),
    }
}

/// Joins `session` as a viewer with `egress`: the client and its viewer id.
async fn join(url: &str, session: &str, egress: Option<Egress>) -> (Client, String) {
    let mut b = Client::attach(url, true, &Launch::Join(session.into()))
        .await
        .unwrap();
    b.send(&ControlMessage::Join {
        session_id: session.into(),
        egress,
        audio: None,
        pack: None,
        video: Some(salsa_proto::video::VideoCodecs::ALL),
    })
    .await
    .unwrap();
    match next(&mut b).await.map_err(|m| *m) {
        Err(ControlMessage::Joined {
            channel,
            role,
            viewer_id,
            ..
        }) => {
            assert_eq!((channel, role), (16, Role::Viewer));
            (b, viewer_id)
        }
        other => panic!("expected Joined, got {other:?}"),
    }
}

const CONFIG: &str = "avc1.42c00a";

fn config() -> FromEncode {
    FromEncode::Config {
        rung: salsa_ipc::encode::Rung::Native,
        codec: CONFIG.into(),
        width: 64,
        height: 48,
        picture_width: 64,
        picture_height: 48,
        color: salsa_ipc::encode::VideoColor::Bt709Full,
    }
}

fn au(frame: u64, key: bool, refine: bool, len: usize) -> FromEncode {
    FromEncode::Frame {
        coded: None,
        rung: salsa_ipc::encode::Rung::Native,
        frame,
        source: frame,
        key,
        layer: 0,
        refine,
        data: vec![frame as u8; len],
        droppable: false,
    }
}

/// [`config`] of `rung`.
fn config_on(rung: Rung) -> FromEncode {
    match config() {
        FromEncode::Config {
            codec,
            width,
            height,
            picture_width,
            picture_height,
            color,
            ..
        } => FromEncode::Config {
            rung,
            codec,
            width,
            height,
            picture_width,
            picture_height,
            color,
        },
        _ => unreachable!(),
    }
}

/// [`au`] of `rung`.
fn au_on(rung: Rung, frame: u64, key: bool, len: usize) -> FromEncode {
    match au(frame, key, false, len) {
        FromEncode::Frame {
            frame,
            source,
            key,
            layer,
            droppable,
            refine,
            data,
            ..
        } => FromEncode::Frame {
            coded: None,
            rung,
            frame,
            source,
            key,
            layer,
            droppable,
            refine,
            data,
        },
        _ => unreachable!(),
    }
}

/// How many `Keyframe`s of `rung` salsa encode has received.
fn keyframes_on(d: &Path, rung: Rung) -> usize {
    received_all::<ToEncode>(d, "encode")
        .iter()
        .filter(|m| **m == ToEncode::Keyframe { rung })
        .count()
}

/// Whether salsa encode has received a `Start` of `rung`.
fn started(d: &Path, rung: Rung) -> bool {
    received_all::<ToEncode>(d, "encode")
        .iter()
        .any(|m| matches!(m, ToEncode::Start { rung: r, .. } if *r == rung))
}

/// Waits until `what` holds.
async fn until(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < WAIT, "{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The next thing a client hears over V must be a `Still`: its reason and source.
async fn still(client: &mut Client) -> (salsa_proto::video::StillReason, u64) {
    loop {
        let event = tokio::time::timeout(WAIT, client.recv())
            .await
            .expect("an event in time")
            .unwrap();
        match event {
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            Event::Message(ControlMessage::Pong { .. } | ControlMessage::Watchers(_))
            | Event::Cursor(_) => {}
            Event::Video(VideoMessage::Still(s), _) => return (s.reason, s.source),
            other => panic!("expected a still, got {other:?}"),
        }
    }
}

/// salsa frame's still for request `id`, of frame `frame` (a 64 × 48 "JPEG": the edge reads only
/// its size).
fn still_answer(id: u64, frame: u64) -> salsa_ipc::frame::FromFrame {
    salsa_ipc::frame::FromFrame::Still(salsa_ipc::frame::Still {
        id,
        frame,
        surface: (64, 48),
        width: 64,
        height: 48,
        jpeg: Some(vec![0xFF, 0xD8, 0, 0xFF, 0xD9]),
    })
}

/// What a client hears over V: (frame, key) for a frame, (0, false) for a `VideoConfig`. The
/// `picture` notices are [`picture`]'s to read: here they pass.
async fn video(client: &mut Client) -> (u64, bool) {
    loop {
        let event = tokio::time::timeout(WAIT, client.recv())
            .await
            .expect("an event in time")
            .unwrap();
        match event {
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            Event::Message(ControlMessage::Pong { .. } | ControlMessage::Watchers(_))
            | Event::Cursor(_) => {}
            Event::Input(salsa_proto::input::InputMessage::Notice(n)) if n.kind == "picture" => {}
            Event::Video(VideoMessage::VideoConfig(c), _) => {
                assert_eq!(c.codec, CONFIG);
                assert_eq!((c.width, c.height), (64, 48));
                return (0, false);
            }
            Event::Video(VideoMessage::VideoFrame(f), _) => return (f.frame, f.key),
            other => panic!("unexpected {other:?} over V"),
        }
    }
}

/// The next `picture` notice a client hears (D6): its action.
async fn picture(client: &mut Client) -> salsa_proto::terminal::NoticeAction {
    loop {
        let event = tokio::time::timeout(WAIT, client.recv())
            .await
            .expect("an event in time")
            .unwrap();
        match event {
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            Event::Input(salsa_proto::input::InputMessage::Notice(n)) if n.kind == "picture" => {
                return n.action;
            }
            _ => {}
        }
    }
}

/// How many `Keyframe`s salsa encode has received.
fn keyframes(d: &Path) -> usize {
    received_all::<ToEncode>(d, "encode")
        .iter()
        .filter(|m| {
            **m == ToEncode::Keyframe {
                rung: salsa_ipc::encode::Rung::Native,
            }
        })
        .count()
}

/// Reads a client's events until `stop` fires, answering pings: a viewer that keeps up.
fn keep_up(
    mut client: Client,
) -> (
    tokio::sync::oneshot::Sender<()>,
    tokio::task::JoinHandle<Client>,
) {
    let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
    let reader = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut stopped => return client,
                event = client.recv() => {
                    if let Ok(Event::Message(ControlMessage::Ping { nonce })) = event {
                        client.send(&ControlMessage::Pong { nonce }).await.unwrap();
                    }
                }
            }
        }
    });
    (stop, reader)
}

/// A V viewer gets nothing before the cached `VideoConfig` and a key frame;
/// a join or resume over V asks for a key frame; rects viewers get the display stream, and only
/// they bring `AddViewer`; `Hold` follows the V viewers' queues across 64 KiB; and the frame
/// queue's crossings reach the adapter as `salsa-frame`.
#[tokio::test]
async fn v_viewers_start_at_a_key_frame() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge(d).await;

    // The opener, over V by default: the cursor, then nothing until the encoder's Config and
    // first key frame. The display stream goes to salsa frame instead, in order.
    let (mut a, session, a_viewer) = open_desktop(&url, d, None).await;
    let mut first = epoch(1, EpochReason::Start).to_vec();
    first.extend(frame(1));
    let want = ToFrame::Display(first.iter().map(DisplayMessage::encode).collect());
    received_where::<ToFrame>(d, "frame", "the first display batch", |m| *m == want).await;
    step_as(d, "encode", 0, &[config(), au(1, true, false, 100)]);
    assert_eq!(video(&mut a).await, (0, false), "the VideoConfig first");
    assert_eq!(video(&mut a).await, (1, true));
    step_as(d, "encode", 1, &[au(2, false, true, 10)]);
    assert_eq!(video(&mut a).await, (2, false));
    assert_eq!(keyframes(d), 0, "the opener needs no key frame");
    // salsa frame has composed frame 1: the hub's Done goes on to the adapter.
    step_as(
        d,
        "frame",
        0,
        &[salsa_ipc::frame::FromFrame::Done {
            frame: 1,
            width: 64,
            height: 48,
            changed: Vec::new(),
            refining: 0,
            blank: false,
        }],
    );
    received_where::<ToAdapter>(d, "adapter", "FramesDone 1", |m| {
        matches!(m, ToAdapter::FramesDone { frame: 1, .. })
    })
    .await;

    // A V viewer joins: salsa frame is asked for a still, which it gets first; then the
    // watch rung starts for it, and it gets that rung's Config and key frame. The adapter isn't
    // asked for a refresh, and the opener's native rung for nothing.
    let (mut b, b_viewer) = join(&url, &session, None).await;
    let asked = received_where::<ToFrame>(d, "frame", "a still request", |m| {
        matches!(m, ToFrame::Still { .. })
    })
    .await;
    let ToFrame::Still { id } = asked else {
        unreachable!()
    };
    assert!(!started(d, Rung::Watch), "the still first");
    step_as(d, "frame", 1, &[still_answer(id, 1)]);
    assert_eq!(
        still(&mut b).await,
        (salsa_proto::video::StillReason::Join, 1)
    );
    until("the watch rung's Start", || started(d, Rung::Watch)).await;
    step_as(
        d,
        "encode",
        2,
        &[
            config_on(Rung::Watch),
            au_on(Rung::Watch, 3, true, 100),
            au(4, false, false, 10),
        ],
    );
    assert_eq!(
        video(&mut a).await,
        (4, false),
        "the opener's stream goes on"
    );
    assert_eq!(
        video(&mut b).await,
        (0, false),
        "the watch rung's VideoConfig"
    );
    assert_eq!(
        video(&mut b).await,
        (3, true),
        "then its key frame, and nothing before"
    );
    assert_eq!(
        keyframes_on(d, Rung::Native),
        0,
        "the join asked the native rung nothing"
    );

    // A rects viewer joins: AddViewer brings the adapter's refresh, which only it gets.
    let (mut c, c_viewer) = join(&url, &session, Some(Egress::Rects)).await;
    received(
        d,
        &ToAdapter::AddViewer {
            viewer_id: c_viewer.clone(),
        },
    )
    .await;
    let mut refresh = epoch(2, EpochReason::Refresh).to_vec();
    refresh.extend(frame(2));
    let mut batch = display(&refresh);
    batch.push(cursor(2));
    step(d, 1, &[FromAdapter::Display(batch)]);
    // The cursor's channel ahead of the display's (`src/wss.rs`).
    let mut want = vec![Heard::Cursor(2)];
    want.extend(displayed(&refresh));
    assert_eq!(
        heard(&mut c, 6).await,
        want,
        "the rects viewer starts at the refresh"
    );
    // The V viewers got the cursor alone: their next video message is the next access unit.
    step_as(
        d,
        "encode",
        3,
        &[au(5, false, false, 10), au_on(Rung::Watch, 6, false, 10)],
    );
    assert_eq!(video(&mut a).await, (5, false));
    assert_eq!(video(&mut b).await, (6, false));
    let adapter = received_all::<ToAdapter>(d, "adapter");
    assert!(
        !adapter
            .iter()
            .any(|m| matches!(m, ToAdapter::AddViewer { viewer_id } if *viewer_id == b_viewer)),
        "a V viewer brought AddViewer: {adapter:?}"
    );

    // The opener drops and resumes over V: the kept still (the newest picture's) at once, then a
    // key frame of its native rung asked for (within 2 s of its last); the adapter isn't asked to
    // refresh, and nothing comes before the next key frame.
    a.drop_connection();
    received(
        d,
        &ToAdapter::Detach {
            viewer_id: a_viewer.clone(),
        },
    )
    .await;
    let resume = Launch::Resume {
        session: session.clone(),
        viewer: a_viewer.clone(),
    };
    let mut a = Client::attach(&url, true, &resume).await.unwrap();
    a.send(&ControlMessage::Resume {
        session_id: session.clone(),
        viewer_id: a_viewer.clone(),
        last_seq: 0,
        egress: None,
        display_seq: None,
        audio: None,
        pack: None,
        video: Some(salsa_proto::video::VideoCodecs::ALL),
    })
    .await
    .unwrap();
    match next(&mut a).await.map_err(|m| *m) {
        Err(ControlMessage::Resumed { channel, role, .. }) => {
            assert_eq!((channel, role), (16, Role::Controller));
        }
        other => panic!("expected Resumed, got {other:?}"),
    }
    assert_eq!(
        still(&mut a).await,
        (salsa_proto::video::StillReason::Join, 1)
    );
    until("the resume asked for no key frame", || {
        keyframes_on(d, Rung::Native) >= 1
    })
    .await;
    step_as(
        d,
        "encode",
        4,
        &[au_on(Rung::Watch, 7, false, 10), au(8, true, false, 100)],
    );
    assert_eq!(video(&mut b).await, (7, false));
    assert_eq!(video(&mut a).await, (0, false));
    assert_eq!(
        video(&mut a).await,
        (8, true),
        "the resumed viewer starts at the key frame"
    );
    let adapter = received_all::<ToAdapter>(d, "adapter");
    assert!(
        !adapter
            .iter()
            .any(|m| matches!(m, ToAdapter::Resume { .. })),
        "a V resume brought the adapter's refresh: {adapter:?}"
    );

    // The frame queue: salsa frame stops reading, so the edge's queue to it grows past 64 KiB
    // and the adapter hears salsa-frame's backpressure; once it reads again, the all-clear.
    c.send(&ControlMessage::Close).await.unwrap();
    std::fs::write(d.join("frame-stall"), "").unwrap();
    let big = |n: u64| {
        let mut f = frame(n);
        if let DisplayMessage::Codec(c) = &mut f[1] {
            c.payload = vec![n as u8; 200 * 1024];
        }
        FromAdapter::Display(display(&f))
    };
    for n in 0..8 {
        step(d, 2 + n, &[big(3 + u64::from(n))]);
    }
    let congested = received_where::<ToAdapter>(d, "adapter", "salsa-frame's backpressure", |m| {
        matches!(m, ToAdapter::ViewerBackpressure { viewer_id, .. } if viewer_id == "salsa-frame")
    })
    .await;
    assert!(
        matches!(congested, ToAdapter::ViewerBackpressure { queued_bytes, .. } if queued_bytes >= 65536),
        "{congested:?}"
    );
    std::fs::remove_file(d.join("frame-stall")).unwrap();
    received_where::<ToAdapter>(d, "adapter", "salsa-frame's all-clear", |m| {
        matches!(m, ToAdapter::ViewerBackpressure { viewer_id, queued_bytes } if viewer_id == "salsa-frame" && *queued_bytes < 65536)
    })
    .await;

    // Hold (the native rung's, by its one slot): the opener, not reading, holds its rung
    // once its queue reaches 64 KiB, and lets it go once it catches up. The watcher keeps up.
    let (b_stop, b_reader) = keep_up(b);
    let mut lagging = a;
    // The last Hold sent: every access unit here is over 64 KiB, so each one crosses for a moment
    // even while the opener keeps up. While it lags, it stays held.
    let last_hold = |d: &Path| {
        received_all::<ToEncode>(d, "encode")
            .into_iter()
            .rev()
            .find_map(|m| match m {
                ToEncode::Hold {
                    rung: salsa_ipc::encode::Rung::Native,
                    held,
                } => Some(held),
                _ => None,
            })
    };
    let mut n = 9;
    loop {
        assert!(n < 49, "40 access units of 512 KiB held nothing for good");
        step_as(
            d,
            "encode",
            5 + (n - 9) as u32,
            &[au(n, true, false, 512 * 1024)],
        );
        n += 1;
        tokio::time::sleep(Duration::from_millis(100)).await;
        if last_hold(d) == Some(true) {
            // Held still, half a second after the last access unit: the lagging viewer's.
            tokio::time::sleep(Duration::from_millis(500)).await;
            if last_hold(d) == Some(true) {
                break;
            }
        }
    }
    // It catches up: every access unit sent so far, then the all-clear.
    loop {
        let (frame, _) = video(&mut lagging).await;
        if frame == n - 1 {
            break;
        }
    }
    let start = Instant::now();
    while last_hold(d) != Some(false) {
        assert!(start.elapsed() < WAIT, "the hold never ended");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let _ = b_stop.send(());
    let _ = b_reader.await;
    let _ = stop.send(());
}

fn entries(state: &Path) -> Vec<salsa_control::audit::Entry> {
    salsa_control::Store::open(state)
        .unwrap()
        .audit_entries(0)
        .unwrap()
}

/// A display process that fails: salsa frame or salsa encode that keeps
/// exiting (each one started again exits too) is restarted until the bound, then gives every
/// viewer `Closed{display_failed}`, stops the adapter, and is audited.
#[tokio::test]
async fn display_failure_ends_the_session() {
    for process in ["frame", "encode"] {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let (url, stop) = start_edge(d).await;
        let (mut a, session, _) = open_desktop(&url, d, None).await;
        let (mut b, _) = join(&url, &session, Some(Egress::Rects)).await;
        // The session runs: the opener has its key frame.
        step_as(d, "encode", 0, &[config(), au(1, true, false, 10)]);
        assert_eq!(video(&mut a).await, (0, false), "{process}");
        assert_eq!(video(&mut a).await, (1, true), "{process}");
        std::fs::write(d.join(format!("{process}-exit")), "").unwrap();
        for client in [&mut a, &mut b] {
            let closed = closed_reason(client).await;
            assert_eq!(closed, CloseReason::DisplayFailed, "{process}");
        }
        // It was restarted first: new display processes started, and the adapter was asked for
        // an Epoch.
        received(d, &ToAdapter::NewEpoch).await;
        // The adapter was told to stop, as for any end.
        received(d, &ToAdapter::Shutdown).await;
        // Audited with the reason.
        let state = d.join("state");
        let start = Instant::now();
        loop {
            let closed = entries(&state)
                .into_iter()
                .find(|e| e.action == "session.closed" && e.subject == session);
            if let Some(e) = closed {
                assert_eq!(e.detail["reason"], "display_failed", "{process}: {e:?}");
                break;
            }
            assert!(start.elapsed() < WAIT, "{process}: no session.closed entry");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let _ = stop.send(());
    }
}

/// How the session ends for `client`: the reason of the `Closed` it hears, past what else it
/// hears (a restart's new video among it).
async fn closed_reason(client: &mut Client) -> CloseReason {
    loop {
        let event = tokio::time::timeout(WAIT, client.recv())
            .await
            .expect("an event in time")
            .unwrap();
        match event {
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            Event::Message(ControlMessage::Closed(c)) => return c.reason,
            _ => {}
        }
    }
}

/// SIGKILL to a VNC desktop's salsa frame doesn't end the session. The
/// edge asks the adapter for an Epoch, the new salsa frame gets the stream from it, and the
/// opener's V stream goes on from the new salsa encode's key frame, numbered on from the last
/// access unit it had. A bad `Frame` from the new salsa encode restarts the display again.
#[tokio::test]
async fn a_killed_salsa_frame_restarts_and_the_session_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge(d).await;
    let (mut a, _session, _) = open_desktop(&url, d, None).await;
    step_as(d, "encode", 0, &[config(), au(1, true, false, 10)]);
    assert_eq!(video(&mut a).await, (0, false));
    assert_eq!(video(&mut a).await, (1, true));
    // The new salsa encode starts at its step 0 again: it has nothing to say until the test
    // writes it.
    std::fs::remove_file(d.join("encode-step-0.bin")).unwrap();
    let pid = || std::fs::read_to_string(d.join("frame.pid")).unwrap_or_default();
    until("salsa frame wrote its pid", || !pid().trim().is_empty()).await;
    // Its pid comes before its first read: killed between them, it would never count as spoken to.
    until("the first salsa frame hears the edge", || {
        vnc_spawns(d) == 1
    })
    .await;
    let pid = pid();
    let killed = std::process::Command::new("kill")
        .args(["-KILL", pid.trim()])
        .status()
        .unwrap();
    assert!(killed.success());
    // The opener's picture is paused meanwhile, and its page is told (D6's notice).
    assert_eq!(
        picture(&mut a).await,
        salsa_proto::terminal::NoticeAction::Blocked
    );
    received(d, &ToAdapter::NewEpoch).await;
    until("the new salsa frame hears the edge", || vnc_spawns(d) == 2).await;
    // The adapter's refresh: its Epoch and repaint, then its answer.
    let mut refresh = epoch(2, EpochReason::Refresh).to_vec();
    refresh.extend(frame(2));
    step(
        d,
        1,
        &[
            FromAdapter::Display(display(&refresh)),
            FromAdapter::EpochAnswer { started: true },
        ],
    );
    step_as(d, "encode", 0, &[config(), au(1, true, false, 10)]);
    assert_eq!(video(&mut a).await, (0, false));
    assert_eq!(video(&mut a).await, (2, true), "numbered on from 1");

    // A bad access unit from the new salsa encode (its number 1 again): restarted again.
    step_as(d, "encode", 1, &[au(1, false, false, 10)]);
    let start = Instant::now();
    while received_all::<ToAdapter>(d, "adapter")
        .iter()
        .filter(|m| **m == ToAdapter::NewEpoch)
        .count()
        < 2
    {
        assert!(start.elapsed() < WAIT, "no second NewEpoch");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // The session never closed: the opener closes it.
    a.send(&ControlMessage::Close).await.unwrap();
    assert_eq!(closed_reason(&mut a).await, CloseReason::ClientClosed);
    let _ = stop.send(());
}

/// What a V viewer hears first: `Cursor(width)` for a cursor, `Video` for anything over V.
#[derive(Debug, PartialEq)]
enum First {
    Cursor(u16),
    Video,
}

async fn first_v(client: &mut Client) -> First {
    loop {
        let event = tokio::time::timeout(WAIT, client.recv())
            .await
            .expect("an event in time")
            .unwrap();
        match event {
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            Event::Message(ControlMessage::Pong { .. } | ControlMessage::Watchers(_)) => {}
            // The pointer's position, after the last shape; this test doesn't follow it.
            Event::Cursor(CursorMessage::CursorPosition { .. }) => {}
            Event::Cursor(CursorMessage::CursorShape(s)) => return First::Cursor(s.width),
            Event::Video(..) => return First::Video,
            other => panic!("unexpected {other:?} over V"),
        }
    }
}

/// The next control message a client hears that isn't a ping, a pong or a picture.
async fn next_control(client: &mut Client) -> ControlMessage {
    loop {
        let event = tokio::time::timeout(WAIT, client.recv())
            .await
            .expect("an event in time")
            .unwrap();
        match event {
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            Event::Message(ControlMessage::Pong { .. } | ControlMessage::Watchers(_)) => {}
            Event::Message(m) => return m,
            _ => {}
        }
    }
}

/// How many `salsa frame` stand-ins the edge has spoken to: one per desktop session spawned with
/// display processes. Each logs the edge's hello first, and the processes share the log.
fn vnc_spawns(d: &Path) -> usize {
    let log = std::fs::read_to_string(d.join("frame-received.log")).unwrap_or_default();
    let hello = log.lines().next();
    log.lines().filter(|l| Some(*l) == hello).count()
}

/// With `[budget] desktops` taken, a person's desktop open is refused
/// `at_capacity`, with its message, and nothing spawns; the connection stays open. A lean session
/// takes no place. A place is free again once its session's display processes exit, and when an
/// open fails.
#[tokio::test]
async fn desktop_opens_beyond_the_budget_are_refused_at_capacity() {
    let budget = |c: &mut EdgeConfig| {
        c.targets.budget = salsa_edge::config::Budget {
            desktops: 1,
            encode_units: 36,
            lean_launch: true,
        };
        // dev-rdp's class is lean; dev-vnc's sessions are full.
        let rdp = c.targets.targets.iter_mut().find(|t| t.name == "dev-rdp");
        rdp.unwrap().rdp_class = salsa_control::inventory::RdpClass::Lean;
    };
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge_with(d, budget).await;
    let (mut a, _, _) = open_desktop(&url, d, None).await;
    until("salsa frame hears the edge", || vnc_spawns(d) == 1).await;
    // Every place is taken: refused, and nothing spawns.
    let mut b = Client::attach(&url, true, &Launch::Open("dev-vnc".into()))
        .await
        .unwrap();
    b.send(&ControlMessage::Open(Open {
        video: Some(salsa_proto::video::VideoCodecs::ALL),
        target: "dev-vnc".into(),
        ..Open::default()
    }))
    .await
    .unwrap();
    match next_control(&mut b).await {
        ControlMessage::Error { code, message } => {
            assert_eq!(code, "at_capacity");
            assert_eq!(
                message.as_deref(),
                Some(
                    "the server runs its most desktop sessions at once ([budget] desktops = 1); \
                     try again later"
                )
            );
        }
        other => panic!("expected at_capacity, got {other:?}"),
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(vnc_spawns(d), 1, "nothing spawned");
    // A lean session takes no place: it opens.
    let lean = Open {
        video: Some(salsa_proto::video::VideoCodecs::ALL),
        target: "dev-rdp".into(),
        egress: Some(Egress::Passthrough),
        ..Open::default()
    };
    let mut l = Client::attach(&url, true, &Launch::Open("dev-rdp".into()))
        .await
        .unwrap();
    let _ = open_with(&mut l, d, lean, false).await;
    drop(b);
    // The open session's display processes keep exiting, past their restarts: its place is
    // free, and a new open works.
    std::fs::write(d.join("frame-exit"), "").unwrap();
    loop {
        if let ControlMessage::Closed(c) = next_control(&mut a).await {
            assert_eq!(c.reason, CloseReason::DisplayFailed);
            break;
        }
    }
    std::fs::remove_file(d.join("frame-exit")).unwrap();
    // Each restart's salsa frame spoke to the edge too.
    let spawned = vnc_spawns(d);
    let (_c, _, _) = open_desktop(&url, d, None).await;
    until("the second session's salsa frame hears the edge", || {
        vnc_spawns(d) == spawned + 1
    })
    .await;
    let _ = stop.send(());

    // An open that fails frees its place: the next open fails as the target does, not
    // at_capacity.
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge_with(d, budget).await;
    step(
        d,
        0,
        &[FromAdapter::Failed {
            code: salsa_ipc::FailCode::TargetUnreachable,
            message: "no route".into(),
        }],
    );
    for _ in 0..2 {
        let mut e = Client::attach(&url, true, &Launch::Open("dev-vnc".into()))
            .await
            .unwrap();
        e.send(&ControlMessage::Open(Open {
            video: Some(salsa_proto::video::VideoCodecs::ALL),
            target: "dev-vnc".into(),
            ..Open::default()
        }))
        .await
        .unwrap();
        match next_control(&mut e).await {
            ControlMessage::Error { code, .. } => assert_eq!(code, "target_unreachable"),
            other => panic!("expected the target's failure, got {other:?}"),
        }
    }
    until("both opens' salsa frames hear the edge", || {
        vnc_spawns(d) == 2
    })
    .await;
    let _ = stop.send(());
}

/// With `[budget] desktops` taken, a person's passthrough open of a `full` rdp
/// target opens lean (its adapter told so, and no display process spawns, nor a place taken),
/// where `[budget] lean_launch` allows it. A V open of it, a vnc open and, with `lean_launch =
/// false`, the passthrough open are refused `at_capacity`, and nothing spawns.
#[tokio::test]
async fn a_full_rdp_desktop_opens_lean_when_the_budget_has_no_place() {
    let budget = |lean_launch: bool| {
        move |c: &mut EdgeConfig| {
            c.targets.budget = salsa_edge::config::Budget {
                desktops: 1,
                encode_units: 36,
                lean_launch,
            };
        }
    };
    async fn refused(url: &str, target: &str, egress: Option<Egress>) {
        let mut b = Client::attach(url, true, &Launch::Open(target.into()))
            .await
            .unwrap();
        b.send(&ControlMessage::Open(Open {
            video: Some(salsa_proto::video::VideoCodecs::ALL),
            target: target.into(),
            egress,
            ..Open::default()
        }))
        .await
        .unwrap();
        match next_control(&mut b).await {
            ControlMessage::Error { code, .. } => assert_eq!(code, "at_capacity", "{target}"),
            other => panic!("{target}: expected at_capacity, got {other:?}"),
        }
    }
    let lean_rdp = |m: &ToAdapter| matches!(m, ToAdapter::OpenRdp { lean: true, .. });

    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge_with(d, budget(true)).await;
    let (_a, _, _) = open_desktop(&url, d, None).await;
    until("salsa frame hears the edge", || vnc_spawns(d) == 1).await;
    refused(&url, "dev-vnc", None).await;
    refused(&url, "dev-rdp", Some(Egress::V)).await;
    // dev-rdp's class is full: over passthrough it opens lean, its adapter told so.
    let (_l, _, _) = open_target(&url, d, "dev-rdp", Some(Egress::Passthrough), false).await;
    until("the rdp adapter is told it is lean", || {
        received_by_any::<ToAdapter>(d, "adapter")
            .iter()
            .any(lean_rdp)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(vnc_spawns(d), 1, "no display process for the lean session");
    let _ = stop.send(());

    // `lean_launch = false`: refused, as before.
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge_with(d, budget(false)).await;
    let (_a, _, _) = open_desktop(&url, d, None).await;
    until("salsa frame hears the edge", || vnc_spawns(d) == 1).await;
    refused(&url, "dev-rdp", Some(Egress::Passthrough)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !received_by_any::<ToAdapter>(d, "adapter")
            .iter()
            .any(|m| matches!(m, ToAdapter::OpenRdp { .. })),
        "no rdp adapter opened"
    );
    assert_eq!(vnc_spawns(d), 1);
    let _ = stop.send(());
}

/// A failed open's `Error` names the certificate a target presented, for its admin to pin:
/// `certificate_mismatch` carries `presented SHA256HEX` and nothing else of the
/// adapter's message; a `target_unsupported` whose host draws with what Salsa doesn't relay,
/// `drawing` (Legacy RDP hosts); another failure, a certificate that isn't the target's own (a KDC
/// proxy's), one its CA didn't sign for it, or NLA's refusal, carries no message.
#[tokio::test]
async fn a_failed_open_names_the_certificate_the_target_presented() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge(d).await;
    let sha = "0123456789abcdef".repeat(4);
    let failures = [
        (
            salsa_ipc::FailCode::CertificateMismatch,
            format!(
                "the VNC server's certificate can't be checked: the target has no cert_sha256 or \
                 cert_ca. It presented {sha}; pin that if it is the server's"
            ),
            Some(format!("presented {sha}")),
        ),
        // A target's CA that didn't sign the certificate for its host: there is no pin to offer.
        (
            salsa_ipc::FailCode::CertificateMismatch,
            "the VNC server's certificate doesn't verify by the target's CA (cert_ca) for \
             vnc.lan: NotValidForName"
                .to_owned(),
            None,
        ),
        (
            salsa_ipc::FailCode::CertificateMismatch,
            format!(
                "the KDC proxy https://kdc/'s certificate isn't the target's pin: its SHA-256 is {sha}"
            ),
            None,
        ),
        (
            salsa_ipc::FailCode::TargetUnreachable,
            format!("10.1.2.3: presented {sha}"),
            None,
        ),
        (
            salsa_ipc::FailCode::TargetUnsupported,
            salsa_ipc::unsupported(
                salsa_ipc::UNSUPPORTED_DRAWING,
                "the RDP server sent drawing orders, which Salsa doesn't advertise",
            ),
            Some("drawing".to_owned()),
        ),
        (
            salsa_ipc::FailCode::TargetUnsupported,
            "the RDP server doesn't offer NLA: legacy: no".to_owned(),
            None,
        ),
    ];
    // Each open's adapter starts at its step 0: rewritten for each, once the last one has read it.
    for (code, message, said) in failures {
        step(d, 0, &[FromAdapter::Failed { code, message }]);
        let mut c = Client::attach(&url, true, &Launch::Open("dev-vnc".into()))
            .await
            .unwrap();
        c.send(&ControlMessage::Open(Open {
            video: Some(salsa_proto::video::VideoCodecs::ALL),
            target: "dev-vnc".into(),
            ..Open::default()
        }))
        .await
        .unwrap();
        match next_control(&mut c).await {
            ControlMessage::Error { code: got, message } => {
                assert_eq!(got, code.as_str());
                assert_eq!(message, said, "{got}");
            }
            other => panic!("expected {}, got {other:?}", code.as_str()),
        }
    }
    let _ = stop.send(());
}

/// A V slot that joins or resumes gets the session's last `CursorShape`
/// before any video message; rects slots get the adapter's refresh, and nothing extra.
#[tokio::test]
async fn v_viewers_get_the_current_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge(d).await;
    let (mut a, session, _) = open_desktop(&url, d, None).await;
    assert_eq!(
        first_v(&mut a).await,
        First::Cursor(1),
        "the opener's cursor"
    );
    // A newer shape replaces it.
    step(d, 1, &[FromAdapter::Display(vec![cursor(3)])]);
    assert_eq!(first_v(&mut a).await, First::Cursor(3));
    step_as(d, "encode", 0, &[config(), au(1, true, false, 100)]);
    assert_eq!(first_v(&mut a).await, First::Video);

    // A V viewer joins: the last shape at once, before the cached Config and the key frame.
    let (mut b, b_viewer) = join(&url, &session, None).await;
    assert_eq!(
        first_v(&mut b).await,
        First::Cursor(3),
        "the joiner's cursor"
    );
    // (a joiner is on the watch rung, which starts for it.)
    until("the watch rung's Start", || started(d, Rung::Watch)).await;
    step_as(
        d,
        "encode",
        1,
        &[config_on(Rung::Watch), au_on(Rung::Watch, 2, true, 100)],
    );
    assert_eq!(video(&mut b).await, (0, false));
    assert_eq!(video(&mut b).await, (2, true));

    // It drops and resumes over V: the shape again, first.
    b.drop_connection();
    received(
        d,
        &ToAdapter::Detach {
            viewer_id: b_viewer.clone(),
        },
    )
    .await;
    let resume = Launch::Resume {
        session: session.clone(),
        viewer: b_viewer.clone(),
    };
    let mut b = Client::attach(&url, true, &resume).await.unwrap();
    b.send(&ControlMessage::Resume {
        session_id: session.clone(),
        viewer_id: b_viewer,
        last_seq: 0,
        egress: None,
        display_seq: None,
        audio: None,
        pack: None,
        video: Some(salsa_proto::video::VideoCodecs::ALL),
    })
    .await
    .unwrap();
    assert!(matches!(
        next(&mut b).await.map_err(|m| *m),
        Err(ControlMessage::Resumed { .. })
    ));
    assert_eq!(
        first_v(&mut b).await,
        First::Cursor(3),
        "the resumer's cursor"
    );

    // A rects viewer gets the adapter's refresh, and no cursor ahead of it.
    let (mut c, c_viewer) = join(&url, &session, Some(Egress::Rects)).await;
    received(
        d,
        &ToAdapter::AddViewer {
            viewer_id: c_viewer,
        },
    )
    .await;
    let mut refresh = epoch(2, EpochReason::Refresh).to_vec();
    refresh.extend(frame(2));
    step(d, 2, &[FromAdapter::Display(display(&refresh))]);
    assert_eq!(
        heard(&mut c, 5).await,
        displayed(&refresh),
        "the rects viewer starts at the refresh, with nothing extra"
    );
    let _ = stop.send(());

    // A session with no shape yet sends none: the joiner's first message is video.
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge(d).await;
    let (_a, session, _) = open_target(&url, d, "dev-vnc", None, false).await;
    let (mut b, _) = join(&url, &session, None).await;
    until("the watch rung's Start", || started(d, Rung::Watch)).await;
    step_as(
        d,
        "encode",
        0,
        &[config_on(Rung::Watch), au_on(Rung::Watch, 1, true, 100)],
    );
    assert_eq!(first_v(&mut b).await, First::Video, "no shape, no cursor");
    let _ = stop.send(());
}

/// `salsa frame`'s `Done` reaches the adapter as `FramesDone`; the
/// controller's `Scancode` reaches it, and `salsa encode` hears of it (`Input`); a viewer's gets
/// `not_controller`.
#[tokio::test]
async fn frames_done_and_scancodes_reach_the_adapter() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge(d).await;
    let (mut a, session, _) = open_target(&url, d, "dev-rdp", None, true).await;
    step_as(
        d,
        "frame",
        0,
        &[salsa_ipc::frame::FromFrame::Done {
            frame: 1,
            width: 1024,
            height: 768,
            changed: Vec::new(),
            refining: 0,
            blank: false,
        }],
    );
    // `render_ms` is salsa frame's time, real here: any.
    received_where::<ToAdapter>(d, "adapter", "FramesDone 1", |m| {
        matches!(
            m,
            ToAdapter::FramesDone {
                frame: 1,
                queue_bytes: 0,
                ..
            }
        )
    })
    .await;
    step_as(
        d,
        "frame",
        1,
        &[salsa_ipc::frame::FromFrame::Done {
            frame: 7,
            width: 1024,
            height: 768,
            changed: Vec::new(),
            refining: 0,
            blank: false,
        }],
    );
    // `render_ms` is salsa frame's time, real here: any.
    received_where::<ToAdapter>(d, "adapter", "FramesDone 7", |m| {
        matches!(
            m,
            ToAdapter::FramesDone {
                frame: 7,
                queue_bytes: 0,
                ..
            }
        )
    })
    .await;

    for (code, down) in [(0x1E, true), (0xE04B, true), (0x1E, false)] {
        a.send_input(&salsa_proto::input::InputMessage::Scancode { code, down })
            .await
            .unwrap();
        received(d, &ToAdapter::Scancode { code, down }).await;
    }
    // salsa encode hears of a person's input, at most once per 50 ms, so that its native rung
    // sends every picture while there is some.
    let inputs = || {
        received_all::<ToEncode>(d, "encode")
            .iter()
            .filter(|m| **m == ToEncode::Input)
            .count()
    };
    until("salsa encode hears of the input", || inputs() >= 1).await;
    let (mut b, _) = join(&url, &session, None).await;
    b.send_input(&salsa_proto::input::InputMessage::Scancode {
        code: 0x30,
        down: true,
    })
    .await
    .unwrap();
    loop {
        match next(&mut b).await.map_err(|m| *m) {
            Err(ControlMessage::Error { code, .. }) => {
                assert_eq!(code, "not_controller");
                break;
            }
            Ok(Heard::Cursor(_)) => {}
            other => panic!("expected not_controller, got {other:?}"),
        }
    }
    let adapter = received_all::<ToAdapter>(d, "adapter");
    assert!(
        !adapter
            .iter()
            .any(|m| matches!(m, ToAdapter::Scancode { code: 0x30, .. })),
        "a viewer's key reached the adapter: {adapter:?}"
    );
    let _ = stop.send(());
}

/// The controller's `Sync` reaches the adapter as `ToAdapter::Sync`, in order
/// with its keys; a viewer's gets `not_controller` and never reaches it. The `Open`'s `keyboard`
/// reaches the adapter's `OpenRdp`.
#[tokio::test]
async fn sync_reaches_the_adapter_from_the_controller_only() {
    use salsa_proto::input::InputMessage;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge(d).await;
    let mut a = Client::attach(&url, true, &Launch::Open("dev-rdp".into()))
        .await
        .unwrap();
    let open = Open {
        video: Some(salsa_proto::video::VideoCodecs::ALL),
        target: "dev-rdp".into(),
        keyboard: Some("de".into()),
        ..Open::default()
    };
    let (session, _) = open_with(&mut a, d, open, true).await;
    let opened = received_where::<ToAdapter>(d, "adapter", "OpenRdp", |m| {
        matches!(m, ToAdapter::OpenRdp { .. })
    })
    .await;
    assert!(
        matches!(
            opened,
            ToAdapter::OpenRdp {
                keyboard: Some(salsa_ipc::layout::KeyboardLayout::De),
                ..
            }
        ),
        "{opened:?}"
    );

    // The controller's: a key, the Sync, a key, another Sync, in that order.
    let sent = [
        InputMessage::Scancode {
            code: 0x1E,
            down: true,
        },
        InputMessage::Sync { locks: 4 },
        InputMessage::Scancode {
            code: 0x1E,
            down: false,
        },
        InputMessage::Sync { locks: 0 },
    ];
    for m in &sent {
        a.send_input(m).await.unwrap();
    }
    received(d, &ToAdapter::Sync { locks: 0 }).await;
    let order: Vec<ToAdapter> = received_all::<ToAdapter>(d, "adapter")
        .into_iter()
        .filter(|m| matches!(m, ToAdapter::Scancode { .. } | ToAdapter::Sync { .. }))
        .collect();
    assert_eq!(
        order,
        [
            ToAdapter::Scancode {
                code: 0x1E,
                down: true
            },
            ToAdapter::Sync { locks: 4 },
            ToAdapter::Scancode {
                code: 0x1E,
                down: false
            },
            ToAdapter::Sync { locks: 0 },
        ]
    );

    // A viewer's.
    let (mut b, _) = join(&url, &session, None).await;
    b.send_input(&InputMessage::Sync { locks: 2 })
        .await
        .unwrap();
    loop {
        match next(&mut b).await.map_err(|m| *m) {
            Err(ControlMessage::Error { code, .. }) => {
                assert_eq!(code, "not_controller");
                break;
            }
            Ok(Heard::Cursor(_)) => {}
            other => panic!("expected not_controller, got {other:?}"),
        }
    }
    // The controller's next Sync still goes, and the viewer's never did.
    a.send_input(&InputMessage::Sync { locks: 1 })
        .await
        .unwrap();
    received(d, &ToAdapter::Sync { locks: 1 }).await;
    let adapter = received_all::<ToAdapter>(d, "adapter");
    assert!(
        !adapter
            .iter()
            .any(|m| matches!(m, ToAdapter::Sync { locks: 2 })),
        "a viewer's Sync reached the adapter: {adapter:?}"
    );
    let _ = stop.send(());
}

/// The controller's `Resize` reaches a person's rdp adapter as
/// `ToAdapter::DesktopResize`, as it came, after the `OpenRdp` that carried `Open.scale`; a
/// viewer's gets `not_controller` and reaches nothing. An agent's session's is dropped even from
/// its lease holder: the hub's test, `desktop_resize_never_reaches_an_agents_desktop_even_from_its_
/// lease_holder` in `src/resize_tests.rs`, where a watched agent's desktop can be built.
#[tokio::test]
async fn desktop_resize_reaches_a_persons_desktop_adapter_from_its_controller_alone() {
    use salsa_proto::input::InputMessage;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge(d).await;
    let mut a = Client::attach(&url, true, &Launch::Open("dev-rdp".into()))
        .await
        .unwrap();
    let open = Open {
        video: Some(salsa_proto::video::VideoCodecs::ALL),
        target: "dev-rdp".into(),
        size: Some([2560, 1600]),
        scale: Some(200),
        ..Open::default()
    };
    let (session, _) = open_with(&mut a, d, open, true).await;
    let opened = received_where::<ToAdapter>(d, "adapter", "OpenRdp", |m| {
        matches!(m, ToAdapter::OpenRdp { .. })
    })
    .await;
    assert!(
        matches!(
            opened,
            ToAdapter::OpenRdp {
                width: 2560,
                height: 1600,
                scale: Some(200),
                ..
            }
        ),
        "{opened:?}"
    );

    // The controller's, in order with its keys.
    let resize = |width: u16, scale: u16| InputMessage::Resize {
        width,
        height: 900,
        scale,
    };
    let desktop_resize = |width: u16, scale: u16| ToAdapter::DesktopResize {
        width,
        height: 900,
        scale,
    };
    a.send_input(&resize(1600, 150)).await.unwrap();
    a.send_input(&InputMessage::Scancode {
        code: 0x1E,
        down: true,
    })
    .await
    .unwrap();
    a.send_input(&resize(1400, 100)).await.unwrap();
    received(d, &desktop_resize(1400, 100)).await;
    let order: Vec<ToAdapter> = received_all::<ToAdapter>(d, "adapter")
        .into_iter()
        .filter(|m| {
            matches!(
                m,
                ToAdapter::DesktopResize { .. } | ToAdapter::Scancode { .. }
            )
        })
        .collect();
    assert_eq!(
        order,
        [
            desktop_resize(1600, 150),
            ToAdapter::Scancode {
                code: 0x1E,
                down: true
            },
            desktop_resize(1400, 100),
        ]
    );

    // A viewer's.
    let (mut b, _) = join(&url, &session, None).await;
    b.send_input(&resize(1200, 200)).await.unwrap();
    loop {
        match next(&mut b).await.map_err(|m| *m) {
            Err(ControlMessage::Error { code, .. }) => {
                assert_eq!(code, "not_controller");
                break;
            }
            Ok(Heard::Cursor(_)) => {}
            other => panic!("expected not_controller, got {other:?}"),
        }
    }
    // The controller's next still goes, and the viewer's never did.
    a.send_input(&resize(1800, 100)).await.unwrap();
    received(d, &desktop_resize(1800, 100)).await;
    let adapter = received_all::<ToAdapter>(d, "adapter");
    assert!(
        !adapter
            .iter()
            .any(|m| matches!(m, ToAdapter::DesktopResize { width: 1200, .. })),
        "a viewer's Resize reached the adapter: {adapter:?}"
    );
    let _ = stop.send(());
}

/// An `Open`, a `Join` and a `Resume` of an rdp session with `egress:
/// rects` get `egress_unsupported`: the `Open` starts no adapter, and nothing attaches.
/// An `Open` with `egress: passthrough` opens, and its connection gets the display stream on
/// channel 16; a resume of its slot is served V.
#[tokio::test]
async fn rdp_sessions_refuse_rects() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge(d).await;
    let error = |m: Result<Heard, Box<ControlMessage>>| match m.map_err(|m| *m) {
        Err(ControlMessage::Error { code, .. }) => code,
        other => panic!("expected an Error, got {other:?}"),
    };

    let mut r = Client::attach(&url, true, &Launch::Open("dev-rdp".into()))
        .await
        .unwrap();
    r.send(&ControlMessage::Open(Open {
        video: Some(salsa_proto::video::VideoCodecs::ALL),
        target: "dev-rdp".into(),
        egress: Some(Egress::Rects),
        ..Open::default()
    }))
    .await
    .unwrap();
    assert_eq!(error(next(&mut r).await), "egress_unsupported");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !d.join("adapter.pid").exists(),
        "a refused open started an adapter"
    );

    // The open over passthrough works, with the adapter's display stream on channel 16; a join
    // with rects is refused, and brings no AddViewer.
    let (mut a, session, a_viewer) =
        open_target(&url, d, "dev-rdp", Some(Egress::Passthrough), true).await;
    // The cursor's shape first: its channel goes ahead of the display's (`src/wss.rs`).
    assert!(matches!(next(&mut a).await, Ok(Heard::Cursor(1))));
    match next(&mut a).await {
        Ok(Heard::Display(m)) => assert!(
            matches!(
                m,
                salsa_proto::display::DisplayMessage::Epoch { epoch: 1, .. }
            ),
            "{m:?}"
        ),
        other => panic!("expected the display stream's Epoch, got {other:?}"),
    }
    let mut j = Client::attach(&url, true, &Launch::Join(session.clone()))
        .await
        .unwrap();
    j.send(&ControlMessage::Join {
        session_id: session.clone(),
        egress: Some(Egress::Rects),
        audio: None,
        pack: None,
        video: Some(salsa_proto::video::VideoCodecs::ALL),
    })
    .await
    .unwrap();
    assert_eq!(error(next(&mut j).await), "egress_unsupported");

    // A resume with rects of the opener's slot is refused, and the slot stays as it was: a
    // resume over V then takes it.
    a.drop_connection();
    received(
        d,
        &ToAdapter::Detach {
            viewer_id: a_viewer.clone(),
        },
    )
    .await;
    let resume = Launch::Resume {
        session: session.clone(),
        viewer: a_viewer.clone(),
    };
    let mut r2 = Client::attach(&url, true, &resume).await.unwrap();
    r2.send(&ControlMessage::Resume {
        session_id: session.clone(),
        viewer_id: a_viewer.clone(),
        last_seq: 0,
        egress: Some(Egress::Rects),
        display_seq: None,
        audio: None,
        pack: None,
        video: Some(salsa_proto::video::VideoCodecs::ALL),
    })
    .await
    .unwrap();
    assert_eq!(error(next(&mut r2).await), "egress_unsupported");
    let mut r3 = Client::attach(&url, true, &resume).await.unwrap();
    r3.send(&ControlMessage::Resume {
        session_id: session,
        viewer_id: a_viewer,
        last_seq: 0,
        egress: None,
        display_seq: None,
        audio: None,
        pack: None,
        video: Some(salsa_proto::video::VideoCodecs::ALL),
    })
    .await
    .unwrap();
    assert!(matches!(
        next(&mut r3).await.map_err(|m| *m),
        Err(ControlMessage::Resumed {
            role: Role::Controller,
            ..
        })
    ));
    let adapter = received_all::<ToAdapter>(d, "adapter");
    assert!(
        !adapter
            .iter()
            .any(|m| matches!(m, ToAdapter::AddViewer { .. } | ToAdapter::Resume { .. })),
        "a refused attachment reached the adapter: {adapter:?}"
    );
    let _ = stop.send(());
}

/// Salsa-s-rdp-no-heavier-than-guacamole-s (README §6b, `Packed`): an opener that asks for
/// `pack: zstd` gets a codec payload that repeats itself as a `Packed`, the next bytes of its zstd
/// stream, which unpacks to exactly the message; one that didn't ask gets the message as it is,
/// and every other message goes as it is to both.
#[tokio::test]
async fn rdp_openers_that_ask_get_codec_payloads_packed() {
    use salsa_proto::control::Pack;
    use salsa_proto::display::CODEC_CLEARCODEC;
    use zstd::stream::raw::{Decoder, InBuffer, Operation as _, OutBuffer};

    let glyphs = DisplayMessage::Codec(Codec {
        surface: 1,
        codec: CODEC_CLEARCODEC,
        x: 0,
        y: 0,
        width: 64,
        height: 48,
        payload: b"a ClearCodec glyph band ".repeat(40),
    });
    let frame_2 = [
        DisplayMessage::FrameBegin { frame: 2 },
        glyphs,
        DisplayMessage::FrameEnd { frame: 2 },
    ];
    // What an rdp passthrough opener that asked for `pack`, or not, hears of the display through
    // frame 2's `FrameEnd`, frame 1 the opening's.
    let heard = async |pack: Option<Pack>| {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let (url, stop) = start_edge(d).await;
        let mut a = Client::attach(&url, true, &Launch::Open("dev-rdp".into()))
            .await
            .unwrap();
        let open = Open {
            video: Some(salsa_proto::video::VideoCodecs::ALL),
            target: "dev-rdp".into(),
            egress: Some(Egress::Passthrough),
            pack,
            ..Open::default()
        };
        open_with(&mut a, d, open, false).await;
        step(d, 1, &[FromAdapter::Display(display(&frame_2))]);
        let mut got = Vec::new();
        while got.last() != Some(&DisplayMessage::FrameEnd { frame: 2 }) {
            match next(&mut a).await {
                Ok(Heard::Display(m)) => got.push(m),
                other => panic!("expected the display stream, got {other:?}"),
            }
        }
        let _ = stop.send(());
        got
    };
    let mut opening = epoch(1, EpochReason::Start).to_vec();
    opening.extend(frame(1));
    opening.extend(frame_2.clone());

    let plain = heard(None).await;
    assert_eq!(plain, opening, "unpacked for an opener that didn't ask");

    let packed = heard(Some(Pack::Zstd)).await;
    let mut unpacker = Decoder::new().unwrap();
    let unpacked: Vec<DisplayMessage> = packed
        .iter()
        .map(|m| {
            let DisplayMessage::Packed { data, .. } = m else {
                return m.clone();
            };
            let mut out = vec![0; 1 << 20];
            let mut input = InBuffer::around(data);
            let mut output = OutBuffer::around(&mut out[..]);
            while input.pos() < data.len() {
                unpacker.run(&mut input, &mut output).unwrap();
            }
            let n = output.pos();
            DisplayMessage::decode(&out[..n]).unwrap()
        })
        .collect();
    assert_eq!(unpacked, opening, "{packed:?}");
    let count = packed
        .iter()
        .filter(|m| matches!(m, DisplayMessage::Packed { .. }))
        .count();
    assert_eq!(count, 1, "the ClearCodec payload, and it alone: {packed:?}");
}

/// An opener whose `Hello` said `packed_many` and that asks for `pack: zstd` gets a batch's
/// codec payloads that stand one after another in one `Packed`, which says how many and
/// unpacks to each one's length and bytes; a payload by itself still comes as a `Packed` of
/// one, and what isn't packed goes as it is, in its place. (The test's process says
/// `packed_many` for every client it makes from here: nextest runs it in a process of its
/// own.)
#[tokio::test]
async fn rdp_openers_that_unpack_many_get_a_frame_s_payloads_in_one_packed() {
    use salsa_proto::control::Pack;
    use salsa_proto::display::CODEC_PLANAR;
    use zstd::stream::raw::{Decoder, InBuffer, Operation as _, OutBuffer};

    salsa_devkit::client::packed_many();
    let tile = |x: u16, c: u8| {
        let mut payload = vec![0x20];
        payload.extend(std::iter::repeat_n(c, 3 * 64 * 64));
        payload.push(0);
        DisplayMessage::Codec(Codec {
            surface: 1,
            codec: CODEC_PLANAR,
            x,
            y: 0,
            width: 64,
            height: 64,
            payload,
        })
    };
    let frames = [
        DisplayMessage::FrameBegin { frame: 2 },
        tile(0, 1),
        tile(64, 2),
        tile(128, 3),
        DisplayMessage::FrameEnd { frame: 2 },
        DisplayMessage::FrameBegin { frame: 3 },
        tile(0, 4),
        DisplayMessage::FrameEnd { frame: 3 },
    ];
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge(d).await;
    let mut a = Client::attach(&url, true, &Launch::Open("dev-rdp".into()))
        .await
        .unwrap();
    let open = Open {
        video: Some(salsa_proto::video::VideoCodecs::ALL),
        target: "dev-rdp".into(),
        egress: Some(Egress::Passthrough),
        pack: Some(Pack::Zstd),
        ..Open::default()
    };
    open_with(&mut a, d, open, false).await;
    step(d, 1, &[FromAdapter::Display(display(&frames))]);
    let mut got = Vec::new();
    while got.last() != Some(&DisplayMessage::FrameEnd { frame: 3 }) {
        match next(&mut a).await {
            Ok(Heard::Display(m)) => got.push(m),
            other => panic!("expected the display stream, got {other:?}"),
        }
    }
    let _ = stop.send(());
    let mut opening = epoch(1, EpochReason::Start).to_vec();
    opening.extend(frame(1));
    let mut unpacker = Decoder::new().unwrap();
    let mut unpacked = Vec::new();
    let mut counts = Vec::new();
    for m in &got {
        let DisplayMessage::Packed { data, count } = m else {
            unpacked.push(m.clone());
            continue;
        };
        let mut out = vec![0; 1 << 20];
        let mut input = InBuffer::around(data);
        let mut output = OutBuffer::around(&mut out[..]);
        while input.pos() < data.len() {
            unpacker.run(&mut input, &mut output).unwrap();
        }
        let n = output.pos();
        counts.push(*count);
        match count {
            None => unpacked.push(DisplayMessage::decode(&out[..n]).unwrap()),
            Some(count) => {
                let mut at = 0;
                for _ in 0..*count {
                    let len = u32::from_le_bytes(out[at..at + 4].try_into().unwrap()) as usize;
                    unpacked.push(DisplayMessage::decode(&out[at + 4..at + 4 + len]).unwrap());
                    at += 4 + len;
                }
                assert_eq!(at, n, "nothing after the last message");
            }
        }
    }
    opening.extend(frames.clone());
    assert_eq!(unpacked, opening, "{got:?}");
    assert_eq!(
        counts[counts.len() - 2..],
        [Some(3), None],
        "frame 2's three tiles in one, frame 3's by itself: {got:?}"
    );
    // In its place: between its frame's begin and end.
    let at = got
        .iter()
        .position(|m| matches!(m, DisplayMessage::Packed { count: Some(3), .. }))
        .unwrap();
    assert_eq!(got[at - 1], DisplayMessage::FrameBegin { frame: 2 });
    assert_eq!(got[at + 1], DisplayMessage::FrameEnd { frame: 2 });
}

// --- WebTransport (salsa-proto's README §3a) ---------------------------------------------------

use salsa_devkit::client::{Transport, WebTransportOptions};
use salsa_proto::input::{InputMessage, Pointer};
use salsa_proto::terminal::TerminalMessage;

const WT: Transport = Transport::Webtransport;

/// An edge that serves WebTransport too, on the UDP port of its listener's number.
async fn start_wt_edge(d: &Path) -> (String, tokio::sync::oneshot::Sender<()>) {
    start_edge_with(d, |c| c.webtransport = salsa_edge::WebTransport::On).await
}

/// A connection over `transport` with a ticket for `what`, past `Welcome`.
async fn attach(transport: Transport, url: &str, what: &Launch) -> Client {
    attach_with(transport, url, what, &WebTransportOptions::default()).await
}

async fn attach_with(
    transport: Transport,
    url: &str,
    what: &Launch,
    options: &WebTransportOptions,
) -> Client {
    let key = salsa_devkit::ticket::process_key();
    Client::attach_with_options(transport, url, true, what, &[], key, options)
        .await
        .unwrap()
        .0
}

/// A WebTransport connection that has sent nothing: it pins the hash a ticket response offers.
async fn bare_wt(url: &str) -> Client {
    bare_wt_with(url, false).await
}

/// The same, and with `no_main_stream` a session that opens no stream at all.
async fn bare_wt_with(url: &str, no_main_stream: bool) -> Client {
    let key = salsa_devkit::ticket::process_key();
    let issued = salsa_devkit::ticket::issue(url, &Launch::Open("dev-vnc".into()), key, &[], true)
        .await
        .unwrap();
    let options = WebTransportOptions {
        pins: issued.certificate_hashes,
        no_main_stream,
        ..WebTransportOptions::default()
    };
    Client::connect_webtransport(url, false, &[], &options)
        .await
        .unwrap()
}

/// Opens `dev-vnc` on `client` with `egress`; the adapter opens it with a first frame and a
/// cursor. The session id and the viewer id. What came before `Opened` isn't an error: over
/// WebTransport nothing can, because the client holds bulk frames until then.
async fn open_on(client: &mut Client, d: &Path, egress: Option<Egress>) -> (String, String) {
    open_target_on(client, d, "dev-vnc", egress, true).await
}

/// Sends `Resume` for `viewer` of `session` on `client`, and waits for `Resumed`.
async fn resume_on(client: &mut Client, session: &str, viewer: &str, last_seq: u64) {
    client
        .send(&ControlMessage::Resume {
            session_id: session.into(),
            viewer_id: viewer.into(),
            last_seq,
            egress: None,
            display_seq: None,
            audio: None,
            pack: None,
            video: Some(salsa_proto::video::VideoCodecs::ALL),
        })
        .await
        .unwrap();
    loop {
        match event(client).await {
            Event::Message(ControlMessage::Resumed { .. }) => return,
            // A terminal's Modes come with the slot, before any diff.
            Event::Terminal(_) => {}
            other => panic!("expected Resumed, got {other:?}"),
        }
    }
}

/// The client's next event, answering the server's pings and passing over its pongs.
async fn event(client: &mut Client) -> Event {
    loop {
        let event = tokio::time::timeout(WAIT, client.recv())
            .await
            .expect("an event in time")
            .unwrap();
        match event {
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            other => return other,
        }
    }
}

/// `Ping` → `Pong` within `limit`, whatever else arrives meanwhile.
async fn pong_within(client: &mut Client, nonce: u64, limit: Duration) -> Duration {
    let start = Instant::now();
    client.send(&ControlMessage::Ping { nonce }).await.unwrap();
    tokio::time::timeout(limit, async {
        loop {
            match client.recv().await.unwrap() {
                Event::Message(ControlMessage::Pong { nonce: n }) if n == nonce => return,
                Event::Message(ControlMessage::Ping { nonce }) => {
                    client.send(&ControlMessage::Pong { nonce }).await.unwrap();
                }
                Event::Closed(code, reason) => panic!("closed: {code:?} {reason}"),
                _ => {}
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no Pong for Ping {nonce} within {limit:?}"));
    start.elapsed()
}

/// The close the server sends next, and the codes of the `Error`s before it.
async fn closed(client: &mut Client) -> (Vec<String>, Option<u16>, String) {
    let mut errors = Vec::new();
    loop {
        match event(client).await {
            Event::Message(ControlMessage::Error { code, .. }) => errors.push(code),
            Event::Closed(code, reason) => return (errors, code, reason),
            _ => {}
        }
    }
}

/// The channels' mapping. Channels below 16 ride the main stream, both ways and in order; a rects
/// viewer's display rides one unidirectional stream and a V viewer's video another; a frame may
/// be split across writes; a stream that ends inside a frame, and a channel-16 frame on the main
/// stream, close with 4000; a second stream the client opens is never read; and the bulk streams
/// are finished when the session closes. (The client refuses a frame on the wrong kind of stream
/// itself, so every event below also proves the edge's side of the mapping.)
#[tokio::test]
async fn wt_frames_ride_their_streams() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, _stop) = start_wt_edge(d).await;

    // A rects viewer: the display on a unidirectional stream, the cursor on the main stream.
    let mut a = attach(WT, &url, &Launch::Open("dev-vnc".into())).await;
    let (session, _) = open_on(&mut a, d, Some(Egress::Rects)).await;
    let mut first = epoch(1, EpochReason::Start).to_vec();
    first.extend(frame(1));
    let (mut shown, mut cursors) = (Vec::new(), 0);
    while shown.len() < first.len() || cursors < 1 {
        match next(&mut a).await.unwrap() {
            Heard::Display(m) => shown.push(m),
            Heard::Cursor(1) => cursors += 1,
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(shown, first, "the display stream, in its order");
    assert_eq!(a.bulk_streams(), [16]);
    assert_eq!(a.webtransport().unwrap().bulk(), [(Some(16), false)]);

    // The client's side of the main stream: input reaches the adapter, in order.
    for x in [1, 2, 3] {
        a.send_input(&InputMessage::Pointer(Pointer {
            x,
            y: 7,
            buttons: 0,
            wheel: None,
            seq: None,
            relative: None,
        }))
        .await
        .unwrap();
    }
    received_where::<ToAdapter>(
        d,
        "adapter",
        "the third Pointer",
        |m| matches!(m, ToAdapter::Pointer(p) if p.x == 3),
    )
    .await;
    let xs: Vec<u16> = received_all::<ToAdapter>(d, "adapter")
        .iter()
        .filter_map(|m| match m {
            ToAdapter::Pointer(p) => Some(p.x),
            _ => None,
        })
        .collect();
    assert_eq!(xs, [1, 2, 3]);

    // A frame split across writes is one frame.
    let mut wire = Vec::new();
    salsa_proto::frame::encode_message(0, &ControlMessage::Ping { nonce: 77 }.encode(), &mut wire);
    let rest = wire.split_off(2);
    a.send_binary(wire).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let start = Instant::now();
    a.send_binary(rest).await.unwrap();
    loop {
        match event(&mut a).await {
            Event::Message(ControlMessage::Pong { nonce: 77 }) => break,
            Event::Message(ControlMessage::Pong { .. } | ControlMessage::Watchers(_))
            | Event::Cursor(_)
            | Event::Display(..) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(start.elapsed() < Duration::from_secs(1));

    // Streams the client opens beside the main one are never read: what they carry, frames or
    // not, changes nothing.
    let session_handle = a.webtransport().unwrap().session().clone();
    let (mut extra, _extra_recv) = session_handle.open_bi().await.unwrap();
    extra
        .write_all(&[0x00, 0x02, 0x00, 0xff, 0xff])
        .await
        .unwrap();
    let mut uni = session_handle.open_uni().await.unwrap();
    uni.write_all(&[0x10, 0x00, 0x01, 0x00]).await.unwrap();
    pong_within(&mut a, 78, Duration::from_secs(1)).await;

    // A V viewer: the video on a unidirectional stream of its own.
    let mut b = attach(WT, &url, &Launch::Join(session.clone())).await;
    b.send(&ControlMessage::Join {
        session_id: session.clone(),
        egress: None,
        audio: None,
        pack: None,
        video: Some(salsa_proto::video::VideoCodecs::ALL),
    })
    .await
    .unwrap();
    match event(&mut b).await {
        Event::Message(ControlMessage::Joined { channel: 16, .. }) => {}
        other => panic!("expected Joined, got {other:?}"),
    }
    // (a joiner is on the watch rung, which starts for it.)
    until("the join started no watch rung", || started(d, Rung::Watch)).await;
    step_as(
        d,
        "encode",
        0,
        &[config_on(Rung::Watch), au_on(Rung::Watch, 1, true, 100_000)],
    );
    assert_eq!(video(&mut b).await, (0, false), "the VideoConfig first");
    assert_eq!(
        video(&mut b).await,
        (1, true),
        "a 100 kB access unit, in two frames"
    );
    assert_eq!(b.bulk_streams(), [17]);
    assert_eq!(
        a.bulk_streams(),
        [16],
        "a rects viewer gets no video stream"
    );

    // The session closes: Closed on the main stream, and each bulk stream finished.
    a.send(&ControlMessage::Close).await.unwrap();
    step(
        d,
        1,
        &[FromAdapter::Exited {
            status: None,
            signal: None,
        }],
    );
    for client in [&mut a, &mut b] {
        loop {
            match event(client).await {
                Event::Message(ControlMessage::Closed(_)) => break,
                Event::Cursor(_) | Event::Display(..) | Event::Video(..) => {}
                Event::Message(ControlMessage::Pong { .. } | ControlMessage::Watchers(_)) => {}
                other => panic!("unexpected {other:?}"),
            }
        }
        let finished = tokio::time::timeout(WAIT, async {
            loop {
                let bulk = client.webtransport().unwrap().bulk();
                if bulk.iter().all(|(_, finished)| *finished) {
                    return bulk;
                }
                // The stream's end is read with whatever comes next, or with nothing.
                let next = tokio::time::timeout(Duration::from_millis(50), client.recv()).await;
                if let Ok(Ok(Event::Message(ControlMessage::Ping { nonce }))) = next {
                    client.send(&ControlMessage::Pong { nonce }).await.unwrap();
                }
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "the bulk streams aren't finished after the session closed: {:?}",
                client.webtransport().unwrap().bulk()
            )
        });
        assert_eq!(finished.len(), 1);
    }

    // What the edge refuses on the main stream: an end inside a frame, and a bulk channel.
    let mut c = attach(WT, &url, &Launch::Open("dev-vnc".into())).await;
    c.send_binary(vec![0x00, 0x00, 0x05, 0x01]).await.unwrap();
    c.webtransport().unwrap().finish_main();
    let (_, code, reason) = closed(&mut c).await;
    assert_eq!(
        (code, reason.as_str()),
        (Some(4000), "the main stream ended inside a frame")
    );
    let mut c = attach(WT, &url, &Launch::Open("dev-vnc".into())).await;
    c.send_binary(vec![0x10, 0x00, 0x01, 0x00]).await.unwrap();
    let (_, code, reason) = closed(&mut c).await;
    assert_eq!(
        (code, reason.as_str()),
        (Some(4000), "channel 16 is not open")
    );
}

/// A desktop viewer that stops reading its bulk stream: the edge still reads its main stream and
/// answers there, while what waits for the bulk stream holds the hub's queue over its threshold.
/// Once the viewer reads again, the stream goes on where it stopped.
#[tokio::test]
async fn wt_bulk_stream_does_not_block_the_main_stream() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, _stop) = start_wt_edge(d).await;
    // A small window, so that the unread stream backs up to the edge at once.
    let options = WebTransportOptions {
        stream_receive_window: Some(16 * 1024),
        ..WebTransportOptions::default()
    };
    let mut a = attach_with(WT, &url, &Launch::Open("dev-vnc".into()), &options).await;
    let (_, viewer) = open_on(&mut a, d, Some(Egress::Rects)).await;
    let mut seen = 0;
    while seen < 5 {
        if let Heard::Display(_) = next(&mut a).await.unwrap() {
            seen += 1;
        }
    }

    // The viewer stops reading the display stream, and 20 frames of 60 kB come for it.
    a.webtransport().unwrap().read_bulk(false);
    const FRAMES: u64 = 20;
    let big = |n: u64| {
        let messages = [
            DisplayMessage::FrameBegin { frame: n },
            DisplayMessage::Codec(Codec {
                surface: 1,
                codec: CODEC_ZSTD_RAW,
                x: 0,
                y: 0,
                width: 1,
                height: 1,
                payload: vec![n as u8; 60_000],
            }),
            DisplayMessage::FrameEnd { frame: n },
        ];
        FromAdapter::Display(display(&messages))
    };
    let batches: Vec<FromAdapter> = (2..2 + FRAMES).map(big).collect();
    step(d, 1, &batches);
    // The hub's queue for the viewer crosses its threshold, and stays over it.
    let over = received_where::<ToAdapter>(d, "adapter", "ViewerBackpressure", |m| {
        matches!(m, ToAdapter::ViewerBackpressure { viewer_id, queued_bytes }
            if *viewer_id == viewer && *queued_bytes >= salsa_ipc::VIEWER_BACKPRESSURE_BYTES)
    })
    .await;
    // Five pings, each answered within a second, and input still reaches the adapter.
    for nonce in 1..=5 {
        let took = pong_within(&mut a, nonce, Duration::from_secs(1)).await;
        assert!(took < Duration::from_secs(1), "{took:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    a.send_input(&InputMessage::Pointer(Pointer {
        x: 9,
        y: 9,
        buttons: 0,
        wheel: None,
        seq: None,
        relative: None,
    }))
    .await
    .unwrap();
    received_where::<ToAdapter>(
        d,
        "adapter",
        "the Pointer",
        |m| matches!(m, ToAdapter::Pointer(p) if p.x == 9),
    )
    .await;
    // The viewer's own queue: `salsa frame`'s crossings come under another name.
    let backpressure = |d: &Path| -> Vec<u64> {
        received_all::<ToAdapter>(d, "adapter")
            .iter()
            .filter_map(|m| match m {
                ToAdapter::ViewerBackpressure {
                    viewer_id,
                    queued_bytes,
                } if *viewer_id == viewer => Some(*queued_bytes),
                _ => None,
            })
            .collect()
    };
    assert_eq!(
        backpressure(d).len(),
        1,
        "the queue stayed over its threshold ({over:?}): {:?}",
        backpressure(d)
    );

    // It reads again: every frame arrives, in order, and the queue empties.
    a.webtransport().unwrap().read_bulk(true);
    let mut ended = Vec::new();
    while ended.len() < FRAMES as usize {
        match next(&mut a).await.unwrap() {
            Heard::Display(DisplayMessage::FrameEnd { frame }) => ended.push(frame),
            Heard::Display(DisplayMessage::Codec(c)) => assert_eq!(c.payload.len(), 60_000),
            Heard::Display(_) | Heard::Cursor(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(ended, (2..2 + FRAMES).collect::<Vec<_>>());
    received_where::<ToAdapter>(d, "adapter", "the queue under its threshold", |m| {
        matches!(m, ToAdapter::ViewerBackpressure { viewer_id, queued_bytes }
            if *viewer_id == viewer && *queued_bytes < salsa_ipc::VIEWER_BACKPRESSURE_BYTES)
    })
    .await;
}

/// An access unit of the watch rung whose one NAL unit has `header` (`nal_ref_idc` and type):
/// 0x01 droppable, 0x41 a reference slice.
fn nal_on_watch(frame: u64, header: u8, len: usize) -> FromEncode {
    let mut data = vec![0, 0, 0, 1, header];
    data.resize(len, 0xAA);
    FromEncode::Frame {
        coded: None,
        rung: Rung::Watch,
        frame,
        source: frame,
        key: false,
        layer: 0,
        // As `salsa encode` says of an H.264 access unit: no VCL NAL unit is a reference.
        droppable: header & 0x60 == 0,
        refine: false,
        data,
    }
}

/// README §3a's frame streams: a WebTransport watcher's droppable access unit rides a stream of
/// its own, naming the frame it follows, while reference access units stay on channel 17's
/// stream. One the link can't take is reset once it has waited a frame interval, and one a newer
/// access unit overtakes is reset at once, with what the edge had queued of it: the watcher gets
/// the next reference access unit, and never the dropped one.
#[tokio::test]
async fn wt_droppable_access_units_ride_frame_streams() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, _stop) = start_wt_edge(d).await;
    let mut a = attach(WT, &url, &Launch::Open("dev-vnc".into())).await;
    let (session, _) = open_on(&mut a, d, Some(Egress::Rects)).await;
    let (_a_stop, _a) = keep_up(a);
    // A watcher whose streams take 16 KiB each until it reads them.
    let options = WebTransportOptions {
        stream_receive_window: Some(16 * 1024),
        ..WebTransportOptions::default()
    };
    let mut b = attach_with(WT, &url, &Launch::Join(session.clone()), &options).await;
    b.send(&ControlMessage::Join {
        session_id: session.clone(),
        egress: None,
        audio: None,
        pack: None,
        video: Some(salsa_proto::video::VideoCodecs::ALL),
    })
    .await
    .unwrap();
    match event(&mut b).await {
        Event::Message(ControlMessage::Joined { channel: 16, .. }) => {}
        other => panic!("expected Joined, got {other:?}"),
    }
    until("the watch rung's Start", || started(d, Rung::Watch)).await;
    step_as(
        d,
        "encode",
        0,
        &[config_on(Rung::Watch), au_on(Rung::Watch, 1, true, 100)],
    );
    assert_eq!(video(&mut b).await, (0, false));
    assert_eq!(video(&mut b).await, (1, true));

    // A droppable access unit: on a stream of its own, after frame 1; then a reference one on
    // channel 17's stream.
    let frame_of = |e: Event| match e {
        Event::Video(VideoMessage::VideoFrame(f), _) => (f.frame, f.after),
        other => panic!("expected a VideoFrame, got {other:?}"),
    };
    step_as(d, "encode", 1, &[nal_on_watch(2, 0x01, 1_000)]);
    assert_eq!(frame_of(event(&mut b).await), (2, Some(1)));
    step_as(d, "encode", 2, &[nal_on_watch(3, 0x41, 1_000)]);
    assert_eq!(frame_of(event(&mut b).await), (3, None));
    assert_eq!(
        b.bulk_streams(),
        [17, 17],
        "channel 17's stream and a frame stream"
    );

    // The watcher stops reading. A droppable access unit of 40 kB can't go past its window: once
    // it has waited a frame interval (33 ms) its stream is reset, though nothing newer came.
    b.webtransport().unwrap().read_bulk(false);
    step_as(d, "encode", 3, &[nal_on_watch(4, 0x01, 40_000)]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    b.webtransport().unwrap().read_bulk(true);
    let reset = |b: &mut Client| b.webtransport().unwrap().reset();
    let start = Instant::now();
    while reset(&mut b) < 1 {
        assert!(
            start.elapsed() < WAIT,
            "frame 4's stream wasn't reset: {:?}",
            b.webtransport().unwrap().bulk()
        );
        if let Ok(e) = tokio::time::timeout(Duration::from_millis(50), b.recv()).await {
            match e.unwrap() {
                Event::Message(ControlMessage::Ping { nonce }) => {
                    b.send(&ControlMessage::Pong { nonce }).await.unwrap();
                }
                Event::Message(ControlMessage::Pong { .. } | ControlMessage::Watchers(_))
                | Event::Cursor(_) => {}
                other => panic!("frame 4 got through: {other:?}"),
            }
        }
    }

    // Stalled again: a droppable access unit, and right behind it a reference one, which resets
    // it at once. Reading again, the watcher gets the reference one alone.
    b.webtransport().unwrap().read_bulk(false);
    step_as(
        d,
        "encode",
        4,
        &[nal_on_watch(5, 0x01, 40_000), nal_on_watch(6, 0x41, 1_000)],
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    b.webtransport().unwrap().read_bulk(true);
    assert_eq!(frame_of(event(&mut b).await), (6, None));
    step_as(d, "encode", 5, &[nal_on_watch(7, 0x01, 1_000)]);
    assert_eq!(
        frame_of(event(&mut b).await),
        (7, Some(6)),
        "frame streams go on"
    );
    // (Frame 5's stream may never have opened: the edge resets what it hasn't sent, which may be
    // all of it.)
    assert_eq!(b.late_frames(), 0, "no frame came out of its place");
}

/// The codes and reasons are WSS's, carried by the session's close: 4008, 4001, 4003, 4000 and
/// 1001 each reach the client with their reason, an `Error` sent first is read first, and a
/// client's own close code detaches its viewer and leaves the slot for a resume.
#[tokio::test]
async fn wt_close_codes_cross() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge_with(d, |c| {
        c.webtransport = salsa_edge::WebTransport::On;
        c.first_frame_timeout = Duration::from_millis(500);
    })
    .await;

    // 4008: no Hello before the first-frame deadline, which runs from the session's acceptance.
    let start = Instant::now();
    let mut c = bare_wt(&url).await;
    let (errors, code, reason) = closed(&mut c).await;
    assert_eq!(
        (errors.len(), code, reason.as_str()),
        (
            0,
            Some(4008),
            "handshake not finished before the first-frame deadline"
        )
    );
    assert!(start.elapsed() >= Duration::from_millis(500));
    // The same for a session that opens no main stream at all: the deadline doesn't wait for
    // one, so a client can't hold a session it never starts SWP on.
    let start = Instant::now();
    let mut c = bare_wt_with(&url, true).await;
    assert_eq!(
        closed(&mut c).await,
        (
            Vec::new(),
            Some(4008),
            "handshake not finished before the first-frame deadline".to_owned()
        )
    );
    assert!(start.elapsed() >= Duration::from_millis(500));
    // 4001: no common version; the Error comes first.
    let mut c = bare_wt(&url).await;
    c.hello(&[99], None).await.unwrap();
    assert_eq!(
        closed(&mut c).await,
        (
            vec!["unsupported_version".to_owned()],
            Some(4001),
            "no common SWP version".to_owned()
        )
    );
    // 4003: no ticket; the Error comes first.
    let mut c = bare_wt(&url).await;
    c.hello(salsa_proto::SUPPORTED_VERSIONS, None)
        .await
        .unwrap();
    assert_eq!(
        closed(&mut c).await,
        (
            vec!["ticket_refused".to_owned()],
            Some(4003),
            "ticket refused".to_owned()
        )
    );
    // 4000: a protocol error after Welcome.
    let mut c = attach(WT, &url, &Launch::Open("dev-vnc".into())).await;
    c.send_binary(vec![0x00, 0x02, 0x00]).await.unwrap(); // a reserved flag bit
    assert_eq!(
        closed(&mut c).await,
        (
            Vec::new(),
            Some(4000),
            "bad frame: reserved_flags".to_owned()
        )
    );

    // A client's close, with a code of its own, is a WebSocket's: the viewer detaches, and its
    // slot stays for a resume, over either transport.
    let mut a = attach(WT, &url, &Launch::Open("dev-vnc".into())).await;
    let (session, viewer) = open_on(&mut a, d, Some(Egress::Rects)).await;
    a.close_with(4999, "the client's own reason").await.unwrap();
    received(
        d,
        &ToAdapter::Detach {
            viewer_id: viewer.clone(),
        },
    )
    .await;
    let resume = Launch::Resume {
        session: session.clone(),
        viewer: viewer.clone(),
    };
    let mut a = attach(WT, &url, &resume).await;
    resume_on(&mut a, &session, &viewer, 0).await;

    // 1001: the edge shuts down with the session open.
    stop.send(()).unwrap();
    let (errors, code, reason) = closed(&mut a).await;
    assert_eq!(
        (errors.len(), code, reason.as_str()),
        (0, Some(1001), "server shutting down")
    );
}

/// A terminal's `Diff` for `viewer`, as its adapter sends it.
fn diff(viewer: &str, seq: u64) -> FromAdapter {
    FromAdapter::Diff(salsa_ipc::ViewerDiff {
        viewer_id: viewer.into(),
        seq,
        epoch: 1,
        cols: 80,
        rows: 24,
        data: format!("diff {seq}").into_bytes(),
        full: seq == 1,
        gap: None,
        colors: None,
        echo_ack: None,
    })
}

/// The next `Diff`'s `seq` and data.
async fn next_diff(client: &mut Client) -> (u64, String) {
    loop {
        match event(client).await {
            Event::Terminal(TerminalMessage::Diff(d)) => {
                return (d.seq, String::from_utf8(d.data).unwrap());
            }
            Event::Terminal(_)
            | Event::Message(ControlMessage::Pong { .. } | ControlMessage::Watchers(_)) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
}

/// A session outlives its connection, whatever carried it: a terminal opened over WebTransport,
/// dropped, resumed over WSS, dropped, and resumed over WebTransport continues from its
/// `last_seq` each time; and a V viewer resumes from a key frame.
#[tokio::test]
async fn wt_resume_crosses_transports() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, _stop) = start_wt_edge(d).await;

    // A terminal, opened over WebTransport: it uses the main stream alone.
    let mut a = attach(WT, &url, &Launch::Open("dev-ssh".into())).await;
    a.send(&ControlMessage::Open(Open {
        video: Some(salsa_proto::video::VideoCodecs::ALL),
        target: "dev-ssh".into(),
        cols: Some(80),
        rows: Some(24),
        ..Open::default()
    }))
    .await
    .unwrap();
    step(d, 0, &[FromAdapter::Opened]);
    let (session, viewer) = loop {
        match event(&mut a).await {
            Event::Message(ControlMessage::Opened {
                session_id,
                channel: 3,
                viewer_id,
            }) => break (session_id, viewer_id),
            Event::Terminal(_) => {}
            other => panic!("expected Opened, got {other:?}"),
        }
    };
    step(d, 1, &[diff(&viewer, 1)]);
    assert_eq!(next_diff(&mut a).await, (1, "diff 1".to_owned()));
    assert_eq!(a.bulk_streams(), [] as [u64; 0]);
    let resume = Launch::Resume {
        session: session.clone(),
        viewer: viewer.clone(),
    };
    let detaches = |d: &Path| {
        received_all::<ToAdapter>(d, "adapter")
            .iter()
            .filter(|m| matches!(m, ToAdapter::Detach { .. }))
            .count()
    };
    let resumes = |d: &Path| -> Vec<u64> {
        received_all::<ToAdapter>(d, "adapter")
            .iter()
            .filter_map(|m| match m {
                ToAdapter::Resume { last_seq, .. } => Some(*last_seq),
                _ => None,
            })
            .collect()
    };
    let mut last_seq = 1;
    // Dropped, and resumed over WSS; dropped, and resumed over WebTransport. `n` is the
    // adapter's next step.
    for (n, transport) in (2u32..).zip([Transport::Wss, WT]) {
        a.drop_connection();
        let start = Instant::now();
        while detaches(d) < (n - 1) as usize {
            assert!(start.elapsed() < WAIT, "the drop didn't detach the viewer");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        a = attach(transport, &url, &resume).await;
        assert_eq!(a.transport(), transport);
        resume_on(&mut a, &session, &viewer, last_seq).await;
        received(
            d,
            &ToAdapter::Resume {
                viewer_id: viewer.clone(),
                last_seq,
            },
        )
        .await;
        last_seq += 1;
        step(d, n, &[diff(&viewer, last_seq)]);
        assert_eq!(
            next_diff(&mut a).await,
            (last_seq, format!("diff {last_seq}")),
            "the diff after the resume over {transport:?}"
        );
    }
    assert_eq!(resumes(d), [1, 2]);

    // A V viewer, on an edge of its own: resumed over WSS, then over WebTransport, it gets
    // nothing before the next key frame each time.
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, _stop) = start_wt_edge(d).await;
    let mut v = attach(WT, &url, &Launch::Open("dev-vnc".into())).await;
    let (session, viewer) = open_on(&mut v, d, None).await;
    step_as(d, "encode", 0, &[config(), au(1, true, false, 100)]);
    assert_eq!(video(&mut v).await, (0, false));
    assert_eq!(video(&mut v).await, (1, true));
    assert_eq!(v.bulk_streams(), [17]);
    let resume = Launch::Resume {
        session: session.clone(),
        viewer: viewer.clone(),
    };
    let mut frame_no = 1;
    for (i, transport) in [Transport::Wss, WT].into_iter().enumerate() {
        v.drop_connection();
        let start = Instant::now();
        while detaches(d) < i + 1 {
            assert!(start.elapsed() < WAIT, "the drop didn't detach the viewer");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        v = attach(transport, &url, &resume).await;
        resume_on(&mut v, &session, &viewer, 0).await;
        let start = Instant::now();
        while keyframes(d) < i + 1 {
            assert!(start.elapsed() < WAIT, "the resume asked for no key frame");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // A delta frame the viewer must not see, then the key frame it starts at.
        let (delta, key) = (frame_no + 1, frame_no + 2);
        frame_no = key;
        step_as(
            d,
            "encode",
            i as u32 + 1,
            &[au(delta, false, false, 10), au(key, true, false, 100)],
        );
        assert_eq!(
            video(&mut v).await,
            (0, false),
            "the cached VideoConfig first"
        );
        assert_eq!(
            video(&mut v).await,
            (key, true),
            "then the key frame, over {transport:?}"
        );
        let want: &[u64] = if transport == WT { &[17] } else { &[] };
        assert_eq!(v.bulk_streams(), want);
    }
}

/// `dev_latency_ms=100` delays everything the edge sends over WebTransport, on every stream, each
/// in its order, and the close after them: a `Pong`, a video frame and the close each arrive at
/// least 100 ms after they were made.
#[tokio::test]
async fn wt_dev_latency_delays_what_the_server_sends() {
    const LATENCY: Duration = Duration::from_millis(100);
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, _stop) = start_wt_edge(d).await;
    let slow = format!("{url}?dev_latency_ms=100");

    // Without the parameter, a round trip takes far less.
    let mut fast = attach(WT, &url, &Launch::Open("dev-vnc".into())).await;
    let quick = pong_within(&mut fast, 1, Duration::from_secs(1)).await;
    assert!(quick < LATENCY, "{quick:?}");

    let mut a = attach(WT, &slow, &Launch::Open("dev-vnc".into())).await;
    // The main stream: two Pongs, in order, each at least 100 ms after its Ping.
    for nonce in [1, 2] {
        let took = pong_within(&mut a, nonce, Duration::from_secs(2)).await;
        assert!(took >= LATENCY, "Pong {nonce} after {took:?}");
        assert!(took < LATENCY + Duration::from_secs(1), "{took:?}");
    }
    // A bulk stream: the VideoConfig and the key frame, in order, each at least 100 ms after the
    // encoder made them.
    open_on(&mut a, d, None).await;
    let made = Instant::now();
    step_as(d, "encode", 0, &[config(), au(1, true, false, 100)]);
    assert_eq!(video(&mut a).await, (0, false));
    assert!(made.elapsed() >= LATENCY, "{:?}", made.elapsed());
    assert_eq!(video(&mut a).await, (1, true));
    assert!(made.elapsed() >= LATENCY, "{:?}", made.elapsed());
    assert_eq!(a.bulk_streams(), [17]);
    // The close: a protocol error's 4000, as late as the rest.
    let sent = Instant::now();
    a.send_binary(vec![0x00, 0x02, 0x00]).await.unwrap();
    let (_, code, reason) = closed(&mut a).await;
    assert_eq!(
        (code, reason.as_str()),
        (Some(4000), "bad frame: reserved_flags")
    );
    assert!(sent.elapsed() >= LATENCY, "{:?}", sent.elapsed());
}

// --- A desktop's clipboard ----------------------------------------------------------------------

use salsa_proto::clipboard::ClipboardMessage;
use salsa_proto::terminal::NoticeAction;

/// What a client hears of a desktop's clipboard.
#[derive(Debug, PartialEq)]
enum Clip {
    /// A `Text` on channel 6.
    Text(String),
    /// A `Rich` on channel 6: its text, its HTML and its PNG's bytes.
    Rich(Option<String>, Option<String>, Option<usize>),
    /// A blocked clipboard transfer's notice: its kind, its detail and its count.
    Blocked(String, String, u64),
    /// A `recording` notice: the marker these tests end a step with.
    Recording,
    /// An `Error`'s code.
    Error(String),
}

/// The client's next clipboard event, passing over the picture.
async fn clip_next(client: &mut Client) -> Clip {
    loop {
        match event(client).await {
            Event::Clipboard(ClipboardMessage::Text { text }) => return Clip::Text(text),
            Event::Clipboard(ClipboardMessage::Rich { text, html, png }) => {
                return Clip::Rich(text, html, png.map(|p| p.len()));
            }
            Event::Input(salsa_proto::input::InputMessage::Notice(n)) => {
                if n.kind == "recording" {
                    return Clip::Recording;
                }
                assert_eq!(n.action, NoticeAction::Blocked, "{n:?}");
                return Clip::Blocked(n.kind, n.detail.unwrap_or_default(), n.count);
            }
            Event::Message(ControlMessage::Error { code, .. }) => return Clip::Error(code),
            Event::Message(ControlMessage::Pong { .. } | ControlMessage::Watchers(_))
            | Event::Display(..)
            | Event::Cursor(_)
            | Event::Video(..) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
}

/// Everything of the clipboard the client hears up to the next `recording` notice.
async fn clip_until_marker(client: &mut Client) -> Vec<Clip> {
    let mut got = Vec::new();
    loop {
        match clip_next(client).await {
            Clip::Recording => return got,
            other => got.push(other),
        }
    }
}

fn clip(text: &str) -> FromAdapter {
    FromAdapter::Clipboard { text: text.into() }
}

/// A `recording` notice, which goes to every viewer: the marker.
fn marker() -> FromAdapter {
    FromAdapter::Notice(salsa_ipc::Notice {
        kind: "recording".into(),
        allowed: true,
        count: 1,
        detail: None,
        controller_only: false,
    })
}

/// An adapter's own clipboard refusal.
fn refusal(kind: &str, detail: &str) -> FromAdapter {
    FromAdapter::Notice(salsa_ipc::Notice {
        kind: kind.into(),
        allowed: false,
        count: 1,
        detail: Some(detail.into()),
        controller_only: true,
    })
}

fn blocked(kind: &str, detail: &str, count: u64) -> Clip {
    Clip::Blocked(kind.into(), detail.into(), count)
}

async fn send_text(client: &mut Client, text: &str) {
    client
        .send_clipboard(&ClipboardMessage::Text { text: text.into() })
        .await
        .unwrap();
}

/// The texts the stand-in adapter has received as `ToAdapter::Clipboard`, in order.
fn adapter_texts(d: &Path) -> Vec<String> {
    received_all::<ToAdapter>(d, "adapter")
        .into_iter()
        .filter_map(|m| match m {
            ToAdapter::Clipboard { text } => Some(text.as_str().to_owned()),
            _ => None,
        })
        .collect()
}

/// `session`'s clipboard entries, as `(action, direction, bytes, reason)`, once there are `n`.
async fn clip_entries(
    d: &Path,
    session: &str,
    n: usize,
) -> Vec<(String, String, Option<u64>, Option<String>)> {
    let read = || -> Vec<_> {
        entries(&d.join("state"))
            .into_iter()
            .filter(|e| e.subject == session && e.action.starts_with("clipboard."))
            .map(|e| {
                assert_eq!(e.actor, "dev", "the session's user: {e:?}");
                (
                    e.action,
                    e.detail["direction"].as_str().unwrap().to_owned(),
                    e.detail["bytes"].as_u64(),
                    e.detail["reason"].as_str().map(str::to_owned),
                )
            })
            .collect()
    };
    let start = Instant::now();
    loop {
        let got = read();
        if got.len() >= n {
            return got;
        }
        assert!(start.elapsed() < WAIT, "{n} clipboard entries: {got:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn transferred(direction: &str, bytes: u64) -> (String, String, Option<u64>, Option<String>) {
    (
        "clipboard.transferred".into(),
        direction.into(),
        Some(bytes),
        None,
    )
}

fn refused(
    direction: &str,
    bytes: Option<u64>,
    reason: &str,
) -> (String, String, Option<u64>, Option<String>) {
    (
        "clipboard.blocked".into(),
        direction.into(),
        bytes,
        Some(reason.into()),
    )
}

/// A PNG of `len` bytes (its signature, then filler): the edge reads no more of it.
fn png_of(len: usize) -> Vec<u8> {
    let mut png = salsa_proto::clipboard::PNG_SIGNATURE.to_vec();
    png.resize(len, 7);
    png
}

/// The rich clipboard: a target's `clipboard_formats` leaves out what it doesn't take,
/// both ways; a paste with no format left is `policy`, naming the format. An image over
/// `clipboard_max_image_bytes` is left out and named (`size:image`) while its text crosses, and
/// refused as `size` alone. Text alone still crosses as the text messages, each audit entry
/// names the formats, and an adapter's refusal of an image is passed on and audited as one.
#[tokio::test]
async fn clipboard_rich_formats_follow_the_targets_policy() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let policy = "clipboard_formats = \"text-html\"\nclipboard_max_image_bytes = 64\n";
    let (url, stop) = start_edge_targets(d, policy, |_| {}).await;
    let (mut a, session, _) = open_desktop(&url, d, None).await;

    // To the target: the image is left out; the text and HTML go as a rich clip.
    a.send_clipboard(&ClipboardMessage::Rich {
        text: Some("tx".into()),
        html: Some("<b>tx</b>".into()),
        png: Some(png_of(100)),
    })
    .await
    .unwrap();
    received(
        d,
        &ToAdapter::RichClipboard {
            clip: salsa_ipc::RichClip {
                text: Some("tx".into()),
                html: Some("<b>tx</b>".into()),
                png: None,
            },
        },
    )
    .await;
    // An image alone: no format left.
    a.send_clipboard(&ClipboardMessage::Rich {
        text: None,
        html: None,
        png: Some(png_of(10)),
    })
    .await
    .unwrap();
    assert_eq!(
        clip_next(&mut a).await,
        blocked("clipboard_to_remote", "policy:image", 1)
    );

    // From the target: the image is left out; HTML alone still crosses as a rich clip.
    step(
        d,
        1,
        &[
            FromAdapter::RichClipboard {
                clip: salsa_ipc::RichClip {
                    text: Some("fx".into()),
                    html: Some("<i>fx</i>".into()),
                    png: Some(salsa_ipc::ClipBytes::new(png_of(20))),
                },
            },
            marker(),
        ],
    );
    assert_eq!(
        clip_until_marker(&mut a).await,
        [Clip::Rich(
            Some("fx".into()),
            Some("<i>fx</i>".into()),
            None
        )]
    );
    let entries = || {
        entries(&d.join("state"))
            .into_iter()
            .filter(|e| e.subject == session && e.action.starts_with("clipboard."))
            .map(|e| {
                (
                    e.action,
                    e.detail["direction"].as_str().unwrap().to_owned(),
                    e.detail["formats"].as_str().map(str::to_owned),
                    e.detail["reason"].as_str().map(str::to_owned),
                )
            })
            .collect::<Vec<_>>()
    };
    let deadline = Instant::now() + WAIT;
    while entries().len() < 3 {
        assert!(Instant::now() < deadline, "{:?}", entries());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let row = |a: &str, d: &str, f: &str, r: Option<&str>| {
        (
            a.to_owned(),
            d.to_owned(),
            Some(f.to_owned()),
            r.map(str::to_owned),
        )
    };
    assert_eq!(
        entries(),
        [
            row("clipboard.transferred", "to_remote", "text,html", None),
            row("clipboard.blocked", "to_remote", "image", Some("policy")),
            row("clipboard.transferred", "from_remote", "text,html", None),
        ]
    );
    let _ = stop.send(());

    // Every format, and the image limit: an image over it is left out, and its text crosses.
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge_targets(d, "clipboard_max_image_bytes = 64\n", |_| {}).await;
    let (mut a, session, _) = open_desktop(&url, d, None).await;
    a.send_clipboard(&ClipboardMessage::Rich {
        text: Some("textseven".into()),
        html: None,
        png: Some(png_of(65)),
    })
    .await
    .unwrap();
    assert_eq!(
        clip_next(&mut a).await,
        blocked("clipboard_to_remote", "size:image", 1)
    );
    received(
        d,
        &ToAdapter::Clipboard {
            text: "textseven".into(),
        },
    )
    .await;
    // Over a second later (a notice a second), alone: refused as `size`, naming the image.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    a.send_clipboard(&ClipboardMessage::Rich {
        text: None,
        html: None,
        png: Some(png_of(65)),
    })
    .await
    .unwrap();
    assert_eq!(
        clip_next(&mut a).await,
        blocked("clipboard_to_remote", "size:image", 1)
    );
    a.send_clipboard(&ClipboardMessage::Rich {
        text: None,
        html: None,
        png: Some(png_of(64)),
    })
    .await
    .unwrap();
    received(
        d,
        &ToAdapter::RichClipboard {
            clip: salsa_ipc::RichClip {
                text: None,
                html: None,
                png: Some(salsa_ipc::ClipBytes::new(png_of(64))),
            },
        },
    )
    .await;
    // The adapter's refusal of the image (a VNC desktop's), a second after the last notice:
    // passed on, naming it.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    step(d, 1, &[refusal("clipboard_to_remote", "unsupported:image")]);
    assert_eq!(
        clip_next(&mut a).await,
        blocked("clipboard_to_remote", "unsupported:image", 1)
    );
    let rows = || {
        crate::entries(&d.join("state"))
            .into_iter()
            .filter(|e| e.subject == session && e.action.starts_with("clipboard."))
            .map(|e| {
                (
                    e.action,
                    e.detail["formats"].as_str().map(str::to_owned),
                    e.detail["reason"].as_str().map(str::to_owned),
                )
            })
            .collect::<Vec<_>>()
    };
    let deadline = Instant::now() + WAIT;
    while rows().len() < 4 {
        assert!(Instant::now() < deadline, "{:?}", rows());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let row3 = |a: &str, f: &str, r: Option<&str>| {
        (a.to_owned(), Some(f.to_owned()), r.map(str::to_owned))
    };
    assert_eq!(
        rows(),
        [
            row3("clipboard.transferred", "text", None),
            row3("clipboard.blocked", "image", Some("size")),
            // The second `size` is within the audit's 10 s for the reason: not written again.
            row3("clipboard.transferred", "image", None),
            row3("clipboard.blocked", "image", Some("unsupported")),
        ]
    );
    // Text alone from the target is still a `Text`.
    step(d, 2, &[clip("plain"), marker()]);
    assert_eq!(
        clip_until_marker(&mut a).await,
        [Clip::Text("plain".into())]
    );
    let _ = stop.send(());
}

/// The clipboard's DLP webhook as a stand-in on loopback, over HTTPS with a test
/// CA: it answers by the tokens in a transfer's content. `dlpdeny` is refused (`allow: false`),
/// `dlpslow` is answered after 3 s (past the edge's timeout), `dlperror` gets a 500, `dlpwait`
/// is allowed after 300 ms, `dlphold` is allowed once the test [releases](Webhook::release)
/// it, and anything else is allowed at once. It keeps each request's body.
struct Webhook {
    url: url::Url,
    ca_file: PathBuf,
    bodies: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    /// `dlphold`'s answers wait for a permit each.
    release: std::sync::Arc<tokio::sync::Semaphore>,
}

async fn dlp_webhook(dir: &Path) -> Webhook {
    use hyper_util::rt::TokioIo;
    use hyper_util::service::TowerToHyperService;
    use rustls::pki_types::pem::PemObject as _;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let info = salsa_devkit::cert::write_test_cert(
        &dir.join("dlp"),
        &["localhost".into()],
        &["127.0.0.1".parse().unwrap()],
    )
    .unwrap();
    let path = |k: &str| PathBuf::from(info[k].as_str().unwrap());
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(path("cert_file"))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let key = PrivateKeyDer::from_pem_file(path("key_file")).unwrap();
    let tls = tokio_rustls::TlsAcceptor::from(salsa_edge::tls::server_config(certs, key).unwrap());
    let bodies = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let kept = bodies.clone();
    let release = std::sync::Arc::new(tokio::sync::Semaphore::new(0));
    let held = release.clone();
    let app = axum::Router::new().route(
        "/dlp",
        axum::routing::post(move |body: String| {
            let (kept, held) = (kept.clone(), held.clone());
            async move {
                let value: serde_json::Value = serde_json::from_str(&body).unwrap();
                kept.lock().unwrap().push(value);
                let has = |token: &str| body.contains(token);
                let allow = (axum::http::StatusCode::OK, r#"{"allow": true}"#);
                if has("dlpdeny") {
                    (axum::http::StatusCode::OK, r#"{"allow": false}"#)
                } else if has("dlperror") {
                    (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        r#"{"allow": true}"#,
                    )
                } else if has("dlpslow") {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    allow
                } else if has("dlpwait") {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    allow
                } else if has("dlphold") {
                    held.acquire().await.unwrap().forget();
                    allow
                } else {
                    allow
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let (tls, app) = (tls.clone(), app.clone());
            tokio::spawn(async move {
                let Ok(stream) = tls.accept(tcp).await else {
                    return;
                };
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), TowerToHyperService::new(app))
                    .await;
            });
        }
    });
    Webhook {
        url: url::Url::parse(&format!("https://127.0.0.1:{port}/dlp")).unwrap(),
        ca_file: path("ca_file"),
        bodies,
        release,
    }
}

/// `[dlp]` naming `url`, trusting `ca_file`, with a 1 s timeout.
fn with_dlp(url: url::Url, ca_file: Option<PathBuf>) -> impl FnOnce(&mut EdgeConfig) {
    with_dlp_timeout(url, ca_file, 1000)
}

/// `[dlp]` naming `url`, trusting `ca_file`, with a timeout of `timeout_ms`.
fn with_dlp_timeout(
    url: url::Url,
    ca_file: Option<PathBuf>,
    timeout_ms: u64,
) -> impl FnOnce(&mut EdgeConfig) {
    move |config| {
        config.targets.dlp = Some(salsa_edge::config::Dlp {
            url,
            ca_file,
            timeout_ms,
            send: salsa_edge::config::DlpSend::Content,
        });
    }
}

/// The desktop's clipboard entries, as (action, direction, formats, reason, hmac), once there
/// are `n`.
async fn clip_rows(
    d: &Path,
    session: &str,
    n: usize,
) -> Vec<(String, String, String, Option<String>, serde_json::Value)> {
    let read = || {
        entries(&d.join("state"))
            .into_iter()
            .filter(|e| e.subject == session && e.action.starts_with("clipboard."))
            .map(|e| {
                (
                    e.action,
                    e.detail["direction"].as_str().unwrap().to_owned(),
                    e.detail["formats"].as_str().unwrap_or_default().to_owned(),
                    e.detail["reason"].as_str().map(str::to_owned),
                    e.detail["hmac"].clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    let deadline = Instant::now() + WAIT;
    while read().len() < n {
        assert!(
            Instant::now() < deadline,
            "{n} clipboard entries: {:?}",
            read()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    read()
}

/// With `[dlp]`, each transfer the target's policy lets through, both ways, goes
/// on only when the webhook allows it; a refusal, an error, an answer past the timeout and a
/// webhook that is down refuse it as `dlp`, with a notice and an audit entry. The controller's
/// keys wait behind a paste the webhook is deciding. Each entry holds each format's HMAC under
/// the installation's key, which the instance key gives again.
#[tokio::test]
async fn clipboard_dlp_webhook_decides_each_transfer() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let hook = dlp_webhook(d).await;
    let (url, stop) = start_edge_targets(
        d,
        "",
        with_dlp(hook.url.clone(), Some(hook.ca_file.clone())),
    )
    .await;
    let (mut a, session, _) = open_desktop(&url, d, None).await;

    // Allowed, after 300 ms: the key sent right after the paste reaches the adapter after its
    // text.
    send_text(&mut a, "dlpwait-one").await;
    a.send_input(&salsa_proto::input::InputMessage::Scancode {
        code: 0x2F,
        down: true,
    })
    .await
    .unwrap();
    received(
        d,
        &ToAdapter::Scancode {
            code: 0x2F,
            down: true,
        },
    )
    .await;
    let adapter = received_all::<ToAdapter>(d, "adapter");
    let at = |want: &dyn Fn(&ToAdapter) -> bool| adapter.iter().position(want);
    let text =
        at(&|m| matches!(m, ToAdapter::Clipboard { text } if text.as_str() == "dlpwait-one"));
    let key = at(&|m| matches!(m, ToAdapter::Scancode { code: 0x2F, .. }));
    assert!(
        text.is_some() && text < key,
        "the text, then its key: {adapter:?}"
    );
    let sent = hook.bodies.lock().unwrap()[0].clone();
    assert_eq!(
        (
            &sent["direction"],
            &sent["session"],
            &sent["target"],
            &sent["person"]
        ),
        (
            &"to_remote".into(),
            &session.clone().into(),
            &"dev-vnc".into(),
            &"dev".into()
        )
    );
    assert_eq!(sent["formats"][0]["content"], "dlpwait-one");

    // Refused by the webhook, HTML alone: a `dlp` notice naming the HTML, and nothing sent.
    a.send_clipboard(&ClipboardMessage::Rich {
        text: None,
        html: Some("<b>dlpdeny</b>".into()),
        png: None,
    })
    .await
    .unwrap();
    assert_eq!(
        clip_next(&mut a).await,
        blocked("clipboard_to_remote", "dlp:html", 1)
    );
    // Allowed, text with HTML: a rich clip.
    a.send_clipboard(&ClipboardMessage::Rich {
        text: Some("hx".into()),
        html: Some("<i>hx</i>".into()),
        png: None,
    })
    .await
    .unwrap();
    received(
        d,
        &ToAdapter::RichClipboard {
            clip: salsa_ipc::RichClip {
                text: Some("hx".into()),
                html: Some("<i>hx</i>".into()),
                png: None,
            },
        },
    )
    .await;
    // No answer within the timeout, and an error: each refused (a notice a second).
    tokio::time::sleep(Duration::from_millis(1100)).await;
    send_text(&mut a, "dlpslow").await;
    assert_eq!(
        clip_next(&mut a).await,
        blocked("clipboard_to_remote", "dlp", 1)
    );
    tokio::time::sleep(Duration::from_millis(1100)).await;
    send_text(&mut a, "dlperror").await;
    assert_eq!(
        clip_next(&mut a).await,
        blocked("clipboard_to_remote", "dlp", 1)
    );

    // From the target: allowed, then refused.
    step(d, 1, &[clip("fromok")]);
    assert_eq!(clip_next(&mut a).await, Clip::Text("fromok".into()));
    tokio::time::sleep(Duration::from_millis(600)).await;
    step(d, 2, &[clip("from-dlpdeny")]);
    assert_eq!(
        clip_next(&mut a).await,
        blocked("clipboard_from_remote", "dlp", 1)
    );
    assert!(
        !adapter_texts(d)
            .iter()
            .any(|t| t.contains("dlpdeny") || t.contains("dlpslow") || t.contains("dlperror")),
        "{:?}",
        adapter_texts(d)
    );

    // The audit: what crossed and what was refused, each format's HMAC, and the text nowhere.
    let rows = clip_rows(d, &session, 5).await;
    let edge_key = salsa_keys::instance::InstanceKey::open(&d.join("state"))
        .unwrap()
        .edge_key();
    let hmac = |s: &str| salsa_edge::clipboard::hmac_hex(&*edge_key, s.as_bytes());
    let row = |a: &str, dir: &str, f: &str, r: Option<&str>, h: serde_json::Value| {
        (
            a.to_owned(),
            dir.to_owned(),
            f.to_owned(),
            r.map(str::to_owned),
            h,
        )
    };
    assert_eq!(
        rows,
        [
            row(
                "clipboard.transferred",
                "to_remote",
                "text",
                None,
                serde_json::json!({"text": hmac("dlpwait-one")})
            ),
            // The refusals after the first within 10 s aren't audited again.
            row(
                "clipboard.blocked",
                "to_remote",
                "html",
                Some("dlp"),
                serde_json::json!({"html": hmac("<b>dlpdeny</b>")})
            ),
            row(
                "clipboard.transferred",
                "to_remote",
                "text,html",
                None,
                serde_json::json!({"text": hmac("hx"), "html": hmac("<i>hx</i>")})
            ),
            row(
                "clipboard.transferred",
                "from_remote",
                "text",
                None,
                serde_json::json!({"text": hmac("fromok")})
            ),
            row(
                "clipboard.blocked",
                "from_remote",
                "text",
                Some("dlp"),
                serde_json::json!({"text": hmac("from-dlpdeny")})
            ),
        ]
    );
    assert_eq!(hmac("x").len(), 64);
    let _ = stop.send(());

    // A webhook that is down: refused, as `dlp`.
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let down = url::Url::parse(&format!(
        "https://127.0.0.1:{}/dlp",
        closed.local_addr().unwrap().port()
    ))
    .unwrap();
    drop(closed);
    let (url, stop) = start_edge_targets(d, "", with_dlp(down, None)).await;
    let (mut a, session, _) = open_desktop(&url, d, None).await;
    send_text(&mut a, "anything").await;
    assert_eq!(
        clip_next(&mut a).await,
        blocked("clipboard_to_remote", "dlp", 1)
    );
    let rows = clip_rows(d, &session, 1).await;
    assert_eq!(
        (rows[0].0.as_str(), rows[0].3.as_deref()),
        ("clipboard.blocked", Some("dlp"))
    );
    assert!(adapter_texts(d).is_empty());
    let _ = stop.send(());
}

/// The person's keys wait behind a paste the webhook is deciding, never behind a
/// copy from the target (each selection on a VNC desktop is one): typed while a copy is decided,
/// a key reaches the target at once. A paste that waits its turn behind that copy still holds
/// the keys typed after it until its text has gone.
#[tokio::test]
async fn clipboard_dlp_keys_wait_behind_a_paste_not_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let hook = dlp_webhook(d).await;
    // A timeout longer than the test's wait: a key held behind the copy would never arrive.
    let (url, stop) = start_edge_targets(
        d,
        "",
        with_dlp_timeout(hook.url.clone(), Some(hook.ca_file.clone()), 10_000),
    )
    .await;
    let (mut a, session, _) = open_desktop(&url, d, None).await;
    let key = |code: u16| salsa_proto::input::InputMessage::Scancode { code, down: true };
    let reached = |code: u16| ToAdapter::Scancode { code, down: true };

    // A copy the webhook holds: a key typed meanwhile reaches the target.
    step(d, 1, &[clip("copy-dlphold")]);
    let deadline = Instant::now() + WAIT;
    while hook.bodies.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the webhook was never asked");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    a.send_input(&key(0x2F)).await.unwrap();
    received(d, &reached(0x2F)).await;
    assert!(
        clip_rows(d, &session, 0).await.is_empty(),
        "the copy is still being decided"
    );

    // A paste behind that copy waits its turn, and the key typed after it waits for its text.
    send_text(&mut a, "paste-two").await;
    a.send_input(&key(0x30)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !received_all::<ToAdapter>(d, "adapter").contains(&reached(0x30)),
        "a key behind a paste waits for it"
    );
    hook.release.add_permits(1);
    assert_eq!(clip_next(&mut a).await, Clip::Text("copy-dlphold".into()));
    received(d, &reached(0x30)).await;
    let adapter = received_all::<ToAdapter>(d, "adapter");
    let at = |want: &dyn Fn(&ToAdapter) -> bool| adapter.iter().position(want);
    let text = at(&|m| matches!(m, ToAdapter::Clipboard { text } if text.as_str() == "paste-two"));
    let after = at(&|m| matches!(m, ToAdapter::Scancode { code: 0x30, .. }));
    assert!(
        text.is_some() && text < after,
        "the paste, then its key: {adapter:?}"
    );
    let bodies = hook.bodies.lock().unwrap().clone();
    assert_eq!(
        bodies
            .iter()
            .map(|b| b["direction"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["from_remote", "to_remote"]
    );
    let _ = stop.send(());
}

/// Channel 6 opens and closes with a desktop session's others. A frame on
/// it with no session, and in a terminal session, is a protocol error; in a desktop session it
/// is taken, and an empty `Text` there is `invalid_value`.
#[tokio::test]
async fn clipboard_channel_is_open_for_desktop_sessions_only() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge(d).await;

    // No session.
    let mut c = Client::attach(&url, true, &Launch::Open("dev-vnc".into()))
        .await
        .unwrap();
    send_text(&mut c, "too early").await;
    assert_eq!(
        closed(&mut c).await,
        (Vec::new(), Some(4000), "channel 6 is not open".to_owned())
    );

    // A terminal session.
    let mut t = Client::attach(&url, true, &Launch::Open("dev-ssh".into()))
        .await
        .unwrap();
    t.send(&ControlMessage::Open(Open {
        video: Some(salsa_proto::video::VideoCodecs::ALL),
        target: "dev-ssh".into(),
        cols: Some(80),
        rows: Some(24),
        ..Open::default()
    }))
    .await
    .unwrap();
    step(d, 0, &[FromAdapter::Opened]);
    loop {
        match event(&mut t).await {
            Event::Message(ControlMessage::Opened { channel: 3, .. }) => break,
            Event::Terminal(_) => {}
            other => panic!("expected Opened, got {other:?}"),
        }
    }
    send_text(&mut t, "not a desktop").await;
    assert_eq!(
        closed(&mut t).await,
        (Vec::new(), Some(4000), "channel 6 is not open".to_owned())
    );
    assert_eq!(adapter_texts(d), [] as [&str; 0]);
    let _ = stop.send(());

    // A desktop session: taken, and the adapter gets the text.
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge(d).await;
    let (mut a, _, _) = open_desktop(&url, d, None).await;
    send_text(&mut a, "é 日本 😀").await;
    received(
        d,
        &ToAdapter::Clipboard {
            text: "é 日本 😀".into(),
        },
    )
    .await;
    // A megabyte crosses whole: the channel reassembles 1 MiB + 32 bytes.
    let big = "m".repeat(1024 * 1024);
    send_text(&mut a, &big).await;
    received(d, &ToAdapter::Clipboard { text: big.into() }).await;
    // An empty Text is invalid, as on any channel: the Error, then the close.
    let mut wire = Vec::new();
    salsa_proto::frame::encode_message(6, &[1, 1, 0], &mut wire);
    a.send_binary(wire).await.unwrap();
    let (errors, code, _) = closed(&mut a).await;
    assert_eq!(
        (errors, code),
        (vec!["invalid_value".to_owned()], Some(4000))
    );
    let _ = stop.send(());
}

/// The edge decides each direction by the target's policy, for all four
/// values, policy before size, with a notice for a refusal; and an rdp session's
/// adapter is told the policy.
#[tokio::test]
async fn clipboard_policy_decides_each_direction() {
    // Over the size limit of 8 bytes: a closed direction still answers `policy`.
    let long = "over-the-limit-of-eight-bytes";
    for (mode, to_remote, from_remote) in [
        ("both", true, true),
        ("to-remote", true, false),
        ("from-remote", false, true),
        ("off", false, false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let policy = format!("clipboard = \"{mode}\"\nclipboard_max_bytes = 8\n");
        let (url, stop) = start_edge_targets(d, &policy, |_| {}).await;
        let (mut a, session, _) = open_desktop(&url, d, None).await;

        // To the target.
        let mut want = Vec::new();
        let mut audit = Vec::new();
        if to_remote {
            send_text(&mut a, "tr-1").await;
            received(
                d,
                &ToAdapter::Clipboard {
                    text: "tr-1".into(),
                },
            )
            .await;
            audit.push(transferred("to_remote", 4));
        } else {
            send_text(&mut a, long).await;
            want.push(blocked("clipboard_to_remote", "policy", 1));
            audit.push(refused("to_remote", Some(long.len() as u64), "policy"));
            // Decided before the target's text comes: the hub audits the refusal, then sends
            // its notice, before it reads the adapter's next message.
            clip_entries(d, &session, 1).await;
        }
        // From the target.
        if from_remote {
            step(d, 1, &[clip("fr-1"), marker()]);
            want.push(Clip::Text("fr-1".into()));
            audit.push(transferred("from_remote", 4));
        } else {
            step(d, 1, &[clip(long), marker()]);
            want.push(blocked("clipboard_from_remote", "policy", 1));
            audit.push(refused("from_remote", Some(long.len() as u64), "policy"));
        }
        assert_eq!(clip_until_marker(&mut a).await, want, "{mode}");
        let texts = adapter_texts(d);
        assert_eq!(
            texts,
            if to_remote { vec!["tr-1"] } else { vec![] },
            "{mode}"
        );
        assert_eq!(clip_entries(d, &session, 2).await, audit, "{mode}");
        let _ = stop.send(());
    }

    // An rdp session's adapter hears the policy with its Open; a vnc session's has no use for it.
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let policy = "clipboard = \"to-remote\"\nclipboard_max_bytes = 8\n";
    let (url, stop) = start_edge_targets(d, policy, |_| {}).await;
    let (_a, _, _) = open_target(&url, d, "dev-rdp", None, true).await;
    let open = received_where::<ToAdapter>(d, "adapter", "OpenRdp", |m| {
        matches!(m, ToAdapter::OpenRdp { .. })
    })
    .await;
    match open {
        ToAdapter::OpenRdp { clipboard, .. } => assert_eq!(
            clipboard,
            salsa_ipc::ClipboardPolicy {
                to_remote: true,
                from_remote: false,
                max_bytes: 8,
                ..salsa_ipc::ClipboardPolicy::default()
            }
        ),
        other => panic!("{other:?}"),
    }
    let _ = stop.send(());
}

/// `clipboard_max_bytes` at its edge, both ways; a second text from the
/// target within 500 ms is blocked with `rate` and audited once; a refusal's notice goes out at
/// most once a second per kind, and counts the rest.
#[tokio::test]
async fn clipboard_size_and_rate_are_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge_targets(d, "clipboard_max_bytes = 16\n", |_| {}).await;
    let (mut a, session, _) = open_desktop(&url, d, None).await;
    let (fits, over) = ("s".repeat(16), "s".repeat(17));

    // To the target: 16 bytes pass, 17 don't. Bytes are UTF-8's: é is two.
    send_text(&mut a, &fits).await;
    send_text(&mut a, &over).await;
    send_text(&mut a, &"é".repeat(8)).await;
    assert_eq!(
        clip_next(&mut a).await,
        blocked("clipboard_to_remote", "size", 1)
    );
    received(
        d,
        &ToAdapter::Clipboard {
            text: "é".repeat(8).into(),
        },
    )
    .await;
    assert_eq!(adapter_texts(d), [fits.clone(), "é".repeat(8)]);

    // From the target: the first passes; the next two, at once, are `rate`: one notice, and the
    // second held back.
    step(d, 1, &[clip(&fits), clip("r2"), clip("r3"), marker()]);
    assert_eq!(
        clip_until_marker(&mut a).await,
        [
            Clip::Text(fits.clone()),
            blocked("clipboard_from_remote", "rate", 1)
        ]
    );
    // After the rate's half second and the notice's second: 17 bytes are `size`, whose notice
    // counts the refusal held back; a refusal doesn't start the rate's clock, so the next text
    // passes at once.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    step(d, 2, &[clip(&over), clip("ok"), marker()]);
    assert_eq!(
        clip_until_marker(&mut a).await,
        [
            blocked("clipboard_from_remote", "size", 2),
            Clip::Text("ok".into())
        ]
    );
    // One entry per transfer and per refusal; `rate`, twice within 10 s, once.
    assert_eq!(
        clip_entries(d, &session, 7).await,
        [
            transferred("to_remote", 16),
            refused("to_remote", Some(17), "size"),
            transferred("to_remote", 16),
            transferred("from_remote", 16),
            refused("from_remote", Some(2), "rate"),
            refused("from_remote", Some(17), "size"),
            transferred("from_remote", 2),
        ]
    );
    let _ = stop.send(());
}

/// Text from the target and clipboard notices go to the controller's
/// connection and to no other viewer; a viewer's `Text` gets `not_controller` and never reaches
/// the adapter; a `recording` notice still reaches both; with no controller attached a text is
/// dropped, and neither forwarded nor audited.
/// What the target's side says of files: nothing in it, however bad, costs the person the session,
/// whose page drops its connection at a message it can't read.
#[tokio::test]
async fn files_a_host_names_badly_end_no_session() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge(d).await;
    let (mut a, _, _) = open_desktop(&url, d, Some(Egress::Rects)).await;
    let notice = |path: &str, message: &str| FromAdapter::FileNotice {
        path: path.into(),
        message: message.into(),
    };
    let copied = |offer, path: &str, sizes: &[u64]| FromAdapter::FilesCopied {
        offer,
        way: salsa_ipc::FileWay::Clipboard,
        files: (sizes.iter())
            .map(|size| salsa_ipc::CopiedFile {
                path: path.into(),
                folder: false,
                size: Some(*size),
                modified_at: Some(i64::MAX),
            })
            .collect(),
        left_out: 0,
    };
    step(
        d,
        1,
        &[
            // Text pasted while a clipboard download runs: about no file.
            notice("", "what you paste goes once the download is over"),
            notice("\u{1b}", "\u{7}"),
            notice(&"é".repeat(4000), &"é".repeat(4000)),
            copied(1, "a", &[1 << 62]),
            copied(2, "", &[1 << 53]),
            copied(3, "\u{1b}[2J", &[1 << 63, 1 << 63]),
            copied(4, "b", &[u64::MAX, 1]),
            marker(),
        ],
    );
    let (mut notices, mut offers) = (Vec::new(), Vec::new());
    while notices.len() < 2 || offers.len() < 4 {
        match event(&mut a).await {
            Event::Message(ControlMessage::Files(FilesMessage::Notice { name, text })) => {
                notices.push((name, text));
            }
            Event::Message(ControlMessage::Files(FilesMessage::Copied {
                names, bytes, ..
            })) => {
                offers.push((names.join("/"), bytes));
            }
            Event::Closed(code, why) => panic!("the session is lost: {code:?} {why}"),
            _ => {}
        }
    }
    let long = "é".repeat(512);
    assert_eq!(
        notices,
        [
            (
                None,
                "what you paste goes once the download is over".to_owned()
            ),
            (Some(long.clone()), long),
        ]
    );
    let unsized_ = |names: &str| (names.to_owned(), None);
    assert_eq!(
        offers,
        [
            unsized_("a"),
            unsized_("?"),
            unsized_("[2J/[2J"),
            unsized_("b/b")
        ]
    );
    // The session goes on.
    send_text(&mut a, "still here").await;
    let text = "still here".into();
    received(d, &ToAdapter::Clipboard { text }).await;
    let _ = stop.send(());
}

#[tokio::test]
async fn clipboard_goes_to_the_controller_only() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge(d).await;
    let (mut a, session, a_viewer) = open_desktop(&url, d, Some(Egress::Rects)).await;
    let (mut b, _) = join(&url, &session, Some(Egress::Rects)).await;

    step(
        d,
        1,
        &[
            clip("for the controller"),
            refusal("clipboard_to_remote", "unsupported"),
            marker(),
        ],
    );
    assert_eq!(
        clip_until_marker(&mut a).await,
        [
            Clip::Text("for the controller".into()),
            blocked("clipboard_to_remote", "unsupported", 1)
        ]
    );
    assert_eq!(
        clip_until_marker(&mut b).await,
        [],
        "the viewer hears the marker alone"
    );

    // The viewer's own Text: refused, and the adapter never hears of it. The controller's goes.
    send_text(&mut b, "from the viewer").await;
    assert_eq!(
        clip_next(&mut b).await,
        Clip::Error("not_controller".into())
    );
    send_text(&mut a, "from the controller").await;
    received(
        d,
        &ToAdapter::Clipboard {
            text: "from the controller".into(),
        },
    )
    .await;
    assert_eq!(adapter_texts(d), ["from the controller"]);
    assert_eq!(
        clip_entries(d, &session, 3).await,
        [
            transferred("from_remote", 18),
            refused("to_remote", None, "unsupported"),
            transferred("to_remote", 19),
        ]
    );

    // The controller's connection drops: the target's text goes nowhere, and isn't audited.
    a.drop_connection();
    received(
        d,
        &ToAdapter::Detach {
            viewer_id: a_viewer.clone(),
        },
    )
    .await;
    step(d, 2, &[clip("while nobody controls"), marker()]);
    assert_eq!(clip_until_marker(&mut b).await, []);
    // It resumes: later text reaches it again, and the dropped one never does.
    let resume = Launch::Resume {
        session: session.clone(),
        viewer: a_viewer.clone(),
    };
    let mut a = Client::attach(&url, true, &resume).await.unwrap();
    a.send(&ControlMessage::Resume {
        session_id: session.clone(),
        viewer_id: a_viewer,
        last_seq: 0,
        egress: Some(Egress::Rects),
        display_seq: None,
        audio: None,
        pack: None,
        video: Some(salsa_proto::video::VideoCodecs::ALL),
    })
    .await
    .unwrap();
    loop {
        match event(&mut a).await {
            Event::Message(ControlMessage::Resumed { .. }) => break,
            Event::Cursor(_) | Event::Display(..) => {}
            other => panic!("expected Resumed, got {other:?}"),
        }
    }
    // Past the half second since the last text the edge forwarded.
    tokio::time::sleep(Duration::from_millis(550)).await;
    step(d, 3, &[clip("after the resume"), marker()]);
    assert_eq!(
        clip_until_marker(&mut a).await,
        [Clip::Text("after the resume".into())]
    );
    assert_eq!(clip_until_marker(&mut b).await, []);
    assert_eq!(
        clip_entries(d, &session, 4).await[3],
        transferred("from_remote", 16)
    );
    let _ = stop.send(());
}

/// One audit entry per transfer, with its direction and bytes; an adapter's
/// notice audited with null bytes; a second refusal for the same reason within 10 s not audited;
/// and no text in any entry, or in any log line Salsa's code writes at trace level.
#[tokio::test]
async fn clipboard_transfers_are_audited_without_their_text() {
    // Every line written on this test's thread (a current-thread runtime: the edge's tasks run
    // here too), at trace level. A global subscriber, installed once, that is enabled on this
    // thread alone: a scoped one (`set_default`) misses the lines of any callsite another test's
    // thread first reached as it was made, which tracing then caches as never interesting.
    use tracing_subscriber::Layer;
    use tracing_subscriber::layer::SubscriberExt;
    thread_local!(static CAPTURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    static LOGS: std::sync::OnceLock<std::sync::Arc<std::sync::Mutex<Vec<u8>>>> =
        std::sync::OnceLock::new();
    struct Sink(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Sink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let logs = LOGS
        .get_or_init(|| {
            let logs = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
            let writer = logs.clone();
            let layer = tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(move || Sink(writer.clone()))
                // Asked at each event, not cached per callsite.
                .with_filter(tracing_subscriber::filter::dynamic_filter_fn(|_, _| {
                    CAPTURE.with(std::cell::Cell::get)
                }));
            tracing::subscriber::set_global_default(tracing_subscriber::registry().with(layer))
                .expect("this binary's only global subscriber");
            logs
        })
        .clone();
    CAPTURE.with(|c| c.set(true));
    struct Uncapture;
    impl Drop for Uncapture {
        fn drop(&mut self) {
            CAPTURE.with(|c| c.set(false));
        }
    }
    let _uncapture = Uncapture;

    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (url, stop) = start_edge_targets(d, "clipboard_max_bytes = 64\n", |_| {}).await;
    let (mut a, session, _) = open_desktop(&url, d, None).await;
    let to = "secret-to-remote-qzkw";
    let from = "secret-from-remote-vyjx";
    let rate = "secret-rate-0c0c";
    let big = format!("secret-oversize-55aa-{}", "x".repeat(64));

    send_text(&mut a, to).await;
    send_text(&mut a, &big).await;
    assert_eq!(
        clip_next(&mut a).await,
        blocked("clipboard_to_remote", "size", 1)
    );
    // A second refusal for the same reason within 10 s: no second entry.
    send_text(&mut a, &big).await;
    step(
        d,
        1,
        &[
            clip(from),
            clip(rate),
            refusal("clipboard_to_remote", "unsupported"),
            refusal("clipboard_to_remote", "unsupported"),
            marker(),
        ],
    );
    assert_eq!(
        clip_until_marker(&mut a).await,
        [
            Clip::Text(from.into()),
            blocked("clipboard_from_remote", "rate", 1),
        ],
        "the to-remote notices after the first are within its second"
    );
    let want = [
        transferred("to_remote", to.len() as u64),
        refused("to_remote", Some(big.len() as u64), "size"),
        transferred("from_remote", from.len() as u64),
        refused("from_remote", Some(rate.len() as u64), "rate"),
        refused("to_remote", None, "unsupported"),
    ];
    assert_eq!(clip_entries(d, &session, want.len()).await, want);
    // Closing the session writes its last entry: nothing clipboard came after.
    a.send(&ControlMessage::Close).await.unwrap();
    let start = Instant::now();
    while !entries(&d.join("state"))
        .iter()
        .any(|e| e.subject == session && e.action == "session.closed")
    {
        assert!(start.elapsed() < WAIT, "no session.closed entry");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(clip_entries(d, &session, want.len()).await, want);

    // The text is in no entry, whole or in part.
    let all = entries(&d.join("state"));
    let dumped: String = all
        .iter()
        .map(|e| e.to_value().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    // …and in no log line of Salsa's own, at trace level. (Other crates print whole frames at
    // trace; the dev client's lines are this test's own.)
    let text = String::from_utf8_lossy(&logs.lock().unwrap()).into_owned();
    let ours: Vec<&str> = text
        .lines()
        .filter(|l| l.contains("salsa_") && !l.contains("salsa_dev"))
        .collect();
    assert!(
        ours.iter()
            .any(|l| l.contains("clipboard transfer decided")),
        "the capture holds the edge's lines: {} lines",
        ours.len()
    );
    assert!(
        ours.iter().any(|l| l.contains("TRACE")) || ours.iter().any(|l| l.contains("DEBUG")),
        "below info"
    );
    for secret in [
        "secret-to",
        "secret-from",
        "secret-rate",
        "secret-oversize",
        // Letters no hex id or timestamp holds, so that a random id never matches.
        "qzkw",
        "vyjx",
    ] {
        assert!(!dumped.contains(secret), "the audit log holds {secret}");
        let leaked: Vec<&&str> = ours.iter().filter(|l| l.contains(secret)).collect();
        assert!(leaked.is_empty(), "a log line holds {secret}: {leaked:?}");
    }
    let _ = stop.send(());
}
