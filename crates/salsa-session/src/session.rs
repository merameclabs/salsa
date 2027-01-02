//! Sessions: each one runs in its own adapter process (`salsa adapter`), which holds the
//! session's target credentials. The edge only asks for it, relays bytes, and ends it.
//!
//! **Spawning:** the supervisor starts every adapter (`crate::supervisor`): the edge sends
//! `Spawn` with a new session id and the target's name, and gets back the IPC pair's edge end
//! and the read end of the adapter's stderr pipe, whose lines it logs. The edge starts no
//! process itself. A session's recording is made before its adapter is asked for, and
//! the recording's fd travels with `Spawn` (`crate::recording`).
//!
//! **Tasks per session:** an IPC writer (edge → adapter), an IPC reader (adapter → edge), a
//! stderr forwarder, a monitor that waits for the supervisor's `Exited`, and a certificate issuer.
//! The monitor reports the exit only after the reader has drained the
//! socket, so a final `Exited` is never overtaken by the exit itself.
//!
//! **Certificates:** the reader hands the adapter's `CertificateRequest`s to the issuer
//! (`crate::certs`), whose answers join the queue to the adapter. The issuer stops when the
//! session is stopped or killed: no certificate is issued for a session after that.
//!
//! **Desktops**: a `vnc` target's session is of the `full` class, so the
//! supervisor also starts its `salsa frame` and `salsa encode`, whose IPC the session runs
//! (`crate::display`). Their events join the adapter's.
//!
//! **A lean session's display**: its adapter runs alone until its hub
//! promotes it for a joiner ([`Session::request_display`]), when the supervisor starts its display
//! processes (`SpawnDisplay`); [`Session::stop_display`] stops them again (its demotion), and the
//! next request waits until both have been reaped.
//!
//! **Ending:** [`Session::stop`] sends `Shutdown` (to the display processes too); the adapter
//! closes its channel and exits within 2 s, and the monitor asks the supervisor to kill it at
//! [`KILL_AFTER`]. [`Session::kill`] asks at once. Dropping a session stops it.

use std::sync::Arc;
use std::time::Duration;

use salsa_ipc::control::{ProcessKind, SessionClass};
use salsa_ipc::encode::FromEncode;
use salsa_ipc::frame::FromFrame;
use salsa_ipc::{FromAdapter, IpcHello, IpcSocket, ToAdapter};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, BufReader};
use tokio::net::unix::pipe;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use crate::certs::{CertPlan, Issuer};
use crate::display::DisplayLink;
use crate::supervisor::{Exit, SpawnedDisplay, Supervisor};

/// How long after `Shutdown` the edge waits before it kills the adapter.
pub const KILL_AFTER: Duration = Duration::from_secs(3);
/// Messages queued to the adapter, and events queued for the connection.
pub const QUEUE: usize = 64;
/// How long the monitor waits for the reader to drain the socket after the process exits.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(1);
/// Certificate requests queued for the issuer. An adapter has at most one in flight.
const CERT_QUEUE: usize = 4;
/// The longest line of an adapter's stderr that the edge logs; the rest is cut.
pub const MAX_STDERR_LINE: usize = 8 * 1024;

/// What a session reports to its connection.
#[derive(Debug)]
pub enum Event {
    /// A message from the adapter.
    Message(FromAdapter),
    /// The IPC broke: a version mismatch, a bad message, or a socket error. The adapter must be
    /// killed.
    Broken(String),
    /// The adapter process has exited (and its socket is drained). None if the supervisor went
    /// away first.
    Exited(Option<Exit>),
    /// A message from a desktop's `salsa frame`.
    Frame(FromFrame),
    /// A message from a desktop's `salsa encode`.
    Encode(FromEncode),
    /// The writer of display `link` sent `salsa frame` this many bytes of display messages:
    /// the hub takes them off that display's frame queue.
    FrameWritten { link: u64, bytes: u64 },
    /// A desktop's display process of display `link` ([`DisplayLink::id`]) exited or broke its
    /// IPC while the session ran. One of a display stopped before is no one's.
    DisplayFailed {
        link: u64,
        process: ProcessKind,
        detail: String,
    },
}

/// How to stop an adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// It has been sent `Shutdown`: kill it if it is still running after [`KILL_AFTER`].
    Graceful,
    /// Kill it now.
    Kill,
}

/// One session's adapter.
pub struct Session {
    pub id: String,
    /// Whether the adapter has reported `Opened`.
    pub opened: bool,
    to_adapter: mpsc::Sender<ToAdapter>,
    events: mpsc::Receiver<Event>,
    /// The files' own way through the adapter's IPC ([`FileEnds`]), until the hub takes it.
    files: Option<FileEnds>,
    files_tx: mpsc::UnboundedSender<FromAdapter>,
    stop: Option<oneshot::Sender<Stop>>,
    /// Cancelled when the session is stopped or killed: the issuer stops, and the display
    /// processes' monitors wait for their exits.
    closed: CancellationToken,
    /// A desktop's display processes.
    pub display: Option<DisplayLink>,
    /// Cancelled once the IPC writer has written `Shutdown` to the adapter, and with it
    /// everything queued before it, or has ended.
    written: CancellationToken,
    /// What a lean session's display, started later, needs: the supervisor (`None` when played),
    /// the events' queue and the session's span.
    supervisor: Option<Supervisor>,
    events_tx: mpsc::Sender<Event>,
    span: tracing::Span,
    /// A stopped display's processes, until both are reaped.
    stopping: Option<mpsc::Receiver<()>>,
    /// A terminal or agent ssh session's adapter ends (its IPC end, its stderr pipe's read end),
    /// copied, for [`Self::keep`] (edge-restart survival).
    kept: Option<[std::os::fd::OwnedFd; 2]>,
    /// A played session's display, which [`Self::request_display`] hands over.
    #[cfg(any(test, feature = "test-support"))]
    pub played_display: Option<DisplayLink>,
}

/// A session's files' ends of the adapter's IPC, apart from everything else's: nothing of a file is
/// in a queue that input, pictures or their acknowledgements go through.
pub struct FileEnds {
    /// What the files send. It is written only while nothing waits in the session's own queue, so
    /// a key waits behind one piece of a file at most.
    pub to: mpsc::Sender<ToAdapter>,
    /// What the adapter says about files ([`about_files`]), in order. Its senders bound it: each
    /// transfer has at most [`salsa_ipc::FILE_WINDOW`] pieces on their way.
    pub from: mpsc::UnboundedReceiver<FromAdapter>,
}

/// Whether `message` is about files: it goes to [`FileEnds::from`], not to the events.
pub fn about_files(message: &FromAdapter) -> bool {
    matches!(
        message,
        FromAdapter::File { .. }
            | FromAdapter::FilesReady { .. }
            | FromAdapter::FileWanted { .. }
            | FromAdapter::FileUnwanted { .. }
            | FromAdapter::FilesCopied { .. }
            | FromAdapter::FilesGone { .. }
            | FromAdapter::FileNotice { .. }
            | FromAdapter::OfferLeft { .. }
    )
}

/// How long a display request waits for a stopped display's processes to be reaped: the
/// monitors' two [`KILL_AFTER`]s, and a second.
const STOPPING_WAIT: Duration = Duration::from_secs(7);

/// What [`Session::request_display`] answers.
pub type DisplayAnswer = oneshot::Receiver<Result<DisplayLink, String>>;

/// The class `open`'s adapter runs as. A person's shell is a terminal session (hub::open); a
/// job's, an agent's (agent::open_new and the kill sessions): their cgroup limits differ.
/// A desktop is a full session, with its display processes,
/// and with `lean` a person's rdp desktop runs its adapter alone. No `salsa
/// frame` draws for a lean session, so its `OpenRdp.lean` is set: it advertises no codec only
/// `salsa frame` decodes (RemoteFX and NSCodec).
pub fn class_of(open: &mut ToAdapter, lean: bool) -> SessionClass {
    let class = match open {
        ToAdapter::Open { .. } => SessionClass::Terminal,
        ToAdapter::OpenRdp { agent: false, .. } if lean => SessionClass::Lean,
        ToAdapter::OpenVnc { .. } | ToAdapter::OpenRdp { .. } => SessionClass::Full,
        _ => SessionClass::Agent,
    };
    if let ToAdapter::OpenRdp { lean, .. } = open {
        *lean = class == SessionClass::Lean;
    }
    class
}

impl Session {
    /// Asks the supervisor for an adapter on the target `plan.target`, whose first message is
    /// `open`: `Open` for a shell, `OpenExec` for an agent session. Its certificates follow
    /// `plan`. The session's `recording` is made first:
    /// its fd goes to the adapter, and its setup into `Open` or `OpenExec`.
    pub async fn spawn(
        supervisor: &Supervisor,
        plan: CertPlan,
        open: ToAdapter,
        recording: Option<crate::recording::Plan>,
    ) -> Result<Self, String> {
        Self::spawn_as(supervisor, plan, open, recording, false, true).await
    }

    /// [`Session::spawn`], and with `lean` an rdp desktop runs as [`SessionClass::Lean`]: its
    /// adapter alone, with no display processes.
    pub async fn spawn_as(
        supervisor: &Supervisor,
        plan: CertPlan,
        mut open: ToAdapter,
        recording: Option<crate::recording::Plan>,
        lean: bool,
        broker: bool,
    ) -> Result<Self, String> {
        let class = class_of(&mut open, lean);
        Self::spawn_in(supervisor, plan, open, recording, class, broker).await
    }

    /// [`Session::spawn_as`] in `class`, with `open` sent as it is. Test connection's rdp
    /// session runs as [`SessionClass::Lean`], with no display processes since no one sees it,
    /// but its `OpenRdp.lean` unset: it advertises the codecs a full session does, as `salsa rdp
    /// probe` does, so that its host draws as it would for a person (target_test).
    pub async fn spawn_in(
        supervisor: &Supervisor,
        plan: CertPlan,
        mut open: ToAdapter,
        recording: Option<crate::recording::Plan>,
        class: SessionClass,
        broker: bool,
    ) -> Result<Self, String> {
        let id = session_id();
        use crate::recording::Kind;
        let index = recording.as_ref().and_then(|r| r.index.clone());
        let fd = match (recording, &mut open) {
            (
                Some(rec),
                ToAdapter::Open {
                    cols,
                    rows,
                    recording,
                    ..
                },
            ) => {
                let kind = Kind::Terminal {
                    cols: *cols,
                    rows: *rows,
                };
                let made = rec.make(&id, &plan, kind).await?;
                *recording = Some(made.setup);
                Some(made.fd)
            }
            (Some(rec), ToAdapter::OpenExec { recording, .. }) => {
                let made = rec.make(&id, &plan, Kind::Agent).await?;
                *recording = Some(made.setup);
                Some(made.fd)
            }
            (
                Some(rec),
                ToAdapter::OpenVnc { recording, .. } | ToAdapter::OpenRdp { recording, .. },
            ) => {
                let made = rec.make(&id, &plan, Kind::Desktop).await?;
                *recording = Some(made.setup);
                Some(made.fd)
            }
            _ => None,
        };
        // A person's desktop may be encoded by the GPU broker, where its opener decodes what
        // that makes (`broker`); an agent's keeps its own salsa encode.
        let gpu = broker
            && class == SessionClass::Full
            && matches!(
                &open,
                ToAdapter::OpenVnc { agent: false, .. } | ToAdapter::OpenRdp { agent: false, .. }
            );
        let mut spawned = supervisor
            .spawn(&id, &plan.target, &plan.target_owner, fd, class, gpu)
            .await?;
        let display = spawned.display.take();
        if class == SessionClass::Full && display.is_none() {
            supervisor.kill(&id);
            return Err("the supervisor started no display processes".into());
        }
        // A person's shell and desktop, and an agent's ssh session, may outlive this edge
        // (edge-restart survival): its hub, or its agent's task, keeps it.
        let kept = match &open {
            ToAdapter::Open { .. }
            | ToAdapter::OpenExec { .. }
            | ToAdapter::OpenVnc { agent: false, .. }
            | ToAdapter::OpenRdp { agent: false, .. } => {
                Some(copies(&spawned.ipc, &spawned.stderr)?)
            }
            _ => None,
        };
        let ipc = IpcSocket::from_owned(spawned.ipc).map_err(|e| format!("the IPC socket: {e}"))?;
        let stderr = pipe::Receiver::from_owned_fd(spawned.stderr)
            .map_err(|e| format!("the adapter's stderr: {e}"))?;
        tracing::debug!(session = %id, pid = spawned.pid, "adapter attached");
        let mut session = Self::attach(
            id,
            supervisor.clone(),
            spawned.exited,
            ipc,
            stderr,
            Some(open),
            plan,
            display,
            index,
        )?;
        session.kept = kept;
        Ok(session)
    }

    /// Edge-restart survival: takes on a session a dead edge kept (a person's terminal, an
    /// agent's ssh session), whose adapter has opened and runs on. Nothing is sent to it first, and no hello is exchanged: the
    /// dead edge's were. Its certificates follow `plan`, as they did.
    pub fn adopt(
        supervisor: &Supervisor,
        adoption: crate::supervisor::Adoption,
        plan: CertPlan,
        index: Option<crate::recording::Index>,
    ) -> Result<Self, String> {
        let crate::supervisor::Adoption {
            session: id,
            pid,
            ipc,
            stderr,
            exited,
            ..
        } = adoption;
        let kept = copies(&ipc, &stderr)?;
        let ipc = IpcSocket::from_owned(ipc).map_err(|e| format!("the IPC socket: {e}"))?;
        let stderr = pipe::Receiver::from_owned_fd(stderr)
            .map_err(|e| format!("the adapter's stderr: {e}"))?;
        tracing::info!(session = %id, pid, "adapter adopted");
        let mut session = Self::attach(
            id,
            supervisor.clone(),
            exited,
            ipc,
            stderr,
            None,
            plan,
            None,
            index,
        )?;
        session.opened = true;
        session.kept = Some(kept);
        Ok(session)
    }

    /// Edge-restart survival: asks the supervisor to keep this session for the next edge, with
    /// `record`, the edge's record of it: a person's terminal or desktop (its hub's) or an agent's ssh
    /// session (its task's). Any other session isn't kept. Whether it was asked.
    pub fn keep(&self, record: Vec<u8>) -> bool {
        let (Some([ipc, stderr]), Some(supervisor)) = (&self.kept, &self.supervisor) else {
            return false;
        };
        match copies(ipc, stderr) {
            Ok(fds) => {
                supervisor.keep(
                    &self.id,
                    salsa_ipc::control::ProcessKind::Adapter,
                    record,
                    fds.into(),
                );
                true
            }
            Err(e) => {
                tracing::warn!("the session can't be kept: {e}");
                false
            }
        }
    }

    /// Tells `reply` once what [`Self::keep`] asked before this is kept: at once for a session
    /// with no supervisor (some tests).
    pub fn synced(&self, reply: oneshot::Sender<()>) {
        match &self.supervisor {
            Some(supervisor) => supervisor.synced(reply),
            None => {
                let _ = reply.send(());
            }
        }
    }

    /// Runs the session's tasks for an adapter that has been started, and a desktop's display
    /// processes. `open` is its first message, after the hellos; `None` for an adopted adapter,
    /// which exchanged them with the edge before.
    #[allow(clippy::too_many_arguments)]
    fn attach(
        id: String,
        supervisor: Supervisor,
        exited: oneshot::Receiver<Exit>,
        ipc: IpcSocket,
        stderr: pipe::Receiver,
        open: Option<ToAdapter>,
        plan: CertPlan,
        display: Option<SpawnedDisplay>,
        index: Option<crate::recording::Index>,
    ) -> Result<Self, String> {
        let span = tracing::info_span!("session", session = %id);
        tokio::spawn(forward_stderr(BufReader::new(stderr)).instrument(span.clone()));
        let ipc = Arc::new(ipc);
        let (to_adapter, queue) = mpsc::channel(QUEUE);
        let (events_tx, events) = mpsc::channel(QUEUE);
        let (to_files, files_queue) = mpsc::channel(QUEUE);
        let (files_tx, files_rx) = mpsc::unbounded_channel();
        let (stop_tx, stop_rx) = oneshot::channel();
        let (certs_tx, certs_rx) = mpsc::channel(CERT_QUEUE);
        let closed = CancellationToken::new();
        // A desktop session's adapter holds no SSH key: it is issued no certificate.
        let desktop = matches!(
            open,
            Some(ToAdapter::OpenVnc { .. } | ToAdapter::OpenRdp { .. })
        );
        let hello = open.is_some();
        let written = CancellationToken::new();
        tokio::spawn(
            write_ipc(ipc.clone(), open, (queue, files_queue), written.clone())
                .instrument(span.clone()),
        );
        tokio::spawn(
            issue(
                Issuer::new(plan, &id),
                desktop,
                certs_rx,
                to_adapter.clone(),
                closed.clone(),
            )
            .instrument(span.clone()),
        );
        let display = match display {
            Some(spawned) => match DisplayLink::start(
                spawned,
                &id,
                &supervisor,
                events_tx.clone(),
                closed.clone(),
                &span,
            ) {
                Ok(link) => Some(link),
                Err(e) => {
                    supervisor.kill(&id);
                    return Err(e);
                }
            },
            None => None,
        };
        let reader = tokio::spawn(
            read_ipc(ipc, hello, events_tx.clone(), files_tx.clone(), certs_tx)
                .instrument(span.clone()),
        );
        // A recorded session's end is waited for by the edge's shutdown (its tracker): the row
        // written as it closes is its node's last word on it.
        let index = index.map(|index| {
            let held = index.tracker.token();
            (index, held)
        });
        tokio::spawn(
            monitor(
                id.clone(),
                supervisor.clone(),
                exited,
                stop_rx,
                reader,
                events_tx.clone(),
                index,
            )
            .instrument(span.clone()),
        );
        Ok(Self {
            id,
            opened: false,
            to_adapter,
            events,
            files: Some(FileEnds {
                to: to_files,
                from: files_rx,
            }),
            files_tx,
            stop: Some(stop_tx),
            closed,
            display,
            written,
            supervisor: Some(supervisor),
            events_tx,
            span,
            stopping: None,
            kept: None,
            #[cfg(any(test, feature = "test-support"))]
            played_display: None,
        })
    }

    /// Asks for this session's display processes, once a stopped
    /// display's have been reaped: a lean session's for its promotion, and a full session's again
    /// after one of them died (its restart). `gpu`: a person's desktop's, which the GPU broker
    /// encodes if it takes it. The answer is their link, which the caller makes
    /// [`Self::display`]; or why none started.
    pub fn request_display(&mut self, gpu: bool) -> DisplayAnswer {
        let (reply, answer) = oneshot::channel();
        let Some(supervisor) = self.supervisor.clone() else {
            #[cfg(any(test, feature = "test-support"))]
            let _ = reply.send(
                self.played_display
                    .take()
                    .ok_or_else(|| "no display to play".into()),
            );
            return answer;
        };
        let (id, events, closed, span) = (
            self.id.clone(),
            self.events_tx.clone(),
            self.closed.clone(),
            self.span.clone(),
        );
        let mut stopping = self.stopping.take();
        let task = async move {
            if let Some(stopping) = &mut stopping
                && tokio::time::timeout(STOPPING_WAIT, stopping.recv())
                    .await
                    .is_err()
            {
                let _ = reply.send(Err("the display stopped before hasn't been reaped".into()));
                return;
            }
            let link = match supervisor.spawn_display(&id, gpu).await {
                Ok(spawned) => {
                    let started =
                        DisplayLink::start(spawned, &id, &supervisor, events, closed, &span);
                    if started.is_err() {
                        supervisor.kill_display(&id);
                    }
                    started
                }
                Err(e) => Err(e),
            };
            if let Err(Ok(link)) = reply.send(link) {
                // No one waits for it any more: the session ended, or the request was dropped.
                drop(link.stop());
            }
        };
        tokio::spawn(task.instrument(self.span.clone()));
        answer
    }

    /// Stops the session's display processes alone (a lean session's
    /// demotion); the adapter goes on. A later [`Self::request_display`] waits for their reaping.
    pub fn stop_display(&mut self) {
        if let Some(link) = self.display.take() {
            self.stopping = Some(link.stop());
        }
    }

    /// A display process died: the display's other one is killed at once (their picture socket
    /// is broken), as the restart's [`Self::request_display`] waits for both to be reaped.
    pub fn kill_display(&mut self) {
        if self.display.is_none() {
            return;
        }
        self.stop_display();
        if let Some(supervisor) = &self.supervisor {
            supervisor.kill_display(&self.id);
        }
    }

    /// The next event.
    pub async fn event(&mut self) -> Event {
        // The monitor always ends with `Exited`, and holds a sender until then.
        self.events.recv().await.unwrap_or(Event::Exited(None))
    }

    /// The files' ends, once: the first who asks has them.
    pub fn take_files(&mut self) -> Option<FileEnds> {
        self.files.take()
    }

    /// Passes on a message about files that came as an event (a played session's).
    pub fn file_message(&self, message: FromAdapter) {
        let _ = self.files_tx.send(message);
    }

    /// Queues a message for the adapter. It waits only while the queue is full.
    pub async fn send(&self, message: ToAdapter) {
        // A closed queue means the adapter is gone; its exit is reported as an event.
        let _ = self.to_adapter.send(message).await;
    }

    /// Queues a message for the adapter unless the queue is full (the adapter is stuck) or
    /// closed. Whether it was queued.
    pub fn try_send(&self, message: ToAdapter) -> bool {
        self.to_adapter.try_send(message).is_ok()
    }

    /// Completes once the adapter has been sent `Shutdown` ([`Self::stop`]), and so everything
    /// queued before it, or can be sent nothing more.
    pub async fn shutdown_written(&self) {
        self.written.cancelled().await;
    }

    /// Asks the adapter, and the display processes, to shut down, and kills them after
    /// [`KILL_AFTER`].
    pub fn stop(&mut self) {
        self.closed.cancel();
        if let Some(display) = &self.display {
            display.shutdown();
        }
        if let Some(stop) = self.stop.take() {
            // If the queue is full the adapter is stuck, and the kill will follow.
            let _ = self.to_adapter.try_send(ToAdapter::Shutdown);
            let _ = stop.send(Stop::Graceful);
        }
    }

    /// Kills the adapter now.
    pub fn kill(&mut self) {
        self.closed.cancel();
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(Stop::Kill);
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Session {
    /// A session with no adapter behind it, for tests of its hub: what the hub sends the adapter
    /// goes to the receiver, and the sender plays the adapter's events.
    pub fn played(
        display: Option<DisplayLink>,
    ) -> (Self, mpsc::Receiver<ToAdapter>, mpsc::Sender<Event>) {
        let (to_adapter, adapter) = mpsc::channel(QUEUE);
        let (events_tx, events) = mpsc::channel(QUEUE);
        let (files_tx, files_rx) = mpsc::unbounded_channel();
        let (stop, _) = oneshot::channel();
        let session = Self {
            id: session_id(),
            opened: false,
            files: Some(FileEnds {
                to: to_adapter.clone(),
                from: files_rx,
            }),
            files_tx,
            to_adapter,
            events,
            stop: Some(stop),
            closed: CancellationToken::new(),
            display,
            // What the hub queues is the test's at once.
            written: {
                let written = CancellationToken::new();
                written.cancel();
                written
            },
            supervisor: None,
            events_tx: events_tx.clone(),
            span: tracing::Span::none(),
            stopping: None,
            kept: None,
            played_display: None,
        };
        (session, adapter, events_tx)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Sends our `IpcHello`, then `Open`, then whatever the connection queues; for an adopted adapter
/// (`open` is `None`), only what the connection queues. Between two messages, the files' queue is
/// looked at only when the session's own is empty.
async fn write_ipc(
    ipc: Arc<IpcSocket>,
    open: Option<ToAdapter>,
    (mut queue, mut files): (mpsc::Receiver<ToAdapter>, mpsc::Receiver<ToAdapter>),
    written: CancellationToken,
) {
    // However it ends, nothing more is written.
    let _written = written.clone().drop_guard();
    let hello = IpcHello {
        ipc_version: salsa_ipc::IPC_VERSION,
    };
    if open.is_some()
        && let Err(e) = ipc.send(&hello).await
    {
        tracing::debug!("IPC send failed: {e}");
        return;
    }
    let mut next = open;
    while let Some(message) = match next.take() {
        Some(m) => Some(m),
        None => tokio::select! {
            biased;
            own = queue.recv() => own,
            Some(file) = files.recv() => Some(file),
        },
    } {
        if let Err(e) = ipc.send(&message).await {
            tracing::debug!("IPC send failed: {e}");
            return;
        }
        if matches!(message, ToAdapter::Shutdown) {
            written.cancel();
        }
    }
}

/// Answers the session's certificate requests, one at a time, until the session is stopped or
/// the reader ends.
async fn issue(
    mut issuer: Issuer,
    desktop: bool,
    mut requests: mpsc::Receiver<String>,
    to_adapter: mpsc::Sender<ToAdapter>,
    closed: CancellationToken,
) {
    loop {
        let public_key = tokio::select! {
            _ = closed.cancelled() => return,
            request = requests.recv() => match request {
                Some(public_key) => public_key,
                None => return,
            },
        };
        let answer = if desktop {
            tracing::warn!("certificate refused for a desktop session");
            ToAdapter::CertificateRefused {
                message: "a desktop session is issued no certificate".into(),
            }
        } else {
            tokio::select! {
                _ = closed.cancelled() => return,
                answer = issuer.answer(public_key) => answer,
            }
        };
        if to_adapter.send(answer).await.is_err() {
            return;
        }
    }
}

/// Checks the adapter's `IpcHello` (with `hello`: an adopted adapter's came before), then
/// forwards its messages until the socket ends: its certificate requests to the issuer, and the
/// rest to the session's events.
async fn read_ipc(
    ipc: Arc<IpcSocket>,
    hello: bool,
    events: mpsc::Sender<Event>,
    files: mpsc::UnboundedSender<FromAdapter>,
    certs: mpsc::Sender<String>,
) {
    if hello && let Err(e) = ipc.recv_hello(salsa_ipc::IPC_VERSION).await {
        let _ = events.send(Event::Broken(e.to_string())).await;
        return;
    }
    loop {
        let event = match ipc.recv::<FromAdapter>().await {
            Ok(Some(FromAdapter::CertificateRequest { public_key })) => {
                // An adapter keeps at most one request in flight: more is a broken adapter, and
                // waits for no answer.
                if certs.try_send(public_key).is_err() {
                    tracing::warn!("dropped a certificate request: too many are waiting");
                }
                continue;
            }
            Ok(Some(message)) if about_files(&message) => {
                // No one takes them from a session that moves no files.
                let _ = files.send(message);
                continue;
            }
            Ok(Some(message)) => Event::Message(message),
            Ok(None) => return,
            Err(e) => Event::Broken(e.to_string()),
        };
        let broken = matches!(event, Event::Broken(_));
        if events.send(event).await.is_err() || broken {
            return;
        }
    }
}

/// Waits for the adapter to exit (asking the supervisor to kill it when told to), then reports
/// the exit once the reader has drained the socket. A recorded session's row in the recordings'
/// index is written whole then, as its adapter wrote nothing more; the edge's
/// shutdown waits for that while `index`'s tracker token is held, until the write is tracked
/// itself ([`crate::recording::Index::ended`]).
async fn monitor(
    id: String,
    supervisor: Supervisor,
    mut exited: oneshot::Receiver<Exit>,
    stop: oneshot::Receiver<Stop>,
    reader: JoinHandle<()>,
    events: mpsc::Sender<Event>,
    index: Option<(
        crate::recording::Index,
        tokio_util::task::task_tracker::TaskTrackerToken,
    )>,
) {
    let exit = tokio::select! {
        exit = &mut exited => exit.ok(),
        stop = stop => {
            // A dropped sender (the session dropped without stop) counts as a graceful stop.
            let mode = stop.unwrap_or(Stop::Graceful);
            if mode == Stop::Graceful
                && let Ok(exit) = tokio::time::timeout(KILL_AFTER, &mut exited).await
            {
                exit.ok()
            } else {
                if mode == Stop::Graceful {
                    tracing::warn!("the adapter didn't exit within {KILL_AFTER:?}; killing it");
                }
                supervisor.kill(&id);
                exited.await.ok()
            }
        }
    };
    match exit {
        Some(Exit {
            code: Some(0),
            signal: None,
        }) => tracing::debug!("adapter exited"),
        Some(Exit { code, signal }) => tracing::info!(?code, ?signal, "adapter exited"),
        None => tracing::warn!("the supervisor went away before the adapter exited"),
    }
    if let Some((index, _held)) = index {
        index.ended(id.clone());
    }
    let _ = tokio::time::timeout(DRAIN_TIMEOUT, reader).await;
    let _ = events.send(Event::Exited(exit)).await;
}

/// Copies of an adapter's ends, for the supervisor to keep (edge-restart survival).
fn copies(
    ipc: &std::os::fd::OwnedFd,
    stderr: &std::os::fd::OwnedFd,
) -> Result<[std::os::fd::OwnedFd; 2], String> {
    let copy =
        |fd: &std::os::fd::OwnedFd| fd.try_clone().map_err(|e| format!("copying an fd: {e}"));
    Ok([copy(ipc)?, copy(stderr)?])
}

/// Logs each line the adapter writes to stderr, at the level the line starts with. A line longer
/// than [`MAX_STDERR_LINE`] is cut there.
pub async fn forward_stderr(mut stderr: impl AsyncBufRead + Unpin) {
    let mut line = Vec::new();
    while let Ok(true) = read_line(&mut stderr, &mut line).await {
        let line = String::from_utf8_lossy(&line);
        let text = line.trim_end_matches('\r').trim_start();
        let (level, rest) = text.split_once(' ').unwrap_or((text, ""));
        let rest = rest.trim_start();
        match level {
            "ERROR" => tracing::error!(target: "salsa::adapter", "{rest}"),
            "WARN" => tracing::warn!(target: "salsa::adapter", "{rest}"),
            "INFO" => tracing::info!(target: "salsa::adapter", "{rest}"),
            "DEBUG" => tracing::debug!(target: "salsa::adapter", "{rest}"),
            "TRACE" => tracing::trace!(target: "salsa::adapter", "{rest}"),
            // Not a log line (a panic message, say): keep all of it.
            _ => tracing::warn!(target: "salsa::adapter", "{text}"),
        }
    }
}

/// Reads one line, without its newline, into `line`: at most [`MAX_STDERR_LINE`] bytes of it,
/// and the rest of the line is skipped. False at the end of the stream.
async fn read_line(
    r: &mut (impl AsyncBufRead + Unpin),
    line: &mut Vec<u8>,
) -> std::io::Result<bool> {
    line.clear();
    let mut any = false;
    loop {
        let buf = r.fill_buf().await?;
        if buf.is_empty() {
            return Ok(any);
        }
        any = true;
        let (chunk, used, end) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (&buf[..i], i + 1, true),
            None => (buf, buf.len(), false),
        };
        let room = MAX_STDERR_LINE.saturating_sub(line.len());
        line.extend_from_slice(&chunk[..chunk.len().min(room)]);
        r.consume(used);
        if end {
            return Ok(true);
        }
    }
}

/// Closes every fd above stdio that this process inherited, and returns their numbers.
///
/// A parent (a terminal, an IDE, a shell) can leave fds open without close-on-exec, and every
/// child would inherit them. Every child refuses to run with fds it wasn't given, so `salsa
/// serve` drops them first. Call this before any thread starts and before anything opens an
/// fd: it closes fds by number, which is only sound while nothing owns them. `keep` are the
/// sockets a service manager passed (`salsa_supervisor::activation`).
pub fn close_inherited_fds(keep: &[i32]) -> nix::Result<Vec<i32>> {
    let fds = salsa_ipc::inherit::unexpected_fds(keep)?;
    for &fd in &fds {
        nix::unistd::close(fd)?;
    }
    Ok(fds)
}

pub fn session_id() -> String {
    salsa_ipc::random_id::<12>("s-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stderr_lines_are_cut_at_8_kib() {
        let long = "x".repeat(3 * MAX_STDERR_LINE);
        let input = format!("INFO one\r\n{long}\nlast");
        let mut r = BufReader::with_capacity(100, input.as_bytes());
        let mut line = Vec::new();
        assert!(read_line(&mut r, &mut line).await.unwrap());
        assert_eq!(line, b"INFO one\r");
        assert!(read_line(&mut r, &mut line).await.unwrap());
        assert_eq!(line.len(), MAX_STDERR_LINE);
        assert!(read_line(&mut r, &mut line).await.unwrap());
        assert_eq!(line, b"last");
        assert!(!read_line(&mut r, &mut line).await.unwrap());
    }

    /// Keys go ahead of the pieces of a file that wait for the adapter, however many.
    #[tokio::test]
    async fn input_waits_behind_no_file() {
        let (ours, theirs) = IpcSocket::pair().unwrap();
        let theirs = IpcSocket::from_owned(theirs).unwrap();
        let (queue, own) = mpsc::channel(8);
        let (files, files_queue) = mpsc::channel(64);
        for id in 0..64 {
            let step = salsa_ipc::FileStep::Write(vec![7; salsa_ipc::FILE_PIECE]);
            let piece = ToAdapter::File {
                id,
                transfer: 1,
                step,
            };
            files.send(piece).await.unwrap();
        }
        let written = CancellationToken::new();
        tokio::spawn(write_ipc(Arc::new(ours), None, (own, files_queue), written));
        // The adapter is slow: the socket is full.
        while files.capacity() == 0 {
            tokio::task::yield_now().await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let ahead = 64 - (files.max_capacity() - files.capacity());
        queue.send(ToAdapter::Focus(true)).await.unwrap();
        let mut pieces = 0;
        loop {
            match theirs.recv::<ToAdapter>().await.unwrap().unwrap() {
                ToAdapter::File { .. } => pieces += 1,
                ToAdapter::Focus(true) => break,
                other => panic!("{other:?}"),
            }
        }
        // Those in the socket when the key came, no more.
        assert!(pieces <= ahead && ahead < 8, "{pieces} pieces, {ahead}");
    }
}
