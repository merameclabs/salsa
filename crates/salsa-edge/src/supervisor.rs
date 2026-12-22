//! The edge's end of the control channel to the supervisor. The edge starts
//! no process: every adapter is the supervisor's child, started on `Spawn`, killed on `Kill`, and
//! reported with `Exited` once it is reaped; and so are a desktop session's `salsa frame` and
//! `salsa encode`, each of whose exits is reported with its kind. A desktop
//! the GPU broker encodes has the broker's channel instead of a `salsa encode`'s, and
//! its end there is reported as the broker's exit, which stands for its encoder's.
//!
//! **Edge-restart survival** (`crate::hub::kept`): the edge asks the supervisor to keep a person's
//! terminal sessions for the next edge (`Keep`, with copies of the adapter's ends), and agents'
//! ssh sessions and runs' runners. An edge started in a dead one's place (`--restarted`) is
//! offered them before it is ready (`Adopt`, until `Adopted`: [`Supervisor::adoptions`]); each
//! adopted process's exit is reported as a spawned one's.
//!
//! **The GPU broker's state** (the telemetry's): [`Supervisor::gpu`] asks, and the supervisor
//! answers in the order asked.
//!
//! One task owns the channel: it sends the edge's requests in order and routes the supervisor's
//! answers to the session that asked. When the channel ends, the edge waits [`DEATH_GRACE`] for
//! the dying supervisor's death signal; if it is still alive then, [`Supervisor::closed`] is
//! cancelled and the edge shuts down.

use std::collections::{HashMap, VecDeque};
use std::os::fd::{AsFd, OwnedFd};
use std::sync::Arc;
use std::time::Duration;

use salsa_ipc::control::{
    CertificateFiles, DisplayPids, FromSupervisor, GpuState, ProcessKind, SessionClass,
    ToSupervisor,
};
use salsa_ipc::{Channel, IpcError, IpcSocket};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

/// How long the supervisor may take to answer `Spawn`, of the time the edge ran: the supervisor
/// stops with the edge when the host stops the whole VM, which it does for about 15 s, and often
/// as a desktop's three processes start (`salsa_ipc::pause`).
pub const SPAWN_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the edge waits, once the control channel has ended, before it shuts down.
///
/// The supervisor's end closes only as it exits, and a dying process's files close before its
/// children get their death signal (`PR_SET_PDEATHSIG`). An edge that shut down at once would
/// close its sessions in that gap: after a `kill -9` of `salsa serve`, their adapters would end
/// their recordings `closed`, as complete, where a crash must leave them incomplete. So the
/// edge waits for the signal, and shuts down as for SIGTERM only if none comes: a channel that
/// broke under a living supervisor.
pub const DEATH_GRACE: Duration = Duration::from_millis(500);

/// How an adapter ended, once the supervisor has reaped it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Exit {
    pub(crate) code: Option<i32>,
    pub(crate) signal: Option<i32>,
}

/// A running adapter, as the supervisor handed it over.
pub(crate) struct Spawned {
    pub(crate) pid: u32,
    /// The IPC pair's edge end.
    pub(crate) ipc: OwnedFd,
    /// The read end of the session's stderr pipe.
    pub(crate) stderr: OwnedFd,
    /// Completes when the supervisor reports the exit; fails if the channel ends first.
    pub(crate) exited: oneshot::Receiver<Exit>,
    /// A `full` session's display processes; `None` for any other class, or when the supervisor
    /// sent none.
    pub(crate) display: Option<SpawnedDisplay>,
}

/// A desktop session's `salsa frame` and `salsa encode`, as the supervisor handed them over.
pub(crate) struct SpawnedDisplay {
    pub(crate) pids: DisplayPids,
    /// The edge's ends of their IPC sockets.
    pub(crate) frame: OwnedFd,
    pub(crate) encode: OwnedFd,
    /// Complete when the supervisor reports each exit.
    pub(crate) frame_exited: oneshot::Receiver<Exit>,
    pub(crate) encode_exited: oneshot::Receiver<Exit>,
}

/// `Spawned`'s pid and fds: the adapter's two, and with `display`, the display processes'.
type Started = (u32, [OwnedFd; 2], Option<(DisplayPids, [OwnedFd; 2])>);
type SpawnReply = oneshot::Sender<Result<Started, String>>;
/// A display's processes, as `DisplaySpawned` hands them over, with their exits.
type DisplayReply = oneshot::Sender<Result<SpawnedDisplay, String>>;

enum Request {
    Ready,
    Spawn {
        session: String,
        target: String,
        owner: String,
        recording: Option<OwnedFd>,
        class: SessionClass,
        gpu: bool,
        reply: SpawnReply,
        /// One per process the class starts.
        exited: HashMap<ProcessKind, oneshot::Sender<Exit>>,
        /// A fetch's host and port, which its dial socket is bound to instead of
        /// `target` (`SpawnFetch`).
        address: Option<(String, u16)>,
    },
    Kill {
        session: String,
    },
    /// A running lean session's display processes.
    SpawnDisplay {
        session: String,
        gpu: bool,
        reply: DisplayReply,
    },
    KillDisplay {
        session: String,
    },
    /// Edge-restart survival: keep the session's adapter, or a run's runner, for the next edge.
    Keep {
        session: String,
        process: ProcessKind,
        record: Vec<u8>,
        fds: Vec<OwnedFd>,
    },
    /// Agents in the app: an agent run's runner.
    SpawnRunner {
        run: String,
        reply: oneshot::Sender<Result<(u32, OwnedFd), String>>,
        exited: oneshot::Sender<Exit>,
    },
    /// A desktop recording's `salsa replay`.
    SpawnReplay {
        recording: String,
        reply: oneshot::Sender<Result<(u32, OwnedFd), String>>,
        exited: oneshot::Sender<Exit>,
    },
    /// What the GPU broker is doing.
    Gpu {
        reply: oneshot::Sender<Option<GpuState>>,
    },
    /// The self-signed certificate renewed (an admin's operations page).
    RenewCertificate {
        sha256: String,
        reply: oneshot::Sender<Result<CertificateFiles, String>>,
    },
    /// Every request before it handled ([`Supervisor::synced`]).
    Sync {
        reply: oneshot::Sender<()>,
    },
    /// Waiting for the sessions to adopt ([`Supervisor::adoptions`]).
    Adopting,
}

/// A runner, as the supervisor handed it over (Agents in the app).
pub(crate) struct SpawnedRunner {
    pub(crate) pid: u32,
    /// The IPC pair's edge end.
    pub(crate) ipc: OwnedFd,
    /// Completes when the supervisor reports its exit; fails if the channel ends first.
    pub(crate) exited: oneshot::Receiver<Exit>,
}

/// A session a dead edge kept, offered to this one (edge-restart survival): the supervisor's
/// `Adopt`.
pub(crate) struct Adoption {
    pub(crate) session: String,
    pub(crate) pid: u32,
    /// The dead edge's record of it (`Keep`'s).
    pub(crate) record: Vec<u8>,
    /// The IPC pair's edge end, and the read end of the session's stderr pipe.
    pub(crate) ipc: OwnedFd,
    pub(crate) stderr: OwnedFd,
    /// Completes when the supervisor reports the adapter's exit.
    pub(crate) exited: oneshot::Receiver<Exit>,
}

/// What a dead edge kept, offered to this one: its sessions' adapters, and its runs' runners (an
/// agent run's runner survives an edge restart), each by its run's id.
#[derive(Default)]
pub(crate) struct Adoptions {
    pub(crate) sessions: Vec<Adoption>,
    pub(crate) runners: Vec<(String, SpawnedRunner)>,
}

/// How long an edge started in a dead one's place waits for the sessions it is offered.
pub const ADOPT_TIMEOUT: Duration = Duration::from_secs(5);

/// A handle on the control channel.
#[derive(Clone)]
pub struct Supervisor {
    tx: mpsc::UnboundedSender<Request>,
    closed: CancellationToken,
    /// Cancelled when the supervisor asks this edge to hand what it holds over (`HandOver`).
    hand_over: CancellationToken,
    /// The sessions offered, once the supervisor has said `Adopted`; taken once.
    adoptions: Arc<std::sync::Mutex<Option<oneshot::Receiver<Adoptions>>>>,
}

impl std::fmt::Debug for Supervisor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Supervisor")
            .field("closed", &self.closed.is_cancelled())
            .finish()
    }
}

impl Supervisor {
    /// Exchanges hellos on the control socket, then starts the task that owns it.
    pub async fn connect(socket: IpcSocket) -> Result<Self, IpcError> {
        socket.hello(Channel::Control).await?;
        let (tx, rx) = mpsc::unbounded_channel();
        let closed = CancellationToken::new();
        let hand_over = CancellationToken::new();
        let (adopted_tx, adopted) = oneshot::channel();
        tokio::spawn(run(
            Arc::new(socket),
            rx,
            closed.clone(),
            hand_over.clone(),
            adopted_tx,
        ));
        Ok(Self {
            tx,
            closed,
            hand_over,
            adoptions: Arc::new(std::sync::Mutex::new(Some(adopted))),
        })
    }

    /// The sessions and runners a dead edge kept, which the supervisor offers an edge started in
    /// its place (`salsa edge --restarted`) before it is ready: once, within [`ADOPT_TIMEOUT`].
    pub(crate) async fn adoptions(&self) -> Result<Adoptions, String> {
        let adopted = self
            .adoptions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .ok_or("the adoptions were taken")?;
        // Planned maintenance: a second edge is offered what the serving one holds only once its
        // own start has come this far.
        let _ = self.tx.send(Request::Adopting);
        match tokio::time::timeout(ADOPT_TIMEOUT, adopted).await {
            Ok(Ok(adoptions)) => Ok(adoptions),
            Ok(Err(_)) => Err("the supervisor is gone".into()),
            Err(_) => Err(format!(
                "the supervisor offered no sessions within {ADOPT_TIMEOUT:?}"
            )),
        }
    }

    /// Asks the supervisor to keep `session`'s `process` (its adapter, or a run's runner) for the
    /// next edge, should this one die: `record` and the edge's ends of it (copies, which are
    /// passed on and closed here).
    pub(crate) fn keep(
        &self,
        session: &str,
        process: ProcessKind,
        record: Vec<u8>,
        fds: Vec<OwnedFd>,
    ) {
        let _ = self.tx.send(Request::Keep {
            session: session.to_owned(),
            process,
            record,
            fds,
        });
    }

    /// Tells `reply` once the supervisor has handled every request sent before this: a [`keep`]
    /// before it is kept, for the next edge should this one die after. Dropped, unanswered, if
    /// the control channel ends first.
    ///
    /// [`keep`]: Self::keep
    pub(crate) fn synced(&self, reply: oneshot::Sender<()>) {
        let _ = self.tx.send(Request::Sync { reply });
    }

    /// Cancelled once the control channel has ended.
    pub fn closed(&self) -> &CancellationToken {
        &self.closed
    }

    /// Cancelled once the supervisor asks this edge to hand what it holds over to another
    /// (`HandOver`: planned maintenance).
    pub fn hand_over(&self) -> &CancellationToken {
        &self.hand_over
    }

    /// Tells the supervisor that the edge is about to accept connections.
    pub(crate) fn ready(&self) {
        let _ = self.tx.send(Request::Ready);
    }

    /// Asks the supervisor for an adapter for `session` on `target`, whose dials reach the target
    /// only while its owner is `owner` (a sandbox target's, or empty), with `recording`
    /// as its fd 5, in a cgroup of `class`'s; at most [`SPAWN_TIMEOUT`]. The fd is passed on, and
    /// closed here. `gpu`: a person's desktop, which the GPU broker may encode.
    pub(crate) async fn spawn(
        &self,
        session: &str,
        target: &str,
        owner: &str,
        recording: Option<OwnedFd>,
        class: SessionClass,
        gpu: bool,
    ) -> Result<Spawned, String> {
        self.spawn_request(session, target, owner, None, recording, class, gpu)
            .await
    }

    /// Asks the supervisor for an adapter for `session` whose dials reach `host`
    /// and `port` (under the destination policy), to fetch what the host presents
    /// (`ToAdapter::Fetch`); at most [`SPAWN_TIMEOUT`].
    pub(crate) async fn spawn_fetch(
        &self,
        session: &str,
        host: &str,
        port: u16,
    ) -> Result<Spawned, String> {
        let address = Some((host.to_owned(), port));
        self.spawn_request(
            session,
            "",
            "",
            address,
            None,
            SessionClass::Terminal,
            false,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn spawn_request(
        &self,
        session: &str,
        target: &str,
        owner: &str,
        address: Option<(String, u16)>,
        recording: Option<OwnedFd>,
        class: SessionClass,
        gpu: bool,
    ) -> Result<Spawned, String> {
        let (reply, answer) = oneshot::channel();
        let mut exits = HashMap::new();
        let mut exited = |kind| {
            let (tx, rx) = oneshot::channel();
            exits.insert(kind, tx);
            rx
        };
        let adapter_exited = exited(ProcessKind::Adapter);
        let display_exited = (class == SessionClass::Full)
            .then(|| (exited(ProcessKind::Frame), exited(ProcessKind::Encode)));
        self.tx
            .send(Request::Spawn {
                session: session.to_owned(),
                target: target.to_owned(),
                owner: owner.to_owned(),
                recording,
                class,
                gpu,
                reply,
                exited: exits,
                address,
            })
            .map_err(|_| "the supervisor is gone".to_owned())?;
        match salsa_ipc::pause::timeout(SPAWN_TIMEOUT, answer).await {
            Ok(Ok(Ok((pid, [ipc, stderr], display)))) => Ok(Spawned {
                pid,
                ipc,
                stderr,
                exited: adapter_exited,
                display: match (display, display_exited) {
                    (Some((pids, [frame, encode])), Some((frame_exited, encode_exited))) => {
                        Some(SpawnedDisplay {
                            pids,
                            frame,
                            encode,
                            frame_exited,
                            encode_exited,
                        })
                    }
                    _ => None,
                },
            }),
            Ok(Ok(Err(message))) => Err(message),
            Ok(Err(_)) => Err("the supervisor is gone".into()),
            Err(_) => Err(format!(
                "the supervisor didn't answer within {SPAWN_TIMEOUT:?}"
            )),
        }
    }

    /// Asks the supervisor for the runner of the agent run `run` (Agents in the app), within
    /// [`SPAWN_TIMEOUT`]. [`Supervisor::kill`] with the run's id kills it.
    pub(crate) async fn spawn_runner(&self, run: &str) -> Result<SpawnedRunner, String> {
        let (reply, answer) = oneshot::channel();
        let (exited_tx, exited) = oneshot::channel();
        self.tx
            .send(Request::SpawnRunner {
                run: run.to_owned(),
                reply,
                exited: exited_tx,
            })
            .map_err(|_| "the supervisor is gone".to_owned())?;
        match salsa_ipc::pause::timeout(SPAWN_TIMEOUT, answer).await {
            Ok(Ok(Ok((pid, ipc)))) => Ok(SpawnedRunner { pid, ipc, exited }),
            Ok(Ok(Err(message))) => Err(message),
            Ok(Err(_)) => Err("the supervisor is gone".into()),
            Err(_) => Err(format!(
                "the supervisor didn't answer within {SPAWN_TIMEOUT:?}"
            )),
        }
    }

    /// Asks the supervisor for `salsa replay` of the desktop recording `recording`,
    /// within [`SPAWN_TIMEOUT`]: its pid, its socket's end ([`SpawnedRunner::ipc`]) and its exit.
    /// [`Supervisor::kill`] with the recording's id kills it.
    pub(crate) async fn spawn_replay(&self, recording: &str) -> Result<SpawnedRunner, String> {
        let (reply, answer) = oneshot::channel();
        let (exited_tx, exited) = oneshot::channel();
        self.tx
            .send(Request::SpawnReplay {
                recording: recording.to_owned(),
                reply,
                exited: exited_tx,
            })
            .map_err(|_| "the supervisor is gone".to_owned())?;
        match salsa_ipc::pause::timeout(SPAWN_TIMEOUT, answer).await {
            Ok(Ok(Ok((pid, ipc)))) => Ok(SpawnedRunner { pid, ipc, exited }),
            Ok(Ok(Err(message))) => Err(message),
            Ok(Err(_)) => Err("the supervisor is gone".into()),
            Err(_) => Err(format!(
                "the supervisor didn't answer within {SPAWN_TIMEOUT:?}"
            )),
        }
    }

    /// Asks the supervisor to kill that session's processes: its adapter, and a desktop's
    /// display processes.
    pub(crate) fn kill(&self, session: &str) {
        let _ = self.tx.send(Request::Kill {
            session: session.to_owned(),
        });
    }

    /// Asks the supervisor for the display processes of `session`, a
    /// running lean session (its promotion), within [`SPAWN_TIMEOUT`]; `gpu` as in
    /// [`Supervisor::spawn`]. Their exits come as a `full` session's do.
    pub(crate) async fn spawn_display(
        &self,
        session: &str,
        gpu: bool,
    ) -> Result<SpawnedDisplay, String> {
        let (reply, answer) = oneshot::channel();
        self.tx
            .send(Request::SpawnDisplay {
                session: session.to_owned(),
                gpu,
                reply,
            })
            .map_err(|_| "the supervisor is gone".to_owned())?;
        match salsa_ipc::pause::timeout(SPAWN_TIMEOUT, answer).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err("the supervisor is gone".into()),
            Err(_) => Err(format!(
                "the supervisor didn't answer within {SPAWN_TIMEOUT:?}"
            )),
        }
    }

    /// Asks the supervisor to kill that session's display processes alone (its demotion).
    pub(crate) fn kill_display(&self, session: &str) {
        let _ = self.tx.send(Request::KillDisplay {
            session: session.to_owned(),
        });
    }

    /// What the GPU encode broker is doing, for the telemetry: None without a ready broker, or
    /// when the supervisor doesn't answer within [`SPAWN_TIMEOUT`].
    pub(crate) async fn gpu(&self) -> Option<GpuState> {
        let (reply, answer) = oneshot::channel();
        self.tx.send(Request::Gpu { reply }).ok()?;
        salsa_ipc::pause::timeout(SPAWN_TIMEOUT, answer)
            .await
            .ok()?
            .ok()?
    }

    /// The self-signed certificate whose SHA-256 is `sha256` renewed in `<state>/tls/` (unless
    /// the files already hold another): the files' PEM, the chain's and the key's.
    pub(crate) async fn renew_certificate(
        &self,
        sha256: &str,
    ) -> Result<(Vec<u8>, salsa_ipc::Secret), String> {
        let (reply, answer) = oneshot::channel();
        let sha256 = sha256.to_owned();
        self.tx
            .send(Request::RenewCertificate { sha256, reply })
            .map_err(|_| "the supervisor's channel has closed".to_owned())?;
        let files = salsa_ipc::pause::timeout(SPAWN_TIMEOUT, answer)
            .await
            .map_err(|_| format!("the supervisor didn't answer within {SPAWN_TIMEOUT:?}"))?
            .map_err(|_| "the supervisor's channel has closed".to_owned())??;
        Ok((files.cert, files.key))
    }
}

/// A supervisor in this process whose adapter program is `program`: for in-process tests.
#[cfg(test)]
pub(crate) async fn in_process(program: std::path::PathBuf) -> Supervisor {
    let socket = salsa_supervisor::in_process(salsa_supervisor::Adapters::new(program)).unwrap();
    Supervisor::connect(socket).await.unwrap()
}

/// What a session waits for from the supervisor.
struct Pending {
    /// Taken once `Spawned` or `SpawnFailed` arrives.
    reply: Option<SpawnReply>,
    /// Each process's exit, taken as it is reported. The session is forgotten when none is left.
    exited: HashMap<ProcessKind, oneshot::Sender<Exit>>,
}

async fn run(
    socket: Arc<IpcSocket>,
    mut requests: mpsc::UnboundedReceiver<Request>,
    closed: CancellationToken,
    hand_over: CancellationToken,
    adopted: oneshot::Sender<Adoptions>,
) {
    // Edge-restart survival: the sessions and runners offered, until `Adopted`.
    let mut adoptions = Adoptions::default();
    let mut adopted = Some(adopted);
    let mut answers = socket.clone().spawn_reader::<FromSupervisor>();
    let mut pending: HashMap<String, Pending> = HashMap::new();
    // Agents in the app: each runner's answer, then its exit; and each replay's, by its
    // recording's id.
    type RunnerReply = oneshot::Sender<Result<(u32, OwnedFd), String>>;
    let mut runners: HashMap<String, (Option<RunnerReply>, Option<oneshot::Sender<Exit>>)> =
        HashMap::new();
    // Each display spawn's answer, by its session.
    let mut displays: HashMap<String, DisplayReply> = HashMap::new();
    // The `Gpu`s asked, answered in order.
    let mut gpus: VecDeque<oneshot::Sender<Option<GpuState>>> = VecDeque::new();
    // The `RenewCertificate`s asked, answered in order.
    type CertReply = oneshot::Sender<Result<CertificateFiles, String>>;
    let mut renewals: VecDeque<CertReply> = VecDeque::new();
    // The `Sync`s asked, answered in order.
    let mut syncs: VecDeque<oneshot::Sender<()>> = VecDeque::new();
    let result: Result<(), String> = async {
        loop {
            tokio::select! {
                request = requests.recv() => {
                    let (message, fd): (ToSupervisor, Vec<OwnedFd>) = match request {
                        Some(Request::Ready) => (ToSupervisor::Ready, Vec::new()),
                        Some(Request::Spawn { session, target, owner, recording, class, gpu, reply, exited, address }) => {
                            pending.insert(session.clone(), Pending { reply: Some(reply), exited });
                            let message = match address {
                                Some((host, port)) => ToSupervisor::SpawnFetch { session, host, port },
                                None => ToSupervisor::Spawn {
                                    session,
                                    target,
                                    owner,
                                    recording: recording.is_some(),
                                    class,
                                    gpu,
                                },
                            };
                            (message, recording.into_iter().collect())
                        }
                        Some(Request::Kill { session }) => (ToSupervisor::Kill { session }, Vec::new()),
                        Some(Request::SpawnDisplay { session, gpu, reply }) => {
                            displays.insert(session.clone(), reply);
                            (ToSupervisor::SpawnDisplay { session, gpu }, Vec::new())
                        }
                        Some(Request::KillDisplay { session }) => {
                            (ToSupervisor::KillDisplay { session }, Vec::new())
                        }
                        Some(Request::Keep { session, process, record, fds }) => {
                            (ToSupervisor::Keep { session, process, record }, fds)
                        }
                        Some(Request::SpawnRunner { run, reply, exited }) => {
                            runners.insert(run.clone(), (Some(reply), Some(exited)));
                            (ToSupervisor::SpawnRunner { run }, Vec::new())
                        }
                        Some(Request::SpawnReplay { recording, reply, exited }) => {
                            runners.insert(recording.clone(), (Some(reply), Some(exited)));
                            (ToSupervisor::SpawnReplay { recording }, Vec::new())
                        }
                        Some(Request::Gpu { reply }) => {
                            gpus.push_back(reply);
                            (ToSupervisor::Gpu, Vec::new())
                        }
                        Some(Request::RenewCertificate { sha256, reply }) => {
                            renewals.push_back(reply);
                            (ToSupervisor::RenewCertificate { sha256 }, Vec::new())
                        }
                        Some(Request::Sync { reply }) => {
                            syncs.push_back(reply);
                            (ToSupervisor::Sync, Vec::new())
                        }
                        Some(Request::Adopting) => (ToSupervisor::Adopting, Vec::new()),
                        // Every handle has gone: the edge has stopped.
                        None => return Ok(()),
                    };
                    let borrowed: Vec<_> = fd.iter().map(|fd| fd.as_fd()).collect();
                    let sent = socket.send_fds(&message, &borrowed).await;
                    // Our copies close here: the supervisor passes them on, or keeps them.
                    drop(borrowed);
                    drop(fd);
                    sent.map_err(|e| e.to_string())?;
                }
                answer = answers.recv() => match answer {
                    Some(Ok((FromSupervisor::Spawned { session, pid, display }, fds))) => {
                        let mut fds = fds.into_iter();
                        let mut two = || -> Result<[OwnedFd; 2], &'static str> {
                            Ok([fds.next().ok_or("Spawned without its fds")?, fds.next().ok_or("Spawned without its fds")?])
                        };
                        let adapter = two()?;
                        let display = match display {
                            Some(pids) => Some((pids, two()?)),
                            None => None,
                        };
                        let reply = pending.get_mut(&session).and_then(|p| p.reply.take());
                        let delivered = match reply {
                            Some(reply) => reply.send(Ok((pid, adapter, display))).is_ok(),
                            None => false,
                        };
                        if !delivered {
                            // Its session gave up waiting: the adapter has nobody to talk to.
                            tracing::warn!(session, pid, "an adapter started too late; killing it");
                            socket
                                .send(&ToSupervisor::Kill { session })
                                .await
                                .map_err(|e| e.to_string())?;
                        }
                    }
                    Some(Ok((FromSupervisor::RunnerSpawned { run, pid }, fds))) => {
                        let ipc = fds.into_iter().next().ok_or("RunnerSpawned without its fd")?;
                        let reply = runners.get_mut(&run).and_then(|r| r.0.take());
                        let delivered = match reply {
                            Some(reply) => reply.send(Ok((pid, ipc))).is_ok(),
                            None => false,
                        };
                        if !delivered {
                            tracing::warn!(run, pid, "a runner started too late; killing it");
                            socket
                                .send(&ToSupervisor::Kill { session: run })
                                .await
                                .map_err(|e| e.to_string())?;
                        }
                    }
                    Some(Ok((FromSupervisor::ReplaySpawned { recording, pid }, fds))) => {
                        let ipc = fds.into_iter().next().ok_or("ReplaySpawned without its fd")?;
                        // One no one waits for any more gets its socket's end closed (dropped with
                        // the reply it wasn't), and exits on the end of its input. Not `Kill`:
                        // a recording's id is its session's, and a live one's would go too.
                        let reply = runners.get_mut(&recording).and_then(|r| r.0.take());
                        if reply.is_none_or(|reply| reply.send(Ok((pid, ipc))).is_err()) {
                            tracing::warn!(recording, pid, "a replay started too late; ending it");
                        }
                    }
                    Some(Ok((FromSupervisor::DisplaySpawned { session, display }, fds))) => {
                        let mut fds = fds.into_iter();
                        let (Some(frame), Some(encode)) = (fds.next(), fds.next()) else {
                            return Err("DisplaySpawned without its fds".into());
                        };
                        // Their exits are routed from here on: one of an earlier display of the
                        // session's was reported before (the supervisor starts none until then).
                        let (frame_tx, frame_exited) = oneshot::channel();
                        let (encode_tx, encode_exited) = oneshot::channel();
                        let delivered = match (displays.remove(&session), pending.get_mut(&session)) {
                            (Some(reply), Some(p)) => {
                                p.exited.insert(ProcessKind::Frame, frame_tx);
                                p.exited.insert(ProcessKind::Encode, encode_tx);
                                reply.send(Ok(SpawnedDisplay {
                                    pids: display,
                                    frame,
                                    encode,
                                    frame_exited,
                                    encode_exited,
                                })).is_ok()
                            }
                            _ => false,
                        };
                        if !delivered {
                            // Its session gave up waiting, or ended.
                            tracing::warn!(session, "display processes started too late; killing them");
                            socket
                                .send(&ToSupervisor::KillDisplay { session })
                                .await
                                .map_err(|e| e.to_string())?;
                        }
                    }
                    Some(Ok((FromSupervisor::SpawnFailed { session, message }, _))) => {
                        // A running session's display spawn: not its adapter's, which answered
                        // long before.
                        if let Some(reply) = displays.remove(&session) {
                            let _ = reply.send(Err(message));
                        } else if let Some((Some(reply), _)) = runners.remove(&session) {
                            let _ = reply.send(Err(message));
                        } else if let Some(Pending { reply: Some(reply), .. }) = pending.remove(&session) {
                            let _ = reply.send(Err(message));
                        }
                    }
                    Some(Ok((FromSupervisor::Exited { session, code, signal, process: ProcessKind::Runner | ProcessKind::Replay }, _))) => {
                        if let Some((_, Some(exited))) = runners.remove(&session) {
                            let _ = exited.send(Exit { code, signal });
                        }
                    }
                    Some(Ok((FromSupervisor::Exited { session, code, signal, process }, _))) => {
                        // A session's end in the GPU broker is its encoder's.
                        let process = match process {
                            ProcessKind::Broker => ProcessKind::Encode,
                            other => other,
                        };
                        if let Some(p) = pending.get_mut(&session) {
                            if let Some(exited) = p.exited.remove(&process) {
                                let _ = exited.send(Exit { code, signal });
                            }
                            if p.exited.is_empty() {
                                pending.remove(&session);
                            }
                        }
                    }
                    Some(Ok((FromSupervisor::Adopt { session, process: ProcessKind::Runner, pid, .. }, fds))) => {
                        let ipc = fds.into_iter().next().ok_or("Adopt without its fd")?;
                        let (exited_tx, exited) = oneshot::channel();
                        runners.insert(session.clone(), (None, Some(exited_tx)));
                        adoptions.runners.push((session, SpawnedRunner { pid, ipc, exited }));
                    }
                    Some(Ok((FromSupervisor::Adopt { session, pid, record, .. }, fds))) => {
                        let mut fds = fds.into_iter();
                        let (Some(ipc), Some(stderr)) = (fds.next(), fds.next()) else {
                            return Err("Adopt without its fds".into());
                        };
                        let (exited_tx, exited) = oneshot::channel();
                        pending.insert(session.clone(), Pending {
                            reply: None,
                            exited: HashMap::from([(ProcessKind::Adapter, exited_tx)]),
                        });
                        adoptions.sessions.push(Adoption { session, pid, record, ipc, stderr, exited });
                    }
                    Some(Ok((FromSupervisor::Gpu(state), _))) => {
                        if let Some(reply) = gpus.pop_front() {
                            let _ = reply.send(state);
                        }
                    }
                    Some(Ok((FromSupervisor::Certificate(files), _))) => {
                        if let Some(reply) = renewals.pop_front() {
                            let _ = reply.send(files);
                        }
                    }
                    Some(Ok((FromSupervisor::HandOver, _))) => {
                        tracing::info!("the supervisor asks this edge to hand its sessions over to another");
                        hand_over.cancel();
                    }
                    Some(Ok((FromSupervisor::Synced, _))) => {
                        if let Some(reply) = syncs.pop_front() {
                            let _ = reply.send(());
                        }
                    }
                    Some(Ok((FromSupervisor::Adopted, _))) => {
                        let offered = std::mem::take(&mut adoptions);
                        let left = match adopted.take() {
                            Some(adopted) => adopted.send(offered).err().unwrap_or_default(),
                            None => offered,
                        };
                        // Offered after the edge stopped waiting ([`ADOPT_TIMEOUT`]): no hub
                        // runs them, and their audit entries were closed. The supervisor holds
                        // their ends, so their adapters would run on unseen: they end. So do
                        // runners, which the runs' restore starts again.
                        for Adoption { session, .. } in left.sessions {
                            tracing::warn!(session, "a kept session was offered too late; ending it");
                            pending.remove(&session);
                            socket.send(&ToSupervisor::Kill { session }).await.map_err(|e| e.to_string())?;
                        }
                        for (run, _) in left.runners {
                            tracing::warn!(run, "a kept runner was offered too late; ending it");
                            runners.remove(&run);
                            socket.send(&ToSupervisor::Kill { session: run }).await.map_err(|e| e.to_string())?;
                        }
                    }
                    Some(Err(e)) => return Err(e.to_string()),
                    None => return Err("the supervisor closed the control channel".into()),
                },
            }
        }
    }
    .await;
    if let Err(e) = result {
        tracing::error!("the control channel ended: {e}; shutting down");
        // The sessions' exits stay pending meanwhile: dropping them would end the sessions.
        tokio::time::sleep(DEATH_GRACE).await;
    }
    drop(pending);
    drop(runners);
    drop(displays);
    closed.cancel();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Edge-restart survival: sessions offered after the edge stopped waiting for them
    /// ([`ADOPT_TIMEOUT`]) are ended, not left running with no hub while the supervisor holds
    /// their adapters' ends.
    #[tokio::test(start_paused = true)]
    async fn sessions_offered_too_late_are_ended() {
        // The test plays the supervisor.
        let (edge_end, ours) = IpcSocket::pair().unwrap();
        let ours = IpcSocket::from_owned(ours).unwrap();
        let (supervisor, hello) =
            tokio::join!(Supervisor::connect(edge_end), ours.hello(Channel::Control));
        hello.unwrap();
        let supervisor = supervisor.unwrap();
        assert!(supervisor.adoptions().await.is_err(), "nothing was offered");
        // It said it waited for them (planned maintenance's cue).
        assert_eq!(
            ours.recv::<ToSupervisor>().await.unwrap(),
            Some(ToSupervisor::Adopting)
        );
        // Real time again, for the deadline below.
        tokio::time::resume();
        let session = "s-0123456789abcdef01234567".to_owned();
        let (ipc, stderr) = salsa_ipc::raw_pair().unwrap();
        let adopt = FromSupervisor::Adopt {
            session: session.clone(),
            process: ProcessKind::Adapter,
            pid: 7,
            record: Vec::new(),
        };
        ours.send_fds(&adopt, &[ipc.as_fd(), stderr.as_fd()])
            .await
            .unwrap();
        ours.send(&FromSupervisor::Adopted).await.unwrap();
        let ended = tokio::time::timeout(Duration::from_secs(5), ours.recv::<ToSupervisor>())
            .await
            .expect("the edge ends the session it was offered too late");
        assert_eq!(ended.unwrap(), Some(ToSupervisor::Kill { session }));
    }

    /// Edge-restart survival: `synced` answers only once the supervisor has answered the `Sync`
    /// sent after the `Keep` before it, so the supervisor has handled that `Keep`.
    #[tokio::test]
    async fn synced_answers_after_the_keep_before_it_is_handled() {
        // The test plays the supervisor.
        let (edge_end, ours) = IpcSocket::pair().unwrap();
        let ours = IpcSocket::from_owned(ours).unwrap();
        let (supervisor, hello) =
            tokio::join!(Supervisor::connect(edge_end), ours.hello(Channel::Control));
        hello.unwrap();
        let supervisor = supervisor.unwrap();
        let session = "s-0123456789abcdef01234567".to_owned();
        let (ipc, stderr) = salsa_ipc::raw_pair().unwrap();
        let record = b"the record".to_vec();
        supervisor.keep(
            &session,
            ProcessKind::Adapter,
            record.clone(),
            vec![ipc, stderr],
        );
        let (reply, mut synced) = oneshot::channel();
        supervisor.synced(reply);
        let keep = ours.recv_fds::<ToSupervisor>().await.unwrap().unwrap();
        assert_eq!(
            keep.0,
            ToSupervisor::Keep {
                session,
                process: ProcessKind::Adapter,
                record
            }
        );
        assert_eq!(keep.1.len(), 2, "the adapter's ends");
        let sync = ours.recv::<ToSupervisor>().await.unwrap();
        assert_eq!(sync, Some(ToSupervisor::Sync));
        assert!(synced.try_recv().is_err(), "answered before the supervisor");
        ours.send(&FromSupervisor::Synced).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), synced)
            .await
            .expect("answered once the supervisor has")
            .unwrap();
    }

    /// The test plays the supervisor of an edge that has asked it for an adapter: the edge's
    /// handle, the supervisor's end, and the edge's wait for `Spawned`.
    async fn asked_for_an_adapter(
        session: &str,
    ) -> (
        Supervisor,
        IpcSocket,
        tokio::task::JoinHandle<Result<Spawned, String>>,
    ) {
        let (edge_end, ours) = IpcSocket::pair().unwrap();
        let ours = IpcSocket::from_owned(ours).unwrap();
        let (supervisor, hello) =
            tokio::join!(Supervisor::connect(edge_end), ours.hello(Channel::Control));
        hello.unwrap();
        let supervisor = supervisor.unwrap();
        let asking = {
            let (supervisor, session) = (supervisor.clone(), session.to_owned());
            tokio::spawn(async move {
                supervisor
                    .spawn(&session, "t", "", None, SessionClass::Terminal, false)
                    .await
            })
        };
        let asked = ours.recv::<ToSupervisor>().await.unwrap();
        assert!(
            matches!(&asked, Some(ToSupervisor::Spawn { session: s, .. }) if s == session),
            "{asked:?}"
        );
        (supervisor, ours, asking)
    }

    /// The host stops the whole VM for 15 s while the supervisor
    /// starts an adapter. The clock jumps, the supervisor answers as soon as it runs again, and
    /// the session opens: the stop was no one's silence.
    #[tokio::test(start_paused = true)]
    async fn a_stop_of_the_machine_is_not_the_supervisors_silence() {
        let session = "s-0123456789abcdef01234567";
        let (_supervisor, ours, asking) = asked_for_an_adapter(session).await;
        tokio::time::advance(Duration::from_secs(15)).await;
        let (ipc, stderr) = salsa_ipc::raw_pair().unwrap();
        let spawned = FromSupervisor::Spawned {
            session: session.to_owned(),
            pid: 7,
            display: None,
        };
        ours.send_fds(&spawned, &[ipc.as_fd(), stderr.as_fd()])
            .await
            .unwrap();
        let spawned = asking
            .await
            .unwrap()
            .expect("the adapter the supervisor started");
        assert_eq!(spawned.pid, 7);
    }

    /// A supervisor that doesn't answer is still given up on after [`SPAWN_TIMEOUT`] of running
    /// time, a stop or not, and the adapter it starts after that is killed.
    #[tokio::test(start_paused = true)]
    async fn a_silent_supervisor_is_given_up_on_at_the_limit() {
        let session = "s-0123456789abcdef01234567";
        let (_supervisor, ours, asking) = asked_for_an_adapter(session).await;
        let started = tokio::time::Instant::now();
        tokio::time::advance(Duration::from_secs(15)).await;
        let failed = asking.await.unwrap().map(|s| s.pid).unwrap_err();
        assert_eq!(failed, "the supervisor didn't answer within 5s");
        // The stop, then the 5 s: a tick at most was counted for the stop.
        let took = started.elapsed();
        assert!(
            took >= Duration::from_millis(19_500) && took <= Duration::from_secs(20),
            "{took:?}"
        );
        tokio::time::resume();
        let (ipc, stderr) = salsa_ipc::raw_pair().unwrap();
        let spawned = FromSupervisor::Spawned {
            session: session.to_owned(),
            pid: 7,
            display: None,
        };
        ours.send_fds(&spawned, &[ipc.as_fd(), stderr.as_fd()])
            .await
            .unwrap();
        let killed = tokio::time::timeout(Duration::from_secs(5), ours.recv::<ToSupervisor>())
            .await
            .expect("the edge kills the adapter that started too late");
        assert_eq!(
            killed.unwrap(),
            Some(ToSupervisor::Kill {
                session: session.to_owned()
            })
        );
    }
}
