//! `salsa serve`: the supervisor.
//!
//! It holds the listening socket and starts its children, each in a process group of
//! its own, each with `--parent` set to it:
//! - **the keys process** (`salsa keys`), first: the only process that holds the SSH user
//!   CA. Its fd 3 is one end of a socketpair whose other end is the edge's fd 5; the supervisor
//!   keeps neither end, and reads nothing from either;
//! - **the edge** (`salsa edge`), which serves HTTPS, SWP, the API and MCP on the listener it
//!   inherits as fd 3, asks for adapters over the control channel on its fd 4, for certificates on
//!   its fd 5, and for its own connections out (its egress) on its fd 6;
//! - **the dialer** (`salsa dialer`), the only process that opens connections to targets and to
//!   what the edge reaches itself; its channel is its fd 3. Once it is ready, the supervisor sends
//!   it the other end of the edge's fd 6 in `ToDialer::Egress`, and keeps neither end;
//! - **one adapter per session** (`salsa adapter`), started when the edge sends `Spawn`; and for
//!   a desktop session (the `full` class), its `salsa frame` and `salsa encode`;
//! - **what else the edge asks for**: an agent run's runner (`salsa agent-run`), a desktop
//!   recording's replay (`salsa replay`), and an adapter that fetches what a host presents;
//! - **the GPU encode broker** (`salsa broker`), when the config has `[gpu]` ([`broker`]).
//!
//! **It parses nothing** from a network or a target: it reads only the edge's control messages
//! and the dialer's `Ready`, and never an adapter's output or the keys channel. Every channel is a socketpair it
//! creates itself, so its peers are known; it reaps its children itself, so a pid it signals
//! can't have been reused; and nothing in the process tree creates a named or abstract UNIX
//! socket.
//!
//! **An edge that dies is started again** (edge-restart survival): the supervisor keeps the
//! listener and the UDP socket, and the edge's ends of each session the edge asked it to keep
//! (`Keep`: a person's terminal, an agent's ssh session, an agent run's runner), with the edge's
//! record of it, which it reads nothing of. When the edge exits on its own, every process of a
//! session not kept is killed and reaped (replays and runners not kept among them), the keys
//! process is reaped, and another keys process and edge are started (`salsa edge --restarted`),
//! with a new control channel and a new egress for the dialer. Before that edge is ready, it is offered each kept session
//! (`Adopt`, then `Adopted`), and what it asks meanwhile is answered. Kept sessions wait up to
//! [`KEEP_FOR`] for an edge that starts; at most [`MAX_RESTARTS`] deaths within
//! [`RESTART_WINDOW`] are restarts, and the next stops everything.
//!
//! **SIGHUP moves the sessions to a new edge** (planned maintenance, make-before-break): a second
//! keys process and edge start beside the serving ones (`--restarted`, so they read the config file
//! and the web root afresh). Once that edge's start has come as far as adopting (`Adopting`), the
//! serving edge is told `HandOver`: it stops taking connections, lets the HTTP requests it has
//! finish, tells each viewer to move, and exits once the supervisor has its last `Keep`, within
//! [`HAND_OVER_LIMIT`]. Then the new edge
//! is offered each kept session, as after a death, and serves. A new edge that doesn't come
//! that far is killed, and the serving one serves on, its sessions untouched. A hand-over isn't a
//! death: it takes none of the restarts' budget.
//!
//! **Everything starts again when the resolver's files are replaced** (resolver-replaced). The
//! edge's and the dialer's Landlock rules hold the resolver's files they were made on
//! ([`salsa_sandbox::ResolverGrants`]); where `/etc/resolv.conf` is a plain file that a resolver
//! renames a new one over (NetworkManager, an older dhclient-script), they can't read the new
//! one, and every name lookup they make fails. Every [`RESOLVER_POLL`] the supervisor compares
//! what they were granted with what is there now; on a change (and no sooner than
//! [`RESOLVER_RESTART_MIN`] after the tree started) it stops everything as for SIGTERM, sessions
//! included, and starts the keys process, the edge, the dialer and the GPU broker again on the
//! same listener, without a second startup line. A signal that comes during that stop makes it a
//! stop for good.
//!
//! It runs a tokio current-thread runtime on its main thread, so its children's
//! `PR_SET_PDEATHSIG` fires only when it exits.

use std::ffi::{OsStr, OsString};
use std::net::SocketAddr;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{ExitCode, ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use command_fds::{CommandFdExt, FdMapping};
use nix::sys::signal::Signal;
use salsa_ipc::control::{Compartments, FromSupervisor, ProcessKind, SessionClass, ToSupervisor};
use salsa_ipc::dial::{FromDialer, ToDialer};
use salsa_ipc::{Channel, IpcError, IpcSocket};
use tokio::process::{Child, Command};
use tokio::time::Instant;

pub mod activation;
mod adapters;
pub mod broker;
pub mod cgroup;
pub mod log_file;
pub mod sandbox;

pub use adapters::{Adapters, Certificates, Dial, DisplayStarted, Exit, Started, Uids};

/// How long a child may take to send `Ready`.
pub const READY_TIMEOUT: Duration = Duration::from_secs(10);
/// `salsa serve` must exit within 2 s of SIGTERM. The limits inside it
/// nest, each from SIGTERM: an adapter's recorder gives its final segment 1 s
/// (`salsa_adapter::recorder::FINAL_WRITE`, and the adapter 0.2 s more); the edge gives
/// connections and the audit queue 1.4 s (`salsa_edge::SHUTDOWN_GRACE`), and its runtime 0.1 s;
/// the supervisor kills the edge at [`EDGE_GRACE`], gives up on what it hasn't reaped at
/// [`STOP_LIMIT`], and gives its runtime [`RUNTIME_GRACE`]. That leaves 0.2 s.
pub const STOP_BUDGET: Duration = Duration::from_secs(2);
/// How long shutdown waits for the edge before it kills it and everything left.
pub const EDGE_GRACE: Duration = Duration::from_millis(1600);
/// When a stop gives up on the processes it hasn't reaped, logs them, and exits without them,
/// from SIGTERM (or from the edge's own exit). A process with a thread inside a write to a disk
/// that doesn't answer (`fsync`, `fdatasync`) can't be reaped until the write returns, SIGKILL
/// or not; it dies once it does.
pub const STOP_LIMIT: Duration = Duration::from_millis(1700);
/// How long the runtime may take to end its tasks once the stop is over.
pub const RUNTIME_GRACE: Duration = Duration::from_millis(100);
/// How long the dialer may take to exit after SIGTERM, and the keys process after the edge.
const DIALER_GRACE: Duration = Duration::from_millis(100);
/// How long the edge may take to be reaped after the keys process exited cleanly: it does when
/// the edge's end of its channel closes, as the edge exits. Also how long a child that closed its
/// channel before it was ready may take to exit.
const EDGE_AFTER_KEYS: Duration = Duration::from_millis(500);
/// The listener's backlog.
const BACKLOG: u32 = 1024;
/// How often `--listen HOST:0` picks another port when the UDP port of the TCP port's number is
/// taken.
const PORT_TRIES: u32 = 16;

/// `salsa serve --webtransport`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebTransport {
    /// A UDP socket on the listener's address and port, which the edge serves QUIC on.
    On,
    /// No UDP socket.
    Off,
    /// `--dev` only: the socket is bound and offered, and the edge never reads it.
    Blackhole,
}

impl WebTransport {
    /// The value of the edge's `--webtransport`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
            Self::Blackhole => "blackhole",
        }
    }
}

/// What `salsa serve` passes on.
#[derive(Debug, Clone)]
pub struct ServeOptions {
    /// This executable, which the tree's profile lets run. Children are started through
    /// `/proc/self/exe`, which is the same file.
    pub program: PathBuf,
    pub listen: SocketAddr,
    /// Whether the edge serves plain HTTP (`--public-url http://localhost…`, on a loopback
    /// listener alone): the startup line then says `http://` and `ws://`.
    pub plain_http: bool,
    /// Whether to bind the UDP socket beside the listener. The edge gets `--webtransport MODE`
    /// after its other arguments: `off` when the socket couldn't be bound.
    pub webtransport: WebTransport,
    /// The edge's arguments after `--parent P`.
    pub edge_args: Vec<OsString>,
    /// The dialer's arguments after `--parent P --own ADDR`.
    pub dialer_args: Vec<OsString>,
    /// The keys process's arguments after `--parent P`.
    pub keys_args: Vec<OsString>,
    /// For the startup line.
    pub version: String,
    /// Each session class's cgroup limits: `[cgroups]`, which `salsa serve` read itself.
    pub classes: salsa_ipc::control::Classes,
    /// Privileged mode, when `salsa serve` runs as root with `[compartments]`.
    pub compartments: Option<Compartments>,
    /// `[gpu]`: the GPU encode broker to start.
    pub gpu: Option<salsa_ipc::control::GpuConfig>,
    /// What renews the edge's self-signed certificate while it serves.
    pub certificates: Option<adapters::Certificates>,
    /// `--log-max-mb`: the log's file, kept to its size.
    pub log: Option<log_file::Limit>,
}

/// The one line `salsa serve` prints on stdout, once it accepts connections. `webtransport` says
/// whether a UDP socket on `addr` is bound for it; `plain_http`, whether the
/// edge serves HTTP and WS on it rather than HTTPS and WSS. WebTransport is always `https`.
pub fn startup_line(
    addr: SocketAddr,
    webtransport: bool,
    plain_http: bool,
    version: &str,
) -> String {
    let s = if plain_http { "" } else { "s" };
    serde_json::json!({
        "event": "listening",
        "url": format!("http{s}://{addr}"),
        "swp": format!("ws{s}://{addr}/swp"),
        "webtransport": webtransport.then(|| format!("https://{addr}/swp")),
        "pid": std::process::id(),
        "version": version,
    })
    .to_string()
}

/// Runs the supervisor until SIGTERM or SIGINT, or until the edge, the dialer or the keys process
/// exits. Errors are logged and printed. It serves on the sockets `inherited` holds, when a
/// service manager passed them ([`activation`]), and binds `--listen` itself when none were.
pub fn serve(options: ServeOptions, inherited: activation::Inherited) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => return failed(&anyhow!("starting the runtime: {e}")),
    };
    let result = runtime.block_on(run(options, inherited));
    // Everything has been reaped, or given up on; don't wait for stray tasks.
    runtime.shutdown_timeout(RUNTIME_GRACE);
    match result {
        Ok(code) => code,
        Err(e) if e.downcast_ref::<NodeRemoved>().is_some() => {
            tracing::error!("{e:#}");
            eprintln!("salsa serve: {e:#}");
            ExitCode::from(salsa_ipc::EXIT_REMOVED)
        }
        Err(e) => failed(&e),
    }
}

/// The edge refused to start because an admin removed this node from its instance:
/// `salsa serve` exits [`salsa_ipc::EXIT_REMOVED`], as a node removed while
/// it runs does, so that a service manager can leave it stopped.
#[derive(Debug)]
struct NodeRemoved;

impl std::fmt::Display for NodeRemoved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "the edge refused to start: an admin removed this node from its instance; its log \
             above says why, and how to join again",
        )
    }
}

impl std::error::Error for NodeRemoved {}

fn failed(e: &anyhow::Error) -> ExitCode {
    tracing::error!("{e:#}");
    eprintln!("salsa serve: {e:#}");
    ExitCode::FAILURE
}

/// Why the supervisor is stopping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stopping {
    /// SIGTERM or SIGINT: a clean exit if the edge exits 0.
    Signal,
    /// The dialer or the keys process exited, or the control channel broke: exit 1.
    Failure,
    /// The resolver's files the edge and the dialer were granted were replaced
    /// (resolver-replaced): everything stops as for SIGTERM, and starts again.
    Resolver,
}

/// How [`supervise`] ended.
enum Ended {
    /// `salsa serve` exits with this.
    Exit(ExitCode),
    /// Everything stopped because the resolver's files were replaced: the tree starts again.
    Restart,
}

/// How often the supervisor compares what the edge and the dialer were granted of the resolver's
/// files with what is there now (resolver-replaced). A process whose grant no longer holds
/// `resolv.conf` fails every name lookup: this bounds how long that lasts, with the restart.
pub const RESOLVER_POLL: Duration = Duration::from_secs(2);
/// The least time between two starts of the tree for the resolver's files: a resolver that
/// replaces them again and again restarts Salsa at most this often.
pub const RESOLVER_RESTART_MIN: Duration = Duration::from_secs(10);

async fn run(options: ServeOptions, inherited: activation::Inherited) -> Result<ExitCode> {
    match &options.compartments {
        Some(c) => tracing::info!(
            user = %c.user,
            uid = c.uid,
            gid = c.gid,
            adapter_uids = %format!("{}-{}", c.adapter_uids.0, c.adapter_uids.1),
            "compartments enabled"
        ),
        // Unprivileged: every process shares this uid.
        None => tracing::info!(uid = nix::unistd::geteuid().as_raw(), "compartments off"),
    }
    // In privileged mode, the keys process, the edge and the dialer run as the account.
    let user = options.compartments.as_ref().map(|c| (c.uid, c.gid));
    let (listener, udp) = if inherited.is_empty() {
        bind_both(options.listen, options.webtransport)
            .with_context(|| format!("listening on {}", options.listen))?
    } else {
        passed(options.listen, options.webtransport, inherited).map_err(|e| anyhow!(e))?
    };
    let addr = listener.local_addr()?;
    // The edge serves WebTransport only on a socket it was given.
    let webtransport = match &udp {
        Some(_) => options.webtransport,
        None => WebTransport::Off,
    };
    let cgroups = setup_cgroups();
    // The tree's profile, while this is one thread and before any child starts;
    // in privileged mode it keeps CAP_SETUID, CAP_SETGID and CAP_KILL alone. Every
    // child is started through /proc/self/exe, which the profile lets run.
    let privileged = options.compartments.is_some();
    match sandbox::profile(&options.program, privileged).and_then(|p| p.apply()) {
        Ok(applied) => applied.log(None),
        Err(e) => bail!("the sandbox: {e}"),
    }
    if let Some(log) = options.log {
        log.start()?;
    }
    let program = PathBuf::from(sandbox::SELF_EXE);

    let parent = std::process::id().to_string();
    let mut keys_args: Vec<OsString> =
        vec!["keys".into(), "--parent".into(), parent.clone().into()];
    keys_args.extend(options.keys_args);
    let mut edge_args: Vec<OsString> =
        vec!["edge".into(), "--parent".into(), parent.clone().into()];
    edge_args.extend(options.edge_args);
    edge_args.extend(["--webtransport".into(), webtransport.as_str().into()]);
    let launcher = Launcher {
        program,
        keys_args,
        edge_args,
        user,
        listener,
        udp,
    };
    let mut dialer_args: Vec<OsString> = vec![
        "dialer".into(),
        "--parent".into(),
        parent.clone().into(),
        "--own".into(),
        addr.to_string().into(),
    ];
    dialer_args.extend(options.dialer_args);
    let tree = Tree {
        launcher: &launcher,
        parent,
        dialer_args,
        // glibc reads RESOLV_MULTI for /etc/hosts lookups: the dialer resolves CIMD hosts.
        resolv_multi: std::env::var("RESOLV_MULTI").ok(),
        gpu: options.gpu,
        certificates: options.certificates,
        classes: options.classes,
        adapter_uids: options.compartments.as_ref().map(|c| c.adapter_uids),
        cgroups,
    };

    let mut signals: Option<Signals> = None;
    let mut again = false;
    let outcome = loop {
        // What the edge and the dialer about to start are granted of the resolver's files: a
        // change restarts them (resolver-replaced).
        let resolver = salsa_sandbox::ResolverGrants::now();
        let Running {
            mut edge,
            mut keys,
            control,
            mut dialer,
            dialer_channel,
            mut adapters,
        } = tree.start().await?;
        if again {
            tracing::info!("the edge, the dialer and the keys process started again");
        }
        let signals = match &mut signals {
            Some(signals) => signals,
            None => {
                // SIGTERM and SIGINT stop it gracefully from the moment the startup line says it
                // serves.
                let installed = signals.insert(Signals::install());
                use std::io::Write;
                let mut stdout = std::io::stdout().lock();
                writeln!(
                    stdout,
                    "{}",
                    startup_line(
                        addr,
                        launcher.udp.is_some(),
                        options.plain_http,
                        &options.version
                    )
                )?;
                stdout.flush()?;
                tracing::info!(%addr, "listening");
                installed
            }
        };
        let restart = Restart {
            launcher: &launcher,
            dialer: &dialer_channel,
            resolver: &resolver,
        };
        let ended = supervise(
            control,
            &mut adapters,
            &mut edge,
            &mut dialer,
            &mut keys,
            signals,
            restart,
        )
        .await;
        match ended {
            Ended::Exit(code) => break code,
            Ended::Restart => {
                tracing::info!(
                    "everything stopped; starting the edge, the dialer and the keys process again"
                );
                again = true;
            }
        }
    };
    // The listener and the UDP socket stay open until here: an edge started in a dead one's place
    // serves them (edge-restart survival), and so does a tree started again.
    drop(launcher);
    Ok(outcome)
}

/// What starting the supervisor's tree takes besides the [`Launcher`]: the dialer's arguments,
/// the GPU broker's and the adapters' settings.
struct Tree<'a> {
    launcher: &'a Launcher,
    /// The supervisor's pid, every child's `--parent`.
    parent: String,
    /// `dialer --parent P --own ADDR` and the dialer's arguments.
    dialer_args: Vec<OsString>,
    resolv_multi: Option<String>,
    gpu: Option<salsa_ipc::control::GpuConfig>,
    certificates: Option<adapters::Certificates>,
    classes: salsa_ipc::control::Classes,
    adapter_uids: Option<(u32, u32)>,
    cgroups: Option<cgroup::Cgroups>,
}

/// The tree, started: the edge and its keys process, the dialer, and the adapters' table, with
/// the GPU broker if `[gpu]` asks for one.
struct Running {
    edge: Child,
    keys: Child,
    control: Arc<IpcSocket>,
    dialer: Child,
    dialer_channel: Arc<IpcSocket>,
    adapters: Adapters,
}

impl Tree<'_> {
    /// Starts the keys process and the edge, then the dialer, and sends the dialer the edge's
    /// egress; then the GPU broker, settled, ready or not. On an error, whatever started is killed
    /// and reaped.
    async fn start(&self) -> Result<Running> {
        let program = &self.launcher.program;
        let user = self.launcher.user;
        let EdgeProcs {
            mut edge,
            mut keys,
            control,
            egress: egress_dialer_end,
        } = self.launcher.start(Until::Ready).await?;

        let (dialer_ours, dialer_theirs) = salsa_ipc::raw_pair()?;
        let dialer_channel = Arc::new(IpcSocket::from_owned(dialer_ours)?);
        let dialer_env: Vec<(&str, &str)> = self
            .resolv_multi
            .as_deref()
            .map(|value| ("RESOLV_MULTI", value))
            .into_iter()
            .collect();
        let mut dialer = match start(
            program,
            &self.dialer_args,
            &dialer_env,
            Stdio::inherit(),
            vec![(dialer_theirs, 3)],
            user,
        ) {
            Ok(dialer) => dialer,
            Err(e) => {
                kill_and_reap(&mut edge).await;
                kill_and_reap(&mut keys).await;
                return Err(e.context("starting the dialer"));
            }
        };
        if let Err(e) = ready(&mut dialer, "the dialer", async {
            dialer_channel.hello(Channel::Dialer).await?;
            match dialer_channel.recv::<FromDialer>().await? {
                Some(FromDialer::Ready) => {}
                None => return Err(IpcError::Closed.into()),
            }
            dialer_channel
                .send_fds(&ToDialer::Egress, &[egress_dialer_end.as_fd()])
                .await?;
            Ok(())
        })
        .await
        {
            kill_and_reap(&mut dialer).await;
            kill_and_reap(&mut edge).await;
            kill_and_reap(&mut keys).await;
            return Err(e);
        }
        // The dialer holds its end now.
        drop(egress_dialer_end);

        // The GPU encode broker beside the dialer, settled, ready or not,
        // before the startup line. In privileged mode it runs as the account, as the dialer does.
        let broker = match &self.gpu {
            Some(gpu) => {
                broker::start(
                    program,
                    &self.parent,
                    gpu,
                    user,
                    self.cgroups.clone(),
                    self.classes.broker,
                )
                .await
            }
            None => None,
        };
        let mut adapters = Adapters::new(program.clone())
            .with_dialer(dialer_channel.clone())
            .with_cgroups(self.cgroups.clone())
            .with_classes(self.classes)
            .with_broker(broker)
            .with_certificates(self.certificates.clone());
        // A broker that exits is started again, as it was started.
        if let Some(gpu) = &self.gpu {
            adapters = adapters.with_broker_again(broker::again(
                program.clone(),
                self.parent.clone(),
                gpu.clone(),
                user,
                self.cgroups.clone(),
                self.classes.broker,
            ));
        }
        if let Some((first, last)) = self.adapter_uids {
            adapters = adapters.with_uids(Uids::new(first, last));
        }
        Ok(Running {
            edge,
            keys,
            control,
            dialer,
            dialer_channel,
            adapters,
        })
    }
}

/// What starting an edge takes: the first time, and in a dead edge's place (edge-restart
/// survival). The listener and the UDP socket are the supervisor's, and every edge serves them.
struct Launcher {
    program: PathBuf,
    /// `keys --parent P` and the keys process's arguments.
    keys_args: Vec<OsString>,
    /// `edge --parent P`, the edge's arguments, and `--webtransport MODE`.
    edge_args: Vec<OsString>,
    user: Option<(u32, u32)>,
    listener: std::net::TcpListener,
    udp: Option<std::net::UdpSocket>,
}

/// A running edge, its keys process, its control channel, and the dialer's end of its egress,
/// which the dialer is to be sent.
struct EdgeProcs {
    edge: Child,
    keys: Child,
    control: Arc<IpcSocket>,
    egress: OwnedFd,
}

/// What starting an edge waits for on its control channel, after the hellos.
enum Until<'a> {
    /// `Ready`: the first edge.
    Ready,
    /// Offers it every session kept, then its `Ready`: an edge in a dead one's place.
    Adopted(&'a mut Adapters),
    /// `Adopting`: a second edge beside a serving one (planned maintenance), which is offered
    /// the sessions once the serving one has handed them over ([`EdgeProcs::take_over`]).
    Adopting,
}

impl Launcher {
    /// Starts the keys process, then the edge, and waits for it (`until`). An edge that is to
    /// adopt sessions is started `--restarted`, and what it asks meanwhile is answered. On an
    /// error, whatever started is killed and reaped.
    async fn start(&self, until: Until<'_>) -> Result<EdgeProcs> {
        let restarted = !matches!(until, Until::Ready);
        // The keys process first: the edge asks it for the user CA before it is ready.
        let (keys_end, edge_keys_end) = salsa_ipc::raw_pair()?;
        let mut keys = start(
            &self.program,
            &self.keys_args,
            &[],
            Stdio::inherit(),
            vec![(keys_end, 3)],
            self.user,
        )
        .context("starting the keys process")?;
        let (control_ours, control_theirs) = salsa_ipc::raw_pair()?;
        // The egress: the edge's fd 6, and the dialer's end once it is ready.
        let (egress_dialer_end, egress_edge_end) = salsa_ipc::raw_pair()?;
        let mut edge_fds = vec![
            (OwnedFd::from(self.listener.try_clone()?), 3),
            (control_theirs, 4),
            (edge_keys_end, 5),
            (egress_edge_end, 6),
        ];
        // The UDP socket is the edge's alone: its fd 7.
        if let Some(udp) = &self.udp {
            edge_fds.push((OwnedFd::from(udp.try_clone()?), 7));
        }
        let mut edge_args = self.edge_args.clone();
        if restarted {
            edge_args.push("--restarted".into());
        }
        let edge = match start(
            &self.program,
            &edge_args,
            &[],
            Stdio::inherit(),
            edge_fds,
            self.user,
        ) {
            Ok(edge) => edge,
            Err(e) => {
                kill_and_reap(&mut keys).await;
                return Err(e.context("starting the edge"));
            }
        };
        let procs = EdgeProcs {
            edge,
            keys,
            control: Arc::new(IpcSocket::from_owned(control_ours)?),
            egress: egress_dialer_end,
        };
        procs
            .settle("the edge", |control| async move {
                control.hello(Channel::Control).await?;
                match until {
                    Until::Ready => match control.recv::<ToSupervisor>().await? {
                        Some(ToSupervisor::Ready) => Ok(()),
                        Some(other) => Err(anyhow!("expected Ready, got {other:?}")),
                        None => Err(IpcError::Closed.into()),
                    },
                    Until::Adopted(adapters) => adopted(&control, adapters).await,
                    Until::Adopting => match control.recv::<ToSupervisor>().await? {
                        Some(ToSupervisor::Adopting) => Ok(()),
                        Some(other) => Err(anyhow!("expected Adopting, got {other:?}")),
                        None => Err(IpcError::Closed.into()),
                    },
                }
            })
            .await
    }
}

impl EdgeProcs {
    /// Waits for `handshake` on the edge's control channel, or the edge's exit (`what` names it),
    /// or its keys process's, within [`READY_TIMEOUT`]. On an error both are killed and reaped.
    async fn settle<F, Fut>(mut self, what: &str, handshake: F) -> Result<Self>
    where
        F: FnOnce(Arc<IpcSocket>) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        let edge_ready = ready(&mut self.edge, what, handshake(self.control.clone()));
        let edge_ready = tokio::select! {
            ready = edge_ready => Ok(ready),
            status = self.keys.wait() => Err(status.ok()),
        };
        let edge_ready = match edge_ready {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(e),
            // The keys process exits cleanly when the edge's end of its channel closes: an edge that
            // refused to start exits too, and its exit, whose reason it logged, is the one to name.
            Err(keys_status) => Err(match exited(&mut self.edge, what).await {
                Some(e) => e,
                None => anyhow!(
                    "the keys process exited before {what} was ready ({})",
                    describe(keys_status)
                ),
            }),
        };
        if let Err(e) = edge_ready {
            kill_and_reap(&mut self.edge).await;
            kill_and_reap(&mut self.keys).await;
            return Err(e);
        }
        Ok(self)
    }

    /// Planned maintenance: once the edge that served has handed over and exited, this one, which
    /// waits to adopt (`Adopting`), is offered every session kept and becomes the edge.
    async fn take_over(self, adapters: &mut Adapters) -> Result<Self> {
        self.settle("the new edge", |control| async move {
            adopted(&control, adapters).await
        })
        .await
    }
}

/// Offers a restarted edge every session kept, then waits for its `Ready`, answering what it
/// asks meanwhile (its `Kill`s of sessions it doesn't take on, its `Keep`s).
async fn adopted(control: &IpcSocket, adapters: &mut Adapters) -> Result<()> {
    type Offer = (String, ProcessKind, u32, Vec<u8>, Vec<OwnedFd>);
    let kept: Vec<Offer> = adapters
        .kept()
        .into_iter()
        .map(|(session, pid, kept)| {
            let fds = kept
                .fds
                .iter()
                .map(OwnedFd::try_clone)
                .collect::<std::io::Result<_>>()?;
            Ok((
                session.to_owned(),
                kept.process,
                pid,
                kept.record.clone(),
                fds,
            ))
        })
        .collect::<std::io::Result<_>>()?;
    tracing::info!(
        sessions = kept.len(),
        "offering the kept sessions to the new edge"
    );
    for (session, process, pid, record, fds) in kept {
        let adopt = FromSupervisor::Adopt {
            session,
            process,
            pid,
            record,
        };
        let fds: Vec<_> = fds.iter().map(AsFd::as_fd).collect();
        control.send_fds(&adopt, &fds).await?;
    }
    control.send(&FromSupervisor::Adopted).await?;
    loop {
        match control.recv_fds::<ToSupervisor>().await? {
            Some((ToSupervisor::Ready, _)) => return Ok(()),
            Some((request, fds)) => handle(control, adapters, request, fds).await?,
            None => return Err(IpcError::Closed.into()),
        }
    }
}

/// What a restart takes besides the [`Launcher`]: the dialer's channel, which the new edge's
/// egress is sent on; and what the tree's edge and dialer were granted of the resolver's files,
/// whose change restarts everything (resolver-replaced).
struct Restart<'a> {
    launcher: &'a Launcher,
    dialer: &'a IpcSocket,
    resolver: &'a salsa_sandbox::ResolverGrants,
}

/// How long the sessions kept outlive their edge while no other is ready (edge-restart
/// survival): their adapters keep their target legs this long at least.
pub const KEEP_FOR: Duration = Duration::from_secs(60);
/// The first wait before another start of an edge that failed to start, doubled after each
/// failure up to [`RESTART_BACKOFF_MAX`].
const RESTART_BACKOFF: Duration = Duration::from_millis(250);
const RESTART_BACKOFF_MAX: Duration = Duration::from_secs(5);
/// At most this many edges are started in a dead one's place within [`RESTART_WINDOW`]; past
/// that, an edge's death stops `salsa serve`.
pub const MAX_RESTARTS: usize = 5;
pub const RESTART_WINDOW: Duration = Duration::from_secs(600);

/// When the edge last died: the restarts' budget.
#[derive(Default)]
struct Restarts(std::collections::VecDeque<Instant>);

impl Restarts {
    /// Whether another restart fits the budget at `now`; if it does, it is counted.
    fn allow(&mut self, now: Instant) -> bool {
        while self
            .0
            .front()
            .is_some_and(|t| now.duration_since(*t) >= RESTART_WINDOW)
        {
            self.0.pop_front();
        }
        if self.0.len() >= MAX_RESTARTS {
            return false;
        }
        self.0.push_back(now);
        true
    }
}

/// How a restart ended.
enum Restarted {
    /// Another edge is ready, and has adopted what it would of the kept sessions.
    Started(Box<EdgeProcs>),
    /// SIGTERM or SIGINT came first.
    Signal,
    /// No edge was ready within [`KEEP_FOR`] of the death.
    Failed,
}

/// Starts an edge in place of the one that died at `died`: the old keys process is reaped, every
/// process of a session not kept is killed and reaped, and edges are started (with a backoff)
/// until one is ready, or [`KEEP_FOR`] has passed. The dialer is then sent its egress.
async fn restart_edge(
    restart: &Restart<'_>,
    adapters: &mut Adapters,
    keys: &mut Child,
    died: Instant,
    signals: &mut Signals,
) -> Restarted {
    let work = async {
        gone(keys, adapters).await;
        let mut backoff = RESTART_BACKOFF;
        loop {
            match restart.launcher.start(Until::Adopted(&mut *adapters)).await {
                Ok(mut procs) => {
                    if let Err(e) = egress_to(restart.dialer, &mut procs).await {
                        tracing::error!("{e:#}");
                        return Restarted::Failed;
                    }
                    tracing::info!(
                        kept = adapters.kept().len(),
                        "another edge is ready in the dead one's place"
                    );
                    return Restarted::Started(Box::new(procs));
                }
                Err(e) => {
                    tracing::error!("starting another edge: {e:#}");
                    if Instant::now() + backoff >= died + KEEP_FOR {
                        return Restarted::Failed;
                    }
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(RESTART_BACKOFF_MAX);
                }
            }
        }
    };
    tokio::select! {
        restarted = work => restarted,
        _ = signals.term.recv() => {
            tracing::info!("SIGTERM received");
            Restarted::Signal
        }
        _ = signals.int.recv() => {
            tracing::info!("SIGINT received");
            Restarted::Signal
        }
    }
}

/// What an edge that exited leaves: its keys process, reaped once it exits (it does once the
/// edge's end of its channel closes), and every process of a session it didn't keep.
async fn gone(keys: &mut Child, adapters: &mut Adapters) {
    let _ = tokio::time::timeout(EDGE_AFTER_KEYS, keys.wait()).await;
    kill_and_reap(keys).await;
    adapters.end_unkept(Instant::now() + STOP_LIMIT).await;
}

/// Sends the dialer the new edge's egress; on an error, the edge and its keys process are killed
/// and reaped.
async fn egress_to(dialer: &IpcSocket, procs: &mut EdgeProcs) -> Result<()> {
    let sent = dialer
        .send_fds(&ToDialer::Egress, &[procs.egress.as_fd()])
        .await;
    if let Err(e) = sent {
        kill_and_reap(&mut procs.edge).await;
        kill_and_reap(&mut procs.keys).await;
        bail!("sending the dialer the new edge's egress: {e}");
    }
    Ok(())
}

/// How long the serving edge has to hand over once told to (planned maintenance), before it is
/// killed: what it kept is adopted either way. Past its own graces (1 s for its HTTP requests,
/// 0.5 s each for its viewers' moves and the last `Sync`), and well within the new edge's own
/// wait for the sessions it adopts (`salsa_edge`'s `ADOPT_TIMEOUT`, 5 s).
pub const HAND_OVER_LIMIT: Duration = Duration::from_secs(3);

/// A new edge starting beside the serving one (planned maintenance).
type Successor<'a> = std::pin::Pin<Box<dyn Future<Output = Result<EdgeProcs>> + 'a>>;

/// `successor`'s start, once it ends; never without one.
async fn started(successor: &mut Option<Successor<'_>>) -> Result<EdgeProcs> {
    match successor {
        Some(start) => start.await,
        None => std::future::pending().await,
    }
}

/// Planned maintenance, once the edge that served has handed over and exited: what it leaves is
/// tidied as a dead edge's, and `new`, which waits to adopt, is offered every session kept and
/// sent the dialer's egress.
async fn take_over(
    restart: &Restart<'_>,
    adapters: &mut Adapters,
    keys: &mut Child,
    new: EdgeProcs,
) -> Result<EdgeProcs> {
    gone(keys, adapters).await;
    let mut procs = new.take_over(adapters).await?;
    egress_to(restart.dialer, &mut procs).await?;
    Ok(procs)
}

/// Binds the listener, with a backlog for bursts of connections.
fn bind(addr: SocketAddr) -> std::io::Result<std::net::TcpListener> {
    let socket = if addr.is_ipv4() {
        tokio::net::TcpSocket::new_v4()?
    } else {
        tokio::net::TcpSocket::new_v6()?
    };
    socket.set_reuseaddr(true)?;
    socket.bind(addr)?;
    let listener = socket.listen(BACKLOG)?.into_std()?;
    Ok(listener)
}

/// Binds the listener, and with `webtransport` a UDP socket on its address and port number:
/// the page derives the WebTransport URL from its own origin.
/// - With port 0 the kernel picks the TCP port, and the UDP port of that number may be taken:
///   then both are closed and bound again, up to [`PORT_TRIES`] times.
/// - With a port named, a UDP port that is taken doesn't stop the server: it serves without
///   WebTransport, and warns.
fn bind_both(
    addr: SocketAddr,
    webtransport: WebTransport,
) -> std::io::Result<(std::net::TcpListener, Option<std::net::UdpSocket>)> {
    if webtransport == WebTransport::Off {
        return Ok((bind(addr)?, None));
    }
    let mut tries = 0;
    loop {
        tries += 1;
        let listener = bind(addr)?;
        let bound = listener.local_addr()?;
        match std::net::UdpSocket::bind(bound) {
            Ok(udp) => return Ok((listener, Some(udp))),
            Err(e) if addr.port() == 0 && tries < PORT_TRIES => {
                tracing::debug!(addr = %bound, error = %e, "the UDP port is taken; picking another");
            }
            Err(e) if addr.port() == 0 => return Err(e),
            Err(e) => {
                tracing::warn!(error = %e, "WebTransport is off: UDP {bound} can't be bound");
                return Ok((listener, None));
            }
        }
    }
}

/// The sockets a service manager passed ([`activation`]), as [`bind_both`] binds them: the
/// listener on `addr`, and with `webtransport` the UDP socket on its address, bound here when
/// none was passed (a UDP port that is taken turns WebTransport off, with a warning).
fn passed(
    addr: SocketAddr,
    webtransport: WebTransport,
    inherited: activation::Inherited,
) -> Result<(std::net::TcpListener, Option<std::net::UdpSocket>), String> {
    let udp = webtransport != WebTransport::Off;
    let (listener, socket) = inherited.take(addr, udp)?;
    tracing::info!(%addr, udp = socket.is_some(), "serving on the sockets passed in LISTEN_FDS");
    if !udp || socket.is_some() {
        return Ok((listener, socket));
    }
    match std::net::UdpSocket::bind(addr) {
        Ok(socket) => Ok((listener, Some(socket))),
        Err(e) => {
            tracing::warn!(error = %e, "WebTransport is off: UDP {addr} can't be bound");
            Ok((listener, None))
        }
    }
}

/// Delegated cgroups, or a warning.
fn setup_cgroups() -> Option<cgroup::Cgroups> {
    let own = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    match cgroup::Cgroups::setup(Path::new(cgroup::ROOT), &own, std::process::id()) {
        Ok(cgroups) => {
            tracing::info!(
                dir = %cgroups.dir().display(),
                cpu = cgroups.cpu(),
                "cgroups enabled"
            );
            Some(cgroups)
        }
        Err(reason) => {
            tracing::warn!(%reason, "cgroups unavailable");
            None
        }
    }
}

/// The glibc tunables every child gets: malloc's arenas without transparent huge pages.
pub const MALLOC_TUNABLES: &str = "glibc.malloc.hugetlb=0";

/// The `GLIBC_TUNABLES` `salsa serve` runs with, given those it was started with (`current`):
/// those with [`MALLOC_TUNABLES`] added, or `None` when they already set malloc's hugetlb (this
/// process is the re-executed one, or the person chose a value, which stands).
///
/// glibc reads its tunables only as a process starts, and some builds (nixpkgs' glibc 2.44) back
/// malloc's main heap with transparent huge pages unless told not to, from its first allocation,
/// before `main`. So `salsa serve` executes itself again with the tunable, first thing: its
/// children get it from [`start`]; without it, its own heap was a 2 MiB huge page in about a third
/// of its starts (`00.perf`'s `idle_pss` 43 MB of 40).
pub fn serve_tunables(current: Option<&OsStr>) -> Option<OsString> {
    let current = current.unwrap_or_default();
    let set = current
        .as_encoded_bytes()
        .split(|b| *b == b':')
        .any(|t| t.starts_with(b"glibc.malloc.hugetlb="));
    if set {
        return None;
    }
    let mut tunables = current.to_owned();
    if !tunables.is_empty() {
        tunables.push(":");
    }
    tunables.push(MALLOC_TUNABLES);
    Some(tunables)
}

/// Starts a child: `salsa ARGS`, in a process group of its own, with a cleared environment
/// (`RUST_LOG` passes, and [`MALLOC_TUNABLES`] is set) plus `env`, stdin and stdout `/dev/null`, `stderr`, and `fds` at their
/// numbers. With `ids`, it runs as that uid and gid, with no supplementary groups (std calls
/// `setgroups(0)` for a root parent).
pub(crate) fn start(
    program: &Path,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    env: &[(&str, &str)],
    stderr: Stdio,
    fds: Vec<(OwnedFd, i32)>,
    ids: Option<(u32, u32)>,
) -> Result<Child> {
    let mut command = Command::new(program);
    if let Some((uid, gid)) = ids {
        command.uid(uid).gid(gid);
    }
    command
        .arg0("salsa")
        .args(args)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .process_group(0)
        .kill_on_drop(true);
    if let Some(filter) = std::env::var_os("RUST_LOG") {
        command.env("RUST_LOG", filter);
    }
    // glibc backs each thread's malloc arena with a 2 MiB transparent huge page where the system
    // allows them on request: a mostly idle process would hold 2 MiB per thread it ever ran.
    command.env("GLIBC_TUNABLES", MALLOC_TUNABLES);
    command.envs(env.iter().copied());
    command.fd_mappings(
        fds.into_iter()
            .map(|(parent_fd, child_fd)| FdMapping {
                parent_fd,
                child_fd,
            })
            .collect(),
    )?;
    let child = command.spawn()?;
    // Dropping the command closes our copies of what we handed over.
    drop(command);
    Ok(child)
}

/// Waits for a child's `Ready` (`handshake`), or its exit, or [`READY_TIMEOUT`].
async fn ready(
    child: &mut Child,
    what: &str,
    handshake: impl Future<Output = Result<()>>,
) -> Result<()> {
    let done = tokio::select! {
        done = tokio::time::timeout(READY_TIMEOUT, handshake) => done,
        status = child.wait() => {
            let status = status.ok();
            if removed(status) {
                return Err(NodeRemoved.into());
            }
            bail!("{what} exited before it was ready ({})", describe(status))
        }
    };
    match done {
        Ok(Ok(())) => Ok(()),
        // A child that refuses to start closes its channel as it exits: name the exit, whose
        // reason it logged, rather than the closed channel.
        Ok(Err(e)) => Err(match exited(child, what).await {
            Some(exit) => exit,
            None => e.context(format!("{what}'s channel")),
        }),
        Err(_) => bail!("{what} wasn't ready within {READY_TIMEOUT:?}"),
    }
}

/// `WHAT exited before it was ready (status N)`, when `child` exits within [`EDGE_AFTER_KEYS`].
async fn exited(child: &mut Child, what: &str) -> Option<anyhow::Error> {
    let status = tokio::time::timeout(EDGE_AFTER_KEYS, child.wait())
        .await
        .ok()?;
    if removed(status.as_ref().ok().copied()) {
        return Some(NodeRemoved.into());
    }
    Some(anyhow!(
        "{what} exited before it was ready ({}); its log above says why",
        describe(status.ok())
    ))
}

/// Answers one request from the edge. An error is the control channel's.
async fn handle(
    control: &IpcSocket,
    adapters: &mut Adapters,
    request: ToSupervisor,
    fds: Vec<OwnedFd>,
) -> Result<(), IpcError> {
    match request {
        ToSupervisor::Ready => tracing::debug!("the edge is ready"),
        ToSupervisor::Spawn {
            session,
            target,
            owner,
            recording,
            class,
            gpu,
        } => {
            let dial = Dial::Target {
                name: &target,
                owner: &owner,
            };
            let started = adapters
                .spawn(
                    &session,
                    dial,
                    fds.into_iter().next().filter(|_| recording),
                    class,
                    gpu,
                )
                .await;
            spawned(control, session, &target, started).await?;
        }
        ToSupervisor::SpawnFetch {
            session,
            host,
            port,
        } => {
            let dial = Dial::Address { host: &host, port };
            let started = adapters
                .spawn(&session, dial, None, SessionClass::Terminal, false)
                .await;
            spawned(control, session, &format!("{host}:{port}"), started).await?;
        }
        ToSupervisor::Kill { session } => adapters.kill(&session),
        ToSupervisor::Keep {
            session,
            process,
            record,
        } => {
            if let Err(why) = adapters.keep(&session, process, record, fds) {
                tracing::warn!(session, %why, "not keeping a session for the next edge");
            }
        }
        ToSupervisor::KillDisplay { session } => adapters.kill_display(&session),
        ToSupervisor::Sync => control.send(&FromSupervisor::Synced).await?,
        // An edge in a dead one's place is offered the kept sessions without waiting for it.
        ToSupervisor::Adopting => tracing::debug!("the edge waits for the sessions it adopts"),
        ToSupervisor::Gpu => {
            let state = adapters.broker().and_then(broker::Broker::state);
            control.send(&FromSupervisor::Gpu(state)).await?;
        }
        ToSupervisor::RenewCertificate { sha256 } => {
            let files = adapters.renew_certificate(&sha256);
            if let Err(why) = &files {
                tracing::error!(%why, "renewing the self-signed certificate failed");
            }
            control.send(&FromSupervisor::Certificate(files)).await?;
        }
        ToSupervisor::SpawnDisplay { session, gpu } => {
            match adapters.spawn_display(&session, gpu).await {
                Ok(started) => {
                    let ends = [started.fds[0].as_fd(), started.fds[1].as_fd()];
                    let spawned = FromSupervisor::DisplaySpawned {
                        session,
                        display: started.pids,
                    };
                    control.send_fds(&spawned, &ends).await?;
                }
                Err(message) => {
                    tracing::info!(session, %message, "display spawn failed");
                    control
                        .send(&FromSupervisor::SpawnFailed { session, message })
                        .await?;
                }
            }
        }
        ToSupervisor::SpawnRunner { run } => match adapters.spawn_runner(&run).await {
            Ok((pid, edge)) => {
                control
                    .send_fds(&FromSupervisor::RunnerSpawned { run, pid }, &[edge.as_fd()])
                    .await?;
            }
            Err(message) => {
                tracing::info!(run, %message, "runner spawn failed");
                control
                    .send(&FromSupervisor::SpawnFailed {
                        session: run,
                        message,
                    })
                    .await?;
            }
        },
        ToSupervisor::SpawnReplay { recording } => match adapters.spawn_replay(&recording).await {
            Ok((pid, edge)) => {
                control
                    .send_fds(
                        &FromSupervisor::ReplaySpawned { recording, pid },
                        &[edge.as_fd()],
                    )
                    .await?;
            }
            Err(message) => {
                tracing::info!(recording, %message, "replay spawn failed");
                control
                    .send(&FromSupervisor::SpawnFailed {
                        session: recording,
                        message,
                    })
                    .await?;
            }
        },
    }
    Ok(())
}

/// Answers a `Spawn` or a `SpawnFetch`: `Spawned` with the adapter's fds (and a desktop's
/// display processes'), or `SpawnFailed`.
async fn spawned(
    control: &IpcSocket,
    session: String,
    target: &str,
    started: Result<Started, String>,
) -> Result<(), IpcError> {
    match started {
        Ok(Started { pid, fds, display }) => {
            let spawned = FromSupervisor::Spawned {
                session,
                pid,
                display: display.as_ref().map(|d| d.pids),
            };
            let mut ends = vec![fds[0].as_fd(), fds[1].as_fd()];
            if let Some(d) = &display {
                ends.extend([d.fds[0].as_fd(), d.fds[1].as_fd()]);
            }
            control.send_fds(&spawned, &ends).await?;
            // Our copies close here: the edge holds them now.
            drop(fds);
            drop(display);
        }
        Err(message) => {
            tracing::info!(session, target, %message, "spawn failed");
            control
                .send(&FromSupervisor::SpawnFailed { session, message })
                .await?;
        }
    }
    Ok(())
}

async fn send_exit(control: &IpcSocket, exit: Exit) -> Result<(), IpcError> {
    control
        .send(&FromSupervisor::Exited {
            session: exit.session,
            code: exit.code,
            signal: exit.signal,
            process: exit.process,
        })
        .await
}

/// Serves an edge's control channel until it closes, then kills and reaps every adapter it
/// started. This is the supervisor without its own children: for running an edge in-process,
/// as the edge's tests do.
pub async fn serve_control(control: IpcSocket, mut adapters: Adapters) {
    let control = Arc::new(control);
    if let Err(e) = control.hello(Channel::Control).await {
        tracing::warn!("the control channel's hello: {e}");
        return;
    }
    let mut requests = control.clone().spawn_reader::<ToSupervisor>();
    loop {
        tokio::select! {
            request = requests.recv() => match request {
                Some(Ok((request, fds))) => {
                    if handle(&control, &mut adapters, request, fds).await.is_err() {
                        break;
                    }
                }
                Some(Err(e)) => {
                    tracing::warn!("the control channel broke: {e}");
                    break;
                }
                None => break,
            },
            exit = adapters.exited() => {
                if send_exit(&control, exit).await.is_err() {
                    break;
                }
            }
        }
    }
    adapters.reap_all().await;
}

/// A supervisor in this process, for an edge that runs in-process: [`serve_control`] on a new
/// socket pair, in a task of its own. Returns the edge's end.
pub fn in_process(adapters: Adapters) -> std::io::Result<IpcSocket> {
    let (edge, ours) = IpcSocket::pair()?;
    let ours = IpcSocket::from_owned(ours)?;
    tokio::spawn(serve_control(ours, adapters));
    Ok(edge)
}

/// SIGTERM's, SIGINT's and SIGHUP's handlers: once installed, none kills the process.
struct Signals {
    term: tokio::signal::unix::Signal,
    int: tokio::signal::unix::Signal,
    hup: tokio::signal::unix::Signal,
}

impl Signals {
    fn install() -> Self {
        use tokio::signal::unix::{SignalKind, signal};
        Self {
            term: signal(SignalKind::terminate()).expect("installing a SIGTERM handler"),
            int: signal(SignalKind::interrupt()).expect("installing a SIGINT handler"),
            hup: signal(SignalKind::hangup()).expect("installing a SIGHUP handler"),
        }
    }
}

/// The supervisor's loop, once its children are ready: the edge's requests, adapter exits,
/// signals, and the edge's, the dialer's and the keys process's own exits. Then it stops
/// everything: the keys process after the edge.
async fn supervise(
    mut control: Arc<IpcSocket>,
    adapters: &mut Adapters,
    edge: &mut Child,
    dialer: &mut Child,
    keys: &mut Child,
    signals: &mut Signals,
    restart: Restart<'_>,
) -> Ended {
    let launcher = restart.launcher;
    // Planned maintenance: a new edge starting beside the serving one; then, once it waits to
    // adopt, that edge, while the serving one hands over (since when).
    let mut successor: Option<Successor<'_>> = None;
    let mut handing_over: Option<(EdgeProcs, Instant)> = None;
    let started_at = Instant::now();
    let mut resolver_poll = tokio::time::interval_at(started_at + RESOLVER_POLL, RESOLVER_POLL);
    resolver_poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Why it is stopping, and since when.
    let mut stopping: Option<(Stopping, Instant)> = None;
    let mut dialer_exited = false;
    let mut keys_exited = false;
    let mut restarts = Restarts::default();
    let edge_status = 'edge: loop {
        let mut requests = control.clone().spawn_reader::<ToSupervisor>();
        let mut requests_open = true;
        let edge_status = loop {
            let deadline = stopping.map(|(_, since)| since + EDGE_GRACE);
            // Stopping: no edge comes next.
            if stopping.is_some() {
                adapters.release_kept();
            }
            tokio::select! {
                request = requests.recv(), if requests_open => {
                    let broke = match request {
                        Some(Ok((request, fds))) => handle(&control, adapters, request, fds)
                            .await
                            .err()
                            .map(|e| e.to_string()),
                        Some(Err(e)) => Some(e.to_string()),
                        // The edge closed it: it is exiting.
                        None => {
                            requests_open = false;
                            None
                        }
                    };
                    if let Some(e) = broke {
                        tracing::error!("the control channel broke: {e}");
                        requests_open = false;
                        // An edge that dies with data in flight resets the channel, which can be seen
                        // before its exit is: then its exit is the one to report, as after the keys
                        // process's (`51.kill9.tree` saw only the reset).
                        if let Ok(edge_status) = tokio::time::timeout_at(edge_until(stopping), edge.wait()).await {
                            break edge_status.ok();
                        }
                        stop(Stopping::Failure, edge, &mut stopping);
                    }
                }
                exit = adapters.exited() => {
                    if requests_open && send_exit(&control, exit).await.is_err() {
                        requests_open = false;
                    }
                }
                _ = signals.term.recv() => {
                    tracing::info!("SIGTERM received");
                    stop(Stopping::Signal, edge, &mut stopping);
                }
                _ = signals.int.recv() => {
                    tracing::info!("SIGINT received");
                    stop(Stopping::Signal, edge, &mut stopping);
                }
                _ = signals.hup.recv() => {
                    if stopping.is_some() || successor.is_some() || handing_over.is_some() {
                        tracing::info!("SIGHUP received while a new edge starts or the server stops: no other");
                    } else {
                        tracing::info!("SIGHUP received: starting a new edge, to move the sessions to");
                        successor = Some(Box::pin(launcher.start(Until::Adopting)));
                    }
                }
                new = started(&mut successor) => {
                    successor = None;
                    match new {
                        Ok(mut new) => {
                            if stopping.is_none()
                                && requests_open
                                && control.send(&FromSupervisor::HandOver).await.is_ok()
                            {
                                tracing::info!("the new edge waits for the sessions: the serving edge hands them over");
                                handing_over = Some((new, Instant::now()));
                            } else {
                                kill_and_reap(&mut new.edge).await;
                                kill_and_reap(&mut new.keys).await;
                            }
                        }
                        Err(e) => tracing::error!("the new edge didn't start, and the serving one serves on: {e:#}"),
                    }
                }
                _ = tokio::time::sleep_until(handing_over.as_ref().map_or_else(Instant::now, |(_, since)| *since + HAND_OVER_LIMIT)), if handing_over.is_some() => {
                    tracing::warn!("the edge didn't hand over within {HAND_OVER_LIMIT:?}; killing it");
                    let _ = edge.start_kill();
                    break edge.wait().await.ok();
                }
                _ = resolver_poll.tick(), if stopping.is_none() => {
                    if started_at.elapsed() >= RESOLVER_RESTART_MIN
                        && salsa_sandbox::ResolverGrants::now() != *restart.resolver
                    {
                        tracing::warn!(
                            "the resolver's files were replaced, and the edge's and the dialer's \
                             sandboxes can't read the new ones: restarting everything, as for \
                             SIGTERM"
                        );
                        stop(Stopping::Resolver, edge, &mut stopping);
                    }
                }
                status = dialer.wait(), if !dialer_exited => {
                    dialer_exited = true;
                    let status = status.ok();
                    tracing::error!(
                        code = ?status.and_then(|s| s.code()),
                        signal = ?status.and_then(|s| s.signal()),
                        "the dialer exited"
                    );
                    stop(Stopping::Failure, edge, &mut stopping);
                }
                status = keys.wait(), if !keys_exited => {
                    keys_exited = true;
                    let status = status.ok();
                    // A clean exit means the edge's end of the channel closed: the edge is exiting,
                    // and its exit is the one to report.
                    if status.is_some_and(|s| s.success())
                        && let Ok(edge_status) = tokio::time::timeout_at(edge_until(stopping), edge.wait()).await
                    {
                        break edge_status.ok();
                    }
                    tracing::error!(
                        code = ?status.and_then(|s| s.code()),
                        signal = ?status.and_then(|s| s.signal()),
                        "the keys process exited"
                    );
                    stop(Stopping::Failure, edge, &mut stopping);
                }
                status = edge.wait() => break status.ok(),
                _ = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                    tracing::warn!("the edge didn't exit within {EDGE_GRACE:?}; killing it");
                    break None;
                }
            }
        };
        // A new edge that hadn't come as far as adopting goes: what the serving edge kept is the
        // next one's below, should it have died.
        successor = None;
        // Planned maintenance: the edge that served handed over; the new one takes its place.
        if let Some((mut new, _)) = handing_over.take() {
            if stopping.is_none() && !dialer_exited {
                match take_over(&restart, adapters, keys, new).await {
                    Ok(new) => {
                        tracing::info!(
                            kept = adapters.kept().len(),
                            "the new edge is ready, with the sessions the old one handed over"
                        );
                        *edge = new.edge;
                        *keys = new.keys;
                        control = new.control;
                        keys_exited = false;
                        continue 'edge;
                    }
                    // Another edge is started below, as after a death.
                    Err(e) => tracing::error!("the new edge didn't take the sessions over: {e:#}"),
                }
            } else {
                kill_and_reap(&mut new.edge).await;
                kill_and_reap(&mut new.keys).await;
            }
        }
        // An edge whose node an admin removed said why: none takes its place.
        let removed = removed(edge_status);
        if removed && stopping.is_none() {
            tracing::error!(
                "the edge exited: an admin removed this node from its instance (salsa node \
                 remove), and no edge takes its place"
            );
        }
        // The edge died on its own (edge-restart survival): another takes its place and adopts the
        // sessions it kept, while the dialer lives and the restarts' budget lasts.
        if stopping.is_none() && !dialer_exited && !removed {
            let died = Instant::now();
            tracing::error!(
                code = ?edge_status.and_then(|s| s.code()),
                signal = ?edge_status.and_then(|s| s.signal()),
                kept = adapters.kept().len(),
                "the edge exited"
            );
            if !restarts.allow(died) {
                tracing::error!(
                    "the edge died {MAX_RESTARTS} times within {RESTART_WINDOW:?}; stopping"
                );
                break 'edge edge_status;
            }
            match restart_edge(&restart, adapters, keys, died, signals).await {
                Restarted::Started(procs) => {
                    *edge = procs.edge;
                    *keys = procs.keys;
                    control = procs.control;
                    keys_exited = false;
                    continue 'edge;
                }
                Restarted::Signal => stopping = Some((Stopping::Signal, Instant::now())),
                Restarted::Failed => {
                    tracing::error!("no edge was ready within {KEEP_FOR:?} of the death; stopping");
                }
            }
        }
        break 'edge edge_status;
    };
    adapters.release_kept();
    let why = stopping.map(|(why, _)| why);
    // Nothing is waited for after this, reaped or not.
    let deadline = stopping.map_or_else(Instant::now, |(_, since)| since) + STOP_LIMIT;
    if why.is_none() {
        // The edge exited on its own, and none took its place: its exit was logged.
        adapters.kill_all();
        if !dialer_exited {
            signal_child(dialer, Signal::SIGTERM);
            let _ = tokio::time::timeout_at(grace(DIALER_GRACE, deadline), dialer.wait()).await;
        }
    }
    // Whatever is left, each killed as soon as its turn comes and reaped by the deadline. The
    // keys process exits once the edge's end of its channel closes. The GPU broker gets Shutdown,
    // and is killed 100 ms later if it hasn't exited.
    let _ = edge.start_kill();
    let (broker_stopped, ()) = tokio::join!(
        tokio::time::timeout_at(
            grace(broker::SHUTDOWN_GRACE + BROKER_REAP, deadline),
            adapters.stop_broker()
        ),
        async {
            if !keys_exited {
                let _ = tokio::time::timeout_at(grace(DIALER_GRACE, deadline), keys.wait()).await;
            }
        }
    );
    let _ = keys.start_kill();
    let _ = dialer.start_kill();
    adapters.kill_all();
    let mut left = Vec::new();
    if broker_stopped.is_err() {
        left.push("the GPU broker".to_owned());
    }
    reap_by(edge, "the edge", deadline, &mut left).await;
    reap_by(keys, "the keys process", deadline, &mut left).await;
    reap_by(dialer, "the dialer", deadline, &mut left).await;
    left.extend(adapters.reap_until(deadline).await);
    if !left.is_empty() {
        // Each was sent SIGKILL, and dies once its write returns.
        tracing::error!(
            "stopping without reaping {} within {STOP_LIMIT:?}: a process inside a write to a \
             disk that doesn't answer can't be reaped until the write returns",
            left.join(", ")
        );
    }
    if why == Some(Stopping::Resolver) {
        return Ended::Restart;
    }
    Ended::Exit(match (why, edge_status) {
        (Some(Stopping::Signal), Some(status)) if status.success() && left.is_empty() => {
            ExitCode::SUCCESS
        }
        (None, status) if removed(status) => ExitCode::from(salsa_ipc::EXIT_REMOVED),
        _ => ExitCode::FAILURE,
    })
}

/// Whether the edge exited because an admin removed its node.
fn removed(status: Option<ExitStatus>) -> bool {
    status.and_then(|s| s.code()) == Some(i32::from(salsa_ipc::EXIT_REMOVED))
}

/// How long the GPU broker may take to be reaped once killed.
const BROKER_REAP: Duration = Duration::from_millis(100);

/// `limit` from now, or `deadline` if that is sooner.
fn grace(limit: Duration, deadline: Instant) -> Instant {
    (Instant::now() + limit).min(deadline)
}

/// How long to wait for the edge's exit once the keys process or the control channel says it is
/// exiting: [`EDGE_AFTER_KEYS`], and no later than the edge's own deadline once stopping.
fn edge_until(stopping: Option<(Stopping, Instant)>) -> Instant {
    match stopping {
        Some((_, since)) => grace(EDGE_AFTER_KEYS, since + EDGE_GRACE),
        None => Instant::now() + EDGE_AFTER_KEYS,
    }
}

/// SIGKILL, if it is still running, then waits for it until `deadline`; names it in `left` if
/// it wasn't reaped by then.
async fn reap_by(child: &mut Child, what: &str, deadline: Instant, left: &mut Vec<String>) {
    let _ = child.start_kill();
    if tokio::time::timeout_at(deadline, child.wait())
        .await
        .is_err()
    {
        match child.id() {
            Some(pid) => left.push(format!("{what} (pid {pid})")),
            None => left.push(what.to_owned()),
        }
    }
}

/// Starts stopping: SIGTERM to the edge, which shuts down as it always has, and a deadline.
fn stop(why: Stopping, edge: &Child, stopping: &mut Option<(Stopping, Instant)>) {
    match stopping {
        None => {
            // The edge hasn't been reaped (the loop ends when it is), so its pid is its own.
            signal_child(edge, Signal::SIGTERM);
            *stopping = Some((why, Instant::now()));
        }
        // A stop to start again that SIGTERM, SIGINT or a failure comes into is a stop for good,
        // within the same limits.
        Some((already @ Stopping::Resolver, _)) if why != Stopping::Resolver => *already = why,
        Some(_) => {}
    }
}

/// SIGKILL, if it is still running, then waits for it.
async fn kill_and_reap(child: &mut Child) {
    let _ = child.start_kill();
    let _ = child.wait().await;
}

/// Signals a child that hasn't been reaped.
fn signal_child(child: &Child, signal: Signal) {
    if let Some(pid) = child.id() {
        let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid as i32), signal);
    }
}

fn describe(status: Option<ExitStatus>) -> String {
    match status {
        Some(s) => match (s.code(), s.signal()) {
            (Some(code), _) => format!("status {code}"),
            (_, Some(signal)) => format!("signal {signal}"),
            _ => s.to_string(),
        },
        None => "status unknown".into(),
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};
    use std::os::unix::process::ExitStatusExt;

    use nix::sys::signal::Signal;
    use tokio::process::Command;
    use tokio::time::Instant;

    use super::{MAX_RESTARTS, RESTART_WINDOW, Restarts, Stopping, serve_tunables, stop};

    /// Resolver-replaced: a stop to start again that SIGTERM or a failure comes into becomes a
    /// stop for good, from the same moment; nothing turns a stop for good into one to start again.
    #[tokio::test]
    async fn a_signal_during_a_stop_to_start_again_stops_for_good() {
        let mut edge = Command::new("sleep").arg("30").spawn().unwrap();
        let mut stopping = None;
        stop(Stopping::Resolver, &edge, &mut stopping);
        let (why, since) = stopping.unwrap();
        assert_eq!(why, Stopping::Resolver);
        // The edge got its SIGTERM.
        let status = edge.wait().await.unwrap();
        assert_eq!(status.signal(), Some(Signal::SIGTERM as i32));
        stop(Stopping::Signal, &edge, &mut stopping);
        assert_eq!(stopping, Some((Stopping::Signal, since)));
        stop(Stopping::Resolver, &edge, &mut stopping);
        assert_eq!(stopping, Some((Stopping::Signal, since)));

        let mut stopping = Some((Stopping::Resolver, since));
        stop(Stopping::Failure, &edge, &mut stopping);
        assert_eq!(stopping, Some((Stopping::Failure, since)));
    }

    /// Edge-restart survival: five deaths within the window are restarts, the sixth isn't; once
    /// the first is out of the window, another restart fits.
    #[tokio::test(start_paused = true)]
    async fn restarts_have_a_budget() {
        let mut restarts = Restarts::default();
        let start = Instant::now();
        for i in 0..MAX_RESTARTS {
            let at = start + std::time::Duration::from_secs(i as u64);
            assert!(restarts.allow(at), "death {}", i + 1);
        }
        let last = start + std::time::Duration::from_secs(MAX_RESTARTS as u64);
        assert!(!restarts.allow(last), "the sixth death within the window");
        assert!(
            restarts.allow(start + RESTART_WINDOW),
            "the first is out of the window"
        );
        assert!(!restarts.allow(start + RESTART_WINDOW));
    }

    #[test]
    fn serve_adds_the_malloc_tunable_once_and_keeps_the_persons() {
        let t = |s: Option<&str>| serve_tunables(s.map(OsStr::new));
        assert_eq!(t(None), Some(OsString::from("glibc.malloc.hugetlb=0")));
        assert_eq!(t(Some("")), Some(OsString::from("glibc.malloc.hugetlb=0")));
        assert_eq!(
            t(Some("glibc.malloc.arena_max=2")),
            Some(OsString::from(
                "glibc.malloc.arena_max=2:glibc.malloc.hugetlb=0"
            ))
        );
        // Started with it, as the re-executed process is: no second exec.
        assert_eq!(t(Some("glibc.malloc.hugetlb=0")), None);
        assert_eq!(
            t(Some("glibc.malloc.arena_max=2:glibc.malloc.hugetlb=0")),
            None
        );
        // The person's own choice stands.
        assert_eq!(t(Some("glibc.malloc.hugetlb=1")), None);
        // A tunable whose name only begins the same is another one.
        assert_eq!(
            t(Some("glibc.malloc.hugetlbx=1")),
            Some(OsString::from(
                "glibc.malloc.hugetlbx=1:glibc.malloc.hugetlb=0"
            ))
        );
    }
}
