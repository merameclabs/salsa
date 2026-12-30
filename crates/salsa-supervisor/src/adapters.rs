//! Starting, killing and reaping adapters, and a desktop session's display
//! processes.
//!
//! Each adapter starts as `salsa adapter --session S --parent P`, in a process group of its own,
//! with a cleared environment (`RUST_LOG` passes, and [`ADAPTER_ENV`] and
//! [`crate::MALLOC_TUNABLES`] are set), stdin and stdout `/dev/null`, and three fds: 2, a pipe to
//! the edge; 3, its IPC socket to the edge; and 4, its dial socket to the dialer.
//! A recorded session's adapter also gets `--recording` and fd 5, its recording file, which the
//! edge opened for appending. The supervisor keeps none of them: it hands
//! the edge its ends and the dialer its end, and never reads an adapter's output.
//!
//! A `full` session (a desktop) has two more processes, started with its adapter: `salsa frame
//! --session S --parent P` and `salsa encode --session S --parent P`, with the adapter's
//! environment, the same stderr pipe as fd 2, their IPC sockets to the edge as fd 3, and the
//! picture socket between them as fd 4. Each has a cgroup of its own (`OWN/S.frame`,
//! `OWN/S.encode`) and, in privileged mode, a uid of its own. If any of the three fails to start,
//! the others are killed and reaped, and the spawn fails.
//!
//! A person's desktop (`Spawn.gpu`) may be encoded by the GPU broker
//! instead: while the broker is ready and has fewer than `[gpu] sessions` attached, the supervisor
//! makes the encode pair and the picture pair as above and hands the broker its ends (`Attach`);
//! on `Attached` it starts the adapter and `salsa frame` alone. Refused, or no answer in 2 s
//! (then a `Detach`), the session gets its own `salsa encode` as above: with the same ends after a
//! refusal, whose fds the broker closed, and with new pairs after a timeout, so that a broker that
//! answers late holds nothing of the session's. Over `[gpu] sessions`, no `Attach` is sent.
//!
//! A `lean` session's display processes start later, when the edge promotes it for a joiner
//! (`SpawnDisplay`): as a `full` session's, the GPU broker's included, but
//! with the supervisor's stderr, there being no session pipe left to share. `KillDisplay` stops
//! them alone (its demotion), and a new `SpawnDisplay` waits until both are reaped.
//!
//! **Kept sessions** (edge-restart survival): on `Keep`, the supervisor holds the edge's ends of a
//! running adapter (copies the edge sent) and the edge's record of its session, for the next edge,
//! until the adapter is reaped or killed, or `salsa serve` stops. While it holds them, the adapter
//! doesn't see its channel close as its edge dies. An agent run's runner is kept the same way, by
//! its run's id, with its one end (an agent run's runner survives an edge restart).
//!
//! A task per process owns its `Child`. It kills only a child it hasn't reaped, so a pid the
//! supervisor signals can't have been reused.

use std::collections::{BTreeSet, HashMap};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nix::fcntl::OFlag;
use salsa_ipc::IpcSocket;
use salsa_ipc::control::{
    Classes, DisplayPids, Encoder, MAX_KEPT_RECORD, ProcessKind, SessionClass, kept_fds,
    valid_session_id, valid_target_name,
};
use salsa_ipc::dial::ToDialer;
use tokio::process::Child;
use tokio::sync::{mpsc, oneshot};

use crate::broker::{self, Attach, Broker};
use crate::cgroup::Cgroups;

/// The one variable the supervisor sets in an adapter's environment. glibc 2.44 backs each
/// thread's malloc arena with a 2 MiB transparent huge page by default (`glibc.malloc.hugetlb`
/// is 1), which costs every adapter thread 2 MiB of PSS before it allocates a byte; the recorder's
/// two threads alone would break `01.bench`'s `adapter_pss`.
const ADAPTER_ENV: &[(&str, &str)] = &[("GLIBC_TUNABLES", "glibc.malloc.hugetlb=0")];

/// A session's process that has exited and been reaped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exit {
    pub session: String,
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub process: ProcessKind,
}

/// A started session: its adapter's pid, and the edge's fds (the adapter's IPC end, the stderr
/// pipe's read end); and for a `full` session, its display processes.
#[derive(Debug)]
pub struct Started {
    pub pid: u32,
    pub fds: [OwnedFd; 2],
    pub display: Option<DisplayStarted>,
}

/// A `full` session's display processes: their pids, and the edge's ends of their IPC sockets
/// (`salsa frame`'s, then `salsa encode`'s).
#[derive(Debug)]
pub struct DisplayStarted {
    pub pids: DisplayPids,
    pub fds: [OwnedFd; 2],
}

/// A display's IPC ends for the edge (`salsa frame`'s, its encoder's), and each process's own:
/// its IPC end and its end of the picture pair.
type DisplayEnds = ([OwnedFd; 2], [(OwnedFd, OwnedFd); 2]);

/// A process to start: its kind, its arguments, and its fds with their numbers.
type Launch<'a> = (ProcessKind, Vec<&'a str>, Vec<(OwnedFd, i32)>);

/// What starting a display's processes takes: `salsa frame`, then `salsa encode` unless the
/// broker encodes it (whose ends the supervisor's copies close here), each with its IPC end as
/// fd 3 and its picture end as fd 4.
fn display_launches<'a>(
    session: &'a str,
    parent: &'a str,
    encoder: Encoder,
    ends: [(OwnedFd, OwnedFd); 2],
) -> Vec<Launch<'a>> {
    let [(frame_ipc, frame_picture), (encode_ipc, encode_picture)] = ends;
    let mut display = vec![(ProcessKind::Frame, frame_ipc, frame_picture)];
    if encoder == Encoder::Process {
        display.push((ProcessKind::Encode, encode_ipc, encode_picture));
    }
    display
        .into_iter()
        .map(|(kind, ipc, picture)| {
            (
                kind,
                vec![kind.name(), "--session", session, "--parent", parent],
                vec![(ipc, 3), (picture, 4)],
            )
        })
        .collect()
}

/// The uids adapters run as in privileged mode: `[compartments]
/// adapter_uids`, FIRST to LAST. A uid is in use from its adapter's spawn until the adapter is
/// reaped, and no two live adapters share one.
#[derive(Debug)]
pub struct Uids {
    first: u32,
    last: u32,
    used: BTreeSet<u32>,
}

impl Uids {
    /// The range FIRST–LAST, all free.
    pub fn new(first: u32, last: u32) -> Self {
        assert!(first <= last, "a range FIRST-LAST");
        Self {
            first,
            last,
            used: BTreeSet::new(),
        }
    }

    /// The lowest free uid, now in use; or the message `SpawnFailed` carries when every one is.
    pub fn take(&mut self) -> Result<u32, String> {
        let uid = (self.first..=self.last)
            .find(|uid| !self.used.contains(uid))
            .ok_or_else(|| {
                format!(
                    "no free uid in [compartments] adapter_uids ({} in use)",
                    self.used.len()
                )
            })?;
        self.used.insert(uid);
        Ok(uid)
    }

    /// `uid` is free again: its adapter has been reaped.
    pub fn free(&mut self, uid: u32) {
        self.used.remove(&uid);
    }

    /// How many are in use.
    pub fn in_use(&self) -> usize {
        self.used.len()
    }
}

/// What an adapter's dial socket is bound to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dial<'a> {
    /// A target of the inventory's, while its owner is `owner` (a sandbox target's, or
    /// empty).
    Target { name: &'a str, owner: &'a str },
    /// An address an admin named: a fetch of what the host presents.
    Address { host: &'a str, port: u16 },
}

/// The live processes, and how to start more.
pub struct Adapters {
    program: PathBuf,
    /// The dialer channel: each adapter's binding is sent there. None in tests, where an
    /// adapter's dial socket leads nowhere.
    dialer: Option<Arc<IpcSocket>>,
    cgroups: Option<Cgroups>,
    /// Each class's cgroup limits.
    classes: Classes,
    /// In privileged mode, the uids adapters run as; otherwise they run as the supervisor's.
    uids: Option<Arc<Mutex<Uids>>>,
    /// Each live process's kill switch, by session and kind.
    live: HashMap<(String, ProcessKind), oneshot::Sender<()>>,
    /// Watchers that haven't reported their process's exit yet.
    watching: usize,
    /// Their processes' pids, by session and kind: what a stop names when it gives up on one.
    pids: HashMap<(String, ProcessKind), u32>,
    /// The GPU encode broker, when `[gpu]` started one that was ready.
    broker: Option<Broker>,
    /// What starts it again once it exited.
    again: Option<Again>,
    exits_tx: mpsc::UnboundedSender<Exit>,
    exits: mpsc::UnboundedReceiver<Exit>,
    /// The sessions the edge asked to keep for the next edge (edge-restart survival), by session.
    kept: HashMap<String, Kept>,
    /// What renews the edge's self-signed certificate (an admin's operations page).
    certificates: Option<Certificates>,
}

/// The renewal of the edge's certificate while it serves (an admin's operations page): the edge's
/// sandbox can't write `<state>/tls/` nor read `[tls]`'s files again, and the supervisor can.
#[derive(Debug, Clone)]
pub struct Certificates {
    pub state_dir: PathBuf,
    /// `salsa serve`'s config file, whose `[tls]` says whether the certificate is Salsa's own.
    pub config: Option<PathBuf>,
    /// The public URL's host, which one of `[tls]`'s must be for.
    pub host: Option<String>,
    /// Renews the certificate whose SHA-256 is the second argument, unless the files already hold
    /// another; then reads the files.
    pub renew: fn(&Self, &str) -> Result<salsa_ipc::control::CertificateFiles, String>,
}

/// The GPU broker's restarts: the start, the wait before the next
/// try, when that is, and the try under way.
struct Again {
    start: broker::Again,
    wait: Duration,
    due: Option<tokio::time::Instant>,
    starting: Option<tokio::task::JoinHandle<Option<Broker>>>,
    /// `salsa serve` stops it: it isn't started again.
    stopping: bool,
}

/// A session kept for the next edge (`ToSupervisor::Keep`): the process kept (its adapter, or a
/// run's runner), the edge's record of it, and the edge's ends of it (an adapter's IPC end and its
/// stderr pipe's read end; a runner's IPC end).
#[derive(Debug)]
pub struct Kept {
    pub process: ProcessKind,
    pub record: Vec<u8>,
    pub fds: Vec<OwnedFd>,
}

/// A process started, not yet handed to its watcher.
struct Running {
    child: Child,
    watched: Watched,
}

impl Adapters {
    /// `program` runs `adapter`: this executable, or a test's stand-in.
    pub fn new(program: PathBuf) -> Self {
        let (exits_tx, exits) = mpsc::unbounded_channel();
        Self {
            program,
            dialer: None,
            cgroups: None,
            classes: Classes::default(),
            uids: None,
            live: HashMap::new(),
            watching: 0,
            pids: HashMap::new(),
            broker: None,
            again: None,
            exits_tx,
            exits,
            kept: HashMap::new(),
            certificates: None,
        }
    }

    /// What renews the edge's self-signed certificate; without it a renewal is refused.
    pub fn with_certificates(mut self, certificates: Option<Certificates>) -> Self {
        self.certificates = certificates;
        self
    }

    /// The edge's `RenewCertificate`: the files, renewed unless they hold another than `sha256`.
    pub(crate) fn renew_certificate(
        &self,
        sha256: &str,
    ) -> Result<salsa_ipc::control::CertificateFiles, String> {
        let certificates = self
            .certificates
            .as_ref()
            .ok_or("this supervisor renews no certificate")?;
        (certificates.renew)(certificates, sha256)
    }

    pub(crate) fn with_dialer(mut self, dialer: Arc<IpcSocket>) -> Self {
        self.dialer = Some(dialer);
        self
    }

    pub fn with_cgroups(mut self, cgroups: Option<Cgroups>) -> Self {
        self.cgroups = cgroups;
        self
    }

    /// Each class's cgroup limits, from `salsa serve`'s config.
    pub fn with_classes(mut self, classes: Classes) -> Self {
        self.classes = classes;
        self
    }

    /// The GPU encode broker, ready: people's desktops attach to it.
    pub fn with_broker(mut self, broker: Option<Broker>) -> Self {
        self.broker = broker;
        self
    }

    /// What starts the GPU broker again once it exited.
    pub fn with_broker_again(mut self, again: broker::Again) -> Self {
        self.again = Some(Again {
            start: again,
            wait: broker::AGAIN_AFTER,
            due: None,
            starting: None,
            stopping: false,
        });
        self
    }

    /// The GPU encode broker, while it was given one.
    pub fn broker(&self) -> Option<&Broker> {
        self.broker.as_ref()
    }

    /// Privileged mode: each process runs as a free uid of `uids`, with the gid of the same
    /// number.
    pub fn with_uids(mut self, uids: Uids) -> Self {
        self.uids = Some(Arc::new(Mutex::new(uids)));
        self
    }

    /// Starts an adapter for `session` on `dial`'s target (which its dials reach only while the
    /// target's owner is its `owner`), or on its address (a fetch of what the host presents), with `recording` as its fd 5, in a cgroup of `class`'s; for
    /// [`SessionClass::Full`], its `salsa frame` and its encoder too: the GPU broker for a person's
    /// desktop (`gpu`) when it takes it, else its own `salsa encode`. The error is `SpawnFailed`'s
    /// message; the request started nothing, or what it started is killed and reaped (and a
    /// broker session detached). Either way the recording's fd is closed here.
    pub async fn spawn(
        &mut self,
        session: &str,
        dial: Dial<'_>,
        recording: Option<OwnedFd>,
        class: SessionClass,
        gpu: bool,
    ) -> Result<Started, String> {
        if !valid_session_id(session) {
            return Err("the session id must match ^s-[0-9a-f]{24}$".into());
        }
        if self.live.keys().any(|(s, _)| s == session) {
            return Err(format!("session {session} already has an adapter"));
        }
        match dial {
            Dial::Target { name, .. } if !valid_target_name(name) => {
                return Err("the target name must match ^[a-z0-9][a-z0-9-]{0,62}$".into());
            }
            Dial::Address { host, port } if host.is_empty() || host.len() > 253 || port == 0 => {
                return Err("the address must be a host of 1 to 253 bytes and a port".into());
            }
            _ => {}
        }
        // The logs' name for what it dials.
        let label = match dial {
            Dial::Target { name, .. } => name.to_owned(),
            Dial::Address { host, port } => format!("{host}:{port}"),
        };
        let io = |what: &str, e: std::io::Error| format!("{what}: {e}");
        let (ipc_edge, ipc_adapter) = salsa_ipc::raw_pair().map_err(|e| io("an IPC pair", e))?;
        let (dial_dialer, dial_adapter) =
            salsa_ipc::raw_pair().map_err(|e| io("a dial pair", e))?;
        let (stderr_read, stderr_write) =
            nix::unistd::pipe2(OFlag::O_CLOEXEC).map_err(|e| io("a pipe", e.into()))?;
        // A desktop's display processes: their IPC pairs, the picture pair between them, and its
        // encoder.
        let (encoder, display) = if class == SessionClass::Full {
            let (encoder, ends) = self.display_ends(session, gpu).await?;
            (encoder, Some(ends))
        } else {
            (Encoder::Process, None)
        };
        if let Some(dialer) = &self.dialer {
            let bind = match dial {
                Dial::Target { name, owner } => ToDialer::Bind {
                    session: session.to_owned(),
                    target: name.to_owned(),
                    owner: owner.to_owned(),
                },
                Dial::Address { host, port } => ToDialer::BindAddress {
                    session: session.to_owned(),
                    host: host.to_owned(),
                    port,
                },
            };
            dialer
                .send_fds(&bind, &[dial_dialer.as_fd()])
                .await
                .map_err(|e| format!("binding the dial socket: {e}"))?;
        }
        drop(dial_dialer);
        let parent = std::process::id().to_string();
        let mut args = vec!["adapter", "--session", session, "--parent", &parent];
        let mut fds = vec![(ipc_adapter, 3), (dial_adapter, 4)];
        if let Some(recording) = recording {
            args.push("--recording");
            fds.push((recording, 5));
        }
        let mut launches = vec![(ProcessKind::Adapter, args, fds)];
        let (display_edge, display_ends) = match display {
            Some((edge, ends)) => (Some(edge), Some(ends)),
            None => (None, None),
        };
        if let Some(ends) = display_ends {
            launches.extend(display_launches(session, &parent, encoder, ends));
        }
        let mut running: Vec<Running> = Vec::with_capacity(launches.len());
        for (kind, args, fds) in launches {
            let stderr = match stderr_write.try_clone() {
                Ok(fd) => fd,
                Err(e) => {
                    self.abandon(running).await;
                    return Err(io("a pipe", e));
                }
            };
            match self
                .launch(session, &label, class, kind, args, fds, stderr)
                .await
            {
                Ok(r) => running.push(r),
                Err(e) => {
                    self.abandon(running).await;
                    if let Some(broker) = &self.broker {
                        broker.detach(session);
                    }
                    return Err(e);
                }
            }
        }
        drop(stderr_write);
        let pid = running[0].watched.pid;
        let display = display_edge.map(|fds| DisplayStarted {
            pids: self.display_pids(session, encoder, &running[1..]),
            fds,
        });
        self.watch_all(running);
        Ok(Started {
            pid,
            fds: [ipc_edge, stderr_read],
            display,
        })
    }

    /// Starts the display processes of `session`, whose adapter runs (a
    /// lean session's), as [`Self::spawn`] starts a `full` session's, `gpu` as there; their
    /// stderr is the supervisor's. Refused while the session's display processes run, or haven't
    /// been reaped since a [`Self::kill_display`]: an exit reported after the new ones started
    /// would be taken for theirs.
    pub async fn spawn_display(
        &mut self,
        session: &str,
        gpu: bool,
    ) -> Result<DisplayStarted, String> {
        if !valid_session_id(session) {
            return Err("the session id must match ^s-[0-9a-f]{24}$".into());
        }
        let has = |kind| self.pids.contains_key(&(session.to_owned(), kind));
        if !self
            .live
            .contains_key(&(session.to_owned(), ProcessKind::Adapter))
        {
            return Err(format!("session {session} has no adapter"));
        }
        if has(ProcessKind::Frame) || has(ProcessKind::Encode) {
            return Err(format!("session {session}'s display processes still run"));
        }
        let (encoder, (edge, ends)) = self.display_ends(session, gpu).await?;
        let parent = std::process::id().to_string();
        let mut running: Vec<Running> = Vec::with_capacity(2);
        for (kind, args, fds) in display_launches(session, &parent, encoder, ends) {
            let stderr = std::io::stderr()
                .as_fd()
                .try_clone_to_owned()
                .map_err(|e| format!("stderr: {e}"));
            let launched = match stderr {
                Ok(stderr) => {
                    self.launch(session, "", SessionClass::Full, kind, args, fds, stderr)
                        .await
                }
                Err(e) => Err(e),
            };
            match launched {
                Ok(r) => running.push(r),
                Err(e) => {
                    self.abandon(running).await;
                    if let Some(broker) = &self.broker {
                        broker.detach(session);
                    }
                    return Err(e);
                }
            }
        }
        let pids = self.display_pids(session, encoder, &running);
        self.watch_all(running);
        Ok(DisplayStarted { pids, fds: edge })
    }

    /// Sends SIGKILL to that session's display processes that haven't
    /// been reaped, and detaches it from the GPU broker if the broker encodes it; its adapter
    /// goes on. Their exits are reported as ever.
    pub fn kill_display(&mut self, session: &str) {
        for kind in [ProcessKind::Frame, ProcessKind::Encode] {
            if let Some(kill) = self.live.remove(&(session.to_owned(), kind)) {
                let _ = kill.send(());
            }
        }
        if let Some(broker) = &self.broker {
            broker.detach(session);
        }
    }

    /// A desktop's display processes' IPC pairs and the picture pair between them, the edge's
    /// ends first; and its encoder: the GPU broker for a person's desktop (`gpu`)
    /// when it takes it, which then holds the encode ends, else its own `salsa
    /// encode`.
    async fn display_ends(
        &self,
        session: &str,
        gpu: bool,
    ) -> Result<(Encoder, DisplayEnds), String> {
        let io = |what: &str, e: std::io::Error| format!("{what}: {e}");
        let display_pairs = || -> Result<DisplayEnds, String> {
            let (frame_edge, frame_end) =
                salsa_ipc::raw_pair().map_err(|e| io("an IPC pair", e))?;
            let (encode_edge, encode_end) =
                salsa_ipc::raw_pair().map_err(|e| io("an IPC pair", e))?;
            let (picture_frame, picture_encode) =
                salsa_ipc::raw_pair().map_err(|e| io("a picture pair", e))?;
            Ok((
                [frame_edge, encode_edge],
                [(frame_end, picture_frame), (encode_end, picture_encode)],
            ))
        };
        let mut display = display_pairs()?;
        let mut encoder = Encoder::Process;
        if gpu && let Some(broker) = &self.broker {
            let (_, [_, (encode_end, picture_encode)]) = &display;
            match broker
                .attach(session, encode_end.as_fd(), picture_encode.as_fd())
                .await
            {
                Attach::Attached => {
                    encoder = Encoder::Broker {
                        device: broker.info().device,
                    }
                }
                Attach::Full(n) => tracing::info!(
                    "gpu broker full ({n} of {n}); session {session} gets its own salsa encode"
                ),
                Attach::Refused(reason) => tracing::warn!(
                    "gpu broker refused session {session}: {reason}; it gets its own salsa encode"
                ),
                Attach::TimedOut => {
                    tracing::warn!(
                        "gpu broker refused session {session}: no answer within {:?}; it gets its \
                         own salsa encode",
                        crate::broker::ATTACH_TIMEOUT
                    );
                    // New pairs: the broker may still hold the old ends until its Detach.
                    display = display_pairs()?;
                }
                Attach::Gone => {}
            }
        }
        Ok((encoder, display))
    }

    /// The display's pids, from its started processes (`salsa frame`, then its own `salsa
    /// encode` unless the broker encodes it), logging a broker's.
    fn display_pids(&self, session: &str, encoder: Encoder, running: &[Running]) -> DisplayPids {
        if let (Encoder::Broker { device }, Some(broker)) = (encoder, &self.broker) {
            tracing::info!(
                session,
                process = "broker",
                pid = broker.info().pid,
                device,
                "display attached"
            );
        }
        DisplayPids {
            frame: running[0].watched.pid,
            encode: match (encoder, &self.broker) {
                (Encoder::Broker { .. }, Some(broker)) => broker.info().pid,
                _ => running[1].watched.pid,
            },
            encoder,
        }
    }

    /// Hands each started process to its watcher.
    fn watch_all(&mut self, running: Vec<Running>) {
        for Running { child, watched } in running {
            let (kill_tx, kill) = oneshot::channel();
            self.live
                .insert((watched.session.clone(), watched.kind), kill_tx);
            self.watching += 1;
            self.pids
                .insert((watched.session.clone(), watched.kind), watched.pid);
            tokio::spawn(watch(
                watched,
                child,
                kill,
                self.cgroups.clone(),
                self.exits_tx.clone(),
            ));
        }
    }

    /// Starts the runner of the agent run `run` (Agents in the app): `salsa agent-run`, its IPC end as its
    /// fd 3, its stderr the supervisor's, in a cgroup of the agent class's. Its pid and the edge's
    /// end; its exit is reported as `run`'s, of kind [`ProcessKind::Runner`].
    pub async fn spawn_runner(&mut self, run: &str) -> Result<(u32, OwnedFd), String> {
        if !salsa_ipc::control::valid_run_id(run) {
            return Err("the run id must match ^ru-[0-9a-f]{24}$".into());
        }
        if self
            .live
            .contains_key(&(run.to_owned(), ProcessKind::Runner))
        {
            return Err(format!("run {run} already has a runner"));
        }
        let io = |what: &str, e: std::io::Error| format!("{what}: {e}");
        let (edge, child) = salsa_ipc::raw_pair().map_err(|e| io("an IPC pair", e))?;
        let stderr = std::io::stderr()
            .as_fd()
            .try_clone_to_owned()
            .map_err(|e| io("stderr", e))?;
        let parent = std::process::id().to_string();
        let args = vec!["agent-run", "--run", run, "--parent", &parent];
        let Running { child, watched } = self
            .launch(
                run,
                "",
                SessionClass::Agent,
                ProcessKind::Runner,
                args,
                vec![(child, 3)],
                stderr,
            )
            .await?;
        let pid = watched.pid;
        let (kill_tx, kill) = oneshot::channel();
        self.live
            .insert((run.to_owned(), ProcessKind::Runner), kill_tx);
        self.watching += 1;
        self.pids.insert((run.to_owned(), ProcessKind::Runner), pid);
        tokio::spawn(watch(
            watched,
            child,
            kill,
            self.cgroups.clone(),
            self.exits_tx.clone(),
        ));
        Ok((pid, edge))
    }

    /// Starts `salsa replay` for the desktop recording `recording`: one end of a stream
    /// socket pair as its fd 3, its stderr the supervisor's, in a cgroup of `salsa frame`'s limits. Its
    /// pid and the edge's end; its exit is reported as `recording`'s, of kind
    /// [`ProcessKind::Replay`].
    pub async fn spawn_replay(&mut self, recording: &str) -> Result<(u32, OwnedFd), String> {
        if !salsa_ipc::control::valid_session_id(recording) {
            return Err("the recording id must match ^s-[0-9a-f]{24}$".into());
        }
        let key = (recording.to_owned(), ProcessKind::Replay);
        if self.live.contains_key(&key) {
            return Err(format!("recording {recording} already has a replay"));
        }
        let io = |what: &str, e: std::io::Error| format!("{what}: {e}");
        // A byte stream each way: the records in, the video's pictures and sound out.
        let (edge, child) = salsa_ipc::stream_pair().map_err(|e| io("a socket pair", e))?;
        let stderr = std::io::stderr()
            .as_fd()
            .try_clone_to_owned()
            .map_err(|e| io("stderr", e))?;
        let parent = std::process::id().to_string();
        let args = vec!["replay", "--recording", recording, "--parent", &parent];
        let Running { child, watched } = self
            .launch(
                recording,
                "",
                SessionClass::Full,
                ProcessKind::Replay,
                args,
                vec![(child, 3)],
                stderr,
            )
            .await?;
        let pid = watched.pid;
        let (kill_tx, kill) = oneshot::channel();
        self.live.insert(key.clone(), kill_tx);
        self.watching += 1;
        self.pids.insert(key, pid);
        tokio::spawn(watch(
            watched,
            child,
            kill,
            self.cgroups.clone(),
            self.exits_tx.clone(),
        ));
        Ok((pid, edge))
    }

    /// Starts one of `session`'s processes: its uid, its cgroup, the process, and its move into
    /// the cgroup. On an error nothing of it is left: no process, no cgroup and no uid.
    #[allow(clippy::too_many_arguments)]
    async fn launch(
        &self,
        session: &str,
        target: &str,
        class: SessionClass,
        kind: ProcessKind,
        args: Vec<&str>,
        fds: Vec<(OwnedFd, i32)>,
        stderr: OwnedFd,
    ) -> Result<Running, String> {
        let limits = self.classes.of_process(class, kind);
        let cgroup = cgroup_name(session, kind);
        // In use from here until the process is reaped, or until an error below drops it.
        let uid = self.uids.as_ref().map(Lease::take).transpose()?;
        if let Some(cgroups) = &self.cgroups {
            cgroups.create(&cgroup, &limits)?;
        }
        let spawned = crate::start(
            &self.program,
            args,
            ADAPTER_ENV,
            Stdio::from(stderr),
            fds,
            uid.as_ref().map(|lease| (lease.uid, lease.uid)),
        )
        .map_err(|e| format!("starting the {}: {e:#}", describe(kind)));
        let mut child = match spawned {
            Ok(child) => child,
            Err(e) => {
                self.remove_cgroup(&cgroup);
                return Err(e);
            }
        };
        let pid = child
            .id()
            .expect("a child that hasn't been waited for has a pid");
        if let Some(cgroups) = &self.cgroups
            && let Err(e) = cgroups.enter(&cgroup, pid)
        {
            // Fail closed: a process outside its limits doesn't run.
            let _ = child.start_kill();
            let _ = child.wait().await;
            cgroups.remove(&cgroup);
            return Err(e);
        }
        let shown_uid = uid
            .as_ref()
            .map_or_else(|| nix::unistd::geteuid().as_raw(), |lease| lease.uid);
        match kind {
            ProcessKind::Adapter => tracing::info!(
                session,
                pid,
                target,
                class = %class.name(),
                uid = shown_uid,
                "adapter started"
            ),
            ProcessKind::Runner => {
                tracing::info!(run = session, pid, uid = shown_uid, "runner started")
            }
            _ => tracing::info!(
                session,
                process = %kind.name(),
                pid,
                uid = shown_uid,
                "display process started"
            ),
        }
        Ok(Running {
            child,
            watched: Watched {
                session: session.to_owned(),
                kind,
                pid,
                class,
                cgroup,
                memory_max: limits.memory_max(),
                uid,
            },
        })
    }

    /// Kills and reaps processes of a spawn that failed, and removes their cgroups. Their uids
    /// are freed as they drop.
    async fn abandon(&self, running: Vec<Running>) {
        for Running { mut child, watched } in running {
            let _ = child.start_kill();
            let _ = child.wait().await;
            self.remove_cgroup(&watched.cgroup);
        }
    }

    fn remove_cgroup(&self, name: &str) {
        if let Some(cgroups) = &self.cgroups {
            cgroups.remove(name);
        }
    }

    /// Keeps `session` for the next edge (`ToSupervisor::Keep`): its record and the edge's ends
    /// of its `process`, replacing what was kept of it. Refused for a process other than an
    /// adapter or a runner, one that doesn't run, a record over [`MAX_KEPT_RECORD`], or other
    /// than the process's fds ([`kept_fds`]); the fds are closed.
    pub fn keep(
        &mut self,
        session: &str,
        process: ProcessKind,
        record: Vec<u8>,
        fds: Vec<OwnedFd>,
    ) -> Result<(), String> {
        if !matches!(process, ProcessKind::Adapter | ProcessKind::Runner) {
            return Err(format!("no {} is kept", describe(process)));
        }
        if !self.live.contains_key(&(session.to_owned(), process)) {
            return Err(format!("no {} of that name runs", describe(process)));
        }
        if record.len() > MAX_KEPT_RECORD {
            return Err(format!("a record of {} bytes", record.len()));
        }
        if fds.len() != kept_fds(process) {
            return Err(format!("Keep carries {} fds", fds.len()));
        }
        self.kept.insert(
            session.to_owned(),
            Kept {
                process,
                record,
                fds,
            },
        );
        Ok(())
    }

    /// Lets go of every session kept, closing the supervisor's copies of their ends: once
    /// `salsa serve` is stopping no edge comes next, and an adapter must see its channel close as
    /// its edge exits, to end its recording before the stop's kill.
    pub fn release_kept(&mut self) {
        self.kept.clear();
    }

    /// The sessions kept for the next edge, each with its kept process's pid.
    pub fn kept(&self) -> Vec<(&str, u32, &Kept)> {
        let mut kept: Vec<_> = self
            .kept
            .iter()
            .filter_map(|(session, kept)| {
                let pid = self.pids.get(&(session.clone(), kept.process))?;
                Some((session.as_str(), *pid, kept))
            })
            .collect();
        kept.sort_by_key(|(session, ..)| *session);
        kept
    }

    /// The edge died (edge-restart survival): kills every process of every session that isn't
    /// kept, every replay and every runner not kept among them, and a kept desktop's display
    /// processes (the next edge starts its own, from an `Epoch`: their channels went with the
    /// edge), and waits until they are reaped or `deadline` passes. A kept process that exits
    /// meanwhile is let go of. Their exits aren't reported: the edge that knew them is gone.
    pub async fn end_unkept(&mut self, deadline: tokio::time::Instant) {
        let unkept: Vec<String> = self
            .live
            .keys()
            .map(|(session, _)| session.clone())
            .filter(|session| !self.kept.contains_key(session))
            .collect();
        for session in unkept {
            self.kill(&session);
        }
        let kept: Vec<String> = self.kept.keys().cloned().collect();
        for session in kept {
            self.kill_display(&session);
        }
        let left = |a: &Self| {
            a.pids.keys().any(|(s, kind)| {
                !a.kept.contains_key(s) || matches!(kind, ProcessKind::Frame | ProcessKind::Encode)
            })
        };
        while left(self) {
            if tokio::time::timeout_at(deadline, self.exited())
                .await
                .is_err()
            {
                tracing::warn!("processes of sessions not kept weren't reaped in time");
                return;
            }
        }
    }

    /// Sends SIGKILL to each of that session's processes that hasn't been reaped, and detaches
    /// it from the GPU broker if the broker encodes it. An unknown session is ignored. A kept
    /// session is let go of.
    pub fn kill(&mut self, session: &str) {
        self.kept.remove(session);
        for kind in [
            ProcessKind::Adapter,
            ProcessKind::Frame,
            ProcessKind::Encode,
            ProcessKind::Runner,
            ProcessKind::Replay,
        ] {
            if let Some(kill) = self.live.remove(&(session.to_owned(), kind)) {
                let _ = kill.send(());
            }
        }
        if let Some(broker) = &self.broker {
            broker.detach(session);
        }
    }

    /// Kills every process.
    pub fn kill_all(&mut self) {
        self.kept.clear();
        for (_, kill) in self.live.drain() {
            let _ = kill.send(());
        }
    }

    /// The next process to exit, once it is reaped; or the end of a session the GPU broker
    /// encoded, as `process: Broker`. Meanwhile a broker that exited is
    /// started again.
    pub async fn exited(&mut self) -> Exit {
        loop {
            let broker = &mut self.broker;
            let broker_event = async {
                match broker {
                    Some(b) => b.next().await,
                    None => std::future::pending().await,
                }
            };
            let again = &mut self.again;
            let due = again.as_ref().and_then(|a| a.due);
            let starting = async {
                match again.as_mut().and_then(|a| a.starting.as_mut()) {
                    Some(task) => task.await.ok().flatten(),
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                exit = self.exits.recv() => {
                    let exit = exit.expect("Adapters holds a sender");
                    self.watching -= 1;
                    self.live.remove(&(exit.session.clone(), exit.process));
                    self.pids.remove(&(exit.session.clone(), exit.process));
                    if self.kept.get(&exit.session).is_some_and(|k| k.process == exit.process) {
                        self.kept.remove(&exit.session);
                    }
                    return exit;
                }
                event = broker_event => match event {
                    broker::Event::Exit(exit) => return exit,
                    broker::Event::Ended => self.broker_ended(),
                },
                _ = tokio::time::sleep_until(due.unwrap_or_else(tokio::time::Instant::now)),
                    if due.is_some() =>
                {
                    let a = self.again.as_mut().expect("due");
                    a.due = None;
                    a.starting = Some(tokio::spawn((a.start)()));
                }
                started = starting => self.broker_started(started),
            }
        }
    }

    /// The GPU broker ended: it is started again after the wait, unless `salsa serve` stops it.
    fn broker_ended(&mut self) {
        let Some(a) = self.again.as_mut().filter(|a| !a.stopping) else {
            return;
        };
        tracing::warn!("gpu broker starts again in {:?}", a.wait);
        a.due = Some(tokio::time::Instant::now() + a.wait);
    }

    /// A start of the GPU broker's again ended: it replaces the one that exited, or (it wasn't
    /// ready, which [`broker::start`] logged) the next try waits twice as long.
    fn broker_started(&mut self, started: Option<Broker>) {
        let Some(a) = self.again.as_mut() else {
            return;
        };
        a.starting = None;
        match started {
            Some(broker) if !a.stopping => {
                a.wait = broker::AGAIN_AFTER;
                self.broker = Some(broker);
            }
            Some(mut broker) => {
                tokio::spawn(async move { broker.shutdown().await });
            }
            None if a.stopping => {}
            None => {
                a.wait = (a.wait * 2).min(broker::AGAIN_MAX);
                tracing::warn!("gpu broker starts again in {:?}", a.wait);
                a.due = Some(tokio::time::Instant::now() + a.wait);
            }
        }
    }

    /// Stops the GPU broker, if there is one: `Shutdown`, then SIGKILL 100 ms later if it hasn't
    /// exited. It isn't started again.
    pub async fn stop_broker(&mut self) {
        if let Some(a) = self.again.as_mut() {
            a.stopping = true;
            a.due = None;
            // A start under way is dropped: its child is killed with it (`kill_on_drop`).
            if let Some(task) = a.starting.take() {
                task.abort();
            }
        }
        if let Some(broker) = &mut self.broker {
            broker.shutdown().await;
        }
    }

    /// Kills every process and waits until all are reaped; the GPU broker is stopped first.
    pub async fn reap_all(&mut self) {
        self.stop_broker().await;
        self.kill_all();
        self.reaped().await;
    }

    /// Kills every process and waits until all are reaped or `deadline` passes, whichever is
    /// first; returns those still not reaped then, each as `KIND of session S (pid N)`. A process
    /// with a thread inside a write to a disk that doesn't answer (`fsync`) can't be reaped
    /// until the write returns, SIGKILL or not. The GPU broker is the caller's to stop.
    pub async fn reap_until(&mut self, deadline: tokio::time::Instant) -> Vec<String> {
        self.kill_all();
        if tokio::time::timeout_at(deadline, self.reaped())
            .await
            .is_ok()
        {
            return Vec::new();
        }
        let mut left: Vec<String> = self
            .pids
            .iter()
            .map(|((session, kind), pid)| {
                format!("{} of session {session} (pid {pid})", describe(*kind))
            })
            .collect();
        left.sort();
        left
    }

    /// Waits until every watcher has reported its process's exit: each reports exactly one, once
    /// it has reaped its process.
    async fn reaped(&mut self) {
        while self.watching > 0 {
            self.exited().await;
        }
    }
}

/// A process's cgroup under OWN: `S` for the adapter, `S.frame` and `S.encode` for the display
/// processes.
fn cgroup_name(session: &str, kind: ProcessKind) -> String {
    match kind {
        ProcessKind::Adapter => session.to_owned(),
        _ => format!("{session}.{}", kind.name()),
    }
}

/// How errors name a kind of process.
fn describe(kind: ProcessKind) -> &'static str {
    match kind {
        ProcessKind::Adapter => "adapter",
        ProcessKind::Frame => "salsa frame",
        ProcessKind::Encode => "salsa encode",
        ProcessKind::Broker => "salsa broker",
        ProcessKind::Runner => "agent runner",
        ProcessKind::Replay => "salsa replay",
    }
}

fn lock(uids: &Mutex<Uids>) -> std::sync::MutexGuard<'_, Uids> {
    uids.lock().unwrap_or_else(|e| e.into_inner())
}

/// A uid taken from [`Uids`], freed when dropped.
struct Lease {
    uid: u32,
    uids: Arc<Mutex<Uids>>,
}

impl Lease {
    fn take(uids: &Arc<Mutex<Uids>>) -> Result<Self, String> {
        let uid = lock(uids).take()?;
        Ok(Self {
            uid,
            uids: Arc::clone(uids),
        })
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        lock(&self.uids).free(self.uid);
    }
}

/// What a watcher knows of its process.
struct Watched {
    session: String,
    kind: ProcessKind,
    pid: u32,
    class: SessionClass,
    /// Its cgroup's name under OWN.
    cgroup: String,
    /// Its cgroup's `memory.max`, for the OOM line.
    memory_max: u64,
    /// Its uid, freed once it is reaped, in privileged mode.
    uid: Option<Lease>,
}

/// Owns one process: waits for it to exit, killing it if told to, then reaps it, frees its uid,
/// reads its cgroup's OOM count if it died of SIGKILL, removes its cgroup and reports the exit.
async fn watch(
    watched: Watched,
    mut child: Child,
    kill: oneshot::Receiver<()>,
    cgroups: Option<Cgroups>,
    exits: mpsc::UnboundedSender<Exit>,
) {
    let Watched {
        session,
        kind,
        pid,
        class,
        cgroup,
        memory_max,
        uid,
    } = watched;
    let status = tokio::select! {
        status = child.wait() => status,
        _ = kill => {
            // Not reaped yet: the pid is still this child's.
            let _ = child.start_kill();
            child.wait().await
        }
    };
    let (code, signal) = match &status {
        Ok(s) => (s.code(), s.signal()),
        Err(e) => {
            tracing::error!(session, pid, "waiting for the {}: {e}", describe(kind));
            (None, None)
        }
    };
    // Reaped: no live adapter has its uid now.
    drop(uid);
    if let Some(cgroups) = &cgroups {
        // Before the directory goes.
        let oom = signal == Some(nix::sys::signal::Signal::SIGKILL as i32)
            && cgroups.oom_kills(&cgroup).is_some_and(|n| n > 0);
        cgroups.remove(&cgroup);
        if oom {
            match kind {
                ProcessKind::Adapter => tracing::warn!(
                    session,
                    class = %class.name(),
                    memory_max,
                    "adapter killed by the OOM killer"
                ),
                _ => tracing::warn!(
                    session,
                    process = %kind.name(),
                    memory_max,
                    "display process killed by the OOM killer"
                ),
            }
        }
    }
    // SIGSYS: what seccomp's kill action looks like from outside.
    let seccomp = signal == Some(nix::sys::signal::Signal::SIGSYS as i32);
    match kind {
        ProcessKind::Adapter => {
            tracing::info!(session, ?code, ?signal, "adapter exited");
            if seccomp {
                tracing::warn!(session, pid, "adapter killed by seccomp");
            }
        }
        ProcessKind::Runner => {
            tracing::info!(run = session, ?code, ?signal, "runner exited");
            if seccomp {
                tracing::warn!(run = session, pid, "runner killed by seccomp");
            }
        }
        _ => {
            tracing::info!(session, process = %kind.name(), ?code, ?signal, "display process exited");
            if seccomp {
                tracing::warn!(
                    session,
                    process = %kind.name(),
                    pid,
                    "display process killed by seccomp"
                );
            }
        }
    }
    let _ = exits.send(Exit {
        session,
        code,
        signal,
        process: kind,
    });
}
