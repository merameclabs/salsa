//! `salsa broker`: the GPU encode broker. One per GPU, started by the
//! supervisor when the config has `[gpu]`; it encodes people's desktop sessions' V instead of each
//! session's own `salsa encode`.
//!
//! It takes only fixed messages: [`ToBroker`] from the supervisor (fd 3), and on each attached
//! session's two channels the edge's [`salsa_ipc::encode::ToEncode`] and `salsa frame`'s
//! [`salsa_ipc::picture::FrameToEncode`]. It reads a picture only from `salsa frame`'s sealed
//! memfd, with `pread`, after `salsa encode`'s checks, so it never parses a byte the target sent.
//! A session is served exactly as `salsa encode` serves one ([`salsa_encode::serve_with`], on the
//! same `Stream`), on a backend of the broker's: NVENC on the GPU, or the software stand-in
//! ([`software`]). Each session runs on a thread of its own, with a current-thread runtime, as one
//! `salsa encode` would: its uploads and encodes (NVENC's blocking `finish()` included) never delay
//! another session's messages, and an NVENC session, which can't move between threads, stays on
//! its own. A session's failure ends that session alone; `Shutdown` from the edge ends that
//! session, not the process. On NVENC, it sends the supervisor its GPU's use ([`nvml`]) every
//! [`GPU_USAGE_EVERY_S`] seconds, from Ready on.

use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use salsa_encode::backend::Backend;
use salsa_encode::stream::{Stream, StreamError};
use salsa_encode::{ServeError, percentiles, serve_with, stats_json};
use salsa_ipc::broker::{FromBroker, GpuUsage, ToBroker, valid_session};
use salsa_ipc::control::{GPU_PRESET, GPU_USAGE_EVERY_S, GpuBackend};
use salsa_ipc::{Channel, IpcError, IpcSocket};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

pub mod bench;
pub mod check;
pub mod nvenc;
pub mod nvml;
pub mod pool;
pub mod sandbox;
pub mod software;

use pool::PoolStats;

/// The supervisor's IPC socket.
const SUPERVISOR_FD: i32 = 3;

/// `salsa broker`'s command line.
#[derive(Debug, Clone)]
pub struct Args {
    /// The supervisor's pid: it exits at once if its parent is already someone else.
    pub parent: u32,
    pub backend: GpuBackend,
    /// The CUDA device.
    pub device: u32,
    /// `[gpu] driver_dir`: the directory of the driver's libraries, which is its
    /// `LD_LIBRARY_PATH` too.
    pub driver_dir: Option<std::path::PathBuf>,
    /// NVENC's preset, `p1` to `p7`.
    pub preset: Option<String>,
}

/// What `Ready` says of the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub backend: &'static str,
    pub device: u32,
    pub name: String,
    pub driver: String,
    pub preset: Option<String>,
}

impl DeviceInfo {
    /// Its fields as JSON, for the stats' `encoder` and `salsa gpu`'s reports.
    pub fn json(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut m = serde_json::Map::new();
        m.insert("backend".into(), self.backend.into());
        m.insert("device".into(), self.device.into());
        m.insert("name".into(), self.name.clone().into());
        m.insert("driver".into(), self.driver.clone().into());
        m.insert("preset".into(), self.preset.clone().into());
        m
    }
}

/// What every session of a broker shares: the device's description, and the counts the stats
/// report.
pub struct Shared {
    pub info: DeviceInfo,
    /// Sessions attached now.
    sessions: AtomicUsize,
    surfaces: Box<dyn Fn() -> PoolStats + Send + Sync>,
}

impl Shared {
    /// The stats' `encoder`.
    pub fn encoder_json(&self) -> serde_json::Value {
        let mut m = serde_json::Map::new();
        m.insert("kind".into(), "broker".into());
        m.extend(self.info.json());
        m.into()
    }

    pub fn sessions(&self) -> usize {
        self.sessions.load(Ordering::Relaxed)
    }

    pub fn surfaces(&self) -> PoolStats {
        (self.surfaces)()
    }
}

/// A [`Shared`] for `device` outside a broker: for `salsa gpu check` and `bench`, which use the
/// backends in-process.
pub fn shared_for<D: Device>(device: &Arc<D>) -> Arc<Shared> {
    let surfaces = device.clone();
    Arc::new(Shared {
        info: device.info(),
        sessions: AtomicUsize::new(0),
        surfaces: Box::new(move || surfaces.surfaces()),
    })
}

/// A device the broker encodes on: it makes each attached session's backend.
pub trait Device: Send + Sync + 'static {
    type Session: SessionBackend;

    fn info(&self) -> DeviceInfo;

    /// A new session's backend.
    fn session(self: &Arc<Self>, shared: Arc<Shared>) -> Self::Session;

    /// The surface pool's counts.
    fn surfaces(&self) -> PoolStats;

    /// The GPU's use now, for the telemetry: None where there is no GPU to read (the software
    /// stand-in) or NVML didn't load.
    fn usage(&self) -> Option<GpuUsage> {
        None
    }
}

/// One session's backend in the broker: made, used and dropped on the session's own thread.
pub trait SessionBackend: Backend + 'static {
    fn shared(&self) -> &Arc<Shared>;
}

/// Runs `salsa broker` to completion.
pub fn main(args: Args) -> ExitCode {
    // Die with the supervisor, and hold only stdio (stderr is salsa serve's own) and fd 3.
    if let Err(e) = salsa_ipc::inherit::start(args.parent, &[SUPERVISOR_FD]) {
        eprintln!("salsa broker: {e}");
        return ExitCode::FAILURE;
    }
    // Before the sandbox, whose seccomp filter kills pidfd_getfd.
    let supervisor = match salsa_ipc::inherit::claim(&[SUPERVISOR_FD]) {
        Ok(mut fds) => fds.remove(0),
        Err(e) => {
            eprintln!("salsa broker: taking the inherited fd: {e}");
            return ExitCode::FAILURE;
        }
    };
    init_logging();
    // Before the sandbox, after which nothing under /proc opens.
    salsa_sandbox::pss::open();
    // While the process is one thread: the runtime, and the driver's own threads, come after.
    let profile = sandbox::profile(args.backend, args.device, args.driver_dir.as_deref());
    match profile.and_then(|p| p.apply()) {
        Ok(applied) => applied.log(None),
        Err(e) => {
            tracing::error!("the sandbox: {e}");
            return ExitCode::FAILURE;
        }
    }
    // The supervisor's channel on this thread; each session gets a thread of its own.
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            tracing::error!("starting the runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(run(args, supervisor));
    runtime.shutdown_timeout(std::time::Duration::from_millis(100));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// Logs go to stderr, salsa serve's own. No timestamps: salsa serve's log has its own.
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

/// The hello, the backend, then `Ready` and [`serve`], or `Unavailable` and exit 1.
async fn run(args: Args, supervisor: OwnedFd) -> Result<(), String> {
    let supervisor = IpcSocket::from_owned(supervisor).map_err(|e| e.to_string())?;
    supervisor
        .hello(Channel::Broker)
        .await
        .map_err(|e| format!("the supervisor's channel: {e}"))?;
    match args.backend {
        GpuBackend::Software => serve(Arc::new(software::Software::new()), supervisor).await,
        // The driver and the device, inside the sandbox.
        GpuBackend::Nvenc => {
            let preset = args.preset.as_deref().unwrap_or(GPU_PRESET);
            match nvenc::load(args.device, args.driver_dir.as_deref(), preset) {
                Ok(device) => serve(Arc::new(device), supervisor).await,
                Err(reason) => unavailable(&supervisor, reason).await,
            }
        }
    }
}

/// Tells the supervisor the broker can't serve, and why; the broker then exits 1.
async fn unavailable(supervisor: &IpcSocket, reason: String) -> Result<(), String> {
    supervisor
        .send(&FromBroker::Unavailable {
            reason: reason.clone(),
        })
        .await
        .map_err(|e| format!("the supervisor's channel: {e}"))?;
    Err(format!("unavailable: {reason}"))
}

/// A session's end, from its task to the broker's loop: its id, and `failed`'s detail.
type SessionEnd = (String, Option<String>);

/// Serves the supervisor's channel, after its hello, on `device`: `Ready`, then each `Attach`,
/// `Detach` and `Shutdown`, until `Shutdown` or the channel's end.
pub async fn serve<D: Device>(device: Arc<D>, supervisor: IpcSocket) -> Result<(), String> {
    let shared = shared_for(&device);
    let info = &shared.info;
    let supervisor = Arc::new(supervisor);
    let channel = |e: IpcError| format!("the supervisor's channel: {e}");
    supervisor
        .send(&FromBroker::Ready {
            backend: info.backend.into(),
            device: info.device,
            name: info.name.clone(),
            driver: info.driver.clone(),
            preset: info.preset.clone(),
        })
        .await
        .map_err(channel)?;
    let mut from_supervisor = supervisor.clone().spawn_reader::<ToBroker>();
    let (ended_tx, mut ended) = mpsc::unbounded_channel::<SessionEnd>();
    // The first reading goes at once.
    let mut read_usage = tokio::time::interval(std::time::Duration::from_secs(GPU_USAGE_EVERY_S));
    read_usage.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Each attached session's stop, taken by its Detach.
    let mut sessions: HashMap<String, Option<oneshot::Sender<()>>> = HashMap::new();
    loop {
        tokio::select! {
            m = from_supervisor.recv() => match m {
                Some(Ok((ToBroker::Attach { session }, fds))) => {
                    let refused = if !valid_session(&session) {
                        Some("not a session id")
                    } else if sessions.contains_key(&session) {
                        Some("already attached")
                    } else if fds.len() != 2 {
                        Some("an Attach needs two fds")
                    } else {
                        None
                    };
                    if let Some(reason) = refused {
                        // Its fds close here.
                        drop(fds);
                        tracing::warn!(session = %session, reason, "attach refused");
                        supervisor
                            .send(&FromBroker::Refused { session, reason: reason.into() })
                            .await
                            .map_err(channel)?;
                        continue;
                    }
                    let mut fds = fds.into_iter();
                    let (edge, picture) = (fds.next().expect("two"), fds.next().expect("two"));
                    let (stop, stopped) = oneshot::channel();
                    let thread = {
                        let (device, shared, session, ended) =
                            (device.clone(), shared.clone(), session.clone(), ended_tx.clone());
                        std::thread::Builder::new()
                            .name("broker-session".into())
                            .spawn(move || session_thread(device, shared, session, edge, picture, stopped, ended))
                    };
                    if let Err(e) = thread {
                        tracing::warn!(session = %session, "starting the session's thread: {e}");
                        supervisor
                            .send(&FromBroker::Refused { session, reason: format!("no thread: {e}") })
                            .await
                            .map_err(channel)?;
                        continue;
                    }
                    sessions.insert(session.clone(), Some(stop));
                    shared.sessions.fetch_add(1, Ordering::Relaxed);
                    tracing::info!(session = %session, "session attached");
                    supervisor
                        .send(&FromBroker::Attached { session })
                        .await
                        .map_err(channel)?;
                }
                Some(Ok((ToBroker::Detach { session }, _))) => match sessions.get_mut(&session) {
                    Some(stop) => {
                        // Its task ends, gives back its surfaces, and reports Detached.
                        if let Some(stop) = stop.take() {
                            let _ = stop.send(());
                        }
                    }
                    // Not (or no longer) attached: it has gone already.
                    None => supervisor
                        .send(&FromBroker::Detached { session, failed: None })
                        .await
                        .map_err(channel)?,
                },
                Some(Ok((ToBroker::Shutdown, _))) | None => return Ok(()),
                Some(Err(e)) => return Err(channel(e)),
            },
            _ = read_usage.tick() => {
                if let Some(usage) = device.usage() {
                    supervisor.send(&FromBroker::Usage(usage)).await.map_err(channel)?;
                }
            }
            Some((session, failed)) = ended.recv() => {
                if sessions.remove(&session).is_some() {
                    shared.sessions.fetch_sub(1, Ordering::Relaxed);
                }
                tracing::info!(session = %session, failed = failed.as_deref(), "session detached");
                supervisor
                    .send(&FromBroker::Detached { session, failed })
                    .await
                    .map_err(channel)?;
            }
        }
    }
}

/// A session's thread: a current-thread runtime for [`run_session`]. Its end is reported even if
/// the runtime can't start, or the session panics.
fn session_thread<D: Device>(
    device: Arc<D>,
    shared: Arc<Shared>,
    session: String,
    edge: OwnedFd,
    picture: OwnedFd,
    stopped: oneshot::Receiver<()>,
    ended: mpsc::UnboundedSender<SessionEnd>,
) {
    match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => {
            // A panic in the session (a backend's or the stream's) ends it alone, and is
            // reported as its failure like any other: unwinding drops its sockets and gives
            // back its surfaces, and without the report the broker would keep it in its table
            // and leave a Detach unanswered.
            let (name, on_panic) = (session.clone(), ended.clone());
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                runtime.block_on(run_session(
                    device, shared, session, edge, picture, stopped, ended,
                ));
            }));
            runtime.shutdown_timeout(std::time::Duration::from_millis(100));
            if run.is_err() {
                let detail = "the session's thread panicked".to_string();
                tracing::error!(session = %name, detail = %detail, "session failed");
                let _ = on_panic.send((name, Some(detail)));
            }
        }
        Err(e) => {
            let detail = format!("the session's runtime: {e}");
            tracing::error!(session = %session, detail = %detail, "session failed");
            let _ = ended.send((session, Some(detail)));
        }
    }
}

/// One attached session: its hellos, then `salsa encode`'s serve loop on the device's backend,
/// until the edge's `Shutdown`, the end of its edge socket, a `Detach` or a failure. Its stream
/// (and so its surfaces) is dropped before its end is reported.
async fn run_session<D: Device>(
    device: Arc<D>,
    shared: Arc<Shared>,
    session: String,
    edge: OwnedFd,
    picture: OwnedFd,
    mut stopped: oneshot::Receiver<()>,
    ended: mpsc::UnboundedSender<SessionEnd>,
) {
    let result = async {
        let edge = IpcSocket::from_owned(edge).map_err(|e| ServeError::Ipc(e.to_string()))?;
        let picture = IpcSocket::from_owned(picture).map_err(|e| ServeError::Ipc(e.to_string()))?;
        tokio::select! {
            r = async { tokio::try_join!(edge.hello(Channel::Encode), picture.hello(Channel::Picture)) } => match r {
                Ok(_) => {}
                // The edge or salsa frame went before its hello: the session is over.
                Err(IpcError::Closed) => return Ok(()),
                Err(e) => return Err(ServeError::Ipc(format!("a hello: {e}"))),
            },
            _ = &mut stopped => return Ok(()),
        }
        let stream = Stream::new(device.session(shared), Instant::now());
        serve_with(edge, picture, stream, stats::<D::Session>, async move {
            let _ = stopped.await;
        })
        .await
    }
    .await;
    let failed = match result {
        Ok(_) => None,
        Err(ServeError::Stream(StreamError::Memfd(detail))) => {
            tracing::error!(session = %session, detail = %detail, "bad picture memfd");
            Some(detail)
        }
        Err(ServeError::Stream(StreamError::Encoder(detail))) => {
            tracing::error!(session = %session, detail = %detail, "encoder failed");
            Some(detail)
        }
        Err(ServeError::Ipc(detail)) => {
            tracing::error!(session = %session, detail = %detail, "session failed");
            Some(detail)
        }
    };
    let _ = ended.send((session, failed));
}

/// A broker session's dev stats: `salsa encode`'s keys, with `encoder` and `color`
/// the broker's, then `upload_us` (the session's last 1,000 pictures' copies, all rungs) and
/// `broker` (`sessions` attached; `surfaces`: `in_use`, `free`, `zeroed`). `pid`, `pss_kb` and
/// `cpu_ms` are the broker process's.
pub fn stats<S: SessionBackend>(stream: &Stream<S>) -> String {
    let mut json = stats_json(stream);
    let shared = stream.backend().shared();
    let surfaces = shared.surfaces();
    json.insert("upload_us".into(), percentiles(stream.uploads()));
    json.insert(
        "broker".into(),
        serde_json::json!({
            "sessions": shared.sessions(),
            "surfaces": {
                "in_use": surfaces.in_use,
                "free": surfaces.free,
                "zeroed": surfaces.zeroed,
            },
        }),
    );
    serde_json::Value::Object(json).to_string()
}
