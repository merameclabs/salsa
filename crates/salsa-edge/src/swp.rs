//! One SWP connection, over a WebSocket or a WebTransport session: the ticketed handshake, the
//! heartbeat, the close codes, and its one attachment to a session (`Open`, `Join` or `Resume` …
//! `Closed`), with the terminal channel, or a desktop's input, cursor and display channels.
//! `crates/salsa-proto/README.md` §7 and §7a are the reference; sessions themselves live in
//! [`crate::hub`], beyond any one connection.
//!
//! The two transports differ only in [`Socket`] (README §3a): a WebSocket
//! carries every frame in one order, and a WebTransport session carries channels 0–15 on its main
//! stream and each channel from 16 up on a unidirectional stream of its own. The handshake, the
//! ticket's checks and the session logic are the same code for both.
//!
//! The connection acts for its ticket's principal, and for nothing else: `Hello`
//! carries the ticket, which is checked and spent; `Challenge` and `Proof` show that the client
//! holds the ticket's key; only then comes `Welcome`.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message as WsMessage, WebSocket};
use futures_util::StreamExt;
use futures_util::stream::SplitStream;
use salsa_ipc::layout::KeyboardLayout;
use salsa_ipc::{
    ClipBytes, ClipText, KeyAction, KeyInput, MouseAction, MouseButton, MouseInput, PointerInput,
    RichClip, ToAdapter, WheelStep,
};
use salsa_proto::DecodeError;
use salsa_proto::channel::{
    AUDIO, CLIPBOARD, CONTROL, DISPLAY, FEEDBACK, FIRST_DYNAMIC, INPUT, TERMINAL, VIDEO,
};
use salsa_proto::clipboard::{ClipboardMessage, MAX_RICH, MAX_TEXT};
use salsa_proto::control::{
    AuthAnswer, Challenge, ClientMode, Closed, ControlMessage, Egress, Hello, MAX_TERMINAL_SIZE,
    Proof, Role, Welcome,
};
use salsa_proto::feedback::FeedbackMessage;
use salsa_proto::frame::{Frame, Reassembler, StreamDecoder, decode_frames, encode_message};
use salsa_proto::input::{InputMessage, Wheel};
use salsa_proto::terminal::{
    self, DEFAULT_CELL_PX, DEFAULT_THEME, MAX_CLIPBOARD, MAX_PASTE, TerminalMessage, mods,
};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep_until, timeout};
use tokio_util::sync::CancellationToken;
use tokio_util::task::AbortOnDropHandle;
use tracing::Instrument;
use zeroize::Zeroizing;

use salsa_control::Principal;
use salsa_control::ticket::{
    Attachment, Reason, Refused, TRANSPORT_WEBTRANSPORT, TRANSPORT_WSS, Ticket, pop_input,
};
use web_transport_quinn as wt;

use crate::AppState;
use crate::dgram::{self, PointerRule};
use crate::hub::{self, Attach, ConnEvent, Gauge, Hub, Link};
use crate::pack::Packer;
use salsa_control::inventory::TargetKind;

/// The close codes: a WebSocket's, and over WebTransport the session's.
pub mod close_code {
    pub const NORMAL: u16 = 1000;
    pub const GOING_AWAY: u16 = 1001;
    pub const PROTOCOL_ERROR: u16 = 4000;
    pub const UNSUPPORTED_VERSION: u16 = 4001;
    pub const HEARTBEAT_TIMEOUT: u16 = 4002;
    pub const TICKET_REFUSED: u16 = 4003;
    /// The sign-in whose launch made the ticket ended (a sign-out, its expiry): the connection
    /// detaches, and its session lingers for a resume.
    pub const SIGNED_OUT: u16 = 4004;
    /// Planned maintenance: the session moves to another edge of the server, which the page
    /// resumes it on at once (the supervisor's `HandOver`).
    pub const MOVED: u16 = 4005;
    pub const NO_HELLO: u16 = 4008;
}

/// The largest control message the edge reassembles. Control messages are small; the 16 MiB
/// protocol limit is for bulk channels.
pub const CONTROL_MESSAGE_LIMIT: usize = 64 * 1024;

/// The largest terminal message the edge reassembles: a `Paste` of [`MAX_PASTE`] bytes, plus its
/// header and `seq`.
pub const TERMINAL_MESSAGE_LIMIT: usize = MAX_PASTE + 32;
const _: () = assert!(MAX_CLIPBOARD == MAX_PASTE);

/// The largest input-channel message the edge reassembles.
pub const INPUT_MESSAGE_LIMIT: usize = 64 * 1024;

/// The largest feedback message (channel 2): a `Presented` is a few bytes.
pub const FEEDBACK_MESSAGE_LIMIT: usize = 1024;

/// The largest clipboard-channel message the edge reassembles: a `Rich` at its largest, which
/// is more than a `Text` of [`MAX_TEXT`] bytes with its header.
pub const CLIPBOARD_MESSAGE_LIMIT: usize = MAX_RICH;
const _: () = assert!(MAX_TEXT == salsa_ipc::MAX_CLIPBOARD_TEXT as usize);

/// The desktop an rdp target asks its server for without `Open.size`.
const DEFAULT_RDP_SIZE: [u16; 2] = [1024, 768];

/// A WebSocket message is read only while the session hub's queue has room for this many
/// commands, so a slow adapter pauses input without stopping output or heartbeats.
const INPUT_ROOM: usize = 64;

/// A viewer's dropped `Key`, `Paste` and `Resize` get at most one `not_controller` per this.
const NOT_CONTROLLER_INTERVAL: Duration = Duration::from_secs(1);

/// A peer that sends nothing for this many heartbeat intervals is gone.
const MISSED_HEARTBEATS: u32 = 3;

/// How long to wait for the peer's half of the closing handshake.
const CLOSE_LINGER: Duration = Duration::from_millis(500);

/// Why a connection ends.
#[derive(Debug)]
enum End {
    /// Close with this code and reason.
    Close(u16, String),
    /// The peer closed or the socket failed; nothing more to send.
    Gone,
}

impl End {
    fn close(code: u16, reason: impl Into<String>) -> Self {
        Self::Close(code, reason.into())
    }

    fn protocol(reason: impl Into<String>) -> Self {
        Self::close(close_code::PROTOCOL_ERROR, reason)
    }
}

/// The most `?dev_latency_ms` can be.
pub const MAX_DEV_LATENCY_MS: u64 = 1000;

/// The connection's injected latency from the upgrade request's query:
/// `dev_latency_ms`, a decimal integer from 0 to [`MAX_DEV_LATENCY_MS`], honoured only by
/// `salsa serve --dev`. Absent is 0; any other value is an error (HTTP 400). Other parameters are
/// ignored.
pub(crate) fn dev_latency(query: Option<&str>, dev: bool) -> Result<Duration, ()> {
    if !dev {
        return Ok(Duration::ZERO);
    }
    let value = query
        .unwrap_or("")
        .split('&')
        .find_map(|pair| pair.strip_prefix("dev_latency_ms="));
    let Some(value) = value else {
        return Ok(Duration::ZERO);
    };
    if value.is_empty() || value.len() > 4 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(());
    }
    match value.parse::<u64>() {
        Ok(ms) if ms <= MAX_DEV_LATENCY_MS => Ok(Duration::from_millis(ms)),
        _ => Err(()),
    }
}

/// Whether the upgrade request's query asks for the connection's `Challenge` ahead of `Hello`:
/// `challenge=early` (README §7). Any other value, like no parameter, asks for none.
pub(crate) fn early_challenge(query: Option<&str>) -> bool {
    query
        .unwrap_or("")
        .split('&')
        .any(|pair| pair == "challenge=early")
}

/// A connection's nonce for its proof of possession: 32 fresh random bytes.
fn fresh_nonce() -> [u8; 32] {
    let mut nonce = [0u8; 32];
    getrandom::fill(&mut nonce).expect("the OS random number generator works");
    nonce
}

/// A `Challenge` with `nonce`, as the control channel's one frame.
fn challenge_wire(nonce: [u8; 32]) -> Vec<u8> {
    let mut wire = Vec::new();
    encode_message(
        CONTROL,
        &ControlMessage::Challenge(Challenge { nonce }).encode(),
        &mut wire,
    );
    wire
}

/// The connection's transport: a WebSocket, or a WebTransport session's streams.
enum Socket {
    Ws(WsSocket),
    Streams(Box<Streams>),
}

/// A WebSocket: its receiving half, and its sending half's writer ([`crate::wss`]), which orders
/// what is sent by channel and cuts the bulk channels' messages into chunks.
///
/// `first` is a message already read (the `Hello` read to see where its session
/// is), which [`ws_frames`] gives before any other.
struct WsSocket {
    stream: SplitStream<WebSocket>,
    writer: crate::wss::Writer,
    first: Option<WsMessage>,
    /// The link's round trip, where the accept loop measured one ([`crate::wss::Tcp`]), with
    /// the injected latency.
    trip: Option<Duration>,
}

impl WsSocket {
    fn new(
        socket: WebSocket,
        latency: Duration,
        first: Option<WsMessage>,
        tcp: Option<crate::wss::Tcp>,
    ) -> Self {
        let (sink, stream) = socket.split();
        Self {
            stream,
            trip: tcp
                .as_ref()
                .and_then(|tcp| tcp.1)
                .map(|trip| trip + latency),
            writer: crate::wss::Writer::new(sink, latency, tcp),
            first,
        }
    }
}

/// The next frames the client sent in one WebSocket message: `first`, if it is there, else the
/// stream's next. Cancel-safe.
///
/// A control message may hold a prompt's answers, so the frames are zeroized as they drop. The
/// WebSocket library's own read buffer can't be reached, as russh's copies can't.
async fn ws_frames(
    first: &mut Option<WsMessage>,
    stream: &mut SplitStream<WebSocket>,
) -> Result<Zeroizing<Vec<Frame>>, End> {
    let next = match first.take() {
        Some(first) => Some(Ok(first)),
        None => stream.next().await,
    };
    let data = match next {
        Some(Ok(WsMessage::Binary(data))) => data,
        Some(Ok(WsMessage::Text(_))) => {
            return Err(End::protocol("text messages are not allowed"));
        }
        Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_))) => return Ok(Zeroizing::default()),
        Some(Ok(WsMessage::Close(frame))) => {
            tracing::debug!(?frame, "peer closed");
            return Err(End::Gone);
        }
        Some(Err(e)) => {
            tracing::debug!(error = %e, "WebSocket error");
            return Err(End::Gone);
        }
        None => return Err(End::Gone),
    };
    decode_frames(&data)
        .map(Zeroizing::new)
        .map_err(|e| End::protocol(format!("bad frame: {e}")))
}

impl WsSocket {
    /// Sends the close frame, after everything already sent, then waits, briefly, for the
    /// peer's.
    async fn close(self, code: u16, reason: String) {
        let Self {
            mut stream, writer, ..
        } = self;
        let frame = CloseFrame {
            code,
            reason: reason.into(),
        };
        writer.close(frame).await;
        // Let the peer finish the closing handshake, briefly.
        let _ = timeout(CLOSE_LINGER, async {
            while let Some(Ok(message)) = stream.next().await {
                if matches!(message, WsMessage::Close(_)) {
                    break;
                }
            }
        })
        .await;
    }
}

impl Socket {
    /// The transport's name in the PoP input and the log: the one this connection came on.
    fn transport(&self) -> &'static str {
        match self {
            Self::Ws(_) => TRANSPORT_WSS,
            Self::Streams(_) => TRANSPORT_WEBTRANSPORT,
        }
    }

    /// The link's round trip, where the edge measured one: a WSS connection's TLS handshake's
    /// ([`crate::accept_tls`]; none where another ended its TLS, or it has none), and quinn's
    /// smoothed one for a WebTransport session's path, as last read; each with the injected
    /// latency.
    fn trip(&self) -> Option<Duration> {
        match self {
            Self::Ws(ws) => ws.trip,
            Self::Streams(streams) => streams.path.trip().map(|trip| trip + streams.latency),
        }
    }

    /// Sends `wire`, whole frames of channels below 16, in the order of the calls: one WebSocket
    /// message, or the main stream's next bytes.
    async fn send(&mut self, wire: Vec<u8>) -> Result<(), ()> {
        match self {
            Self::Ws(ws) => ws.writer.send(wire).await,
            Self::Streams(streams) => streams.send_main(wire).await,
        }
    }

    /// Sends a desktop's batch, each message on its channel: what is for channels below 16 at
    /// once, and the rest queued, for each channel's own stream on a WebTransport session (README
    /// §3a), or for the WebSocket's writer to send in chunks ([`crate::wss`]).
    ///
    /// Returns how many of the payloads' bytes have reached the transport; the bulk channels'
    /// follow through [`Incoming::Taken`].
    ///
    /// A `timed` batch's gateway time ends when the transport takes its display channel's bytes,
    /// or its other ones' when it has none.
    async fn send_batch(
        &mut self,
        messages: &[(u64, Vec<u8>)],
        mut timed: Option<hub::Timed>,
        mut packer: Option<&mut Packer>,
    ) -> Result<u64, ()> {
        let mut wire = Vec::new();
        let mut sent = 0;
        // A WebSocket's bulk messages, queued after the batch's frames on 0–15.
        let mut bulk = Vec::new();
        let last_display = messages.iter().rposition(|(c, _)| *c == DISPLAY);
        // What goes on the wire, in the batch's order: each message as it is or packed; and,
        // for a client that unpacks many from one `Packed`, the display payloads that stand
        // one after another packed together ([`Packer::pack_many`]).
        struct Item<'a> {
            channel: u64,
            body: std::borrow::Cow<'a, [u8]>,
            /// A packed message is counted as its payloads: the queue, the pacer and the
            /// link's rate all count what the hub sent.
            len: u64,
            /// It holds the batch's last display message: the batch's gateway time goes with it.
            last: bool,
        }
        let pack_error = |e: std::io::Error| {
            tracing::error!(error = %e, "packing a display message");
        };
        let mut items: Vec<Item<'_>> = Vec::with_capacity(messages.len());
        let mut i = 0;
        while i < messages.len() {
            let (channel, payload) = &messages[i];
            let packs = |m: &(u64, Vec<u8>)| m.0 == DISPLAY && Packer::packs(&m.1);
            if packer.as_deref().is_some_and(Packer::takes_many) && packs(&messages[i]) {
                // The run of such payloads from here, within what one `Packed` holds.
                let (mut end, mut bytes) = (i, 0);
                while end < messages.len()
                    && packs(&messages[end])
                    && bytes + messages[end].1.len() + 4 <= crate::pack::MANY_BYTES
                    && end - i < salsa_proto::display::MAX_PACKED as usize
                {
                    bytes += messages[end].1.len() + 4;
                    end += 1;
                }
                if end - i >= 2 {
                    let run: Vec<&[u8]> = messages[i..end].iter().map(|m| &m.1[..]).collect();
                    let p = packer.as_deref_mut().expect("checked");
                    items.push(Item {
                        channel: *channel,
                        body: p.pack_many(&run).map_err(pack_error)?.into(),
                        len: run.iter().map(|m| m.len() as u64).sum(),
                        last: last_display.is_some_and(|last| (i..end).contains(&last)),
                    });
                    i = end;
                    continue;
                }
            }
            let packed = match packer.as_deref_mut() {
                Some(p) if *channel == DISPLAY => p.pack(payload).map_err(pack_error)?,
                _ => None,
            };
            items.push(Item {
                channel: *channel,
                body: packed.map_or(payload[..].into(), Into::into),
                len: payload.len() as u64,
                last: Some(i) == last_display,
            });
            i += 1;
        }
        for Item {
            channel,
            body,
            len,
            last,
        } in items
        {
            // Left where it is by the messages before the last: a batch whose `Taken` never comes
            // reads as a link that takes nothing.
            let its_timed = |timed: &mut Option<hub::Timed>| timed.take_if(|_| last);
            match self {
                Self::Ws(_) if channel >= FIRST_DYNAMIC => {
                    bulk.push(crate::wss::Item::Bulk {
                        channel,
                        body: body.into_owned(),
                        len,
                        timed: its_timed(&mut timed),
                    });
                }
                Self::Streams(streams) if channel >= FIRST_DYNAMIC => {
                    if channel == VIDEO {
                        streams.frames_behind();
                    }
                    let mut bulk = Vec::new();
                    encode_message(channel, &body, &mut bulk);
                    streams.send_bulk(channel, bulk, len, its_timed(&mut timed))?;
                }
                _ => {
                    sent += len;
                    encode_message(channel, &body, &mut wire);
                }
            }
        }
        match self {
            Self::Ws(ws) => ws.writer.send_with(wire, bulk).await?,
            Self::Streams(_) if wire.is_empty() => {}
            Self::Streams(_) => self.send(wire).await?,
        }
        if let Some(timed) = timed {
            timed.done();
        }
        Ok(sent)
    }

    /// Sends one sound frame: over WebTransport as a datagram, with `red`
    /// when it fits, else on the main stream; over WSS on the WebSocket, without `red`. `stats`
    /// counts it, and a datagram the session refuses is dropped.
    async fn send_audio(
        &mut self,
        frame: &crate::audio::AudioOut,
        stats: &Arc<crate::audio::AudioOutStats>,
    ) -> Result<(), ()> {
        use crate::audio::{Plan, plan};
        let payload = match self {
            Self::Ws(_) => frame.message(false),
            Self::Streams(streams) => match plan(frame, streams.session.max_datagram_size()) {
                Plan::Datagram(datagram) => {
                    streams.send_datagram(datagram, stats);
                    return Ok(());
                }
                Plan::Stream(payload) => payload,
            },
        };
        stats.stream();
        let mut wire = Vec::new();
        encode_message(AUDIO, &payload, &mut wire);
        self.send(wire).await
    }

    /// What the transport has next: frames the client sent and its datagrams (only with `read`),
    /// or payload bytes of a bulk channel's message that the transport has taken whole
    /// ([`Incoming::Taken`]). Cancel-safe.
    async fn next(&mut self, read: bool) -> Incoming {
        match self {
            Self::Streams(streams) => {
                let Streams {
                    session,
                    recv,
                    decoder,
                    taken,
                    ..
                } = &mut **streams;
                tokio::select! {
                    Some(len) = taken.recv() => Incoming::Taken(len),
                    frames = read_main(recv, decoder), if read => Incoming::Frames(frames),
                    datagram = session.read_datagram(), if read => {
                        Incoming::Datagram(datagram.map(|d| d.to_vec()).map_err(|e| match e {
                            wt::SessionError::WebTransportError(
                                wt::WebTransportError::UnknownSession,
                            ) => End::protocol("bad datagram: an unknown session"),
                            e => {
                                tracing::debug!(error = %e, "reading datagrams failed");
                                End::Gone
                            }
                        }))
                    }
                }
            }
            Self::Ws(ws) => {
                let WsSocket {
                    stream,
                    writer,
                    first,
                    trip: _,
                } = ws;
                tokio::select! {
                    len = writer.taken() => Incoming::Taken(len),
                    frames = ws_frames(first, stream), if read => Incoming::Frames(frames),
                }
            }
        }
    }

    /// The attachment ended: its bulk streams are finished once what is queued for them is
    /// written (README §3a), and over a WebSocket what it queued on its bulk channels goes before
    /// anything sent after.
    fn end_bulk(&mut self) {
        match self {
            Self::Ws(ws) => ws.writer.end_bulk(),
            Self::Streams(streams) => streams.end_bulk(),
        }
    }

    /// Closes with `code` and `reason`, after everything already sent: a WebSocket's close
    /// frame, or the session's close once the main stream is finished and acknowledged. Then
    /// waits, briefly, for the peer's half.
    async fn close(self, code: u16, reason: String) {
        match self {
            Self::Ws(ws) => ws.close(code, reason).await,
            Self::Streams(streams) => streams.close(code, &reason).await,
        }
    }

    /// The peer is gone, or was: nothing is sent. A WebTransport session whose client only
    /// finished its main stream is closed, so that its connection doesn't stay.
    fn gone(self) {
        if let Self::Streams(streams) = self {
            streams.session.close(u32::from(close_code::NORMAL), b"");
        }
    }
}

/// What [`Socket::next`] yields.
enum Incoming {
    /// The client's next frames, or why there are no more.
    Frames(Result<Zeroizing<Vec<Frame>>, End>),
    /// Payload bytes of a bulk channel's message that its writer handed whole to QUIC, or to the
    /// WebSocket.
    Taken(u64),
    /// A datagram the client sent (WebTransport only), or why there are no
    /// more.
    Datagram(Result<Vec<u8>, End>),
}

/// The main stream's priority among a session's streams; a bulk stream keeps quinn's 0. What is
/// queued for both leaves control, the cursor and the terminal first.
const MAIN_STREAM_PRIORITY: i32 = 1;

/// A frame stream's priority (README §3a): below channel 17's own stream, so that a droppable
/// access unit takes what the link has left.
const FRAME_STREAM_PRIORITY: i32 = -1;

/// The application error code a frame stream is reset with (README §3a).
const FRAME_STREAM_RESET: u32 = 0;

/// How much of the main stream is read at once.
const READ_CHUNK: usize = 64 * 1024;

/// A WebTransport connection's frame streams (README §3a), for the dev stats: those it opened, and
/// those it reset because they fell behind.
#[derive(Debug, Default)]
pub(crate) struct FrameStreams {
    sent: AtomicU64,
    reset: AtomicU64,
}

impl FrameStreams {
    /// `{"sent", "reset"}`.
    pub(crate) fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "sent": self.sent.load(Ordering::Relaxed),
            "reset": self.reset.load(Ordering::Relaxed),
        })
    }
}

/// A WebTransport session's streams (README §3a).
/// - **The main stream** carries channels 0–15 both ways. The connection writes it inline: a
///   client that doesn't read it stops being read, as on a WebSocket.
/// - **Each channel from 16 up** has a unidirectional stream, opened at its first frame, and a
///   task that writes it. So a bulk stream that its client leaves unread, or a slow link, holds
///   up neither the main stream's writes nor its reads. What waits for it counts in the viewer's
///   queue until QUIC has taken it ([`Incoming::Taken`]), which is where the hub's backpressure
///   bounds it.
/// - **Frame streams:** a watcher's droppable access unit each goes on a unidirectional stream of
///   its own, below channel 17's in priority, written by a task of its own. Its bytes leave the
///   viewer's queue when QUIC has taken them, or when the stream is reset: at the next channel-17
///   message, or once it has waited its frame interval, whichever comes first.
/// - **Datagrams** are read as the main stream is, only while the hub has
///   room for input.
/// - **Nothing else is read:** not another stream a client opens.
struct Streams {
    session: wt::Session,
    recv: wt::RecvStream,
    decoder: StreamDecoder,
    main: MainWriter,
    latency: Duration,
    /// The open bulk streams' writers, by channel.
    bulk: BTreeMap<u64, Bulk>,
    /// The writers of bulk streams that are finishing, or have.
    finishing: Vec<AbortOnDropHandle<()>>,
    /// Payload bytes the bulk writers handed to QUIC.
    taken: mpsc::UnboundedReceiver<u64>,
    taken_by: mpsc::UnboundedSender<u64>,
    /// The QUIC connection's path as the edge last read it: its send window,
    /// RTT and congestion.
    path: Arc<crate::quic::QuicPath>,
    /// The frame streams still being written: dropping one's sender resets it.
    frames: Vec<oneshot::Sender<()>>,
    frame_streams: Arc<FrameStreams>,
    /// With an injected latency, the datagrams wait in this queue for their writer.
    datagrams: Option<DelayedDatagrams>,
}

/// A datagram's queue, with when each is due, and what counts it.
type DelayedDatagrams = mpsc::UnboundedSender<(Instant, Vec<u8>, Arc<crate::audio::AudioOutStats>)>;

/// Sends one datagram now: counted sent, or dropped if the session refuses it.
fn send_datagram_now(
    session: &wt::Session,
    datagram: Vec<u8>,
    stats: &crate::audio::AudioOutStats,
) {
    match session.send_datagram(datagram.into()) {
        Ok(()) => stats.datagram(),
        Err(e) => {
            tracing::debug!(error = %e, "a datagram couldn't be sent");
            stats.dropped();
        }
    }
}

/// The main stream's send side: written inline, or with an injected latency through a queue.
enum MainWriter {
    Direct(wt::SendStream),
    Delayed {
        queue: mpsc::UnboundedSender<(Instant, Vec<u8>)>,
        /// Gives the stream back once the queue is closed and written.
        writer: AbortOnDropHandle<Option<wt::SendStream>>,
    },
}

/// A bulk stream's writer: what is queued for it, each with when it is due and its payload's
/// length.
struct Bulk {
    queue: mpsc::UnboundedSender<(Instant, Vec<u8>, u64, Option<hub::Timed>)>,
    writer: AbortOnDropHandle<()>,
}

impl Streams {
    fn new(
        session: wt::Session,
        send: wt::SendStream,
        recv: wt::RecvStream,
        latency: Duration,
        path: Arc<crate::quic::QuicPath>,
    ) -> Self {
        let _ = send.set_priority(MAIN_STREAM_PRIORITY);
        let main = if latency.is_zero() {
            MainWriter::Direct(send)
        } else {
            let (queue, mut queued) = mpsc::unbounded_channel::<(Instant, Vec<u8>)>();
            let mut send = send;
            let writer = AbortOnDropHandle::new(tokio::spawn(async move {
                while let Some((due, wire)) = queued.recv().await {
                    sleep_until(due).await;
                    send.write_chunk(wire.into()).await.ok()?;
                }
                Some(send)
            }));
            MainWriter::Delayed { queue, writer }
        };
        let (taken_by, taken) = mpsc::unbounded_channel();
        let datagrams = (!latency.is_zero()).then(|| {
            let (queue, mut queued): (DelayedDatagrams, _) = mpsc::unbounded_channel();
            let session = session.clone();
            tokio::spawn(async move {
                while let Some((due, datagram, stats)) = queued.recv().await {
                    sleep_until(due).await;
                    send_datagram_now(&session, datagram, &stats);
                }
            });
            queue
        });
        Self {
            datagrams,
            session,
            recv,
            decoder: StreamDecoder::default(),
            main,
            latency,
            bulk: BTreeMap::new(),
            finishing: Vec::new(),
            taken,
            taken_by,
            path,
            frames: Vec::new(),
            frame_streams: Arc::default(),
        }
    }

    /// Resets the frame streams not yet written: a newer channel-17 message is here (README §3a).
    fn frames_behind(&mut self) {
        self.frames.clear();
    }

    /// Writes `wire`, a droppable access unit's frames, on a frame stream of its own (README §3a),
    /// resetting the ones before it that haven't gone. `len` is what it counts in the viewer's
    /// queue; it waits at most `wait`.
    fn send_frame(&mut self, wire: Vec<u8>, len: u64, wait: Duration) {
        self.frames_behind();
        let (behind, behind_rx) = oneshot::channel();
        self.frames.push(behind);
        self.frame_streams.sent.fetch_add(1, Ordering::Relaxed);
        self.path.sending();
        let due = Instant::now() + self.latency;
        tokio::spawn(frame_writer(
            self.session.clone(),
            (due, wire, len),
            due + wait,
            behind_rx,
            (self.taken_by.clone(), self.frame_streams.clone()),
        ));
    }

    /// Sends a datagram, now or, with an injected latency, when it is due.
    fn send_datagram(&mut self, datagram: Vec<u8>, stats: &Arc<crate::audio::AudioOutStats>) {
        match &self.datagrams {
            None => send_datagram_now(&self.session, datagram, stats),
            Some(queue) => {
                let due = Instant::now() + self.latency;
                if queue.send((due, datagram, stats.clone())).is_err() {
                    stats.dropped();
                }
            }
        }
    }

    async fn send_main(&mut self, wire: Vec<u8>) -> Result<(), ()> {
        match &mut self.main {
            MainWriter::Direct(send) => send.write_chunk(wire.into()).await.map_err(|_| ()),
            MainWriter::Delayed { queue, .. } => queue
                .send((Instant::now() + self.latency, wire))
                .map_err(|_| ()),
        }
    }

    /// Queues `wire`, whole frames of `channel`, for the channel's stream, which its first
    /// frames open. `len` is what they count in the viewer's queue.
    fn send_bulk(
        &mut self,
        channel: u64,
        wire: Vec<u8>,
        len: u64,
        timed: Option<hub::Timed>,
    ) -> Result<(), ()> {
        self.path.sending();
        let bulk = self.bulk.entry(channel).or_insert_with(|| {
            let (queue, queued) = mpsc::unbounded_channel();
            let writer = AbortOnDropHandle::new(tokio::spawn(bulk_writer(
                self.session.clone(),
                queued,
                self.taken_by.clone(),
            )));
            Bulk { queue, writer }
        });
        bulk.queue
            .send((Instant::now() + self.latency, wire, len, timed))
            .map_err(|_| ())
    }

    fn end_bulk(&mut self) {
        // A frame stream is the attachment's to reset, not to finish.
        self.frames_behind();
        // A writer whose queue is closed finishes its stream after what is queued.
        let ended = std::mem::take(&mut self.bulk);
        self.finishing
            .extend(ended.into_values().map(|bulk| bulk.writer));
    }

    /// The close: what the edge wrote arrives first. The main stream is finished, and
    /// the session closes once the peer has acknowledged it, or after [`CLOSE_LINGER`]. With an
    /// injected latency the close is as late as anything else.
    async fn close(mut self: Box<Self>, code: u16, reason: &str) {
        let due = Instant::now() + self.latency;
        self.end_bulk();
        let Streams {
            session,
            main,
            mut finishing,
            ..
        } = *self;
        let main = match main {
            MainWriter::Direct(send) => Some(send),
            MainWriter::Delayed { queue, writer } => {
                drop(queue);
                writer.await.ok().flatten()
            }
        };
        sleep_until(due).await;
        if let Some(mut main) = main {
            let _ = main.finish();
            let _ = timeout(CLOSE_LINGER, async {
                let _ = main.stopped().await;
                for writer in &mut finishing {
                    let _ = writer.await;
                }
            })
            .await;
        }
        session.close(u32::from(code), reason.as_bytes());
        // The session's close travels on its request's stream: it has arrived once the peer
        // closes the connection, which the library otherwise does itself, shortly.
        let _ = timeout(CLOSE_LINGER, session.closed()).await;
    }
}

/// The next frames on a session's main stream: what its next bytes complete. Cancel-safe.
///
/// A control message may hold a prompt's answers, so the frames, and the stream's bytes Salsa
/// buffers, are zeroized as they drop. quinn's own read buffer can't be reached, as russh's
/// copies can't.
async fn read_main(
    recv: &mut wt::RecvStream,
    decoder: &mut StreamDecoder,
) -> Result<Zeroizing<Vec<Frame>>, End> {
    loop {
        let mut frames = Zeroizing::new(Vec::new());
        loop {
            match decoder.next_frame() {
                Ok(Some(frame)) => frames.push(frame),
                Ok(None) => break,
                Err(e) => return Err(End::protocol(format!("bad frame: {e}"))),
            }
        }
        if !frames.is_empty() {
            return Ok(frames);
        }
        // The only await: what it yields goes into the decoder before the next one.
        match recv.read_chunk(READ_CHUNK, true).await {
            Ok(Some(chunk)) => decoder.push(&chunk.bytes),
            Ok(None) if decoder.is_empty() => {
                tracing::debug!("the peer finished the main stream");
                return Err(End::Gone);
            }
            Ok(None) => return Err(End::protocol("the main stream ended inside a frame")),
            Err(e) => {
                tracing::debug!(error = %e, "the main stream failed");
                return Err(End::Gone);
            }
        }
    }
}

/// Writes one bulk stream: opens it, at a lower priority than the main stream, writes what is
/// queued, each when it is due, and reports each as QUIC takes it; then finishes the stream.
async fn bulk_writer(
    session: wt::Session,
    mut queued: mpsc::UnboundedReceiver<(Instant, Vec<u8>, u64, Option<hub::Timed>)>,
    taken: mpsc::UnboundedSender<u64>,
) {
    let mut stream = match session.open_uni().await {
        Ok(stream) => stream,
        Err(e) => {
            tracing::debug!(error = %e, "opening a bulk stream failed");
            return;
        }
    };
    while let Some((due, wire, len, timed)) = queued.recv().await {
        sleep_until(due).await;
        if let Err(e) = stream.write_chunk(wire.into()).await {
            tracing::debug!(error = %e, "a bulk stream failed");
            return;
        }
        if let Some(timed) = timed {
            timed.done();
        }
        let _ = taken.send(len);
    }
    let _ = stream.finish();
}

/// Writes one frame stream (README §3a): opens it below channel 17's stream in priority, writes
/// `wire` when it is due, and finishes it; or resets it, with what QUIC hadn't sent of it, if
/// `behind` fires (its sender dropped: a newer channel-17 message came) or `deadline` passes
/// first. Either way its `len` leaves the viewer's queue.
async fn frame_writer(
    session: wt::Session,
    (due, wire, len): (Instant, Vec<u8>, u64),
    deadline: Instant,
    behind: oneshot::Receiver<()>,
    (taken, counts): (mpsc::UnboundedSender<u64>, Arc<FrameStreams>),
) {
    let mut stream = None;
    let write = async {
        sleep_until(due).await;
        let opened = stream.insert(session.open_uni().await.map_err(|e| {
            tracing::debug!(error = %e, "opening a frame stream failed");
        })?);
        let _ = opened.set_priority(FRAME_STREAM_PRIORITY);
        opened.write_chunk(wire.into()).await.map_err(|e| {
            tracing::debug!(error = %e, "a frame stream failed");
        })?;
        let _ = opened.finish();
        Ok::<(), ()>(())
    };
    // A stream that failed is the session's end, not a reset.
    let fell_behind = tokio::select! {
        _ = write => false,
        _ = behind => true,
        _ = sleep_until(deadline) => true,
    };
    if fell_behind {
        if let Some(stream) = stream.as_mut() {
            let _ = stream.reset(FRAME_STREAM_RESET);
        }
        counts.reset.fetch_add(1, Ordering::Relaxed);
    }
    let _ = taken.send(len);
}

/// The route a connection came in on: `/swp` takes every ticket but a
/// `view` one, and `/swp/live` only `view` ones. `/swp` from an origin that `[embed] origins`
/// lists is `Embed`, as is `/swp/embed` (the iframe page's): it takes only embed tickets, and no
/// other connection takes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Endpoint {
    Swp,
    Live,
    Embed,
}

/// Whether `session` was `principal`'s own, and its node is gone: given up,
/// the session closed `node_lost`, or not yet given up but gone. A resume of it is told the
/// session ended, and why.
pub(crate) async fn lost_to(
    state: &crate::AppState,
    principal: &salsa_control::Principal,
    session: &str,
) -> bool {
    let (id, owner) = (session.to_owned(), principal.id().to_owned());
    match state.db.run(move |s| s.lost_session(&id)).await {
        Ok(lost) => lost.is_some_and(|actor| actor == owner),
        Err(e) => {
            tracing::warn!("reading whether a session's node is gone: {e:#}");
            false
        }
    }
}

/// Runs an upgraded WebSocket connection. Its principal comes from its ticket, and is fixed for
/// its life.
///
/// Its first message is read first, and a `Hello` whose ticket names a session
/// another node holds is carried to that node ([`crate::relay::carry_swp`]), unless the upgrade
/// itself came over the relay (`upgrade` is `None`). One that opens a desktop
/// this node has no room for is carried to the first node with room that holds a place for it
/// ([`crate::relay::open_ws_placed`]); none: it is this node's. `held` is the place held here for
/// a connection another node placed ([`crate::placement::hold`]), which its open takes; `tcp`, the
/// handle to its own socket ([`crate::wss::Tcp`]), when it came on one; `slot`, its place among
/// its address's unproven connections ([`crate::pre_auth`]), until `Welcome`.
///
/// `early`: the upgrade asked for its `Challenge` ahead of `Hello` ([`early_challenge`]). It
/// goes out at once, as the connection's first message, when the connection is this node's
/// whatever its `Hello` names: one the relay carried here, or one no other node could take
/// ([`crate::placement::alone`]), which is then never carried. With other nodes in the store the
/// `Hello` is read first, and the `Challenge` follows it: the node the connection is
/// carried to makes the nonce.
pub(crate) async fn run(
    mut socket: WebSocket,
    state: AppState,
    upgraded_at: Instant,
    (latency, early): (Duration, bool),
    endpoint: Endpoint,
    mut upgrade: Option<crate::relay::Upgrade>,
    (held, tcp, slot): (
        Option<crate::placement::Held>,
        Option<crate::wss::Tcp>,
        crate::pre_auth::Slot,
    ),
) {
    let _tracked = state.tracker.token();
    let id = connection_id();
    let span = tracing::info_span!("swp", conn = %id);
    let deadline = upgraded_at + state.config.first_frame_timeout;
    let mut first = None;
    let early = early && (upgrade.is_none() || crate::placement::alone(&state).await);
    if early {
        upgrade = None;
    }
    if let Some(upgrade) = upgrade {
        match tokio::time::timeout_at(deadline, socket.recv()).await {
            Ok(Some(Ok(message))) => {
                match crate::relay::swp_node(&state, &message).await {
                    Some((crate::relay::Carry::To(node), session)) => {
                        return crate::relay::carry_swp(
                            state, socket, message, node, session, upgrade,
                        )
                        .instrument(span)
                        .await;
                    }
                    Some((crate::relay::Carry::Place(nodes), session)) => {
                        let placed = crate::relay::open_ws_placed(&state, &nodes, &upgrade)
                            .instrument(span.clone())
                            .await;
                        if let Some((node, remote)) = placed {
                            return crate::relay::pump_swp(
                                state, socket, remote, message, node, session,
                            )
                            .instrument(span)
                            .await;
                        }
                    }
                    None => {}
                }
                first = Some(message);
            }
            // Gone before a word.
            Ok(_) => return,
            // The connection's own deadline closes it.
            Err(_) => {}
        }
    }
    let socket = Socket::Ws(WsSocket::new(socket, latency, first, tcp));
    let mut conn = Conn::new(state, socket, id, deadline, endpoint).unproven(slot);
    conn.challenge = early.then_some(Challenged::Owed);
    crate::placement::with_held(held, conn.run())
        .instrument(span)
        .await;
}

/// Runs a WebTransport session whose request was answered at `answered_at`: the first-frame
/// deadline runs from there. The main stream is the first bidirectional
/// stream the client opens; the caller's task is one the edge's tracker counts. `slot` is the
/// connection's place among its address's unproven ones ([`crate::pre_auth`]), until `Welcome`.
///
/// `early`: the session request asked for its `Challenge` ahead of `Hello`
/// ([`early_challenge`]). The main stream is the client's to open, so the `Challenge` goes on a
/// unidirectional stream of its own, at once: one frame of channel 0 (README §3a).
pub(crate) async fn run_webtransport(
    session: wt::Session,
    state: AppState,
    answered_at: Instant,
    (latency, early): (Duration, bool),
    path: Arc<crate::quic::QuicPath>,
    endpoint: Endpoint,
    slot: crate::pre_auth::Slot,
) {
    let id = connection_id();
    let span = tracing::info_span!("swp", conn = %id);
    async move {
        let deadline = answered_at + state.config.first_frame_timeout;
        let nonce = early.then(fresh_nonce);
        let _challenge = nonce.map(|nonce| {
            let session = session.clone();
            AbortOnDropHandle::new(tokio::spawn(async move {
                if !latency.is_zero() {
                    tokio::time::sleep(latency).await;
                }
                let sent = async {
                    let mut stream = session.open_uni().await.map_err(|e| e.to_string())?;
                    stream
                        .write_chunk(challenge_wire(nonce).into())
                        .await
                        .map_err(|e| e.to_string())?;
                    stream.finish().map_err(|e| e.to_string())
                };
                if let Err(error) = sent.await {
                    tracing::debug!(%error, "the early Challenge's stream failed");
                }
            }))
        });
        let end = tokio::select! {
            biased;
            _ = state.shutdown.cancelled() => {
                (close_code::GOING_AWAY, "server shutting down")
            }
            _ = sleep_until(deadline) => {
                slot.expired();
                (close_code::NO_HELLO, "handshake not finished before the first-frame deadline")
            }
            accepted = session.accept_bi() => match accepted {
                Ok((send, recv)) => {
                    let socket = Socket::Streams(Box::new(Streams::new(session, send, recv, latency, path)));
                    let mut conn = Conn::new(state, socket, id, deadline, endpoint).unproven(slot);
                    conn.challenge = nonce.map(Challenged::Sent);
                    return conn.run().await;
                }
                Err(e) => {
                    tracing::debug!(error = %e, "the session ended before its main stream");
                    return;
                }
            },
        };
        let (code, reason) = end;
        tracing::info!(code, %reason, "closing the SWP connection");
        session.close(u32::from(code), reason.as_bytes());
        let _ = timeout(CLOSE_LINGER, session.closed()).await;
    }
    .instrument(span)
    .await;
}

struct Conn {
    socket: Socket,
    /// The route it came in on, which decides the tickets it takes.
    endpoint: Endpoint,
    state: AppState,
    /// How far the handshake has come, and from `Welcome` on, what the ticket grants.
    stage: Stage,
    id: String,
    server_version: String,
    /// `Welcome` must go out by then.
    first_frame_deadline: Instant,
    /// Its place among its address's unproven connections ([`crate::pre_auth`]), until `Welcome`.
    unproven: Option<crate::pre_auth::Slot>,
    /// Its `Challenge` ahead of `Hello`, when its request asked for one: until `Hello`.
    challenge: Option<Challenged>,
    heartbeat: Duration,
    control: Reassembler,
    terminal: Reassembler,
    input: Reassembler,
    /// A desktop session's clipboard channel.
    clipboard: Reassembler,
    /// A desktop session's feedback channel.
    feedback: Reassembler,
    /// The connection's one session, opening or attached.
    attached: Option<Attached>,
    /// The server ended this connection's session: terminal frames the client sent before it
    /// heard `Closed` are still in flight, and are dropped rather than refused.
    terminal_draining: bool,
    /// The same for a desktop session's input frames (channel 1).
    input_draining: bool,
    /// The attachment's pointer rule: which motion datagrams pass.
    pointer: PointerRule,
    /// The `Open`, `Join` or `Resume` being answered asked for `pack` (README §6b, `Packed`):
    /// its attachment gets a [`Packer`].
    asked_pack: bool,
    /// What its last `Open`, `Join` or `Resume` said it decodes V with (`video`).
    asked_video: salsa_proto::video::VideoCodecs,
    /// Its `Hello.video_received`: each attachment's link has it.
    video_received: bool,
    /// Its `Hello.exact`, likewise; and its `exact_zstd`.
    exact: bool,
    exact_zstd: bool,
    /// Its `Hello.screen`: an `Open`'s link has it where the connection is a LAN's
    /// ([`Self::on_lan`]).
    screen: bool,
    /// Its `Hello.packed_many`: an attachment's [`Packer`] packs a batch's payloads together.
    packed_many: bool,
    /// Its link is a LAN's by what its handshake showed: it came from this machine, or its
    /// `Challenge` that followed its `Hello` was answered within [`hub::LAN_HANDSHAKE`]. (A
    /// `Challenge` sent ahead of `Hello` is answered when the client has its ticket, which is
    /// no round trip.) [`Self::on_lan`] is the whole rule.
    lan: bool,
    /// When its `Challenge` went, if it followed its `Hello`.
    challenged: Option<Instant>,
    /// A lean rdp open's target, name and address, while it opens (xrdp hosts): an open that
    /// fails because its host draws without the graphics pipeline records that, so that its next
    /// sessions open full.
    lean_opening: Option<(String, String, u16)>,
    last_received: Instant,
    next_ping: Instant,
    ping_nonce: u64,
}

/// [`Conn::on_lan`]'s rule: `shown` by the handshake, or a measured round trip of no more than
/// [`hub::LAN_HANDSHAKE`].
fn lan_link(shown: bool, trip: Option<Duration>) -> bool {
    shown || trip.is_some_and(|trip| trip <= hub::LAN_HANDSHAKE)
}

/// Whether a link is near enough for a `full` rdp opener's passthrough ([`hub::far_link`]):
/// `shown` a LAN's by the handshake, or a measured round trip of no more than
/// [`hub::NEAR_TRIP`]. One nothing was measured on is not.
fn near_link(shown: bool, trip: Option<Duration>) -> bool {
    shown || trip.is_some_and(|trip| trip <= hub::NEAR_TRIP)
}

/// A connection's `Challenge` ahead of `Hello` ([`early_challenge`]).
enum Challenged {
    /// To send as the connection's first message.
    Owed,
    /// Sent, with this nonce: `Hello` is answered with no other.
    Sent([u8; 32]),
}

/// The handshake.
enum Stage {
    /// Waiting for `Hello`.
    Hello,
    /// The ticket passed and is spent, and `Challenge` went out: waiting for a `Proof` over
    /// `input` by the ticket's key.
    Proof {
        ticket: Ticket,
        input: String,
        offered: Offered,
    },
    /// `Welcome` went out.
    Open(Grant),
}

/// What `Hello` offered, for `Welcome` and the log, and its attachments' links.
struct Offered {
    version: u64,
    client_mode: ClientMode,
    user_agent: Option<String>,
    video_received: bool,
    exact: bool,
    screen: bool,
    exact_zstd: bool,
    packed_many: bool,
}

/// What the connection's ticket grants: its principal, and one attachment.
struct Grant {
    /// Who the connection acts for: it opens, joins and resumes as them.
    principal: Principal,
    attachment: Attachment,
    /// The ticket key's thumbprint: the key of the slot this connection makes, and the one a
    /// resume must match.
    key: String,
    /// An embed ticket's user: its open's session keeps it, and a resume must match it.
    embed: Option<String>,
    /// Its `embed.control`: a view of it, or a view's resume, may take the session over.
    embed_control: bool,
    /// The connection has made its attachment, whatever the outcome.
    used: bool,
    /// The sign-in whose launch made the ticket, held while the connection is open: the login
    /// sweep ends the connection once the sign-in is gone (`access::sweep_logins`).
    signed_in: Option<crate::access::Held>,
    /// The ticket's `unlisted` (invisible monitoring): an admin's join, kept out of the session's
    /// participant list.
    unlisted: bool,
}

/// A connection's session: its viewer slot, and whether it is open yet.
struct Attached {
    /// The session's id, its hub, and this connection's slot.
    slot: (String, Hub, Attach),
    /// The session's channels are open: from `Opened`, `Joined` or `Resumed` until `Closed`.
    open: bool,
    events: mpsc::UnboundedReceiver<ConnEvent>,
    queued: Arc<Gauge>,
    /// The link's sound frames not yet taken.
    audio_queued: Arc<AtomicU64>,
    last_not_controller: Option<Instant>,
    /// The keyboard-interactive prompt this connection was sent last and hasn't answered.
    prompt: Outstanding,
    /// The attachment asked for `pack`; its zstd stream once it packs its first message.
    pack: bool,
    packer: Option<Packer>,
    /// A `Join` that waits for its watch session's login (`Attach::waits`): what its `Joined`
    /// audits.
    joining: Option<Joining>,
}

/// A `Join` waiting for its watch session's login, which asks a person:
/// `Joined` comes once it went through.
struct Joining {
    principal: Principal,
    /// An admin's watch of an agent that isn't theirs, audited at `Joined`.
    admin: Option<crate::watch::AdminWatch>,
    unlisted: bool,
}

/// The prompt a connection may answer: the last one it was sent, until it
/// answers it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Outstanding(Option<(u64, usize)>);

impl Outstanding {
    /// A prompt of `round` with `count` prompts went out.
    fn prompted(&mut self, round: u64, count: usize) {
        self.0 = Some((round, count));
    }

    /// Whether an answer of `round` with `count` answers answers it, which it then is. `opening`
    /// says that this connection opened its session, which isn't open yet.
    fn answer(&mut self, opening: bool, round: u64, count: usize) -> bool {
        if opening && self.0 == Some((round, count)) {
            self.0 = None;
            return true;
        }
        false
    }
}

/// The connection's end of a `Link`, until the hub gives it a slot.
struct Pending {
    events: mpsc::UnboundedReceiver<ConnEvent>,
    queued: Arc<Gauge>,
    audio_queued: Arc<AtomicU64>,
    pack: bool,
}

/// The name `principal` is listed by in a session's participant list: a
/// user's from the store, read now, and a Guacamole JSON sign-in's username and key.
async fn listed_name(db: crate::db::Db, principal: &Principal) -> String {
    let user = match principal {
        // A Guacamole JSON sign-in: its username and key, as Live names it.
        Principal::User(id) if salsa_control::guacamole::json::is_sign_in(id) => {
            let id = id.clone();
            let found = db.run(move |s| s.guacamole_json_find(&id)).await;
            if let Ok(Some(sign_in)) = found {
                return hub::watchers::clean_name(&sign_in.display(), principal.id());
            }
            None
        }
        Principal::User(id) => {
            let id = id.clone();
            db.run(move |s| s.user(&id)).await.ok().flatten()
        }
        _ => None,
    };
    hub::watchers::name_of(principal, user)
}

impl Pending {
    fn new(
        transport: hub::Transport,
        audio: Option<salsa_proto::control::AudioCodec>,
        name: String,
        video_received: bool,
        (exact, exact_zstd): (bool, bool),
        video: salsa_proto::video::VideoCodecs,
    ) -> (Self, Link) {
        let (tx, events) = mpsc::unbounded_channel();
        let queued = Arc::new(Gauge::default());
        let audio_queued = Arc::new(AtomicU64::new(0));
        let link = Link {
            events: tx,
            queued: queued.clone(),
            transport,
            audio,
            audio_queued: audio_queued.clone(),
            name: name.into(),
            live: false,
            embed: None,
            unlisted: false,
            owner: false,
            video_received,
            exact,
            screen: false,
            exact_zstd,
            video,
        };
        (
            Self {
                events,
                queued,
                audio_queued,
                pack: false,
            },
            link,
        )
    }

    fn attached(self, slot: (String, Hub, Attach), open: bool) -> Attached {
        Attached {
            slot,
            open,
            events: self.events,
            queued: self.queued,
            audio_queued: self.audio_queued,
            last_not_controller: None,
            prompt: Outstanding::default(),
            pack: self.pack,
            packer: None,
            joining: None,
        }
    }
}

/// A whole message's bytes, zeroized on drop.
type Payload = Zeroizing<Vec<u8>>;

impl Conn {
    fn new(
        state: AppState,
        socket: Socket,
        id: String,
        first_frame_deadline: Instant,
        endpoint: Endpoint,
    ) -> Self {
        Self {
            endpoint,
            first_frame_deadline,
            unproven: None,
            challenge: None,
            heartbeat: state.config.heartbeat,
            server_version: state.config.server_version.clone(),
            socket,
            id,
            state,
            stage: Stage::Hello,
            control: Reassembler::new(CONTROL_MESSAGE_LIMIT),
            terminal: Reassembler::new(TERMINAL_MESSAGE_LIMIT),
            input: Reassembler::new(INPUT_MESSAGE_LIMIT),
            clipboard: Reassembler::new(CLIPBOARD_MESSAGE_LIMIT),
            feedback: Reassembler::new(FEEDBACK_MESSAGE_LIMIT),
            attached: None,
            lean_opening: None,
            terminal_draining: false,
            input_draining: false,
            pointer: PointerRule::default(),
            asked_pack: false,
            asked_video: salsa_proto::video::VideoCodecs::LEGACY,
            video_received: false,
            exact: false,
            screen: false,
            exact_zstd: false,
            packed_many: false,
            lan: false,
            challenged: None,
            last_received: Instant::now(),
            next_ping: Instant::now(),
            ping_nonce: 0,
        }
    }

    /// The connection holding `slot` until `Welcome`.
    fn unproven(mut self, slot: crate::pre_auth::Slot) -> Self {
        // A connection from this machine is on a LAN, whatever its handshake took.
        self.lan = slot.ip().is_loopback();
        self.unproven = Some(slot);
        self
    }

    /// Whether its link is a LAN's: it came from this machine, or a round trip the edge measured
    /// on it took no more than [`hub::LAN_HANDSHAKE`]: its transport's ([`Socket::trip`]: the
    /// TLS handshake's on WSS, the QUIC path's on WebTransport), or its `Challenge`'s, where
    /// that followed its `Hello`. A link nothing was measured on is taken for none.
    fn on_lan(&self) -> bool {
        lan_link(self.lan, self.socket.trip())
    }

    /// The connection, from its first frame to its close.
    async fn run(mut self) {
        let swp = self.state.swp.clone();
        swp.track_future(async move {
            let end = match self.drive().await {
                Ok(never) => match never {},
                Err(end) => end,
            };
            self.detach().await;
            self.finish(end).await;
        })
        .await;
    }

    async fn drive(&mut self) -> Result<Infallible, End> {
        let shutdown = self.state.shutdown.clone();
        let moving = self.state.moving.clone();
        // The `Challenge` ahead of `Hello`: the connection's first message.
        if matches!(self.challenge, Some(Challenged::Owed)) {
            let nonce = fresh_nonce();
            self.socket
                .send(challenge_wire(nonce))
                .await
                .map_err(|()| End::Gone)?;
            self.challenge = Some(Challenged::Sent(nonce));
        }
        loop {
            let signed_out = match &self.stage {
                Stage::Open(Grant {
                    signed_in: Some(held),
                    ..
                }) => Some(held.ended.clone()),
                _ => None,
            };
            // The client is read only while the session's hub has room for its input.
            let room = self.slot().is_none_or(|(h, _)| h.has_room(INPUT_ROOM));
            let idle_deadline = self.last_received + self.heartbeat * MISSED_HEARTBEATS;
            // The order is the arms': what the client sent is read before the idle deadline is
            // judged and before the hub's next event is sent. On a link slower than a desktop's
            // video the hub always has a batch ready, and each one's send waits seconds on the
            // link: with events first, the page's Pongs and `VideoReceived` went unread, the
            // connection was closed for a heartbeat timeout every 4 s, and the rate control never
            // measured the link. The idle check comes
            // before the Ping, whose timer it reads to tell a pause from silence.
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => {
                    return Err(End::close(close_code::GOING_AWAY, "server shutting down"));
                }
                _ = moving.cancelled() => {
                    return Err(End::close(close_code::MOVED, "the session moves to another edge"));
                }
                () = ended(signed_out.as_ref()) => {
                    tracing::info!("the sign-in that launched this connection ended; detaching");
                    return Err(End::close(close_code::SIGNED_OUT, "signed out"));
                }
                _ = sleep_until(self.first_frame_deadline), if !self.open() => {
                    if let Some(slot) = self.unproven.take() {
                        slot.expired();
                    }
                    return Err(End::close(
                        close_code::NO_HELLO,
                        "handshake not finished before the first-frame deadline",
                    ));
                }
                incoming = self.socket.next(room) => {
                    let frames = match incoming {
                        Incoming::Frames(frames) => frames?,
                        Incoming::Taken(len) => {
                            self.drained(len).await;
                            continue;
                        }
                        Incoming::Datagram(datagram) => {
                            self.last_received = Instant::now();
                            self.handle_datagram(&datagram?).await?;
                            continue;
                        }
                    };
                    self.last_received = Instant::now();
                    // Every payload is zeroized as it drops, handled or not.
                    for (channel, payload) in self.messages(frames)? {
                        match channel {
                            TERMINAL => self.handle_terminal(&payload).await?,
                            INPUT => self.handle_input(&payload).await?,
                            CLIPBOARD => self.handle_clipboard(&payload).await?,
                            FEEDBACK => self.handle_feedback(&payload).await?,
                            _ => self.handle(&payload).await?,
                        }
                    }
                    // The time spent handling what the client sent isn't its silence: no Ping
                    // goes out meanwhile, so it has nothing to answer. An `Open` that waited 5 s
                    // on its recording's fsync under load was closed as a heartbeat timeout.
                    self.last_received = Instant::now();
                }
                _ = sleep_until(idle_deadline), if self.open() => {
                    // A Ping a whole heartbeat overdue means this task didn't run meanwhile: the
                    // host paused the process, or a handler held the loop. No Ping
                    // went out, so the client had nothing to answer, and the pause isn't its
                    // silence. It starts afresh, and the overdue Ping goes out next.
                    let now = Instant::now();
                    if now.saturating_duration_since(self.next_ping) >= self.heartbeat {
                        tracing::debug!(
                            overdue_ms = now.saturating_duration_since(self.next_ping).as_millis()
                                as u64,
                            "the connection's loop was paused; not counted as the client's silence"
                        );
                        self.last_received = now;
                        continue;
                    }
                    return Err(End::close(close_code::HEARTBEAT_TIMEOUT, "heartbeat timeout"));
                }
                _ = sleep_until(self.next_ping), if self.open() => {
                    self.ping_nonce += 1;
                    // After a pause, one Ping goes out now and the next a heartbeat later, not a
                    // burst for every heartbeat missed.
                    self.next_ping = (self.next_ping + self.heartbeat)
                        .max(Instant::now() + self.heartbeat / 2);
                    self.send(&ControlMessage::Ping { nonce: self.ping_nonce }).await?;
                }
                event = next_event(&mut self.attached) => self.on_conn_event(event).await?,
            }
        }
    }

    /// The whole messages that `frames` complete, with their channels: the frames of one
    /// WebSocket message, or the main stream's next ones.
    ///
    /// A control message may hold a prompt's answers, so each payload, and each frame, is
    /// zeroized as it drops, whatever ends the handling.
    ///
    /// A client sends on channels below 16 only, so over WebTransport a frame of a channel from
    /// 16 up on the main stream is refused here, as it is on a WebSocket.
    fn messages(&mut self, mut frames: Zeroizing<Vec<Frame>>) -> Result<Vec<(u64, Payload)>, End> {
        let mut messages = Vec::new();
        for frame in frames.iter_mut() {
            let frame = std::mem::take(frame);
            let channel = frame.channel;
            // A client sends nothing on a desktop's cursor and display channels: they are the
            // server's.
            let reassembler = match channel {
                CONTROL => &mut self.control,
                TERMINAL if self.terminal_open() => &mut self.terminal,
                TERMINAL if self.terminal_draining => continue,
                INPUT if self.desktop_open() => &mut self.input,
                INPUT if self.input_draining => continue,
                // The clipboard channel opens and closes with a desktop's others.
                CLIPBOARD if self.desktop_open() => &mut self.clipboard,
                CLIPBOARD if self.input_draining => continue,
                // So does the feedback channel; a terminal's carries its page's
                // `Visibility` alone (require_observer).
                FEEDBACK if self.desktop_open() || self.terminal_open() => &mut self.feedback,
                FEEDBACK if self.input_draining || self.terminal_draining => continue,
                _ => return Err(End::protocol(format!("channel {channel} is not open"))),
            };
            if let Some(payload) = reassembler
                .push(frame)
                .map_err(|e| End::protocol(format!("bad frame: {e}")))?
            {
                messages.push((channel, Zeroizing::new(payload)));
            }
        }
        Ok(messages)
    }

    /// Whether `Welcome` has gone out.
    fn open(&self) -> bool {
        matches!(self.stage, Stage::Open(_))
    }

    /// The open session's main channel, from `Opened`, `Joined` or `Resumed` until `Closed`.
    fn open_channel(&self) -> Option<u64> {
        self.attached
            .as_ref()
            .filter(|a| a.open)
            .map(|a| a.slot.2.channel)
    }

    /// Channel 3 is open from a terminal session's `Opened`, `Joined` or `Resumed` until `Closed`.
    fn terminal_open(&self) -> bool {
        self.open_channel() == Some(TERMINAL)
    }

    /// Channels 1, 2, 4, 6, 16 and 17 are open from a desktop session's attachment until `Closed`.
    fn desktop_open(&self) -> bool {
        self.open_channel() == Some(DISPLAY)
    }

    fn slot(&self) -> Option<(&Hub, &Attach)> {
        self.attached.as_ref().map(|a| (&a.slot.1, &a.slot.2))
    }

    /// One terminal message.
    async fn handle_terminal(&mut self, payload: &[u8]) -> Result<(), End> {
        if !self.terminal_open() {
            // The session closed earlier in this WebSocket message.
            if self.terminal_draining {
                return Ok(());
            }
            return Err(End::protocol("channel 3 is not open"));
        }
        let message = match TerminalMessage::decode(payload) {
            Ok(message) => message,
            Err(DecodeError::UnknownMessageType) => {
                tracing::debug!("ignoring a terminal message of an unknown type");
                return Ok(());
            }
            Err(e) => return self.reject(e).await,
        };
        let input = match message {
            TerminalMessage::Ack { seq } => {
                if let Some((hub, attach)) = self.slot() {
                    hub.send(hub::Cmd::Ack {
                        viewer_id: attach.viewer_id.clone(),
                        generation: attach.generation,
                        seq,
                    })
                    .await;
                }
                return Ok(());
            }
            // Raw input is retired: keys are encoded at the gateway.
            TerminalMessage::Input { .. } => return self.error("unsupported").await,
            m if m.server_to_client() => {
                return Err(End::protocol(format!("unexpected {}", m.name())));
            }
            TerminalMessage::Resize { cols, rows } => {
                let size = 1..=u64::from(MAX_TERMINAL_SIZE);
                if !(size.contains(&cols) && size.contains(&rows)) {
                    tracing::debug!(cols, rows, "ignoring an out-of-range Resize");
                    return Ok(());
                }
                ToAdapter::Resize {
                    cols: cols as u16,
                    rows: rows as u16,
                }
            }
            TerminalMessage::Key(k) => ToAdapter::Key(KeyInput {
                seq: k.seq,
                key: k.key,
                code: k.code,
                mods: (k.mods & (mods::SHIFT | mods::ALT | mods::CTRL | mods::META)) as u8,
                text: k.text,
                action: match k.action {
                    terminal::KeyAction::Press => KeyAction::Press,
                    terminal::KeyAction::Repeat => KeyAction::Repeat,
                    terminal::KeyAction::Release => KeyAction::Release,
                },
            }),
            TerminalMessage::Paste { text, seq } => ToAdapter::Paste { text, seq },
            TerminalMessage::Mouse(m) => ToAdapter::Mouse(MouseInput {
                action: match m.action {
                    terminal::MouseAction::Press => MouseAction::Press,
                    terminal::MouseAction::Release => MouseAction::Release,
                    terminal::MouseAction::Motion => MouseAction::Motion,
                },
                button: mouse_button(m.button),
                mods: (m.mods & (mods::SHIFT | mods::ALT | mods::CTRL | mods::META)) as u8,
                x: u32::try_from(m.x).unwrap_or(u32::MAX),
                y: u32::try_from(m.y).unwrap_or(u32::MAX),
            }),
            // A viewer's appearance and focus don't matter: dropped silently.
            TerminalMessage::Appearance(a) => {
                return self
                    .controller_only(ToAdapter::Appearance(appearance(
                        Some(a.theme),
                        Some(a.cell_px),
                    )))
                    .await;
            }
            TerminalMessage::Focus { focused } => {
                return self.controller_only(ToAdapter::Focus(focused)).await;
            }
            _ => unreachable!("every client-to-server message is handled above"),
        };
        self.controller_input(input).await
    }

    /// One desktop input message (channel 1): the controller's `Pointer`, `KeySym` and `Scancode`
    /// reach the adapter; a viewer's are refused as terminal input is.
    async fn handle_input(&mut self, payload: &[u8]) -> Result<(), End> {
        if !self.desktop_takes(INPUT)? {
            return Ok(());
        }
        let input = match InputMessage::decode(payload) {
            Ok(InputMessage::Pointer(p)) => {
                // A stream Pointer always passes, and sets the rule.
                self.pointer.stream(&p);
                self.pointer_seq();
                pointer_input(&p)
            }
            Ok(InputMessage::KeySym { keysym, down, code }) => {
                ToAdapter::KeySym { keysym, down, code }
            }
            Ok(InputMessage::Scancode { code, down }) => ToAdapter::Scancode { code, down },
            // In order with the keys, in any desktop session.
            Ok(InputMessage::Sync { locks }) => ToAdapter::Sync { locks },
            // The controller's, as it came; the hub decides where it goes.
            Ok(InputMessage::Resize {
                width,
                height,
                scale,
            }) => ToAdapter::DesktopResize {
                width,
                height,
                scale,
            },
            Ok(m @ InputMessage::Notice(_)) => {
                return Err(End::protocol(format!("unexpected {}", m.name())));
            }
            Err(DecodeError::UnknownMessageType) => {
                tracing::debug!("ignoring an input message of an unknown type");
                return Ok(());
            }
            Err(e) => return self.reject(e).await,
        };
        self.controller_input(input).await
    }

    /// One datagram: anything but a numbered motion `Pointer` on
    /// channel 1 closes the connection with 4000. One outside a desktop attachment is dropped;
    /// one the pointer rule finds stale is dropped and counted; the rest is input, as the main
    /// stream's.
    async fn handle_datagram(&mut self, datagram: &[u8]) -> Result<(), End> {
        let p = dgram::pointer_motion(datagram)
            .map_err(|why| End::protocol(format!("bad datagram: {why}")))?;
        if !self.desktop_open() {
            tracing::debug!("dropping a datagram outside a desktop attachment");
            return Ok(());
        }
        let passed = self.pointer.datagram(&p);
        if let Some((hub, _)) = self.slot() {
            hub.input.counted(passed);
        }
        if !passed {
            return Ok(());
        }
        self.pointer_seq();
        self.controller_input(pointer_input(&p)).await
    }

    /// The controller's attachment's `high`, for its session's dev stats.
    fn pointer_seq(&self) {
        if let Some((hub, attach)) = self.slot()
            && attach.role == Role::Controller
        {
            hub.input.set_seq(self.pointer.high());
        }
    }

    /// One clipboard message (channel 6): the controller's `Text` or `Rich`
    /// goes to
    /// its session's hub, which decides it (an agent desktop's lease holder's too); a viewer's is
    /// refused as its keys are. The text is zeroized wherever it stops, and no log line holds it.
    async fn handle_clipboard(&mut self, payload: &[u8]) -> Result<(), End> {
        if !self.desktop_takes(CLIPBOARD)? {
            return Ok(());
        }
        let clip = match ClipboardMessage::decode(payload) {
            Ok(ClipboardMessage::Text { text }) => ClipText::new(text).into(),
            Ok(ClipboardMessage::Rich { text, html, png }) => RichClip {
                text: text.map(ClipText::new),
                html: html.map(ClipText::new),
                png: png.map(ClipBytes::new),
            },
            Err(DecodeError::UnknownMessageType) => {
                tracing::debug!("ignoring a clipboard message of an unknown type");
                return Ok(());
            }
            Err(e) => return self.reject(e).await,
        };
        let Some((_, attach)) = self.slot() else {
            return Ok(());
        };
        let viewer_id = attach.viewer_id.clone();
        self.controller_cmd(hub::Cmd::Clipboard { viewer_id, clip })
            .await
    }

    /// One feedback message (channel 2): `Presented`,
    /// `Received`, `Visibility`, `Lost`, `VideoReceived`, `VideoLate` and `FollowAlong`
    /// go to the hub, which checks
    /// them for the slot they concern and ignores the rest. An unknown type is ignored, as on
    /// channels 1 and 6. A terminal session's page says only whether it is visible
    /// (require_observer: the proof that a person watches an agent's tty job); the rest of what it
    /// sends here is ignored.
    async fn handle_feedback(&mut self, payload: &[u8]) -> Result<(), End> {
        let terminal = self.terminal_open();
        if !terminal && (self.terminal_draining || !self.desktop_takes(FEEDBACK)?) {
            return Ok(());
        }
        let message = match FeedbackMessage::decode(payload) {
            Ok(message) => message,
            Err(DecodeError::UnknownMessageType) => {
                tracing::debug!("ignoring a feedback message of an unknown type");
                return Ok(());
            }
            Err(e) => return self.reject(e).await,
        };
        if terminal && !matches!(message, FeedbackMessage::Visibility { .. }) {
            return Ok(());
        }
        if let Some((hub, attach)) = self.slot() {
            let (viewer_id, generation) = (attach.viewer_id.clone(), attach.generation);
            let cmd = match message {
                FeedbackMessage::Presented { frame } => hub::Cmd::Presented {
                    viewer_id,
                    generation,
                    frame,
                },
                FeedbackMessage::Received { frame, held_ms } => hub::Cmd::Received {
                    viewer_id,
                    generation,
                    frame,
                    held: Duration::from_millis(held_ms.map_or(0, u64::from)),
                },
                FeedbackMessage::Visibility { state } => hub::Cmd::Visibility {
                    viewer_id,
                    generation,
                    state,
                },
                FeedbackMessage::Lost => hub::Cmd::Lost {
                    viewer_id,
                    generation,
                },
                FeedbackMessage::VideoReceived { frame, at_us } => hub::Cmd::VideoReceived {
                    viewer_id,
                    generation,
                    frame,
                    at_us,
                },
                FeedbackMessage::VideoLate { frame, ms } => hub::Cmd::VideoLate {
                    viewer_id,
                    generation,
                    frame,
                    ms,
                },
                // Follow along: the hub keeps it for an agent's desktop.
                FeedbackMessage::FollowAlong { on } => hub::Cmd::Follow {
                    viewer_id,
                    generation,
                    on,
                },
                // The controller's playout delay reaches the adapter, and
                // anyone else's is ignored, silently: it is feedback, not input.
                FeedbackMessage::AudioDelay { ms } => {
                    return self.controller_only(ToAdapter::AudioDelay { ms }).await;
                }
            };
            hub.send(cmd).await;
        }
        Ok(())
    }

    /// Whether a desktop's client-to-server `channel` takes a message now: `false` for one that
    /// came after the session closed, earlier in the same WebSocket message, which is dropped.
    fn desktop_takes(&self, channel: u64) -> Result<bool, End> {
        if self.desktop_open() {
            return Ok(true);
        }
        if self.input_draining {
            return Ok(false);
        }
        Err(End::protocol(format!("channel {channel} is not open")))
    }

    /// Forwards the controller's input; a viewer's is dropped, with at most one
    /// `not_controller` a second.
    async fn controller_input(&mut self, input: ToAdapter) -> Result<(), End> {
        let Some((_, attach)) = self.slot() else {
            return Ok(());
        };
        let viewer_id = attach.viewer_id.clone();
        self.controller_cmd(hub::Cmd::Viewer {
            viewer_id,
            message: Box::new(input),
        })
        .await
    }

    /// Sends the hub what the controller's connection asks; a viewer's is dropped, with at most
    /// one `not_controller` a second.
    async fn controller_cmd(&mut self, cmd: hub::Cmd) -> Result<(), End> {
        let Some((hub, attach)) = self.slot() else {
            return Ok(());
        };
        if attach.role == Role::Controller {
            hub.send(cmd).await;
            return Ok(());
        }
        // A viewer's input is dropped, with at most one Error per second.
        let now = Instant::now();
        let Some(attached) = self.attached.as_mut() else {
            return Ok(());
        };
        if attached
            .last_not_controller
            .is_none_or(|t| now.duration_since(t) >= NOT_CONTROLLER_INTERVAL)
        {
            attached.last_not_controller = Some(now);
            return self.error("not_controller").await;
        }
        Ok(())
    }

    /// Forwards `input` if this connection controls its session; drops it silently otherwise.
    async fn controller_only(&mut self, input: ToAdapter) -> Result<(), End> {
        if let Some((hub, attach)) = self.slot()
            && attach.role == Role::Controller
        {
            hub.send(hub::Cmd::Viewer {
                viewer_id: attach.viewer_id.clone(),
                message: Box::new(input),
            })
            .await;
        }
        Ok(())
    }

    /// A new attachment, for the hub to answer, that asked for sound or not.
    /// The caller has checked that the connection has no session.
    fn begin_attach(
        &mut self,
        audio: Option<salsa_proto::control::AudioCodec>,
        name: String,
    ) -> (Pending, Link) {
        self.terminal_draining = false;
        self.input_draining = false;
        self.pointer = PointerRule::default();
        let transport = match &self.socket {
            Socket::Ws(ws) => hub::Transport::Wss {
                link: ws.writer.link.clone(),
            },
            Socket::Streams(streams) => hub::Transport::WebTransport {
                path: streams.path.clone(),
                frame_streams: streams.frame_streams.clone(),
            },
        };
        let (mut pending, link) = Pending::new(
            transport,
            audio,
            name,
            self.video_received,
            (self.exact, self.exact_zstd),
            self.asked_video,
        );
        pending.pack = self.asked_pack;
        (pending, link)
    }

    /// Whether `principal`'s embed ticket (one with an embed `user`) is refused because the
    /// principal is killed. Any other ticket isn't a kill's to refuse.
    fn killed_embedder(&self, principal: &Principal, user: Option<&str>) -> bool {
        user.is_some() && self.state.kills.in_force(principal.id()).is_some()
    }

    /// The grant's embed user: an embed ticket's.
    fn embed_user(&self) -> Option<String> {
        match &self.stage {
            Stage::Open(grant) => grant.embed.clone(),
            _ => None,
        }
    }

    /// Whether the grant's an embed ticket with control of what it views.
    fn embed_control(&self) -> bool {
        matches!(&self.stage, Stage::Open(grant) if grant.embed_control)
    }

    /// The checks before an `Open`, `Join` or `Resume` reaches the hub: one session at a
    /// time, one attachment per connection, and only the ticket's. A message that isn't the
    /// ticket's attachment doesn't use up the connection; any other does. The principal and the
    /// slot key for the attachment, or the error code that refuses it.
    fn admit(&mut self, wanted: &Attachment) -> Result<(Principal, String), &'static str> {
        if self.attached.is_some() {
            return Err("session_limit");
        }
        let Stage::Open(grant) = &mut self.stage else {
            unreachable!("attachments come after Welcome");
        };
        if grant.used {
            return Err("ticket_used");
        }
        if *wanted != grant.attachment {
            return Err("ticket_mismatch");
        }
        grant.used = true;
        Ok((grant.principal.clone(), grant.key.clone()))
    }

    async fn open_session(&mut self, open: salsa_proto::control::Open) -> Result<(), End> {
        // An embed ticket's user, kept with its session.
        let embed_user = self.embed_user();
        let wanted = Attachment::Open {
            target: open.target.clone(),
        };
        let (principal, key) = match self.admit(&wanted) {
            Ok(admitted) => admitted,
            Err(code) => return self.error(code).await,
        };
        // A target the principal may not use is indistinguishable from a missing one.
        // With an rdp target's stored readiness data, if a probe of its address
        // stored any.
        let (who, name) = (principal.clone(), open.target.clone());
        let usable = self
            .state
            .db
            .run(move |s| {
                let Some(target) = s.usable_target(&who, &name)? else {
                    return Ok(None);
                };
                let (readiness, legacy) = match target.kind {
                    TargetKind::Rdp => (
                        s.rdp_readiness(&name)?
                            .filter(|r| r.is_for(&target.ssh.host, target.ssh.port)),
                        s.rdp_legacy(&name, &target.ssh.host, target.ssh.port)?
                            .unwrap_or(false),
                    ),
                    _ => (None, false),
                };
                anyhow::Ok(Some((target, readiness, legacy)))
            })
            .await;
        let (target, readiness, legacy) = match usable {
            Ok(Some(t)) => t,
            Ok(None) => return self.error("unknown_target").await,
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), "reading the inventory failed");
                return self.error("internal").await;
            }
        };
        // The served egress: rects refused for an rdp desktop before any
        // adapter starts, and passthrough for rdp only. A person's rdp open that asks for
        // passthrough is lean when its target's class is; any other
        // is full, as is a legacy host's and a tls target's, which need `salsa frame`.
        let tls = target.rdp.auth == salsa_control::rdp_login::Auth::Tls;
        let served = hub::open_served(
            target.kind == TargetKind::Rdp,
            open.egress.unwrap_or_default(),
            target.rdp_class,
            legacy || tls,
        );
        let (egress, mut lean) = match served {
            Ok(served) => served,
            Err(code) => return self.error(code).await,
        };
        // A desktop's V is the server's first codec that the opener decodes. One who decodes
        // none of them gets the lossless rects in its place, which an rdp desktop refuses.
        let video = hub::session_codec(self.asked_video);
        let egress = match (egress, video) {
            (Egress::V, None) if target.kind == TargetKind::Rdp => {
                return self.error("egress_unsupported").await;
            }
            (Egress::V, None) => Egress::Rects,
            (egress, _) => egress,
        };
        let video = video.unwrap_or(hub::ENCODERS[0]);
        // A target that names its password gets it from the vault before any adapter starts;
        // a terminal session asks for nothing else. A vnc target's is its
        // VNC password, and an rdp target's its account's.
        let mut password = match crate::keys::terminal_password(&self.state.keys, &target).await {
            Ok(password) => password,
            Err(code) => return self.error(code).await,
        };
        // A target over WebSocket: its header values, resolved now.
        let websocket = match self.state.keys.websocket(&target).await {
            Ok(websocket) => websocket,
            Err(refused) => return self.error(refused.code).await,
        };
        // A desktop with a salsa frame (not a terminal, nor a lean session) takes a place in the
        // frame budget before anything spawns. With none left, one that may
        // run lean opens lean where `[budget] lean_launch` allows it (design
        // display-and-media §3, Admission): its adapter alone, taking no place, until a joiner's
        // promotion finds one.
        let mut lean_for_room = false;
        let budget = match target.kind {
            TargetKind::Vnc | TargetKind::Rdp if !lean => {
                match crate::placement::admit(&self.state.budget, principal.id()) {
                    Ok(place) => Some(place),
                    Err(_)
                        if self.state.config.targets.budget.lean_launch
                            && hub::may_run_lean(
                                target.kind == TargetKind::Rdp,
                                egress,
                                legacy || tls,
                            ) =>
                    {
                        tracing::info!(target = %open.target, "no place in the frame budget: opening lean");
                        (lean, lean_for_room) = (true, true);
                        None
                    }
                    Err(refused) => {
                        // On a node of several, it was this node's only because no other up had
                        // room.
                        let message = format!(
                            "{}; try again later",
                            crate::placement::at_capacity(&self.state.db, &refused).await
                        );
                        return self.error_with("at_capacity", message).await;
                    }
                }
            }
            _ => None,
        };
        // A `full` rdp session over a link that isn't near: V in passthrough's place.
        let far = hub::far_link(
            target.kind == TargetKind::Rdp,
            egress,
            lean,
            near_link(self.lan, self.socket.trip()),
            hub::session_codec(self.asked_video).is_some(),
        );
        let egress = if far { Egress::V } else { egress };
        self.lean_opening = lean.then(|| {
            (
                target.name.clone(),
                target.ssh.host.clone(),
                target.ssh.port,
            )
        });
        // A terminal needs its size; a desktop target ignores it, and the appearance.
        // An rdp target asks its server for Open.size.
        // The profile and forced Epochs, from the target's readiness data, the
        // server's decoder, the served egress, the class and the client's DPR.
        // The Video profile relays the host's H.264 to the opener's own decoder.
        let server_h264 = self.state.config.targets.h264_decoder.is_some();
        let (profile, epochs) = hub::rdp_profile(
            readiness.as_ref(),
            hub::video_decoders(
                self.asked_video
                    .contains(salsa_proto::video::VideoCodec::H264),
                server_h264,
                lean,
            ),
            target.kind == TargetKind::Rdp,
            egress,
            false,
            lean,
            open.scale,
        );
        let opening = match target.kind {
            TargetKind::Rdp | TargetKind::Vnc => {
                let [width, height] = open.size.unwrap_or(DEFAULT_RDP_SIZE);
                match hub::desktop_opening(
                    &target,
                    &mut password,
                    (width, height),
                    target.clipboard,
                    profile,
                    open_keyboard(&open),
                    open.scale,
                    // A prompt target's sign-in round waits as long as a terminal's prompts.
                    self.state.config.targets.prompt_timeout_s,
                ) {
                    Ok(opening) => opening,
                    Err(code) => return self.error(code).await,
                }
            }
            TargetKind::Ssh => {
                let (Some(cols), Some(rows)) = (open.cols, open.rows) else {
                    return self.error("missing_field").await;
                };
                hub::Opening::Terminal {
                    target: target.ssh.clone(),
                    cols,
                    rows,
                    appearance: appearance(open.theme, open.cell_px),
                    policy: target.terminal.clone(),
                    prompt_timeout_s: self.state.config.targets.prompt_timeout_s,
                    websocket: None,
                }
            }
        }
        .with_websocket(websocket)
        .with_audio(open.audio);
        let name = listed_name(self.state.db.clone(), &principal).await;
        let (pending, mut link) = self.begin_attach(open.audio, name);
        // The first picture as it is, to a page that takes it, where its bytes cost nothing.
        link.screen = self.screen && self.on_lan();
        tracing::info!(target = %open.target, "opening a session");
        // A desktop session's adapter is issued no certificate; the plan names its recording's
        // target and owner. Its recording has no SSH user: an rdp target's user is RDP's.
        let ssh_user = match target.kind {
            TargetKind::Ssh => target.ssh.user.clone(),
            TargetKind::Vnc | TargetKind::Rdp => String::new(),
        };
        let certs = crate::certs::CertPlan {
            keys: self.state.keys.clone(),
            target: open.target.clone(),
            target_owner: target.owner().to_owned(),
            user: ssh_user,
            kind: salsa_ipc::keys::CertKind::Terminal,
            principal: principal.id().to_owned(),
            ttl_s: self.state.config.targets.cert_ttl_s,
        };
        let opened = hub::open(
            hub::Spawn {
                supervisor: self.state.supervisor.clone(),
                certs,
                opening,
                password,
                linger: self.state.config.session_linger,
                registry: self.state.sessions.clone(),
                owner: principal.id().to_owned(),
                opener: principal.clone(),
                embed_user: embed_user.clone(),
                key,
                // A desktop's picture comes over V unless the opener asks for rects, or
                // for passthrough on an rdp target.
                egress,
                video,
                broker: hub::broker_codec(self.state.config.targets.nvenc, self.asked_video, video),
                frame_draws: server_h264 || profile != salsa_ipc::GfxProfile::Video,
                // A vnc opener that asked for passthrough returns to it on a LAN (Tight's JPEG).
                asked: open.egress.unwrap_or_default(),
                far,
                lean,
                lean_for_room,
                epochs,
                recording: crate::recording::Plan {
                    spool: crate::recording::spool_dir(&self.state.config.state_dir),
                    policy: self.state.config.targets.recording.clone(),
                    embed_user,
                    index: Some(crate::recording::index_of(&self.state)),
                },
                audit: self.state.audit.clone(),
                files: self.state.files_setup(),
                budget,
                // A lean session's promotion for a joiner takes its place then.
                ledger: lean.then(|| self.state.budget.clone()),
            },
            link,
        )
        .await;
        match opened {
            Some(slot) => {
                self.attached = Some(pending.attached(slot, false));
                Ok(())
            }
            None => self.error("internal").await,
        }
    }

    async fn join(
        &mut self,
        session_id: String,
        egress: Egress,
        audio: Option<salsa_proto::control::AudioCodec>,
    ) -> Result<(), End> {
        // A view ticket's `Join`, at /swp/live or an embed's, makes a live
        // view's slot.
        if matches!(&self.stage, Stage::Open(grant) if matches!(grant.attachment, Attachment::View { .. }))
        {
            return self.join_live(session_id, egress).await;
        }
        let wanted = Attachment::Join {
            session: session_id.clone(),
        };
        let unlisted = matches!(&self.stage, Stage::Open(grant) if grant.unlisted);
        let (principal, key) = match self.admit(&wanted) {
            Ok(admitted) => admitted,
            Err(code) => return self.error(code).await,
        };
        // A person's session, or an agent's session or tty job to watch:
        // a tty job's first watcher opens its watch session.
        // An admin joins another's person session as a watcher (Live sessions and the audit log),
        // or an agent's that isn't theirs (watching in depth); such a join is audited as
        // `session.watched`, never a watch of one's own agent.
        // A user a person's session was shared with joins it as a viewer, if they may use its
        // target, audited as an admin's watch is.
        let (hub, person, admin_watch, shared) =
            match crate::live_api::joins(&self.state, &principal, &session_id).await {
                Some((hub, shared)) => (hub, true, None, shared),
                None => {
                    match crate::watch::join_hub_as(&self.state, &principal, &session_id).await {
                        Ok((hub, admin)) => (hub, false, admin, false),
                        Err(code) => return self.error(&code).await,
                    }
                }
            };
        // An unlisted join (invisible monitoring) is an admin's of another's session, while the
        // server allows it: the launch checked that, and a ticket outlives neither by much, but
        // the role or the session may have changed since. Anything else is as if it didn't exist:
        // a shared session's watcher is never unlisted.
        let another_s = if person {
            hub.owner() != principal.id() && !shared
        } else {
            admin_watch.is_some()
        };
        if unlisted && !(self.state.config.targets.unlisted_watch && another_s) {
            return self.error("unknown_session").await;
        }
        // A lean session admits only its opener, unless its host makes
        // Epochs in-channel (the hub decides); an rdp session refuses
        // rects.
        if let Some(code) = hub::attach_refused(&hub, egress) {
            return self.refused(hub::Refused::code(code)).await;
        }
        let name = listed_name(self.state.db.clone(), &principal).await;
        let (pending, mut link) = self.begin_attach(audio, name);
        link.unlisted = unlisted;
        link.owner = hub.owner() == principal.id();
        // The hub serves passthrough as V. A lean session's join promotes it, or is
        // refused.
        let attach = match hub.join(key, link, egress).await {
            Ok(attach) => attach,
            Err(refused) => return self.refused(refused).await,
        };
        // A watch session whose login asks a person: the join waits for it, and its first joiner
        // answers the prompts.
        if attach.waits {
            tracing::info!(
                session = %session_id,
                viewer = %attach.viewer_id,
                "waiting for a watch session's login"
            );
            let mut attached = pending.attached((session_id, hub, attach), false);
            attached.joining = Some(Joining {
                principal,
                admin: admin_watch,
                unlisted,
            });
            self.attached = Some(attached);
            return Ok(());
        }
        tracing::info!(session = %session_id, viewer = %attach.viewer_id, "joined a session");
        if person {
            crate::live_api::audit_watch(&self.state, &principal, &session_id, &hub, unlisted)
                .await;
        }
        if let Some(watch) = admin_watch {
            watch.audit(&self.state, &principal, unlisted);
        }
        let joined = ControlMessage::Joined {
            session_id: session_id.clone(),
            channel: attach.channel,
            viewer_id: attach.viewer_id.clone(),
            role: attach.role,
            recording: hub.recording().map(str::to_owned),
        };
        self.attached = Some(pending.attached((session_id, hub, attach), true));
        self.send(&joined).await
    }

    /// A live view's `Join`: only of the ticket's session, an agent's
    /// desktop that the ticket's principal owns, over V (asked for as passthrough too) or stills,
    /// without sound. Anything else is `unknown_session` or `egress_unsupported`, and nothing
    /// attaches. An embed view's
    /// is the same slot, of a desktop the embedder's agent drives: its
    /// own, or a run's it started; it is listed as `NAME for USER (live view)`. With the ticket's
    /// `control` it is a watcher's slot, listed as `NAME for USER`.
    async fn join_live(&mut self, session_id: String, egress: Egress) -> Result<(), End> {
        let Stage::Open(grant) = &self.stage else {
            unreachable!("attachments come after Welcome");
        };
        let wanted = Attachment::View {
            session: session_id.clone(),
        };
        // Another handle than the ticket's is as if it didn't exist.
        if grant.attachment != wanted {
            return self.error("unknown_session").await;
        }
        let embed = grant.embed.clone().map(|user| (user, grant.embed_control));
        let (principal, key) = match self.admit(&wanted) {
            Ok(admitted) => admitted,
            Err(code) => return self.error(code).await,
        };
        self.attach_live(session_id, egress, principal, key, embed, None)
            .await
    }

    /// A live view's slot of `session_id` for an admitted ticket of `principal`'s, bound to
    /// `key`, answered by `Joined`: `join_live`'s, and an embed view's `Resume`'s. An embed
    /// view with control (its user, and `true`) gets a watcher's slot, which may take the session
    /// over; its `Resume` (`back`: the slot, its `last_seq` and `display_seq`) takes that slot back,
    /// answered by `Resumed`, or joins again where it is gone.
    async fn attach_live(
        &mut self,
        session_id: String,
        egress: Egress,
        principal: Principal,
        key: String,
        embed: Option<(String, bool)>,
        back: Option<(String, u64, Option<u64>)>,
    ) -> Result<(), End> {
        let control = matches!(embed, Some((_, true)));
        let agent = match &embed {
            // Asked again: the run, or the principal's part in it, may have gone since the ticket.
            Some((_, true)) => crate::embed::watchable(&self.state, &principal, &session_id)
                .filter(|agent| crate::embed::controls(&self.state, &principal, agent)),
            Some(_) => crate::embed::watchable(&self.state, &principal, &session_id),
            None => self
                .state
                .agents
                .by_handle(&session_id)
                .filter(|agent| agent.principal == principal.id()),
        };
        // A live view resumes a suspended desktop, as a person's Join does.
        let hub = match &agent {
            Some(agent) => match agent.live().await {
                Ok(_live) => agent.desk().map(|d| d.hub().clone()),
                Err(e) => {
                    tracing::info!(handle = %agent.handle, error = %e.message, "resume failed");
                    None
                }
            },
            None => None,
        };
        let Some(hub) = hub else {
            return self.error("unknown_session").await;
        };
        // Passthrough, which a page in desktop mode asks for at each `Join`, is served V, as a
        // watcher's is: a live view never holds the lease.
        if !matches!(egress, Egress::V | Egress::Stills | Egress::Passthrough) {
            return self.error("egress_unsupported").await;
        }
        let name = match &embed {
            Some((user, _)) => format!(
                "{} for {user}",
                crate::embed::name(&self.state, &principal).await
            ),
            None => listed_name(self.state.db.clone(), &principal).await,
        };
        let name = hub::watchers::clean_name(&name, principal.id());
        if let Some((viewer_id, last_seq, display_seq)) = back.filter(|_| control) {
            let (pending, link) = self.begin_attach(None, name.clone());
            let resumed = hub
                .resume(viewer_id, key.clone(), last_seq, egress, display_seq, link)
                .await;
            if let Ok((attach, display_seq)) = resumed {
                tracing::info!(session = %session_id, viewer = %attach.viewer_id, "an embed view resumed its slot");
                let resumed = ControlMessage::Resumed {
                    session_id: session_id.clone(),
                    channel: attach.channel,
                    role: attach.role,
                    display_seq,
                };
                self.attached = Some(pending.attached((session_id, hub, attach), true));
                return self.send(&resumed).await;
            }
        }
        let name = if control {
            name
        } else {
            hub::watchers::live_view_name(&name)
        };
        let (pending, mut link) = self.begin_attach(None, name);
        link.live = !control;
        link.embed = embed
            .filter(|_| control)
            .map(|(user, _)| Arc::from(user.as_str()));
        let Ok(attach) = hub.join(key, link, egress).await else {
            return self.error("unknown_session").await;
        };
        tracing::info!(session = %session_id, viewer = %attach.viewer_id, control, "a live view joined");
        let joined = ControlMessage::Joined {
            session_id: session_id.clone(),
            channel: attach.channel,
            viewer_id: attach.viewer_id.clone(),
            role: attach.role,
            recording: None,
        };
        self.attached = Some(pending.attached((session_id, hub, attach), true));
        self.send(&joined).await
    }

    async fn resume(
        &mut self,
        session_id: String,
        viewer_id: String,
        last_seq: u64,
        egress: Egress,
        display_seq: Option<u64>,
        audio: Option<salsa_proto::control::AudioCodec>,
    ) -> Result<(), End> {
        let wanted = Attachment::Resume {
            session: session_id.clone(),
            viewer: viewer_id.clone(),
        };
        let (principal, key) = match self.admit(&wanted) {
            Ok(admitted) => admitted,
            Err(code) => return self.error(code).await,
        };
        // An embed session resumes only for a ticket of its owner for its user, and an embed
        // ticket resumes only an embed session.
        let embed = self.embed_user();
        let hub = match hub::lookup_owned(&self.state.sessions, &session_id, &principal) {
            Some(hub) if hub.embed_user() == embed.as_deref() => hub,
            // An embed view's slot went with its connection (a live view
            // has no resume). Its resume joins the desktop again as a new live view, if the
            // embedder may still watch it (else `unknown_session`), and is answered as a join
            // is: `Joined`, with the new slot's viewer id. One with control is a watcher's,
            // which waits for its resume, the lease it holds too.
            _ if embed.is_some() => {
                tracing::info!(session = %session_id, viewer = %viewer_id, "an embed view's resume joins it again");
                let embed = embed.map(|user| (user, self.embed_control()));
                let back = Some((viewer_id, last_seq, display_seq));
                return self
                    .attach_live(session_id, egress, principal, key, embed, back)
                    .await;
            }
            Some(_) => return self.error("unknown_session").await,
            // An admin's watcher of another's person session resumes as it joined (Live sessions
            // and the audit log), and so does a user's it was shared with.
            None => match crate::live_api::joins(&self.state, &principal, &session_id).await {
                Some((hub, _)) => hub,
                None => {
                    match crate::watch::resume_hub(&self.state, &principal, &session_id).await {
                        Some(hub) => hub,
                        // Its node is gone, and the session with it: the page
                        // is told why it ended, as a page attached through that node is.
                        None if lost_to(&self.state, &principal, &session_id).await => {
                            tracing::info!(session = %session_id, "a resume of a session its node took with it");
                            return self
                                .send(&ControlMessage::Closed(Closed {
                                    reason: salsa_proto::control::CloseReason::NodeLost,
                                    exit_status: None,
                                    exit_signal: None,
                                }))
                                .await;
                        }
                        None => return self.error("unknown_session").await,
                    }
                }
            },
        };
        // A lean session admits only its opener, which resumes over passthrough with its
        // `display_seq`; the hub checks that against its replay buffer.
        if let Some(code) = hub::resume_refused(&hub, egress, display_seq) {
            return self.error(code).await;
        }
        let name = listed_name(self.state.db.clone(), &principal).await;
        let (pending, link) = self.begin_attach(audio, name);
        // A slot bound to another key is as unknown as a slot that doesn't exist. A passthrough
        // primary continues its stream within the replay bound; otherwise passthrough starts
        // only at an Epoch, and the hub serves a full session's resume V.
        let (attach, display_seq) = match hub
            .resume(viewer_id, key, last_seq, egress, display_seq, link)
            .await
        {
            Ok(resumed) => resumed,
            Err(code) => return self.error(code).await,
        };
        tracing::info!(session = %session_id, viewer = %attach.viewer_id, last_seq, ?display_seq, "resumed a session");
        let resumed = ControlMessage::Resumed {
            session_id: session_id.clone(),
            channel: attach.channel,
            role: attach.role,
            display_seq,
        };
        self.attached = Some(pending.attached((session_id, hub, attach), true));
        self.send(&resumed).await
    }

    async fn on_conn_event(&mut self, event: Option<ConnEvent>) -> Result<(), End> {
        let Some(event) = event else {
            // The hub went away without a word: the session is over.
            let was_open = self.open_channel().is_some();
            self.end_attachment();
            if was_open {
                return self
                    .send(&ControlMessage::Closed(Closed {
                        reason: salsa_proto::control::CloseReason::Error,
                        exit_status: None,
                        exit_signal: None,
                    }))
                    .await;
            }
            return self.error("internal").await;
        };
        match event {
            ConnEvent::Opened => {
                let Some(a) = self.attached.as_mut() else {
                    return Ok(());
                };
                // xrdp hosts: the open went, so nothing about its host is learnt from a failure.
                self.lean_opening = None;
                let (session_id, _, attach) = &a.slot;
                tracing::info!(session = %session_id, "session open");
                let opened = ControlMessage::Opened {
                    session_id: session_id.clone(),
                    channel: attach.channel,
                    viewer_id: attach.viewer_id.clone(),
                };
                a.open = true;
                self.send(&opened).await
            }
            ConnEvent::OpenFailed(code, message) => {
                self.end_attachment();
                // xrdp hosts: a lean open whose host draws without the graphics pipeline.
                if let Some((name, host, port)) = self.lean_opening.take()
                    && code == salsa_ipc::FailCode::TargetUnsupported.as_str()
                    && message.as_deref() == Some(salsa_ipc::UNSUPPORTED_LEGACY)
                {
                    let recorded = self
                        .state
                        .db
                        .run(move |s| {
                            s.record_rdp_legacy(
                                &name,
                                &host,
                                port,
                                true,
                                salsa_control::store::now(),
                            )
                        })
                        .await;
                    if let Err(e) = recorded {
                        tracing::warn!(error = %format!("{e:#}"), "recording a legacy host failed");
                    }
                }
                match message {
                    Some(message) => self.error_with(&code, message).await,
                    None => self.error(&code).await,
                }
            }
            ConnEvent::Joined => {
                let Some(a) = self.attached.as_mut() else {
                    return Ok(());
                };
                let Some(joining) = a.joining.take() else {
                    return Ok(());
                };
                a.open = true;
                let (session_id, hub, attach) = &a.slot;
                tracing::info!(session = %session_id, viewer = %attach.viewer_id, "joined a session");
                let joined = ControlMessage::Joined {
                    session_id: session_id.clone(),
                    channel: attach.channel,
                    viewer_id: attach.viewer_id.clone(),
                    role: attach.role,
                    recording: hub.recording().map(str::to_owned),
                };
                if let Some(watch) = joining.admin {
                    watch.audit(&self.state, &joining.principal, joining.unlisted);
                }
                self.send(&joined).await
            }
            ConnEvent::Prompt(prompt) => {
                let Some(a) = self.attached.as_mut() else {
                    return Ok(());
                };
                a.prompt.prompted(prompt.round, prompt.prompts.len());
                self.send(&ControlMessage::AuthPrompt(prompt)).await
            }
            ConnEvent::Diff(payload) => {
                let len = payload.len() as u64;
                let sent = self.send_on(TERMINAL, &payload).await;
                self.drained(len).await;
                sent
            }
            ConnEvent::Message(payload) => self.send_on(TERMINAL, &payload).await,
            ConnEvent::Audio(frame) => {
                if let Some(a) = &self.attached {
                    let _ = a
                        .audio_queued
                        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1));
                }
                // A frame that crossed the attachment's end is dropped.
                if !self.desktop_open() {
                    return Ok(());
                }
                let Some((hub, _)) = self.slot() else {
                    return Ok(());
                };
                let stats = hub.audio_out.clone();
                self.socket
                    .send_audio(&frame, &stats)
                    .await
                    .map_err(|()| End::Gone)
            }
            ConnEvent::Desktop(messages, timed) => {
                // One WebSocket message for the batch; over WebTransport, each channel from 16
                // up on its own stream, whose bytes leave the queue as QUIC takes them. A timed
                // passthrough batch's gateway time ends there. An
                // attachment that asked for `pack` gets its codec payloads packed, here, where
                // they are sent in order.
                let many = self.packed_many;
                let packer = match self.attached.as_mut() {
                    Some(a) if a.pack => {
                        if a.packer.is_none() {
                            let new = if many { Packer::many() } else { Packer::new() };
                            a.packer = Some(new.map_err(|e| {
                                tracing::error!(error = %e, "a packer");
                                End::Gone
                            })?);
                        }
                        a.packer.as_mut()
                    }
                    _ => None,
                };
                let sent = self
                    .socket
                    .send_batch(&messages, timed, packer)
                    .await
                    .map_err(|()| End::Gone)?;
                self.drained(sent).await;
                Ok(())
            }
            ConnEvent::Droppable { payload, wait } => {
                let len = payload.len() as u64;
                match &mut self.socket {
                    Socket::Streams(streams) => {
                        let mut wire = Vec::new();
                        encode_message(VIDEO, &payload, &mut wire);
                        streams.send_frame(wire, len, wait);
                        Ok(())
                    }
                    // The hub sends them over WebTransport alone: anywhere else, the stream's.
                    Socket::Ws(_) => {
                        let sent = self
                            .socket
                            .send_batch(&[(VIDEO, payload)], None, None)
                            .await
                            .map_err(|()| End::Gone)?;
                        self.drained(sent).await;
                        Ok(())
                    }
                }
            }
            ConnEvent::Clipboard(payload) => {
                // The controller's alone; its bytes leave the queue as the transport takes them.
                // The payload is zeroized as it drops. `send_on` encodes it into one buffer of
                // its exact size, with no copy on the way, and hands that buffer to the
                // transport, whose own buffers can't be reached (as on the way in).
                let len = payload.len() as u64;
                let sent = self.send_on(CLIPBOARD, &payload).await;
                self.drained(len).await;
                sent
            }
            ConnEvent::Watchers(watchers) => self.send(&ControlMessage::Watchers(*watchers)).await,
            ConnEvent::Files(message) => self.send(&ControlMessage::Files(*message)).await,
            ConnEvent::Marks(marks) => self.send(&ControlMessage::Marks(*marks)).await,
            ConnEvent::Lease { state, role, asked } => {
                // A watcher's role follows the lease.
                if let Some(a) = self.attached.as_mut() {
                    a.slot.2.role = role;
                }
                let (request, reason) = match asked {
                    Some(a) => (Some(a.kind), Some(a.reason.to_string())),
                    None => (None, None),
                };
                self.send(&ControlMessage::Lease {
                    state,
                    role,
                    request,
                    reason,
                })
                .await
            }
            ConnEvent::Closed(closed) => {
                self.end_attachment();
                self.send(&ControlMessage::Closed(closed)).await
            }
            ConnEvent::BadFeedback => Err(End::protocol("bad feedback")),
            ConnEvent::Superseded => {
                tracing::info!("another connection resumed this viewer");
                self.end_attachment();
                Ok(())
            }
        }
    }

    fn end_attachment(&mut self) {
        self.socket.end_bulk();
        self.terminal_draining = self.terminal_open();
        self.input_draining = self.desktop_open();
        self.attached = None;
        self.terminal = Reassembler::new(TERMINAL_MESSAGE_LIMIT);
        self.input = Reassembler::new(INPUT_MESSAGE_LIMIT);
        self.clipboard = Reassembler::new(CLIPBOARD_MESSAGE_LIMIT);
        self.feedback = Reassembler::new(FEEDBACK_MESSAGE_LIMIT);
    }

    /// `Close`: the hub answers with `Closed` (for everyone, from the controller). A session
    /// still opening ends too.
    async fn close_session(&mut self) {
        let Some((hub, attach)) = self.slot() else {
            tracing::debug!("ignoring Close with no session");
            return;
        };
        hub.send(hub::Cmd::Close {
            viewer_id: attach.viewer_id.clone(),
            generation: attach.generation,
        })
        .await;
    }

    /// An answer to the session's keyboard-interactive prompt: forwarded to the adapter only for
    /// the outstanding prompt of the session this connection is opening (or waits to join),
    /// once; otherwise
    /// `no_prompt`, and the prompt stays. The answers are never logged; forwarded ones move into
    /// `Secret`s, and the others are zeroized as they drop.
    async fn answer(&mut self, answer: AuthAnswer) -> Result<(), End> {
        let AuthAnswer { round, mut answers } = answer;
        let Some(a) = self.attached.as_mut() else {
            return self.error("no_prompt").await;
        };
        // The opener of a session, or a join that waits for its watch session's login.
        let opening = !a.open && (a.slot.2.role == Role::Controller || a.joining.is_some());
        if !a.prompt.answer(opening, round, answers.len()) {
            return self.error("no_prompt").await;
        }
        let (session, hub, _) = &a.slot;
        let count = answers.len();
        tracing::info!(session = %session, round, answers = count, "auth answer relayed");
        let answers = salsa_ipc::Answers(
            answers
                .iter_mut()
                .map(|a| salsa_ipc::Secret::new(std::mem::take(a).into_bytes()))
                .collect(),
        );
        hub.send(hub::Cmd::Input(Box::new(ToAdapter::AuthAnswer {
            round: u32::try_from(round).unwrap_or(u32::MAX),
            answers,
        })))
        .await;
        Ok(())
    }

    /// The connection is ending: its viewer slot stays open for a resume.
    async fn detach(&mut self) {
        if let Some((hub, attach)) = self.slot() {
            hub.send(hub::Cmd::Detach {
                viewer_id: attach.viewer_id.clone(),
                generation: attach.generation,
            })
            .await;
        }
        self.attached = None;
    }

    async fn error(&mut self, code: &str) -> Result<(), End> {
        self.send(&ControlMessage::Error {
            code: code.into(),
            message: None,
        })
        .await
    }

    /// A refused attachment's `Error`: a lean session's says why.
    async fn refused(&mut self, refused: hub::Refused) -> Result<(), End> {
        let message = match (refused.message, refused.code) {
            (Some(message), _) => Some(message),
            (None, "lean_session") => Some(hub::promote_hub::LEAN_REFUSED.to_owned()),
            _ => None,
        };
        match message {
            Some(message) => self.error_with(refused.code, message).await,
            None => self.error(refused.code).await,
        }
    }

    /// An `Error` with its message.
    async fn error_with(&mut self, code: &str, message: String) -> Result<(), End> {
        self.send(&ControlMessage::Error {
            code: code.into(),
            message: Some(message),
        })
        .await
    }

    async fn handle(&mut self, payload: &[u8]) -> Result<(), End> {
        let decoded = ControlMessage::decode(payload);
        match self.stage {
            Stage::Hello => return self.hello(decoded).await,
            Stage::Proof { .. } => return self.proof(decoded).await,
            Stage::Open(_) => {}
        }
        // And a connection welcomed before the kill attaches nothing after it.
        if let (
            Stage::Open(grant),
            Ok(
                ControlMessage::Open(_)
                | ControlMessage::Join { .. }
                | ControlMessage::Resume { .. },
            ),
        ) = (&self.stage, &decoded)
            && self.killed_embedder(&grant.principal, grant.embed.as_deref())
        {
            return self
                .refuse(Refused {
                    reason: Reason::Killed,
                    jti: None,
                })
                .await;
        }
        // The outage model: a fenced node attaches nothing. The refusal doesn't use up the
        // connection's ticket.
        let fenced = match &decoded {
            Ok(
                ControlMessage::Open(_)
                | ControlMessage::Join { .. }
                | ControlMessage::Resume { .. },
            ) => self.state.node.fenced(),
            _ => None,
        };
        if let Some(fenced) = fenced {
            tracing::info!(
                stale_s = fenced.0.as_secs(),
                "an attachment refused: the node is fenced"
            );
            return self
                .error_with(crate::node::GATEWAY_FENCED, fenced.message())
                .await;
        }
        match decoded {
            Ok(ControlMessage::Ping { nonce }) => {
                // A client that pings every heartbeat (the browser's round-trip probe) keeps the
                // traffic going both ways itself: the server's own Ping waits until it stops, so
                // an idle session carries one Ping and one Pong a heartbeat, not two of each.
                self.next_ping = self
                    .next_ping
                    .max(Instant::now() + self.heartbeat + self.heartbeat / 2);
                self.send(&ControlMessage::Pong { nonce }).await
            }
            Ok(ControlMessage::Pong { .. }) => Ok(()),
            Ok(ControlMessage::Error { code, message }) => {
                tracing::warn!(%code, ?message, "the client reported an error");
                Ok(())
            }
            Ok(ControlMessage::Open(open)) => {
                self.asked_pack = open.pack.is_some();
                self.asked_video = open
                    .video
                    .unwrap_or(salsa_proto::video::VideoCodecs::LEGACY);
                self.open_session(open).await
            }
            Ok(ControlMessage::Join {
                session_id,
                egress,
                audio,
                pack,
                video,
            }) => {
                self.asked_pack = pack.is_some();
                self.asked_video = video.unwrap_or(salsa_proto::video::VideoCodecs::LEGACY);
                self.join(session_id, egress.unwrap_or_default(), audio)
                    .await
            }
            Ok(ControlMessage::Resume {
                session_id,
                viewer_id,
                last_seq,
                egress,
                display_seq,
                audio,
                pack,
                video,
            }) => {
                self.asked_pack = pack.is_some();
                self.asked_video = video.unwrap_or(salsa_proto::video::VideoCodecs::LEGACY);
                self.resume(
                    session_id,
                    viewer_id,
                    last_seq,
                    egress.unwrap_or_default(),
                    display_seq,
                    audio,
                )
                .await
            }
            Ok(ControlMessage::Close) => {
                self.close_session().await;
                Ok(())
            }
            Ok(ControlMessage::AuthAnswer(answer)) => self.answer(answer).await,
            Ok(
                m @ (ControlMessage::Hello(_)
                | ControlMessage::Welcome(_)
                | ControlMessage::Opened { .. }
                | ControlMessage::Closed(_)
                | ControlMessage::Joined { .. }
                | ControlMessage::Resumed { .. }
                | ControlMessage::Challenge(_)
                | ControlMessage::Proof(_)
                | ControlMessage::AuthPrompt(_)
                | ControlMessage::Lease { .. }
                | ControlMessage::Watchers(_)
                | ControlMessage::Marks(_)
                | ControlMessage::Files(_)),
            ) => Err(End::protocol(format!("unexpected {}", m.name()))),
            Err(DecodeError::UnknownMessageType) => {
                tracing::debug!("ignoring a control message of an unknown type");
                Ok(())
            }
            Err(e) => self.reject(e).await,
        }
    }

    /// Steps 1–4 of the handshake: `Hello`, the version, the ticket's checks, then `Challenge`
    /// (unless the connection's went ahead of `Hello`: its nonce is the one the proof signs).
    async fn hello(&mut self, decoded: Result<ControlMessage, DecodeError>) -> Result<(), End> {
        let Hello {
            versions,
            client_mode,
            user_agent,
            ticket,
            video_received,
            exact,
            screen,
            exact_zstd,
            packed_many,
        } = match decoded {
            Ok(ControlMessage::Hello(hello)) => hello,
            Ok(other) => {
                return Err(End::close(
                    close_code::NO_HELLO,
                    format!("the first message must be Hello, not {}", other.name()),
                ));
            }
            Err(DecodeError::UnknownMessageType) => {
                return Err(End::close(
                    close_code::NO_HELLO,
                    "the first message must be Hello",
                ));
            }
            Err(e) => return self.reject(e).await,
        };
        // The version comes before the ticket, so a refusal here doesn't spend it.
        let Some(version) =
            salsa_proto::negotiate_version(salsa_proto::SUPPORTED_VERSIONS, &versions)
        else {
            self.send(&ControlMessage::Error {
                code: "unsupported_version".into(),
                message: Some(format!(
                    "this server speaks SWP {:?}; the client offered {versions:?}",
                    salsa_proto::SUPPORTED_VERSIONS,
                )),
            })
            .await?;
            return Err(End::close(
                close_code::UNSUPPORTED_VERSION,
                "no common SWP version",
            ));
        };
        let ticket = Zeroizing::new(ticket);
        let accepted = match self.state.tickets.accept(ticket.as_deref()) {
            Ok(accepted) => accepted,
            Err(refused) => return self.refuse(refused).await,
        };
        // A view ticket only at /swp/live, and only one there. It is spent.
        // An embed view ticket is an embed ticket: the rule below places
        // it, and /swp/live refuses it as it refuses every ticket but a live view's.
        let live =
            matches!(accepted.attachment, Attachment::View { .. }) && accepted.embed.is_none();
        if live != (self.endpoint == Endpoint::Live) {
            return self
                .refuse(Refused {
                    reason: Reason::Endpoint,
                    jti: Some(accepted.jti),
                })
                .await;
        }
        // A listed origin's connection takes only an embed ticket, and an
        // embed ticket is refused on any other, Salsa's own origin and none included. It is spent.
        if accepted.embed.is_some() != (self.endpoint == Endpoint::Embed) {
            return self
                .refuse(Refused {
                    reason: Reason::EmbedOrigin,
                    jti: Some(accepted.jti),
                })
                .await;
        }
        // A killed principal's embed ticket, minted before its kill: the
        // kill ends its embed sessions, and none opens after it. It is spent.
        if self.killed_embedder(&accepted.principal, accepted.embed.as_deref()) {
            return self
                .refuse(Refused {
                    reason: Reason::Killed,
                    jti: Some(accepted.jti),
                })
                .await;
        }
        // The nonce the connection was sent ahead of `Hello`, or a fresh one, sent now.
        let (nonce, sent) = match self.challenge.take() {
            Some(Challenged::Sent(nonce)) => (nonce, true),
            Some(Challenged::Owed) | None => (fresh_nonce(), false),
        };
        let input = pop_input(
            &nonce,
            ticket.as_deref().unwrap_or_default(),
            // The edge the ticket names, which its client was told: the one that signed it,
            // this node or another.
            &accepted.edge,
            // The transport this connection came on: a proof made for the other is refused.
            self.socket.transport(),
        );
        self.stage = Stage::Proof {
            ticket: accepted,
            input,
            offered: Offered {
                version,
                client_mode,
                user_agent,
                video_received,
                exact,
                screen,
                exact_zstd,
                packed_many,
            },
        };
        if sent {
            return Ok(());
        }
        self.challenged = Some(Instant::now());
        self.send(&ControlMessage::Challenge(Challenge { nonce }))
            .await
    }

    /// Steps 5 and 6: the `Proof`, by the ticket's key over this connection's PoP input, then
    /// `Welcome`.
    async fn proof(&mut self, decoded: Result<ControlMessage, DecodeError>) -> Result<(), End> {
        let Stage::Proof {
            ticket,
            input,
            offered,
        } = std::mem::replace(&mut self.stage, Stage::Hello)
        else {
            unreachable!("a Proof is awaited only after Challenge");
        };
        if (self.challenged.take()).is_some_and(|at| at.elapsed() <= hub::LAN_HANDSHAKE) {
            self.lan = true;
        }
        let proved = match decoded {
            Ok(ControlMessage::Proof(Proof { signature })) => {
                ticket.jwk.verifies(input.as_bytes(), &signature)
            }
            Ok(_) | Err(DecodeError::UnknownMessageType) => false,
            Err(e) => return self.reject(e).await,
        };
        if !proved {
            return self
                .refuse(Refused {
                    reason: Reason::Proof,
                    jti: Some(ticket.jti),
                })
                .await;
        }
        self.send(&ControlMessage::Welcome(Welcome {
            version: offered.version,
            connection_id: self.id.clone(),
            server_version: self.server_version.clone(),
            heartbeat_ms: self.heartbeat.as_millis() as u64,
        }))
        .await?;
        // Authenticated: no longer one of its address's unproven connections.
        self.unproven = None;
        tracing::info!(
            jti = %ticket.jti,
            act = ticket.attachment.act(),
            principal = ticket.principal.id(),
            "ticket accepted"
        );
        tracing::info!(
            version = offered.version,
            client_mode = offered.client_mode.as_str(),
            user_agent = offered.user_agent.as_deref().unwrap_or(""),
            video_received = offered.video_received,
            transport = self.socket.transport(),
            "SWP connection open"
        );
        self.video_received = offered.video_received;
        self.exact = offered.exact;
        self.screen = offered.screen;
        self.exact_zstd = offered.exact && offered.exact_zstd;
        self.packed_many = offered.packed_many;
        self.stage = Stage::Open(Grant {
            key: ticket.jwk.thumbprint(),
            principal: ticket.principal,
            attachment: ticket.attachment,
            embed: ticket.embed,
            embed_control: ticket.embed_control,
            used: false,
            signed_in: ticket.login.as_deref().map(|l| self.state.logins.hold(l)),
            unlisted: ticket.unlisted,
        });
        self.next_ping = Instant::now() + self.heartbeat;
        Ok(())
    }

    /// Refuses the ticket: `Error{ticket_refused}`, then close 4003. The log says why, and so
    /// does the `Error` when the store is away (its use couldn't be recorded, or another node's
    /// key couldn't be read, and a new ticket may pass once it is back): no fault of the
    /// client's.
    async fn refuse(&mut self, refused: Refused) -> Result<(), End> {
        tracing::warn!(
            reason = refused.reason.as_str(),
            jti = refused.jti.as_deref().map(tracing::field::display),
            "ticket refused"
        );
        if refused.reason == Reason::StoreAway {
            self.error_with("ticket_refused", crate::api::STORE_AWAY.into())
                .await?;
            return Err(End::close(
                close_code::TICKET_REFUSED,
                "ticket refused: store_away",
            ));
        }
        self.error("ticket_refused").await?;
        Err(End::close(close_code::TICKET_REFUSED, "ticket refused"))
    }

    /// Reports a message that failed to decode, then ends the connection as a protocol error.
    async fn reject(&mut self, error: DecodeError) -> Result<(), End> {
        self.send(&ControlMessage::Error {
            code: error.code().into(),
            message: None,
        })
        .await?;
        Err(End::protocol(format!("bad control message: {error}")))
    }

    async fn send(&mut self, message: &ControlMessage) -> Result<(), End> {
        self.send_on(CONTROL, &message.encode()).await
    }

    /// `len` bytes of the attachment's queue have reached the socket: tells the hub when that
    /// clears the backpressure threshold.
    async fn drained(&mut self, len: u64) {
        if let Some(a) = &self.attached
            && a.queued.sub(len)
        {
            let (_, hub, attach) = &a.slot;
            hub.send(hub::Cmd::Drained {
                viewer_id: attach.viewer_id.clone(),
                queued: a.queued.get(),
            })
            .await;
        }
    }

    /// Sends `payload` as one message on `channel`, encoded into one buffer of its exact size
    /// ([`encode_message`]) that the transport takes.
    async fn send_on(&mut self, channel: u64, payload: &[u8]) -> Result<(), End> {
        let mut wire = Vec::new();
        encode_message(channel, payload, &mut wire);
        self.socket.send(wire).await.map_err(|()| End::Gone)
    }

    async fn finish(self, end: End) {
        let End::Close(code, reason) = end else {
            tracing::debug!("SWP connection gone");
            self.socket.gone();
            return;
        };
        if [
            close_code::GOING_AWAY,
            close_code::NORMAL,
            close_code::MOVED,
        ]
        .contains(&code)
        {
            tracing::debug!(code, %reason, "closing the SWP connection");
        } else {
            tracing::info!(code, %reason, "closing the SWP connection");
        }
        self.socket.close(code, truncate_reason(reason)).await;
    }
}

/// Once `token` is cancelled, or never without one.
async fn ended(token: Option<&CancellationToken>) {
    match token {
        Some(token) => token.cancelled().await,
        None => std::future::pending().await,
    }
}

/// The attachment's next event (`None` if its hub is gone), or never without one.
async fn next_event(attached: &mut Option<Attached>) -> Option<ConnEvent> {
    match attached {
        Some(a) => a.events.recv().await,
        None => std::future::pending().await,
    }
}

/// A session's appearance: the client's, or the defaults for what it didn't send.
pub(crate) fn appearance(
    theme: Option<terminal::Theme>,
    cell_px: Option<[u16; 2]>,
) -> salsa_ipc::Appearance {
    salsa_ipc::Appearance {
        theme: theme.unwrap_or(DEFAULT_THEME),
        cell_px: cell_px.unwrap_or(DEFAULT_CELL_PX),
    }
}

fn mouse_button(button: terminal::MouseButton) -> MouseButton {
    use terminal::MouseButton as B;
    match button {
        B::None => MouseButton::None,
        B::Left => MouseButton::Left,
        B::Middle => MouseButton::Middle,
        B::Right => MouseButton::Right,
        B::WheelUp => MouseButton::WheelUp,
        B::WheelDown => MouseButton::WheelDown,
        B::WheelLeft => MouseButton::WheelLeft,
        B::WheelRight => MouseButton::WheelRight,
        B::Back => MouseButton::Back,
        B::Forward => MouseButton::Forward,
    }
}

/// A `Pointer` as the adapter takes it: its number stays at the edge.
fn pointer_input(p: &salsa_proto::input::Pointer) -> ToAdapter {
    ToAdapter::Pointer(PointerInput {
        x: p.x,
        y: p.y,
        buttons: p.buttons,
        wheel: p.wheel.map(|w| match w {
            Wheel::Up => WheelStep::Up,
            Wheel::Down => WheelStep::Down,
            Wheel::Left => WheelStep::Left,
            Wheel::Right => WheelStep::Right,
        }),
        relative: p.relative,
    })
}

/// A WebSocket close reason is at most 123 bytes, and a session's close carries the same.
fn truncate_reason(mut reason: String) -> String {
    if reason.len() > 123 {
        let mut end = 123;
        while !reason.is_char_boundary(end) {
            end -= 1;
        }
        reason.truncate(end);
    }
    reason
}

fn connection_id() -> String {
    crate::random_id::<12>("c-")
}

/// The layout an `Open` asks an rdp target to connect with: `Open.keyboard`,
/// which the decoder took only from its closed list of ids; `None` connects with US.
pub(crate) fn open_keyboard(open: &salsa_proto::control::Open) -> Option<KeyboardLayout> {
    open.keyboard.as_deref().and_then(KeyboardLayout::from_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A link is a LAN's by what its handshake showed (this machine's own, or a `Challenge`
    /// answered in time) or by a measured round trip within the bound; one nothing was measured
    /// on is none.
    #[test]
    fn a_lan_is_a_short_round_trip_or_this_machine() {
        let ms = Duration::from_millis;
        assert!(lan_link(true, None));
        assert!(lan_link(true, Some(ms(200))), "this machine, however slow");
        assert!(lan_link(false, Some(ms(3))));
        assert!(lan_link(false, Some(hub::LAN_HANDSHAKE)));
        assert!(!lan_link(false, Some(ms(20))));
        assert!(!lan_link(false, None), "nothing measured");
    }

    /// A link is near (a `full` rdp opener's passthrough) by a round trip within a frame's
    /// interval: a LAN's, and a wired link to a city nearby; not a link across a continent, a
    /// phone's, nor one nothing was measured on.
    #[test]
    fn a_near_link_is_a_round_trip_within_a_frame_interval() {
        let ms = Duration::from_millis;
        assert!(near_link(true, None), "this machine");
        assert!(near_link(false, Some(ms(3))), "a LAN");
        assert!(near_link(false, Some(ms(20))));
        assert!(near_link(false, Some(hub::NEAR_TRIP)));
        assert!(!near_link(false, Some(hub::NEAR_TRIP + ms(1))));
        assert!(!near_link(false, Some(ms(40))));
        assert!(!near_link(false, Some(ms(120))));
        assert!(!near_link(false, None), "nothing measured");
        assert!(hub::NEAR_TRIP > hub::LAN_HANDSHAKE);
    }

    #[test]
    fn auth_answers_reach_only_the_open_prompt() {
        // No prompt yet, or no session opening: nothing to answer.
        let mut gate = Outstanding::default();
        assert!(!gate.answer(true, 1, 2));
        gate.prompted(1, 2);
        assert!(
            !gate.answer(false, 1, 2),
            "a session that is open, or isn't ours"
        );
        // A wrong round or a wrong count: refused, and the prompt stays.
        assert!(!gate.answer(true, 2, 2));
        assert!(!gate.answer(true, 1, 1));
        assert!(!gate.answer(true, 1, 3));
        // The outstanding round and count: forwarded once.
        assert!(gate.answer(true, 1, 2));
        assert!(!gate.answer(true, 1, 2), "a second answer");
        // The next round replaces it; the old round no longer answers.
        gate.prompted(2, 1);
        assert!(!gate.answer(true, 1, 2));
        gate.prompted(3, 1);
        assert!(
            !gate.answer(true, 2, 1),
            "a round superseded before it was answered"
        );
        assert!(gate.answer(true, 3, 1));
    }

    #[test]
    fn close_reasons_fit_in_a_close_frame() {
        assert_eq!(truncate_reason("short".into()), "short");
        let long = "é".repeat(100);
        let cut = truncate_reason(long);
        assert!(cut.len() <= 123 && cut.chars().all(|c| c == 'é'));
    }

    #[test]
    fn swp_dev_latency_param() {
        let ms = |q: Option<&str>| dev_latency(q, true).map(|d| d.as_millis());
        assert_eq!(ms(None), Ok(0));
        assert_eq!(ms(Some("")), Ok(0));
        assert_eq!(ms(Some("join=s-1")), Ok(0));
        assert_eq!(ms(Some("dev_latency_ms=0")), Ok(0));
        assert_eq!(ms(Some("dev_latency_ms=100")), Ok(100));
        assert_eq!(ms(Some("dev_latency_ms=1000")), Ok(1000));
        assert_eq!(ms(Some("a=b&dev_latency_ms=7&c")), Ok(7));
        for bad in [
            "1001", "-1", "abc", "1.5", "", "10000", "+5", "1e2", "100ms",
        ] {
            assert_eq!(
                ms(Some(&format!("dev_latency_ms={bad}"))),
                Err(()),
                "{bad:?}"
            );
        }
        // Without --dev, the parameter is ignored, whatever its value.
        for q in [
            "dev_latency_ms=100",
            "dev_latency_ms=abc",
            "dev_latency_ms=",
        ] {
            assert_eq!(dev_latency(Some(q), false), Ok(Duration::ZERO), "{q}");
        }
    }

    #[test]
    fn connection_ids_are_distinct() {
        let a = connection_id();
        assert_eq!(a.len(), 26);
        assert_ne!(a, connection_id());
    }
}
