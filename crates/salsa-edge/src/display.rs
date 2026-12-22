//! A desktop session's display processes at the edge: `salsa frame` and
//! `salsa encode`, which the supervisor starts beside the session's adapter.
//!
//! **Tasks per process:** an IPC writer, which sends our `IpcHello` and then the queue; an IPC
//! reader, which checks theirs and turns their messages into the session's events; and a
//! monitor. While the session runs, a process that exits or breaks its IPC is a display failure
//! ([`Event::DisplayFailed`]), which the hub restarts the display at the next `Epoch` for, or
//! (a host that can't make one, or a display that keeps failing) turns into
//! `Closed{display_failed}` (`crate::hub_restart`). Once the session stops, each is sent
//! `Shutdown` and killed after [`KILL_AFTER`]. Each link has an [`DisplayLink::id`] of its own,
//! which its events name: a stopped one's are no one's.
//!
//! **A lean session's display** starts while the session runs, for a
//! joiner, and may stop before it ends ([`DisplayLink::stop`], its demotion): the link's token is
//! the session's child, so either stops it, and once it is cancelled the readers forward nothing
//! more. A stopped link says when both processes have been reaped, before the next one starts.
//!
//! **The frame queue** is counted like a viewer's: the hub adds what it queues for `salsa frame`,
//! and the writer reports what it sent, which the hub takes away ([`FrameQueue`]). Its crossings
//! of [`VIEWER_BACKPRESSURE_BYTES`] reach the adapter as `ViewerBackpressure{viewer_id:
//! "salsa-frame"}`, so the adapter's requests wait for `salsa frame` too. The hub alone sends
//! them, in the order of the crossings: a congestion sent from the hub and
//! an all-clear from the writer could reach the adapter out of order.
//!
//! [`VIEWER_BACKPRESSURE_BYTES`]: salsa_ipc::VIEWER_BACKPRESSURE_BYTES

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use salsa_ipc::control::ProcessKind;
use salsa_ipc::encode::{ENCODE_IPC_VERSION, ToEncode};
use salsa_ipc::frame::{FRAME_IPC_VERSION, ToFrame};
use salsa_ipc::{IpcSocket, Message, VIEWER_BACKPRESSURE_BYTES};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use crate::session::{Event, KILL_AFTER};
use crate::supervisor::{Exit, SpawnedDisplay, Supervisor};

/// The viewer id the frame queue's crossings use in `ViewerBackpressure`.
pub(crate) const FRAME_VIEWER: &str = "salsa-frame";
/// How long a monitor waits for an exit's status, or for the reader to drain, before it reports.
const SETTLE: Duration = Duration::from_millis(500);

/// The bytes of display messages queued for `salsa frame`, which only the hub changes: what it
/// queues, and what the writer reports sent.
#[derive(Debug, Default)]
pub(crate) struct FrameQueue(u64);

impl FrameQueue {
    /// Adds `n`: the bytes queued if that crossed [`VIEWER_BACKPRESSURE_BYTES`] upwards.
    pub(crate) fn add(&mut self, n: u64) -> Option<u64> {
        let before = self.0;
        self.0 += n;
        (before < VIEWER_BACKPRESSURE_BYTES && self.0 >= VIEWER_BACKPRESSURE_BYTES)
            .then_some(self.0)
    }

    /// Whether the bytes queued are over [`VIEWER_BACKPRESSURE_BYTES`]: the adapter was told so.
    pub(crate) fn congested(&self) -> bool {
        self.0 >= VIEWER_BACKPRESSURE_BYTES
    }

    /// Takes away `n` the writer sent: the bytes queued if that crossed downwards.
    pub(crate) fn written(&mut self, n: u64) -> Option<u64> {
        let before = self.0;
        self.0 = self.0.saturating_sub(n);
        (before >= VIEWER_BACKPRESSURE_BYTES && self.0 < VIEWER_BACKPRESSURE_BYTES)
            .then_some(self.0)
    }
}

/// The next display's [`DisplayLink::id`].
static NEXT_LINK: AtomicU64 = AtomicU64::new(1);

/// The session's handle on its display processes.
pub(crate) struct DisplayLink {
    /// This display's number in the edge: a restart's display has a new one, and the events of
    /// a display stopped before (its failure, its writer's bytes) name theirs.
    pub(crate) id: u64,
    to_frame: mpsc::UnboundedSender<ToFrame>,
    to_encode: mpsc::UnboundedSender<ToEncode>,
    /// Bytes queued for `salsa frame`.
    pub(crate) frame_queue: FrameQueue,
    /// Its encoder: its own `salsa encode`, or the GPU broker.
    pub(crate) encoder: salsa_ipc::control::Encoder,
    /// Cancelled when the session stops, or the link does: a child of the session's.
    token: CancellationToken,
    /// Ends (`None`) once both monitors have returned: each process reaped, or given up on.
    stopped: mpsc::Receiver<()>,
}

/// What the tasks of one display process share.
struct Ctx {
    link: u64,
    session: String,
    supervisor: Supervisor,
    events: mpsc::Sender<Event>,
    closed: CancellationToken,
    /// Dropped as the monitor returns.
    _done: mpsc::Sender<()>,
}

#[cfg(test)]
impl DisplayLink {
    /// A link with no processes behind it, for tests of a hub: what goes to `salsa frame` and
    /// `salsa encode` comes out of the receivers.
    pub(crate) fn played() -> (
        Self,
        mpsc::UnboundedReceiver<ToFrame>,
        mpsc::UnboundedReceiver<ToEncode>,
    ) {
        let (to_frame, frame) = mpsc::unbounded_channel();
        let (to_encode, encode) = mpsc::unbounded_channel();
        let link = Self {
            id: NEXT_LINK.fetch_add(1, Ordering::Relaxed),
            to_frame,
            to_encode,
            frame_queue: FrameQueue::default(),
            encoder: salsa_ipc::control::Encoder::Process,
            token: CancellationToken::new(),
            stopped: mpsc::channel(1).1,
        };
        (link, frame, encode)
    }
}

impl DisplayLink {
    /// Starts both processes' tasks, in the session's `span`; `closed` is the session's token.
    pub(crate) fn start(
        spawned: SpawnedDisplay,
        session: &str,
        supervisor: &Supervisor,
        events: mpsc::Sender<Event>,
        closed: CancellationToken,
        span: &tracing::Span,
    ) -> Result<Self, String> {
        let frame = IpcSocket::from_owned(spawned.frame)
            .map_err(|e| format!("salsa frame's socket: {e}"))?;
        let encode = IpcSocket::from_owned(spawned.encode)
            .map_err(|e| format!("salsa encode's socket: {e}"))?;
        let (frame, encode) = (Arc::new(frame), Arc::new(encode));
        let (to_frame, frame_rx) = mpsc::unbounded_channel();
        let (to_encode, encode_rx) = mpsc::unbounded_channel();
        let token = closed.child_token();
        let (done, stopped) = mpsc::channel(1);
        let id = NEXT_LINK.fetch_add(1, Ordering::Relaxed);
        let ctx = || Ctx {
            link: id,
            session: session.to_owned(),
            supervisor: supervisor.clone(),
            events: events.clone(),
            closed: token.clone(),
            _done: done.clone(),
        };
        tokio::spawn(
            write_frame(frame.clone(), frame_rx, events.clone(), id).instrument(span.clone()),
        );
        tokio::spawn(write(encode.clone(), ENCODE_IPC_VERSION, encode_rx).instrument(span.clone()));
        let reader = tokio::spawn(
            read(
                frame,
                FRAME_IPC_VERSION,
                events.clone(),
                token.clone(),
                Event::Frame,
            )
            .instrument(span.clone()),
        );
        tokio::spawn(
            monitor(ctx(), ProcessKind::Frame, spawned.frame_exited, reader)
                .instrument(span.clone()),
        );
        let reader = tokio::spawn(
            read(
                encode,
                ENCODE_IPC_VERSION,
                events.clone(),
                token.clone(),
                Event::Encode,
            )
            .instrument(span.clone()),
        );
        tokio::spawn(
            monitor(ctx(), ProcessKind::Encode, spawned.encode_exited, reader)
                .instrument(span.clone()),
        );
        tracing::debug!(
            frame = spawned.pids.frame,
            encode = spawned.pids.encode,
            encoder = spawned.pids.encoder.name(),
            "display processes attached"
        );
        Ok(Self {
            id,
            to_frame,
            to_encode,
            frame_queue: FrameQueue::default(),
            encoder: spawned.pids.encoder,
            token,
            stopped,
        })
    }

    /// Stops this display alone (a lean session's demotion): both are asked to shut down, and
    /// killed after [`KILL_AFTER`]; nothing more of theirs reaches the session. The receiver
    /// ends once both have been reaped.
    pub(crate) fn stop(self) -> mpsc::Receiver<()> {
        self.shutdown();
        self.token.cancel();
        self.stopped
    }

    /// Queues a message for `salsa frame`. A closed queue means it is gone; its monitor reports
    /// that.
    pub(crate) fn frame(&self, message: ToFrame) {
        let _ = self.to_frame.send(message);
    }

    /// Queues a message for `salsa encode`.
    pub(crate) fn encode(&self, message: ToEncode) {
        let _ = self.to_encode.send(message);
    }

    /// Asks both to shut down. Their monitors kill them after [`KILL_AFTER`].
    pub(crate) fn shutdown(&self) {
        self.frame(ToFrame::Shutdown);
        self.encode(ToEncode::Shutdown);
    }
}

/// Sends our `IpcHello`, then the queue.
async fn write<T: Message>(
    ipc: Arc<IpcSocket>,
    version: u32,
    mut queue: mpsc::UnboundedReceiver<T>,
) {
    if let Err(e) = ipc.send_hello(version).await {
        tracing::debug!("IPC send failed: {e}");
        return;
    }
    while let Some(message) = queue.recv().await {
        if let Err(e) = ipc.send(&message).await {
            tracing::debug!("IPC send failed: {e}");
            return;
        }
    }
}

/// [`write`] for `salsa frame`, which reports each display batch's bytes to the hub as it goes
/// out: the hub takes them off the frame queue.
async fn write_frame(
    ipc: Arc<IpcSocket>,
    mut queue: mpsc::UnboundedReceiver<ToFrame>,
    events: mpsc::Sender<Event>,
    link: u64,
) {
    if let Err(e) = ipc.send_hello(FRAME_IPC_VERSION).await {
        tracing::debug!("IPC send failed: {e}");
        return;
    }
    while let Some(message) = queue.recv().await {
        let len = match &message {
            ToFrame::Display(batch) => batch.iter().map(|m| m.len() as u64).sum(),
            _ => 0,
        };
        if let Err(e) = ipc.send(&message).await {
            tracing::debug!("IPC send failed: {e}");
            return;
        }
        if len > 0
            && events
                .send(Event::FrameWritten { link, bytes: len })
                .await
                .is_err()
        {
            return;
        }
    }
}

/// Checks the peer's `IpcHello`, then forwards its messages as events until the socket ends. The
/// error is why it ended otherwise: a version mismatch or a bad message.
async fn read<T: Message + Send + 'static>(
    ipc: Arc<IpcSocket>,
    version: u32,
    events: mpsc::Sender<Event>,
    stopped: CancellationToken,
    event: fn(T) -> Event,
) -> Result<(), String> {
    ipc.recv_hello(version).await.map_err(|e| e.to_string())?;
    loop {
        match ipc.recv::<T>().await {
            // A stopped display's late messages aren't the session's any more.
            Ok(Some(_)) if stopped.is_cancelled() => {}
            Ok(Some(message)) => {
                if events.send(event(message)).await.is_err() {
                    return Ok(());
                }
            }
            Ok(None) => return Ok(()),
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Watches one display process. While the session runs, its exit or a broken IPC is a display
/// failure; once the session or the link stops, it waits for the exit ([`reaped`]). Either way
/// it returns, and so lets the link's [`DisplayLink::stop`] end, only once the process has been
/// reaped: the supervisor refuses a restart's new display processes until then.
async fn monitor(
    ctx: Ctx,
    kind: ProcessKind,
    mut exited: oneshot::Receiver<Exit>,
    mut reader: JoinHandle<Result<(), String>>,
) {
    // The failure, and the exit if it hasn't come yet.
    let (detail, exited) = tokio::select! {
        _ = ctx.closed.cancelled() => return reaped(&ctx, kind, exited).await,
        ended = &mut reader => match ended {
            Ok(Err(e)) => (format!("its IPC broke: {e}"), Some(exited)),
            // The socket closed: it exited, or is about to. Its status, if it comes soon.
            _ => match tokio::time::timeout(SETTLE, &mut exited).await {
                Ok(Ok(exit)) => (describe(exit), None),
                Ok(Err(_)) => ("it closed its IPC socket".into(), None),
                Err(_) => ("it closed its IPC socket".into(), Some(exited)),
            },
        },
        exit = &mut exited => {
            let _ = tokio::time::timeout(SETTLE, &mut reader).await;
            match exit {
                Ok(exit) => (describe(exit), None),
                Err(_) => ("the supervisor went away".into(), None),
            }
        }
    };
    if !ctx.closed.is_cancelled() {
        let _ = ctx
            .events
            .send(Event::DisplayFailed {
                link: ctx.link,
                process: kind,
                detail,
            })
            .await;
    }
    if let Some(exited) = exited {
        reaped(&ctx, kind, exited).await;
    }
}

/// Waits [`KILL_AFTER`] for the process's exit, then kills the display processes (not the
/// adapter, whose own monitor has its own) and waits as long again.
async fn reaped(ctx: &Ctx, kind: ProcessKind, mut exited: oneshot::Receiver<Exit>) {
    if tokio::time::timeout(KILL_AFTER, &mut exited).await.is_err() {
        tracing::warn!(
            process = kind.name(),
            "a display process didn't exit within {KILL_AFTER:?}; killing it"
        );
        ctx.supervisor.kill_display(&ctx.session);
        let _ = tokio::time::timeout(KILL_AFTER, &mut exited).await;
    }
}

fn describe(exit: Exit) -> String {
    match (exit.code, exit.signal) {
        (Some(code), _) => format!("it exited with status {code}"),
        (_, Some(signal)) => format!("it was killed by signal {signal}"),
        _ => "it exited".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A display process whose socket closes long before the supervisor reports its exit (a
    /// loaded host's reaping): its failure is told after [`SETTLE`], but the link's stop ends only
    /// once the exit comes. A restart waits for that stop before it asks for new display
    /// processes, which the supervisor refuses while it still counts the old one.
    #[tokio::test(start_paused = true)]
    async fn a_failed_process_holds_its_link_until_it_is_reaped() {
        let (edge_end, ours) = IpcSocket::pair().unwrap();
        let ours = IpcSocket::from_owned(ours).unwrap();
        let (supervisor, hello) = tokio::join!(
            Supervisor::connect(edge_end),
            ours.hello(salsa_ipc::Channel::Control)
        );
        hello.unwrap();
        let (events, mut failures) = mpsc::channel(1);
        let (done, mut stopped) = mpsc::channel(1);
        let (exit, exited) = oneshot::channel();
        let ctx = Ctx {
            link: 1,
            session: "s-0123456789abcdef01234567".into(),
            supervisor: supervisor.unwrap(),
            events,
            closed: CancellationToken::new(),
            _done: done,
        };
        // Its socket has closed.
        let reader = tokio::spawn(async { Ok(()) });
        tokio::spawn(monitor(ctx, ProcessKind::Frame, exited, reader));
        let failed = failures.recv().await.unwrap();
        assert!(matches!(
            failed,
            Event::DisplayFailed {
                link: 1,
                process: ProcessKind::Frame,
                ..
            }
        ));
        assert!(
            tokio::time::timeout(SETTLE, stopped.recv()).await.is_err(),
            "the link stopped before its process was reaped"
        );
        exit.send(Exit {
            code: Some(3),
            signal: None,
        })
        .unwrap();
        assert_eq!(stopped.recv().await, None);
    }

    /// What the hub queues and what the writer reports sent, interleaved
    /// in any order, give the adapter congested and clear crossings that alternate, in the order
    /// they happen, and end clear once everything is sent.
    #[test]
    fn frame_queue_backpressure_keeps_its_order() {
        const T: u64 = VIEWER_BACKPRESSURE_BYTES;
        // Batches the hub queues; the writer sends them in order.
        let batches = [
            T / 2,
            T / 2,
            10,
            T,
            1,
            T / 4,
            3 * T,
            7,
            T / 3,
            T / 3,
            T / 3,
            2,
        ];
        // Interleavings: after each batch queued, how many of the queued batches the writer
        // reports sent (as many as it can, none, one at a time, in bursts).
        let mut seed = 7u32;
        for round in 0..200 {
            let mut q = FrameQueue::default();
            let mut crossings = Vec::new();
            let mut sent = 0;
            for (i, &len) in batches.iter().enumerate() {
                if let Some(queued) = q.add(len) {
                    assert!(queued >= T);
                    crossings.push(true);
                }
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let drain = match round % 3 {
                    0 => i + 1 - sent,
                    1 => usize::from(seed.is_multiple_of(2)).min(i + 1 - sent),
                    _ => (seed as usize % 3).min(i + 1 - sent),
                };
                for _ in 0..drain {
                    if let Some(queued) = q.written(batches[sent]) {
                        assert!(queued < T);
                        crossings.push(false);
                    }
                    sent += 1;
                }
            }
            while sent < batches.len() {
                if let Some(queued) = q.written(batches[sent]) {
                    assert!(queued < T);
                    crossings.push(false);
                }
                sent += 1;
            }
            assert!(!crossings.is_empty(), "round {round}: no crossing");
            for pair in crossings.windows(2) {
                assert_ne!(pair[0], pair[1], "round {round}: {crossings:?}");
            }
            assert_eq!(
                crossings.first(),
                Some(&true),
                "round {round}: {crossings:?}"
            );
            assert_eq!(crossings.last(), Some(&false), "round {round}: ends clear");
            assert_eq!(q.0, 0);
        }
    }
}
