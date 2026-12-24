//! The broker attached over socketpairs to a test supervisor, a test edge and a
//! test `salsa frame`, on the software stand-in (and, where a test needs one, a slower backend
//! wrapped around it).

use std::fs::File;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use nix::fcntl::{FcntlArg, SealFlag, fcntl};
use nix::sys::memfd::{MFdFlags, memfd_create};
use salsa_broker::pool::{PoolStats, class_of};
use salsa_broker::software::{Software, SoftwarePicture, SoftwareSession};
use salsa_broker::{Device, DeviceInfo, SessionBackend, Shared};
use salsa_encode::backend::DEFAULT_CODEC;
use salsa_encode::backend::{AccessUnit, Backend, Picture, Settings};
use salsa_encode::picture::{Geometry, Memfd, bt601_limited};
use salsa_encode::stream::StreamError;
use salsa_ipc::broker::{FromBroker, ToBroker};
use salsa_ipc::encode::{FromEncode, Level, MAX_ACCESS_UNIT, Rung, ToEncode, VideoColor};
use salsa_ipc::picture::{EncodeToFrame, FrameToEncode, Rect};
use salsa_ipc::{Channel, IpcSocket};

const WAIT: Duration = Duration::from_secs(30);

fn session(n: u8) -> String {
    format!("s-{:024x}", u128::from(n))
}

/// A memfd holding `rgba`, sealed with `seals`.
fn memfd(rgba: &[u8], seals: SealFlag) -> OwnedFd {
    let fd = memfd_create("test", MFdFlags::MFD_CLOEXEC | MFdFlags::MFD_ALLOW_SEALING).unwrap();
    let file = File::from(fd);
    file.set_len(rgba.len() as u64).unwrap();
    file.write_all_at(rgba, 0).unwrap();
    if !seals.is_empty() {
        fcntl(&file, FcntlArg::F_ADD_SEALS(seals)).unwrap();
    }
    file.into()
}

fn sealed() -> SealFlag {
    SealFlag::F_SEAL_SHRINK | SealFlag::F_SEAL_GROW | SealFlag::F_SEAL_SEAL
}

/// A w × h picture of one colour.
fn plain(w: u16, h: u16, rgb: [u8; 3]) -> Vec<u8> {
    [rgb[0], rgb[1], rgb[2], 255].repeat(usize::from(w) * usize::from(h))
}

fn whole(w: u16, h: u16) -> Vec<Rect> {
    vec![Rect {
        x: 0,
        y: 0,
        width: w,
        height: h,
    }]
}

/// What a key frame's sequence header says of its colour: the CICP primaries, transfer and
/// matrix, and whether it is full range.
fn colour(data: &[u8]) -> (u32, u32, u32, bool) {
    let d = salsa_aom::Decoder::new().unwrap().decode(data).unwrap();
    (d.primaries, d.transfer, d.matrix, d.full_range)
}

/// A broker serving on `device`, and the supervisor's end of its channel.
struct Broker {
    sup: IpcSocket,
    task: tokio::task::JoinHandle<Result<(), String>>,
}

/// A session's two channels, as the edge and `salsa frame` hold them.
struct Session {
    edge: IpcSocket,
    frame: IpcSocket,
}

async fn start<D: Device>(device: Arc<D>) -> (Broker, FromBroker) {
    let (sup, theirs) = IpcSocket::pair().unwrap();
    let broker = IpcSocket::from_owned(theirs).unwrap();
    let task = tokio::spawn(async move {
        broker
            .hello(Channel::Broker)
            .await
            .map_err(|e| e.to_string())?;
        salsa_broker::serve(device, broker).await
    });
    sup.hello(Channel::Broker).await.unwrap();
    let ready = sup.recv::<FromBroker>().await.unwrap().unwrap();
    (Broker { sup, task }, ready)
}

impl Broker {
    async fn next(&self) -> FromBroker {
        tokio::time::timeout(WAIT, self.sup.recv::<FromBroker>())
            .await
            .expect("a message from the broker in time")
            .unwrap()
            .expect("the broker's channel is open")
    }

    /// Sends `Attach{id}` with a new pair of channels; the answer, and the test's ends.
    async fn attach_raw(&self, id: &str) -> (FromBroker, Session) {
        let (edge, edge_peer) = IpcSocket::pair().unwrap();
        let (frame, frame_peer) = IpcSocket::pair().unwrap();
        self.sup
            .send_fds(
                &ToBroker::Attach {
                    session: id.to_string(),
                },
                &[edge_peer.as_fd(), frame_peer.as_fd()],
            )
            .await
            .unwrap();
        drop((edge_peer, frame_peer));
        (self.next().await, Session { edge, frame })
    }

    /// Attaches `id`, and does the edge's and `salsa frame`'s hellos.
    async fn attach(&self, id: &str) -> Session {
        let (answer, s) = self.attach_raw(id).await;
        assert_eq!(
            answer,
            FromBroker::Attached {
                session: id.to_string()
            }
        );
        s.edge.hello(Channel::Encode).await.unwrap();
        s.frame.hello(Channel::Picture).await.unwrap();
        s
    }
}

impl Session {
    async fn send(&self, m: ToEncode) {
        self.edge.send(&m).await.unwrap();
    }

    async fn geometry(&self, w: u16, h: u16, fd: &OwnedFd) {
        self.frame
            .send_fds(
                &FrameToEncode::Geometry {
                    width: w,
                    height: h,
                },
                &[fd.as_fd()],
            )
            .await
            .unwrap();
    }

    /// Offers a picture and waits for `Taken`.
    async fn picture(&self, source: u64, damage: Vec<Rect>) {
        self.frame
            .send(&FrameToEncode::Picture { source, damage })
            .await
            .unwrap();
        let taken = tokio::time::timeout(WAIT, self.frame.recv::<EncodeToFrame>())
            .await
            .expect("Taken in time")
            .unwrap();
        assert_eq!(taken, Some(EncodeToFrame::Taken { source }));
    }

    /// The next message, but a `Settled` (the stream's word that nothing is left to sharpen,
    /// which these scripts don't wait for).
    async fn next(&self) -> FromEncode {
        loop {
            let m = tokio::time::timeout(WAIT, self.edge.recv::<FromEncode>())
                .await
                .expect("a message in time")
                .unwrap()
                .expect("the edge's socket is open");
            if !matches!(m, FromEncode::Settled { .. }) {
                return m;
            }
        }
    }

    /// The next message that isn't a refinement.
    async fn next_new(&self) -> FromEncode {
        loop {
            match self.next().await {
                FromEncode::Frame { refine: true, .. } => {}
                m => return m,
            }
        }
    }

    /// Waits until the encoder has handled every message sent to it on the edge's socket so far:
    /// a `Query`'s `Reply` comes after them. What came before it is skipped.
    async fn sync(&self) {
        self.stats().await;
    }

    async fn stats(&self) -> serde_json::Value {
        self.edge.send(&ToEncode::Query { id: 77 }).await.unwrap();
        loop {
            if let FromEncode::Reply { id: 77, json } = self.next().await {
                return serde_json::from_str(&json).unwrap();
            }
        }
    }
}

/// A message's shape, without its frame number or bytes: what an edge relies on.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Shape {
    Config(Rung, u16, u16, u16, u16, VideoColor),
    Frame(Rung, bool),
}

fn shape(m: &FromEncode) -> Shape {
    match m {
        FromEncode::Config {
            rung,
            width,
            height,
            picture_width,
            picture_height,
            color,
            ..
        } => Shape::Config(
            *rung,
            *width,
            *height,
            *picture_width,
            *picture_height,
            *color,
        ),
        FromEncode::Frame { rung, key, .. } => Shape::Frame(*rung, *key),
        FromEncode::Reply { .. } | FromEncode::Settled { .. } => {
            panic!("a Reply or a Settled where a stream message was expected")
        }
    }
}

/// The edge's side of one script, on any encoder's two channels: what each step makes, by shape,
/// skipping refinements, and the frame numbers of everything that came.
async fn script(s: &Session) -> (Vec<Shape>, Vec<u64>) {
    let mut shapes = Vec::new();
    let mut numbers = Vec::new();
    let take = |m: FromEncode, shapes: &mut Vec<Shape>, numbers: &mut Vec<u64>| {
        if let FromEncode::Frame { frame, .. } = &m {
            numbers.push(*frame);
        }
        shapes.push(shape(&m));
    };
    let (w, h) = (2560, 1440);
    s.send(ToEncode::Start {
        rung: Rung::Native,
        level: Level::Full,
    })
    .await;
    // The rung is started before the first picture comes, so that the picture's upload is
    // counted (`upload_us`): on the other socket it could otherwise be taken before the `Start`.
    s.sync().await;
    let fd = memfd(&plain(w, h, [10, 120, 200]), sealed());
    s.geometry(w, h, &fd).await;
    s.picture(1, whole(w, h)).await;
    for _ in 0..2 {
        let m = s.next_new().await;
        take(m, &mut shapes, &mut numbers);
    }
    s.picture(
        2,
        vec![Rect {
            x: 100,
            y: 100,
            width: 300,
            height: 40,
        }],
    )
    .await;
    let m = s.next_new().await;
    take(m, &mut shapes, &mut numbers);
    // A key frame asked for: the current picture again, as an IDR. (The edge's and salsa frame's
    // sockets aren't ordered with each other: each step waits for what the last one made.)
    s.send(ToEncode::Keyframe { rung: Rung::Native }).await;
    let m = s.next_new().await;
    take(m, &mut shapes, &mut numbers);
    // The watch rung starts on the current picture, at its own scale.
    s.send(ToEncode::Start {
        rung: Rung::Watch,
        level: Level::Full,
    })
    .await;
    for _ in 0..2 {
        let m = s.next_new().await;
        take(m, &mut shapes, &mut numbers);
    }
    // The native rung held: only the watch rung encodes.
    s.send(ToEncode::Hold {
        rung: Rung::Native,
        held: true,
    })
    .await;
    s.sync().await;
    s.picture(4, whole(w, h)).await;
    let m = s.next_new().await;
    take(m, &mut shapes, &mut numbers);
    // The watch rung stops, and the native rung, unheld, encodes the picture it took meanwhile.
    s.send(ToEncode::Stop { rung: Rung::Watch }).await;
    s.send(ToEncode::Hold {
        rung: Rung::Native,
        held: false,
    })
    .await;
    let m = s.next_new().await;
    take(m, &mut shapes, &mut numbers);
    (shapes, numbers)
}

/// On an Attach's two channels the broker speaks `ToEncode`/`FromEncode` and
/// `FrameToEncode`/`EncodeToFrame` as `salsa encode` does, from the same stream logic: the same
/// messages for the same script (but the colour), the broker's `encoder` and `color` in the
/// stats, `upload_us` and `broker`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_is_served_as_salsa_encode_serves_it() {
    // salsa encode, on the script.
    let (edge, theirs) = IpcSocket::pair().unwrap();
    let encode_edge = IpcSocket::from_owned(theirs).unwrap();
    let (frame, theirs) = IpcSocket::pair().unwrap();
    let encode_frame = IpcSocket::from_owned(theirs).unwrap();
    let encode = tokio::spawn(salsa_encode::serve(encode_edge, encode_frame));
    let by_salsa_encode = Session { edge, frame };
    let (by_encode, encode_numbers) = script(&by_salsa_encode).await;
    by_salsa_encode.send(ToEncode::Shutdown).await;
    assert_eq!(encode.await.unwrap(), Ok(()));

    // The broker, on the same script.
    let (broker, ready) = start(Arc::new(Software::new())).await;
    assert_eq!(
        ready,
        FromBroker::Ready {
            backend: "software".into(),
            device: 0,
            name: "software".into(),
            driver: "libaom".into(),
            preset: None,
        }
    );
    let id = session(1);
    let s = broker.attach(&id).await;
    let (by_broker, broker_numbers) = script(&s).await;

    // The same messages, but the colour: salsa encode's is BT.709 at full range, the broker's
    // BT.601 at limited range.
    let recolored: Vec<Shape> = by_encode
        .iter()
        .map(|m| match m {
            Shape::Config(r, w, h, pw, ph, VideoColor::Bt709Full) => {
                Shape::Config(*r, *w, *h, *pw, *ph, VideoColor::Bt601Limited)
            }
            other => other.clone(),
        })
        .collect();
    assert_eq!(by_broker, recolored);
    assert_eq!(
        by_broker,
        [
            Shape::Config(
                Rung::Native,
                2560,
                1440,
                2560,
                1440,
                VideoColor::Bt601Limited
            ),
            Shape::Frame(Rung::Native, true),
            Shape::Frame(Rung::Native, false),
            Shape::Frame(Rung::Native, true),
            Shape::Config(Rung::Watch, 2560, 1440, 1280, 720, VideoColor::Bt601Limited),
            Shape::Frame(Rung::Watch, true),
            Shape::Frame(Rung::Watch, false),
            Shape::Frame(Rung::Native, false),
        ]
    );
    // Frame numbers count from 1 per session, across both rungs, as salsa encode's do.
    for numbers in [&encode_numbers, &broker_numbers] {
        assert_eq!(numbers[0], 1);
        assert!(numbers.windows(2).all(|w| w[0] < w[1]), "{numbers:?}");
    }

    // The broker's stats: salsa encode's keys, with its encoder and colour, the uploads, and
    // the broker's own counts. Its surfaces: the native rung's (the watch rung's went back).
    let stats = s.stats().await;
    for key in [
        "pid",
        "pss_kb",
        "cpu_ms",
        "frames",
        "keyframes",
        "refines",
        "bytes",
        "held",
        "bitrate",
        "qp_floor",
        "encode_us",
        "rungs",
    ] {
        assert!(stats.get(key).is_some(), "no {key} in {stats}");
    }
    assert_eq!(stats["pid"], std::process::id());
    assert_eq!(
        stats["encoder"],
        serde_json::json!({"kind": "broker", "backend": "software", "device": 0,
            "name": "software", "driver": "libaom", "preset": null})
    );
    assert_eq!(stats["color"], "bt601-limited");
    assert_eq!(stats["upload_us"]["n"], 3, "a sample per picture: {stats}");
    assert!(stats["upload_us"]["p50"].is_u64(), "{stats}");
    assert_eq!(stats["broker"]["sessions"], 1);
    assert_eq!(stats["broker"]["surfaces"]["in_use"], 1, "{stats}");
    assert_eq!(stats["broker"]["surfaces"]["free"], 1, "{stats}");
    assert_eq!(stats["rungs"]["watch"], serde_json::Value::Null);

    // Its key frames say BT.601 at limited range: primaries BT.709, transfer sRGB, matrix
    // SMPTE 170M.
    s.send(ToEncode::Keyframe { rung: Rung::Native }).await;
    match s.next_new().await {
        FromEncode::Frame {
            key: true, data, ..
        } => {
            assert!(data.len() <= MAX_ACCESS_UNIT);
            assert_eq!(colour(&data), (1, 13, 6, false));
        }
        other => panic!("expected a key frame, got {other:?}"),
    }
    s.send(ToEncode::Shutdown).await;
    assert_eq!(
        broker.next().await,
        FromBroker::Detached {
            session: id,
            failed: None
        }
    );
    broker.sup.send(&ToBroker::Shutdown).await.unwrap();
    assert_eq!(broker.task.await.unwrap(), Ok(()));
}

/// A session whose `Shutdown` or socket ends, or which the supervisor detaches, goes
/// alone: its channels close and its surfaces go back, and the broker serves the others and
/// takes new ones.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_detaches_one_session_and_the_broker_goes_on() {
    let device = Arc::new(Software::new());
    let (broker, _) = start(device.clone()).await;
    let (a, b, c) = (session(1), session(2), session(3));
    let sa = broker.attach(&a).await;
    let sb = broker.attach(&b).await;
    let sc = broker.attach(&c).await;
    for s in [&sa, &sb] {
        s.send(ToEncode::Start {
            rung: Rung::Native,
            level: Level::Full,
        })
        .await;
        let fd = memfd(&plain(64, 48, [1, 2, 3]), sealed());
        s.geometry(64, 48, &fd).await;
        s.picture(1, whole(64, 48)).await;
        assert!(matches!(s.next().await, FromEncode::Config { .. }));
    }
    assert_eq!(sb.stats().await["broker"]["sessions"], 3);
    assert_eq!(device.pool().stats().in_use, 2);

    // The edge's Shutdown ends that session, not the process.
    sa.send(ToEncode::Shutdown).await;
    assert_eq!(
        broker.next().await,
        FromBroker::Detached {
            session: a.clone(),
            failed: None
        }
    );
    assert_eq!(
        tokio::time::timeout(WAIT, sa.frame.recv::<EncodeToFrame>())
            .await
            .unwrap()
            .unwrap(),
        None,
        "its picture channel closed"
    );
    let stats = sb.stats().await;
    assert_eq!(stats["broker"]["sessions"], 2);
    assert_eq!(
        stats["broker"]["surfaces"]["in_use"], 1,
        "its surface went back: {stats}"
    );
    assert_eq!(stats["broker"]["surfaces"]["free"], 1);

    // The end of a session's edge socket ends it too.
    drop(sc);
    assert_eq!(
        broker.next().await,
        FromBroker::Detached {
            session: c.clone(),
            failed: None
        }
    );

    // The supervisor's Detach: its channels close.
    broker
        .sup
        .send(&ToBroker::Detach { session: b.clone() })
        .await
        .unwrap();
    assert_eq!(
        broker.next().await,
        FromBroker::Detached {
            session: b.clone(),
            failed: None
        }
    );
    assert_eq!(
        tokio::time::timeout(WAIT, sb.edge.recv::<FromEncode>())
            .await
            .unwrap()
            .unwrap(),
        None,
        "its edge channel closed"
    );
    // A Detach of a session it doesn't have is answered at once.
    broker
        .sup
        .send(&ToBroker::Detach { session: b.clone() })
        .await
        .unwrap();
    assert_eq!(
        broker.next().await,
        FromBroker::Detached {
            session: b,
            failed: None
        }
    );

    // The broker goes on: a session attaches again (its id is free again), on a surface from the
    // pool, zeroed.
    let sa = broker.attach(&a).await;
    sa.send(ToEncode::Start {
        rung: Rung::Native,
        level: Level::Full,
    })
    .await;
    let fd = memfd(&plain(64, 48, [9, 9, 9]), sealed());
    sa.geometry(64, 48, &fd).await;
    sa.picture(1, whole(64, 48)).await;
    assert!(matches!(sa.next().await, FromEncode::Config { .. }));
    let stats = sa.stats().await;
    assert_eq!(stats["broker"]["sessions"], 1);
    assert!(stats["broker"]["surfaces"]["zeroed"].as_u64().unwrap() >= 1);
}

/// A bad memfd ends its session alone, with `Detached{failed}`; the others go on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bad_memfd_detaches_its_session_alone() {
    let (broker, _) = start(Arc::new(Software::new())).await;
    let (a, b) = (session(1), session(2));
    let sa = broker.attach(&a).await;
    let sb = broker.attach(&b).await;
    for s in [&sa, &sb] {
        s.send(ToEncode::Start {
            rung: Rung::Native,
            level: Level::Full,
        })
        .await;
    }
    // Unsealed: refused, and only this session ends.
    let fd = memfd(&plain(64, 48, [1, 2, 3]), SealFlag::empty());
    sa.geometry(64, 48, &fd).await;
    match broker.next().await {
        FromBroker::Detached {
            session,
            failed: Some(detail),
        } => {
            assert_eq!(session, a);
            assert!(detail.contains("F_SEAL"), "{detail}");
        }
        other => panic!("expected a's failure, got {other:?}"),
    }
    let end = tokio::time::timeout(WAIT, sa.edge.recv::<FromEncode>())
        .await
        .unwrap();
    // Closed: cleanly, or reset when the broker failed the session before it read the edge's
    // Start (the two sockets aren't ordered), as salsa encode's exit would.
    assert!(
        match &end {
            Ok(None) => true,
            Err(salsa_ipc::IpcError::Io(e)) => e.kind() == std::io::ErrorKind::ConnectionReset,
            _ => false,
        },
        "{end:?}"
    );
    // The other session is served as before.
    let fd = memfd(&plain(64, 48, [1, 2, 3]), sealed());
    sb.geometry(64, 48, &fd).await;
    sb.picture(1, whole(64, 48)).await;
    assert!(matches!(sb.next().await, FromEncode::Config { .. }));
    assert!(matches!(
        sb.next().await,
        FromEncode::Frame { key: true, .. }
    ));
    // A Picture outside its picture is a bad memfd's too.
    sb.frame
        .send(&FrameToEncode::Picture {
            source: 2,
            damage: vec![Rect {
                x: 60,
                y: 0,
                width: 10,
                height: 10,
            }],
        })
        .await
        .unwrap();
    assert!(matches!(
        broker.next().await,
        FromBroker::Detached { failed: Some(_), session } if session == b
    ));
}

/// An `Attach` of a session the broker has already is refused, and its fds closed;
/// the session attached first is untouched.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn attach_refuses_a_session_it_already_has() {
    let (broker, _) = start(Arc::new(Software::new())).await;
    let id = session(7);
    let first = broker.attach(&id).await;
    let (answer, second) = broker.attach_raw(&id).await;
    assert_eq!(
        answer,
        FromBroker::Refused {
            session: id.clone(),
            reason: "already attached".into()
        }
    );
    // Its two channels were closed, before any hello.
    assert!(second.edge.hello(Channel::Encode).await.is_err());
    assert!(second.frame.hello(Channel::Picture).await.is_err());
    // An id that isn't a session's is refused too.
    let (answer, _) = broker.attach_raw("s-nope").await;
    assert!(matches!(answer, FromBroker::Refused { .. }), "{answer:?}");
    // The first is served.
    assert_eq!(first.stats().await["broker"]["sessions"], 1);
}

/// What holds an encode of [`Slow`]'s until the test lets it go.
#[derive(Default)]
struct Gate {
    /// An encode waits at it, and the test opened it.
    state: Mutex<(bool, bool)>,
    changed: Condvar,
}

impl Gate {
    /// An encode's wait for [`Gate::open`]. It ends after [`WAIT`] whatever the test did, so a
    /// test that failed leaves no thread behind.
    fn pass(&self) {
        let mut state = self.state.lock().unwrap();
        state.0 = true;
        self.changed.notify_all();
        drop(
            self.changed
                .wait_timeout_while(state, WAIT, |s| !s.1)
                .unwrap(),
        );
    }

    /// Waits until an encode is held at the gate.
    fn held(&self) {
        let state = self.state.lock().unwrap();
        let (state, _) = self
            .changed
            .wait_timeout_while(state, WAIT, |s| !s.0)
            .unwrap();
        assert!(state.0, "an encode began in time");
    }

    fn open(&self) {
        self.state.lock().unwrap().1 = true;
        self.changed.notify_all();
    }
}

/// How [`Slow`]'s encodes go.
#[derive(Clone)]
enum Encodes {
    /// Each blocks its session's thread until the test opens the gate, as NVENC's blocking
    /// finish() blocks it while the GPU works.
    Held(Arc<Gate>),
    /// Each panics, as a backend's bug would.
    Panic,
}

/// A device whose encodes block or panic: the software stand-in, wrapped.
struct Slow(Arc<Software>, Encodes);

struct SlowSession(SoftwareSession, Encodes);

struct SlowPicture(SoftwarePicture, Encodes);

impl Device for Slow {
    type Session = SlowSession;

    fn info(&self) -> DeviceInfo {
        self.0.info()
    }

    fn session(self: &Arc<Self>, shared: Arc<Shared>) -> SlowSession {
        SlowSession(self.0.session(shared), self.1.clone())
    }

    fn surfaces(&self) -> PoolStats {
        self.0.surfaces()
    }
}

impl Backend for SlowSession {
    type Picture = SlowPicture;

    fn color(&self) -> VideoColor {
        self.0.color()
    }

    fn codec(&self) -> salsa_ipc::encode::VideoCodec {
        self.0.codec()
    }

    fn picture(&mut self, rung: Rung, geometry: Geometry) -> Result<SlowPicture, StreamError> {
        Ok(SlowPicture(self.0.picture(rung, geometry)?, self.1.clone()))
    }

    fn encoder(&self) -> serde_json::Value {
        self.0.encoder()
    }
}

impl SessionBackend for SlowSession {
    fn shared(&self) -> &Arc<Shared> {
        self.0.shared()
    }
}

impl Picture for SlowPicture {
    fn geometry(&self) -> Geometry {
        self.0.geometry()
    }

    fn update(&mut self, memfd: &Memfd, damage: &[Rect]) -> Result<(), StreamError> {
        self.0.update(memfd, damage)
    }

    fn has_encoder(&self) -> bool {
        self.0.has_encoder()
    }

    fn drop_encoder(&mut self) {
        self.0.drop_encoder();
    }

    fn encode(
        &mut self,
        settings: &Settings,
        at_ms: u64,
        key: bool,
    ) -> Result<Option<AccessUnit>, StreamError> {
        match &self.1 {
            Encodes::Held(gate) => gate.pass(),
            Encodes::Panic => panic!("a backend's bug"),
        }
        self.0.encode(settings, at_ms, key)
    }
}

/// No session holds another. While one session's encode blocks its thread, another's
/// `Query` is answered, each time: the encode ends only once they all were. No answer is timed:
/// on a machine whose CPUs were all taken, one took 129 ms of a 50 ms bound with nothing held.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_busy_session_doesnt_hold_another() {
    let gate = Arc::new(Gate::default());
    let device = Slow(Arc::new(Software::new()), Encodes::Held(gate.clone()));
    let (broker, _) = start(Arc::new(device)).await;
    let busy = broker.attach(&session(1)).await;
    let other = broker.attach(&session(2)).await;
    busy.send(ToEncode::Start {
        rung: Rung::Native,
        level: Level::Full,
    })
    .await;
    let fd = memfd(&plain(64, 48, [1, 2, 3]), sealed());
    busy.geometry(64, 48, &fd).await;
    busy.picture(1, whole(64, 48)).await;
    // The busy session is in its encode from here until the gate opens.
    tokio::task::spawn_blocking({
        let gate = gate.clone();
        move || gate.held()
    })
    .await
    .unwrap();
    for _ in 0..3 {
        // Answered within the helpers' deadline, or the busy session held it.
        let stats = other.stats().await;
        assert_eq!(stats["broker"]["sessions"], 2);
    }
    // The busy session's access units come when its encode is done, and not before.
    let early = tokio::time::timeout(Duration::ZERO, busy.edge.recv::<FromEncode>()).await;
    assert!(early.is_err(), "before its encode was done: {early:?}");
    gate.open();
    assert!(matches!(busy.next().await, FromEncode::Config { .. }));
}

/// A session that panics (a backend's bug) ends alone, as a failure: the broker
/// reports `Detached{failed}`, closes its channels, gives back its surfaces and forgets it; the
/// other sessions and the broker go on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_panicking_session_detaches_alone() {
    let (broker, _) = start(Arc::new(Slow(Arc::new(Software::new()), Encodes::Panic))).await;
    let (a, b) = (session(1), session(2));
    let sa = broker.attach(&a).await;
    let sb = broker.attach(&b).await;
    sa.send(ToEncode::Start {
        rung: Rung::Native,
        level: Level::Full,
    })
    .await;
    let fd = memfd(&plain(64, 48, [1, 2, 3]), sealed());
    sa.geometry(64, 48, &fd).await;
    sa.picture(1, whole(64, 48)).await;
    assert_eq!(
        broker.next().await,
        FromBroker::Detached {
            session: a.clone(),
            failed: Some("the session's thread panicked".into())
        }
    );
    // Its edge channel is closed, as salsa encode's exit would close it.
    let end = tokio::time::timeout(WAIT, async {
        loop {
            match sa.edge.recv::<FromEncode>().await {
                Ok(Some(_)) => continue,
                other => return other,
            }
        }
    })
    .await
    .unwrap();
    assert!(
        match &end {
            Ok(None) => true,
            Err(salsa_ipc::IpcError::Io(e)) => e.kind() == std::io::ErrorKind::ConnectionReset,
            _ => false,
        },
        "{end:?}"
    );
    // The broker has forgotten it: the other session counts one, its surface is free again,
    // and the same id can attach anew.
    let stats = sb.stats().await;
    assert_eq!(stats["broker"]["sessions"], 1);
    assert_eq!(stats["broker"]["surfaces"]["in_use"], 0);
    let _again = broker.attach(&a).await;
    assert_eq!(sb.stats().await["broker"]["sessions"], 2);
}

/// Six vertical stripes, 16 pixels wide: black, white, red, green, blue and grey 128.
const STRIPES: [[u8; 3]; 6] = [
    [0, 0, 0],
    [255, 255, 255],
    [255, 0, 0],
    [0, 255, 0],
    [0, 0, 255],
    [128, 128, 128],
];

fn stripes(h: u16) -> Vec<u8> {
    let mut out = Vec::new();
    for _ in 0..h {
        for c in STRIPES {
            for _ in 0..16 {
                out.extend([c[0], c[1], c[2], 255]);
            }
        }
    }
    out
}

/// The stand-in converts to I420 at BT.601 limited range, as NVENC converts RGB, and
/// its stream says so in its VUI; decoded, its pictures are the source's colours again.
#[test]
fn software_backend_converts_with_bt601_limited_range() {
    // The formula: Y = 16 + 219 Y', Cb = 128 + 224 (B' - Y') / 1.772, Cr = 128 + 224 (R' - Y') /
    // 1.402, with Y' = 0.299 R' + 0.587 G' + 0.114 B'.
    let expected = [
        (16, 128, 128),
        (235, 128, 128),
        (81, 90, 240),
        (145, 54, 34),
        (41, 240, 110),
        (126, 128, 128),
    ];
    for (c, want) in STRIPES.iter().zip(expected) {
        let f = |v: u8| f32::from(v);
        assert_eq!(bt601_limited(f(c[0]), f(c[1]), f(c[2])), want, "{c:?}");
    }

    let device = Arc::new(Software::new());
    let (w, h) = (96, 32);
    let geometry = Geometry::fit(w, h, Rung::Native.fit_box());
    let mut picture = SoftwarePicture::new(device.clone(), geometry, DEFAULT_CODEC).unwrap();
    // A new picture is black at limited range.
    assert!(picture.i420().y.iter().all(|&y| y == 16));
    let fd = memfd(&stripes(h), sealed());
    let memfd = Memfd::check(fd, w, h).unwrap();
    picture.update(&memfd, &whole(w, h)).unwrap();
    let i = picture.i420();
    let cw = usize::from(geometry.coded_width);
    for (n, want) in expected.iter().enumerate() {
        let x = n * 16 + 8;
        assert_eq!(
            (
                i.y[8 * cw + x],
                i.u[4 * (cw / 2) + x / 2],
                i.v[4 * (cw / 2) + x / 2]
            ),
            *want,
            "stripe {n}"
        );
    }
    // The surface holds the picture's RGBA at its top left, class width × 4 bytes a row.
    let pitch = picture.class().pitch();
    assert_eq!(
        &picture.surface()[pitch + 16 * 2 * 4..][..4],
        [255, 0, 0, 255]
    );

    // Encoded: a key frame whose sequence header says BT.601 at limited range, which decodes
    // back to the stripes.
    let settings = Settings {
        qp_floor: 0,
        bitrate: 8_000_000,
        max_fps: 30.0,
        layers: 1,
        qp: None,
    };
    let au = picture.encode(&settings, 0, true).unwrap().unwrap();
    assert!(au.key);
    let mut decoder = salsa_aom::Decoder::new().unwrap();
    let mut d = decoder.decode(&au.data).unwrap();
    assert_eq!(
        (d.primaries, d.transfer, d.matrix, d.full_range),
        (1, 13, 6, false)
    );
    // Refinements bring it to the source.
    for t in 1..10 {
        let au = picture.encode(&settings, t * 33, false).unwrap().unwrap();
        d = decoder.decode(&au.data).unwrap();
    }
    let (ys, us) = (d.width, d.width.div_ceil(2));
    for (n, (y, cb, cr)) in expected.iter().enumerate() {
        let x = n * 16 + 8;
        let got = (d.y[16 * ys + x], d.u[8 * us + x / 2], d.v[8 * us + x / 2]);
        for (g, w) in [(got.0, *y), (got.1, *cb), (got.2, *cr)] {
            assert!(
                (i32::from(g) - i32::from(w)).abs() <= 2,
                "stripe {n}: decoded {got:?}, want {:?}",
                (y, cb, cr)
            );
        }
    }
}

/// A scaled rung's surface takes the mean of each f × f block of the memfd, for the
/// damaged rects widened to whole blocks and 2 × 2 chroma cells, clipped at the surface's edges;
/// the rest of the surface stays as it was.
#[test]
fn scaled_rungs_upload_the_mean_of_each_block() {
    let device = Arc::new(Software::new());
    // 4097 × 2160 on the native rung: f = 2, a picture of 2049 × 1080, whose last column is a
    // block one pixel wide.
    let (w, h) = (4097u16, 2160u16);
    let geometry = Geometry::fit(w, h, Rung::Native.fit_box());
    assert_eq!(
        (
            geometry.scale,
            geometry.picture_width,
            geometry.picture_height
        ),
        (2, 2049, 1080)
    );
    let class = class_of(&geometry, (16, 16)).unwrap();
    assert_eq!((class.width, class.height), (2560, 1600));
    // Every source pixel's value: a function of its place, different in each channel.
    let px = |x: usize, y: usize| -> [u8; 4] {
        [
            ((x * 7 + y * 3) % 251) as u8,
            ((x * 13 + y * 5) % 241) as u8,
            ((x + y * 11) % 239) as u8,
            255,
        ]
    };
    let mut rgba = vec![0u8; usize::from(w) * usize::from(h) * 4];
    for y in 0..usize::from(h) {
        for x in 0..usize::from(w) {
            rgba[(y * usize::from(w) + x) * 4..][..4].copy_from_slice(&px(x, y));
        }
    }
    let memfd = Memfd::check(memfd(&rgba, sealed()), w, h).unwrap();
    let mut picture = SoftwarePicture::new(device, geometry, DEFAULT_CODEC).unwrap();
    // Two damaged rects: one at odd offsets, and one at the right edge.
    let damage = [
        Rect {
            x: 101,
            y: 51,
            width: 9,
            height: 7,
        },
        Rect {
            x: 4090,
            y: 0,
            width: 7,
            height: 4,
        },
    ];
    picture.update(&memfd, &damage).unwrap();
    let mean = |px0: usize, py0: usize| -> [u8; 4] {
        let mut sum = [0u32; 4];
        let mut n = 0;
        for y in py0 * 2..(py0 * 2 + 2).min(usize::from(h)) {
            for x in px0 * 2..(px0 * 2 + 2).min(usize::from(w)) {
                for (s, v) in sum.iter_mut().zip(px(x, y)) {
                    *s += u32::from(v);
                }
                n += 1;
            }
        }
        sum.map(|s| ((s + n / 2) / n) as u8)
    };
    let pitch = class.pitch();
    let at = |s: &[u8], x: usize, y: usize| -> [u8; 4] {
        s[y * pitch + x * 4..][..4].try_into().unwrap()
    };
    let surface = picture.surface();
    // The first rect covers source columns 101–109 and rows 51–57: picture columns 50–54 and
    // rows 25–28, widened to chroma cells: columns 50–55 and rows 24–29.
    for y in 24..30 {
        for x in 50..56 {
            assert_eq!(at(surface, x, y), mean(x, y), "({x}, {y})");
        }
    }
    // Beyond the widened area, nothing was written.
    for (x, y) in [(49, 25), (56, 25), (52, 23), (52, 30)] {
        assert_eq!(at(surface, x, y), [0; 4], "({x}, {y})");
    }
    // The right edge: picture columns 2044–2048, the last a 1 × 2 block.
    for y in 0..2 {
        for x in 2044..2049 {
            assert_eq!(at(surface, x, y), mean(x, y), "({x}, {y})");
        }
    }
    assert_eq!(at(surface, 2049, 0), [0; 4], "beyond the picture");
}

/// The NVENC settings, built without a GPU, field by field: H.264 High with CABAC, no
/// B-frames, an infinite GOP, CBR at the rung's bitrate with a one-frame VBV and the QP floor, the
/// SPS and PPS before each IDR, one slice, no AUD and no SEI, the VUI, and two temporal
/// layers without prefix NAL units on the watch rung.
#[test]
fn nvenc_config_is_high_cabac_cbr_with_a_one_frame_vbv() {
    use moq_nvenc::sys::nvEncodeAPI::*;
    use salsa_broker::nvenc::{config, h264_config, preset_guid};
    let settings = Settings {
        qp_floor: 8,
        bitrate: 6_000_000,
        max_fps: 30.0,
        layers: 2,
        qp: None,
    };
    let c = config(NV_ENC_CONFIG::default(), &settings, 2);
    assert_eq!(c.profileGUID, NV_ENC_H264_PROFILE_HIGH_GUID);
    assert_eq!(c.gopLength, NVENC_INFINITE_GOPLENGTH);
    assert_eq!(c.frameIntervalP, 1, "no B-frames");
    let rc = &c.rcParams;
    assert_eq!(rc.version, NV_ENC_RC_PARAMS_VER);
    assert_eq!(
        rc.rateControlMode,
        NV_ENC_PARAMS_RC_MODE::NV_ENC_PARAMS_RC_CBR
    );
    assert_eq!((rc.averageBitRate, rc.maxBitRate), (6_000_000, 6_000_000));
    assert_eq!(
        (rc.vbvBufferSize, rc.vbvInitialDelay),
        (200_000, 200_000),
        "one frame at 30"
    );
    assert_eq!(rc.enableMinQP(), 1);
    assert_eq!(
        (rc.minQP.qpIntra, rc.minQP.qpInterP, rc.minQP.qpInterB),
        (8, 8, 8)
    );
    assert_eq!(rc.enableLookahead(), 0);

    for (layers, svc) in [(2, true), (1, false)] {
        let h = h264_config(layers);
        assert_eq!(
            h.entropyCodingMode,
            NV_ENC_H264_ENTROPY_CODING_MODE::NV_ENC_H264_ENTROPY_CODING_MODE_CABAC
        );
        assert_eq!(h.idrPeriod, NVENC_INFINITE_GOPLENGTH);
        assert_eq!(h.repeatSPSPPS(), 1);
        assert_eq!(h.disableSPSPPS(), 0);
        assert_eq!(
            (h.sliceMode, h.sliceModeData),
            (3, 1),
            "one slice a picture"
        );
        assert_eq!(h.chromaFormatIDC, 1);
        assert_eq!(h.outputAUD(), 0);
        for sei in [
            h.outputBufferingPeriodSEI(),
            h.outputPictureTimingSEI(),
            h.outputRecoveryPointSEI(),
            h.enableScalabilityInfoSEI(),
            h.outputFramePackingSEI(),
            h.enableTimeCode(),
        ] {
            assert_eq!(sei, 0, "no SEI");
        }
        let v = &h.h264VUIParameters;
        assert_eq!(v.videoSignalTypePresentFlag, 1);
        assert_eq!(
            v.videoFormat,
            NV_ENC_VUI_VIDEO_FORMAT::NV_ENC_VUI_VIDEO_FORMAT_UNSPECIFIED
        );
        assert_eq!(v.videoFullRangeFlag, 0, "limited range");
        assert_eq!(v.colourDescriptionPresentFlag, 1);
        assert_eq!(
            v.colourPrimaries,
            NV_ENC_VUI_COLOR_PRIMARIES::NV_ENC_VUI_COLOR_PRIMARIES_BT709
        );
        assert_eq!(
            v.transferCharacteristics,
            NV_ENC_VUI_TRANSFER_CHARACTERISTIC::NV_ENC_VUI_TRANSFER_CHARACTERISTIC_SRGB
        );
        assert_eq!(
            v.colourMatrix,
            NV_ENC_VUI_MATRIX_COEFFS::NV_ENC_VUI_MATRIX_COEFFS_SMPTE170M
        );
        assert_eq!(h.enableTemporalSVC(), u32::from(svc));
        assert_eq!(
            (h.numTemporalLayers, h.maxTemporalLayers),
            (u32::from(layers), u32::from(layers))
        );
        assert_eq!(
            h.disableSVCPrefixNalu(),
            u32::from(svc),
            "no prefix NAL units"
        );
    }
    // The presets: p1 to p7.
    assert_eq!(preset_guid("p1"), Some(NV_ENC_PRESET_P1_GUID));
    assert_eq!(preset_guid("p4"), Some(NV_ENC_PRESET_P4_GUID));
    assert_eq!(preset_guid("p7"), Some(NV_ENC_PRESET_P7_GUID));
    assert_eq!(preset_guid("p8"), None);
    assert_eq!(
        salsa_broker::nvenc::INPUT,
        NV_ENC_BUFFER_FORMAT::NV_ENC_BUFFER_FORMAT_ABGR
    );
    assert_eq!(salsa_broker::nvenc::COLOR, VideoColor::Bt601Limited);
}

/// A driver directory without `libcuda.so.1` makes the broker unavailable, naming
/// it, on any machine (one with a driver installed elsewhere too); and on a machine with no
/// driver, nvenc is unavailable for the missing library.
#[test]
fn nvenc_needs_libcuda_in_its_driver_dir() {
    let empty = std::env::temp_dir().join(format!("salsa-empty-driver-{}", std::process::id()));
    std::fs::create_dir_all(&empty).unwrap();
    let reason = salsa_broker::nvenc::load(0, Some(&empty), "p1")
        .err()
        .expect("unavailable");
    std::fs::remove_dir_all(&empty).unwrap();
    assert!(reason.contains("libcuda.so.1"), "{reason}");
    assert!(reason.contains(&empty.display().to_string()), "{reason}");
    // A preset that isn't one.
    let reason = salsa_broker::nvenc::load(0, None, "p9")
        .err()
        .expect("unavailable");
    assert!(reason.contains("p9"), "{reason}");
    // Without a GPU, the library is what's missing.
    if !moq_nvenc::cuda_present() {
        let reason = salsa_broker::nvenc::load(0, None, "p1")
            .err()
            .expect("unavailable");
        assert!(
            reason.contains("libcuda.so.1") || reason.contains("libnvidia-encode.so.1"),
            "{reason}"
        );
    }
}

/// A device that reads a GPU's use: the software stand-in, with a fixed reading.
struct Measured(Arc<Software>, salsa_ipc::broker::GpuUsage);

impl Device for Measured {
    type Session = SoftwareSession;

    fn info(&self) -> DeviceInfo {
        self.0.info()
    }

    fn session(self: &Arc<Self>, shared: Arc<Shared>) -> SoftwareSession {
        self.0.session(shared)
    }

    fn surfaces(&self) -> PoolStats {
        self.0.surfaces()
    }

    fn usage(&self) -> Option<salsa_ipc::broker::GpuUsage> {
        Some(self.1)
    }
}

/// The GPU broker's telemetry: a broker whose device reads its GPU's use sends it to the
/// supervisor right after Ready (then every few seconds), and goes on serving; the software
/// stand-in, which has no GPU, sends none (the other tests' Attach answers come straight after
/// Ready).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broker_sends_its_gpu_s_use_after_ready() {
    let usage = salsa_ipc::broker::GpuUsage {
        encoder_percent: Some(12),
        memory_used: Some(512 << 20),
        memory_total: Some(24 << 30),
        encoder_sessions: Some(1),
        encoder_fps: None,
        encoder_latency_us: None,
    };
    let (broker, ready) = start(Arc::new(Measured(Arc::new(Software::new()), usage))).await;
    assert!(matches!(ready, FromBroker::Ready { .. }), "{ready:?}");
    assert_eq!(broker.next().await, FromBroker::Usage(usage));
    broker.attach(&session(1)).await;

    let (broker, _) = start(Arc::new(Software::new())).await;
    let (answer, _s) = broker.attach_raw(&session(2)).await;
    assert_eq!(
        answer,
        FromBroker::Attached {
            session: session(2)
        }
    );
}
