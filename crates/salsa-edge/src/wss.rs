//! A WSS connection's sending (`docs/design/transport.md` §3; `crates/salsa-proto/README.md` §3):
//! what [`crate::swp`]'s connection sends over a WebSocket goes through a writer task of its own,
//! which orders it by channel, cuts it into chunks, and keeps its socket's unsent bytes few, all at
//! the viewer's link's rate.
//!
//! - **The scheduler** ([`Scheduler`]): channels 0–15 (control, input, feedback, the terminal, the
//!   cursor, the clipboard, sound) go in the order they were sent, strictly ahead of the bulk
//!   channels (16 up: display, video, files). Those share what is left by deficit round robin, by
//!   [`weight`], each in its own order. It is WebTransport's order (README §3a), where 0–15 share
//!   the main stream at a higher priority than each bulk channel's own stream.
//! - **Chunks:** a bulk message goes as frames of at most [`chunk`] bytes (the rate × 2 ms, 1–16
//!   KB), each its own WebSocket message, so a message on 0–15 waits behind one chunk, not a whole
//!   access unit. Messages on 0–15 queued together go as one WebSocket message.
//! - **The socket** holds at most [`notsent_lowat`] bytes unsent (the rate × 5 ms, at least 4 KB):
//!   `TCP_NOTSENT_LOWAT`, set as the rate moves, on a handle to the connection's own socket that
//!   the accept loop keeps ([`Tcp`]). What the link can't take waits in the scheduler, where it is
//!   still ordered, and in the hub's gauge, which counts a bulk message until its last chunk is
//!   written.
//! - **The rate** ([`WssLink::rate`]) is what the hub knows of the viewer's link: the native rung's
//!   target, or a passthrough primary's capacity. Without either, the sizes are
//!   [`UNKNOWN_BPS`]'s.
//! - **An attachment's end** ([`Item::EndBulk`]): what it queued on the bulk channels goes before
//!   anything on 0–15 sent after the end, such as its `Closed`, after which a client refuses its
//!   channels (README §4), or the next attachment's `Opened`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message as WsMessage};
use futures_util::{Sink, SinkExt};
use salsa_proto::channel::{DISPLAY, VIDEO};
use salsa_proto::frame::{FLAG_MORE, encode_frame};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep_until};
use tokio_util::task::AbortOnDropHandle;

use crate::hub;

/// The rate × this is a chunk.
pub(crate) const CHUNK_SPAN: Duration = Duration::from_millis(2);
/// The least chunk: under 4 Mbit/s every chunk is this.
pub(crate) const CHUNK_MIN: usize = 1024;
/// The largest chunk: from 64 Mbit/s up every chunk is this.
pub(crate) const CHUNK_MAX: usize = 16 * 1024;
/// The rate × this is what the socket holds unsent.
pub(crate) const LOWAT_SPAN: Duration = Duration::from_millis(5);
/// The least the socket holds unsent: under 6.5 Mbit/s it is this.
pub(crate) const LOWAT_MIN: u32 = 4096;
/// The rate a link is sized by while the hub knows nothing of it (a terminal's, a watcher's, a
/// passthrough primary's before its first sample): the native rung's highest rate, where its rate
/// control starts too. A 4 KB chunk and 10 KB unsent.
pub(crate) const UNKNOWN_BPS: u32 = hub::rate::MAX_BPS;

/// The bytes `bps` carries in `span`.
fn bytes_in(bps: u32, span: Duration) -> u64 {
    let bps = if bps == 0 { UNKNOWN_BPS } else { bps };
    u64::from(bps) * span.as_micros() as u64 / 8 / 1_000_000
}

/// The largest frame a bulk message is cut into at `bps` (0: unknown).
pub(crate) fn chunk(bps: u32) -> usize {
    (bytes_in(bps, CHUNK_SPAN) as usize).clamp(CHUNK_MIN, CHUNK_MAX)
}

/// The socket's `TCP_NOTSENT_LOWAT` at `bps` (0: unknown).
pub(crate) fn notsent_lowat(bps: u32) -> u32 {
    u32::try_from(bytes_in(bps, LOWAT_SPAN))
        .unwrap_or(u32::MAX)
        .max(LOWAT_MIN)
}

/// A bulk channel's share of the link against the others': the picture's and sound's channels
/// four times another's (a file's), so a transfer takes a share without starving what a person
/// watches.
pub(crate) fn weight(channel: u64) -> usize {
    match channel {
        DISPLAY | VIDEO => 4,
        _ => 1,
    }
}

/// A handle to a TCP connection's socket that the accept loop keeps (a duplicate of its fd), for
/// its WSS connection to set the socket's options as its link's rate moves. A request the edge
/// carries for another node has none: its socket is the link between the nodes.
///
/// With it comes what the accept loop measured of the link: its TLS handshake's round trip
/// ([`crate::accept_tls`]), where the edge ended its TLS.
#[derive(Clone, Debug)]
pub(crate) struct Tcp(pub(crate) Arc<socket2::Socket>, pub(crate) Option<Duration>);

impl Tcp {
    /// A handle to `tcp`'s socket, or `None` when its fd can't be duplicated (logged).
    pub(crate) fn of(tcp: &tokio::net::TcpStream) -> Option<Self> {
        use std::os::fd::AsFd;
        match tcp.as_fd().try_clone_to_owned() {
            Ok(fd) => Some(Self(Arc::new(socket2::Socket::from(fd)), None)),
            Err(e) => {
                tracing::debug!(error = %e, "keeping a handle to a TCP socket failed");
                None
            }
        }
    }
}

/// What a WSS connection and its session's hub share of its link.
#[derive(Debug, Default)]
pub(crate) struct WssLink {
    /// What the hub knows of the link's rate, bits a second; 0 for nothing.
    pub(crate) rate: AtomicU32,
    /// The socket's `TCP_NOTSENT_LOWAT` as the writer last set it; 0 before it did, or without a
    /// socket of its own.
    lowat: AtomicU32,
}

impl WssLink {
    /// The dev stats' part of `link`: the rate (null unknown), the chunk,
    /// and the socket's unsent bytes (null without a socket of its own).
    pub(crate) fn json(&self) -> serde_json::Value {
        let rate = self.rate.load(Ordering::Relaxed);
        let lowat = self.lowat.load(Ordering::Relaxed);
        serde_json::json!({
            "rate": (rate > 0).then_some(rate),
            "chunk": chunk(rate),
            "notsent_lowat": (lowat > 0).then_some(lowat),
        })
    }

    /// Sets `tcp`'s `TCP_NOTSENT_LOWAT` for `bps`, if it isn't set so already.
    fn keep(&self, tcp: &Tcp, bps: u32) {
        let lowat = notsent_lowat(bps);
        if self.lowat.swap(lowat, Ordering::Relaxed) == lowat {
            return;
        }
        if let Err(e) = tcp.0.set_tcp_notsent_lowat(lowat) {
            tracing::debug!(error = %e, lowat, "setting TCP_NOTSENT_LOWAT failed");
        }
    }
}

/// What the connection gives its writer.
pub(crate) enum Item {
    /// Whole frames of channels 0–15; `written` hears once the socket has taken them.
    Wire(Vec<u8>, Option<oneshot::Sender<()>>),
    /// A message's body on a bulk channel, not yet framed; `len` is what it counts in the
    /// viewer's queue, and `timed` a passthrough batch's gateway time, which ends with its last
    /// chunk.
    Bulk {
        channel: u64,
        body: Vec<u8>,
        len: u64,
        timed: Option<hub::Timed>,
    },
    /// The attachment ended: what it queued on the bulk channels goes before what follows.
    EndBulk,
    /// The close frame, after everything else: the last thing written.
    Close(CloseFrame),
}

enum Main {
    Wire(Vec<u8>, Option<oneshot::Sender<()>>),
    /// An attachment's end: bulk messages of this generation and earlier go first.
    End(u64),
    Close(CloseFrame),
}

/// A bulk message, and how much of its body has gone.
struct Bulk {
    generation: u64,
    body: Vec<u8>,
    at: usize,
    len: u64,
    timed: Option<hub::Timed>,
}

/// A bulk channel's messages, and its deficit: the bytes it may still send this turn.
#[derive(Default)]
struct Lane {
    queue: VecDeque<Bulk>,
    deficit: usize,
}

/// The next WebSocket message to write.
pub(crate) enum Out {
    /// Whole frames of channels 0–15, and who hears they were written.
    Wire(Vec<u8>, Vec<oneshot::Sender<()>>),
    /// One frame of a bulk message; with `done` its last, and what it counted and timed.
    Chunk {
        wire: Vec<u8>,
        done: Option<(u64, Option<hub::Timed>)>,
    },
    Close(CloseFrame),
}

/// The order a WSS connection's messages go in ([the module](self)).
#[derive(Default)]
pub(crate) struct Scheduler {
    main: VecDeque<Main>,
    lanes: BTreeMap<u64, Lane>,
    /// The bulk channels with a message queued, in their turns: the first is the one sending.
    ring: VecDeque<u64>,
    /// Attachments ended so far.
    generation: u64,
}

impl Scheduler {
    pub(crate) fn push(&mut self, item: Item) {
        match item {
            Item::Wire(wire, written) => self.main.push_back(Main::Wire(wire, written)),
            Item::Close(frame) => self.main.push_back(Main::Close(frame)),
            Item::Bulk {
                channel,
                body,
                len,
                timed,
            } => {
                let lane = self.lanes.entry(channel).or_default();
                if lane.queue.is_empty() {
                    self.ring.push_back(channel);
                }
                lane.queue.push_back(Bulk {
                    generation: self.generation,
                    body,
                    at: 0,
                    len,
                    timed,
                });
            }
            Item::EndBulk => {
                self.main.push_back(Main::End(self.generation));
                self.generation += 1;
            }
        }
    }

    /// The next message to write, with chunks of at most `chunk` bytes of a bulk body.
    pub(crate) fn next(&mut self, chunk: usize) -> Option<Out> {
        loop {
            match self.main.front() {
                Some(Main::Wire(..)) => return Some(self.wire(chunk)),
                Some(&Main::End(generation)) => {
                    if let Some(out) = self.chunk(chunk, Some(generation)) {
                        return Some(out);
                    }
                    self.main.pop_front();
                }
                Some(Main::Close(_)) => {
                    // After the bulk channels' last, as after an attachment's end.
                    if let Some(out) = self.chunk(chunk, None) {
                        return Some(out);
                    }
                    let Some(Main::Close(frame)) = self.main.pop_front() else {
                        unreachable!("the front was a close");
                    };
                    return Some(Out::Close(frame));
                }
                None => return self.chunk(chunk, None),
            }
        }
    }

    /// The frames on 0–15 at the front: one entry, and those after it while they fit in `chunk`.
    fn wire(&mut self, chunk: usize) -> Out {
        let Some(Main::Wire(mut wire, written)) = self.main.pop_front() else {
            unreachable!("the front was frames");
        };
        let mut told: Vec<_> = written.into_iter().collect();
        while let Some(Main::Wire(next, _)) = self.main.front()
            && wire.len() + next.len() <= chunk
        {
            let Some(Main::Wire(next, written)) = self.main.pop_front() else {
                unreachable!("the front was frames");
            };
            wire.extend_from_slice(&next);
            told.extend(written);
        }
        Out::Wire(wire, told)
    }

    /// The next chunk of a bulk channel, of generation `upto` or earlier when given: deficit round
    /// robin, a turn's quantum `chunk` × the channel's [`weight`].
    fn chunk(&mut self, chunk: usize, upto: Option<u64>) -> Option<Out> {
        // Each lane is passed over twice at most: once to earn its quantum, once to spend it.
        for _ in 0..=2 * self.ring.len() {
            let &channel = self.ring.front()?;
            let lane = self.lanes.get_mut(&channel)?;
            let head = lane.queue.front_mut()?;
            if upto.is_some_and(|g| head.generation > g) {
                // The next attachment's: it waits for the end before it.
                self.ring.rotate_left(1);
                continue;
            }
            let piece = chunk.min(head.body.len() - head.at);
            if lane.deficit < piece {
                lane.deficit += chunk * weight(channel);
                self.ring.rotate_left(1);
                continue;
            }
            lane.deficit -= piece;
            let end = head.at + piece;
            let more = end < head.body.len();
            let mut wire = Vec::with_capacity(piece + 16);
            let flags = if more { FLAG_MORE } else { 0 };
            encode_frame(channel, flags, &head.body[head.at..end], &mut wire);
            head.at = end;
            let mut done = None;
            if !more {
                let sent = lane.queue.pop_front()?;
                done = Some((sent.len, sent.timed));
                if lane.queue.is_empty() {
                    lane.deficit = 0;
                    self.ring.pop_front();
                }
            }
            return Some(Out::Chunk { wire, done });
        }
        None
    }
}

/// A WSS connection's writer: the connection's end.
pub(crate) struct Writer {
    queue: mpsc::UnboundedSender<Item>,
    task: AbortOnDropHandle<()>,
    /// With an injected latency, the task that writes each message when it is due.
    delayed: Option<AbortOnDropHandle<()>>,
    pub(crate) link: Arc<WssLink>,
    /// Payload bytes of bulk messages written whole.
    taken: mpsc::UnboundedReceiver<u64>,
    /// Kept, so that `taken` never ends.
    _taken_by: mpsc::UnboundedSender<u64>,
}

impl Writer {
    /// A writer for `sink`, a WebSocket's sending half. With an injected latency (`?dev_latency_ms`)
    /// each message is written that long after the scheduler gave it; `tcp` is the
    /// connection's socket, when it has its own.
    pub(crate) fn new<S>(sink: S, latency: Duration, tcp: Option<Tcp>) -> Self
    where
        S: Sink<WsMessage> + Unpin + Send + 'static,
    {
        let (queue, queued) = mpsc::unbounded_channel();
        let (taken_by, taken) = mpsc::unbounded_channel();
        let link = Arc::new(WssLink::default());
        let (task, delayed) = if latency.is_zero() {
            let task = write(sink, queued, link.clone(), tcp, taken_by.clone());
            (tokio::spawn(task), None)
        } else {
            let (due, mut dues) = mpsc::unbounded_channel::<(Instant, WsMessage)>();
            let mut sink = sink;
            let delayed = tokio::spawn(async move {
                while let Some((at, message)) = dues.recv().await {
                    sleep_until(at).await;
                    if sink.send(message).await.is_err() {
                        break;
                    }
                }
            });
            let later = Box::pin(futures_util::sink::unfold(
                due,
                move |due, message| async move {
                    due.send((Instant::now() + latency, message))
                        .map_err(|_| ())?;
                    Ok::<_, ()>(due)
                },
            ));
            let task = write(later, queued, link.clone(), tcp, taken_by.clone());
            (tokio::spawn(task), Some(AbortOnDropHandle::new(delayed)))
        };
        Self {
            queue,
            task: AbortOnDropHandle::new(task),
            delayed,
            link,
            taken,
            _taken_by: taken_by,
        }
    }

    /// Sends `wire`, whole frames of channels 0–15, after what is queued on them and ahead of the
    /// bulk channels; returns once the socket has taken it, as a write inline would.
    pub(crate) async fn send(&self, wire: Vec<u8>) -> Result<(), ()> {
        self.send_with(wire, Vec::new()).await
    }

    /// [`Self::send`] of `wire` (none if empty), with `bulk`'s messages ([`Item::Bulk`]) queued
    /// after it: a batch's frames on 0–15 go ahead of its bulk messages, however soon the writer
    /// looks. [`Self::taken`] gives each bulk message's `len` once its last chunk is written.
    pub(crate) async fn send_with(&self, wire: Vec<u8>, bulk: Vec<Item>) -> Result<(), ()> {
        let mut heard = None;
        if !wire.is_empty() {
            let (written, rx) = oneshot::channel();
            heard = Some(rx);
            self.queue
                .send(Item::Wire(wire, Some(written)))
                .map_err(|_| ())?;
        }
        for item in bulk {
            self.queue.send(item).map_err(|_| ())?;
        }
        match heard {
            Some(heard) => heard.await.map_err(|_| ()),
            None => Ok(()),
        }
    }

    /// The attachment ended ([`Item::EndBulk`]).
    pub(crate) fn end_bulk(&self) {
        let _ = self.queue.send(Item::EndBulk);
    }

    /// The payload bytes of the next bulk message written whole. Cancel-safe.
    pub(crate) async fn taken(&mut self) -> u64 {
        match self.taken.recv().await {
            Some(len) => len,
            None => std::future::pending().await,
        }
    }

    /// Writes `frame` after everything queued, and waits until it is.
    pub(crate) async fn close(self, frame: CloseFrame) {
        let Self {
            queue,
            task,
            delayed,
            ..
        } = self;
        if queue.send(Item::Close(frame)).is_err() {
            return;
        }
        drop(queue);
        let _ = task.await;
        if let Some(delayed) = delayed {
            let _ = delayed.await;
        }
    }
}

/// Writes what the connection queues, in the scheduler's order, until the queue closes and is
/// written or the close frame is; reports each bulk message written whole on `taken`.
async fn write<S>(
    mut sink: S,
    mut queued: mpsc::UnboundedReceiver<Item>,
    link: Arc<WssLink>,
    tcp: Option<Tcp>,
    taken: mpsc::UnboundedSender<u64>,
) where
    S: Sink<WsMessage> + Unpin,
{
    let mut scheduler = Scheduler::default();
    loop {
        while let Ok(item) = queued.try_recv() {
            scheduler.push(item);
        }
        let bps = link.rate.load(Ordering::Relaxed);
        if let Some(tcp) = &tcp {
            link.keep(tcp, bps);
        }
        let Some(out) = scheduler.next(chunk(bps)) else {
            match queued.recv().await {
                Some(item) => {
                    scheduler.push(item);
                    continue;
                }
                None => return,
            }
        };
        match out {
            Out::Wire(wire, told) => {
                if sink.send(WsMessage::Binary(wire.into())).await.is_err() {
                    return;
                }
                for written in told {
                    let _ = written.send(());
                }
            }
            Out::Chunk { wire, done } => {
                if sink.send(WsMessage::Binary(wire.into())).await.is_err() {
                    return;
                }
                if let Some((len, timed)) = done {
                    if let Some(timed) = timed {
                        timed.done();
                    }
                    let _ = taken.send(len);
                }
            }
            Out::Close(frame) => {
                let _ = sink.send(WsMessage::Close(Some(frame))).await;
                return;
            }
        }
    }
}
