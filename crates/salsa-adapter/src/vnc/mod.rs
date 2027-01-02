//! A desktop session over VNC: Salsa's own RFB 3.8 client, in the adapter's sandbox,
//! which turns the target's framebuffer updates into SWP's display stream.
//!
//! - **The connection** comes from the dialer, as for SSH ([`crate::dial`]); the adapter opens
//!   none. The handshake ([`rfb::handshake`]) asks for ZRLE, Raw, CopyRect, Cursor and
//!   DesktopSize, and a person's session for Tight (lossless, [`tight`]) first and
//!   ExtendedDesktopSize too.
//! - **Tight's JPEG** (`docs/design/display-and-media.md` §6): while the edge says a passthrough
//!   primary on the LAN watches (`ToAdapter::Jpeg`), a person's session asks its server for a JPEG
//!   quality level too (a new SetEncodings, from the pacer), and passes each JPEG rect on as it
//!   came, checked, as SWP's `jpeg`. Once it has asked, it takes JPEG rects for the rest of the
//!   session: a server may send one it composed before it read the SetEncodings that stopped
//!   them. An agent's session never asks, and refuses one.
//! - **Threads,** besides the IPC reader and writer:
//!   - the session's own (the reader): it reads the server's messages, checks every rect before
//!     anything of it is forwarded, and translates it ([`translate`]). It keeps no framebuffer;
//!   - the pacer: it owns the socket's write side. It writes the controller's input as it
//!     arrives, never behind an update being read or translated, and sends each
//!     FramebufferUpdateRequest when the viewers, the recorder and the person's link allow.
//! - **The display stream** goes to the recorder (kinds 32 and 33) and then to the edge, in
//!   [`FromAdapter::Display`] batches of at most 1 MiB. Its order is one: the pacer writes an
//!   `Epoch` only between updates, under the lock the reader takes to begin and end one.
//! - **Requests**: one at a time, for the whole framebuffer. The next goes out once
//!   the update is translated, no attached viewer is congested, and the recorder has less than
//!   4 MiB pending. A server owes one update for whatever requests it holds: x11vnc 0.9.17
//!   answered five outstanding requests with one update, and holds an incremental request on an
//!   idle screen for as long as nothing changes. So a refresh (a viewer joined or resumed) that
//!   finds a request in flight waits for its update at most [`REFRESH_NUDGE`], then asks for a
//!   full update; once that one is in, the refresh's `Epoch` and its own full update follow.
//!   Existing viewers never see an update drawn on a new epoch's black surface. The edge's
//!   `NewEpoch` (a restarted `salsa frame` starts at the next `Epoch`)
//!   is such a refresh, and is answered `EpochAnswer{started: true}` just after its `Epoch`.
//! - **The person's link** (`docs/design/display-and-media.md` §6): the edge says when the link
//!   of a viewer holds as many bytes in flight as it carries, its bandwidth-delay product
//!   (`ToAdapter::LinkFull`: the opener's, measured by the edge's rate control). No request goes
//!   while one is full, as while a viewer is congested; on a link that never fills, none waits.
//! - **The floor** (`docs/design/display-and-media.md` §3): while the edge says so
//!   (`ToAdapter::Paced`: an agent's desktop that no one watches, between the agent's calls), an
//!   incremental request waits until [`ipc::PACED_EVERY`] after the last update. A still screen's
//!   request is with the server all the same, so its first change comes at once. When the edge
//!   lifts it, a request that waited goes at once, and with it one for a single pixel, not
//!   incremental, which a server answers though nothing changed: that update holds whatever
//!   changed meanwhile, and `CaughtUp` follows it. So does a request sent less than
//!   [`ipc::CATCH_UP`] before: its answer may be on its way. Told again while it holds, the next
//!   [`ipc::LOOK_UPDATES`] requests don't wait: the edge measures how fast something moves.
//! - **Continuous updates** ([`Continuous`]): a person's session asks for ContinuousUpdates and
//!   Fence (TigerVNC's and TurboVNC's). A server that has the first says so
//!   (EndOfContinuousUpdates), and from then on the session enables them where its next
//!   incremental request would have gone: the server sends each update as the screen changes,
//!   with no request between them. Whatever would have held or changed that request (a full
//!   link, a congested viewer, the recorder, a refresh, a new size) ends them first, and the
//!   server's EndOfContinuousUpdates says that no update follows unasked: the refresh's `Epoch`
//!   and the full update's request go as they do with any server, and the hold is the same hold.
//!   The server's fence requests are answered in order with its updates, once what came before
//!   each is translated: TigerVNC times the target's leg by them, and slows to what the session
//!   reads. A server with neither (x11vnc) is paced by requests alone.
//! - **The clipboard** is RFB's cut text ([`cut`]): the pacer writes the
//!   controller's text as a `ClientCutText`, in order with its keys; the reader hands each
//!   `ServerCutText` to the edge, which decides it, except an echo of what the session sent and a
//!   repeat within two seconds. With a server that has the Extended Clipboard the text is UTF-8:
//!   the reader passes the server's `caps`, `request`, `peek` and `notify` to the pacer, which
//!   writes the answers, and inflates its `provide` itself. When the target's policy keeps its
//!   text there (`from_remote` off), the server's `notify` gets no `request`: the reader sends
//!   the edge a `policy` notice in the text's place.
//! - **The size**: a person's page owns it, as an rdp desktop's. Its
//!   controller's `DesktopResize` goes to the server as a SetDesktopSize once the server has sent
//!   an ExtendedDesktopSize rect, which says it takes one: one at a time, the newest once the
//!   server answered the last, never one it refused or the size it is. A server without the
//!   extension (x11vnc) keeps its size, and its session goes on as before.
//! - **The keyboard** ([`keyboard`]): a person's session asks for QEMU's Extended Key Event and
//!   LED state. Once the server confirms the first, a key with its scancode goes by it; with the
//!   second, the server's lock keys are toggled to the page's `Sync` before the controller's next
//!   key. A server without them (x11vnc) takes keysyms, as before.

use std::collections::HashSet;
use std::io::Write;
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use salsa_ipc::{
    self as ipc, ClipText, DisplayOut, FailCode, FromAdapter, HistoryAnswer, InheritedIpc,
    NamedSecret, PointerInput, Query, RecordingSetup, ToAdapter, VncTarget, WheelStep,
};
use salsa_proto::channel::CURSOR;
use salsa_proto::cursor::{CursorMessage, MAX_CURSOR_COORD};
use salsa_proto::display::{DisplayMessage, EpochReason};
use salsa_rec::kind;

use crate::recorder::{self, End, Recorder, lock};
use crate::{Args, Failure, ipc_writer};

pub mod ard;
pub mod cut;
#[doc(hidden)]
pub mod fuzzing;
pub mod inflate;
pub mod keyboard;
pub mod rfb;
pub mod socket;
pub mod tight;
pub mod vencrypt;

pub use socket::Socket;
pub mod translate;
pub mod zrle;

use rfb::{Connected, ReadError, Reader, Rect, encoding};
use translate::{SURFACE, Translator};

/// How often the pacer looks again while a request is held (the recorder's pending bytes drain
/// without an event) or a refresh waits for its nudge.
pub const PACE_CHECK: Duration = Duration::from_millis(10);
/// How often it looks with nothing held and no refresh waiting. Everything it then waits for
/// comes as an event (the reader's `UpdateDone`, the controller's input, a viewer), so an idle
/// session's pacer sleeps; this only bounds what a missed event could cost.
pub const PACE_IDLE: Duration = Duration::from_secs(1);
/// How long a refresh waits for the request in flight before it asks for a full update.
pub const REFRESH_NUDGE: Duration = Duration::from_millis(100);
/// Requests are held while the recorder has this much pending: half its cap.
pub const RECORDER_HOLD: usize = recorder::MAX_PENDING / 2;
/// How long one write to the server may make no progress. The pacer is the only writer, and takes
/// `Stop` between writes: a server that stopped reading would hold it, and the session, for good.
/// After this long with its buffers full the server is gone, and the session ends as closed by it.
pub const SEND_TIMEOUT: Duration = Duration::from_secs(10);
/// The most answers to the server's fence requests that wait for the pacer at once. The server
/// sends the requests, so their queue is bounded: one more is dropped unanswered. TigerVNC has a
/// few in flight, one or two an update.
pub const FENCES_WAITING_MAX: usize = 256;

/// `OpenVnc`'s fields.
pub struct OpenVnc {
    pub target: VncTarget,
    pub controller: String,
    pub password: Option<NamedSecret>,
    /// An agent's session.
    pub agent: bool,
    /// A target reached over WebSocket.
    pub websocket: Option<salsa_ipc::WebSocketTransport>,
    /// The target's clipboard policy: with `from_remote` off the server's text is never
    /// asked for.
    pub clipboard: ipc::ClipboardPolicy,
}

/// What the session's pacer hears: the controller's input, the viewers, and the reader.
#[derive(Debug)]
pub enum Event {
    Pointer(PointerInput),
    KeySym {
        keysym: u32,
        down: bool,
        /// The key's set-1 scancode, if the page knew one (SWP `KeySym.code`).
        code: Option<u16>,
    },
    /// The controller's lock states (SWP `Sync.locks`).
    Sync(u8),
    /// The server confirmed QEMU's Extended Key Event, from the reader.
    QemuKeys,
    /// The server said that it is built on LibVNCServer, from the reader.
    LibVncServer,
    /// The server's LED state, from the reader.
    Leds(u8),
    /// The controller's clipboard text, which the edge allowed.
    Clipboard(ClipText),
    /// The controller's rich clipboard with no text: VNC carries none of its formats,
    /// and the controller gets an `unsupported` notice that names the format (its image, or
    /// its HTML).
    ClipboardUnsupported(ipc::ClipFormat),
    /// The size the controller's page wants (`DesktopResize`; its scale is RDP's alone).
    Resize {
        width: u16,
        height: u16,
    },
    /// The server's Extended Clipboard messages wait in the session's [`cut::Asked`], from the
    /// reader: the pacer answers them.
    Extended,
    AddViewer(String),
    Resume(String),
    /// The floor holds the requests, or lets them go (`ToAdapter::Paced`).
    Paced {
        on: bool,
        seq: u32,
    },
    /// Whether the server still answers (`ToAdapter::Alive`).
    Alive(u32),
    /// The edge's `NewEpoch`: a refresh, answered `EpochAnswer{started:
    /// true}` once its `Epoch` has gone.
    NewEpoch,
    Detach(String),
    Remove(String),
    Backpressure {
        viewer: String,
        queued: u64,
    },
    /// Whether to ask the server for Tight's JPEG (`ToAdapter::Jpeg`).
    Jpeg(bool),
    /// A viewer's link holds as many bytes in flight as it carries, or no longer does
    /// (`ToAdapter::LinkFull`).
    LinkFull {
        viewer: String,
        full: bool,
    },
    /// The server's fence request, from the reader: its answer is the pacer's to write.
    Fence {
        flags: u32,
        payload: Vec<u8>,
    },
    /// The server's EndOfContinuousUpdates, from the reader: it has the extension, or it ended
    /// them.
    ContinuousEnded,
    /// Input froze (`fail_closed`): release what is held.
    Freeze,
    /// The reader finished an update.
    UpdateDone,
    /// End the session.
    Stop,
}

/// The dev stats: `{"pss_kb", "frames", "display_bytes", "epochs", "agent", "rects", "tight",
/// "keyboard", "pacing"}`.
#[derive(Debug, Default)]
pub struct Stats {
    pub frames: AtomicU64,
    pub display_bytes: AtomicU64,
    pub epochs: AtomicU64,
    /// An agent's session.
    pub agent: bool,
    /// The drawing rects read, by encoding: which the server chose.
    pub rects: RectCounts,
    /// Tight's rects, by form.
    pub tight: TightForms,
    /// The keyboard extensions' state.
    pub keyboard: KeyboardStats,
    /// The requests' pacing.
    pub pacing: PacingStats,
}

/// The stats' `pacing`: `{"requests", "link_holds", "continuous", "continuous_starts",
/// "fences"}`.
#[derive(Debug, Default)]
pub struct PacingStats {
    /// FramebufferUpdateRequests sent.
    pub requests: AtomicU64,
    /// How many times a viewer's full link began to hold the requests.
    pub link_holds: AtomicU64,
    /// Continuous updates are enabled now, and how many times they were.
    pub continuous: AtomicBool,
    pub continuous_starts: AtomicU64,
    /// The server's fence requests answered.
    pub fences: AtomicU64,
    /// The floor holds the requests now.
    pub paced: AtomicBool,
}

/// The stats' `keyboard`: `{"qemu_keys", "leds", "lock_toggles", "qemu_key_events"}`.
#[derive(Debug, Default)]
pub struct KeyboardStats {
    /// The server confirmed QEMU's Extended Key Event.
    pub qemu_keys: AtomicBool,
    /// The server's lock states as the session knows them (`Sync.locks`' bits), plus one: 0
    /// until the server has reported its LED state.
    pub leds: AtomicU64,
    /// Lock keys the session toggled, to set the server's locks to the page's.
    pub lock_toggles: AtomicU64,
    /// Keys sent as QEMU's Extended Key Event.
    pub qemu_key_events: AtomicU64,
}

/// The stats' `tight`: `{"fill", "copy", "palette", "gradient", "jpeg"}`, Tight's rects by
/// form, and `jpeg_asked`: whether the session asks for JPEG now.
#[derive(Debug, Default)]
pub struct TightForms {
    pub fill: AtomicU64,
    pub copy: AtomicU64,
    pub palette: AtomicU64,
    pub gradient: AtomicU64,
    pub jpeg: AtomicU64,
    pub jpeg_asked: AtomicBool,
}

impl TightForms {
    fn count(&self, kind: tight::Kind) {
        match kind {
            tight::Kind::Fill => &self.fill,
            tight::Kind::Copy => &self.copy,
            tight::Kind::Palette => &self.palette,
            tight::Kind::Gradient => &self.gradient,
            tight::Kind::Jpeg => &self.jpeg,
        }
        .fetch_add(1, Ordering::Relaxed);
    }
}

/// The stats' `rects`: `{"raw", "copy_rect", "zrle", "tight"}`.
#[derive(Debug, Default)]
pub struct RectCounts {
    pub raw: AtomicU64,
    pub copy_rect: AtomicU64,
    pub zrle: AtomicU64,
    pub tight: AtomicU64,
}

impl DisplayBytes for Stats {
    fn display_bytes(&self) -> &AtomicU64 {
        &self.display_bytes
    }
}

impl Stats {
    pub fn json(&self) -> String {
        serde_json::json!({
            "pss_kb": salsa_sandbox::pss::pss_kb(),
            "frames": self.frames.load(Ordering::Relaxed),
            "display_bytes": self.display_bytes.load(Ordering::Relaxed),
            "epochs": self.epochs.load(Ordering::Relaxed),
            "agent": self.agent,
            "rects": {
                "raw": self.rects.raw.load(Ordering::Relaxed),
                "copy_rect": self.rects.copy_rect.load(Ordering::Relaxed),
                "zrle": self.rects.zrle.load(Ordering::Relaxed),
                "tight": self.rects.tight.load(Ordering::Relaxed),
            },
            "tight": {
                "fill": self.tight.fill.load(Ordering::Relaxed),
                "copy": self.tight.copy.load(Ordering::Relaxed),
                "palette": self.tight.palette.load(Ordering::Relaxed),
                "gradient": self.tight.gradient.load(Ordering::Relaxed),
                "jpeg": self.tight.jpeg.load(Ordering::Relaxed),
                "jpeg_asked": self.tight.jpeg_asked.load(Ordering::Relaxed),
            },
            "keyboard": {
                "qemu_keys": self.keyboard.qemu_keys.load(Ordering::Relaxed),
                "leds": self.keyboard.leds.load(Ordering::Relaxed).checked_sub(1),
                "lock_toggles": self.keyboard.lock_toggles.load(Ordering::Relaxed),
                "qemu_key_events": self.keyboard.qemu_key_events.load(Ordering::Relaxed),
            },
            "pacing": {
                "requests": self.pacing.requests.load(Ordering::Relaxed),
                "link_holds": self.pacing.link_holds.load(Ordering::Relaxed),
                "paced": self.pacing.paced.load(Ordering::Relaxed),
                "continuous": self.pacing.continuous.load(Ordering::Relaxed),
                "continuous_starts": self.pacing.continuous_starts.load(Ordering::Relaxed),
                "fences": self.pacing.fences.load(Ordering::Relaxed),
            },
        })
        .to_string()
    }
}

/// How a session's serving ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The pacer was told to stop: `Shutdown`, or the recorder.
    Stopped,
    /// The target closed the connection.
    TargetClosed,
    /// The target broke RFB; the detail never holds pixel data.
    Protocol(String),
}

/// Runs a desktop session to its end: called after the sandbox, with `OpenVnc`.
pub fn run(
    args: &Args,
    ipc: InheritedIpc,
    open: OpenVnc,
    dial: OwnedFd,
    recording: Option<(std::fs::File, RecordingSetup)>,
) -> Result<()> {
    let (out_tx, out_rx) = mpsc::channel::<FromAdapter>();
    let (events_tx, events_rx) = mpsc::channel::<Event>();
    let writer = std::thread::Builder::new()
        .name("ipc-writer".into())
        .spawn(move || ipc_writer(ipc, out_rx))?;
    let (recorder, recorded) = match recording {
        Some((file, setup)) => {
            let hooks = hooks(out_tx.clone(), events_tx.clone());
            let (recorder, done) = Recorder::start(&args.session, file, setup, hooks)?;
            (Some(recorder), Some(done))
        }
        None => (None, None),
    };
    let stats = Arc::new(Stats {
        agent: open.agent,
        ..Stats::default()
    });
    // Set while the handshake goes on: a `Shutdown` then shuts the target's socket down.
    let socket: Arc<Mutex<Option<Socket>>> = Arc::default();
    let stopping: Arc<AtomicBool> = Arc::default();
    {
        let (events, out, recorder) = (events_tx.clone(), out_tx.clone(), recorder.clone());
        let (stats, socket, stopping) = (stats.clone(), socket.clone(), stopping.clone());
        std::thread::Builder::new()
            .name("ipc-reader".into())
            .spawn(move || {
                ipc_reader(
                    ipc,
                    &events,
                    &out,
                    recorder.as_ref(),
                    &stats,
                    &socket,
                    &stopping,
                );
            })?;
    }
    let ended = session(
        &args.session,
        open,
        dial,
        &socket,
        stopping,
        (events_tx, events_rx),
        out_tx.clone(),
        recorder.clone(),
        stats,
    );
    if let Some(r) = &recorder {
        r.end(Instant::now(), &ended);
    }
    drop(out_tx);
    if let (Some(recorder), Some(done)) = (recorder, recorded) {
        drop(recorder);
        let _ = done.recv_timeout(recorder::FINAL_WRITE + Duration::from_millis(200));
    }
    let _ = writer.join();
    Ok(())
}

/// The VNC session's recorder hooks: a freeze and a stop go to the pacer.
pub(crate) fn hooks(out: Sender<FromAdapter>, events: Sender<Event>) -> recorder::Hooks {
    let stop = events.clone();
    desktop_hooks(
        out,
        move || {
            let _ = events.send(Event::Freeze);
        },
        move || {
            let _ = stop.send(Event::Stop);
        },
    )
}

/// A desktop session's recorder hooks (VNC's and RDP's): its notices and failure go to the edge,
/// a freeze (a `recording` or `locking` notice that blocks) calls `freeze`, which releases the input the
/// controller holds, and its stop calls `stop`, which ends the session.
pub(crate) fn desktop_hooks(
    out: Sender<FromAdapter>,
    freeze: impl Fn() + Send + 'static,
    stop: impl Fn() + Send + 'static,
) -> recorder::Hooks {
    recorder::Hooks {
        edge: Box::new(move |m| {
            if let FromAdapter::Notice(n) = &m
                && (n.kind == "recording" || n.kind == "locking")
                && !n.allowed
            {
                freeze();
            }
            let _ = out.send(m);
        }),
        stop: Box::new(stop),
    }
}

/// Dials, shakes hands, and serves: the recording's end.
#[allow(clippy::too_many_arguments)]
fn session(
    id: &str,
    open: OpenVnc,
    dial: OwnedFd,
    socket: &Mutex<Option<Socket>>,
    stopping: Arc<AtomicBool>,
    events: (Sender<Event>, Receiver<Event>),
    out: Sender<FromAdapter>,
    recorder: Option<Recorder>,
    stats: Arc<Stats>,
) -> End {
    let failed = |(code, message): Failure| {
        tracing::info!(session = %id, code = code.as_str(), "{message}");
        let _ = out.send(FromAdapter::Failed { code, message });
        End::OpenFailed(code)
    };
    let OpenVnc {
        target,
        controller,
        password,
        agent,
        websocket,
        clipboard,
    } = open;
    // Over WebSocket, the relay's end of its socketpair, and its failure's slot. A
    // Proxmox console's VNC password is its ticket's, whatever the target names.
    let mut password = password;
    // A Proxmox console's guest, in words.
    let mut console = None;
    let (dialed, relay_failure) = match websocket {
        None => (dial_tcp(dial).map(Socket::from), None),
        Some(transport) => match dial_websocket(dial, transport) {
            Ok((link, ticket)) => {
                if let Some(ticket) = ticket {
                    console = Some(ticket.guest().to_owned());
                    password = Some(salsa_ipc::NamedSecret {
                        name: "the console's ticket".into(),
                        value: ticket.vnc_password(),
                    });
                }
                (Ok(Socket::Unix(link.local)), Some(link.failure))
            }
            Err(failure) => (Err(failure), None),
        },
    };
    let relayed = |failure: Failure| crate::ws::relayed(relay_failure.as_ref(), failure);
    let mut stream = match dialed {
        Ok(stream) => stream,
        Err(failure) => return failed(failure),
    };
    match stream.try_clone() {
        Ok(clone) => *lock(socket) = Some(clone),
        Err(e) => return failed((FailCode::Internal, format!("the VNC socket: {e}"))),
    }
    let credentials = rfb::Credentials {
        user: (!target.user.is_empty()).then_some(target.user.as_str()),
        password: password.as_ref().map(|p| p.value.expose()),
        host: &target.host,
        cert: target.cert.as_ref(),
    };
    let shaken = rfb::handshake(&mut stream, credentials, rfb::HANDSHAKE_TIMEOUT, agent);
    // The password leaves only as the DES response, encrypted under ARD, or inside VeNCrypt's TLS:
    // it is zeroized here.
    drop(password);
    let connected = match (shaken.map_err(relayed), console) {
        (Ok(connected), _) => connected,
        // A console whose stream ends in the handshake had nothing to show: Proxmox's way of
        // refusing a guest that isn't running.
        (
            Err((
                FailCode::TargetProtocol | FailCode::TargetUnreachable | FailCode::TargetClosed,
                detail,
            )),
            Some(guest),
        ) => return failed(crate::proxmox::ended_early(&guest, &detail)),
        (Err((FailCode::TargetProtocol, detail)), _) => {
            tracing::warn!(session = %id, %detail, "rfb protocol violation");
            return failed((FailCode::TargetProtocol, detail));
        }
        (Err(failure), _) => return failed(failure),
    };
    // Connected: the pacer owns the socket from here, and shuts it down at `Stop` after what was
    // queued before it (a holder's text's clear, say), not the IPC reader at `Shutdown`.
    *lock(socket) = None;
    tracing::info!(
        session = %id,
        host = %target.host,
        port = target.port,
        security = connected.security,
        rfb = connected.rfb,
        width = connected.width,
        height = connected.height,
        "vnc connected"
    );
    let serve = Serve {
        controller,
        out: out.clone(),
        recorder,
        stats,
        stopping,
        from_remote: clipboard.from_remote,
    };
    let outcome = serve.run(stream, connected, events);
    // A WebSocket relay that failed on a protocol violation ended the stream.
    let outcome = match (
        &outcome,
        relay_failure.as_ref().and_then(|s| lock(s).clone()),
    ) {
        (Outcome::TargetClosed, Some((FailCode::TargetProtocol, detail))) => {
            Outcome::Protocol(detail)
        }
        _ => outcome,
    };
    match outcome {
        Outcome::Stopped => End::Closed,
        Outcome::TargetClosed => {
            tracing::info!(session = %id, "the VNC server closed the connection");
            let _ = out.send(FromAdapter::Exited {
                status: None,
                signal: None,
            });
            End::TargetClosed
        }
        Outcome::Protocol(detail) => {
            tracing::warn!(session = %id, %detail, "rfb protocol violation");
            let _ = out.send(FromAdapter::Failed {
                code: FailCode::TargetProtocol,
                message: format!("the VNC server broke the protocol: {detail}"),
            });
            End::Failed(FailCode::TargetProtocol)
        }
    }
}

/// The dialed TCP socket, blocking, with no delay.
fn dial_tcp(dial: OwnedFd) -> Result<std::net::TcpStream, Failure> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| (FailCode::Internal, format!("a runtime for the dial: {e}")))?;
    let tcp = runtime.block_on(crate::dial(dial))?;
    let tcp = tcp
        .into_std()
        .and_then(|tcp| tcp.set_nonblocking(false).map(|()| tcp))
        .map_err(|e| {
            (
                FailCode::TargetUnreachable,
                format!("the dialed socket: {e}"),
            )
        })?;
    let _ = tcp.set_nodelay(true);
    Ok(tcp)
}

/// What [`dial_websocket`] opened: the relay's link, and a Proxmox console's ticket.
type Dialed = (crate::ws::Link, Option<crate::proxmox::Ticket>);

/// Dials a WebSocket target on a thread of its own, whose runtime then runs
/// the relay for the session's life: the relay's end of the socketpair, blocking. A Proxmox
/// console's WebSocket is its ticket's, which comes back too.
fn dial_websocket(
    dial: OwnedFd,
    transport: salsa_ipc::WebSocketTransport,
) -> Result<Dialed, Failure> {
    let (tx, rx) = std::sync::mpsc::channel::<Result<Dialed, Failure>>();
    let started = std::thread::Builder::new()
        .name("ws-relay".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(e) => {
                    let _ = tx.send(Err((
                        FailCode::Internal,
                        format!("a runtime for the WebSocket: {e}"),
                    )));
                    return;
                }
            };
            runtime.block_on(async move {
                let opened = async {
                    let (ws, ticket) = crate::proxmox::open(dial, &transport, false).await?;
                    // The header values zeroize here.
                    drop(transport);
                    Ok((crate::ws::spawn_relay(ws)?, ticket))
                }
                .await;
                let ok = opened.is_ok();
                let _ = tx.send(opened);
                if ok {
                    // The relay runs until the WebSocket or the session's end closes.
                    std::future::pending::<()>().await;
                }
            });
        });
    if let Err(e) = started {
        return Err((FailCode::Internal, format!("the WebSocket's thread: {e}")));
    }
    let (link, ticket) = rx.recv().map_err(|_| {
        (
            FailCode::Internal,
            "the WebSocket's thread ended".to_owned(),
        )
    })??;
    link.local
        .set_nonblocking(false)
        .map_err(|e| (FailCode::Internal, format!("the WebSocket's socket: {e}")))?;
    Ok((link, ticket))
}

/// Whether `m` is an RDP session's own message, which a VNC session drops without a line: its keys
/// and acks, since the edge sends `FramesDone` for every desktop session;
/// its Suppress Output; its lock states (RFB has no
/// such message); and its playout delay (a vnc session has no sound); and the
/// link its autodetect answers from (RFB has no autodetect). Its `DesktopResize` is VNC's
/// too: ExtendedDesktopSize. Its `NewEpoch` is VNC's too: a refresh.
pub(crate) fn rdp_only(m: &ToAdapter) -> bool {
    matches!(
        m,
        ToAdapter::Scancode { .. }
            | ToAdapter::AudioDelay { .. }
            | ToAdapter::FramesDone { .. }
            | ToAdapter::SuppressOutput { .. }
            | ToAdapter::Link { .. }
    )
}

/// Reads the edge's messages: input, viewers and backpressure go to the pacer; the queries and
/// the dev probe are answered here; `Shutdown`, or the end of the socket, stops the session.
fn ipc_reader(
    ipc: InheritedIpc,
    events: &Sender<Event>,
    out: &Sender<FromAdapter>,
    recorder: Option<&Recorder>,
    stats: &Stats,
    socket: &Mutex<Option<Socket>>,
    stopping: &AtomicBool,
) {
    let to_pacer = |e| events.send(e).is_ok();
    loop {
        let forwarded = match ipc.recv::<ToAdapter>() {
            Ok(Some(ToAdapter::Pointer(p))) => to_pacer(Event::Pointer(p)),
            Ok(Some(ToAdapter::KeySym { keysym, down, code })) => {
                to_pacer(Event::KeySym { keysym, down, code })
            }
            Ok(Some(ToAdapter::Sync { locks })) => to_pacer(Event::Sync(locks)),
            Ok(Some(ToAdapter::Clipboard { text })) => to_pacer(Event::Clipboard(text)),
            // The rich clipboard: VNC's cut text carries the text alone (HTML and images over
            // the Extended Clipboard are an item of their own).
            Ok(Some(ToAdapter::RichClipboard { clip })) => match clip.text.clone() {
                Some(text) => to_pacer(Event::Clipboard(text)),
                None => to_pacer(Event::ClipboardUnsupported(ipc::ClipFormat::named(&clip))),
            },
            Ok(Some(ToAdapter::DesktopResize { width, height, .. })) => {
                to_pacer(Event::Resize { width, height })
            }
            Ok(Some(ToAdapter::AddViewer { viewer_id })) => to_pacer(Event::AddViewer(viewer_id)),
            Ok(Some(ToAdapter::Resume { viewer_id, .. })) => to_pacer(Event::Resume(viewer_id)),
            Ok(Some(ToAdapter::NewEpoch)) => to_pacer(Event::NewEpoch),
            Ok(Some(ToAdapter::Detach { viewer_id })) => to_pacer(Event::Detach(viewer_id)),
            Ok(Some(ToAdapter::RemoveViewer { viewer_id })) => to_pacer(Event::Remove(viewer_id)),
            Ok(Some(ToAdapter::ViewerBackpressure {
                viewer_id,
                queued_bytes,
            })) => to_pacer(Event::Backpressure {
                viewer: viewer_id,
                queued: queued_bytes,
            }),
            Ok(Some(ToAdapter::LinkFull { viewer_id, full })) => to_pacer(Event::LinkFull {
                viewer: viewer_id,
                full,
            }),
            Ok(Some(ToAdapter::Jpeg { on })) => to_pacer(Event::Jpeg(on)),
            Ok(Some(ToAdapter::Paced { on, seq })) => to_pacer(Event::Paced { on, seq }),
            Ok(Some(ToAdapter::Alive { seq })) => to_pacer(Event::Alive(seq)),
            // An RDP session's own messages, dropped without a line (`rdp_only`).
            Ok(Some(m)) if rdp_only(&m) => true,
            // An agent's call records.
            Ok(Some(ToAdapter::Record { kind, payload })) => {
                record(stats.agent, recorder, kind, payload);
                true
            }
            // The outage model's freeze: the recorder holds it, and its hooks let go of what
            // the controller holds down.
            Ok(Some(ToAdapter::Lock { locked })) => {
                if let Some(r) = recorder {
                    r.lock(locked);
                }
                true
            }
            // A file its files connection moved.
            Ok(Some(ToAdapter::FileMark {
                way,
                upload,
                path,
                bytes,
                outcome,
            })) => {
                if let Some(r) = recorder {
                    crate::files::mark(r, way, upload, &path, bytes, &outcome);
                }
                true
            }
            Ok(Some(ToAdapter::Shutdown)) | Ok(None) => false,
            Ok(Some(other)) => match desktop_answer(&other, ipc, recorder, || stats.json()) {
                Some(answer) => out.send(answer).is_ok(),
                None => {
                    tracing::warn!(
                        message = message_name(&other),
                        "ignoring a message that isn't for a desktop session"
                    );
                    true
                }
            },
            Err(e) => {
                tracing::warn!("IPC receive failed: {e}");
                false
            }
        };
        if !forwarded {
            break;
        }
    }
    // Before the socket is shut down: the reader, seeing it closed, must find the session stopping,
    // or it ends as TargetClosed. The pacer may not have taken the Stop yet.
    stopping.store(true, Ordering::SeqCst);
    let _ = events.send(Event::Stop);
    // A handshake in progress ends at once.
    if let Some(s) = lock(socket).as_ref() {
        let _ = s.shutdown(Shutdown::Both);
    }
}

/// The edge's call record to a desktop session, VNC's or RDP's: an agent's
/// session takes it into its recording by the exec adapter's rules (kinds 16–19, at most
/// `MAX_RECORD` bytes); a person's takes only an admin's unlisted watch's mark (invisible
/// monitoring), and ignores the rest. Either takes the audit track's records (kind 36) and the
/// display checkpoints' (kind 37), by their rules (`salsa_rec::check_payload`), which the edge
/// sends from `salsa frame`. Whether it was offered to the recording.
pub(crate) fn record(agent: bool, recorder: Option<&Recorder>, kind: u8, payload: Vec<u8>) -> bool {
    if kind == salsa_rec::kind::AUDIT || kind == salsa_rec::kind::CHECKPOINT {
        return take_from_frame(recorder, kind, payload);
    }
    if !agent {
        return crate::exec::take_person_record(recorder, kind, payload);
    }
    crate::exec::take_record(recorder, kind, payload);
    true
}

/// An audit track's record, or a display checkpoint's part, from the edge
/// (`docs/design/display-and-media.md` §7.5): recorded at the time it is taken when it keeps its
/// kind's rules and is within `MAX_RECORD`, refused otherwise. A session that doesn't record drops
/// it. Whether it was taken.
fn take_from_frame(recorder: Option<&Recorder>, kind: u8, payload: Vec<u8>) -> bool {
    let fits = payload.len() <= salsa_rec::MAX_RECORD as usize;
    if !fits || salsa_rec::check_payload(kind, &payload).is_err() {
        tracing::warn!(
            kind = salsa_rec::kind_name(kind).unwrap_or_default(),
            bytes = payload.len(),
            "record from salsa frame refused"
        );
        return false;
    }
    if let Some(r) = recorder {
        r.push(r.t_us(std::time::Instant::now()), kind, payload);
    }
    true
}

/// Records where the controller's pointer input put the pointer, VNC's or RDP's:
/// a `pointer` record holding a `CursorPosition`, timed now. The caller calls it when it passes
/// the target a pointer input whose clamped position differs from the last one it passed on (the
/// first one always), never while input is frozen, since that input is dropped.
pub(crate) fn record_pointer(recorder: Option<&Recorder>, x: u16, y: u16) {
    if let Some(r) = recorder {
        let at = CursorMessage::CursorPosition {
            x: x.min(MAX_CURSOR_COORD),
            y: y.min(MAX_CURSOR_COORD),
        };
        r.push(r.t_us(Instant::now()), kind::POINTER, at.encode());
    }
}

/// The answer to what the edge asks of any desktop session, VNC's or RDP's: a query (the stats
/// are `stats`'), the dev probe, terminal history and a kill. None for any other message.
pub(crate) fn desktop_answer(
    m: &ToAdapter,
    ipc: InheritedIpc,
    recorder: Option<&Recorder>,
    stats: impl FnOnce() -> String,
) -> Option<FromAdapter> {
    Some(match *m {
        ToAdapter::Query { id, query } => {
            let json = match query {
                Query::Stats => stats(),
                Query::Recording | Query::StallSpool(_) => Recorder::answer(recorder, query),
                Query::Snapshot | Query::Policy => "null".to_owned(),
            };
            FromAdapter::Reply { id, json }
        }
        ToAdapter::Probe { id, ref probe } => {
            tracing::info!(op = probe.op(), "the dev probe");
            let json = crate::probe::run(probe, ipc.raw_fd()).to_string();
            FromAdapter::Reply { id, json }
        }
        // A desktop has no terminal lines to replay.
        ToAdapter::History { id, .. } => FromAdapter::History {
            id,
            answer: HistoryAnswer::Failed("a desktop session has no terminal lines".into()),
        },
        ToAdapter::Kill { id, .. } => FromAdapter::Killed {
            id,
            stopped: Vec::new(),
            forced: Vec::new(),
            error: None,
        },
        ToAdapter::File { id, .. } => FromAdapter::File {
            id,
            answer: Err(crate::exec::error(
                salsa_ipc::JobErrorCode::Unsupported,
                "this desktop session moves no files of its own",
            )),
        },
        _ => return None,
    })
}

/// A message's name for the log: never its content.
fn message_name(m: &ToAdapter) -> &'static str {
    match m {
        ToAdapter::Key(_) | ToAdapter::Paste { .. } | ToAdapter::Mouse(_) => "terminal input",
        ToAdapter::Certificate { .. } | ToAdapter::CertificateRefused { .. } => "a certificate",
        _ => "another",
    }
}

/// The display stream's state, shared by the reader and the pacer.
struct State {
    epoch: u64,
    width: u16,
    height: u16,
    /// The last `CursorShape` sent, for a refresh.
    cursor: Option<DisplayOut>,
    /// The reader is inside an update: nothing else may join the stream.
    in_update: bool,
    /// The server owes an update, since this request.
    in_flight: Option<Instant>,
    /// When the last update ended, and the last frame it closed.
    updated: Option<Instant>,
    frame: u64,
    /// The next update that draws is followed by `CaughtUp`, with this `seq`.
    catching_up: Option<u32>,
    /// The next update, of any kind, is followed by `Alive`, with this `seq`.
    alive: Option<u32>,
    /// The next request is non-incremental: after a DesktopSize.
    next_full: bool,
    /// The server's first screen, once it has sent an ExtendedDesktopSize: it takes
    /// SetDesktopSize then.
    screen: Option<rfb::Screen>,
    /// The status of the server's answer to this session's SetDesktopSize, for the pacer.
    answered: Option<u16>,
    /// The server's fence requests the pacer hasn't answered yet.
    fences: usize,
    /// The session has asked for Tight's JPEG: from then on its JPEG rects are taken.
    jpeg: bool,
}

/// A desktop session's dev stats, which count the display bytes sent.
pub(crate) trait DisplayBytes {
    fn display_bytes(&self) -> &AtomicU64;
}

/// Hands display messages to the recorder, then to the edge: VNC's and RDP's.
pub(crate) struct Emit<S = Stats> {
    pub(crate) out: Sender<FromAdapter>,
    pub(crate) recorder: Option<Recorder>,
    pub(crate) stats: Arc<S>,
}

impl<S> Emit<S> {
    /// Answers the lift of the floor `seq`: the stream holds what there was, up to `frame`.
    fn caught_up(&self, seq: u32, frame: u64) {
        let _ = self.out.send(FromAdapter::CaughtUp { seq, frame });
    }
}

impl<S> Clone for Emit<S> {
    fn clone(&self) -> Self {
        Self {
            out: self.out.clone(),
            recorder: self.recorder.clone(),
            stats: self.stats.clone(),
        }
    }
}

impl<S: DisplayBytes> Emit<S> {
    pub(crate) fn send(&self, batch: Vec<DisplayOut>) {
        if batch.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut bytes = 0;
        for m in &batch {
            bytes += m.message.len() as u64;
            if let Some(r) = &self.recorder {
                let k = if m.channel == CURSOR {
                    kind::CURSOR
                } else {
                    kind::DISPLAY
                };
                r.push(r.t_us(now), k, m.message.clone());
            }
        }
        self.stats
            .display_bytes()
            .fetch_add(bytes, Ordering::Relaxed);
        let _ = self.out.send(FromAdapter::Display(batch));
    }
}

/// Messages gathered for the edge, sent in batches of at most [`ipc::MAX_DISPLAY_BATCH`] bytes.
pub(crate) struct Batch {
    items: Vec<DisplayOut>,
    bytes: usize,
}

impl Batch {
    pub(crate) fn new() -> Self {
        Self {
            items: Vec::new(),
            bytes: 0,
        }
    }

    pub(crate) fn push<S: DisplayBytes>(&mut self, emit: &Emit<S>, m: DisplayOut) {
        if !self.items.is_empty() && self.bytes + m.message.len() > ipc::MAX_DISPLAY_BATCH {
            emit.send(self.take());
        }
        self.bytes += m.message.len();
        self.items.push(m);
    }

    pub(crate) fn take(&mut self) -> Vec<DisplayOut> {
        self.bytes = 0;
        std::mem::take(&mut self.items)
    }
}

/// A connected session's serving: the reader on this thread, and the pacer.
pub struct Serve {
    /// The controller's viewer id: its `Detach` releases the input it holds.
    pub controller: String,
    pub out: Sender<FromAdapter>,
    pub recorder: Option<Recorder>,
    pub stats: Arc<Stats>,
    /// Set when the session is told to stop, before anything shuts the target's socket down: the
    /// reader's end is then `Stopped`, not `TargetClosed`.
    pub stopping: Arc<AtomicBool>,
    /// The target's policy lets its text go to the controller: without it the reader asks the
    /// server for none ([`Updates::extended`]).
    pub from_remote: bool,
}

impl Serve {
    /// Opens the session: `Opened`, `Epoch{1, start}` and `CreateSurface`,
    /// and the first request; then serves until the end.
    pub fn run(
        self,
        stream: Socket,
        connected: Connected,
        (events_tx, events_rx): (Sender<Event>, Receiver<Event>),
    ) -> Outcome {
        let emit = Emit {
            out: self.out.clone(),
            recorder: self.recorder.clone(),
            stats: self.stats.clone(),
        };
        let write = match stream
            .try_clone()
            .and_then(|write| write.set_write_timeout(Some(SEND_TIMEOUT)).map(|()| write))
        {
            Ok(write) => write,
            Err(e) => return Outcome::Protocol(format!("the VNC socket: {e}")),
        };
        // Before any display record.
        if let Some(r) = &self.recorder {
            r.event(Instant::now(), serde_json::json!({"event": "opened"}));
        }
        if self.out.send(FromAdapter::Opened).is_err() {
            return Outcome::Stopped;
        }
        let shared = Arc::new(Mutex::new(State {
            epoch: 0,
            width: connected.width,
            height: connected.height,
            cursor: None,
            in_update: false,
            in_flight: None,
            updated: None,
            frame: 0,
            catching_up: None,
            alive: None,
            next_full: true,
            screen: None,
            answered: None,
            fences: 0,
            jpeg: false,
        }));
        let stopping = self.stopping.clone();
        let cut: Arc<Mutex<cut::Filter>> = Arc::default();
        let asked: Arc<Mutex<cut::Asked>> = Arc::default();
        let mut pacer = Pacer {
            write,
            cut: cut.clone(),
            asked: asked.clone(),
            caps: None,
            text: None,
            shared: shared.clone(),
            emit: emit.clone(),
            controller: self.controller,
            congested: HashSet::new(),
            full: HashSet::new(),
            continuous: Continuous::Unknown,
            refresh: false,
            nudged: false,
            epoch_asked: false,
            paced: false,
            looks: 0,
            look_asked: false,
            catch_up: None,
            held: Vec::new(),
            keyboard: keyboard::Keyboard::default(),
            at: None,
            wanted: None,
            sizing: None,
            refused: None,
            refusals: crate::clipnote::Refusals::default(),
        };
        // The first epoch and the first request, before the reader reads.
        pacer.new_epoch(&mut lock(&shared), EpochReason::Start);
        if pacer.pace().is_err() {
            return Outcome::TargetClosed;
        }
        let pacer_thread = {
            let stopping = stopping.clone();
            std::thread::Builder::new()
                .name("rfb-pacer".into())
                .spawn(move || pacer.run(&events_rx, &stopping))
        };
        let pacer_thread = match pacer_thread {
            Ok(t) => t,
            Err(e) => return Outcome::Protocol(format!("starting the pacer: {e}")),
        };
        let translator = match Translator::new() {
            Ok(t) => t,
            Err(e) => return Outcome::Protocol(format!("a zstd context: {e}")),
        };
        let mut updates = Updates {
            reader: Reader::new(stream),
            translator,
            shared,
            emit,
            pacer: events_tx.clone(),
            frame: 0,
            cut,
            asked,
            refusals: crate::clipnote::Refusals::default(),
            from_remote: self.from_remote,
        };
        let outcome = updates.run();
        let outcome = if stopping.load(Ordering::SeqCst) {
            Outcome::Stopped
        } else {
            outcome
        };
        let _ = events_tx.send(Event::Stop);
        let _ = pacer_thread.join();
        outcome
    }
}

/// The reader: the server's messages, each rect checked and translated.
struct Updates {
    reader: Reader,
    translator: Translator,
    shared: Arc<Mutex<State>>,
    emit: Emit,
    pacer: Sender<Event>,
    /// The last frame's number: frames count from 1 per session.
    frame: u64,
    /// The session's cut texts: what it sent, and what the server sent last.
    cut: Arc<Mutex<cut::Filter>>,
    /// What the server's Extended Clipboard messages ask of the pacer.
    asked: Arc<Mutex<cut::Asked>>,
    /// The reader's own clipboard refusals: a text too large for the wire, and one the policy
    /// keeps on the target.
    refusals: crate::clipnote::Refusals,
    /// The policy lets the server's text go to the controller.
    from_remote: bool,
}

/// Why the reader stopped inside a message.
enum Broken {
    Read(ReadError),
    Violation(String),
}

impl From<ReadError> for Broken {
    fn from(e: ReadError) -> Self {
        Self::Read(e)
    }
}

impl Updates {
    fn run(&mut self) -> Outcome {
        loop {
            let ty = match self.reader.message_type() {
                Ok(ty) => ty,
                Err(ReadError::Closed) => return Outcome::TargetClosed,
                Err(ReadError::Cut(detail)) => return Outcome::Protocol(detail),
            };
            let read = match ty {
                0 => self.update(),
                1 => Err(Broken::Violation(
                    "SetColourMapEntries, though true colour was asked for".into(),
                )),
                // Bell.
                2 => Ok(()),
                3 => self.cut_text(),
                // A person's session alone asked for the two extensions.
                rfb::CONTINUOUS_UPDATES if !self.emit.stats.agent => {
                    let _ = self.pacer.send(Event::ContinuousEnded);
                    Ok(())
                }
                rfb::FENCE if !self.emit.stats.agent => self.fence(),
                other => Err(Broken::Violation(format!(
                    "an unknown message type {other}"
                ))),
            };
            match read {
                Ok(()) => {}
                Err(Broken::Violation(detail)) | Err(Broken::Read(ReadError::Cut(detail))) => {
                    return Outcome::Protocol(detail);
                }
                Err(Broken::Read(ReadError::Closed)) => {
                    return Outcome::Protocol("the VNC server's message ended early".into());
                }
            }
        }
    }

    /// The server's Fence: a request goes to the pacer, which answers it after what it wrote
    /// before; an answer is to nothing the session asked, and is dropped. One request more than
    /// [`FENCES_WAITING_MAX`] that wait is dropped too.
    fn fence(&mut self) -> Result<(), Broken> {
        let mut head = [0u8; 8];
        self.reader.exact(&mut head)?;
        let flags = u32::from_be_bytes([head[3], head[4], head[5], head[6]]);
        let len = usize::from(head[7]);
        if len > rfb::MAX_FENCE_PAYLOAD {
            return Err(Broken::Violation(format!("a Fence of {len} bytes")));
        }
        let mut payload = [0u8; rfb::MAX_FENCE_PAYLOAD];
        self.reader.exact(&mut payload[..len])?;
        if flags & rfb::fence_flag::REQUEST == 0 {
            return Ok(());
        }
        {
            let mut st = lock(&self.shared);
            if st.fences >= FENCES_WAITING_MAX {
                tracing::debug!("dropping a fence request: too many wait for their answers");
                return Ok(());
            }
            st.fences += 1;
        }
        let _ = self.pacer.send(Event::Fence {
            flags,
            payload: payload[..len].to_vec(),
        });
        Ok(())
    }

    /// ServerCutText: Latin-1 text the server sends unasked. It is
    /// bounded before it is read, and goes to the edge, which decides it, unless it is empty, an
    /// echo of what this session sent, or a repeat within two seconds. One over 1 MiB, on the
    /// wire or in UTF-8, is dropped with a `size` notice: the first unread. A negative length is
    /// the Extended Clipboard's.
    fn cut_text(&mut self) -> Result<(), Broken> {
        let mut head = [0u8; 7];
        self.reader.exact(&mut head)?;
        let len = i32::from_be_bytes([head[3], head[4], head[5], head[6]]);
        if len < 0 {
            return self.extended(len.unsigned_abs());
        }
        let len = len.unsigned_abs();
        if len > rfb::MAX_CUT_TEXT {
            self.reader.skip(len.into())?;
            tracing::debug!(bytes = len, "a ServerCutText too large to read");
            self.too_large(Instant::now());
            return Ok(());
        }
        let mut latin1 = zeroize::Zeroizing::new(vec![0u8; len as usize]);
        self.reader.exact(&mut latin1)?;
        let now = Instant::now();
        if !lock(&self.cut).passes(&latin1, now) {
            return Ok(());
        }
        self.forward(cut::from_latin1(&latin1), now);
        Ok(())
    }

    /// The server's text goes to the edge, or a `size` notice does if it is over 1 MiB of UTF-8.
    fn forward(&mut self, text: String, now: Instant) {
        let text = ClipText::new(text);
        if text.len() > ipc::MAX_CLIPBOARD_TEXT as usize {
            tracing::debug!(bytes = text.len(), "a cut text too large to carry");
            self.too_large(now);
        } else {
            let _ = self.emit.out.send(FromAdapter::Clipboard { text });
        }
    }

    /// The `size` notice for a text of the server's that was dropped, at most one a second.
    fn too_large(&mut self, now: Instant) {
        self.refused(ipc::ClipReason::Size, now);
    }

    /// The notice for a text of the server's that was dropped for `reason`, at most one a second
    /// (each standing for the refusals since the last).
    fn refused(&mut self, reason: ipc::ClipReason, now: Instant) {
        let notice = self.refusals.refused(
            ipc::ClipDirection::FromRemote,
            reason,
            ipc::ClipFormat::Text,
            now,
        );
        if let Some(notice) = notice {
            let _ = self.emit.out.send(notice);
        }
    }

    /// An Extended Clipboard message of `len` bytes ([`cut`]): its `provide` is inflated here,
    /// and every other action goes to the pacer, which answers it. With the policy keeping the
    /// target's text there, a server's `notify` that it has text is answered with nothing (no
    /// `request`): the edge gets a `policy` notice, which the controller sees and the audit log
    /// keeps, and the text stays on the target.
    fn extended(&mut self, len: u32) -> Result<(), Broken> {
        if len < 4 {
            return Err(Broken::Violation(format!(
                "an Extended Clipboard message of {len} bytes"
            )));
        }
        let mut flags = [0u8; 4];
        self.reader.exact(&mut flags)?;
        let flags = u32::from_be_bytes(flags);
        let rest = len - 4;
        if flags & cut::flag::ACTIONS == cut::flag::PROVIDE {
            return self.provided(flags, rest);
        }
        if rest > cut::MAX_ACTION_BODY {
            return Err(Broken::Violation(format!(
                "an Extended Clipboard message of {len} bytes that holds no text"
            )));
        }
        let mut body = [0u8; cut::MAX_ACTION_BODY as usize];
        let body = &mut body[..rest as usize];
        self.reader.exact(body)?;
        match cut::Action::parse(flags, body).map_err(Broken::Violation)? {
            Some(cut::Action::Notify { text: true }) if !self.from_remote => {
                tracing::debug!("not asking for the server's text: the policy keeps it there");
                self.refused(ipc::ClipReason::Policy, Instant::now());
            }
            // One event for all that wait: the pacer takes them together.
            Some(action) => {
                if lock(&self.asked).add(action) {
                    let _ = self.pacer.send(Event::Extended);
                }
            }
            None => tracing::debug!(flags, "an Extended Clipboard message with no answer"),
        }
        Ok(())
    }

    /// The server's `provide`, whose zlib stream is `len` bytes: its text goes to the edge as a
    /// plain cut text does. It is bounded before and while it inflates ([`cut::Inflater`]), and
    /// what isn't inflated is skipped. A text the policy keeps on the target, which a server
    /// sends only unasked, is skipped uninflated, with a `policy` notice.
    fn provided(&mut self, flags: u32, len: u32) -> Result<(), Broken> {
        // Text is the one format asked for, and the first in the stream when it is there.
        if flags & cut::flag::TEXT == 0 {
            tracing::debug!(flags, "an Extended Clipboard provide without text");
            return Ok(self.reader.skip(len.into())?);
        }
        if !self.from_remote {
            self.reader.skip(len.into())?;
            tracing::debug!(
                bytes = len,
                "an Extended Clipboard text the policy keeps on the target"
            );
            self.refused(ipc::ClipReason::Policy, Instant::now());
            return Ok(());
        }
        if len > cut::MAX_PROVIDE_WIRE {
            self.reader.skip(len.into())?;
            tracing::debug!(
                bytes = len,
                "an Extended Clipboard text too large to inflate"
            );
            self.too_large(Instant::now());
            return Ok(());
        }
        let mut inflater = cut::Inflater::default();
        let mut chunk = zeroize::Zeroizing::new([0u8; 16 * 1024]);
        let mut left = len as usize;
        let mut state = cut::Inflated::More;
        while left > 0 && state == cut::Inflated::More {
            let n = left.min(chunk.len());
            self.reader.exact(&mut chunk[..n])?;
            left -= n;
            state = inflater.feed(&chunk[..n]).map_err(Broken::Violation)?;
        }
        self.reader.skip(left as u64)?;
        let now = Instant::now();
        match state {
            cut::Inflated::More => {
                return Err(Broken::Violation(
                    "an Extended Clipboard text ended before its size".into(),
                ));
            }
            cut::Inflated::TooLarge => {
                tracing::debug!("an Extended Clipboard text too large to inflate");
                self.too_large(now);
            }
            cut::Inflated::Whole => {
                let Some(mut text) = cut::provided_text(&inflater.text()) else {
                    tracing::debug!("an Extended Clipboard text that isn't UTF-8");
                    return Ok(());
                };
                if lock(&self.cut).passes(text.as_bytes(), now) {
                    self.forward(std::mem::take(&mut *text), now);
                }
            }
        }
        Ok(())
    }

    /// One FramebufferUpdate: one frame if it draws anything.
    fn update(&mut self) -> Result<(), Broken> {
        let mut head = [0u8; 3];
        self.reader.exact(&mut head)?;
        let count = u16::from_be_bytes([head[1], head[2]]);
        let (mut width, mut height, jpeg) = {
            let mut st = lock(&self.shared);
            st.in_update = true;
            (st.width, st.height, st.jpeg)
        };
        let mut batch = Batch::new();
        let mut frame_open = false;
        let before = self.frame;
        for _ in 0..count {
            let mut header = [0u8; 12];
            self.reader.exact(&mut header)?;
            let rect = Rect::parse(&header);
            let area = u32::from(rect.width) * u32::from(rect.height);
            match rect.encoding {
                encoding::RAW => {
                    if !rect.within(width, height) {
                        return Err(outside("a Raw rect", rect, width, height));
                    }
                    if area == 0 {
                        continue;
                    }
                    let tiles = self.translator.raw(&mut self.reader, rect)?;
                    self.emit.stats.rects.raw.fetch_add(1, Ordering::Relaxed);
                    self.open_frame(&mut batch, &mut frame_open);
                    for tile in tiles {
                        batch.push(&self.emit, tile);
                    }
                }
                encoding::ZRLE => {
                    if !rect.within(width, height) {
                        return Err(outside("a ZRLE rect", rect, width, height));
                    }
                    // An empty rect still carries its length, and its data inflates to nothing.
                    let tiles = self.translator.zrle(&mut self.reader, rect)?;
                    if area == 0 {
                        continue;
                    }
                    self.emit.stats.rects.zrle.fetch_add(1, Ordering::Relaxed);
                    self.open_frame(&mut batch, &mut frame_open);
                    for tile in tiles {
                        batch.push(&self.emit, tile);
                    }
                }
                encoding::TIGHT if !self.emit.stats.agent => {
                    if !rect.within(width, height) {
                        return Err(outside("a Tight rect", rect, width, height));
                    }
                    // An empty rect is still read whole.
                    let (tiles, kind) = self.translator.tight(&mut self.reader, rect, jpeg)?;
                    if area == 0 {
                        continue;
                    }
                    self.emit.stats.rects.tight.fetch_add(1, Ordering::Relaxed);
                    self.emit.stats.tight.count(kind);
                    self.open_frame(&mut batch, &mut frame_open);
                    for tile in tiles {
                        batch.push(&self.emit, tile);
                    }
                }
                encoding::COPY_RECT => {
                    let mut source = [0u8; 4];
                    self.reader.exact(&mut source)?;
                    let (sx, sy) = (
                        u16::from_be_bytes([source[0], source[1]]),
                        u16::from_be_bytes([source[2], source[3]]),
                    );
                    let from = Rect {
                        x: sx,
                        y: sy,
                        ..rect
                    };
                    if !rect.within(width, height) {
                        return Err(outside("a CopyRect", rect, width, height));
                    }
                    if !from.within(width, height) {
                        return Err(outside("a CopyRect's source", from, width, height));
                    }
                    if area == 0 {
                        continue;
                    }
                    self.emit
                        .stats
                        .rects
                        .copy_rect
                        .fetch_add(1, Ordering::Relaxed);
                    self.open_frame(&mut batch, &mut frame_open);
                    batch.push(&self.emit, translate::copy_rect(rect, (sx, sy)));
                }
                encoding::CURSOR => {
                    if rect.width > rfb::MAX_CURSOR_SIDE || rect.height > rfb::MAX_CURSOR_SIDE {
                        return Err(Broken::Violation(format!(
                            "a cursor of {} × {}",
                            rect.width, rect.height
                        )));
                    }
                    let (w, h) = (usize::from(rect.width), usize::from(rect.height));
                    let mut pixels = vec![0u8; w * h * 4];
                    let mut mask = vec![0u8; w.div_ceil(8) * h];
                    self.reader.exact(&mut pixels)?;
                    self.reader.exact(&mut mask)?;
                    let shape = translate::cursor(translate::cursor_shape(rect, &pixels, &mask));
                    lock(&self.shared).cursor = Some(shape.clone());
                    batch.push(&self.emit, shape);
                }
                encoding::DESKTOP_SIZE => {
                    rfb::check_size(rect.width, rect.height)
                        .map_err(|size| Broken::Violation(format!("a DesktopSize of {size}")))?;
                    // The new epoch begins here, so later rects of this update, checked against
                    // the new size, land on its surface.
                    self.close_frame(&mut batch, &mut frame_open);
                    let mut st = lock(&self.shared);
                    (st.width, st.height) = (rect.width, rect.height);
                    (width, height) = (rect.width, rect.height);
                    st.next_full = true;
                    for m in next_epoch(&mut st, &self.emit.stats, EpochReason::Resize) {
                        batch.push(&self.emit, m);
                    }
                }
                // The keyboard extensions: a person's alone asks for them. They draw nothing.
                encoding::QEMU_KEY_EVENT if !self.emit.stats.agent => {
                    let _ = self.pacer.send(Event::QemuKeys);
                }
                // A person's alone asks for it ([`encoding::LAST_RECT`]).
                encoding::LAST_RECT if !self.emit.stats.agent => break,
                encoding::LED_STATE if !self.emit.stats.agent => {
                    let mut state = [0u8; 1];
                    self.reader.exact(&mut state)?;
                    let _ = self.pacer.send(Event::Leds(state[0]));
                }
                // A person's alone asks for it ([`rfb::set_encodings`]).
                encoding::EXTENDED_DESKTOP_SIZE if !self.emit.stats.agent => {
                    let screen = self.screens()?;
                    let (reason, status) = (rect.x, rect.y);
                    // A refusal of this session's request carries no new size (as noVNC reads it).
                    let refused = reason == rfb::size_reason::THIS_CLIENT && status != 0;
                    let resized = !refused && (rect.width, rect.height) != (width, height);
                    if resized {
                        rfb::check_size(rect.width, rect.height).map_err(|size| {
                            Broken::Violation(format!("an ExtendedDesktopSize of {size}"))
                        })?;
                        self.close_frame(&mut batch, &mut frame_open);
                    }
                    let mut st = lock(&self.shared);
                    st.screen = Some(screen);
                    if reason == rfb::size_reason::THIS_CLIENT {
                        st.answered = Some(status);
                    }
                    if resized {
                        (st.width, st.height) = (rect.width, rect.height);
                        (width, height) = (rect.width, rect.height);
                        st.next_full = true;
                        for m in next_epoch(&mut st, &self.emit.stats, EpochReason::Resize) {
                            batch.push(&self.emit, m);
                        }
                    }
                }
                encoding::SERVER_IDENTITY => {
                    if rect.width > rfb::MAX_IDENTITY || rect.height != 0 {
                        return Err(Broken::Violation(format!(
                            "a ServerIdentity of {} × {}",
                            rect.width, rect.height
                        )));
                    }
                    // The target's own words: looked into, and never logged or kept.
                    let mut name = vec![0u8; usize::from(rect.width)];
                    self.reader.exact(&mut name)?;
                    if name
                        .windows(rfb::LIBVNCSERVER.len())
                        .any(|w| w == rfb::LIBVNCSERVER)
                    {
                        let _ = self.pacer.send(Event::LibVncServer);
                    }
                }
                other => {
                    return Err(Broken::Violation(format!(
                        "a rect of encoding {other}, which wasn't asked for"
                    )));
                }
            }
        }
        self.close_frame(&mut batch, &mut frame_open);
        {
            let mut st = lock(&self.shared);
            self.emit.send(batch.take());
            st.in_update = false;
            st.in_flight = None;
            st.updated = Some(Instant::now());
            st.frame = self.frame;
            // A cursor alone isn't the answer, nor a new size whose picture is still to come.
            if self.frame != before
                && !st.next_full
                && let Some(seq) = st.catching_up.take()
            {
                self.emit.caught_up(seq, st.frame);
            }
            if let Some(seq) = st.alive.take() {
                let _ = self.emit.out.send(FromAdapter::Alive { seq });
            }
        }
        let _ = self.pacer.send(Event::UpdateDone);
        Ok(())
    }

    /// An ExtendedDesktopSize rect's screens: the first one's id and flags (none listed: id 0).
    fn screens(&mut self) -> Result<rfb::Screen, Broken> {
        let mut count = [0u8; 4];
        self.reader.exact(&mut count)?;
        let mut first = None;
        for _ in 0..count[0] {
            let mut b = [0u8; rfb::SCREEN_BYTES];
            self.reader.exact(&mut b)?;
            first.get_or_insert(rfb::Screen {
                id: u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
                flags: u32::from_be_bytes([b[12], b[13], b[14], b[15]]),
            });
        }
        Ok(first.unwrap_or_default())
    }

    fn open_frame(&mut self, batch: &mut Batch, open: &mut bool) {
        if !*open {
            self.frame += 1;
            *open = true;
            batch.push(
                &self.emit,
                translate::display(&DisplayMessage::FrameBegin { frame: self.frame }),
            );
        }
    }

    fn close_frame(&mut self, batch: &mut Batch, open: &mut bool) {
        if *open {
            *open = false;
            self.emit.stats.frames.fetch_add(1, Ordering::Relaxed);
            batch.push(
                &self.emit,
                translate::display(&DisplayMessage::FrameEnd { frame: self.frame }),
            );
        }
    }
}

fn outside(what: &str, rect: Rect, width: u16, height: u16) -> Broken {
    Broken::Violation(format!(
        "{what} at ({}, {}) of {} × {} outside the {width} × {height} framebuffer",
        rect.x, rect.y, rect.width, rect.height
    ))
}

/// Starts the next epoch: its `Epoch` and its surface, at the framebuffer's size.
fn next_epoch(st: &mut State, stats: &Stats, reason: EpochReason) -> [DisplayOut; 2] {
    st.epoch += 1;
    stats.epochs.fetch_add(1, Ordering::Relaxed);
    [
        translate::display(&DisplayMessage::Epoch {
            epoch: st.epoch,
            reason,
        }),
        translate::display(&DisplayMessage::CreateSurface {
            surface: SURFACE,
            width: st.width,
            height: st.height,
        }),
    ]
}

/// Continuous updates (module doc): whether the server has them, and whether they are enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Continuous {
    /// The server hasn't said it has them: requests.
    Unknown,
    /// It has them, and they are off: requests, until an incremental one would go.
    Off,
    /// Enabled: the server sends each update unasked.
    On,
    /// Their end is asked for: nothing more is, until the server's EndOfContinuousUpdates.
    Ending,
    /// The server ended them unasked: requests from then on.
    Never,
}

/// The pacer: the socket's write side, the requests, and the controller's input.
struct Pacer {
    write: Socket,
    /// The session's cut texts: the reader drops the server's echo of what is sent here.
    cut: Arc<Mutex<cut::Filter>>,
    /// What the server's Extended Clipboard messages ask, from the reader.
    asked: Arc<Mutex<cut::Asked>>,
    /// The server's Extended Clipboard caps, once it has sent them.
    caps: Option<cut::Caps>,
    /// The controller's last text, which answers the server's `request`, and how it went.
    text: Option<(ClipText, cut::Way)>,
    shared: Arc<Mutex<State>>,
    emit: Emit,
    controller: String,
    /// Attached viewers whose last backpressure said 64 KiB or more queued.
    congested: HashSet<String>,
    /// Attached viewers whose link is full (`ToAdapter::LinkFull`).
    full: HashSet<String>,
    /// Continuous updates, with a server that has them.
    continuous: Continuous,
    /// A refresh is wanted.
    refresh: bool,
    /// It has asked for a full update while waiting.
    nudged: bool,
    /// The edge's `NewEpoch` waits for the refresh's `Epoch`, and its answer after it.
    epoch_asked: bool,
    /// The floor holds the incremental requests ([`ToAdapter::Paced`]).
    paced: bool,
    /// The requests of a closer look that are still to go, which the floor doesn't hold.
    looks: u8,
    /// The last request sent was one of them.
    look_asked: bool,
    /// The floor was lifted, and its `CaughtUp`, with this `seq`, isn't yet on its way.
    catch_up: Option<u32>,
    /// Keysyms pressed and not released, oldest first, with their scancodes.
    held: Vec<(u32, Option<u16>)>,
    /// The keyboard extensions: what the server confirmed, and the lock states.
    keyboard: keyboard::Keyboard,
    /// The pointer's last position, once the controller has moved it.
    at: Option<(u16, u16)>,
    /// The newest size the controller's page wants, not yet asked of the server.
    wanted: Option<(u16, u16)>,
    /// The size asked of the server, until it answers.
    sizing: Option<(u16, u16)>,
    /// The last size the server refused: it isn't asked again.
    refused: Option<(u16, u16)>,
    /// The pacer's own clipboard refusals: a paste with no format VNC carries.
    refusals: crate::clipnote::Refusals,
}

impl Pacer {
    fn run(mut self, events: &Receiver<Event>, stopping: &AtomicBool) {
        loop {
            let wait = if self.refresh || self.held() {
                PACE_CHECK
            } else {
                self.floor_left().unwrap_or(PACE_IDLE)
            };
            let handled = match events.recv_timeout(wait) {
                Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => {
                    stopping.store(true, Ordering::SeqCst);
                    break;
                }
                Ok(event) => self.handle(event),
                Err(RecvTimeoutError::Timeout) => Ok(()),
            };
            if handled
                .and_then(|()| self.pace())
                .and_then(|()| self.resize())
                .is_err()
            {
                // The target is gone: the reader sees it.
                break;
            }
        }
        // The reader stops at once.
        let _ = self.write.shutdown(Shutdown::Both);
    }

    fn frozen(&self) -> bool {
        self.emit.recorder.as_ref().is_some_and(Recorder::frozen)
    }

    fn send(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.write.write_all(bytes)
    }

    fn handle(&mut self, event: Event) -> std::io::Result<()> {
        match event {
            Event::Pointer(p) => self.pointer(p),
            Event::KeySym { keysym, down, code } => {
                if self.frozen() {
                    return Ok(());
                }
                if down {
                    if !self.held.contains(&(keysym, code)) {
                        self.held.push((keysym, code));
                    }
                } else {
                    self.held.retain(|&k| k != (keysym, code));
                }
                let mut out = Vec::new();
                self.keyboard.key(keysym, down, code, &mut out);
                self.keyboard_sent(&out)
            }
            Event::Sync(locks) => {
                if self.frozen() {
                    return Ok(());
                }
                let mut out = Vec::new();
                self.keyboard.sync(locks, &mut out);
                self.keyboard_sent(&out)
            }
            Event::QemuKeys => {
                self.keyboard.confirmed();
                let stats = &self.emit.stats.keyboard;
                stats.qemu_keys.store(true, Ordering::Relaxed);
                Ok(())
            }
            Event::LibVncServer => {
                self.keyboard.libvncserver();
                Ok(())
            }
            Event::Leds(state) => {
                self.keyboard.leds(state);
                self.keyboard_sent(&[])
            }
            // The controller's text, in order with its keys; dropped while frozen, as they are.
            // The edge's clear (an empty text) goes even then: it sends the target nothing new.
            Event::Clipboard(text) => {
                if self.frozen() && !text.as_str().is_empty() {
                    return Ok(());
                }
                self.offer(text)
            }
            Event::ClipboardUnsupported(format) => {
                let refused = self.refusals.refused(
                    ipc::ClipDirection::ToRemote,
                    ipc::ClipReason::Unsupported,
                    format,
                    std::time::Instant::now(),
                );
                if let Some(notice) = refused {
                    let _ = self.emit.out.send(notice);
                }
                Ok(())
            }
            Event::Extended => self.extended(),
            Event::Resize { width, height } => {
                // A size the reader would refuse in the server's answer is never asked for.
                match rfb::check_size(width, height) {
                    Ok(()) => self.wanted = Some((width, height)),
                    Err(size) => tracing::debug!(%size, "dropping a desktop size too large"),
                }
                Ok(())
            }
            Event::AddViewer(_) | Event::Resume(_) => {
                self.refresh = true;
                Ok(())
            }
            Event::Paced { on, seq } => {
                self.looks = if on && self.paced {
                    ipc::LOOK_UPDATES
                } else {
                    0
                };
                self.paced = on;
                self.catch_up = (!on).then_some(seq);
                lock(&self.shared).catching_up = None;
                let paced = &self.emit.stats.pacing.paced;
                paced.store(on, Ordering::Relaxed);
                Ok(())
            }
            Event::Alive(seq) => {
                let mut st = lock(&self.shared);
                st.alive = Some(seq);
                // The pixel's answer takes the request that waits with it: a closer look asks again.
                if st.in_flight.is_some() && self.look_asked {
                    self.look_asked = false;
                    self.looks += 1;
                }
                drop(st);
                self.request_a_pixel()
            }
            Event::NewEpoch => {
                self.refresh = true;
                self.epoch_asked = true;
                Ok(())
            }
            Event::Detach(viewer) => {
                self.congested.remove(&viewer);
                self.full.remove(&viewer);
                if viewer == self.controller {
                    self.release()?;
                }
                Ok(())
            }
            Event::Remove(viewer) => {
                self.congested.remove(&viewer);
                self.full.remove(&viewer);
                Ok(())
            }
            Event::Backpressure { viewer, queued } => {
                if queued >= ipc::VIEWER_BACKPRESSURE_BYTES {
                    self.congested.insert(viewer);
                } else {
                    self.congested.remove(&viewer);
                }
                Ok(())
            }
            // An agent's session never asks.
            Event::Jpeg(on) if self.emit.stats.agent => {
                tracing::debug!(on, "an agent's session asks for no JPEG");
                Ok(())
            }
            Event::Jpeg(on) => {
                let asked = &self.emit.stats.tight.jpeg_asked;
                if asked.swap(on, Ordering::Relaxed) == on {
                    return Ok(());
                }
                // The reader takes JPEG rects before the server can send one.
                lock(&self.shared).jpeg |= on;
                self.send(if on {
                    &rfb::PERSON_JPEG_ENCODINGS
                } else {
                    &rfb::PERSON_ENCODINGS
                })
            }
            Event::LinkFull { viewer, full } => {
                if !full {
                    self.full.remove(&viewer);
                } else if self.full.insert(viewer) && self.full.len() == 1 {
                    let holds = &self.emit.stats.pacing.link_holds;
                    holds.fetch_add(1, Ordering::Relaxed);
                }
                Ok(())
            }
            Event::Fence { flags, payload } => {
                let mut st = lock(&self.shared);
                st.fences = st.fences.saturating_sub(1);
                drop(st);
                let fences = &self.emit.stats.pacing.fences;
                fences.fetch_add(1, Ordering::Relaxed);
                self.send(&rfb::fence_answer(flags, &payload))
            }
            Event::ContinuousEnded => {
                self.continuous = match self.continuous {
                    Continuous::Unknown | Continuous::Off | Continuous::Ending => Continuous::Off,
                    Continuous::On => {
                        tracing::info!(
                            "the VNC server ended continuous updates unasked: requests from here"
                        );
                        self.continuous_is(false);
                        Continuous::Never
                    }
                    Continuous::Never => Continuous::Never,
                };
                Ok(())
            }
            Event::Freeze => self.release(),
            Event::UpdateDone | Event::Stop => Ok(()),
        }
    }

    /// Writes what the keyboard made, and updates its stats.
    fn keyboard_sent(&mut self, out: &[u8]) -> std::io::Result<()> {
        let stats = &self.emit.stats.keyboard;
        let leds = self.keyboard.server().map_or(0, |l| u64::from(l) + 1);
        stats.leds.store(leds, Ordering::Relaxed);
        stats
            .lock_toggles
            .store(self.keyboard.toggles, Ordering::Relaxed);
        stats
            .qemu_key_events
            .store(self.keyboard.qemu_events, Ordering::Relaxed);
        if out.is_empty() {
            return Ok(());
        }
        self.send(out)
    }

    /// The controller's text goes to the server ([`cut::Caps::way`]): in UTF-8 with the Extended
    /// Clipboard, as a `notify` whose `provide` follows the server's `request`, and in Latin-1
    /// without. It is kept for that `request`.
    fn offer(&mut self, text: ClipText) -> std::io::Result<()> {
        let way = self.caps.map_or(cut::Way::Plain, |caps| {
            caps.way(cut::wire_len(text.as_str()))
        });
        // The text is remembered before it is written: the server's echo may come at once.
        let (message, sent) = match way {
            cut::Way::Plain => {
                let latin1 = cut::to_latin1(text.as_str());
                (cut::client_cut_text(&latin1), latin1)
            }
            // An empty text (the edge's clear) is a `notify` of no formats: the server's clipboard
            // is empty at once, with no `request` to wait for.
            cut::Way::Notify => (
                zeroize::Zeroizing::new(cut::notify(!text.as_str().is_empty()).to_vec()),
                cut::echo_of(text.as_str()),
            ),
            cut::Way::Provide => (cut::provide(text.as_str()), cut::echo_of(text.as_str())),
        };
        lock(&self.cut).sent(sent);
        self.send(&message)?;
        self.text = Some((text, way));
        Ok(())
    }

    /// The answers to the server's Extended Clipboard messages that wait ([`cut::Asked`]): its
    /// caps with the adapter's own, its `notify` with a `request`, its `peek` with a `notify`,
    /// and its `request` with the controller's text. A `request` is answered while input is
    /// frozen too: its text was the controller's before the freeze, as a plain cut text sent then
    /// is the server's already.
    fn extended(&mut self) -> std::io::Result<()> {
        let asked = std::mem::take(&mut *lock(&self.asked));
        if let Some(caps) = asked.caps {
            self.caps = Some(caps);
            self.send(&cut::client_caps())?;
            // A text that went in Latin-1 before the server's caps came goes again, whole.
            match self.text.take() {
                Some((text, cut::Way::Plain))
                    if caps.way(cut::wire_len(text.as_str())) != cut::Way::Plain =>
                {
                    self.offer(text)?;
                }
                held => self.text = held,
            }
        }
        if asked.notify == Some(true) {
            self.send(&cut::request())?;
        }
        if asked.peek {
            let has = self.text.is_some();
            self.send(&cut::notify(has))?;
        }
        if asked.request
            && let Some((text, _)) = &self.text
        {
            let provide = cut::provide(text.as_str());
            self.send(&provide)?;
        }
        Ok(())
    }

    /// One PointerEvent, clamped to the framebuffer; a wheel notch is its button pressed and
    /// released there. A new position is recorded.
    fn pointer(&mut self, p: PointerInput) -> std::io::Result<()> {
        if self.frozen() {
            return Ok(());
        }
        let (width, height) = {
            let st = lock(&self.shared);
            (st.width, st.height)
        };
        let (x, y) = (p.x.min(width - 1), p.y.min(height - 1));
        let buttons = p.buttons & 0b111;
        if let Some(wheel) = p.wheel {
            let bit = match wheel {
                WheelStep::Up => 8,
                WheelStep::Down => 16,
                WheelStep::Left => 32,
                WheelStep::Right => 64,
            };
            self.send(&rfb::pointer_event(buttons | bit, x, y))?;
        }
        if self.at != Some((x, y)) {
            record_pointer(self.emit.recorder.as_ref(), x, y);
        }
        self.at = Some((x, y));
        self.send(&rfb::pointer_event(buttons, x, y))
    }

    /// Releases every held keysym, newest first, then the buttons at the last position, and
    /// forgets them: at the controller's detach and at a freeze.
    fn release(&mut self) -> std::io::Result<()> {
        while let Some((keysym, code)) = self.held.pop() {
            let message = self.keyboard.message(keysym, false, code);
            self.send(&message)?;
        }
        self.keyboard.released();
        if let Some((x, y)) = self.at {
            self.send(&rfb::pointer_event(0, x, y))?;
        }
        Ok(())
    }

    /// Asks the server for the size the page wants, if it takes SetDesktopSize (it sent an
    /// ExtendedDesktopSize) and has answered the last: the newest only, never the size it is or
    /// the last it refused. Its answer, an ExtendedDesktopSize, resizes the stream as a
    /// DesktopSize does.
    fn resize(&mut self) -> std::io::Result<()> {
        let held = self.held();
        let mut st = lock(&self.shared);
        // After the update that answered, so its request goes first: an update that ended since
        // `pace` looked leaves its request due, and its `UpdateDone` brings both here in order.
        // Continuous updates need no request for the server's answer to come.
        let asked = st.in_flight.is_some() || self.continuous == Continuous::On;
        if st.in_update || !(asked || held) {
            return Ok(());
        }
        if let Some(status) = st.answered.take()
            && let Some(asked) = self.sizing.take()
            && status != 0
        {
            tracing::info!(
                status,
                width = asked.0,
                height = asked.1,
                "the VNC server refused a desktop size"
            );
            self.refused = Some(asked);
        }
        let Some(screen) = st.screen else {
            return Ok(());
        };
        if self.sizing.is_some() {
            return Ok(());
        }
        let Some(want) = self.wanted.take() else {
            return Ok(());
        };
        if want == (st.width, st.height) || Some(want) == self.refused {
            return Ok(());
        }
        drop(st);
        self.sizing = Some(want);
        self.send(&rfb::set_desktop_size(want.0, want.1, screen))
    }

    /// A new epoch for every viewer: `Epoch`, `CreateSurface`, and the last cursor.
    fn new_epoch(&self, st: &mut State, reason: EpochReason) {
        let mut batch: Vec<DisplayOut> = next_epoch(st, &self.emit.stats, reason).into();
        if reason == EpochReason::Refresh
            && let Some(cursor) = &st.cursor
        {
            batch.push(cursor.clone());
        }
        self.emit.send(batch);
    }

    /// Notes whether continuous updates are enabled, for the stats.
    fn continuous_is(&self, on: bool) {
        let pacing = &self.emit.stats.pacing;
        pacing.continuous.store(on, Ordering::Relaxed);
        if on {
            pacing.continuous_starts.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The next request is held: by backpressure (a viewer is congested, or the recorder is
    /// behind), or by a viewer's full link.
    fn held(&self) -> bool {
        !self.congested.is_empty()
            || !self.full.is_empty()
            || self
                .emit
                .recorder
                .as_ref()
                .is_some_and(|r| r.pending_bytes() >= RECORDER_HOLD)
    }

    /// How long the floor still holds the next request, if it is what holds it.
    fn floor_left(&self) -> Option<Duration> {
        if !self.paced || self.looks > 0 {
            return None;
        }
        let st = lock(&self.shared);
        if st.in_update || st.in_flight.is_some() || st.next_full {
            return None;
        }
        let left = ipc::PACED_EVERY.checked_sub(st.updated?.elapsed())?;
        (!left.is_zero()).then_some(left)
    }

    /// Asks for a pixel the server answers with whatever changed, or with itself: after the request
    /// for the whole screen, so that no update leaves a change out.
    fn request_a_pixel(&mut self) -> std::io::Result<()> {
        let requests = &self.emit.stats.pacing.requests;
        requests.fetch_add(1, Ordering::Relaxed);
        self.send(&rfb::update_request(false, 1, 1))
    }

    /// Sends the next request if nothing holds it; with a server that has continuous updates,
    /// enables them where an incremental request would go, and ends them first for anything
    /// else: a hold, a refresh, a new size's full update.
    fn pace(&mut self) -> std::io::Result<()> {
        let held = self.held();
        let floor = !self.refresh && self.floor_left().is_some();
        let mut st = lock(&self.shared);
        let (width, height) = (st.width, st.height);
        // The floor lifted: an update under way is all there is. A request the server has had for
        // longer than a call waits had nothing to answer it; a newer one's answer may be on its
        // way, and the pixel asked for below has it come. With neither, the request below brings
        // what changed meanwhile.
        let mut nudge = false;
        if let Some(seq) = self.catch_up {
            if st.in_update {
                st.catching_up = Some(seq);
                self.catch_up = None;
            } else if let Some(since) = st.in_flight {
                if since.elapsed() >= ipc::CATCH_UP {
                    self.emit.caught_up(seq, st.frame);
                } else {
                    st.catching_up = Some(seq);
                    nudge = true;
                }
                self.catch_up = None;
            }
        }
        if nudge {
            drop(st);
            return self.request_a_pixel();
        }
        match self.continuous {
            Continuous::On if held || self.refresh || st.next_full => {
                drop(st);
                self.continuous = Continuous::Ending;
                self.continuous_is(false);
                return self.send(&rfb::enable_continuous_updates(false, width, height));
            }
            Continuous::On | Continuous::Ending => return Ok(()),
            Continuous::Unknown | Continuous::Off | Continuous::Never => {}
        }
        if st.in_update || held || floor {
            return Ok(());
        }
        let catch_up = self.catch_up.take().or(st.catching_up);
        let incremental = match st.in_flight {
            None => {
                let incremental = if self.refresh {
                    self.refresh = false;
                    self.nudged = false;
                    self.new_epoch(&mut st, EpochReason::Refresh);
                    // The answer follows the batch that holds the `Epoch`, as an RDP session's.
                    if std::mem::take(&mut self.epoch_asked) {
                        let _ = self
                            .emit
                            .out
                            .send(FromAdapter::EpochAnswer { started: true });
                    }
                    false
                } else {
                    !st.next_full
                };
                st.next_full = false;
                if incremental && self.continuous == Continuous::Off {
                    drop(st);
                    self.continuous = Continuous::On;
                    self.continuous_is(true);
                    return self.send(&rfb::enable_continuous_updates(true, width, height));
                }
                st.in_flight = Some(Instant::now());
                st.catching_up = catch_up;
                self.look_asked = self.looks > 0;
                self.looks = self.looks.saturating_sub(1);
                incremental
            }
            // A refresh waiting on an idle server's held request asks for a full update.
            Some(since) if self.refresh && !self.nudged && since.elapsed() >= REFRESH_NUDGE => {
                self.nudged = true;
                false
            }
            Some(_) => return Ok(()),
        };
        drop(st);
        let requests = &self.emit.stats.pacing.requests;
        requests.fetch_add(1, Ordering::Relaxed);
        self.send(&rfb::update_request(incremental, width, height))?;
        if incremental && catch_up.is_some() {
            self.request_a_pixel()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod vencrypt_tests;
