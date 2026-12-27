//! `salsa encode`: one per desktop session (the `full` class), started by the supervisor beside
//! the session's adapter and `salsa frame`.
//!
//! It turns `salsa frame`'s picture into video: AV1, with libaom ([`backend::Software`]; H.264
//! with OpenH264 too in a build with the crate's `h264` feature, which no build Salsa ships
//! has). Its stream
//! logic and serve loop ([`serve_with`]) are the GPU encode broker's too, on the
//! broker's backends. It reads the picture from a sealed
//! memfd ([`picture`]; [`salsa_ipc::picture`], fd 4), and takes only fixed messages from the edge
//! ([`salsa_ipc::encode`], fd 3), so it has never parsed a byte the target sent. Its access units
//! go to the edge, never through `salsa frame`. It holds no credential, reaches no network, and
//! runs in the adapter's sandbox.
//!
//! A memfd that fails its checks logs error `bad picture memfd`, and an encoder error `encoder
//! failed`; either exits 1. `Shutdown`, or the end of the edge's socket, exits 0. The end of the
//! picture socket doesn't end it: it encodes nothing more, and waits for the edge.

use std::os::fd::OwnedFd;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use salsa_ipc::encode::{FromEncode, Rung, ToEncode};
use salsa_ipc::picture::{EncodeToFrame, FrameToEncode};
use salsa_ipc::{Channel, IpcError, IpcSocket};
use tokio::time::Instant;

pub mod av1;
pub mod backend;
pub mod cbr;
pub mod constraint;
#[cfg(feature = "h264")]
pub mod h264;
pub mod look;
pub mod picture;
pub mod sandbox;
pub mod shown;
pub mod stream;

use backend::{Backend, Software};
use stream::{Stream, StreamError};

/// The edge's IPC socket.
const EDGE_FD: i32 = 3;
/// The picture socket to `salsa frame`.
const PICTURE_FD: i32 = 4;

/// `salsa encode`'s command line.
#[derive(Debug, Clone)]
pub struct Args {
    /// The session id, for logs.
    pub session: String,
    /// The supervisor's pid: it exits at once if its parent is already someone else.
    pub parent: u32,
}

/// Runs `salsa encode` to completion.
pub fn main(args: Args) -> ExitCode {
    // Die with the supervisor, and hold only stdio (stderr is the session's pipe to the edge),
    // the edge's socket and the picture socket.
    if let Err(e) = salsa_ipc::inherit::start(args.parent, &[EDGE_FD, PICTURE_FD]) {
        eprintln!("salsa encode: {e}");
        return ExitCode::FAILURE;
    }
    // Before the sandbox, whose seccomp filter kills pidfd_getfd.
    let (edge, picture) = match salsa_ipc::inherit::claim(&[EDGE_FD, PICTURE_FD]) {
        Ok(mut fds) => {
            let picture = fds.remove(1);
            (fds.remove(0), picture)
        }
        Err(e) => {
            eprintln!("salsa encode: taking the inherited fds: {e}");
            return ExitCode::FAILURE;
        }
    };
    init_logging();
    // Before the sandbox, after which nothing under /proc opens.
    salsa_sandbox::pss::open();
    // One thread: tokio's current-thread runtime starts none, and no encoder exists before the
    // sandbox is applied (`run`): OpenH264 runs with one thread, and libaom starts its workers
    // when its encoder is made, at the first `Geometry`, as threads of the sandboxed process.
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            tracing::error!(session = %args.session, "starting the runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(run(&args.session, edge, picture));
    runtime.shutdown_timeout(Duration::from_millis(100));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Fatal::Reported) => ExitCode::FAILURE,
        Err(Fatal::Other(e)) => {
            tracing::error!(session = %args.session, "{e}");
            ExitCode::FAILURE
        }
    }
}

/// Logs go to stderr, the session's pipe to the edge, which tags them with the session id. No
/// timestamps: the edge adds its own. Lines stay short, so the three writers never interleave.
fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .without_time()
        .with_target(false)
        .init();
}

/// Why `salsa encode` exits 1.
#[derive(Debug, PartialEq, Eq)]
pub enum Fatal {
    /// Already logged: `bad picture memfd` or `encoder failed`.
    Reported,
    Other(String),
}

impl From<IpcError> for Fatal {
    fn from(e: IpcError) -> Self {
        Self::Other(format!("IPC: {e}"))
    }
}

impl From<StreamError> for Fatal {
    fn from(e: StreamError) -> Self {
        match e {
            StreamError::Memfd(detail) => tracing::error!(%detail, "bad picture memfd"),
            StreamError::Encoder(detail) => tracing::error!(%detail, "encoder failed"),
        }
        Self::Reported
    }
}

/// The hellos, the sandbox, then [`serve`].
async fn run(session: &str, edge: OwnedFd, picture: OwnedFd) -> Result<(), Fatal> {
    let edge = IpcSocket::from_owned(edge).map_err(|e| Fatal::Other(e.to_string()))?;
    let picture = IpcSocket::from_owned(picture).map_err(|e| Fatal::Other(e.to_string()))?;
    edge.hello(Channel::Encode).await?;
    picture.hello(Channel::Picture).await?;
    match sandbox::profile().and_then(|p| p.apply()) {
        Ok(applied) => applied.log(Some(session)),
        Err(e) => return Err(Fatal::Other(format!("the sandbox: {e}"))),
    }
    serve(edge, picture).await
}

/// Serves the edge's and `salsa frame`'s sockets, after their hellos, until `Shutdown` or the
/// end of the edge's socket: [`serve_with`] on [`Software`], ending the process as `salsa encode`
/// does.
pub async fn serve(edge: IpcSocket, picture: IpcSocket) -> Result<(), Fatal> {
    let stream = Stream::new(Software::default(), Instant::now());
    match serve_with(edge, picture, stream, stats, std::future::pending()).await {
        Ok(()) => Ok(()),
        Err(ServeError::Stream(e)) => Err(e.into()),
        Err(ServeError::Ipc(e)) => Err(Fatal::Other(e)),
    }
}

/// Why [`serve_with`] failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServeError {
    /// A bad memfd or an encoder error: `bad picture memfd` or `encoder failed`.
    Stream(StreamError),
    /// A socket failed: its detail.
    Ipc(String),
}

/// Serves one desktop session's two sockets, after their hellos, on `stream`: the edge's
/// [`ToEncode`] and `salsa frame`'s [`FrameToEncode`], with the same meaning in `salsa encode` and
/// in the GPU broker. It returns at `Shutdown`, the end of the edge's
/// socket or `stop`; the end of the picture socket doesn't end it: it encodes nothing more, and
/// waits for the edge. `stats` makes a `Query`'s JSON.
///
/// Uploads and encodes run in place on a current-thread runtime (`salsa encode`'s, and each GPU
/// broker session's own thread), and through `block_in_place` on a multi-thread one, so a slow
/// encoder never holds another task's thread.
pub async fn serve_with<B: Backend>(
    edge: IpcSocket,
    picture: IpcSocket,
    mut stream: Stream<B>,
    stats: fn(&Stream<B>) -> String,
    stop: impl std::future::Future<Output = ()>,
) -> Result<(), ServeError> {
    let ipc = |e: IpcError| ServeError::Ipc(format!("IPC: {e}"));
    let edge = Arc::new(edge);
    let picture = Arc::new(picture);
    let mut from_edge = edge.clone().spawn_reader::<ToEncode>();
    let mut from_frame = picture.clone().spawn_reader::<FrameToEncode>();
    let mut frame_open = true;
    // The next `Picture`'s rects that went to the viewer as they are (`Quiet`).
    let mut quiet = Vec::new();
    tokio::pin!(stop);
    loop {
        let deadline = stream.deadline();
        tokio::select! {
            () = &mut stop => return Ok(()),
            m = from_edge.recv() => match m {
                Some(Ok((ToEncode::Start { rung, level }, _))) => {
                    blocking(|| stream.start(rung, level)).map_err(ServeError::Stream)?;
                }
                Some(Ok((ToEncode::Codec { codec }, _))) => {
                    blocking(|| stream.codec(codec)).map_err(ServeError::Stream)?;
                }
                Some(Ok((ToEncode::Stop { rung }, _))) => blocking(|| stream.stop(rung)),
                Some(Ok((ToEncode::Keyframe { rung }, _))) => stream.keyframe(rung),
                Some(Ok((ToEncode::Hold { rung, held }, _))) => stream.hold(rung, held),
                Some(Ok((ToEncode::Input, _))) => stream.input(Instant::now()),
                Some(Ok((ToEncode::Pressed { on }, _))) => stream.pressed(on),
                Some(Ok((ToEncode::Exact { rung, on }, _))) => {
                    stream.exact(rung, on, Instant::now())
                }
                Some(Ok((ToEncode::Sharpen { rung, exact }, _))) => {
                    stream.sharpen(rung, &exact, Instant::now())
                }
                Some(Ok((ToEncode::Rate { rung, bps }, _))) => stream.rate(rung, bps),
                Some(Ok((ToEncode::Pace { rung, interval_ms }, _))) => {
                    stream.pace(rung, interval_ms, Instant::now());
                }
                Some(Ok((ToEncode::Query { id }, _))) => {
                    let json = stats(&stream);
                    edge.send(&FromEncode::Reply { id, json }).await.map_err(ipc)?;
                }
                Some(Ok((ToEncode::Shutdown, _))) => return Ok(()),
                None => return Ok(()),
                Some(Err(e)) => return Err(ipc(e)),
            },
            m = from_frame.recv(), if frame_open => match m {
                Some(Ok((FrameToEncode::Geometry { width, height }, mut fds))) => {
                    let fd = fds.pop().expect("Geometry carries one fd");
                    blocking(|| stream.geometry(fd, width, height)).map_err(ServeError::Stream)?;
                }
                Some(Ok((FrameToEncode::Quiet { rects }, _))) => quiet = rects,
                Some(Ok((FrameToEncode::Picture { source, damage }, _))) => {
                    let quiet = std::mem::take(&mut quiet);
                    blocking(|| stream.picture_quiet(source, &damage, &quiet))
                        .map_err(ServeError::Stream)?;
                    match picture.send(&EncodeToFrame::Taken { source }).await {
                        Ok(()) | Err(IpcError::Closed) => {}
                        Err(e) => {
                            return Err(ServeError::Ipc(format!("the picture channel: {e}")));
                        }
                    }
                }
                Some(Err(e)) => return Err(ServeError::Ipc(format!("the picture channel: {e}"))),
                // salsa frame is gone: encode nothing more, and wait for the edge.
                None => frame_open = false,
            },
            () = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {}
        }
        if !frame_open {
            continue;
        }
        let made = blocking(|| stream.pump(Instant::now())).map_err(ServeError::Stream)?;
        for m in made {
            edge.send(&m).await.map_err(ipc)?;
        }
    }
}

/// Runs `f`, which may block on the CPU or a GPU: in place on a current-thread runtime, through
/// `block_in_place` on a multi-thread one, whose other tasks then go on on other threads.
fn blocking<R>(f: impl FnOnce() -> R) -> R {
    match tokio::runtime::Handle::try_current().map(|h| h.runtime_flavor()) {
        Ok(tokio::runtime::RuntimeFlavor::MultiThread) => tokio::task::block_in_place(f),
        _ => f(),
    }
}

/// The dev stats: `salsa
/// encode`'s Reply, which the broker's extends. `frames`, `keyframes`, `refines` and `bytes` are
/// summed over the rungs; `bitrate`, `qp_floor` and `encode_us` are the native rung's if it is
/// started, else the watch rung's; `rungs` has each one's own, null when stopped, with `rate`,
/// the edge's rate control's last `Rate`, which `bitrate` is no more than, and `qp`, the
/// low-delay CBR's QP for its last access unit (null while the encoder's rate control picks it),
/// and on the native rung `constraint`, its step under constraint ([`constraint::Constraint::json`]).
/// `encoder` is the backend's, and `color` its streams'.
pub fn stats_json<B: Backend>(stream: &Stream<B>) -> serde_json::Map<String, serde_json::Value> {
    use serde_json::{Value, json};
    let rung = |r: Rung| {
        stream.rung(r).map_or(Value::Null, |r| {
            let c = &r.counts;
            json!({
                "level": r.level.name(),
                "held": r.held(),
                "picture": r.picture_size().map(|(w, h)| [w, h]),
                "fps": r.fps(),
                "layers": r.layers(),
                "frames": c.frames,
                "keyframes": c.keyframes,
                "refines": c.refines,
                "droppable": c.droppable,
                "bytes": c.bytes,
                "bitrate": r.bitrate(),
                "rate": r.rate(),
                "qp_floor": r.qp_floor(),
                "qp": r.qp(),
                "constraint": (r.rung == Rung::Native).then(|| r.constraint().json(Instant::now())),
                "late_pace_ms": r.late_pace(Instant::now()).map(|d| d.as_millis() as u64),
                "encode_us": percentiles(&c.encode_us),
            })
        })
    };
    let started: Vec<_> = Rung::ALL.iter().filter_map(|&r| stream.rung(r)).collect();
    let sum = |f: fn(&stream::Counts) -> u64| started.iter().map(|r| f(&r.counts)).sum::<u64>();
    let lead = started.first();
    let json = json!({
        "pid": std::process::id(),
        "pss_kb": salsa_sandbox::pss::pss_kb(),
        "cpu_ms": salsa_sandbox::pss::cpu_ms(),
        "frames": sum(|c| c.frames),
        "keyframes": sum(|c| c.keyframes),
        "refines": sum(|c| c.refines),
        "bytes": sum(|c| c.bytes),
        "held": stream.held(),
        "bitrate": lead.and_then(|r| r.bitrate()),
        "qp_floor": lead.map_or(0, |r| r.qp_floor()),
        "encode_us": lead.map_or_else(
            || percentiles(&std::collections::VecDeque::new()),
            |r| percentiles(&r.counts.encode_us),
        ),
        "rungs": {"native": rung(Rung::Native), "watch": rung(Rung::Watch)},
        "encoder": stream.backend().encoder(),
        "color": stream.backend().color().name(),
    });
    match json {
        Value::Object(map) => map,
        _ => unreachable!("an object"),
    }
}

/// `n`, `p50` and `p95` of some µs samples (null percentiles when there are none).
pub fn percentiles(samples: &std::collections::VecDeque<u64>) -> serde_json::Value {
    let mut us: Vec<u64> = samples.iter().copied().collect();
    us.sort_unstable();
    let pct = |p: usize| (!us.is_empty()).then(|| us[(us.len() - 1) * p / 100]);
    serde_json::json!({"n": us.len(), "p50": pct(50), "p95": pct(95)})
}

/// `salsa encode`'s stats: [`stats_json`].
fn stats(stream: &Stream<Software>) -> String {
    serde_json::Value::Object(stats_json(stream)).to_string()
}
