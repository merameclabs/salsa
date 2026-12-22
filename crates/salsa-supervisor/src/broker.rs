//! The GPU encode broker at the supervisor.
//!
//! When the config has `[gpu]`, the supervisor starts one `salsa broker` once the dialer is ready,
//! in a process group of its own, with a cleared environment as an adapter's (plus
//! `LD_LIBRARY_PATH` when `[gpu] driver_dir` is set), stdin `/dev/null`, salsa serve's stderr, and
//! fd 3, its channel ([`salsa_ipc::broker`]); in privileged mode as `[compartments] user`, and in
//! a cgroup `OWN/broker` of `[cgroups.broker]`'s limits when cgroups are delegated. It waits for
//! `Ready` or `Unavailable` (at most [`crate::READY_TIMEOUT`]) before the startup line:
//! - `Ready`: `gpu broker ready backend=B device=N name="…" driver="…" preset=P sessions=S
//!   pid=PID` at info; [`Broker`] then hands it people's desktops.
//! - Otherwise (`Unavailable`, an exit, or silence, after which it is killed): `gpu broker
//!   unavailable: REASON; desktops encode in software` at warn, and there is no broker.
//!
//! A broker that exits later logs `gpu broker exited code=C signal=S; desktops encode in software
//! until it is started again` at warn, and each session still attached ends with
//! `Exited{process: Broker}` and the broker's own code and signal: the edge restarts each one's
//! display, on its own `salsa encode` or the broker again. The
//! supervisor starts the broker again ([`Again`]) [`AGAIN_AFTER`] later, logging `gpu broker
//! starts again in D`; one that isn't ready is tried again after twice as long, up to
//! [`AGAIN_MAX`]. A broker stopped with `salsa serve` isn't.
//!
//! A broker on NVENC sends its GPU's use (`Usage`) every few seconds; the supervisor keeps the
//! latest, and gives it, with the desktops attached, to the edge's telemetry when asked
//! ([`Broker::state`]).
//!
//! The supervisor reads only `FromBroker` from it: it parses nothing else.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::os::fd::BorrowedFd;
use std::os::unix::process::ExitStatusExt;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use salsa_ipc::broker::{FromBroker, GpuUsage, ToBroker};
use salsa_ipc::control::{ClassLimits, GPU_USAGE_FRESH_S, GpuConfig, GpuState, ProcessKind};
use salsa_ipc::{Channel, IpcSocket};
use tokio::process::Child;
use tokio::sync::{mpsc, oneshot};

use crate::Exit;
use crate::cgroup::Cgroups;

/// How long the supervisor waits for an `Attach`'s answer.
pub const ATTACH_TIMEOUT: Duration = Duration::from_secs(2);
/// How long it waits for a `Detach`'s `Detached` before it reports the session's end itself.
pub const DETACH_TIMEOUT: Duration = Duration::from_secs(2);
/// How long the broker may take to exit after `Shutdown` before it is killed.
pub const SHUTDOWN_GRACE: Duration = Duration::from_millis(100);
/// How long the supervisor reads a broker's channel for the answer it sent before it exited:
/// the message is already in the socket by then, so this only bounds a broken one.
const EXITED_ANSWER: Duration = Duration::from_millis(500);
/// The broker's cgroup under OWN.
pub const CGROUP: &str = "broker";
/// How long after a broker exits it is started again.
pub const AGAIN_AFTER: Duration = Duration::from_secs(1);
/// The longest wait before it is tried again, doubled from [`AGAIN_AFTER`] each time it wasn't
/// ready.
pub const AGAIN_MAX: Duration = Duration::from_secs(300);

/// Starts the broker again: [`start`] with `salsa serve`'s `[gpu]`, or a test's stand-in.
pub type Again = Arc<dyn Fn() -> BoxFuture<'static, Option<Broker>> + Send + Sync>;

/// [`start`] as an [`Again`], with what `salsa serve` started the first broker with.
pub fn again(
    program: std::path::PathBuf,
    parent: String,
    gpu: GpuConfig,
    user: Option<(u32, u32)>,
    cgroups: Option<Cgroups>,
    limits: ClassLimits,
) -> Again {
    Arc::new(move || {
        let (program, parent, gpu, cgroups) = (
            program.clone(),
            parent.clone(),
            gpu.clone(),
            cgroups.clone(),
        );
        Box::pin(async move { start(&program, &parent, &gpu, user, cgroups, limits).await })
    })
}

/// What [`Broker::next`] saw.
pub enum Event {
    /// The end of a session it encoded.
    Exit(Exit),
    /// It has exited, and every session it encoded has been reported.
    Ended,
}

/// A future the broker's watcher awaits.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The broker's process, as the supervisor watches it.
pub trait BrokerProcess: Send + 'static {
    /// Waits until it has exited and is reaped: its code and signal. Cancel-safe.
    fn wait(&mut self) -> BoxFuture<'_, (Option<i32>, Option<i32>)>;
    /// SIGKILL, if it hasn't been reaped.
    fn kill(&mut self);
}

/// The real broker: a child, and its cgroup, removed once it is reaped.
struct ChildProcess {
    child: Child,
    cgroups: Option<Cgroups>,
    reaped: Option<(Option<i32>, Option<i32>)>,
}

impl BrokerProcess for ChildProcess {
    fn wait(&mut self) -> BoxFuture<'_, (Option<i32>, Option<i32>)> {
        Box::pin(async move {
            if let Some(status) = self.reaped {
                return status;
            }
            let status = self.child.wait().await.ok();
            let status = (
                status.and_then(|s| s.code()),
                status.and_then(|s| s.signal()),
            );
            self.reaped = Some(status);
            if let Some(cgroups) = &self.cgroups {
                cgroups.remove(CGROUP);
            }
            status
        })
    }

    fn kill(&mut self) {
        // Not reaped yet: the pid is still the broker's.
        if self.reaped.is_none() {
            let _ = self.child.start_kill();
        }
    }
}

/// What a ready broker said of itself, and `[gpu] sessions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerInfo {
    pub pid: u32,
    /// Its `Ready`'s backend, device and device name.
    pub backend: String,
    pub device: u32,
    pub name: String,
    /// People's desktops it encodes at once, at most.
    pub sessions: u32,
}

/// An `Attach`'s outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attach {
    /// The broker encodes the session.
    Attached,
    /// `[gpu] sessions` are attached already: no `Attach` was sent.
    Full(u32),
    /// The broker refused it, or its channel failed, or it exited meanwhile.
    Refused(String),
    /// No answer within [`ATTACH_TIMEOUT`]: a `Detach` went after it.
    TimedOut,
    /// The broker has gone.
    Gone,
}

/// A ready broker: its channel, and what the supervisor knows of its sessions.
pub struct Broker {
    channel: Arc<IpcSocket>,
    info: BrokerInfo,
    state: Arc<Mutex<State>>,
    exits: mpsc::UnboundedReceiver<Exit>,
    exits_tx: mpsc::UnboundedSender<Exit>,
    stop: Option<oneshot::Sender<()>>,
    done: Option<oneshot::Receiver<()>>,
}

#[derive(Default)]
struct State {
    /// It has exited: nothing more is attached.
    gone: bool,
    /// The sessions it encodes, from `Attached` until `Detached`, a Detach's timeout, or its exit.
    attached: HashSet<String>,
    /// The `Attach`es waiting for their answer.
    answers: HashMap<String, oneshot::Sender<Answer>>,
    /// Its latest `Usage`, and when it came.
    usage: Option<(tokio::time::Instant, GpuUsage)>,
}

enum Answer {
    Attached,
    Refused(String),
}

fn lock(state: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

impl Broker {
    /// A broker that sent `Ready` on `channel` (after its hello), watched through `process`.
    pub fn new(channel: IpcSocket, info: BrokerInfo, process: Box<dyn BrokerProcess>) -> Self {
        let channel = Arc::new(channel);
        let state = Arc::new(Mutex::new(State::default()));
        let (exits_tx, exits) = mpsc::unbounded_channel();
        let (stop, stop_rx) = oneshot::channel();
        let (done_tx, done) = oneshot::channel();
        tokio::spawn(watch(
            channel.clone(),
            process,
            state.clone(),
            exits_tx.clone(),
            stop_rx,
            done_tx,
        ));
        Self {
            channel,
            info,
            state,
            exits,
            exits_tx,
            stop: Some(stop),
            done: Some(done),
        }
    }

    pub fn info(&self) -> &BrokerInfo {
        &self.info
    }

    /// Sessions attached now.
    pub fn attached(&self) -> usize {
        lock(&self.state).attached.len()
    }

    /// What it is doing, for the edge's telemetry: None once it has exited. Its GPU's use is its
    /// latest `Usage` within [`GPU_USAGE_FRESH_S`].
    pub fn state(&self) -> Option<GpuState> {
        let st = lock(&self.state);
        if st.gone {
            return None;
        }
        let fresh = Duration::from_secs(GPU_USAGE_FRESH_S);
        Some(GpuState {
            backend: self.info.backend.clone(),
            device: self.info.device,
            name: self.info.name.clone(),
            attached: u32::try_from(st.attached.len()).unwrap_or(u32::MAX),
            capacity: self.info.sessions,
            usage: st
                .usage
                .filter(|(at, _)| at.elapsed() <= fresh)
                .map(|(_, usage)| usage),
        })
    }

    /// Whether it encodes `session`.
    pub fn has(&self, session: &str) -> bool {
        lock(&self.state).attached.contains(session)
    }

    /// Hands `session` to the broker: `encode`, the session's encode channel's end
    /// for an encoder (as salsa encode's fd 3), and `picture`, the picture channel's (as its fd
    /// 4). The caller keeps its copies of both. Waits at most [`ATTACH_TIMEOUT`]; on a timeout, a
    /// `Detach` follows, so a late `Attached` attaches nothing.
    pub async fn attach(
        &self,
        session: &str,
        encode: BorrowedFd<'_>,
        picture: BorrowedFd<'_>,
    ) -> Attach {
        let answer = {
            let mut st = lock(&self.state);
            if st.gone {
                return Attach::Gone;
            }
            if st.attached.len() >= self.info.sessions as usize {
                return Attach::Full(self.info.sessions);
            }
            let (tx, rx) = oneshot::channel();
            st.answers.insert(session.to_owned(), tx);
            rx
        };
        let attach = ToBroker::Attach {
            session: session.to_owned(),
        };
        if let Err(e) = self.channel.send_fds(&attach, &[encode, picture]).await {
            lock(&self.state).answers.remove(session);
            return Attach::Refused(format!("the broker's channel: {e}"));
        }
        match tokio::time::timeout(ATTACH_TIMEOUT, answer).await {
            Ok(Ok(Answer::Attached)) => Attach::Attached,
            Ok(Ok(Answer::Refused(reason))) => Attach::Refused(reason),
            // The broker exited meanwhile.
            Ok(Err(_)) => Attach::Refused("the broker exited".into()),
            Err(_) => {
                lock(&self.state).answers.remove(session);
                let channel = self.channel.clone();
                let detach = ToBroker::Detach {
                    session: session.to_owned(),
                };
                tokio::spawn(async move {
                    let _ = channel.send(&detach).await;
                });
                Attach::TimedOut
            }
        }
    }

    /// Detaches `session`, if the broker encodes it: `Detach`, and its end reported when the
    /// broker answers `Detached`, or after [`DETACH_TIMEOUT`] if it doesn't (at warn).
    pub fn detach(&self, session: &str) {
        if !self.has(session) {
            return;
        }
        let channel = self.channel.clone();
        let state = self.state.clone();
        let exits = self.exits_tx.clone();
        let session = session.to_owned();
        tokio::spawn(async move {
            let detach = ToBroker::Detach {
                session: session.clone(),
            };
            let _ = channel.send(&detach).await;
            tokio::time::sleep(DETACH_TIMEOUT).await;
            if lock(&state).attached.remove(&session) {
                tracing::warn!(
                    session,
                    "the gpu broker didn't answer the session's Detach within {DETACH_TIMEOUT:?}"
                );
                let _ = exits.send(Exit {
                    session,
                    code: Some(0),
                    signal: None,
                    process: ProcessKind::Broker,
                });
            }
        });
    }

    /// The next end of a session it encoded, to report to the edge as `Exited`.
    pub async fn exited(&mut self) -> Exit {
        match self.exits.recv().await {
            Some(exit) => exit,
            // Broker holds a sender.
            None => std::future::pending().await,
        }
    }

    /// The next end of a session it encoded, or (once, after the last of those) its own end:
    /// it exited, or was stopped. Cancel-safe.
    pub async fn next(&mut self) -> Event {
        tokio::select! {
            biased;
            exit = self.exits.recv() => match exit {
                Some(exit) => Event::Exit(exit),
                None => std::future::pending().await,
            },
            _ = async {
                match self.done.as_mut() {
                    Some(done) => {
                        let _ = done.await;
                    }
                    None => std::future::pending().await,
                }
            } => {
                // The watcher sent every exit before `done`: the biased select took them first.
                self.done = None;
                Event::Ended
            }
        }
    }

    /// Stops it: `Shutdown`, and SIGKILL [`SHUTDOWN_GRACE`] later if it hasn't exited; returns once
    /// it is reaped.
    pub async fn shutdown(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(done) = self.done.take() {
            let _ = done.await;
        }
    }
}

/// Reads the broker's messages and waits for its exit, until it exits or is stopped.
async fn watch(
    channel: Arc<IpcSocket>,
    mut process: Box<dyn BrokerProcess>,
    state: Arc<Mutex<State>>,
    exits: mpsc::UnboundedSender<Exit>,
    mut stop: oneshot::Receiver<()>,
    done: oneshot::Sender<()>,
) {
    let mut from = channel.clone().spawn_reader::<FromBroker>();
    let mut reading = true;
    let mut stopping = false;
    let mut status = None;
    while status.is_none() && !stopping {
        tokio::select! {
            m = from.recv(), if reading => match m {
                Some(Ok((m, _))) => message(&state, &exits, m),
                Some(Err(e)) => {
                    tracing::warn!("the gpu broker's channel broke: {e}");
                    reading = false;
                }
                // It closed its end: it is exiting.
                None => reading = false,
            },
            s = process.wait() => status = Some(s),
            _ = &mut stop => stopping = true,
        }
    }
    // What it sent before it exited (a session's Detached, say) is still in the channel, though
    // its exit was seen first: each message counts as if it had come first, so such a session is
    // reported as detached, not as ended by the broker's exit.
    if status.is_some() && reading {
        let drained = tokio::time::timeout(EXITED_ANSWER, async {
            while let Some(Ok((m, _))) = from.recv().await {
                message(&state, &exits, m);
            }
        });
        let _ = drained.await;
    }
    let status = match status {
        Some(status) => status,
        // salsa serve is stopping.
        None => {
            let _ = channel.send(&ToBroker::Shutdown).await;
            match tokio::time::timeout(SHUTDOWN_GRACE, process.wait()).await {
                Ok(status) => status,
                Err(_) => {
                    process.kill();
                    process.wait().await
                }
            }
        }
    };
    let attached: Vec<String> = {
        let mut st = lock(&state);
        st.gone = true;
        // Waiting attaches see the broker gone.
        st.answers.clear();
        st.attached.drain().collect()
    };
    if !stopping {
        let (code, signal) = status;
        let shown = |v: Option<i32>| v.map_or_else(|| "none".to_owned(), |v| v.to_string());
        tracing::warn!(
            "gpu broker exited code={} signal={}; desktops encode in software until it is started \
             again",
            shown(code),
            shown(signal)
        );
        // Each of its sessions ends as its encoder did: the edge restarts its display.
        for session in attached {
            let _ = exits.send(Exit {
                session,
                code,
                signal,
                process: ProcessKind::Broker,
            });
        }
    }
    let _ = done.send(());
}

/// One of the broker's messages, after `Ready`.
fn message(state: &Mutex<State>, exits: &mpsc::UnboundedSender<Exit>, m: FromBroker) {
    let mut st = lock(state);
    match m {
        FromBroker::Attached { session } => {
            // Nobody waits for it after a timeout, whose Detach follows: it attaches nothing.
            if let Some(answer) = st.answers.remove(&session) {
                st.attached.insert(session.clone());
                if answer.send(Answer::Attached).is_err() {
                    st.attached.remove(&session);
                }
            }
        }
        FromBroker::Refused { session, reason } => {
            if let Some(answer) = st.answers.remove(&session) {
                let _ = answer.send(Answer::Refused(reason));
            }
        }
        FromBroker::Detached { session, failed } => {
            // Reported once: not after a Detach's timeout, nor for a session never attached.
            if st.attached.remove(&session) {
                let reason = match &failed {
                    None => "closed".to_owned(),
                    Some(detail) => format!("failed: {detail}"),
                };
                tracing::info!(session, process = "broker", %reason, "display detached");
                let _ = exits.send(Exit {
                    session,
                    code: Some(i32::from(failed.is_some())),
                    signal: None,
                    process: ProcessKind::Broker,
                });
            }
        }
        FromBroker::Usage(usage) => st.usage = Some((tokio::time::Instant::now(), usage)),
        FromBroker::Ready { .. } | FromBroker::Unavailable { .. } => {
            tracing::warn!("the gpu broker sent {m:?} after Ready; ignored");
        }
    }
}

/// `salsa broker`'s arguments after `broker`.
pub fn arguments(parent: &str, gpu: &GpuConfig) -> Vec<String> {
    let mut args = vec![
        "broker".to_owned(),
        "--parent".to_owned(),
        parent.to_owned(),
        "--backend".to_owned(),
        gpu.backend.name().to_owned(),
        "--device".to_owned(),
        gpu.device.to_string(),
    ];
    if let Some(dir) = &gpu.driver_dir {
        args.extend(["--driver-dir".to_owned(), dir.display().to_string()]);
    }
    if let Some(preset) = &gpu.preset {
        args.extend(["--preset".to_owned(), preset.clone()]);
    }
    args
}

/// Starts the broker for `[gpu]` and waits for its answer: the broker, ready, or
/// None when it is unavailable, which is logged. `user` is privileged mode's account.
pub async fn start(
    program: &std::path::Path,
    parent: &str,
    gpu: &GpuConfig,
    user: Option<(u32, u32)>,
    cgroups: Option<Cgroups>,
    limits: ClassLimits,
) -> Option<Broker> {
    let unavailable = |reason: &str| {
        tracing::warn!("gpu broker unavailable: {reason}; desktops encode in software");
    };
    let (ours, theirs) = match salsa_ipc::raw_pair() {
        Ok(pair) => pair,
        Err(e) => {
            unavailable(&format!("a socket pair: {e}"));
            return None;
        }
    };
    let dir = gpu.driver_dir.as_ref().map(|d| d.display().to_string());
    let env: Vec<(&str, &str)> = dir
        .as_deref()
        .map(|dir| ("LD_LIBRARY_PATH", dir))
        .into_iter()
        .collect();
    if let Some(cgroups) = &cgroups
        && let Err(e) = cgroups.create(CGROUP, &limits)
    {
        unavailable(&format!("its cgroup: {e}"));
        return None;
    }
    let remove_cgroup = || {
        if let Some(cgroups) = &cgroups {
            cgroups.remove(CGROUP);
        }
    };
    let mut child = match crate::start(
        program,
        arguments(parent, gpu),
        &env,
        Stdio::inherit(),
        vec![(theirs, 3)],
        user,
    ) {
        Ok(child) => child,
        Err(e) => {
            remove_cgroup();
            unavailable(&format!("starting it: {e:#}"));
            return None;
        }
    };
    let pid = child.id().expect("a child that hasn't been waited for");
    if let Some(cgroups) = &cgroups
        && let Err(e) = cgroups.enter(CGROUP, pid)
    {
        // Fail closed: a broker outside its limits doesn't run.
        crate::kill_and_reap(&mut child).await;
        remove_cgroup();
        unavailable(&format!("its cgroup: {e}"));
        return None;
    }
    let channel = match IpcSocket::from_owned(ours) {
        Ok(channel) => channel,
        Err(e) => {
            crate::kill_and_reap(&mut child).await;
            remove_cgroup();
            unavailable(&format!("its channel: {e}"));
            return None;
        }
    };
    // The handshake borrows the channel, which a ready broker's Broker takes after it.
    let answer = {
        let handshake = async {
            channel.hello(Channel::Broker).await?;
            channel.recv::<FromBroker>().await
        };
        tokio::pin!(handshake);
        tokio::select! {
            answer = tokio::time::timeout(crate::READY_TIMEOUT, &mut handshake) => match answer {
                Ok(Ok(Some(m))) => Ok(m),
                Ok(Ok(None)) => Err("it closed its channel before it was ready".to_owned()),
                Ok(Err(e)) => Err(format!("its channel: {e}")),
                Err(_) => Err(format!("no answer within {:?}", crate::READY_TIMEOUT)),
            },
            status = child.wait() => {
                // A broker that can't serve sends Unavailable and then exits 1, so its exit can be
                // seen first: what it sent before it exited is still in the channel, and is its
                // answer (the gate's broker.unavailable saw this race lose the reason).
                match tokio::time::timeout(EXITED_ANSWER, &mut handshake).await {
                    Ok(Ok(Some(m))) => Ok(m),
                    _ => Err(format!(
                        "it exited before it was ready ({})",
                        crate::describe(status.ok())
                    )),
                }
            }
        }
    };
    match answer {
        Ok(FromBroker::Ready {
            backend,
            device,
            name,
            driver,
            preset,
        }) => {
            tracing::info!(
                backend = %backend,
                device,
                name = name.as_str(),
                driver = driver.as_str(),
                preset = %preset.as_deref().unwrap_or("none"),
                sessions = gpu.sessions,
                pid,
                "gpu broker ready"
            );
            let info = BrokerInfo {
                pid,
                backend,
                device,
                name,
                sessions: gpu.sessions,
            };
            let process = ChildProcess {
                child,
                cgroups,
                reaped: None,
            };
            Some(Broker::new(channel, info, Box::new(process)))
        }
        answer => {
            let reason = match answer {
                Ok(FromBroker::Unavailable { reason }) => reason,
                Ok(other) => format!("it sent {other:?} instead of Ready"),
                Err(reason) => reason,
            };
            unavailable(&reason);
            // It exits 1 after Unavailable; anything else is killed.
            if tokio::time::timeout(Duration::from_secs(1), child.wait())
                .await
                .is_err()
            {
                crate::kill_and_reap(&mut child).await;
            }
            remove_cgroup();
            None
        }
    }
}
