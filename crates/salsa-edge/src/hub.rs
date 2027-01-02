//! Sessions beyond connections: a registry of running sessions, each driven by
//! a hub task that owns the session's adapter and its viewer slots.
//!
//! - **Viewers:** the connection that opened a session is its controller; `Join` adds viewers.
//!   Each viewer has a slot named by a random `viewer_id`. A connection attaches to one slot at a
//!   time, with a generation number, so a `Resume` on a new connection supersedes a stale one.
//! - **Routing:** the adapter sends each viewer's `Diff`s; the hub forwards them to the slot's
//!   connection (unbounded: acks and pacing bound them), and counts the bytes queued there. When
//!   a viewer's queue crosses [`VIEWER_BACKPRESSURE_BYTES`] in either direction, the adapter hears
//!   `ViewerBackpressure`.
//! - **Modes, notices, the clipboard:** the hub keeps the latest `Modes` and sends it to every
//!   attached connection when it changes, and to a joining or resuming one before any diff.
//!   `Notice`s go to every attached connection, except those meant for the controller only, and
//!   `Clipboard` goes to the controller's connection only, or nowhere.
//! - **Keyboard-interactive prompts**: before `Opened`, the adapter's
//!   `AuthPrompt`s go to the opener's connection only, which answers them; no one else can see
//!   them, since a session isn't joinable before `Opened`. The opener's connection dropping while
//!   the session opens ends the session: no one else can answer.
//! - **Ending:** the controller's `Close` ends the session for everyone. A viewer's `Close`
//!   detaches only that viewer. A session with no connected viewers lingers for
//!   `EdgeConfig::session_linger`, then ends. The shell exiting, or the adapter failing, ends it
//!   too; every attached connection gets `Closed`.
//! - **Desktop sessions** share the slots, the tickets, join, resume and
//!   linger. Their adapter's display stream must decode with SWP's registries, and nothing else of
//!   it is parsed: one that doesn't means a broken adapter, which is killed. Cursor messages go to
//!   every attached viewer but a held live view (none of channels 4, 16
//!   and 17 while a person holds the lease); display messages to those that have seen an `Epoch` since they
//!   attached. A joining or resuming viewer waits for the `Epoch` of the refresh its `AddViewer`
//!   or `Resume` brings. No terminal message ever goes to one: notices go out on channel 1.
//! - **A desktop's clipboard**: the hub's [`Gate`] decides every text, the
//!   controller's on its way to the adapter and the target's on its way to the controller's
//!   connection, and each decision is an audit entry. No other viewer is sent a text or a
//!   clipboard notice, and a text from the target with no controller attached is dropped. On
//!   an agent's desktop the lease holder stands for the controller, and the agent has no
//!   clipboard: with no person holding the lease, the target's text is dropped; a holder's
//!   entries are theirs; and the target is cleared of a holder's text when they leave the lease.
//! - **Desktops over V**: each viewer's egress is `v` (the default) or
//!   `rects`. The adapter's display messages go, in order, to `salsa frame`, and to the rects
//!   viewers as above; cursor messages to every viewer. Only rects viewers bring the adapter's
//!   refresh; `salsa frame`'s queue holds the adapter. Whatever `salsa encode` sends is checked,
//!   and a display process that dies or breaks restarts at the next `Epoch` ([`restart_hub`]), or
//!   ends the session with `Closed{display_failed}` where it can't.
//! - **V's rungs, stills and watchers** ([`video`]): the opener of a person's desktop on
//!   V has the `native` rung, everyone else on V shares the `watch` rung, each rung's `Config`
//!   cached and its access units sent to its slots. A slot that attaches waits for its rung's key
//!   frame (at most one join key frame per rung every 2 s), seeing a still from `salsa frame`
//!   first; a congested watcher misses droppable access units, then falls behind and rejoins. A
//!   `stills` slot gets stills alone. The native rung's slot over [`VIEWER_BACKPRESSURE_BYTES`]
//!   holds that rung; no watcher holds the watch rung.
//! - **RDP desktops** never reach a viewer as rects: an `Open`, `Join` or
//!   `Resume` of one that asks for them is refused. `salsa frame`'s `Done` reaches the adapter
//!   as `FramesDone`, for its acks. The hub keeps the last cursor message, and sends it to a V
//!   viewer that joins or resumes, before any video: an RDP adapter sends a shape only when it
//!   changes. The frame queue's crossings go to the adapter from the hub alone, in their order.
//! - **An agent's desktop** runs in a hub too, opened by [`open_agent`] with
//!   no link and no slot: the agent's session (`crate::agent`) sends it input, call records and
//!   observations ([`Cmd::Observe`]), and hears its opening, its end, where `salsa frame` greys
//!   what typings drew ([`AgentEvent`]) and each frame `salsa frame` composes. It isn't in the registry `Join` and `Resume` read, it never
//!   lingers, its encoder is held from the start, and neither its opening nor its end is audited
//!   here: the agent's session audits both.
//! - **The passthrough primary** keeps its display stream in a replay buffer, for a
//!   resume that continues it; its egress pacer acks the target's frames ahead of the presents;
//!   and its page's `Visibility` and `Lost` decide what it gets ([`primary_hub`]). A lean session
//!   lingers for its opener like any other.
//! - **A lean session watched** ([`promote_hub`]): a joiner promotes a lean
//!   session whose host makes an `Epoch` (in-channel or by ARC) to `full` at one, and it is demoted after a
//!   hold-down once the last joiner left.
//! - **A lean primary's own `Epoch`s** ([`lean_hub`]): where its host
//!   makes one, a lean primary that lost its picture, lapsed past the replay bound, or
//!   came back from away in a Video session gets its stream again from an `Epoch` it asks for.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use salsa_control::Principal;
use salsa_control::inventory::RdpClass;
use salsa_ipc::control::ProcessKind;
use salsa_ipc::encode::{FromEncode, Level, MAX_ACCESS_UNIT, Rung, ToEncode};
use salsa_ipc::frame::{
    AuditSample, FromFrame, MAX_AUDIT_ACCESS_UNIT, MAX_CHECKPOINT_PART, Observation,
    ObserveRequest, TileHashes, ToFrame,
};
use salsa_ipc::layout::KeyboardLayout;
use salsa_ipc::{
    Appearance, ClipDirection, ClipReason, ClipText, ClipboardPolicy, DisplayOut, FailCode,
    FileAnswer, FromAdapter, GfxProfile, HistoryAnswer, JobError, Modes, NamedSecret, Probe, Query,
    RdpTarget, RichClip, SshTarget, TerminalPolicy, ToAdapter, VIEWER_BACKPRESSURE_BYTES,
    VncTarget,
};
use salsa_proto::channel::{CURSOR, DISPLAY, INPUT, Message, TERMINAL, VIDEO, decode_message};
use salsa_proto::clipboard::{encode_rich, encode_text};
use salsa_proto::control::{CloseReason, Closed, Egress, Role};
use salsa_proto::display::DisplayMessage;
use salsa_proto::files::FilesMessage;
use salsa_proto::input::InputMessage;
use salsa_proto::terminal::{self, Diff, NoticeAction, TerminalMessage};
use salsa_proto::video::{VideoCodec, VideoCodecs, VideoConfig, VideoFrame, VideoMessage};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, sleep_until};
use tracing::Instrument;

use crate::clipboard::{Gate, Verdict};
use crate::files::session::{Kind, SessionFiles, Whose};
use crate::primary::{Primary, QUEUED_MIN, Visibility};
use crate::session::{Event, Session};

// salsa-ipc can't name salsa-rec: its copy of the largest audit record is pinned here, where both
// are known (an `audit` record is its kind's byte and the key's, then the access unit).
const _: () = assert!(MAX_AUDIT_ACCESS_UNIT == salsa_rec::MAX_RECORD as usize - 2);
const _: () = assert!(MAX_CHECKPOINT_PART == salsa_rec::MAX_RECORD as usize);

/// Commands queued to a hub before a connection stops reading its WebSocket.
pub(crate) const HUB_QUEUE: usize = 256;
/// How long a session whose linger is over, kept by its files alone, goes on before it looks again.
const LINGER_AGAIN: Duration = Duration::from_secs(5);

/// Running sessions, by id.
pub(crate) type Registry = Arc<Mutex<HashMap<String, Hub>>>;

/// A desktop's thumbnail: one of `salsa frame`'s stills, a JPEG, and
/// how old it is: zero while the screen hasn't changed since it was made, else the time since.
#[derive(Clone, Debug)]
pub(crate) struct Thumbnail {
    pub(crate) jpeg: Arc<Vec<u8>>,
    pub(crate) age: Duration,
}

/// The hub of running session `id`.
pub(crate) fn lookup(registry: &Registry, id: &str) -> Option<Hub> {
    registry
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(id)
        .cloned()
}

/// The hub of running session `id`, if `principal` owns it: another's is as if it didn't exist.
pub(crate) fn lookup_owned(registry: &Registry, id: &str, principal: &Principal) -> Option<Hub> {
    lookup(registry, id).filter(|h| h.owner() == principal.id())
}

/// The hubs of the running sessions `owner` opened: a person's terminals and desktops, to end
/// when an admin turns them off.
pub(crate) fn owned_by(registry: &Registry, owner: &str) -> Vec<Hub> {
    registry
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .filter(|h| h.owner() == owner)
        .cloned()
        .collect()
}

/// Stops every person's and embedder's running session (a hub with an [`Hub::opener`]) as the
/// server shuts down: its adapter writes its recording's end, and the session's row is written
/// once it exits, which the shutdown waits for (`session::monitor`). A clean stop ends them
/// anyway, and a node that never starts again writes nothing later. An agent's hub ends with its
/// agent session.
pub(crate) fn stop_people(registry: &Registry, tracker: &tokio_util::task::TaskTracker) {
    let hubs: Vec<Hub> = registry
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .filter(|h| h.opener.is_some())
        .cloned()
        .collect();
    for hub in hubs {
        tracker.spawn(async move { hub.send(Cmd::Stop).await });
    }
}

/// A handle on a session's hub.
#[derive(Clone, Debug)]
pub(crate) struct Hub {
    tx: mpsc::Sender<Cmd>,
    /// The principal that opened the session: a user id, or `dev`.
    owner: Arc<str>,
    /// The principal whose rights let the session open, whom the access sweep checks again
    /// ([`crate::access`]): a person's or an embedder's session's opener. `None` for an agent's
    /// hub, which ends with its agent session.
    pub(crate) opener: Option<Arc<Principal>>,
    /// An embed session's user: its ticket's `embed.user`. Only a ticket
    /// of the same owner and user resumes it; `None` for every other session.
    embed_user: Option<Arc<str>>,
    /// Held by the history request the session's adapter replays: one at a time.
    history: Arc<tokio::sync::Mutex<()>>,
    /// An rdp session: its picture never reaches a viewer as rects.
    rdp: bool,
    /// A lean session: only its opener views it, unless it is promotable.
    lean: bool,
    /// A lean session whose host makes an `Epoch`, in-channel or by ARC: a joiner
    /// promotes it to `full`.
    promotable: bool,
    /// `salsa frame` could draw the session's display stream (`Spawn::frame_draws`): a lean
    /// session whose host's H.264 this server has no decoder for admits no joiner, promotable
    /// or not (its opener's own `Epoch`s go on).
    frame_draws: bool,
    /// A desktop session's pointer datagrams, counted by its connections.
    pub(crate) input: Arc<crate::dgram::InputStats>,
    /// A desktop session's sound sent, counted by the hub and its connections.
    pub(crate) audio_out: Arc<crate::audio::AudioOutStats>,
    /// Whether a desktop session's input is frozen: its adapter's newest `recording` notice
    /// blocked (`fail_closed`). An agent's acts are refused meanwhile.
    pub(crate) frozen: Arc<watch::Sender<bool>>,
    /// Follow along: whether an attached watcher of an agent's desktop has
    /// it on, as the hub last found it. The agent's pointer actions are paced meanwhile
    /// ([`crate::desktop::FOLLOW_PACE`]).
    pub(crate) follow: Arc<AtomicBool>,
    /// What the live sessions' list says of it (Live sessions and the audit log).
    pub(crate) info: Arc<Info>,
    /// A person's session's files, an embed's too; `None` for an agent's hub and a watch
    /// session's, which move none.
    pub(crate) files: Option<Arc<SessionFiles>>,
    /// Whether its owner shared it: another user who may use its target may
    /// then join it, as a viewer. Set once, and gone with the session.
    shared: Arc<AtomicBool>,
    /// A tty job's watch session's id, which its recording has: it is joined by `HANDLE/JOB`
    /// and in no registry by its id ([`open_watch`]). `None` for every other session.
    recording: Option<Arc<str>>,
    /// A person's own desktop's marks: those an Ask's guide run drew on
    /// it. An agent's session's are its lease's.
    pub(crate) marks: Arc<crate::marks::Marks>,
}

/// The adapter's answer to a file transfer's step.
pub(crate) type FileReply = Result<FileAnswer, JobError>;

/// What the live sessions' list says of a hub's session (Live sessions and the audit log): set when it opens, and its
/// participants as the hub last announced them.
#[derive(Debug, Default)]
pub(crate) struct Info {
    pub(crate) target: String,
    pub(crate) desktop: bool,
    /// When it opened, in seconds since the epoch.
    pub(crate) started: i64,
    /// Every attached participant, by number: its role and the name it is listed by.
    participants: Mutex<Vec<(Role, String)>>,
}

impl Info {
    /// Every attached participant, by number: its role and the name it is listed by.
    pub(crate) fn participants(&self) -> Vec<(Role, String)> {
        self.participants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn set_participants(&self, list: Vec<(Role, String)>) {
        *self.participants.lock().unwrap_or_else(|e| e.into_inner()) = list;
    }
}

impl Hub {
    /// A handle on the hub that `tx` reaches, with its counts at zero.
    fn new(tx: mpsc::Sender<Cmd>, owner: impl Into<Arc<str>>, rdp: bool, lean: bool) -> Self {
        Self {
            tx,
            owner: owner.into(),
            opener: None,
            embed_user: None,
            history: Arc::default(),
            rdp,
            lean,
            promotable: false,
            frame_draws: true,
            input: Arc::default(),
            audio_out: Arc::default(),
            frozen: Arc::new(watch::channel(false).0),
            follow: Arc::default(),
            info: Arc::default(),
            files: None,
            shared: Arc::default(),
            recording: None,
            marks: Arc::default(),
        }
    }
}

#[cfg(test)]
impl Hub {
    /// A hub with no session behind it, owned by `owner`: its commands go to the receiver (an
    /// agent's desktop's tests play the hub).
    pub(crate) fn played(owner: &str, rdp: bool) -> (Self, mpsc::Receiver<Cmd>) {
        let (tx, rx) = mpsc::channel(HUB_QUEUE);
        let hub = Self::new(tx, owner, rdp, false);
        (hub, rx)
    }

    /// [`Hub::played`], a tty job's watch session's whose id is `recording`.
    pub(crate) fn played_watch(owner: &str, recording: &str) -> (Self, mpsc::Receiver<Cmd>) {
        let (mut hub, rx) = Self::played(owner, false);
        hub.recording = Some(Arc::from(recording));
        (hub, rx)
    }

    /// A hub with no session behind it, owned by `owner`: for tests of the registry's readers.
    pub(crate) fn stand_in(owner: &str) -> Self {
        let (tx, _) = mpsc::channel(1);
        Self::new(tx, owner, false, false)
    }
}

/// What a connection gives a hub so the hub can reach it.
#[derive(Debug)]
pub(crate) struct Link {
    pub(crate) events: mpsc::UnboundedSender<ConnEvent>,
    /// Bytes queued for this connection's WebSocket.
    pub(crate) queued: Arc<Gauge>,
    /// The transport, for the dev stats' `link`.
    pub(crate) transport: Transport,
    /// The attachment asked for the session's sound: `audio` on its `Open`,
    /// `Join` or `Resume`, `aac` when it plays AAC-LC too. A `Resume` brings a new link, so it
    /// replaces it.
    pub(crate) audio: Option<salsa_proto::control::AudioCodec>,
    /// Sound frames sent to this connection that it hasn't taken yet. Audio isn't in `queued`, so
    /// this bounds it on its own: at [`AUDIO_QUEUE_FRAMES`] a frame is dropped.
    pub(crate) audio_queued: Arc<AtomicU64>,
    /// The name its principal is listed by in the session's participant list,
    /// cleaned and cut ([`watchers::name_of`]).
    pub(crate) name: Arc<str>,
    /// A live view's, from `/swp/live`: its slot is always a viewer, and is
    /// held while a person holds the session's lease.
    pub(crate) live: bool,
    /// An embed view's with control ([`crate::embed`]): the embedder's user. Its slot is a
    /// watcher's, whose take-over the audit log names that user for, and is no proof that a person
    /// watches. Only a `Join`'s counts: its slot keeps it across resumes.
    pub(crate) embed: Option<Arc<str>>,
    /// An admin's unlisted watch (invisible monitoring): a join whose slot the participant list
    /// leaves out for everyone else. Only a `Join`'s counts: its slot keeps it across resumes.
    pub(crate) unlisted: bool,
    /// A `Join` by the session's owner. A watch session logs in as its owner, so only such a
    /// joiner is asked its login's questions ([`asking`]).
    pub(crate) owner: bool,
    /// Its client said it answers each `VideoFrame` with a `VideoReceived`
    /// (`Hello.video_received`): the native rung's rate control holds it from its first access
    /// unit ([`rate::RateControl::sent`]).
    pub(crate) video_received: bool,
    /// Its client draws a `VideoFrame`'s `coded` parts alone and takes `Exact` (`Hello.exact`).
    pub(crate) exact: bool,
    /// Its client takes `Screen` (`Hello.screen`), and its link was a LAN's at its `Open`
    /// ([`LAN_HANDSHAKE`]): a vnc desktop's opener is sent the desktop's first picture as the
    /// target sent it, ahead of the stream's key frame ([`first`]).
    pub(crate) screen: bool,
    /// And draws an `Exact` that is a zstd frame of its pixels (`Hello.exact_zstd`).
    pub(crate) exact_zstd: bool,
    /// The codecs its client decodes the gateway's video with (`video` on its `Open`, `Join` or
    /// `Resume`; [`VideoCodecs::LEGACY`] without it): a slot whose session's V is none of them
    /// is served rects or stills instead ([`viewable`]).
    pub(crate) video: VideoCodecs,
}

/// The most sound frames a connection may have waiting, 1 s of them: a connection that stopped
/// taking them (a stalled WebSocket over a still desktop, whose queue never reaches the
/// backpressure mark) misses the rest, counted dropped, rather than holding them in memory.
pub(crate) const AUDIO_QUEUE_FRAMES: u64 = 50;

/// The transport a connection runs over.
#[derive(Debug, Clone)]
pub(crate) enum Transport {
    /// A WebSocket, with what its writer and the hub share of its link: the hub's rate for it
    /// ([`link::wss_rates`](HubTask::wss_rates)).
    Wss { link: Arc<crate::wss::WssLink> },
    /// WebTransport, with the QUIC connection's path as the edge last read it (its send window,
    /// its RTT and congestion), and its count of frame streams.
    WebTransport {
        path: Arc<crate::quic::QuicPath>,
        frame_streams: Arc<crate::swp::FrameStreams>,
    },
}

impl Default for Transport {
    fn default() -> Self {
        Self::Wss {
            link: Arc::default(),
        }
    }
}

impl Transport {
    /// The dev stats' `link`: `{"transport", "send_window"}`, the window null over WSS, where
    /// `rate`, `chunk` and `notsent_lowat` say how its writer sends ([`crate::wss::WssLink::json`]);
    /// over WebTransport `srtt_ms`, `cwnd` and `congestion_events` too, quinn's.
    pub(crate) fn json(&self) -> serde_json::Value {
        match self {
            Self::Wss { link } => {
                let mut json = link.json();
                json["transport"] = "wss".into();
                json["send_window"] = serde_json::Value::Null;
                json
            }
            Self::WebTransport { path, .. } => serde_json::json!({
                "transport": "webtransport",
                "send_window": path.send_window.load(Ordering::Relaxed),
                "srtt_ms": path.srtt_us.load(Ordering::Relaxed) as f64 / 1000.0,
                "cwnd": path.cwnd.load(Ordering::Relaxed),
                "congestion_events": path.congestion_events.load(Ordering::Relaxed),
            }),
        }
    }

    /// A WebTransport connection's QUIC path as the edge last read it, for the V rate control
    /// ([`rate::QuicPath`]): none over WSS, or before the first reading.
    pub(crate) fn quic_path(&self) -> Option<rate::QuicPath> {
        match self {
            Self::Wss { .. } => None,
            Self::WebTransport { path, .. } => {
                let srtt_us = path.srtt_us.load(Ordering::Relaxed);
                (srtt_us > 0).then(|| rate::QuicPath {
                    srtt: Duration::from_micros(srtt_us),
                    congestion_events: path.congestion_events.load(Ordering::Relaxed),
                })
            }
        }
    }

    /// Whether the link holds bytes of a passthrough primary's now, as the transport sees it: a
    /// page that is slow to answer looks like a short link to its hub, and only the transport can
    /// tell them apart. `interval` is the primary's.
    ///
    /// - **WSS:** `None`: a socket's unacknowledged bytes would tell, and safe code can't read
    ///   them.
    /// - **WebTransport:** quinn's smoothed RTT is over its least by half an interval (at least
    ///   [`QUEUED_MIN`]), or it had a congestion event within [`rate::PATH_EVENT`]: the page's
    ///   network process acknowledges what comes, however busy the page is.
    pub(crate) fn holds(&self, interval: Duration, now: Instant) -> Option<bool> {
        match self {
            Self::Wss { .. } => None,
            Self::WebTransport { path, .. } => path.holds((interval / 2).max(QUEUED_MIN), now),
        }
    }

    /// A WebTransport connection's frame streams (README §3a), which carry a watcher's droppable
    /// access units: `None` over WSS, which has none.
    pub(crate) fn frame_streams(&self) -> Option<&crate::swp::FrameStreams> {
        match self {
            Self::Wss { .. } => None,
            Self::WebTransport { frame_streams, .. } => Some(frame_streams),
        }
    }
}

/// An attached watcher's slot: the watched tty job (`None` on a desktop), whether
/// it is a live view, and an embed view's user.
#[derive(Debug, Clone)]
pub(crate) struct Watcher {
    pub(crate) job: Option<String>,
    pub(crate) live: bool,
    pub(crate) embed: Option<Arc<str>>,
}

/// A connection's attachment to a viewer slot.
#[derive(Debug, Clone)]
pub(crate) struct Attach {
    pub(crate) viewer_id: String,
    pub(crate) role: Role,
    pub(crate) generation: u64,
    /// The session's main channel: 3 for a terminal, 16 for a desktop.
    pub(crate) channel: u64,
    /// A watch session's joiner that waits for its login, which asks a person
    /// ([`asking`]): its `Joined` comes with [`ConnEvent::Joined`], or the open's error with
    /// [`ConnEvent::OpenFailed`].
    pub(crate) waits: bool,
}

/// What a hub tells a connection.
#[derive(Debug)]
pub(crate) enum ConnEvent {
    /// The session this connection opened is running; it is the controller.
    Opened,
    /// Opening failed with this `Error` code, and its `message`: for `certificate_mismatch`, the
    /// certificate the target presented; for `target_unsupported` and `target_unreachable`, why
    /// (`open_failed_message`).
    OpenFailed(String, Option<String>),
    /// A round of the target's keyboard-interactive prompts, for the opener to answer, or a
    /// watch session's first waiting joiner ([`asking`]).
    Prompt(salsa_proto::control::AuthPrompt),
    /// The watch session this connection waited for ([`Attach::waits`]) has opened: its slot is
    /// made, and `Joined` goes out before anything else.
    Joined,
    /// An encoded `Diff` payload for this viewer.
    Diff(Vec<u8>),
    /// Another encoded terminal message for this viewer: `Modes`, `Notice` or `Clipboard`.
    Message(Vec<u8>),
    /// A desktop session's messages for this viewer, in order, each on its channel: display (16),
    /// video (17), cursor (4) and input (1, notices). Their bytes count in the viewer's queue. A
    /// passthrough batch that holds a `FrameEnd` is timed.
    Desktop(Vec<(u64, Vec<u8>)>, Option<Timed>),
    /// A watch slot's droppable access unit, an encoded channel-17 `VideoFrame` with `after`, for
    /// a frame stream of its own on WebTransport (README §3a): reset if it hasn't gone once
    /// another channel-17 message comes, or after `wait`, a frame interval. Its bytes count in
    /// the viewer's queue, until QUIC takes them or the stream is reset.
    Droppable { payload: Vec<u8>, wait: Duration },
    /// The viewer's `Presented` broke its checks: the connection closes
    /// with 4000, `bad feedback`.
    BadFeedback,
    /// An encoded clipboard `Text` (channel 6) for the controller's connection: text copied on
    /// a desktop session's target. Its bytes count in the viewer's queue, and are
    /// zeroized as it drops.
    Clipboard(zeroize::Zeroizing<Vec<u8>>),
    /// A watched agent session's lease, and this viewer's role under it:
    /// the connection takes the role, and sends `Lease`.
    Lease {
        state: salsa_proto::control::LeaseState,
        role: Role,
        /// The agent's open request for a person.
        asked: Option<crate::lease::Asked>,
    },
    /// One frame of a desktop session's sound, for a slot that asked: it isn't counted
    /// in the viewer's queue.
    Audio(crate::audio::AudioOut),
    /// The session's participant list as this slot sees it: the connection
    /// sends `Watchers`.
    Watchers(Box<salsa_proto::control::Watchers>),
    /// The agent's marks over a watched desktop: the connection sends
    /// `Marks`.
    Marks(Box<salsa_proto::control::Marks>),
    /// About the session's files, for its person's page.
    Files(Box<FilesMessage>),
    /// The session ended for this viewer.
    Closed(Closed),
    /// Another connection resumed this viewer's slot.
    Superseded,
}

/// What a connection asks a hub.
#[derive(Debug)]
pub(crate) enum Cmd {
    /// A viewer joins with the key (`jkt`) its ticket is bound to, which its slot keeps.
    Join {
        key: String,
        link: Link,
        /// How a desktop's picture reaches it.
        egress: Egress,
        /// Its attachment, or why it is refused.
        reply: oneshot::Sender<Result<Attach, Refused>>,
    },
    /// A slot is resumed by a ticket bound to `key`: only the slot's own key may. `egress` may
    /// change the slot's. A passthrough primary's `display_seq` continues its stream within the
    /// replay bound.
    Resume {
        viewer_id: String,
        key: String,
        last_seq: u64,
        egress: Egress,
        display_seq: Option<u64>,
        link: Link,
        reply: oneshot::Sender<Resumed>,
    },
    /// The connection dropped: keep the slot for a resume.
    Detach { viewer_id: String, generation: u64 },
    /// The viewer sent `Close`.
    Close { viewer_id: String, generation: u64 },
    /// Input that reaches the adapter unchecked: an agent's act, or an `AuthAnswer`.
    Input(Box<ToAdapter>),
    /// `Key`, `Paste`, `Resize` or a desktop's input from the connection of slot `viewer_id`,
    /// which believes it controls the session. A watched session's hub forwards only the lease
    /// holder's, checked as it arrives.
    Viewer {
        viewer_id: String,
        message: Box<ToAdapter>,
    },
    /// An agent's desktop takes watchers, under its session's lease; a
    /// holder whose connection dropped keeps the lease for the grace, for a `Resume`.
    Watched(
        Arc<crate::lease::Lease>,
        Duration,
        Option<tokio_util::task::task_tracker::TaskTrackerToken>,
    ),
    /// The session's lease changed: its watchers hear it, and a holder that lost it
    /// has what it held released.
    LeaseChanged,
    /// The agent's marks changed: every attached slot hears them.
    MarksChanged,
    /// One action of the agent's act, as it goes: every attached slot that
    /// gets cursor messages is sent it, just before its input.
    Act(Box<salsa_proto::cursor::Act>),
    /// The viewer's `FollowAlong{on}`: an agent's desktop's watcher's.
    Follow {
        viewer_id: String,
        generation: u64,
        on: bool,
    },
    /// The lease's holder left it (a hand-back, a pause, another's take-over, its slot's end),
    /// before the agent may act again: a desktop's target clipboard that holds the holder's text
    /// is cleared.
    HolderLeft,
    /// An agent's desktop connected (`fresh`: its open; else a resume), before the agent may act:
    /// the target is cleared of a holder's text an earlier connection may have left there. At an
    /// open, whatever the target holds, if its policy lets text reach it: a session that ended
    /// where no clear could go (the server killed, the target's connection lost) leaves no mark.
    /// At a resume, if the lease says a holder's text reached it.
    Connected { fresh: bool },
    /// Whether any watcher's connection is attached.
    Attached { reply: oneshot::Sender<bool> },
    /// Whether a person watches the session in a visible tab (require_observer): see
    /// [`Hub::observed`].
    Observed { reply: oneshot::Sender<bool> },
    /// Whether `viewer` is an attached watcher's slot: what it watches if it is.
    Watching {
        viewer: String,
        reply: oneshot::Sender<Option<Watcher>>,
    },
    /// The clipboard of the connection of slot `viewer_id` (a `Text`'s text alone, or
    /// a `Rich`'s every format), which believes it controls the session: the gate has yet to
    /// decide it. A watched desktop's hub takes only the lease holder's, checked as it arrives.
    Clipboard { viewer_id: String, clip: RichClip },
    Ack {
        viewer_id: String,
        generation: u64,
        seq: u64,
    },
    /// The connection's queue fell below [`VIEWER_BACKPRESSURE_BYTES`].
    Drained { viewer_id: String, queued: u64 },
    /// The viewer's `Presented{frame}` (channel 2): checked, and counted
    /// only from the passthrough slot.
    Presented {
        viewer_id: String,
        generation: u64,
        frame: u64,
    },
    /// The viewer's `Received{frame}`: checked as `Presented` is, and
    /// counted only from the passthrough slot.
    Received {
        viewer_id: String,
        generation: u64,
        frame: u64,
        /// `held_ms`: how long the page held it back after the `FrameEnd` came, to send it with
        /// the frame's `Presented`. Its arrival counts as that much earlier.
        held: std::time::Duration,
    },
    /// The viewer's `Visibility{state}`: a passthrough or V slot's.
    Visibility {
        viewer_id: String,
        generation: u64,
        state: Visibility,
    },
    /// The viewer's `Lost`: a passthrough or V slot's.
    Lost { viewer_id: String, generation: u64 },
    /// The viewer's `VideoReceived{frame, at_us}`: the native rung's rate control
    /// reads its slot's, a watcher's link its own.
    VideoReceived {
        viewer_id: String,
        generation: u64,
        frame: u64,
        at_us: u64,
    },
    /// The viewer's `VideoLate{frame, ms}`: the native rung's slot's widens the rung's pace.
    VideoLate {
        viewer_id: String,
        generation: u64,
        frame: u64,
        ms: u16,
    },
    /// A dev endpoint's question; `None` if the session ends first.
    Query {
        query: Query,
        reply: oneshot::Sender<Option<String>>,
    },
    /// Whether slot `viewer_id` is there for a resume: an embed ticket's check.
    HasSlot {
        viewer_id: String,
        reply: oneshot::Sender<bool>,
    },
    /// The dev probe; `None` if the session ends first.
    Probe {
        probe: Probe,
        reply: oneshot::Sender<Option<String>>,
    },
    /// A history request's `History`, or one of its `HistoryData` pieces with where its answer
    /// goes.
    History {
        message: Box<ToAdapter>,
        reply: Option<oneshot::Sender<HistoryAnswer>>,
    },
    /// An agent's observation: `salsa frame`'s answer, under an id of the hub's;
    /// nothing if the session ends first.
    Observe {
        request: ObserveRequest,
        reply: oneshot::Sender<Observation>,
    },
    /// An agent's tile hashes: `salsa frame`'s answer, under an id of the hub's;
    /// nothing if the session ends first.
    Tiles {
        typing: Option<salsa_ipc::frame::Typing>,
        find: Vec<salsa_ipc::frame::Ink>,
        reply: oneshot::Sender<TileHashes>,
    },
    /// A desktop's thumbnail for the live sessions: the kept still if
    /// it is current or fresh, else the next one; `None` without a picture. A read keeps stills
    /// coming for [`video::THUMB_FOR`].
    Thumbnail {
        reply: oneshot::Sender<Option<Thumbnail>>,
    },
    /// An agent's call record, for its adapter.
    Record { kind: u8, payload: Vec<u8> },
    /// The agent's session ended, or the server is shutting down ([`stop_people`]): so does the
    /// hub's, its connections told nothing.
    Stop,
    /// The server ends the session for everyone attached, with `reason` (`revoked`):
    /// each connection gets `Closed`, the adapter stops, and `session.closed` says the reason.
    /// Unlike [`Cmd::Stop`], every connection hears of it.
    End(CloseReason),
    /// The frame budget's level for the session's watch rung, as a test
    /// sets it: the edge's own comes through the session's place.
    #[cfg(test)]
    WatchLevel(crate::budget::WatchLevel),
    /// What the hub last asked the supervisor to keep: its record's bytes.
    #[cfg(test)]
    Kept(oneshot::Sender<Option<Vec<u8>>>),
}

#[cfg(test)]
impl Hub {
    /// A hub with no session behind it, opened by `owner`, registered as `id`: for tests of
    /// what looks sessions up. Its commands go to the receiver.
    pub(crate) fn register_detached(
        registry: &Registry,
        id: &str,
        owner: &str,
    ) -> mpsc::Receiver<Cmd> {
        Self::register_embed(registry, id, owner, None)
    }

    /// As [`Hub::register_detached`], a person's session on `target` opened at Unix seconds
    /// `started`, with `participants` attached (the live sessions).
    pub(crate) fn register_live(
        registry: &Registry,
        id: &str,
        owner: &str,
        target: &str,
        started: i64,
        participants: Vec<(Role, String)>,
    ) -> mpsc::Receiver<Cmd> {
        Self::register_info(registry, id, owner, target, false, started, participants)
    }

    /// As [`Hub::register_live`], a desktop with no one attached.
    pub(crate) fn register_live_desktop(
        registry: &Registry,
        id: &str,
        owner: &str,
        target: &str,
        started: i64,
    ) -> mpsc::Receiver<Cmd> {
        Self::register_info(registry, id, owner, target, true, started, Vec::new())
    }

    fn register_info(
        registry: &Registry,
        id: &str,
        owner: &str,
        target: &str,
        desktop: bool,
        started: i64,
        participants: Vec<(Role, String)>,
    ) -> mpsc::Receiver<Cmd> {
        let rx = Self::register_detached(registry, id, owner);
        let mut hubs = registry.lock().unwrap_or_else(|e| e.into_inner());
        let hub = hubs.get_mut(id).expect("just registered");
        hub.info = Arc::new(Info {
            target: target.to_owned(),
            desktop,
            started,
            participants: Mutex::new(participants),
        });
        rx
    }

    /// As [`Hub::register_detached`], for an embed session's `user` when given.
    pub(crate) fn register_embed(
        registry: &Registry,
        id: &str,
        owner: &str,
        user: Option<&str>,
    ) -> mpsc::Receiver<Cmd> {
        let (tx, rx) = mpsc::channel(HUB_QUEUE);
        let mut hub = Self::new(tx, owner, false, false);
        hub.embed_user = user.map(Arc::from);
        registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.into(), hub);
        rx
    }

    /// As [`Hub::register_live`], an embed session of `user` on `target`, a desktop or a terminal.
    pub(crate) fn register_embed_session(
        registry: &Registry,
        id: &str,
        owner: &str,
        user: &str,
        (target, desktop): (&str, bool),
    ) -> mpsc::Receiver<Cmd> {
        let rx = Self::register_info(registry, id, owner, target, desktop, 1_000, Vec::new());
        let mut hubs = registry.lock().unwrap_or_else(|e| e.into_inner());
        let hub = hubs.get_mut(id).expect("just registered");
        hub.embed_user = Some(Arc::from(user));
        rx
    }
}

impl Hub {
    /// The id of the principal that opened the session.
    pub(crate) fn owner(&self) -> &str {
        &self.owner
    }

    /// An embed session's user; `None` for any other session.
    pub(crate) fn embed_user(&self) -> Option<&str> {
        self.embed_user.as_deref()
    }

    /// Shares the session: whether it wasn't shared before.
    pub(crate) fn share(&self) -> bool {
        !self.shared.swap(true, Ordering::Relaxed)
    }

    /// Whether its owner shared the session.
    pub(crate) fn shared(&self) -> bool {
        self.shared.load(Ordering::Relaxed)
    }

    /// A tty job's watch session's id, its recording's: the id `Joined` names beside the
    /// `HANDLE/JOB` it was joined by. `None` for any other session.
    pub(crate) fn recording(&self) -> Option<&str> {
        self.recording.as_deref()
    }

    /// Whether the hub has ended.
    pub(crate) fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }

    /// Resolves once the hub has ended.
    pub(crate) async fn closed(&self) {
        self.tx.closed().await;
    }

    /// Whether `other` is a handle on the same hub.
    /// The record the hub last asked the supervisor to keep, if it asked.
    #[cfg(test)]
    pub(crate) async fn kept(&self) -> Option<kept::Record> {
        let (reply, kept) = oneshot::channel();
        self.send(Cmd::Kept(reply)).await;
        let bytes = kept.await.expect("the hub runs")?;
        Some(kept::Record::decode(&bytes).expect("its own record"))
    }

    #[cfg(test)]
    pub(crate) fn same(&self, other: &Hub) -> bool {
        self.tx.same_channel(&other.tx)
    }

    /// Whether `viewer` is an attached watcher's slot of this hub: its watched job if it is.
    pub(crate) async fn watching(&self, viewer: &str) -> Option<Watcher> {
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::Watching {
            viewer: viewer.to_owned(),
            reply,
        })
        .await;
        rx.await.ok().flatten()
    }

    /// Whether a watcher's connection is attached to it now: false once it has ended.
    pub(crate) async fn attached(&self) -> bool {
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::Attached { reply }).await;
        rx.await.unwrap_or(false)
    }

    /// Whether a person watches the session in a visible tab (require_observer): a slot with a
    /// connection (SWP's heartbeat ends one that stopped answering) whose page last said it is
    /// `visible`. A live view's slot doesn't count: its ticket is the agent's own, so it proves
    /// no person. Nor does an admin's unlisted watch, which no one else may learn of.
    pub(crate) async fn observed(&self) -> bool {
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::Observed { reply }).await;
        rx.await.unwrap_or(false)
    }

    /// Whether the hub's queue has room for `n` more commands.
    pub(crate) fn has_room(&self, n: usize) -> bool {
        self.tx.capacity() >= n
    }

    /// Queues a command. A closed queue means the session has ended; the connection hears
    /// `Closed`.
    pub(crate) async fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd).await;
    }

    /// The attachment, or why it is refused: `unknown_session` if the session ended; a lean
    /// session's `lean_session` or `at_capacity`.
    pub(crate) async fn join(
        &self,
        key: String,
        link: Link,
        egress: Egress,
    ) -> Result<Attach, Refused> {
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::Join {
            key,
            link,
            egress,
            reply,
        })
        .await;
        rx.await
            .unwrap_or_else(|_| Err(Refused::code("unknown_session")))
    }

    /// The attachment, and the `display_seq` it continues the display stream after;
    /// or the `Error` code: `unknown_viewer` if the slot doesn't exist, isn't bound
    /// to `key`, or the session ended; `lean_session` for a lean session's resume that can't
    /// continue its stream, where its host makes no `Epoch` to start it again.
    pub(crate) async fn resume(
        &self,
        viewer_id: String,
        key: String,
        last_seq: u64,
        egress: Egress,
        display_seq: Option<u64>,
        link: Link,
    ) -> Resumed {
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::Resume {
            viewer_id,
            key,
            last_seq,
            egress,
            display_seq,
            link,
            reply,
        })
        .await;
        rx.await.unwrap_or(Err("unknown_viewer"))
    }

    /// Whether slot `viewer_id` exists and isn't a live view's (which has no resume): what a
    /// resume needs, but its key. A slot whose connection is still up counts, since the hub may
    /// not have heard of the drop the resume follows. `false` if the session ends first.
    pub(crate) async fn has_slot(&self, viewer_id: &str) -> bool {
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::HasSlot {
            viewer_id: viewer_id.to_owned(),
            reply,
        })
        .await;
        rx.await.unwrap_or(false)
    }

    pub(crate) async fn query(&self, query: Query) -> Option<String> {
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::Query { query, reply }).await;
        rx.await.ok().flatten()
    }

    /// Starts the files of a person's session: what it says to their page comes back.
    fn start_files(
        &mut self,
        session: &mut Session,
        setup: crate::files::session::Setup,
        whose: Whose,
        adopted: bool,
    ) -> Option<mpsc::UnboundedReceiver<FilesMessage>> {
        let (files, messages) = SessionFiles::start(setup, whose, session.take_files()?, adopted);
        self.files = Some(files);
        Some(messages)
    }

    pub(crate) async fn probe(&self, probe: Probe) -> Option<String> {
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::Probe { probe, reply }).await;
        rx.await.ok().flatten()
    }

    /// An agent's observation: `None` if the session ends first.
    pub(crate) async fn observe(&self, request: ObserveRequest) -> Option<Observation> {
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::Observe { request, reply }).await;
        rx.await.ok()
    }

    /// An agent's tile hashes now, with what a `type_secret`'s `typing`
    /// asks and the places of the typed fields' lines to `find`:
    /// `None` if the session ends first.
    pub(crate) async fn tiles(
        &self,
        typing: Option<salsa_ipc::frame::Typing>,
        find: Vec<salsa_ipc::frame::Ink>,
    ) -> Option<TileHashes> {
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::Tiles {
            typing,
            find,
            reply,
        })
        .await;
        rx.await.ok()
    }

    /// A desktop's thumbnail: `None` if it has no picture, isn't a
    /// desktop, or the session ends first.
    pub(crate) async fn thumbnail(&self) -> Option<Thumbnail> {
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::Thumbnail { reply }).await;
        rx.await.ok().flatten()
    }

    /// An agent's input, unchecked: a pointer or a key.
    pub(crate) async fn input(&self, message: ToAdapter) {
        self.send(Cmd::Input(Box::new(message))).await;
    }

    /// The session's history turn: a history request holds it while the adapter replays.
    pub(crate) async fn history_turn(&self) -> tokio::sync::OwnedMutexGuard<()> {
        self.history.clone().lock_owned().await
    }

    /// Sends a history request's `History`.
    pub(crate) async fn history_start(&self, message: ToAdapter) {
        self.send(Cmd::History {
            message: Box::new(message),
            reply: None,
        })
        .await;
    }

    /// Sends a `HistoryData` piece, and waits for the adapter's answer; `None` if the session
    /// ends first.
    pub(crate) async fn history_piece(&self, message: ToAdapter) -> Option<HistoryAnswer> {
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::History {
            message: Box::new(message),
            reply: Some(reply),
        })
        .await;
        rx.await.ok()
    }
}

/// Why a lean session of a host that draws without the graphics pipeline ends before it opens:
/// `legacy`, which its opener is told ([`open_failed_message`]), and the rest for the log.
pub(crate) fn legacy_lean() -> String {
    salsa_ipc::unsupported(
        salsa_ipc::UNSUPPORTED_LEGACY,
        "the RDP host draws without the graphics pipeline, whose bitmaps only salsa frame draws: \
         its target's sessions open full from now on (or set its class to full)",
    )
}

/// The codecs this server's `salsa encode` makes a session's V in, its first choice first: AV1,
/// and H.264 in a build with Salsa's own H.264 (the cargo feature `h264`, which no shipped build
/// has).
#[cfg(not(feature = "h264"))]
pub(crate) const ENCODERS: &[VideoCodec] = &[VideoCodec::Av1];
#[cfg(feature = "h264")]
pub(crate) const ENCODERS: &[VideoCodec] = &[VideoCodec::Av1, VideoCodec::H264];

/// The codec the GPU broker would make the V of a session in, whose own `salsa encode` would
/// make it in `session`, for an opener that decodes `offered`; or none, when the broker may not
/// take it. NVENC (`nvenc`) makes H.264 alone, so it takes the sessions whose opener decodes
/// that; the software stand-in makes what `salsa encode` would.
pub(crate) fn broker_codec(
    nvenc: bool,
    offered: VideoCodecs,
    session: VideoCodec,
) -> Option<VideoCodec> {
    if nvenc {
        offered
            .contains(VideoCodec::H264)
            .then_some(VideoCodec::H264)
    } else {
        Some(session)
    }
}

/// The `ToEncode::Codec` that asks a session's encoder for `codec`, unless it is every
/// encoder's own first choice.
pub(crate) fn codec_message(codec: VideoCodec) -> Option<ToEncode> {
    let codec = match codec {
        VideoCodec::Av1 => return None,
        VideoCodec::H264 => salsa_ipc::encode::VideoCodec::H264,
        // No encoder makes it: `ENCODERS` and `broker_codec` never choose it.
        VideoCodec::Vp9 => return None,
    };
    Some(ToEncode::Codec { codec })
}

/// The codec of a session's V for an opener that decodes `offered`: the server's first choice
/// among them, or none when it makes none of them.
pub(crate) fn session_codec(offered: VideoCodecs) -> Option<VideoCodec> {
    ENCODERS.iter().copied().find(|c| offered.contains(*c))
}

/// What a viewer that decodes `offered` gets where it would be served `egress`, of a session
/// whose V is `codec`: the same, unless that is V and it can't decode it. Then the lossless
/// rects, or stills where `stills`: of an rdp session, whose display stream the rects path
/// doesn't decode, and for a live view, which draws no rects.
pub(crate) fn viewable(
    egress: Egress,
    offered: VideoCodecs,
    codec: VideoCodec,
    stills: bool,
) -> Egress {
    match egress {
        Egress::V if !offered.contains(codec) => {
            if stills {
                Egress::Stills
            } else {
                Egress::Rects
            }
        }
        other => other,
    }
}

/// Whether an rdp session refuses `egress`: its display stream carries codecs the rects path
/// doesn't decode, so it refuses rects.
fn rdp_refuses(rdp: bool, egress: Egress) -> bool {
    rdp && egress == Egress::Rects
}

/// What an `Open` of a person's session is served: its egress, and
/// whether the session is lean; or the `Error` code that refuses it. Passthrough is served to an
/// rdp target only, and V to a vnc target that asks for it. A lean session is an rdp open that
/// asks for passthrough of a target whose class is lean, unless its sessions need `salsa frame`
/// (`full`); no other open is lean.
pub(crate) fn open_served(
    rdp: bool,
    asked: Egress,
    class: RdpClass,
    full: bool,
) -> Result<(Egress, bool), &'static str> {
    // Stills are for watchers: an `Open` that asks for them starts nothing.
    if rdp_refuses(rdp, asked) || asked == Egress::Stills {
        return Err("egress_unsupported");
    }
    let egress = match asked {
        Egress::Passthrough if !rdp => Egress::V,
        other => other,
    };
    let lean = may_run_lean(rdp, egress, full) && class == RdpClass::Lean;
    Ok((egress, lean))
}

/// The longest round trip of a LAN's link, as the edge measures one of a connection: its TLS
/// handshake's or its QUIC path's, or its `Challenge` to its `Proof` (a round trip and a
/// signature) where that order is a round trip (`swp::Conn::on_lan`).
pub(crate) const LAN_HANDSHAKE: Duration = Duration::from_millis(12);

/// The longest round trip of a link that is near, as the edge measures one of a connection
/// (`swp::near_link`, by what [`LAN_HANDSHAKE`] is measured by): a frame's interval at 30 frames
/// a second. Within it, a frame's `Received` is back before the host's next frame is due, so the
/// pacer that acks the host's frames ([`crate::primary`]) holds the host to the link frame by
/// frame; past it, frames are under way that nothing has answered for, and a link that can't
/// carry them shows only once they queue.
pub(crate) const NEAR_TRIP: Duration = Duration::from_millis(33);

/// Whether a `full` rdp session's opener that asked for passthrough is served V instead: its
/// link isn't near (`near`: a LAN's, or a round trip within [`NEAR_TRIP`]), and it decodes the
/// server's video (`decodes`). Passthrough relays the host's stream as the host makes it: over a
/// long round trip a link that can't carry that queues it, and the picture is seconds old before
/// the hub sees the shortfall ([`crate::degraded`]). The gateway's video is paced to the link
/// from its first access unit, is a fraction of the bytes on a link where bytes are short, and
/// a still screen comes exact over it ([`exact`]). On a near link the host's own codecs are
/// exact always, cost the gateway about half of what its encoder does, and were fewer
/// bytes for text and for a video in a window (`docs/design/display-and-media.md` §7.3 has the
/// measures); a near link that falls short of the host's stream goes to V by the deficit rule.
pub(crate) fn far_link(rdp: bool, egress: Egress, lean: bool, near: bool, decodes: bool) -> bool {
    rdp && egress == Egress::Passthrough && !lean && !near && decodes
}

/// Whether a person's open served `egress` may run lean: an rdp open served passthrough whose
/// sessions don't need `salsa frame` (`full`). A lean target's runs lean ([`open_served`]); a
/// `full` one's, where the frame budget has no place and `[budget] lean_launch` allows it.
pub(crate) fn may_run_lean(rdp: bool, egress: Egress, full: bool) -> bool {
    // xrdp hosts: a target whose host draws without the graphics pipeline (a probe or an earlier
    // open found it so) opens full, since only salsa frame draws its bitmaps; and a tls target,
    // since only salsa frame tells its host's refused sign-in (hub_signin).
    rdp && egress == Egress::Passthrough && !full
}

/// The `Open.scale` (the client's device pixel ratio × 100) from which a host that allows AVC
/// but sent no H.264 to its probe gets the Video profile (PLAN §5.2: Text for DPR-1 desktops).
pub(crate) const VIDEO_SCALE: u16 = 200;

/// A person's rdp session's GFX profile and forced `Epoch`s, a pure function of
/// the target's stored readiness data (for its address; `None` when no probe stored any), whether
/// the host's H.264 has its decoders (`decoder`), the target, the served egress, whether
/// the session is lean or an agent's, and the `Open`'s scale.
///
/// `decoder`: the opener's browser decodes H.264, and so does `salsa frame` (`[rdp]
/// h264_decoder`, which only a build with Salsa's own H.264 takes). A lean session has no `salsa
/// frame`: the gateway relays its host's H.264 to the opener's decoder and decodes none of it, so
/// the opener's alone is enough ([`video_decoders`]).
///
/// - **Video** for a person's `full` rdp session served passthrough, on a server with a decoder,
///   whose target's Video probe found AVC allowed, and either sent H.264 (a host that streams the
///   screen as H.264, as Windows does under `AVC444ModePreferred`) or is opened at a scale of
///   [`VIDEO_SCALE`] or more, where Text's codecs' bytes grow with the pixels (PLAN §5.2). A lean
///   session by the same rule, where its host's probe also asked for an `Epoch` as Video: a lean
///   page that was away, or lost its picture, draws H.264 again only from an `Epoch` of its own
///   ([`lean_hub`]), in-channel or by ARC. **Text** otherwise: a V or rects opener, an agent,
///   a vnc session, a target never probed as Video.
/// - **Forced `Epoch`s** when the target's probe asked for one as that profile: `InChannel` where
///   the host reset in-channel (GNOME Remote Desktop resets as Video only), `Reconnect`
///   by ARC where it didn't (every Windows Server); `Off` where no probe asked.
pub(crate) fn rdp_profile(
    readiness: Option<&salsa_control::rdp_readiness::Readiness>,
    decoder: bool,
    rdp: bool,
    egress: Egress,
    agent: bool,
    lean: bool,
    scale: Option<u16>,
) -> (GfxProfile, crate::epochs::RdpEpochs) {
    let Some(ready) = readiness.filter(|_| rdp) else {
        return (GfxProfile::Text, crate::epochs::RdpEpochs::Off);
    };
    let wants_video = ready.h264 == Some(true) || scale.is_some_and(|s| s >= VIDEO_SCALE);
    let video = decoder
        && egress == Egress::Passthrough
        && !agent
        && (!lean || ready.reset(true).is_some())
        && ready.allows_video()
        && wants_video;
    let profile = if video {
        GfxProfile::Video
    } else {
        GfxProfile::Text
    };
    let epochs = match ready.reset(video) {
        Some(true) => crate::epochs::RdpEpochs::InChannel,
        Some(false) => crate::epochs::RdpEpochs::Reconnect,
        None => crate::epochs::RdpEpochs::Off,
    };
    (profile, epochs)
}

/// [`rdp_profile`]'s `decoder`: the opener decodes H.264 (`opener`), and the server does
/// (`server`: `[rdp] h264_decoder`) unless the session is lean.
pub(crate) fn video_decoders(opener: bool, server: bool, lean: bool) -> bool {
    opener && (server || lean)
}

/// Why a `Join` or `Resume` of `hub` over `egress` is refused, if it is: a
/// lean session admits no one but its opener's first attachment, whatever the egress, unless its
/// host makes `Epoch`s (the hub then decides); an rdp session
/// refuses rects.
pub(crate) fn attach_refused(hub: &Hub, egress: Egress) -> Option<&'static str> {
    if hub.lean && !(hub.promotable && hub.frame_draws) {
        Some("lean_session")
    } else if rdp_refuses(hub.rdp, egress) {
        Some("egress_unsupported")
    } else {
        None
    }
}

/// What a `Resume` gets: the attachment and the `display_seq` it continues after, or the
/// `Error` code.
pub(crate) type Resumed = Result<(Attach, Option<u64>), &'static str>;

/// Why a `Resume` of `hub` is refused before the hub hears of it: a lean
/// session's primary may resume only over passthrough with a `display_seq`, which the hub then
/// checks against its replay buffer; an rdp session refuses rects. A promotable lean session's
/// joiners resume too: its hub tells them from its primary.
pub(crate) fn resume_refused(
    hub: &Hub,
    egress: Egress,
    display_seq: Option<u64>,
) -> Option<&'static str> {
    if hub.lean && !hub.promotable && !(egress == Egress::Passthrough && display_seq.is_some()) {
        Some("lean_session")
    } else {
        rdp_refuses(hub.rdp, egress).then_some("egress_unsupported")
    }
}

/// The egress a `Join` or `Resume` is served: passthrough starts only at an
/// `Epoch`, and a session's only one is its first, so whoever asks for it gets V.
pub(crate) fn served_attach(egress: Egress) -> Egress {
    match egress {
        Egress::Passthrough => Egress::V,
        other => other,
    }
}

/// The gateway time of the passthrough frames: from the hub's read of the
/// adapter's batch that holds a `FrameEnd`, to the connection handing the batch to the WebSocket,
/// or QUIC taking it on its bulk stream. The last [`GATEWAY_TIMES`] frames, in ms.
#[derive(Debug, Default)]
pub(crate) struct GatewayTimes(std::sync::Mutex<VecDeque<f64>>);

/// How many passthrough frames' gateway times the stats keep.
pub(crate) const GATEWAY_TIMES: usize = 1000;

impl GatewayTimes {
    fn add(&self, ms: f64) {
        let mut times = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if times.len() == GATEWAY_TIMES {
            times.pop_front();
        }
        times.push_back(ms);
    }

    /// `{"n", "p50", "p95"}`, in ms.
    fn json(&self) -> serde_json::Value {
        let times = self.0.lock().unwrap_or_else(|e| e.into_inner());
        percentiles(times.iter().copied(), 100.0)
    }
}

/// `{"n", "p50", "p95"}` of `samples`, each rounded to `1 / per` (10.0: to a tenth).
fn percentiles(samples: impl Iterator<Item = f64>, per: f64) -> serde_json::Value {
    let mut ms: Vec<f64> = samples.collect();
    ms.sort_by(f64::total_cmp);
    let pct =
        |p: usize| (!ms.is_empty()).then(|| (ms[(ms.len() - 1) * p / 100] * per).round() / per);
    serde_json::json!({"n": ms.len(), "p50": pct(50), "p95": pct(95)})
}

/// A passthrough batch that holds a `FrameEnd`: when the hub read it, and where its gateway time
/// goes once the connection has handed it on.
#[derive(Debug, Clone)]
pub(crate) struct Timed {
    read_at: Instant,
    sink: Arc<GatewayTimes>,
    /// Where the hub hears that the transport took the batch.
    taken: Option<(mpsc::UnboundedSender<Taken>, Taken)>,
}

impl Timed {
    /// The batch has left the gateway: the transport took it.
    pub(crate) fn done(&self) {
        self.sink.add(self.read_at.elapsed().as_secs_f64() * 1000.0);
        if let Some((tx, taken)) = &self.taken {
            let _ = tx.send(taken.clone());
        }
    }
}

/// The transport took a passthrough batch that ends `frame` for the slot's attachment:
/// the egress pacer's `S`.
#[derive(Debug, Clone)]
pub(crate) struct Taken {
    pub(crate) viewer_id: String,
    pub(crate) generation: u64,
    pub(crate) frame: u64,
}

/// Bytes queued for a connection's WebSocket.
#[derive(Debug, Default)]
pub(crate) struct Gauge(AtomicU64);

impl Gauge {
    /// Adds `n`; true if that crossed [`VIEWER_BACKPRESSURE_BYTES`] upwards.
    pub(crate) fn add(&self, n: u64) -> bool {
        let before = self.0.fetch_add(n, Ordering::Relaxed);
        before < VIEWER_BACKPRESSURE_BYTES && before + n >= VIEWER_BACKPRESSURE_BYTES
    }

    /// Takes away `n`; true if that crossed [`VIEWER_BACKPRESSURE_BYTES`] downwards.
    pub(crate) fn sub(&self, n: u64) -> bool {
        let before = self.0.fetch_sub(n.min(self.get()), Ordering::Relaxed);
        before >= VIEWER_BACKPRESSURE_BYTES && before.saturating_sub(n) < VIEWER_BACKPRESSURE_BYTES
    }

    pub(crate) fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// What a session runs: a terminal on an SSH target, or a desktop on a VNC or RDP target.
pub(crate) enum Opening {
    Terminal {
        target: SshTarget,
        cols: u16,
        rows: u16,
        appearance: Appearance,
        policy: TerminalPolicy,
        prompt_timeout_s: u32,
        /// A target over WebSocket, its header values resolved.
        websocket: Option<salsa_ipc::WebSocketTransport>,
    },
    /// A VNC desktop, with its target's clipboard policy, which the hub enforces and the
    /// adapter is told.
    Desktop {
        target: VncTarget,
        clipboard: ClipboardPolicy,
        /// A target over WebSocket, its header values resolved.
        websocket: Option<salsa_ipc::WebSocketTransport>,
    },
    /// An RDP desktop, with its vaulted password, the size to ask for and
    /// its target's clipboard policy, which the hub enforces and the adapter is told; and its GFX
    /// profile ([`rdp_profile`]), fixed for the session; and the keyboard
    /// layout it connects with, `None` for US; and its desktop scale factor
    /// (`Open.scale`, with the size in device pixels), `None` for none.
    Rdp {
        target: RdpTarget,
        credentials: salsa_ipc::RdpCredentials,
        login: salsa_ipc::RdpLogin,
        width: u16,
        height: u16,
        clipboard: ClipboardPolicy,
        profile: GfxProfile,
        keyboard: Option<KeyboardLayout>,
        scale: Option<u16>,
        /// Its session hosts, when it is an RDS broker.
        session_hosts: Vec<salsa_ipc::RdpSessionHost>,
        /// The target's sound: off, the session takes none.
        audio: bool,
        /// AAC passthrough: the opener plays AAC-LC (`Open.audio` `aac`): [`Opening::with_audio`].
        audio_aac: bool,
        /// Which ways files go: the target's `files`.
        files: salsa_ipc::FilesPolicy,
    },
}

/// A desktop target's [`Opening`]: a vnc target's address, or an rdp target's with its
/// certificate pin and its password, which it takes from `password` (a vnc target's stays there,
/// for the adapter's `OpenVnc`). `size` is what an rdp session asks its server for, and `profile`
/// its GFX profile, and `keyboard` the layout it connects with (`Open.keyboard`,
/// which the decoder checked; `None` is US). A vnc target ignores both. An rdp target without its
/// pin, or a vault target without its password, is `auth_failed`: its row always has both.
///
/// An rdp target's login: a vault target's password goes into
/// `RdpCredentials::Vault`; a prompt target's credentials are `Prompt`, its sign-in round waiting
/// `prompt_timeout_s`. A Kerberos target's `RdpTarget.user` is its user without `@REALM`, and its
/// domain the realm; a prompt target's are empty.
#[allow(clippy::too_many_arguments)]
pub(crate) fn desktop_opening(
    target: &salsa_control::inventory::Target,
    password: &mut Option<NamedSecret>,
    (width, height): (u16, u16),
    clipboard: ClipboardPolicy,
    profile: GfxProfile,
    keyboard: Option<KeyboardLayout>,
    scale: Option<u16>,
    prompt_timeout_s: u32,
) -> Result<Opening, &'static str> {
    use salsa_control::inventory::TargetKind;
    use salsa_control::rdp_login::{self, Auth, Credentials};
    use salsa_control::validate;
    match target.kind {
        TargetKind::Rdp => {
            let pin = target
                .cert_sha256()
                .and_then(validate::cert_sha256_bytes)
                .ok_or("auth_failed")?;
            let login = &target.rdp;
            let credentials = match login.credentials {
                Credentials::Vault => {
                    salsa_ipc::RdpCredentials::Vault(password.take().ok_or("auth_failed")?)
                }
                Credentials::Prompt => salsa_ipc::RdpCredentials::Prompt {
                    timeout_s: prompt_timeout_s,
                },
            };
            let auth = match login.auth {
                Auth::Ntlm => salsa_ipc::RdpAuth::Ntlm,
                Auth::Tls => salsa_ipc::RdpAuth::Tls,
                Auth::Kerberos => salsa_ipc::RdpAuth::Kerberos(salsa_ipc::KerberosLogin {
                    realm: login.realm.clone(),
                    kdc: login.kdc.clone(),
                    kdc_cert_sha256: (!login.kdc_cert_sha256.is_empty())
                        .then(|| {
                            validate::cert_sha256_bytes(&login.kdc_cert_sha256).ok_or("auth_failed")
                        })
                        .transpose()?,
                    spn_host: login.spn_host_or(&target.ssh.host).to_owned(),
                }),
            };
            // A prompt target's account comes from its sign-in round.
            let (user, domain) = match (login.credentials, login.auth) {
                (Credentials::Prompt, _) => (String::new(), String::new()),
                (Credentials::Vault, Auth::Ntlm | Auth::Tls) => {
                    validate::rdp_user_domain(&target.ssh.user)
                }
                (Credentials::Vault, Auth::Kerberos) => (
                    rdp_login::kerberos_user(&target.ssh.user, &login.realm)
                        .ok_or("auth_failed")?
                        .to_owned(),
                    login.realm.clone(),
                ),
            };
            // The inventory keeps only valid pins.
            let session_hosts = target
                .rdp_session_hosts
                .iter()
                .map(|h| {
                    Ok(salsa_ipc::RdpSessionHost {
                        host: h.host.clone(),
                        port: h.port,
                        cert_sha256: validate::cert_sha256_bytes(&h.cert_sha256)
                            .ok_or("auth_failed")?,
                    })
                })
                .collect::<Result<Vec<_>, &'static str>>()?;
            Ok(Opening::Rdp {
                session_hosts,
                audio: target.rdp_audio == salsa_control::inventory::RdpAudio::On,
                target: RdpTarget {
                    host: target.ssh.host.clone(),
                    port: target.ssh.port,
                    user,
                    domain,
                    cert_sha256: pin,
                },
                credentials,
                login: salsa_ipc::RdpLogin {
                    auth,
                    logon: login.logon,
                },
                width,
                height,
                clipboard,
                profile,
                keyboard,
                scale,
                audio_aac: false,
                files: salsa_ipc::FilesPolicy {
                    upload: target.files.uploads(),
                    download: target.files.downloads(),
                },
            })
        }
        TargetKind::Vnc => Ok(Opening::Desktop {
            target: VncTarget {
                host: target.ssh.host.clone(),
                port: target.ssh.port,
                user: target.ssh.user.clone(),
                // VeNCrypt's pin or CA: the inventory keeps only a valid one, and a target with
                // one never connects without it.
                cert: match (target.cert_sha256(), target.cert_ca()) {
                    (Some(pin), _) => Some(salsa_ipc::VncCert::Pin(
                        validate::cert_sha256_bytes(pin).ok_or("auth_failed")?,
                    )),
                    (None, Some(validate::WEB_PKI)) => Some(salsa_ipc::VncCert::WebPki),
                    (None, Some(ca)) => Some(salsa_ipc::VncCert::Ca(ca.to_owned())),
                    (None, None) => None,
                },
            },
            clipboard,
            websocket: None,
        }),
        TargetKind::Ssh => Err("internal"),
    }
}

impl Opening {
    /// The opening with a WebSocket target's transport: a terminal's or a vnc desktop's.
    pub(crate) fn with_websocket(
        mut self,
        transport: Option<salsa_ipc::WebSocketTransport>,
    ) -> Self {
        match &mut self {
            Opening::Terminal { websocket, .. } | Opening::Desktop { websocket, .. } => {
                *websocket = transport;
            }
            Opening::Rdp { .. } => {}
        }
        self
    }

    /// The opening with the audio its opener plays (AAC passthrough): an rdp session whose opener
    /// plays AAC-LC takes the host's AAC first. Other kinds have no sound.
    pub(crate) fn with_audio(mut self, audio: Option<salsa_proto::control::AudioCodec>) -> Self {
        if let Opening::Rdp { audio_aac, .. } = &mut self {
            *audio_aac = audio == Some(salsa_proto::control::AudioCodec::Aac);
        }
        self
    }
}

/// How a hub starts a session.
pub(crate) struct Spawn {
    pub(crate) supervisor: crate::supervisor::Supervisor,
    /// The target's name, for the supervisor and the dialer, and what the session's certificates
    /// are for. A desktop session's adapter is issued none.
    pub(crate) certs: crate::certs::CertPlan,
    pub(crate) opening: Opening,
    /// The target's vaulted password, if it names one.
    pub(crate) password: Option<NamedSecret>,
    pub(crate) linger: Duration,
    pub(crate) registry: Registry,
    /// The opener's principal id: the session's owner.
    pub(crate) owner: String,
    /// The opener, whose rights the access sweep checks again while the session runs.
    pub(crate) opener: Principal,
    /// An embed ticket's user: kept with the session, in its audit and
    /// in its recording (the plan's). `None` for any other open.
    pub(crate) embed_user: Option<String>,
    /// The thumbprint of the opener's ticket key: the controller slot's key.
    pub(crate) key: String,
    /// How a desktop's picture reaches the opener: the served egress.
    pub(crate) egress: Egress,
    /// The codec of a desktop's V ([`session_codec`] of what the opener decodes).
    pub(crate) video: VideoCodec,
    /// The codec the GPU broker would make it in ([`broker_codec`]); `None`: it may not take
    /// the session.
    pub(crate) broker: Option<VideoCodec>,
    /// `salsa frame` could draw the session's display stream: not that of a lean session whose
    /// host sends H.264 (the Video profile) on a server with no decoder for it, which no joiner
    /// then promotes.
    pub(crate) frame_draws: bool,
    /// The egress the `Open` asked for: a vnc opener that asked for passthrough is served V,
    /// and returns to passthrough on a LAN (Tight's JPEG, [`link`]).
    pub(crate) asked: Egress,
    /// The opener's link wasn't near at its open ([`far_link`]): a `full` rdp session's opener
    /// that asked for passthrough is served V, and returns to passthrough only once its V link
    /// is a LAN's.
    pub(crate) far: bool,
    /// A lean session: its adapter alone, viewed by its opener alone.
    pub(crate) lean: bool,
    /// Whether it is lean for want of a place in the frame budget, its target's class `full`:
    /// its dev stats say so.
    pub(crate) lean_for_room: bool,
    /// Whether the hub may force an `Epoch` for a returning primary: from the target's stored
    /// readiness data.
    pub(crate) epochs: crate::epochs::RdpEpochs,
    /// The session's recording, made before its adapter starts.
    pub(crate) recording: crate::recording::Plan,
    /// Where its opening and its end are audited.
    pub(crate) audit: Arc<crate::audit::Audit>,
    /// What its files are given.
    pub(crate) files: crate::files::session::Setup,
    /// A desktop's place in the frame budget; `None` for a terminal or a
    /// lean session.
    pub(crate) budget: Option<crate::budget::Place>,
    /// The frame budget a lean session's promotion takes a place in.
    pub(crate) ledger: Option<Arc<crate::budget::Ledger>>,
}

/// What a failed open's `Error` says beside its code (SWP §7a): a `certificate_mismatch`'s
/// certificate the target presented, `presented SHA256HEX`, which the admin's page shows them to
/// pin; and a `target_unsupported`'s word for why, `legacy` or `drawing`
/// ([`salsa_ipc::unsupported_why`]), which the page says instead of what a sign-in needs; and a
/// `target_unreachable`'s `waiting` ([`salsa_ipc::unreachable_why`]): a computer an enrolment
/// key enrolled waits for an admin to admit it, or `offline`: a computer's Salsa client isn't
/// connected, which the page says instead of a dial's causes;
/// and an RDS broker's redirect that wasn't followed, its word for why
/// ([`salsa_ipc::redirect_why`]), which the page says instead of what the code says of the target
/// itself; and a Proxmox console that didn't open, its word for why ([`salsa_ipc::proxmox_why`]):
/// its guest isn't running, or the Proxmox API refused its token or the console. Whatever else an
/// adapter's message says (addresses, a library's error) stays in the log and an agent's answer.
pub(crate) fn open_failed_message(code: FailCode, message: &str) -> Option<String> {
    match code {
        FailCode::CertificateMismatch => salsa_ipc::presented_certificate(message)
            .map(|sha| format!("presented {sha}"))
            .or_else(|| salsa_ipc::failure_why(code, message).map(str::to_owned)),
        _ => salsa_ipc::failure_why(code, message).map(str::to_owned),
    }
}

/// Whether a person's session's hub may force an `Epoch`: an rdp target's as its readiness data
/// says (`epochs`); a vnc desktop's adapter makes one whenever asked (a refresh), for its opener's
/// return to passthrough on a LAN (Tight's JPEG).
pub(crate) fn person_epochs(
    rdp: bool,
    desktop: bool,
    epochs: crate::epochs::RdpEpochs,
) -> crate::epochs::RdpEpochs {
    if desktop && !rdp {
        crate::epochs::RdpEpochs::InChannel
    } else {
        epochs
    }
}

/// Spawns an adapter and its hub, and returns the session's id, its hub, and the opener's
/// (controller's) slot; `None` if the adapter couldn't start. The opener then hears `Opened` or
/// `OpenFailed` on `link`.
pub(crate) async fn open(spawn: Spawn, link: Link) -> Option<(String, Hub, Attach)> {
    let controller = viewer_id();
    let target_name = spawn.certs.target.clone();
    let ssh_user = spawn.certs.user.clone();
    let desktop = matches!(spawn.opening, Opening::Desktop { .. } | Opening::Rdp { .. });
    let rdp = matches!(spawn.opening, Opening::Rdp { .. });
    let gate = match &spawn.opening {
        Opening::Desktop { clipboard, .. } | Opening::Rdp { clipboard, .. } => {
            Some(Gate::new(*clipboard))
        }
        Opening::Terminal { .. } => None,
    };
    let profile = rdp_profile_of(&spawn.opening);
    let tls = tls_signin(&spawn.opening);
    let mut open = open_message(spawn.opening, spawn.password, &controller, false, None);
    reconnect_by_arc(&mut open, spawn.epochs);
    let lean = rdp && spawn.lean;
    let db = spawn.recording.index.as_ref().map(|i| i.db.clone());
    let audit_track = desktop && !lean && spawn.recording.policy.audit_track;
    let checkpoints = desktop && !lean && spawn.recording.policy.checkpoints;
    // A person's terminal, and full desktop, outlive their edge, unless the target is an agent's
    // sandbox ([`kept`]).
    let keepable = !lean && spawn.certs.target_owner.is_empty();
    let spawned = Session::spawn_as(
        &spawn.supervisor,
        spawn.certs,
        open,
        Some(spawn.recording),
        lean,
        spawn.broker.is_some(),
    )
    .await;
    let mut session = match spawned {
        Ok(session) => session,
        Err(e) => {
            tracing::error!(target = %target_name, error = %e, "couldn't start an adapter");
            return None;
        }
    };
    let span = tracing::info_span!("hub", session = %session.id);
    let session_id = session.id.clone();
    let (tx, rx) = mpsc::channel(HUB_QUEUE);
    let audited = Audited {
        audit: spawn.audit,
        db,
        target: target_name,
        ssh_user,
    };
    let mut handle = Hub::new(tx, spawn.owner, rdp, lean);
    handle.opener = Some(Arc::new(spawn.opener));
    // A joiner promotes a lean session whose host makes `Epoch`s.
    handle.promotable = lean && spawn.epochs.makes_epochs();
    handle.frame_draws = spawn.frame_draws;
    let whose = Whose {
        actor: handle.owner.to_string(),
        session: session_id.clone(),
        user: spawn.embed_user.clone(),
        target: audited.target.clone(),
        kind: Kind::of(desktop, rdp),
    };
    let files = handle.start_files(&mut session, spawn.files, whose, false);
    handle.embed_user = spawn.embed_user.map(Arc::from);
    handle.info = Arc::new(Info {
        target: audited.target.clone(),
        desktop,
        started: salsa_control::store::now(),
        participants: Mutex::default(),
    });
    // The opener's slot is generation 1.
    let mut hub = HubTask::new(session, handle.clone(), rx, audited, desktop, gate);
    let number = hub.number();
    let mut opener = Slot::new(
        Role::Controller,
        spawn.key,
        (1, link),
        desktop,
        spawn.egress,
        number,
    );
    opener.asked = spawn.asked;
    opener.far = spawn.far;
    hub.slots = HashMap::from([(controller.clone(), opener)]);
    hub.video.codecs = Some((spawn.video, spawn.broker));
    hub.encoder_changed();
    hub.linger = spawn.linger;
    hub.registry = spawn.registry;
    hub.profile = profile;
    // A lean session has no `salsa frame` to tell a refused sign-in by (hub_signin).
    hub.signin = (tls && !lean).then(signin::SignIn::default);
    hub.audit_track = audit_track;
    hub.checkpoints = checkpoints;
    hub.epochs_mode = person_epochs(rdp, desktop, spawn.epochs);
    hub.set_budget(spawn.budget);
    hub.promote.ledger = spawn.ledger;
    hub.promote.for_room = lean && spawn.lean_for_room;
    hub.keepable = keepable;
    hub.file_messages = files;
    let attach = Attach {
        viewer_id: controller.clone(),
        role: Role::Controller,
        generation: 1,
        channel: main_channel(desktop),
        waits: false,
    };
    tokio::spawn(hub.run(controller).instrument(span));
    Some((session_id, handle, attach))
}

/// How a hub starts an agent's desktop session.
pub(crate) struct AgentSpawn {
    pub(crate) supervisor: crate::supervisor::Supervisor,
    /// The target's name and the session's owner, for the supervisor and the recording.
    pub(crate) certs: crate::certs::CertPlan,
    /// [`Opening::Desktop`] or [`Opening::Rdp`].
    pub(crate) opening: Opening,
    /// A vnc target's vaulted password, if it names one.
    pub(crate) password: Option<NamedSecret>,
    /// The agent's principal id.
    pub(crate) owner: String,
    pub(crate) recording: crate::recording::Plan,
    pub(crate) audit: Arc<crate::audit::Audit>,
    /// Its place in the frame budget.
    pub(crate) budget: Option<crate::budget::Place>,
    /// Forced `Epoch`s, from the target's stored readiness data ([`rdp_profile`]): a lease
    /// holder's return to passthrough, and a display
    /// restart.
    pub(crate) epochs: crate::epochs::RdpEpochs,
}

/// What an agent's desktop session hears from its hub.
#[derive(Debug)]
pub(crate) enum AgentEvent {
    /// The adapter reported `Opened`: with the account an rdp session logged in as
    /// (`FromAdapter::Login`), else empty.
    Opened { account: String },
    /// The session didn't open: the adapter's code and message, or `Internal` for a process
    /// that failed. The hub has ended.
    OpenFailed(FailCode, String),
    /// The session ended after it opened, other than by [`Cmd::Stop`].
    Ended(CloseReason),
    /// `salsa frame` found what the typings drew at other places between the agent's screens
    /// ([`FromFrame::Greyed`]): the boxes it greys now, which the recording marks.
    Greyed(Vec<salsa_ipc::picture::Rect>),
}

/// The agent's side of its desktop session's hub.
pub(crate) struct AgentLink {
    pub(crate) events: mpsc::UnboundedReceiver<AgentEvent>,
    /// The newest frame `salsa frame` composed (a `Done`), and when: `None` before the first.
    pub(crate) composed: watch::Receiver<Option<(u64, Instant)>>,
    /// The screen record: every `Done`, in order.
    pub(crate) screen: Arc<crate::settle::Screen>,
}

/// The hub's side of [`AgentLink`].
struct AgentSide {
    events: mpsc::UnboundedSender<AgentEvent>,
    composed: watch::Sender<Option<(u64, Instant)>>,
    screen: Arc<crate::settle::Screen>,
}

/// Spawns an agent's desktop session: its adapter in agent mode, with its
/// display processes, and a hub that has no slot, never lingers, isn't in the registry and holds
/// its encoder. The session's id, its hub, and the agent's side; an error if the adapter couldn't
/// start.
pub(crate) async fn open_agent(spawn: AgentSpawn) -> Result<(String, Hub, AgentLink), String> {
    let rdp = matches!(spawn.opening, Opening::Rdp { .. });
    let gate = match &spawn.opening {
        Opening::Desktop { clipboard, .. } | Opening::Rdp { clipboard, .. } => {
            Gate::new(*clipboard)
        }
        Opening::Terminal { .. } => return Err("an agent's hub opens desktops only".into()),
    };
    let target_name = spawn.certs.target.clone();
    // Its host's frames are paced by the floor while no one watches, unless every frame is to
    // be recorded: an rdp desktop's by its acks, a vnc one's by its requests.
    let db = spawn.recording.index.as_ref().map(|i| i.db.clone());
    let paced = spawn.recording.policy.agent_rate == crate::config::AgentRate::Paced;
    let audit_track = spawn.recording.policy.audit_track;
    let checkpoints = spawn.recording.policy.checkpoints;
    let tls = tls_signin(&spawn.opening);
    // The adapter's controller: a viewer id no connection ever has. Its profile is Text.
    let mut open = open_message(spawn.opening, spawn.password, &viewer_id(), true, None);
    reconnect_by_arc(&mut open, spawn.epochs);
    let session =
        Session::spawn(&spawn.supervisor, spawn.certs, open, Some(spawn.recording)).await?;
    let span = tracing::info_span!("hub", session = %session.id);
    let session_id = session.id.clone();
    let (tx, rx) = mpsc::channel(HUB_QUEUE);
    let handle = Hub::new(tx, spawn.owner, rdp, false);
    let audited = Audited {
        audit: spawn.audit,
        db,
        target: target_name,
        ssh_user: String::new(),
    };
    let mut hub = HubTask::new(session, handle.clone(), rx, audited, true, Some(gate));
    hub.profile = rdp.then_some(GfxProfile::Text);
    hub.signin = tls.then(signin::SignIn::default);
    hub.audit_track = audit_track;
    hub.checkpoints = checkpoints;
    hub.epochs_mode = spawn.epochs;
    let (events_tx, events) = mpsc::unbounded_channel();
    let (composed_tx, composed) = watch::channel(None);
    let screen = Arc::new(crate::settle::Screen::default());
    hub.floor = Some(if rdp {
        crate::hub_floor::Floor::new(paced, screen.full_rate.subscribe())
    } else {
        crate::hub_floor::Floor::on_requests(paced, &screen.full_rate)
    });
    hub.alive = (!rdp).then(|| screen.alive.questions());
    hub.agent = Some(AgentSide {
        events: events_tx,
        composed: composed_tx,
        screen: screen.clone(),
    });
    hub.set_budget(spawn.budget);
    // No rung runs until a watcher attaches.
    tokio::spawn(hub.run(String::new()).instrument(span));
    Ok((
        session_id,
        handle,
        AgentLink {
            events,
            composed,
            screen,
        },
    ))
}

/// How a hub opens a tty job's watch session: a person's terminal session
/// on the job's target, owned by the person who joins first.
pub(crate) struct WatchSpawn {
    pub(crate) supervisor: crate::supervisor::Supervisor,
    pub(crate) certs: crate::certs::CertPlan,
    /// [`Opening::Terminal`], at the job's size.
    pub(crate) opening: Opening,
    pub(crate) password: Option<NamedSecret>,
    pub(crate) linger: Duration,
    pub(crate) owner: String,
    pub(crate) recording: crate::recording::Plan,
    pub(crate) audit: Arc<crate::audit::Audit>,
    pub(crate) lease: Arc<crate::lease::Lease>,
    /// The agent session's handle, and its tty job.
    pub(crate) handle: String,
    pub(crate) job: String,
}

/// How long a watch session's open waits for `Opened`, or for the first of its login's
/// prompts.
pub(crate) const WATCH_OPEN: Duration = Duration::from_secs(10);

/// How a watch session's open went, for [`open_watch`].
#[derive(Debug)]
pub(crate) enum WatchOpen {
    Opened,
    /// Its login asks a person: its joiners wait, and the first answers ([`asking`]).
    Asks,
    /// The open's error code.
    Failed(String),
}

/// Opens a tty job's watch session: a person's terminal session with no
/// opener's link (its adapter's controller is a viewer id no connection has), its adapter in
/// watch mode, its watchers' slots following the agent session's lease. It isn't in the
/// registry. Its hub once the adapter said `Opened`, or relayed its login's first prompt, within
/// [`WATCH_OPEN`]; else the open's error code.
pub(crate) async fn open_watch(spawn: WatchSpawn) -> Result<Hub, String> {
    let controller = viewer_id();
    let target_name = spawn.certs.target.clone();
    let ssh_user = spawn.certs.user.clone();
    // On a target of the inventory, it outlives its edge as its agent's session does ([`kept`]).
    let keepable = spawn.certs.target_owner.is_empty();
    let open = open_message(
        spawn.opening,
        spawn.password,
        &controller,
        false,
        Some(spawn.job.clone()),
    );
    #[cfg(test)]
    let played = testing::PLAYED_WATCH.with(|p| p.borrow_mut().as_mut().map(|f| f(&open)));
    #[cfg(not(test))]
    let played: Option<Session> = None;
    let db = None;
    let session = match played {
        Some(session) => session,
        None => match Session::spawn(&spawn.supervisor, spawn.certs, open, Some(spawn.recording))
            .await
        {
            Ok(session) => session,
            Err(e) => {
                tracing::error!(target = %target_name, error = %e, "couldn't start an adapter");
                return Err("internal".into());
            }
        },
    };
    let span = tracing::info_span!("hub", session = %session.id, watch = %spawn.job);
    let (tx, rx) = mpsc::channel(HUB_QUEUE);
    let mut handle = Hub::new(tx, spawn.owner, false, false);
    handle.recording = Some(Arc::from(session.id.as_str()));
    let audited = Audited {
        audit: spawn.audit,
        db,
        target: target_name,
        ssh_user,
    };
    let mut hub = HubTask::new(session, handle.clone(), rx, audited, false, None);
    hub.linger = spawn.linger;
    hub.keepable = keepable;
    hub.watch = Some(kept::KeptWatch {
        handle: spawn.handle,
        job: spawn.job.clone(),
        controller: controller.clone(),
    });
    hub.watched = Some(Watched::new(spawn.lease, Some(spawn.job), spawn.linger));
    let (opened_tx, opened) = oneshot::channel();
    hub.opening = Some(opened_tx);
    tokio::spawn(hub.run(controller).instrument(span));
    // A login that asks a person waits for the joiners from here: the adapter's prompt timeout
    // bounds each round.
    match tokio::time::timeout(WATCH_OPEN, opened).await {
        Ok(Ok(WatchOpen::Opened | WatchOpen::Asks)) => Ok(handle),
        Ok(Ok(WatchOpen::Failed(code))) => Err(code),
        _ => {
            handle.send(Cmd::Stop).await;
            Err("internal".into())
        }
    }
}

/// An rdp target that signs in without NLA (`auth = "tls"`): its open waits for its picture
/// (hub_signin).
fn tls_signin(opening: &Opening) -> bool {
    matches!(opening, Opening::Rdp { login, .. } if login.auth == salsa_ipc::RdpAuth::Tls)
}

/// An rdp opening's profile; `None` for others.
fn rdp_profile_of(opening: &Opening) -> Option<GfxProfile> {
    match opening {
        Opening::Rdp { profile, .. } => Some(*profile),
        Opening::Terminal { .. } | Opening::Desktop { .. } => None,
    }
}

/// An rdp session's adapter makes its `Epoch`s by ARC reconnects where its host doesn't reset
/// in-channel (`OpenRdp.reconnect`).
fn reconnect_by_arc(open: &mut ToAdapter, epochs: crate::epochs::RdpEpochs) {
    if let ToAdapter::OpenRdp { reconnect, .. } = open {
        *reconnect = epochs == crate::epochs::RdpEpochs::Reconnect;
    }
}

/// The adapter's first message for `opening`, with `controller` as its controller's viewer id,
/// and a watch session's job. An agent's rdp session is always Text.
pub(crate) fn open_message(
    opening: Opening,
    password: Option<NamedSecret>,
    controller: &str,
    agent: bool,
    watch: Option<String>,
) -> ToAdapter {
    let controller = controller.to_owned();
    match opening {
        Opening::Terminal {
            target,
            cols,
            rows,
            appearance,
            policy,
            prompt_timeout_s,
            websocket,
        } => ToAdapter::Open {
            target,
            cols,
            rows,
            viewer_id: controller.clone(),
            appearance,
            policy,
            password,
            prompt_timeout_s,
            recording: None,
            watch,
            websocket,
        },
        Opening::Desktop {
            target,
            clipboard,
            websocket,
        } => ToAdapter::OpenVnc {
            target,
            viewer_id: controller,
            password,
            recording: None,
            agent,
            websocket,
            clipboard,
        },
        Opening::Rdp {
            target,
            credentials,
            login,
            width,
            height,
            clipboard,
            profile,
            keyboard,
            scale,
            session_hosts,
            audio,
            audio_aac,
            files,
        } => ToAdapter::OpenRdp {
            target,
            viewer_id: controller,
            credentials,
            login,
            width,
            height,
            recording: None,
            clipboard,
            agent,
            profile: if agent { GfxProfile::Text } else { profile },
            keyboard,
            // An agent's desktop keeps the size its observations use.
            scale: if agent { None } else { scale },
            session_hosts,
            audio,
            // An agent's session has no sound.
            audio_aac: audio_aac && !agent,
            // Set by `Session::spawn_as`, which decides the session's class.
            lean: false,
            // Set by the hub's open, from the session's `Epoch`s ([`reconnect_by_arc`]).
            reconnect: false,
            // An agent's session moves no files.
            files: if agent {
                salsa_ipc::FilesPolicy::default()
            } else {
                files
            },
        },
    }
}

// The adapter bounds its rounds by `salsa_ipc`'s copies of SWP's limits; the two crates don't
// depend on each other, so they're held equal here, where both are seen.
const _: () = {
    use salsa_proto::control as swp;
    assert!(salsa_ipc::MAX_AUTH_PROMPTS == swp::MAX_AUTH_PROMPTS);
    assert!(salsa_ipc::MAX_PROMPT_BYTES == swp::MAX_PROMPT_BYTES);
    assert!(salsa_ipc::MAX_AUTH_NAME_BYTES == swp::MAX_AUTH_NAME_BYTES);
    assert!(salsa_ipc::MAX_AUTH_INSTRUCTION_BYTES == swp::MAX_AUTH_INSTRUCTION_BYTES);
};

/// The adapter's prompt as SWP's `AuthPrompt`, or `None` if it breaks SWP's limits.
fn swp_prompt(prompt: salsa_ipc::AuthPrompt) -> Option<salsa_proto::control::AuthPrompt> {
    use salsa_proto::control::{
        MAX_AUTH_INSTRUCTION_BYTES, MAX_AUTH_NAME_BYTES, MAX_AUTH_PROMPTS, MAX_PROMPT_BYTES,
    };
    let within = prompt.round >= 1
        && (1..=MAX_AUTH_PROMPTS).contains(&prompt.prompts.len())
        && prompt
            .prompts
            .iter()
            .all(|p| p.text.len() <= MAX_PROMPT_BYTES)
        && prompt.name.len() <= MAX_AUTH_NAME_BYTES
        && prompt.instruction.len() <= MAX_AUTH_INSTRUCTION_BYTES;
    if !within {
        return None;
    }
    let (prompts, echo) = prompt.prompts.into_iter().map(|p| (p.text, p.echo)).unzip();
    Some(salsa_proto::control::AuthPrompt {
        round: prompt.round.into(),
        prompts,
        echo,
        name: (!prompt.name.is_empty()).then_some(prompt.name),
        instruction: (!prompt.instruction.is_empty()).then_some(prompt.instruction),
    })
}

/// A viewer slot, bound to the key of the ticket whose connection made it.
/// It keeps the key across resumes.
struct Slot {
    role: Role,
    /// The ticket key's thumbprint (`jkt`).
    key: String,
    conn: Option<(u64, Link)>,
    /// How a desktop's picture reaches it.
    egress: Egress,
    /// A desktop rects viewer that hasn't seen an `Epoch` since it attached: it gets no display
    /// message until one.
    awaits_epoch: bool,
    /// A desktop V viewer that hasn't had a key frame since it attached: it gets no video
    /// message until one, but its rung's `VideoConfig` where that came ahead of the key frame.
    awaits_key: bool,
    /// The attachment (its generation) and rung whose current `VideoConfig` it was sent ahead
    /// of its first key frame, with no still since: that key frame then goes alone. Only a
    /// slot that has had no key frame yet is sent one ahead: its page's decoder is of no
    /// other stream.
    config_ahead: Option<(u64, Rung)>,
    /// It has been sent a key frame.
    keyed: bool,
    /// The passthrough primary's stream, feedback and pacer: the opener's slot over
    /// passthrough, until it becomes V.
    primary: Option<Box<Primary>>,
    /// Its page's visibility: `visible` at each attach. Every slot's is
    /// kept, a rects or a terminal one's too: it is the proof that a person watches
    /// (require_observer).
    visibility: Visibility,
    /// The egress its last `Open`, `Join` or `Resume` asked for, before what it was served: an
    /// opener that asked for passthrough and is on V returns to it at an `Epoch`.
    asked: Egress,
    /// Its link wasn't near at its open (`Spawn::far`): it returns only once its V link is a
    /// LAN's.
    far: bool,
    /// Its number in the session, from 1 in the order the hub made its slots:
    /// kept across resumes.
    number: u64,
    /// A watch slot that fell behind: it gets nothing until it rejoins.
    behind: bool,
    /// The masking still it is owed before its key frame, and why.
    owes_still: Option<salsa_proto::video::StillReason>,
    /// The number of the newest still it has had, or passed up.
    still_seq: u64,
    /// The frame of the last still it was sent since it attached: what its page shows, which a
    /// passed-up still's number doesn't say.
    still_had: Option<u64>,
    /// The access units it missed on the watch rung, and the stills it was sent.
    dropped: u64,
    /// Of those, the watch rung's middle-layer ones (L1T3's layer 1).
    dropped_middle: u64,
    /// It missed a middle-layer access unit of the watch rung: it misses every upper-layer one
    /// until the base layer's next.
    base_only: bool,
    /// The frame of the last `VideoFrame` it was sent on channel 17's own stream: what a
    /// droppable one on a frame stream follows (README §3a).
    last_frame: u64,
    /// On the watch rung, its link, from its `VideoReceived`s: the layers it takes.
    /// None before its first access unit.
    link: Option<Box<rate::WatchLink>>,
    stills: u64,
    /// A live view's slot.
    live: bool,
    /// An embed view's with control, from its `Join`'s link: the embedder's user.
    embed: Option<Arc<str>>,
    /// A live view's slot while a person holds the lease: it gets nothing
    /// on channels 4, 16 and 17, and is away for the rungs and the frame budget.
    held: bool,
    /// The last `Lease` sent to it: the next goes only when one of its values differs.
    lease_sent: Option<LeaseSent>,
    /// An admin's unlisted watch (invisible monitoring), from its `Join`'s link: the participant
    /// list leaves it out for every other slot.
    unlisted: bool,
    /// Its page has Follow along on: off at each attach and detach.
    follow: bool,
    /// An agent's rdp desktop's lease holder, as the hub's last `LeaseChanged` found it: a full
    /// primary, as a person's opener is
    /// ([`HubTask::hand_over`]).
    holds: bool,
    /// Its page was last told (a `picture` notice) that its picture is paused: no `salsa frame`
    /// composes, while one is detached or restarts ([`HubTask::tell_picture`]).
    picture_paused: bool,
}

/// What a slot's last `Lease` said.
type LeaseSent = (
    salsa_proto::control::LeaseState,
    Role,
    Option<crate::lease::Asked>,
);

impl Slot {
    /// A slot attached on `conn`, served `egress`, which is also what it asked for: the opener's
    /// (its role is `Controller`, made by its `Open`) is served what it asked for, and a joiner
    /// never returns.
    fn new(
        role: Role,
        key: String,
        conn: (u64, Link),
        desktop: bool,
        egress: Egress,
        number: u64,
    ) -> Self {
        let live = conn.1.live;
        let unlisted = conn.1.unlisted;
        let embed = conn.1.embed.clone();
        let mut slot = Self {
            role,
            key,
            conn: Some(conn),
            egress,
            awaits_epoch: false,
            awaits_key: false,
            config_ahead: None,
            keyed: false,
            primary: (desktop && egress == Egress::Passthrough).then(|| Box::new(Primary::new())),
            visibility: Visibility::Visible,
            asked: egress,
            far: false,
            number,
            behind: false,
            owes_still: None,
            still_seq: 0,
            still_had: None,
            dropped: 0,
            dropped_middle: 0,
            base_only: false,
            last_frame: 0,
            link: None,
            stills: 0,
            live,
            embed,
            held: false,
            lease_sent: None,
            unlisted,
            follow: false,
            holds: false,
            picture_paused: false,
        };
        slot.attached(desktop, egress);
        slot
    }

    /// The slot (re)attached with `egress`: a desktop viewer waits for its stream's start.
    fn attached(&mut self, desktop: bool, egress: Egress) {
        self.egress = egress;
        self.follow = false;
        self.awaits_epoch = desktop && matches!(egress, Egress::Rects | Egress::Passthrough);
        self.awaits_key = desktop && egress == Egress::V;
        self.behind = false;
        self.owes_still = None;
        self.still_had = None;
        self.visibility = Visibility::Visible;
        if egress != Egress::Passthrough {
            self.primary = None;
        }
    }

    /// A desktop viewer whose picture comes over V.
    fn v(&self) -> bool {
        self.egress == Egress::V
    }

    /// An attached passthrough viewer: the session's opener, from its start, until it
    /// lapses.
    fn passthrough(&self) -> bool {
        self.egress == Egress::Passthrough
            && self.conn.is_some()
            && self.primary.as_ref().is_some_and(|p| !p.lapsed)
    }

    /// An attached V viewer whose page isn't away: it takes channel 17.
    fn v_watching(&self) -> bool {
        self.v() && self.conn.is_some() && self.visibility != Visibility::Away && !self.held
    }

    /// A desktop viewer whose picture comes on channel 17, as V or stills: it takes no display
    /// message.
    fn pictured(&self) -> bool {
        matches!(self.egress, Egress::V | Egress::Stills)
    }

    /// Attached, with its connection's queue at or over [`VIEWER_BACKPRESSURE_BYTES`].
    fn congested(&self) -> bool {
        self.conn
            .as_ref()
            .is_some_and(|(_, l)| l.queued.get() >= VIEWER_BACKPRESSURE_BYTES)
    }

    /// Its state on its rung, as the dev stats name it.
    fn rung_state(&self) -> &'static str {
        if self.awaits_key {
            "awaiting"
        } else if self.behind {
            "behind"
        } else {
            "live"
        }
    }
}

/// How many `FrameEnd` notes the gateway latency keeps, and how many samples.
const MAX_NOTES: usize = 1000;
const MAX_SAMPLES: usize = 10_000;
/// How long the dev stats wait for each display process's answer.
const DISPLAY_QUERY_TIMEOUT: Duration = Duration::from_secs(1);
/// How long an agent desktop's hub waits, at its end, for the adapter to be sent the clear of a
/// holder's text: well inside the edge's shutdown grace (`SHUTDOWN_GRACE`).
const CLEAR_WRITTEN: Duration = Duration::from_millis(500);

/// The empty text that clears a desktop target's clipboard of a holder's text.
fn clear_text() -> ToAdapter {
    ToAdapter::Clipboard {
        text: ClipText::new(String::new()),
    }
}
/// The edge tells `salsa encode` of a person's input ([`ToEncode::Input`]) at most this often: its
/// native rung goes unpaced for 250 ms after it, so the encoder's view is at most this late.
const ENCODE_INPUT_EVERY: Duration = Duration::from_millis(50);

/// A desktop session's V state.
#[derive(Default)]
struct Video {
    /// The codec its streams are made in ([`session_codec`], or the GPU broker's while that
    /// encodes it); `None`, the server's first choice: an agent's desktop, which no opener's
    /// browser decides.
    codec: Option<VideoCodec>,
    /// The native rung's viewer's exact picture ([`exact`]).
    exact: exact::ExactState,
    /// The codec its own `salsa encode` makes them in, and the one the GPU broker would
    /// ([`broker_codec`]; `None`: it may not take the session).
    codecs: Option<(VideoCodec, Option<VideoCodec>)>,
    /// The encoder was told the codec (`ToEncode::Codec`), or needs no telling.
    codec_told: bool,
    /// The rungs, native then watch ([`video`]).
    rungs: [video::RungState; 2],
    /// The last access unit's number, across both rungs.
    last_frame: u64,
    /// When each display `FrameEnd{n}` went to `salsa frame`, oldest first.
    notes: VecDeque<(u64, Instant)>,
    /// The watch rung's level under the frame budget.
    watch_level: crate::budget::WatchLevel,
    /// The stills.
    stills: video::Stills,
    /// `frame_done` before the newest `Done` that changed the picture: a picture of that frame
    /// or an older one lacks the change.
    changed_after: u64,
    /// What an agent's live views may be sent since a person last handed back.
    live_floor: Option<video::LiveFloor>,
    /// The desktop's size, from `salsa frame`'s newest `Done`.
    surface: Option<(u16, u16)>,
    /// The native rung's rate control, from its slot's `VideoReceived`s.
    rate: Option<rate::RateControl>,
    /// The watch rung's bytes by layer, which each watcher's link is weighed against.
    watch_layers: rate::LayerRates,
    /// Whether the rate control's window held the native rung at the rungs' last update: the
    /// hub then looks again when the window ends by time.
    rate_held: bool,
    /// The native rung's pace for a viewer that shows its pictures late (`VideoLate`).
    late: video::Late,
}

/// The next thing a session's files say to their page; never, for a session that moves none.
async fn files_say(messages: &mut Option<mpsc::UnboundedReceiver<FilesMessage>>) -> FilesMessage {
    if let Some(rx) = messages
        && let Some(message) = rx.recv().await
    {
        return message;
    }
    std::future::pending().await
}

/// A session's main channel: 16 for a desktop, 3 for a terminal.
fn main_channel(desktop: bool) -> u64 {
    if desktop { DISPLAY } else { TERMINAL }
}

/// What a terminal session's audit entries say of it (its owner is the hub's).
struct Audited {
    audit: Arc<crate::audit::Audit>,
    /// Where the target's Windows session is kept ([`FromAdapter::Desk`]); `None` in some tests.
    db: Option<crate::db::Db>,
    target: String,
    ssh_user: String,
}

struct HubTask {
    session: Session,
    hub: Hub,
    rx: mpsc::Receiver<Cmd>,
    slots: HashMap<String, Slot>,
    generation: u64,
    linger: Duration,
    linger_deadline: Option<Instant>,
    registry: Registry,
    queries: HashMap<u64, oneshot::Sender<Option<String>>>,
    next_query: u64,
    /// History pieces waiting for the adapter's answer, by request id.
    histories: HashMap<u64, oneshot::Sender<HistoryAnswer>>,
    /// What a person's session's files say to their page.
    file_messages: Option<mpsc::UnboundedReceiver<FilesMessage>>,
    /// The latest `Modes` the adapter sent.
    modes: Modes,
    audited: Audited,
    /// A desktop session.
    desktop: bool,
    /// A desktop's V state.
    video: Video,
    /// The session's first frame, for its opener ([`first`]).
    first: first::FirstScreen,
    /// The session's last cursor message (channel 4), for V viewers that attach.
    cursor: Option<Vec<u8>>,
    /// A desktop session's clipboard gate: every text is decided here.
    clipboard: Option<Gate>,
    /// The clipboard transfer the DLP webhook is deciding, and what waits
    /// behind it ([`dlp_hub`]).
    dlp_pending: Option<dlp_hub::Pending>,
    dlp_deferred: dlp_hub::Queue,
    /// An agent's desktop session: its side.
    agent: Option<AgentSide>,
    /// Agents' observations waiting for `salsa frame`'s answer, by the hub's id.
    observations: HashMap<u64, oneshot::Sender<Observation>>,
    /// Agents' tile queries waiting for `salsa frame`'s answer, by the hub's id.
    tile_queries: HashMap<u64, oneshot::Sender<TileHashes>>,
    /// An agent session's watchers: its lease, and what the holder holds.
    watched: Option<Watched>,
    /// An agent's desktop: the edge's shutdown waits for the hub's end, so that a holder's text
    /// is cleared from the target before the edge exits.
    tracked: Option<tokio_util::task::task_tracker::TaskTrackerToken>,
    /// [`Self::stop_session`] queued a holder's text's clear ahead of the adapter's `Shutdown`.
    cleared_at_end: bool,
    /// The pointer's position for the viewers, paced.
    pace: Pace,
    /// A watch session's opener, waiting for `Opened`, the first prompt or the open's error
    /// code.
    opening: Option<oneshot::Sender<WatchOpen>>,
    /// A watch session whose login asks a person: its waiting joiners and the prompt out
    /// ([`asking`]).
    asking: Option<asking::Asking>,
    /// How the session ends, decided where no `Option<Option<Closed>>` can be returned: the run
    /// loop ends it (`display_lost`, `replay_overflow`).
    end: Option<Option<Closed>>,
    /// The audit's reason for that end, if the `Closed` doesn't say it.
    end_audit: Option<&'static str>,
    /// When the session opened: the dev stats' times count from it.
    opened_at: Instant,
    /// The transport's `Taken`s for the passthrough primary.
    taken_tx: mpsc::UnboundedSender<Taken>,
    taken_rx: mpsc::UnboundedReceiver<Taken>,
    /// The newest frame `salsa frame` has composed, and the newest `FramesDone` the adapter has
    /// been sent.
    frame_done: u64,
    acked: u64,
    /// An agent's desktop's floor; `None` for other sessions.
    floor: Option<crate::hub_floor::Floor>,
    /// Whether an agent's vnc desktop still answers; `None` for other sessions.
    alive: Option<crate::hub_alive::Questions>,
    /// The passthrough frames' gateway times.
    passthrough_times: Arc<GatewayTimes>,
    /// The session's `Epoch`s and the forced ones' budget.
    epochs: crate::epochs::Epochs,
    /// The display stream's demand, and the opener on V for its link, while it is;
    /// the times a link sent it there, and when it
    /// last did.
    demand: crate::degraded::Demand,
    degraded: Option<crate::degraded::Degraded>,
    link_v: u64,
    link_v_at: Option<Instant>,
    /// When `salsa encode` was last told of input ([`ToEncode::Input`]), at most once per
    /// [`ENCODE_INPUT_EVERY`].
    encode_input: Option<Instant>,
    /// [`Spawn::epochs`] (per target), for the `Epochs`
    /// made when the session opens: `Off` but in a session of a target whose probe asked for an
    /// `Epoch`: `InChannel` where it reset, `Reconnect` (ARC) where it didn't.
    epochs_mode: crate::epochs::RdpEpochs,
    /// An rdp session's GFX profile; `None` for others.
    profile: Option<GfxProfile>,
    /// The rdp session's host draws without the graphics pipeline (`FromAdapter::Legacy`): its
    /// display stream is `salsa frame`'s alone, and every viewer is served V, the opener too, for
    /// the session's whole life.
    legacy: bool,
    /// No browser draws this session's display: a legacy host's, or (RemoteFX and NSCodec) a GFX
    /// host's that sent RemoteFX, whose `Legacy` came after `Opened`. Every viewer is served V from
    /// then on, and the opener never returns to passthrough.
    framed_only: bool,
    /// A tls target's sign-in, which its `Opened` waits for (hub_signin); `None` for others.
    signin: Option<signin::SignIn>,
    /// The audit track (`[recording] audit_track`, a full desktop's): each display's `salsa
    /// frame` is asked for it, and its samples go to the recording ([`Self::audit_sample`]).
    pub(crate) audit_track: bool,
    /// The display checkpoints (`[recording] checkpoints`, a full desktop's): each display's
    /// `salsa frame` is asked for them, and their parts go to the recording.
    pub(crate) checkpoints: bool,
    /// The `FrameEnd`s relayed to `salsa frame` that its `Done` doesn't cover yet, and when each
    /// went: its lag.
    frame_pending: VecDeque<(u64, Instant)>,
    /// `salsa frame`'s newest decode and render time: from the relay of a `FrameEnd` to the
    /// `Done` that covers it (RDP QoE frame acks' `timeDiffEDR`).
    frame_render: Option<Duration>,
    /// The session's last sound frame, the next one's `red`.
    last_audio: Option<(u64, Arc<Vec<u8>>)>,
    /// The number the next slot gets.
    next_number: u64,
    /// The participant list last announced.
    listed: Vec<watchers::Listed>,
    /// A desktop's place in the frame budget, held until the hub ends.
    budget: Option<crate::budget::Place>,
    /// The rungs the budget last heard of: each wanted one's picture.
    budget_reported: video::Reported,
    /// When the budget was last asked to plan again for this session.
    budget_planned: Option<Instant>,
    /// The link a person's rdp session's adapter was last told, for its autodetect.
    told_link: Option<link::AdapterLink>,
    /// The viewer whose full link a person's vnc session's adapter was last told of (VNC pacing).
    told_full: Option<String>,
    /// Whether a person's vnc session's adapter was last told to ask for Tight's JPEG.
    told_jpeg: bool,
    /// A lean session's promotion for its joiners.
    promote: promote_hub::Promote,
    /// A full desktop's display restarts.
    restart: restart_hub::Restart,
    /// Agents' observations and tile queries sent to `salsa frame` and not answered yet, by the
    /// hub's id: a restarted one is sent them again.
    frame_asked: HashMap<u64, ToFrame>,
    /// A person's terminal session on a target of the inventory, or a tty job's watch session
    /// on one: kept for the next edge, should this one die ([`kept`]); and the record it last
    /// kept.
    keepable: bool,
    kept: Option<Vec<u8>>,
    /// A tty job's watch session's: what its record says it watches ([`kept::KeptWatch`]).
    watch: Option<kept::KeptWatch>,
}

/// How often at most a desktop's viewers get the pointer's position.
pub(crate) const POSITION_EVERY: Duration = Duration::from_millis(33);

/// `CursorPosition`'s pace: the newest position goes at most once per
/// [`POSITION_EVERY`], so the last one always arrives.
///
/// A viewer isn't told where its own input put the pointer ([`Pace::mover`]): its page draws the
/// session's pointer only while it doesn't control the session, and each one it was sent while
/// it dragged was a packet down and, on a link with no round trip to wait out, an acknowledgement
/// of its own back up (a third of what the browser sent during a drag).
#[derive(Debug, Default)]
pub(crate) struct Pace {
    /// The pointer's newest position.
    last: Option<(u16, u16)>,
    /// The viewer whose own input put it there; `None` when an agent's did.
    by: Option<String>,
    /// The last position sent, and when.
    sent: Option<((u16, u16), Instant)>,
}

impl Pace {
    /// The pointer is at `p`, where viewer `by`'s own input put it (`None`: an agent's).
    pub(crate) fn moved(&mut self, p: (u16, u16), by: Option<&str>) {
        self.last = Some(p);
        if self.by.as_deref() != by {
            // The one who moved it before was told none of its own positions: this one is due
            // to it even where it is the last one sent (no pointer is at a coordinate over
            // `MAX_CURSOR_COORD`).
            if self.by.is_some()
                && let Some((sent, _)) = &mut self.sent
            {
                *sent = (u16::MAX, u16::MAX);
            }
            self.by = by.map(str::to_owned);
        }
    }

    /// The viewer whose own input put the pointer where it is: the one viewer that isn't sent
    /// the position, until it stops controlling the session ([`HubTask::lease_changed`]).
    pub(crate) fn mover(&self) -> Option<&str> {
        self.by.as_deref()
    }

    /// The mover controls no longer, and is told the position as every viewer is.
    pub(crate) fn told(&mut self) {
        self.by = None;
    }

    /// When the newest position is due, if it hasn't gone.
    pub(crate) fn due(&self) -> Option<Instant> {
        let last = self.last?;
        match self.sent {
            Some((sent, _)) if sent == last => None,
            Some((_, at)) => Some(at + POSITION_EVERY),
            None => Some(Instant::now()),
        }
    }

    /// The position to send now; it counts as sent.
    pub(crate) fn take(&mut self, now: Instant) -> Option<(u16, u16)> {
        let last = self.last?;
        self.sent = Some((last, now));
        Some(last)
    }

    /// The newest position, for a viewer that attaches.
    pub(crate) fn last(&self) -> Option<(u16, u16)> {
        self.last
    }
}

/// An agent session's watchers in a hub: an agent's desktop, or a
/// tty job's watch session.
pub(crate) struct Watched {
    pub(crate) lease: Arc<crate::lease::Lease>,
    /// The watched tty job; `None` on a desktop.
    pub(crate) job: Option<String>,
    /// The slot whose input went to the adapter last, and what it holds there: its keys and
    /// scancodes pressed, in order, and the pointer's buttons.
    held_by: Option<String>,
    keys: Vec<ToAdapter>,
    buttons: u8,
    /// How long a holder whose connection dropped keeps its slot, and the lease, for a `Resume`
    /// (`--session-linger`).
    grace: Duration,
    /// The holder whose connection dropped, and when its slot goes if it hasn't resumed.
    away: Option<(String, Instant)>,
    /// How many of the lease's returns from a person the hub has handled.
    returns: u64,
}

impl Watched {
    pub(crate) fn new(
        lease: Arc<crate::lease::Lease>,
        job: Option<String>,
        grace: Duration,
    ) -> Self {
        Self {
            lease,
            job,
            held_by: None,
            keys: Vec::new(),
            buttons: 0,
            grace,
            away: None,
            returns: 0,
        }
    }

    /// What `viewer`'s resumed attachment hears first, on `link`: the lease, with
    /// its `role` under it, then the agent's marks as they are now, none too (a clear may have
    /// come while it was away). A holder that resumes is no longer away. The `Lease` it sent.
    fn resumed(&mut self, viewer: &str, role: Role, link: &Link) -> LeaseSent {
        if self.away.as_ref().is_some_and(|(id, _)| id == viewer) {
            self.away = None;
        }
        let view = self.lease.view();
        let _ = link.events.send(ConnEvent::Lease {
            state: view.state,
            role,
            asked: view.asked.clone(),
        });
        if let Some(m) = self.lease.marks.message() {
            let _ = link.events.send(ConnEvent::Marks(Box::new(m)));
        }
        (view.state, role, view.asked)
    }

    /// `viewer`'s slot went: if it held the lease, the lease is released.
    fn slot_gone(&self, viewer: &str) {
        if self.lease.holds(viewer) {
            let (lease, viewer) = (self.lease.clone(), viewer.to_owned());
            tokio::spawn(async move { lease.released(&viewer).await });
        }
    }
}

impl HubTask {
    fn new(
        session: Session,
        hub: Hub,
        rx: mpsc::Receiver<Cmd>,
        audited: Audited,
        desktop: bool,
        clipboard: Option<Gate>,
    ) -> Self {
        let (taken_tx, taken_rx) = mpsc::unbounded_channel();
        // The edge's HMAC key and DLP webhook.
        let clipboard = clipboard.map(|gate| gate.checked(audited.audit.clipboard()));
        Self {
            session,
            hub,
            rx,
            slots: HashMap::new(),
            generation: 1,
            linger: Duration::ZERO,
            linger_deadline: None,
            registry: Registry::default(),
            queries: HashMap::new(),
            next_query: 0,
            histories: HashMap::new(),
            file_messages: None,
            modes: Modes::default(),
            audited,
            desktop,
            video: Video::default(),
            first: first::FirstScreen::default(),
            cursor: None,
            clipboard,
            dlp_pending: None,
            dlp_deferred: dlp_hub::Queue::default(),
            agent: None,
            observations: HashMap::new(),
            tile_queries: HashMap::new(),
            watched: None,
            tracked: None,
            cleared_at_end: false,
            pace: Pace::default(),
            opening: None,
            asking: None,
            end: None,
            end_audit: None,
            opened_at: Instant::now(),
            taken_tx,
            taken_rx,
            frame_done: 0,
            signin: None,
            audit_track: false,
            checkpoints: false,
            acked: 0,
            floor: None,
            alive: None,
            passthrough_times: Arc::default(),
            epochs: crate::epochs::Epochs::new(Instant::now(), crate::epochs::RdpEpochs::Off),
            demand: crate::degraded::Demand::default(),
            degraded: None,
            link_v: 0,
            link_v_at: None,
            encode_input: None,
            epochs_mode: crate::epochs::RdpEpochs::Off,
            profile: None,
            legacy: false,
            framed_only: false,
            frame_pending: VecDeque::new(),
            frame_render: None,
            last_audio: None,
            next_number: 1,
            listed: Vec::new(),
            budget: None,
            budget_reported: (None, None),
            budget_planned: None,
            told_link: None,
            told_full: None,
            told_jpeg: false,
            promote: promote_hub::Promote::default(),
            restart: restart_hub::Restart::default(),
            frame_asked: HashMap::new(),
            keepable: false,
            kept: None,
            watch: None,
        }
    }

    /// The session's place in the frame budget, named for its session.
    fn set_budget(&mut self, place: Option<crate::budget::Place>) {
        if let Some(place) = &place {
            let encoder = self
                .session
                .display
                .as_ref()
                .map_or(salsa_ipc::control::Encoder::Process, |d| d.encoder);
            place.name(&self.session.id, encoder);
        }
        self.budget = place;
    }

    /// The number of the slot made next.
    fn number(&mut self) -> u64 {
        let n = self.next_number;
        self.next_number += 1;
        n
    }

    async fn run(mut self, controller: String) {
        // An opener over V starts its rung.
        self.update_rungs();
        self.frame_records_start();
        let closed = loop {
            // An end decided by a handler.
            if let Some(closed) = self.end.take() {
                self.stop_session();
                break closed;
            }
            let position_due = self.pace.due();
            let primary_due = self.primary_due();
            let epochs_due = self.epochs_due();
            let video_due = self.video_due();
            let floor_due = self.floor_due();
            let away_due = self
                .watched
                .as_ref()
                .and_then(|w| w.away.as_ref())
                .map(|a| a.1);
            let hold_down = self.promote.hold_down;
            let signin_due = self.signin.as_ref().and_then(signin::SignIn::due);
            let restart_due = self.restart.due;
            tokio::select! {
                event = self.session.event() => {
                    if let Some(closed) = self.on_event(event, &controller).await {
                        break closed;
                    }
                }
                Some(cmd) = self.rx.recv() => {
                    // What the transport took before the command came is handled first.
                    while let Ok(taken) = self.taken_rx.try_recv() {
                        self.on_taken(taken).await;
                    }
                    if let Some(closed) = self.on_cmd(cmd, &controller).await {
                        break closed;
                    }
                }
                Some(taken) = self.taken_rx.recv() => self.on_taken(taken).await,
                message = files_say(&mut self.file_messages) => {
                    self.notify(&controller, ConnEvent::Files(Box::new(message))).await;
                }
                // The DLP webhook's decision: then what waited behind it.
                decision = dlp_hub::answered(&mut self.dlp_pending), if self.dlp_pending.is_some() => {
                    self.dlp_decided(decision, &controller).await;
                    self.dlp_drain(&controller).await;
                }
                _ = sleep_until(primary_due.unwrap_or_else(Instant::now)), if primary_due.is_some() => {
                    self.check_primary().await;
                }
                _ = sleep_until(self.linger_deadline.unwrap_or_else(Instant::now)),
                    if self.linger_deadline.is_some() =>
                {
                    // Files that move go on without their page, and wait for it a while.
                    if self.hub.files.as_ref().is_some_and(|f| f.holds_session()) {
                        self.linger_deadline = Some(Instant::now() + LINGER_AGAIN);
                        continue;
                    }
                    tracing::info!("no viewer for {:?}; ending the session", self.linger);
                    self.stop_session();
                    break None;
                }
                _ = sleep_until(position_due.unwrap_or_else(Instant::now)),
                    if position_due.is_some() =>
                {
                    self.send_position().await;
                }
                _ = sleep_until(away_due.unwrap_or_else(Instant::now)), if away_due.is_some() => {
                    self.holder_gone().await;
                }
                // The forced-Epoch rules' next moment: `epoch_rules` below looks.
                _ = sleep_until(epochs_due.unwrap_or_else(Instant::now)), if epochs_due.is_some() => {}
                // The rungs' key frames and stops, and the stills.
                _ = sleep_until(video_due.unwrap_or_else(Instant::now)), if video_due.is_some() => {
                    self.video_tick().await;
                }
                // The frame budget's level for the watch rung.
                level = video::level_changed(&mut self.budget) => {
                    self.set_watch_level(level).await;
                }
                // The ack floor's next ack, and a call that holds full rate, or lets it go
                // (the floor's acks below).
                _ = sleep_until(floor_due.unwrap_or_else(Instant::now)), if floor_due.is_some() => {}
                () = crate::hub_floor::changed(&mut self.floor) => {}
                // A look that asks whether a vnc desktop still answers.
                () = crate::hub_alive::asked(&mut self.alive) => {}
                // A lean session's display, asked for its promotion, and its demotion.
                answer = promote_hub::answered(self.promote.answer_mut()) => {
                    self.display_answered(answer).await;
                }
                // A full desktop's display, asked for again after it failed.
                answer = promote_hub::answered(self.restart.answer_mut()) => {
                    self.restart_answered(answer).await;
                }
                // Its display's processes, once the node's resyncs allow them (storm control).
                _ = sleep_until(restart_due.unwrap_or_else(Instant::now)), if restart_due.is_some() => {
                    self.ask_display();
                }
                _ = sleep_until(hold_down.unwrap_or_else(Instant::now)), if hold_down.is_some() => {
                    self.demote().await;
                }
                // A tls target's held open: its picture showed no refusal in time (hub_signin).
                _ = sleep_until(signin_due.unwrap_or_else(Instant::now)), if signin_due.is_some() => {
                    self.signin_open(&controller).await;
                }
            }
            // What the floor lets go now, and every frame composed once it lifts (an
            // act's acks before its drain; a watcher's attach).
            if self.floor.is_some() && self.frame_done > self.acked {
                self.pace_acks().await;
            }
            // And a vnc desktop's requests.
            self.tell_floor().await;
            if let Some(seq) = self
                .alive
                .as_mut()
                .and_then(crate::hub_alive::Questions::to_ask)
            {
                self.session.send(ToAdapter::Alive { seq }).await;
            }
            // D6: salsa frame a second behind a passthrough primary detaches (hub_restart).
            self.detach_behind().await;
            // After anything that may change them, the rules for a forced
            // Epoch.
            self.epoch_rules().await;
            // D6: the pictured pages, when their picture paused or came back (hub_restart).
            self.tell_picture().await;
            // The link a person's rdp target is answered from, when it changed.
            self.tell_link().await;
            // And the rate each WSS viewer's writer sends at.
            self.wss_rates();
            // VNC pacing: whether the opener's link is full, when that changed.
            self.tell_full_link().await;
            // Tight's JPEG: whether the vnc adapter asks for it, when that changed.
            self.tell_jpeg().await;
        };
        // A holder's text cleared at the end reaches the adapter before the hub lets the edge
        // exit ([`Self::tracked`]).
        if self.cleared_at_end
            && tokio::time::timeout(CLEAR_WRITTEN, self.session.shutdown_written())
                .await
                .is_err()
        {
            tracing::warn!("the adapter wasn't sent the clipboard's clear in {CLEAR_WRITTEN:?}");
        }
        // The session's processes are stopped, or have failed: its place in the frame budget is
        // free before anyone hears the end.
        self.budget = None;
        // Joiners still waiting for a login that won't come: the job's session is gone.
        self.login_failed("unknown_session", None);
        // A watched session's slots go: one that held the lease releases it.
        if let Some(w) = &self.watched {
            for id in self.slots.keys() {
                w.slot_gone(id);
            }
        }
        if let Some(agent) = &self.agent {
            // The agent's session audits its end, and hears of one it didn't ask for. Its
            // watchers get the hub's reason, or `client_closed` when the agent's session ended it.
            if let Some(closed) = &closed {
                let _ = agent.events.send(AgentEvent::Ended(closed.reason));
            }
            let closed = closed.unwrap_or_else(|| closed_with(CloseReason::ClientClosed));
            for slot in self.slots.values() {
                if let Some((_, link)) = &slot.conn {
                    let _ = link.events.send(ConnEvent::Closed(closed.clone()));
                }
            }
            return;
        }
        self.registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.session.id);
        // A session that never opened was never audited, and isn't now.
        let reason = match (&closed, self.end_audit) {
            (_, Some(reason)) => reason,
            (Some(c), None) => c.reason.as_str(),
            (None, None) => "linger",
        };
        self.audited.audit.closed(&self.session.id, reason);
        for slot in self.slots.values() {
            if let (Some(closed), Some((_, link))) = (&closed, &slot.conn) {
                let _ = link.events.send(ConnEvent::Closed(closed.clone()));
            }
        }
        // Dropping the session stops its adapter, if it is still running.
    }

    /// Handles an adapter event; returns how the session ended, if it did (`Some(None)` for an
    /// end that no viewer hears about).
    async fn on_event(&mut self, event: Event, controller: &str) -> Option<Option<Closed>> {
        let opened = self.session.opened;
        let end = match event {
            Event::Message(FromAdapter::Display(batch)) => {
                // Behind a held `Opened`, `salsa frame` alone sees it until the open (hub_signin).
                let held = !opened && self.signin_holds();
                if !self.desktop || !(opened || held) {
                    tracing::warn!("ignoring a display stream that isn't a desktop session's");
                    return None;
                }
                let read_at = Instant::now();
                let Some(frame_ends) = display_decodes(&batch) else {
                    tracing::error!("the adapter sent a display message that doesn't decode");
                    self.session.kill();
                    return Some(Some(closed_with(CloseReason::AdapterFailed)));
                };
                self.relay_to_frame(&batch, frame_ends).await;
                if held {
                    self.hold_display(batch, controller).await;
                    return None;
                }
                self.route_display(batch, read_at).await;
                return None;
            }
            Event::Message(FromAdapter::Fetched(_)) => {
                tracing::warn!("ignoring a fetch's answer from a session's adapter");
                return None;
            }
            Event::Message(FromAdapter::Window { .. }) => {
                tracing::warn!("ignoring a window's title from a session's adapter");
                return None;
            }
            // A played session's: a real one's go past the hub ([`crate::session::FileEnds`]).
            Event::Message(
                message @ (FromAdapter::File { .. }
                | FromAdapter::FilesReady { .. }
                | FromAdapter::FileWanted { .. }
                | FromAdapter::FileUnwanted { .. }
                | FromAdapter::FilesCopied { .. }
                | FromAdapter::FilesGone { .. }
                | FromAdapter::FileNotice { .. }
                | FromAdapter::OfferLeft { .. }),
            ) => {
                self.session.file_message(message);
                return None;
            }
            Event::Message(FromAdapter::Audio(frame)) => {
                if !self.desktop {
                    tracing::warn!("ignoring sound that isn't a desktop session's");
                    return None;
                }
                self.route_audio(frame);
                return None;
            }
            // A demoted lean session's display processes' last messages, queued before it stopped.
            Event::Encode(_) | Event::Frame(_) | Event::FrameWritten { .. }
                if self.hub.lean && self.session.display.is_none() =>
            {
                return None;
            }
            Event::Encode(FromEncode::Reply { id, json })
            | Event::Frame(FromFrame::Reply { id, json }) => {
                if let Some(reply) = self.queries.remove(&id) {
                    let _ = reply.send(Some(json));
                }
                return None;
            }
            // The writer sent salsa frame these bytes; a stopped display's are no one's.
            Event::FrameWritten { link, bytes } => {
                let crossed = self
                    .session
                    .display
                    .as_mut()
                    .filter(|d| d.id == link)
                    .and_then(|d| d.frame_queue.written(bytes));
                if let Some(queued) = crossed {
                    self.frame_backpressure(queued).await;
                }
                return None;
            }
            // salsa frame composed the frames up to `frame`: the RDP adapter acks them.
            // The VNC adapter ignores it.
            Event::Frame(FromFrame::Done {
                frame,
                width,
                height,
                changed,
                refining,
                blank,
            }) => {
                self.exact_drew(changed.iter().map(|b| b.count_ones()).sum());
                // A new size changes the rungs' pictures, and so their cost.
                let resized = self.video.surface.replace((width, height)) != Some((width, height));
                // The pictures up to the last Done's frame lack what this batch changed:
                // `salsa encode` is offered one picture a batch at most.
                if frame > self.frame_done && (resized || changed.iter().any(|b| *b != 0)) {
                    self.video.changed_after = self.frame_done;
                }
                let first = self.frame_done == 0 && frame > 0;
                self.frame_done = self.frame_done.max(frame);
                if first {
                    self.first_picture();
                }
                if resized {
                    self.update_rungs();
                }
                self.frame_composed(frame, Instant::now());
                // A restarted salsa frame's first picture.
                self.restart_composed();
                self.pace_acks().await;
                self.stills_tick().await;
                let paced = self.floor_on();
                if let Some(agent) = &self.agent {
                    let now = Instant::now();
                    // Every Done reaches the screen record, in order, before
                    // the watch (which keeps only the newest) wakes its waiters.
                    agent.screen.done(
                        &crate::settle::Done {
                            size: (width, height),
                            changed,
                            refining,
                            blank,
                        },
                        now,
                    );
                    if let Some(floor) = &mut self.floor
                        && paced
                        && agent.screen.look_closer(now)
                    {
                        // The loop's next turn asks for its frames.
                        floor.look();
                    }
                    agent.composed.send_replace(Some((frame, now)));
                }
                return None;
            }
            Event::Frame(FromFrame::Audit(sample)) => {
                self.audit_sample(sample).await;
                return None;
            }
            Event::Frame(FromFrame::Checkpoint(part)) => {
                // `salsa frame` keeps a part within a record; the adapter checks its layout.
                if self.checkpoints && part.len() <= MAX_CHECKPOINT_PART {
                    self.session
                        .send(ToAdapter::Record {
                            kind: salsa_rec::kind::CHECKPOINT,
                            payload: part,
                        })
                        .await;
                }
                return None;
            }
            Event::Frame(FromFrame::XrdpLog) => return self.xrdp_log(controller),
            Event::Frame(FromFrame::Drawn) => {
                if let Some(signin) = &mut self.signin {
                    signin.drawn(Instant::now());
                }
                return None;
            }
            Event::Frame(FromFrame::Whole { frame, lead }) => {
                // The frame a held open's stream may start at (hub_signin).
                if let Some(signin) = &mut self.signin {
                    signin.whole(frame, lead);
                }
                return None;
            }
            Event::Frame(FromFrame::Desktop) => {
                // Not xrdp's own screen: the host signed the account in (hub_signin).
                if self.signin_holds() {
                    if let Some(signin) = &mut self.signin {
                        signin.desktop();
                    }
                    self.signin_open(controller).await;
                }
                return None;
            }
            Event::Frame(FromFrame::Still(still)) => {
                self.still_made(still).await;
                return None;
            }
            Event::Frame(FromFrame::Exact {
                id, parts, left, ..
            }) => {
                self.exact_made(id, parts, left).await;
                return None;
            }
            Event::Frame(FromFrame::Direct { source, parts }) => {
                self.exact_direct(source, parts).await;
                return None;
            }
            Event::Frame(FromFrame::Greyed { inks }) => {
                self.tell_agent(AgentEvent::Greyed(inks));
                return None;
            }
            Event::Frame(FromFrame::Tiles(t)) => {
                self.frame_asked.remove(&t.id);
                if let Some(reply) = self.tile_queries.remove(&t.id) {
                    let _ = reply.send(t);
                }
                return None;
            }
            Event::Frame(FromFrame::Observation(o)) => {
                self.frame_asked.remove(&o.id);
                if let Some(reply) = self.observations.remove(&o.id) {
                    let _ = reply.send(o);
                }
                return None;
            }
            Event::Encode(m) => {
                return match self.route_video(m).await {
                    Ok(()) => None,
                    Err(detail) => {
                        self.display_failed(ProcessKind::Encode, &detail, controller)
                            .await
                    }
                };
            }
            Event::DisplayFailed {
                link,
                process,
                detail,
            } => {
                // A stopped display's failure (its last word, sent as it was stopped, or its
                // other process's) is no one's.
                if self.session.display.as_ref().map(|d| d.id) != Some(link) {
                    tracing::info!(process = process.name(), %detail, "a stopped display's failure");
                    return None;
                }
                return self.display_failed(process, &detail, controller).await;
            }
            // The account an rdp session logged in as, just before `Opened`:
            // `session.opened` names it as its `ssh_user`, whose name is historical.
            Event::Message(FromAdapter::Login { account }) => {
                if !opened {
                    self.audited.ssh_user = account;
                }
                return None;
            }
            // Where a Windows logon is; an agent's settles wait for it. The
            // watch's waiters wake, so a settle that waited only for it answers now.
            Event::Message(FromAdapter::Logon { complete }) => {
                if let Some(agent) = &self.agent {
                    agent.screen.logon(complete, Instant::now());
                    agent.composed.send_modify(|_| {});
                }
                return None;
            }
            // Which Windows session it is in, whose layout an agent's shortcuts go by.
            Event::Message(FromAdapter::Desk { logon, keyboard }) => {
                if let Some(db) = self.audited.db.clone() {
                    let target = self.audited.target.clone();
                    tokio::spawn(async move {
                        let id = keyboard.id();
                        if let Err(e) = db.run(move |s| s.record_rdp_desk(&target, logon, id)).await
                        {
                            tracing::warn!(error = %format!("{e:#}"), "keeping the Windows session's layout failed");
                        }
                    });
                }
                return None;
            }
            // Legacy RDP hosts: just before `Opened`. A lean session runs no `salsa frame`, which
            // alone draws such a host's bitmaps: it ends, saying why.
            Event::Message(FromAdapter::Legacy) => {
                if opened {
                    self.framed_only_now().await;
                    return None;
                }
                if self.hub.lean {
                    tracing::info!("a lean session's host draws without the graphics pipeline");
                    self.stop_session();
                    self.open_failed(controller, FailCode::TargetUnsupported, legacy_lean());
                    return Some(None);
                }
                tracing::info!("the host draws without the graphics pipeline: served as V");
                self.legacy = true;
                self.framed_only = true;
                return None;
            }
            Event::Message(FromAdapter::Opened) => {
                if !opened {
                    // A tls target's sign-in: held until its picture tells (hub_signin).
                    if let Some(signin) = &mut self.signin {
                        signin.hold(Instant::now());
                        return None;
                    }
                    self.adapter_opened(controller).await;
                }
                return None;
            }
            // A desktop has no channel 3: no terminal message ever goes to its viewers.
            Event::Message(FromAdapter::Diff(_) | FromAdapter::Modes(_)) if self.desktop => {
                tracing::warn!("ignoring a terminal message from a desktop session");
                return None;
            }
            // Text copied on a desktop's target: the gate decides.
            // Behind a transfer the DLP webhook is deciding, it waits.
            Event::Message(FromAdapter::Clipboard { text }) if self.desktop => {
                if self.dlp_waiting() {
                    self.dlp_defer(dlp_hub::Deferred::FromRemote(text.into()));
                } else {
                    self.clipboard_from_remote(text.into(), controller).await;
                }
                return None;
            }
            // The rich clipboard's copy, every format of it: the same gate.
            Event::Message(FromAdapter::RichClipboard { clip }) if self.desktop => {
                if self.dlp_waiting() {
                    self.dlp_defer(dlp_hub::Deferred::FromRemote(clip));
                } else {
                    self.clipboard_from_remote(clip, controller).await;
                }
                return None;
            }
            Event::Message(FromAdapter::RichClipboard { .. }) => {
                tracing::warn!("ignoring a rich clipboard from a terminal session");
                return None;
            }
            Event::Message(FromAdapter::Diff(d)) => {
                self.route(d).await;
                return None;
            }
            // The vnc adapter has asked its server again since the floor lifted.
            Event::Message(FromAdapter::CaughtUp { seq, frame }) => {
                if let Some(floor) = &mut self.floor {
                    floor.caught_up(seq, frame);
                }
                return None;
            }
            Event::Message(FromAdapter::Alive { seq }) => {
                if let Some(alive) = &self.alive {
                    alive.answered(seq);
                }
                return None;
            }
            // The adapter's answer to a forced Epoch's NewEpoch.
            Event::Message(FromAdapter::EpochAnswer { started }) => {
                self.epoch_answer(started);
                // Or a lean session's promotion's, a display
                // restart's, or a lean primary's own.
                self.promotion_epoch(started).await;
                self.restart_epoch(started);
                if started {
                    self.ask_lean_epoch().await;
                } else {
                    self.lean_epoch_refused();
                }
                return None;
            }
            Event::Message(FromAdapter::Reply { id, json }) => {
                if let Some(reply) = self.queries.remove(&id) {
                    let _ = reply.send(Some(json));
                }
                return None;
            }
            Event::Message(FromAdapter::Modes(modes)) => {
                self.modes = modes;
                self.broadcast(&modes_message(modes)).await;
                self.keep();
                return None;
            }
            // A desktop's notices go out on channel 1: to every viewer, except an
            // adapter's own clipboard refusal, which is the controller's alone and is audited
            // like the edge's.
            Event::Message(FromAdapter::Notice(n)) if self.desktop => {
                if n.kind == "recording" {
                    self.hub.frozen.send_replace(!n.allowed);
                }
                if let Some(direction) = ClipDirection::of_notice(&n.kind) {
                    self.clipboard_refused_by_adapter(direction, &n, controller)
                        .await;
                    return None;
                }
                let payload = InputMessage::Notice(swp_notice(n)).encode();
                self.broadcast_desktop(&[(INPUT, payload)]).await;
                return None;
            }
            Event::Message(FromAdapter::Notice(n)) => {
                let controller_only = n.controller_only;
                let payload = TerminalMessage::Notice(swp_notice(n)).encode();
                if controller_only {
                    self.notify(controller, ConnEvent::Message(payload)).await;
                } else {
                    self.broadcast(&payload).await;
                }
                return None;
            }
            Event::Message(FromAdapter::Clipboard { text }) => {
                // To the controller's connection only; nowhere if it isn't attached.
                let payload = TerminalMessage::Clipboard {
                    text: text.into_string(),
                }
                .encode();
                self.notify(controller, ConnEvent::Message(payload)).await;
                return None;
            }
            Event::Message(
                FromAdapter::Job { .. }
                | FromAdapter::Queued { .. }
                | FromAdapter::Fs { .. }
                | FromAdapter::Killed { .. }
                | FromAdapter::Running { .. }
                | FromAdapter::JobEnded { .. },
            ) => {
                tracing::warn!("ignoring an agent message from a terminal session");
                return None;
            }
            // The session's issuer answers these; they never reach the hub.
            Event::Message(FromAdapter::CertificateRequest { .. }) => return None,
            Event::Message(FromAdapter::History { id, answer }) => {
                if let Some(reply) = self.histories.remove(&id) {
                    let _ = reply.send(answer);
                }
                return None;
            }
            Event::Message(FromAdapter::AuthPrompt(prompt)) => {
                if opened {
                    tracing::warn!(round = prompt.round, "dropping a prompt after Opened");
                    return None;
                }
                let Some(prompt) = swp_prompt(prompt) else {
                    tracing::warn!("the adapter's prompt breaks SWP's limits; ending the session");
                    self.stop_session();
                    self.processes_failed(controller);
                    return Some(None);
                };
                // A watch session's prompts go to its first waiting joiner.
                if self.watched.as_ref().is_some_and(|w| w.job.is_some()) {
                    self.asked(prompt);
                    return None;
                }
                let attached = self.slots.get(controller).is_some_and(|s| s.conn.is_some());
                if !attached {
                    tracing::warn!(
                        round = prompt.round,
                        "dropping a prompt: the opener isn't attached"
                    );
                    return None;
                }
                let echo: String = prompt
                    .echo
                    .iter()
                    .map(|&e| if e { '1' } else { '0' })
                    .collect();
                tracing::info!(
                    round = prompt.round,
                    prompts = prompt.prompts.len(),
                    %echo,
                    "auth prompt relayed"
                );
                tracing::debug!(prompts = ?prompt.prompts, "the prompts' text");
                self.notify(controller, ConnEvent::Prompt(prompt)).await;
                return None;
            }
            Event::Message(FromAdapter::Exited { status, signal }) => {
                let reason = if status.is_some() || signal.is_some() {
                    CloseReason::Exit
                } else {
                    CloseReason::TargetClosed
                };
                Closed {
                    reason,
                    exit_status: status.map(u64::from),
                    exit_signal: signal,
                }
            }
            Event::Message(FromAdapter::Failed { code, message }) => {
                tracing::info!(code = code.as_str(), %message, "session failed");
                if !opened {
                    self.open_failed(controller, code, message);
                    return Some(None);
                }
                closed_with(match code {
                    FailCode::TargetClosed => CloseReason::TargetClosed,
                    FailCode::SignedInElsewhere => CloseReason::SignedInElsewhere,
                    FailCode::RecordingFailed => CloseReason::RecordingFailed,
                    _ => CloseReason::Error,
                })
            }
            Event::Broken(reason) => {
                tracing::error!(%reason, "the adapter's IPC broke; killing it");
                self.session.kill();
                if !opened {
                    self.processes_failed(controller);
                    return Some(None);
                }
                closed_with(CloseReason::AdapterFailed)
            }
            Event::Exited(status) => {
                tracing::warn!(?status, "the adapter exited unexpectedly");
                if !opened {
                    self.processes_failed(controller);
                    return Some(None);
                }
                closed_with(CloseReason::AdapterFailed)
            }
        };
        Some(Some(end))
    }

    /// A joiner's viewer slot, `viewer_id` at `generation`, bound to `key`, served what its `Join`
    /// `asked` for ([`served_attach`]): what a `Join` makes once the session is open. A watcher
    /// hears the lease first, then the latest `Modes`.
    async fn add_viewer(
        &mut self,
        viewer_id: String,
        generation: u64,
        key: String,
        link: Link,
        asked: Egress,
    ) {
        // A watcher hears the lease first.
        let mut lease_sent = None;
        if let Some(w) = &self.watched {
            let view = w.lease.view();
            let _ = link.events.send(ConnEvent::Lease {
                state: view.state,
                role: Role::Viewer,
                asked: view.asked.clone(),
            });
            lease_sent = Some((view.state, Role::Viewer, view.asked));
            // Then the agent's marks, when there are any.
            if let Some(m) = w.lease.marks.message().filter(|m| !m.ids.is_empty()) {
                let _ = link.events.send(ConnEvent::Marks(Box::new(m)));
            }
        } else if let Some(m) = self.hub.marks.message().filter(|m| !m.ids.is_empty()) {
            // A person's own session's marks.
            let _ = link.events.send(ConnEvent::Marks(Box::new(m)));
        }
        // The latest Modes, before any diff. A desktop viewer waits for the refresh's Epoch
        // instead.
        if !self.desktop {
            let _ = link
                .events
                .send(ConnEvent::Message(modes_message(self.modes)));
        }
        let number = self.number();
        // A live view draws V or stills, never rects.
        let stills = self.hub.rdp || link.live;
        let egress = viewable(served_attach(asked), link.video, self.video_codec(), stills);
        let mut slot = Slot::new(
            Role::Viewer,
            key,
            (generation, link),
            self.desktop,
            egress,
            number,
        );
        // A watcher of an agent's rdp desktop who takes it over returns to passthrough if it
        // asked for it.
        slot.asked = asked;
        // A live view that joins while a person holds the lease is held from the start.
        slot.held = slot.live && self.keeps_live_views();
        slot.lease_sent = lease_sent;
        let v = self.desktop && slot.v();
        let pictured = self.desktop && slot.pictured();
        self.slots.insert(viewer_id.clone(), slot);
        self.update_linger();
        self.update_hold_down();
        // Who is attached, before any picture.
        self.announce_watchers(Some(&viewer_id));
        if pictured {
            // Only rects viewers need the adapter's refresh.
            self.pictured_attached(&viewer_id, v).await;
        } else {
            // A rects viewer's refresh `Epoch` follows the lossless SetEncodings (Tight's JPEG).
            self.tell_jpeg().await;
            self.session.send(ToAdapter::AddViewer { viewer_id }).await;
        }
    }

    /// The adapter's `Opened`: an agent's session hears it; a person's is audited, joins the
    /// registry (a watch session answers its open instead) and its opener hears it.
    async fn adapter_opened(&mut self, controller: &str) {
        self.session.opened = true;
        if self.agent.is_some() {
            tracing::info!("agent desktop session open");
            // Its lease holder's return to passthrough.
            self.epochs = crate::epochs::Epochs::new(Instant::now(), self.epochs_mode);
            let account = self.audited.ssh_user.clone();
            self.tell_agent(AgentEvent::Opened { account });
            return;
        }
        self.opened_at = Instant::now();
        self.epochs = crate::epochs::Epochs::new(self.opened_at, self.epochs_mode);
        let id = self.session.id.clone();
        tracing::info!("session open");
        let a = &self.audited;
        let owner = self.hub.owner();
        let kind = if self.desktop { "desktop" } else { "terminal" };
        a.audit.opened(
            &id,
            owner,
            kind,
            &a.target,
            &a.ssh_user,
            None,
            self.hub.embed_user(),
        );
        // A watch session isn't in the registry: its watchers join it by its job's watch id. It
        // lingers until its first watcher attaches; the joiners that waited for its
        // login are its first.
        if let Some(opening) = self.opening.take() {
            let _ = opening.send(WatchOpen::Opened);
            self.update_linger();
            return;
        }
        if self.asking.is_some() {
            self.logged_in().await;
            self.update_linger();
            return;
        }
        self.registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.clone(), self.hub.clone());
        self.notify(controller, ConnEvent::Opened).await;
        // A legacy host's opener is served V from the start (Legacy RDP hosts).
        if self.framed_only
            && let Some(id) = self.primary_id()
        {
            self.continue_over_v(&id).await;
        }
        // The live sessions' list names the opener from the start (Live sessions and the audit log).
        self.announce_watchers(None);
    }

    /// RemoteFX inside GFX (RemoteFX and NSCodec): an open rdp session's host is about to send what
    /// only `salsa frame` draws. A full session's passthrough opener continues over V before it,
    /// and stays there; a lean session, which runs no `salsa frame`, ends: its picture is lost.
    async fn framed_only_now(&mut self) {
        if self.framed_only {
            return;
        }
        self.framed_only = true;
        if self.hub.lean {
            tracing::info!("a lean session's host sends RemoteFX, which only salsa frame draws");
            self.end_with(Some(closed_with(CloseReason::DisplayLost)), None);
            return;
        }
        tracing::info!("the host sends RemoteFX inside the graphics pipeline: served as V");
        if let Some(id) = self.primary_id() {
            self.continue_over_v(&id).await;
        }
        // An edge that takes the session after a restart serves it as V too.
        self.keep();
    }

    /// The open failed: the adapter's own failure, or a process that failed (`internal`). The
    /// controller's connection hears the code, and for a certificate the target presented, its
    /// SHA-256 (`open_failed_message`); an agent's session, the code and `message`.
    fn open_failed(&mut self, controller: &str, code: FailCode, message: String) {
        // Its place in the frame budget is free before the opener hears.
        self.budget = None;
        if let Some(opening) = self.opening.take() {
            let _ = opening.send(WatchOpen::Failed(code.as_str().into()));
        }
        let said = open_failed_message(code, &message);
        self.login_failed(code.as_str(), said.as_deref());
        self.tell_agent(AgentEvent::OpenFailed(code, message));
        if let Some((_, link)) = self.slots.get(controller).and_then(|s| s.conn.as_ref()) {
            let _ = link
                .events
                .send(ConnEvent::OpenFailed(code.as_str().into(), said));
        }
        self.slots.clear();
    }

    /// The open failed because one of the session's processes did.
    fn processes_failed(&mut self, controller: &str) {
        self.open_failed(
            controller,
            FailCode::Internal,
            "the session's processes failed (internal)".into(),
        );
    }

    /// Tells an agent's session `event`: its first word on an open's outcome is the one it acts
    /// on.
    fn tell_agent(&self, event: AgentEvent) {
        if let Some(agent) = &self.agent {
            let _ = agent.events.send(event);
        }
    }

    async fn on_cmd(&mut self, cmd: Cmd, controller: &str) -> Option<Option<Closed>> {
        match cmd {
            Cmd::Observe { mut request, reply } => {
                if self.session.display.is_some() || self.restart.going() {
                    request.id = self.next_query;
                    self.next_query += 1;
                    self.observations.insert(request.id, reply);
                    self.ask_frame(request.id, ToFrame::Observe(request));
                }
            }
            Cmd::Thumbnail { reply } => self.thumbnail(reply).await,
            Cmd::Tiles {
                typing,
                find,
                reply,
            } => {
                if self.session.display.is_some() || self.restart.going() {
                    let id = self.next_query;
                    self.next_query += 1;
                    self.tile_queries.insert(id, reply);
                    self.ask_frame(id, ToFrame::Tiles { id, typing, find });
                }
            }
            #[cfg(test)]
            Cmd::WatchLevel(level) => self.set_watch_level(level).await,
            #[cfg(test)]
            Cmd::Kept(reply) => {
                let _ = reply.send(self.kept.clone());
            }
            Cmd::Record { kind, payload } => {
                self.session.send(ToAdapter::Record { kind, payload }).await;
            }
            Cmd::End(reason) => {
                tracing::info!(reason = reason.as_str(), "the server ended the session");
                self.stop_session();
                return Some(Some(closed_with(reason)));
            }
            Cmd::Stop => {
                self.stop_session();
                // A tty job's watch session ends with the agent's: its watchers hear
                // `client_closed`.
                if self.watched.is_some() && self.agent.is_none() {
                    return Some(Some(closed_with(CloseReason::ClientClosed)));
                }
                // A person's session the server's shutdown stopped ([`stop_people`]).
                self.end_audit = Some("shutdown");
                return Some(None);
            }
            Cmd::Join {
                key,
                link,
                egress,
                reply,
            } => {
                // A lean session's joiner promotes it, or is refused.
                if self.hub.lean
                    && let Err(refused) = self.promote_for_join()
                {
                    let _ = reply.send(Err(refused));
                    return None;
                }
                let viewer_id = viewer_id();
                self.generation += 1;
                // A watch session whose login asks a person: the joiner waits for it, and the
                // first one answers.
                let waits = self.asking.is_some();
                let attach = Attach {
                    viewer_id: viewer_id.clone(),
                    role: Role::Viewer,
                    generation: self.generation,
                    channel: main_channel(self.desktop),
                    waits,
                };
                if reply.send(Ok(attach)).is_ok() {
                    let generation = self.generation;
                    if waits {
                        self.wait_for_login(viewer_id, generation, key, link, egress);
                    } else {
                        tracing::info!(viewer = %viewer_id, live = link.live, "a viewer joined");
                        self.add_viewer(viewer_id, generation, key, link, egress)
                            .await;
                    }
                }
            }
            Cmd::HasSlot { viewer_id, reply } => {
                let _ = reply.send(self.slots.get(&viewer_id).is_some_and(|s| !s.live));
            }
            Cmd::Resume {
                viewer_id,
                key,
                last_seq,
                egress,
                display_seq,
                link,
                reply,
            } => {
                // A slot bound to another key is as if it didn't exist; so is a live view's, which
                // has no resume.
                let lean_epochs = self.lean_epochs();
                let slot = self.slots.get_mut(&viewer_id);
                let Some(slot) = slot.filter(|s| s.key == key && !s.live) else {
                    let _ = reply.send(Err("unknown_viewer"));
                    return None;
                };
                // The passthrough primary continues its stream within the replay bound; or else
                // a full session serves it V, and a lean one starts its stream again at an Epoch
                // where its host makes one, and refuses it where it doesn't.
                if let Some(primary) = &slot.primary {
                    let continues = egress == Egress::Passthrough
                        && display_seq.is_some_and(|n| primary.can_continue(n));
                    if continues {
                        self.resume_primary(viewer_id, display_seq, link, reply)
                            .await;
                        return None;
                    }
                    if self.hub.lean {
                        if egress == Egress::Passthrough && lean_epochs {
                            self.resume_primary(viewer_id, None, link, reply).await;
                        } else {
                            let _ = reply.send(Err("lean_session"));
                        }
                        return None;
                    }
                }
                // What it asked for decides whether an opener on V returns.
                slot.asked = egress;
                let codec = self.video.codec.unwrap_or(ENCODERS[0]);
                let egress = viewable(served_attach(egress), link.video, codec, self.hub.rdp);
                self.generation += 1;
                // A watcher's role follows the lease.
                let role = match &self.watched {
                    Some(w) => w.lease.role_of(&viewer_id),
                    None => slot.role,
                };
                let attach = Attach {
                    viewer_id: viewer_id.clone(),
                    role,
                    generation: self.generation,
                    channel: main_channel(self.desktop),
                    waits: false,
                };
                if reply.send(Ok((attach, None))).is_ok() {
                    if let Some(w) = &mut self.watched {
                        slot.lease_sent = Some(w.resumed(&viewer_id, role, &link));
                    } else if let Some(m) = self.hub.marks.message() {
                        // A person's own session's marks, none too.
                        let _ = link.events.send(ConnEvent::Marks(Box::new(m)));
                    }
                    // The latest Modes, before any diff; a desktop viewer waits for its stream's
                    // start: an Epoch over rects, a key frame over V.
                    let desktop = self.desktop;
                    let was_passthrough = slot.passthrough();
                    slot.attached(desktop, egress);
                    let v = desktop && slot.v();
                    let pictured = desktop && slot.pictured();
                    if !desktop {
                        let _ = link
                            .events
                            .send(ConnEvent::Message(modes_message(self.modes)));
                    }
                    if let Some((_, old)) = slot.conn.replace((self.generation, link)) {
                        let _ = old.events.send(ConnEvent::Superseded);
                    }
                    tracing::info!(viewer = %viewer_id, last_seq, "a viewer resumed");
                    // A superseded connection's Follow along goes with it.
                    self.update_follow();
                    self.update_linger();
                    self.update_hold_down();
                    // Who is attached, before any picture.
                    self.announce_watchers(Some(&viewer_id));
                    // The passthrough slot resumed over V: in full, the acks fall back to salsa
                    // frame alone at once, as at a detach. The superseded
                    // connection's own Detach is stale, and never reaches `detach`.
                    if was_passthrough {
                        self.pace_acks().await;
                    }
                    if pictured {
                        self.pictured_attached(&viewer_id, v).await;
                    } else {
                        self.tell_jpeg().await;
                        self.session
                            .send(ToAdapter::Resume {
                                viewer_id,
                                last_seq,
                            })
                            .await;
                    }
                }
            }
            Cmd::Detach {
                viewer_id,
                generation,
            } => {
                // A joiner waiting for the login.
                if let Some(end) = self.waiter_left(&viewer_id, generation, false) {
                    return end.then_some(None);
                }
                if self.attached_as(&viewer_id, generation) {
                    // The opener went away while the session opens: no one else can answer
                    // its prompts, so it ends.
                    if !self.session.opened {
                        tracing::info!(
                            "the opener's connection dropped while opening; ending the session"
                        );
                        self.stop_session();
                        return Some(None);
                    }
                    tracing::info!(viewer = %viewer_id, "a viewer's connection dropped");
                    self.detach(&viewer_id).await;
                }
            }
            Cmd::Presented {
                viewer_id,
                generation,
                frame,
            } => self.presented(&viewer_id, generation, frame).await,
            Cmd::Received {
                viewer_id,
                generation,
                frame,
                held,
            } => self.received(&viewer_id, generation, frame, held).await,
            Cmd::Visibility {
                viewer_id,
                generation,
                state,
            } => self.visibility(&viewer_id, generation, state).await,
            Cmd::Lost {
                viewer_id,
                generation,
            } => self.lost(&viewer_id, generation).await,
            Cmd::VideoReceived {
                viewer_id,
                generation,
                frame,
                at_us,
            } => self.video_received(&viewer_id, generation, frame, at_us),
            Cmd::VideoLate {
                viewer_id,
                generation,
                frame,
                ms,
            } => self.video_late(&viewer_id, generation, frame, ms),
            Cmd::Close {
                viewer_id,
                generation,
            } => {
                if let Some(end) = self.waiter_left(&viewer_id, generation, true) {
                    return end.then_some(None);
                }
                if !self.attached_as(&viewer_id, generation) {
                    return None;
                }
                let closed = closed_with(CloseReason::ClientClosed);
                if self.slots[&viewer_id].role == Role::Controller {
                    tracing::info!("the controller closed the session");
                    self.stop_session();
                    return Some(Some(closed));
                }
                tracing::info!(viewer = %viewer_id, "a viewer closed");
                if let Some(Slot {
                    conn: Some((_, link)),
                    ..
                }) = self.remove_slot(viewer_id).await
                {
                    let _ = link.events.send(ConnEvent::Closed(closed));
                }
            }
            // The controller's clipboard text: the gate decides before the adapter hears of it.
            // It keeps its place among the controller's keys. On an
            // agent's desktop, the lease holder's alone.
            // Behind a transfer the DLP webhook is deciding, it waits.
            Cmd::Clipboard { viewer_id, clip } if self.dlp_waiting() => {
                self.dlp_defer(dlp_hub::Deferred::ToRemote { viewer_id, clip });
            }
            Cmd::Clipboard { viewer_id, clip } => {
                self.clipboard_to_remote(&viewer_id, clip, controller).await;
            }
            Cmd::HolderLeft => self.clear_holders_text(false).await,
            Cmd::Connected { fresh } => self.clear_holders_text(fresh).await,
            Cmd::Input(message) => {
                // The prompt out is answered: a waiting joiner after its answerer gets no copy.
                if let (ToAdapter::AuthAnswer { .. }, Some(asking)) = (&*message, &mut self.asking)
                {
                    asking.answered();
                }
                self.input(*message, None).await;
            }
            // A viewer's keys wait behind a paste the DLP webhook is deciding, or one waiting its
            // turn, and not behind a copy.
            Cmd::Viewer { viewer_id, message } if self.dlp_input_waits() => {
                self.dlp_defer(dlp_hub::Deferred::Input { viewer_id, message });
            }
            Cmd::Viewer { viewer_id, message } => self.viewer_input(viewer_id, *message).await,
            Cmd::Watched(lease, grace, tracked) => {
                self.watched = Some(Watched::new(lease, None, grace));
                self.tracked = tracked;
            }
            Cmd::LeaseChanged => self.lease_changed().await,
            Cmd::MarksChanged => self.marks_changed().await,
            Cmd::Act(act) => self.send_act(*act).await,
            Cmd::Follow {
                viewer_id,
                generation,
                on,
            } => {
                if self.agent.is_some() && self.attached_as(&viewer_id, generation) {
                    if let Some(slot) = self.slots.get_mut(&viewer_id) {
                        slot.follow = on;
                    }
                    self.update_follow();
                }
            }
            Cmd::Attached { reply } => {
                let _ = reply.send(self.slots.values().any(|s| s.conn.is_some()));
            }
            Cmd::Observed { reply } => {
                let _ = reply.send(self.slots.values().any(|s| {
                    s.conn.is_some()
                        && !s.live
                        && s.embed.is_none()
                        && !s.unlisted
                        && s.visibility == Visibility::Visible
                }));
            }
            Cmd::Watching { viewer, reply } => {
                let slot = self.slots.get(&viewer).filter(|s| s.conn.is_some());
                let watcher = match (slot, &self.watched) {
                    (Some(slot), Some(w)) => Some(Watcher {
                        job: w.job.clone(),
                        live: slot.live,
                        embed: slot.embed.clone(),
                    }),
                    _ => None,
                };
                let _ = reply.send(watcher);
            }
            Cmd::Ack {
                viewer_id,
                generation,
                seq,
            } => {
                if self.attached_as(&viewer_id, generation) {
                    self.session.send(ToAdapter::Ack { viewer_id, seq }).await;
                }
            }
            Cmd::Drained { viewer_id, queued } => self.crossed(viewer_id, queued).await,
            Cmd::Query { query, reply } => {
                if matches!(query, Query::Stats)
                    && (self.session.display.is_some() || self.hub.lean || self.restart.going())
                {
                    self.desktop_stats(reply).await;
                } else {
                    let id = self.register(reply);
                    self.session.send(ToAdapter::Query { id, query }).await;
                }
            }
            Cmd::Probe { probe, reply } => {
                let id = self.register(reply);
                tracing::info!(op = probe.op(), "the dev probe");
                self.session.send(ToAdapter::Probe { id, probe }).await;
            }
            Cmd::History { message, reply } => {
                if let (ToAdapter::HistoryData { id, .. }, Some(reply)) = (&*message, reply) {
                    self.histories.insert(*id, reply);
                }
                self.session.send(*message).await;
            }
        }
        None
    }

    /// Whose a desktop's clipboard is: the controller's slot, its audit entries the session
    /// owner's; on an agent's desktop, the lease holder's slot, its entries the person who took
    /// it over, and no one's while no person holds the lease.
    /// A tty job's watch session has no desktop clipboard.
    fn clip_person(&self, controller: &str) -> Option<(String, String)> {
        match &self.watched {
            None => Some((controller.to_owned(), self.hub.owner().to_owned())),
            Some(w) if w.job.is_none() => w.lease.holder(),
            Some(_) => None,
        }
    }

    /// The clipboard text of slot `viewer_id`, on its way to the target: forwarded to the
    /// adapter if the gate allows it, and refused with a notice otherwise. Either way it is
    /// audited. On an agent's desktop only the lease holder's is decided, checked as it arrives
    /// (a text in flight when the lease moved is dropped, as its keys are), and a holder's that
    /// reached the target is cleared from it when they leave the lease ([`Self::clear_holders_text`]).
    async fn clipboard_to_remote(&mut self, viewer_id: &str, mut clip: RichClip, controller: &str) {
        let Some((slot, actor)) = self.clip_person(controller) else {
            tracing::debug!("dropping a watcher's clipboard text: no one holds the lease");
            return;
        };
        if let Some(w) = self.watched.as_ref() {
            if slot != viewer_id {
                tracing::debug!("dropping a watcher's clipboard text: not the holder's");
                return;
            }
            // The holder is active: their lease doesn't time out yet.
            w.lease.touch();
        }
        let Some(gate) = self.clipboard.as_mut() else {
            tracing::warn!("ignoring clipboard text in a session that isn't a desktop's");
            return;
        };
        let verdict = gate.decide_rich(ClipDirection::ToRemote, &mut clip, Instant::now());
        // What the gate let through, the DLP webhook decides first.
        if verdict.forward
            && let Some(dlp) = gate.dlp().cloned()
        {
            self.dlp_ask(dlp, ClipDirection::ToRemote, clip, verdict, slot, actor);
            return;
        }
        self.clipboard_send(clip, verdict, &slot, &actor).await;
    }

    /// The gate's `verdict` of `clip`, going to the target from slot `slot`, carried out: its
    /// audit entries and its notice, and the text sent to the adapter if it goes on.
    async fn clipboard_send(&mut self, clip: RichClip, verdict: Verdict, slot: &str, actor: &str) {
        if self
            .clipboard_decided(ClipDirection::ToRemote, clip.len(), verdict, slot, actor)
            .await
        {
            if let Some(w) = self.watched.as_ref() {
                w.lease.clip();
            }
            // Text alone goes as a `Clipboard`, which every adapter takes.
            let message = match clip {
                RichClip {
                    text: Some(text),
                    html: None,
                    png: None,
                } => ToAdapter::Clipboard { text },
                clip => ToAdapter::RichClipboard { clip },
            };
            self.session.send(message).await;
        }
    }

    /// Text copied on the target: to the controller's connection (an agent desktop's lease
    /// holder's), and to no other viewer, if the gate allows it. With no such connection
    /// attached it is dropped, and neither forwarded nor audited. A controller whose connection
    /// isn't keeping up gets no more text to hold: that is refused as `rate`.
    async fn clipboard_from_remote(&mut self, mut clip: RichClip, controller: &str) {
        let Some((slot, actor)) = self.clip_person(controller) else {
            tracing::debug!(
                bytes = clip.len(),
                "dropping the target's text: no person holds the lease"
            );
            return;
        };
        let Some((_, link)) = self.slots.get(&slot).and_then(|s| s.conn.as_ref()) else {
            tracing::debug!(
                bytes = clip.len(),
                "dropping the target's text: no controller"
            );
            return;
        };
        let congested = link.queued.get() >= VIEWER_BACKPRESSURE_BYTES;
        let Some(gate) = self.clipboard.as_mut() else {
            return;
        };
        let now = Instant::now();
        let verdict = if congested {
            gate.refuse_rich(ClipDirection::FromRemote, ClipReason::Rate, &clip, now)
        } else {
            gate.decide_rich(ClipDirection::FromRemote, &mut clip, now)
        };
        // What the gate let through, the DLP webhook decides first.
        if verdict.forward
            && let Some(dlp) = gate.dlp().cloned()
        {
            self.dlp_ask(dlp, ClipDirection::FromRemote, clip, verdict, slot, actor);
            return;
        }
        self.clipboard_deliver(clip, verdict, &slot, &actor).await;
    }

    /// The gate's `verdict` of the target's `clip` carried out: its audit entries and its
    /// notice, and the copy queued for slot `slot`'s connection if it goes on (and is still
    /// attached).
    async fn clipboard_deliver(
        &mut self,
        clip: RichClip,
        verdict: Verdict,
        slot: &str,
        actor: &str,
    ) {
        if !self.slots.get(slot).is_some_and(|s| s.conn.is_some()) {
            tracing::debug!(
                bytes = clip.len(),
                "dropping the target's text: no controller"
            );
            return;
        }
        if self
            .clipboard_decided(ClipDirection::FromRemote, clip.len(), verdict, slot, actor)
            .await
        {
            // Text alone is a `Text`; a format beyond it makes a `Rich`.
            let payload = zeroize::Zeroizing::new(match &clip {
                RichClip {
                    text: Some(text),
                    html: None,
                    png: None,
                } => encode_text(text.as_str()),
                clip => encode_rich(
                    clip.text.as_ref().map(ClipText::as_str),
                    clip.html.as_ref().map(ClipText::as_str),
                    clip.png.as_ref().map(salsa_ipc::ClipBytes::as_slice),
                ),
            });
            let len = payload.len() as u64;
            self.enqueue(slot, len, ConnEvent::Clipboard(payload)).await;
        }
    }

    /// An adapter's own refusal, as its notice says: passed to the controller (an agent
    /// desktop's lease holder) and audited like the edge's, with no byte count. Nothing with no
    /// such connection attached, or of a reason the protocol doesn't have.
    async fn clipboard_refused_by_adapter(
        &mut self,
        direction: ClipDirection,
        notice: &salsa_ipc::Notice,
        controller: &str,
    ) {
        let detail = notice.detail.as_deref().and_then(ClipReason::parse_detail);
        let (Some((reason, format)), false) = (detail, notice.allowed) else {
            tracing::warn!(kind = %notice.kind, "ignoring a clipboard notice the adapter may not send");
            return;
        };
        let Some((slot, actor)) = self.clip_person(controller) else {
            return;
        };
        if !self.slots.get(&slot).is_some_and(|s| s.conn.is_some()) {
            return;
        }
        let Some(gate) = self.clipboard.as_mut() else {
            return;
        };
        let verdict = gate.adapter_refused(
            direction,
            reason,
            format,
            notice.count.max(1),
            Instant::now(),
        );
        self.clipboard_decided(direction, 0, verdict, &slot, &actor)
            .await;
    }

    /// Writes a clipboard decision's audit entry, its actor `actor`, and sends its notice, to
    /// slot `to` alone. The log line has the size and never the text. Whether the text goes on.
    async fn clipboard_decided(
        &mut self,
        direction: ClipDirection,
        bytes: usize,
        verdict: Verdict,
        to: &str,
        actor: &str,
    ) -> bool {
        tracing::debug!(
            direction = direction.as_str(),
            bytes,
            forwarded = verdict.forward,
            reason = verdict.notice.map(|n| n.reason.as_str()),
            "clipboard transfer decided"
        );
        for event in verdict.audit.into_iter().chain(verdict.left_out) {
            self.audited.audit.append(actor, &self.session.id, event);
        }
        if let Some(blocked) = verdict.notice {
            let payload = InputMessage::Notice(terminal::Notice {
                kind: blocked.direction.notice_kind().to_owned(),
                action: NoticeAction::Blocked,
                count: blocked.count,
                detail: Some(blocked.detail()),
            })
            .encode();
            self.send_desktop(to, vec![(INPUT, payload)]).await;
        }
        verdict.forward
    }

    /// The lease's holder left it, or the desktop (re)connected ([`Cmd::Connected`]): an agent
    /// desktop's target whose clipboard holds a holder's text (and at a `fresh` open, any text,
    /// if its policy lets text reach it) has it cleared (an empty text), before the agent's next
    /// act, so that neither the agent nor the next person pastes it. Not a transfer: not
    /// audited, and no gate.
    async fn clear_holders_text(&mut self, fresh: bool) {
        let Some(w) = self.watched.as_ref().filter(|w| w.job.is_none()) else {
            return;
        };
        let clipped = w.lease.clipped();
        let fresh = fresh && self.clipboard.as_ref().is_some_and(Gate::to_remote);
        if !clipped && !fresh {
            return;
        }
        tracing::debug!("clearing a holder's text from the target's clipboard");
        self.session.send(clear_text()).await;
    }

    /// Stops the session's processes. An agent's desktop whose target holds a holder's text is
    /// cleared of it first, the empty text queued ahead of the adapter's `Shutdown` (the run
    /// stopped, the server shutting down, the session suspended or ended while a person holds
    /// it), and the hub's end waits for it to be written ([`CLEAR_WRITTEN`]).
    fn stop_session(&mut self) {
        if let Some(w) = self.watched.as_ref().filter(|w| w.job.is_none())
            && w.lease.clipped()
        {
            if self.session.try_send(clear_text()) {
                tracing::debug!("clearing the holder's text from the target before the end");
                self.cleared_at_end = true;
            } else {
                // The adapter is stuck: a resume's hub clears it.
                w.lease.clip();
            }
        }
        self.session.stop();
    }

    /// Input for the adapter, viewer `by`'s own or an agent's (`None`); a desktop's pointer moves
    /// its position for the other viewers.
    async fn input(&mut self, message: ToAdapter, by: Option<&str>) {
        if self.desktop
            && let ToAdapter::Pointer(p) = &message
        {
            self.pace.moved((p.x, p.y), by);
            self.exact_pressed(p.buttons != 0);
        }
        // A key or pointer event from any viewer: no idle moment for a forced Epoch.
        if matches!(
            message,
            ToAdapter::Pointer(_) | ToAdapter::KeySym { .. } | ToAdapter::Scancode { .. }
        ) {
            let now = Instant::now();
            self.epochs.input(now);
            // `salsa encode` paces the native rung's text nobody is typing at, and sends every
            // picture while there is input.
            if let Some(display) = self.session.display.as_ref()
                && self
                    .encode_input
                    .is_none_or(|t| now >= t + ENCODE_INPUT_EVERY)
            {
                self.encode_input = Some(now);
                display.encode(ToEncode::Input);
            }
        }
        self.session.send(message).await;
    }

    /// A connection's input. A watched session's hub forwards only the lease holder's, checked
    /// now (input in flight when the lease moved is dropped), never `Appearance`, and counts its
    /// presses. The holder's `Resize` resizes a watched tty job's
    /// terminal: the agent's session resizes the job on the target, and this session's own
    /// terminal follows (watching in depth); a watched desktop takes none.
    async fn viewer_input(&mut self, viewer_id: String, message: ToAdapter) {
        // A person's desktop follows its controller's page; an agent's
        // keeps the size its observations use, even for the lease holder.
        if matches!(message, ToAdapter::DesktopResize { .. })
            && (self.agent.is_some() || !self.desktop)
        {
            tracing::debug!("dropping a Resize: not a person's desktop");
            return;
        }
        let Some(w) = self.watched.as_mut() else {
            self.input(message, Some(&viewer_id)).await;
            return;
        };
        if !w.lease.holds(&viewer_id) || matches!(message, ToAdapter::Appearance(_)) {
            return;
        }
        if let ToAdapter::Resize { cols, rows } = message {
            let Some(job) = w.job.as_deref() else {
                return;
            };
            w.lease.touch();
            w.lease.resize_job(job, salsa_ipc::TtySize { cols, rows });
            self.input(message, Some(&viewer_id)).await;
            return;
        }
        use crate::lease::Press;
        use salsa_ipc::{KeyAction, MouseAction};
        // The holder is active: their lease doesn't time out yet (watching in depth).
        w.lease.touch();
        if w.held_by.as_deref() != Some(viewer_id.as_str()) {
            w.held_by = Some(viewer_id.clone());
            w.keys.clear();
            w.buttons = 0;
        }
        match &message {
            ToAdapter::KeySym { down: true, .. } | ToAdapter::Scancode { down: true, .. } => {
                w.lease.count(Press::Key);
                w.keys.push(message.clone());
            }
            ToAdapter::KeySym { down: false, .. } | ToAdapter::Scancode { down: false, .. } => {
                if let Some(i) = w
                    .keys
                    .iter()
                    .rposition(|k| key_up(k).as_ref() == Some(&message))
                {
                    w.keys.remove(i);
                }
            }
            ToAdapter::Pointer(p) => {
                for _ in 0..(p.buttons & !w.buttons).count_ones() {
                    w.lease.count(Press::Pointer);
                }
                w.buttons = p.buttons;
            }
            ToAdapter::Key(k) if matches!(k.action, KeyAction::Press | KeyAction::Repeat) => {
                w.lease.count(Press::Key);
            }
            ToAdapter::Mouse(m) if m.action == MouseAction::Press => {
                w.lease.count(Press::Pointer);
            }
            ToAdapter::Paste { .. } => w.lease.count(Press::Paste),
            _ => {}
        }
        self.input(message, Some(&viewer_id)).await;
    }

    /// The agent's marks changed, or a guide's on a person's own
    /// session: every attached slot hears them, live views too.
    async fn marks_changed(&mut self) {
        let m = match &self.watched {
            Some(w) => w.lease.marks.message(),
            None => self.hub.marks.message(),
        };
        let Some(m) = m else {
            return;
        };
        for id in self.attached_ids() {
            self.notify(&id, ConnEvent::Marks(Box::new(m.clone())))
                .await;
        }
    }

    /// The lease changed: a holder that lost it has its keys and scancodes released,
    /// newest first, and a held button let go; then each attached watcher hears the lease and its
    /// role.
    async fn lease_changed(&mut self) {
        let Some(w) = self.watched.as_mut() else {
            return;
        };
        let view = w.lease.view();
        if w.away
            .as_ref()
            .is_some_and(|(id, _)| view.holder.as_deref() != Some(id.as_str()))
        {
            w.away = None;
        }
        if let Some(was) = w.held_by.clone()
            && view.holder.as_deref() != Some(was.as_str())
        {
            w.held_by = None;
            let keys = std::mem::take(&mut w.keys);
            let buttons = std::mem::take(&mut w.buttons);
            for key in keys.into_iter().rev() {
                self.session.send(key_up(&key).unwrap_or(key)).await;
            }
            if buttons != 0 {
                let (x, y) = self.pace.last().unwrap_or((0, 0));
                self.session
                    .send(ToAdapter::Pointer(salsa_ipc::PointerInput {
                        x,
                        y,
                        buttons: 0,
                        wheel: None,
                        relative: None,
                    }))
                    .await;
            }
        }
        let Some(w) = self.watched.as_mut() else {
            return;
        };
        // A tty job's watch session: its engine acknowledges the holder's numbered input, for
        // the holder's typeahead (watching in depth).
        if w.job.is_some() {
            self.session
                .send(ToAdapter::Holder {
                    viewer_id: view.holder.clone(),
                })
                .await;
        }
        let lease = w.lease.clone();
        // Live views are held while a person holds the lease, before any Lease says so: nothing
        // on channels 4, 16 and 17 reaches them from here on. By the
        // lease's own state, as `keeps_live_views` reads it.
        let (person, returns) = lease.hold();
        // A person handed back, or lost the lease: from here on a live view gets no still made
        // before now and no picture older than the newest there is now, whether it was held
        // or joins later.
        let returned = returns != w.returns;
        if returned {
            w.returns = returns;
            self.video.live_floor = Some(video::LiveFloor {
                asked: self.video.stills.asked(),
                still: self.frame_done,
                source: self.video.changed_after,
            });
        }
        // A return releases every live view, marked held or not: a take-over and hand-back
        // may both have come before this turn, with no send between them to mark the slot, and
        // it starts again all the same, on nothing from before the floor.
        let mut released = Vec::new();
        for (id, slot) in &mut self.slots {
            if slot.live && (slot.held != person || returned) {
                slot.held = person;
                if !person && slot.conn.is_some() {
                    released.push(id.clone());
                }
            }
        }
        for id in self.attached_ids() {
            let slot = self.slots.get_mut(&id).expect("attached");
            let role = if slot.live {
                Role::Viewer
            } else {
                lease.role_of(&id)
            };
            // A Lease goes only when one of its values changed for this slot.
            let sent = Some((view.state, role, view.asked.clone()));
            if slot.lease_sent == sent {
                continue;
            }
            slot.lease_sent = sent;
            self.notify(
                &id,
                ConnEvent::Lease {
                    state: view.state,
                    role,
                    asked: view.asked.clone(),
                },
            )
            .await;
        }
        // The one whose own input put the pointer where it is, and who controls no longer, draws
        // the session's pointer from here: it is told where, as it wasn't while it moved it.
        if let Some(id) = self.pace.mover().map(str::to_owned)
            && lease.role_of(&id) != Role::Controller
        {
            self.pace.told();
            if self.slots.get(&id).is_some_and(|s| s.conn.is_some()) {
                self.send_position_to(&id).await;
            }
        }
        // A role changed: the list changed.
        self.announce_watchers(None);
        self.hand_over(view.holder.as_deref()).await;
        if self.desktop {
            // A held slot is away for the rungs and the budget; one released starts again as at
            // a return from away: the cursor, a still, then its rung's key frame.
            for id in released {
                let v = self.slots.get(&id).is_some_and(Slot::v);
                tracing::info!(viewer = %id, "a held live view returns");
                self.pictured_attached(&id, v).await;
            }
            self.update_rungs();
            self.stills_tick().await;
        }
    }

    /// Whether the agent's live views are kept from the desktop now: a
    /// person holds the lease, or has handed it back and [`Self::lease_changed`] hasn't yet set
    /// the floor for what they may see. It reads the lease's own state, not the view an op
    /// publishes last: a take-over is in force, and its holder's input taken, from before the act
    /// in progress has stopped.
    fn keeps_live_views(&self) -> bool {
        self.watched.as_ref().is_some_and(|w| {
            let (person, returns) = w.lease.hold();
            person || returns != w.returns
        })
    }

    /// Sends every attached viewer but the one whose own input put it there the pointer's newest
    /// position, now that it is due.
    async fn send_position(&mut self) {
        let Some((x, y)) = self.pace.take(Instant::now()) else {
            return;
        };
        let mover = self.pace.mover().map(str::to_owned);
        let payload = salsa_proto::cursor::CursorMessage::CursorPosition { x, y }.encode();
        for id in self.attached_ids() {
            if mover.as_deref() == Some(id.as_str()) {
                continue;
            }
            let rects_waiting = self
                .slots
                .get(&id)
                .is_some_and(|s| !s.v() && s.awaits_epoch);
            if !rects_waiting {
                self.send_desktop(&id, vec![(CURSOR, payload.clone())])
                    .await;
            }
        }
    }

    /// Sends every attached viewer that gets cursor messages one of the agent's actions,
    /// as `CursorPosition` goes; no one, when no one watches.
    async fn send_act(&mut self, act: salsa_proto::cursor::Act) {
        let ids = self.attached_ids();
        if ids.is_empty() {
            return;
        }
        let payload = salsa_proto::cursor::CursorMessage::Act(act).encode();
        for id in ids {
            let rects_waiting = self
                .slots
                .get(&id)
                .is_some_and(|s| !s.v() && s.awaits_epoch);
            if !rects_waiting {
                self.send_desktop(&id, vec![(CURSOR, payload.clone())])
                    .await;
            }
        }
    }

    /// Follow along: on while an attached slot has it on.
    fn update_follow(&self) {
        let on = self.slots.values().any(|s| s.follow && s.conn.is_some());
        if self.hub.follow.swap(on, Ordering::Relaxed) != on {
            tracing::info!(on, "follow along");
        }
    }

    /// Sends a viewer that attached the pointer's newest position, if there is one.
    async fn send_position_to(&mut self, viewer_id: &str) {
        if !self.desktop {
            return;
        }
        if let Some((x, y)) = self.pace.last() {
            let payload = salsa_proto::cursor::CursorMessage::CursorPosition { x, y }.encode();
            self.send_desktop(viewer_id, vec![(CURSOR, payload)]).await;
        }
    }

    /// Keeps `reply` for the adapter's answer, under a new query id.
    fn register(&mut self, reply: oneshot::Sender<Option<String>>) -> u64 {
        self.next_query += 1;
        self.queries.insert(self.next_query, reply);
        self.next_query
    }

    fn attached_as(&self, viewer_id: &str, generation: u64) -> bool {
        self.slots
            .get(viewer_id)
            .and_then(|s| s.conn.as_ref())
            .is_some_and(|(g, _)| *g == generation)
    }

    /// Sends a connection an event; a connection that has gone away is detached.
    async fn notify(&mut self, viewer_id: &str, event: ConnEvent) {
        let gone = match self.slots.get(viewer_id).and_then(|s| s.conn.as_ref()) {
            Some((_, link)) => link.events.send(event).is_err(),
            None => false,
        };
        if gone {
            self.detach(viewer_id).await;
        }
    }

    /// Sends an encoded terminal message to every attached connection.
    async fn broadcast(&mut self, payload: &[u8]) {
        for id in self.attached_ids() {
            self.notify(&id, ConnEvent::Message(payload.to_vec())).await;
        }
    }

    /// The viewers with a connection.
    fn attached_ids(&self) -> Vec<String> {
        self.slots
            .iter()
            .filter(|(_, s)| s.conn.is_some())
            .map(|(id, _)| id.clone())
            .collect()
    }

    async fn detach(&mut self, viewer_id: &str) {
        // A button it held is held no more: its release went with its connection. (Whoever
        // else holds one says so with their next pointer event, a drag's within a frame.)
        self.exact_pressed(false);
        // A live view has no resume: its slot goes with its connection, however the hub learnt
        // that it went.
        if self.slots.get(viewer_id).is_some_and(|s| s.live) {
            tracing::info!(viewer = %viewer_id, "a live view's slot goes with its connection");
            self.remove_slot(viewer_id.to_owned()).await;
            return;
        }
        let was_passthrough = self.slots.get(viewer_id).is_some_and(Slot::passthrough);
        if let Some(slot) = self.slots.get_mut(viewer_id) {
            slot.conn = None;
            slot.follow = false;
            // The primary's stream goes on into its replay buffer; a lean session waits for its
            // opener, lingering as any other session does.
            if let Some(primary) = &mut slot.primary {
                primary.detached_at = Some(Instant::now());
            }
        }
        // A holder whose connection dropped keeps the lease for a while, for a `Resume`.
        if let Some(w) = &mut self.watched
            && w.lease.holds(viewer_id)
        {
            w.away = Some((viewer_id.to_owned(), Instant::now() + w.grace));
        }
        self.session
            .send(ToAdapter::Detach {
                viewer_id: viewer_id.to_owned(),
            })
            .await;
        self.update_follow();
        self.update_linger();
        self.update_hold_down();
        self.announce_watchers(None);
        self.update_rungs();
        // In full, the acks fall back to salsa frame alone at once; in
        // lean, to the replay bound.
        if was_passthrough {
            self.bound_rules().await;
            self.pace_acks().await;
        }
    }

    /// Removes `viewer_id`'s slot: the adapter forgets the viewer, and a slot that held the lease
    /// releases it. The slot, if there was one.
    async fn remove_slot(&mut self, viewer_id: String) -> Option<Slot> {
        if let Some(w) = &self.watched {
            w.slot_gone(&viewer_id);
        }
        let slot = self.slots.remove(&viewer_id);
        self.session
            .send(ToAdapter::RemoveViewer { viewer_id })
            .await;
        self.update_follow();
        self.update_linger();
        self.update_hold_down();
        self.announce_watchers(None);
        self.update_rungs();
        // Without the passthrough slot, full falls back to salsa frame alone.
        if slot.as_ref().is_some_and(|s| s.primary.is_some()) {
            self.pace_acks().await;
        }
        slot
    }

    /// The grace of a holder whose connection dropped ran out: if it still holds the lease and
    /// hasn't resumed, its slot goes, which releases the lease. An agent's desktop never
    /// lingers, so without this a closed tab would keep the agent out until someone paused or
    /// handed back.
    async fn holder_gone(&mut self) {
        let Some((viewer_id, _)) = self.watched.as_mut().and_then(|w| w.away.take()) else {
            return;
        };
        let detached = self.slots.get(&viewer_id).is_some_and(|s| s.conn.is_none());
        let holds = self
            .watched
            .as_ref()
            .is_some_and(|w| w.lease.holds(&viewer_id));
        if detached && holds {
            tracing::info!(viewer = %viewer_id, "the lease holder didn't come back; its slot goes");
            self.remove_slot(viewer_id).await;
        }
    }

    /// Starts the linger timer when no viewer is connected, and stops it when one is.
    fn update_linger(&mut self) {
        // An agent's desktop never lingers: it lives as long as the agent's session.
        if self.agent.is_some() {
            return;
        }
        let connected = self.slots.values().any(|s| s.conn.is_some());
        if let Some(files) = &self.hub.files {
            let page = |s: &Slot| s.conn.is_some() && s.role == Role::Controller;
            files.page(self.slots.values().any(page));
        }
        match (connected, self.linger_deadline) {
            (true, _) => self.linger_deadline = None,
            (false, None) => {
                tracing::info!("no viewer connected; lingering for {:?}", self.linger);
                self.linger_deadline = Some(Instant::now() + self.linger);
            }
            (false, Some(_)) => {}
        }
    }

    /// Sends a desktop's messages to every attached connection.
    async fn broadcast_desktop(&mut self, messages: &[(u64, Vec<u8>)]) {
        for id in self.attached_ids() {
            self.send_desktop(&id, messages.to_vec()).await;
        }
    }

    /// The display stream to each attached viewer: cursor messages to all, and
    /// display messages to the rects viewers that have seen an `Epoch` since they attached.
    ///
    /// The passthrough primary's stream, from the session's first `Epoch`, goes into its replay
    /// buffer, and to its connection while it is attached ([`Self::route_primary`]).
    async fn route_display(&mut self, batch: Vec<DisplayOut>, read_at: Instant) {
        if let Some(cursor) = batch.iter().rev().find(|m| m.channel == CURSOR) {
            self.cursor = Some(cursor.message.clone());
        }
        // The budget's bytes, and at an Epoch a returning primary's switch.
        self.before_route(&batch, read_at);
        // The session's first frame, to its opener as it is.
        self.first_screen(&batch).await;
        let primary = self.primary_id();
        if let Some(id) = &primary {
            self.route_primary(id, &batch, read_at).await;
        }
        for id in self.attached_ids() {
            if primary.as_ref() == Some(&id) {
                continue;
            }
            let Some(slot) = self.slots.get_mut(&id) else {
                continue;
            };
            let v = slot.pictured();
            let waited = slot.awaits_epoch;
            let mut out = Vec::new();
            for m in &batch {
                if m.channel == DISPLAY {
                    // Over V, or as stills, the picture comes on 17.
                    if v {
                        continue;
                    }
                    // The message's type, its first varint, tells an Epoch.
                    if slot.awaits_epoch && is_epoch(&m.message) {
                        slot.awaits_epoch = false;
                    }
                    if slot.awaits_epoch {
                        continue;
                    }
                }
                out.push((m.channel, m.message.clone()));
            }
            // A rects viewer that just got its Epoch gets the newest position after it.
            let epoch_came = waited && !slot.awaits_epoch;
            if !out.is_empty() {
                self.send_desktop(&id, out).await;
            }
            if epoch_came {
                self.send_position_to(&id).await;
            }
        }
        if primary.is_some() {
            self.check_primary().await;
            self.pace_acks().await;
        }
    }

    /// A sound frame to every attached slot that asked for sound, with the
    /// Opus frame before as `red` when it is the one before. A slot whose queue is over the
    /// backpressure mark, or that has [`AUDIO_QUEUE_FRAMES`] of sound waiting, misses it, counted
    /// dropped. It isn't counted in the queue. An AAC frame (AAC passthrough) goes to the slots
    /// that play AAC alone: one that plays Opus alone misses it, counted unplayable.
    fn route_audio(&mut self, frame: salsa_ipc::AudioFrame) {
        use salsa_proto::control::AudioCodec;
        let data = Arc::new(frame.data);
        let aac = frame.aac.map(Arc::new);
        let red = self
            .last_audio
            .as_ref()
            .filter(|(seq, _)| aac.is_none() && seq.checked_add(1) == Some(frame.seq))
            .map(|(_, opus)| opus.clone());
        let out = crate::audio::AudioOut {
            seq: frame.seq,
            data: data.clone(),
            red,
            aac: aac.clone(),
        };
        for slot in self.slots.values() {
            let Some((_, link)) = slot.conn.as_ref().filter(|(_, l)| l.audio.is_some()) else {
                continue;
            };
            if aac.is_some() && link.audio != Some(AudioCodec::Aac) {
                self.hub.audio_out.unplayable();
                continue;
            }
            if link.queued.get() >= VIEWER_BACKPRESSURE_BYTES
                || link.audio_queued.load(Ordering::Relaxed) >= AUDIO_QUEUE_FRAMES
            {
                self.hub.audio_out.dropped();
                continue;
            }
            link.audio_queued.fetch_add(1, Ordering::Relaxed);
            let _ = link.events.send(ConnEvent::Audio(out.clone()));
        }
        self.last_audio = aac.is_none().then_some((frame.seq, data));
    }

    /// Sends a V viewer that attached the session's last cursor, if there is one: the adapter
    /// sends a shape only when it changes.
    async fn send_cursor(&mut self, viewer_id: &str) {
        if let Some(cursor) = self.cursor.clone() {
            self.send_desktop(viewer_id, vec![(CURSOR, cursor)]).await;
        }
    }

    /// Sends a desktop's messages to one viewer, counting their bytes in its queue as diffs'
    /// are.
    async fn send_desktop(&mut self, viewer_id: &str, messages: Vec<(u64, Vec<u8>)>) {
        self.send_desktop_timed(viewer_id, messages, None).await;
    }

    /// [`Self::send_desktop`], with the gateway time of a passthrough batch that holds a
    /// `FrameEnd`.
    async fn send_desktop_timed(
        &mut self,
        viewer_id: &str,
        messages: Vec<(u64, Vec<u8>)>,
        timed: Option<Timed>,
    ) {
        let messages = if self.holds(viewer_id) {
            let kept: Vec<_> = messages
                .into_iter()
                .filter(|(channel, _)| !matches!(*channel, CURSOR | DISPLAY | VIDEO))
                .collect();
            if kept.is_empty() {
                return;
            }
            kept
        } else {
            messages
        };
        let len = messages.iter().map(|(_, m)| m.len() as u64).sum();
        self.enqueue(viewer_id, len, ConnEvent::Desktop(messages, timed))
            .await;
    }

    /// A held live view gets nothing on channels 4, 16 and 17, whatever path sent it: a still
    /// in flight, the cursor's replay, a frame. One that isn't held yet is
    /// from here, if the lease says so before its `LeaseChanged` has come: the `LeaseChanged`
    /// that follows releases it as any held slot.
    fn holds(&mut self, viewer_id: &str) -> bool {
        if self.slots.get(viewer_id).is_some_and(|s| s.live && !s.held) && self.keeps_live_views() {
            self.slots.get_mut(viewer_id).expect("found above").held = true;
        }
        self.slots.get(viewer_id).is_some_and(|s| s.held)
    }

    /// Sends a watch slot's droppable access unit on a frame stream of its own (README §3a),
    /// unless the slot is held.
    async fn send_droppable(&mut self, viewer_id: &str, payload: Vec<u8>, wait: Duration) {
        if self.holds(viewer_id) {
            return;
        }
        let len = payload.len() as u64;
        self.enqueue(viewer_id, len, ConnEvent::Droppable { payload, wait })
            .await;
    }

    /// Forwards a diff to its viewer's connection, if it has one.
    async fn route(&mut self, d: salsa_ipc::ViewerDiff) {
        if !self
            .slots
            .get(&d.viewer_id)
            .is_some_and(|s| s.conn.is_some())
        {
            return;
        }
        let payload = TerminalMessage::Diff(Diff {
            seq: d.seq,
            epoch: d.epoch,
            cols: d.cols.into(),
            rows: d.rows.into(),
            data: d.data,
            full: d.full,
            gap: d.gap,
            colors: d.colors,
            echo_ack: d.echo_ack,
        })
        .encode();
        let len = payload.len() as u64;
        self.enqueue(&d.viewer_id, len, ConnEvent::Diff(payload))
            .await;
    }

    /// Queues `len` bytes for a viewer's connection, if it has one, and tells the adapter when
    /// its queue crosses the backpressure threshold; for a V viewer, the encoder.
    async fn enqueue(&mut self, viewer_id: &str, len: u64, event: ConnEvent) {
        let Some((_, link)) = self.slots.get(viewer_id).and_then(|s| s.conn.as_ref()) else {
            return;
        };
        let crossed = link.queued.add(len);
        let queued = link.queued.get();
        if link.events.send(event).is_err() {
            self.detach(viewer_id).await;
            return;
        }
        // Upwards: a V or stills slot's crossing only holds the native rung.
        if crossed && self.v_slot(viewer_id) {
            self.update_rungs();
        } else if crossed {
            self.adapter_backpressure(viewer_id.to_owned(), queued)
                .await;
        }
    }

    /// `viewer_id`'s queue crossed the backpressure threshold, either way. A V or stills viewer's
    /// crossings are the hub's, and never reach the adapter.
    async fn crossed(&mut self, viewer_id: String, queued: u64) {
        if self.v_slot(&viewer_id) {
            self.video_crossed(&viewer_id, queued).await;
        } else {
            self.adapter_backpressure(viewer_id, queued).await;
        }
    }

    /// Tells the adapter that a viewer's queue crossed the threshold, or is no longer its concern
    /// (0: a passthrough primary went to V).
    async fn adapter_backpressure(&mut self, viewer_id: String, queued: u64) {
        self.session
            .send(ToAdapter::ViewerBackpressure {
                viewer_id,
                queued_bytes: queued,
            })
            .await;
    }

    /// Whether `viewer_id` is a desktop viewer over V or stills.
    fn v_slot(&self, viewer_id: &str) -> bool {
        self.desktop && self.slots.get(viewer_id).is_some_and(Slot::pictured)
    }

    /// An agent's query of `salsa frame` (`id`, `m`): sent now, unless a display restart waits
    /// for its first picture, and kept until answered, for a restarted one.
    fn ask_frame(&mut self, id: u64, m: ToFrame) {
        if !self.restart.going()
            && let Some(display) = &self.session.display
        {
            display.frame(m.clone());
        }
        self.frame_asked.insert(id, m);
    }

    /// Tells the adapter the frame queue crossed the threshold, either way.
    async fn frame_backpressure(&mut self, queued_bytes: u64) {
        self.session
            .send(ToAdapter::ViewerBackpressure {
                viewer_id: crate::display::FRAME_VIEWER.into(),
                queued_bytes,
            })
            .await;
    }

    /// Hands `salsa frame` a batch's display messages, in order, counting them in its queue, and
    /// notes when each `FrameEnd` went (the gateway latency).
    async fn relay_to_frame(&mut self, batch: &[DisplayOut], frame_ends: Vec<u64>) {
        if self.session.display.is_none() {
            // A restart's frames that no salsa frame takes.
            if self.restart.going() {
                self.restart_skipped(&frame_ends).await;
            }
            return;
        }
        // A promoted lean session's salsa frame starts at its Epoch, and
        // so does a restarted one.
        let part = if self.restart.before_epoch() {
            self.restart_from(batch)
        } else {
            self.frame_from(batch)
        };
        let (batch, frame_ends) = match part {
            Some(part) if part.len() == batch.len() => (part, frame_ends),
            Some(part) => (part, display_decodes(part).unwrap_or_default()),
            None => {
                if self.restart.going() {
                    self.restart_skipped(&frame_ends).await;
                }
                return;
            }
        };
        let Some(display) = &mut self.session.display else {
            return;
        };
        let messages: Vec<Vec<u8>> = batch
            .iter()
            .filter(|m| m.channel == DISPLAY)
            .map(|m| m.message.clone())
            .collect();
        if messages.is_empty() {
            return;
        }
        let len = messages.iter().map(|m| m.len() as u64).sum();
        // The hub alone sends the frame queue's crossings, in their order.
        let crossed = display.frame_queue.add(len);
        display.frame(ToFrame::Display(messages));
        if let Some(queued) = crossed {
            self.frame_backpressure(queued).await;
        }
        let now = Instant::now();
        self.frame_relayed(&frame_ends, now);
        for n in frame_ends {
            if self.video.notes.len() == MAX_NOTES {
                self.video.notes.pop_front();
            }
            self.video.notes.push_back((n, now));
        }
    }

    /// A display process died or broke: its display restarts at the next `Epoch`
    /// where it may, and the session ends `display_failed` otherwise.
    /// That stops the adapter and the display processes, as for any end. A lean session's opener
    /// never needed them: its promotion fails instead.
    async fn display_failed(
        &mut self,
        process: ProcessKind,
        detail: &str,
        controller: &str,
    ) -> Option<Option<Closed>> {
        if self.hub.lean {
            self.lean_display_failed(process, detail).await;
            return None;
        }
        // Its salsa frame is gone: the audit track stopped with it.
        self.audit_sample(AuditSample::Stopped).await;
        if self.display_restart(process, detail).await {
            return None;
        }
        tracing::error!(process = process.name(), %detail, "the session's display failed");
        self.stop_session();
        if !self.session.opened {
            self.processes_failed(controller);
            return Some(None);
        }
        Some(Some(closed_with(CloseReason::DisplayFailed)))
    }

    /// Asks the display's `salsa frame` for what the recording takes from it, as the policy
    /// wants: the audit track and the display checkpoints (`[recording] audit_track`,
    /// `checkpoints`). At the session's start, and again for a restarted display's (whose audit
    /// track the recording's video then doesn't use: `salsa_rec::mp4::AuditTrack`).
    pub(crate) fn frame_records_start(&mut self) {
        if let Some(display) = &self.session.display {
            if self.audit_track {
                display.frame(ToFrame::Audit);
            }
            if self.checkpoints {
                display.frame(ToFrame::Checkpoints);
            }
        }
    }

    /// A sample of the audit track, to the recording as an `audit` record (`salsa_rec::kind::
    /// AUDIT`). An access unit the recording can't take stops the track there: an `END` takes its
    /// place.
    async fn audit_sample(&mut self, sample: AuditSample) {
        if !self.audit_track {
            return;
        }
        use salsa_rec::mp4::out;
        let payload = match sample {
            AuditSample::Size {
                width,
                height,
                codec,
            } => [
                &[out::SIZE][..],
                &width.to_be_bytes(),
                &height.to_be_bytes(),
                // H.264's size is the four bytes alone, as every record before AV1 has it.
                match codec {
                    salsa_ipc::encode::VideoCodec::Av1 => &[out::AV1][..],
                    salsa_ipc::encode::VideoCodec::H264 => &[],
                },
            ]
            .concat(),
            AuditSample::Video { key, data } if data.len() <= MAX_AUDIT_ACCESS_UNIT => {
                let mut p = Vec::with_capacity(data.len() + 2);
                p.extend([out::VIDEO, u8::from(key)]);
                p.extend_from_slice(&data);
                p
            }
            AuditSample::Video { data, .. } => {
                tracing::warn!(
                    bytes = data.len(),
                    "the audit track stopped: an access unit too large"
                );
                vec![out::END]
            }
            AuditSample::Stopped => vec![out::END],
        };
        self.session
            .send(ToAdapter::Record {
                kind: salsa_rec::kind::AUDIT,
                payload,
            })
            .await;
    }

    /// A desktop's dev stats: the adapter's, plus `"video"`: each display process's answer
    /// (null if it doesn't come within a second), the gateway latency, and the viewers by egress.
    async fn desktop_stats(&mut self, reply: oneshot::Sender<Option<String>>) {
        let (adapter_tx, adapter) = oneshot::channel();
        let id = self.register(adapter_tx);
        self.session
            .send(ToAdapter::Query {
                id,
                query: Query::Stats,
            })
            .await;
        let (frame_tx, frame) = oneshot::channel();
        let (encode_tx, encode) = oneshot::channel();
        // A lean session has no display process: its `frame` and `encode` are null.
        if self.session.display.is_some() {
            let frame_id = self.register(frame_tx);
            let encode_id = self.register(encode_tx);
            let display = self.session.display.as_ref().expect("checked above");
            display.frame(ToFrame::Query { id: frame_id });
            display.encode(ToEncode::Query { id: encode_id });
        } else {
            drop((frame_tx, encode_tx));
        }
        let attached: Vec<&Slot> = self.slots.values().filter(|s| s.conn.is_some()).collect();
        let count = |egress: Egress| attached.iter().filter(|s| s.egress == egress).count();
        let viewers = serde_json::json!({
            "v": count(Egress::V),
            "rects": count(Egress::Rects),
            "passthrough": count(Egress::Passthrough),
        });
        let [rungs, video_slots, stills, gateway] = self.video_json();
        // A promoted lean session is full from its Epoch.
        let class = if self.full_now() { "full" } else { "lean" };
        let promotion = self.promotion_json();
        let restart = self.restart_json();
        let pacing = self.pacing().as_str();
        // An agent's desktop's floor; null for other sessions.
        let floor = self
            .floor
            .as_ref()
            .map(|f| serde_json::json!({"paced": f.paced, "held": f.held(), "acks": f.acks}));
        // The passthrough slot's last `Presented`: null before its first.
        let presented = self
            .slots
            .values()
            .find(|s| s.passthrough())
            .and_then(|s| s.primary.as_ref())
            .map(|p| p.presented)
            .filter(|&p| p > 0);
        let primary = self.primary_json();
        // The link a person's rdp session's autodetect answers from; null before.
        let link = self.link_json();
        // Tight's JPEG: whether a person's vnc session's adapter asks for it.
        let jpeg = self.told_jpeg;
        // The newest `FramesDone` the adapter has been sent: null before the first.
        let acked = (self.acked > 0).then_some(self.acked);
        let passthrough_ms = self.passthrough_times.json();
        // salsa frame's newest Done and its lag (null in lean), and the
        // Epochs, all as of the request's arrival.
        let now = Instant::now();
        let full = self.full_now();
        let frame_done = (full && self.frame_done > 0).then_some(self.frame_done);
        let frame_lag_ms = full.then(|| crate::primary::tenth_ms(self.frame_lag(now)));
        // RDP QoE frame acks: salsa frame's newest decode and render time, null before.
        let frame_render_ms = self.frame_render.map(crate::primary::tenth_ms);
        let epochs = self.epochs.json(now);
        let degraded = self.degraded_json(now);
        // An rdp session's profile, null for others.
        let profile = self.profile.map(GfxProfile::name);
        let exact = self.exact_json();
        // The pointer's datagrams, and the sound sent.
        let input = self.hub.input.json();
        let audio_viewers = self
            .slots
            .values()
            .filter(|s| s.conn.as_ref().is_some_and(|(_, l)| l.audio.is_some()))
            .count();
        let audio_out = self.hub.audio_out.json(audio_viewers);
        tokio::spawn(async move {
            let process = |answer: Option<String>| {
                answer
                    .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())
                    .unwrap_or(serde_json::Value::Null)
            };
            let (frame, encode) = tokio::join!(
                tokio::time::timeout(DISPLAY_QUERY_TIMEOUT, frame),
                tokio::time::timeout(DISPLAY_QUERY_TIMEOUT, encode),
            );
            let Ok(Some(json)) = adapter.await else {
                let _ = reply.send(None);
                return;
            };
            let mut stats: serde_json::Value =
                serde_json::from_str(&json).unwrap_or(serde_json::Value::Null);
            if let serde_json::Value::Object(map) = &mut stats {
                map.insert("input".into(), input);
                map.insert("audio_out".into(), audio_out);
                map.insert(
                    "video".into(),
                    serde_json::json!({
                        "frame": process(frame.ok().and_then(Result::ok).flatten()),
                        "encode": process(encode.ok().and_then(Result::ok).flatten()),
                        "gateway_ms": gateway,
                        "exact": exact,
                        "viewers": viewers,
                        "class": class,
                        "promotion": promotion,
                        "restart": restart,
                        "pacing": pacing,
                        "floor": floor,
                        "presented": presented,
                        "passthrough_ms": passthrough_ms,
                        "primary": primary,
                        "link": link,
                        "jpeg": jpeg,
                        "acked": acked,
                        "frame_done": frame_done,
                        "frame_lag_ms": frame_lag_ms,
                        "frame_render_ms": frame_render_ms,
                        "epochs": epochs,
                        "degraded": degraded,
                        "profile": profile,
                        "rungs": rungs,
                        "slots": video_slots,
                        "stills": stills,
                    }),
                );
            }
            let _ = reply.send(Some(stats.to_string()));
        });
    }
}

/// A `Closed` that ends no process: `reason` alone.
fn closed_with(reason: CloseReason) -> Closed {
    Closed {
        reason,
        exit_status: None,
        exit_signal: None,
    }
}

/// A key or scancode press's release; `None` for other input.
fn key_up(m: &ToAdapter) -> Option<ToAdapter> {
    match *m {
        ToAdapter::KeySym { keysym, code, .. } => Some(ToAdapter::KeySym {
            keysym,
            down: false,
            code,
        }),
        ToAdapter::Scancode { code, .. } => Some(ToAdapter::Scancode { code, down: false }),
        _ => None,
    }
}

/// Whether every message of a display batch decodes with its channel's registry, 16 or 4: its
/// `FrameEnd`s' frame numbers if it does. The edge parses nothing more of them and never
/// decompresses a payload.
fn display_decodes(batch: &[DisplayOut]) -> Option<Vec<u64>> {
    let mut frame_ends = Vec::new();
    for m in batch {
        match (m.channel, decode_message(m.channel, &m.message)) {
            (DISPLAY, Ok(Message::Display(DisplayMessage::FrameEnd { frame }))) => {
                frame_ends.push(frame)
            }
            (DISPLAY, Ok(Message::Display(_))) | (CURSOR, Ok(Message::Cursor(_))) => {}
            _ => return None,
        }
    }
    Some(frame_ends)
}

/// An encoded display message's type: its first varint.
fn display_type(message: &[u8]) -> Option<u64> {
    salsa_proto::varint::decode(message).ok().map(|(ty, _)| ty)
}

/// Whether an encoded display message is an `Epoch`.
fn is_epoch(message: &[u8]) -> bool {
    display_type(message) == Some(salsa_proto::display::msg_type::EPOCH)
}

/// The adapter's notice as SWP's.
fn swp_notice(n: salsa_ipc::Notice) -> terminal::Notice {
    terminal::Notice {
        kind: n.kind,
        action: if n.allowed {
            NoticeAction::Allowed
        } else {
            NoticeAction::Blocked
        },
        count: n.count.max(1),
        detail: n.detail,
    }
}

/// An encoded SWP `Modes`.
fn modes_message(m: Modes) -> Vec<u8> {
    TerminalMessage::Modes(terminal::Modes {
        mouse: m.mouse.min(terminal::MAX_MOUSE_LEVEL),
        focus: m.focus,
        alt_scroll: m.alt_scroll,
        releases: m.releases,
    })
    .encode()
}

/// A viewer slot's name: 128 random bits.
pub(crate) fn viewer_id() -> String {
    crate::random_id::<16>("v-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gauge_reports_crossings_both_ways() {
        let g = Gauge::default();
        assert!(!g.add(1000));
        assert!(g.add(VIEWER_BACKPRESSURE_BYTES));
        assert!(!g.add(10));
        assert!(!g.sub(10));
        assert!(g.sub(VIEWER_BACKPRESSURE_BYTES));
        assert_eq!(g.get(), 1000);
        assert!(!g.sub(1000));
        assert_eq!(g.get(), 0);
        assert!(!g.sub(5), "never below zero");
    }

    #[test]
    fn viewer_ids_have_128_random_bits() {
        let a = viewer_id();
        assert_eq!(a.len(), 2 + 32);
        assert_ne!(a, viewer_id());
    }
}

#[path = "hub_primary.rs"]
mod primary_hub;
pub(crate) use primary_hub::frame_end_of;

#[path = "hub_epochs.rs"]
mod epochs_hub;

#[path = "hub_lean.rs"]
mod lean_hub;

#[path = "hub_promote.rs"]
pub(crate) mod promote_hub;

#[path = "hub_restart.rs"]
pub(crate) mod restart_hub;
pub(crate) use promote_hub::Refused;

#[path = "hub_video.rs"]
pub(crate) mod video;

#[path = "hub_rate.rs"]
pub(crate) mod rate;

#[path = "hub_exact.rs"]
pub(crate) mod exact;

#[path = "hub_first.rs"]
pub(crate) mod first;

#[path = "hub_link.rs"]
pub(crate) mod link;

#[path = "hub_watchers.rs"]
pub(crate) mod watchers;

#[path = "hub_asking.rs"]
pub(crate) mod asking;

#[path = "hub_kept.rs"]
pub(crate) mod kept;

#[path = "hub_dlp.rs"]
pub(crate) mod dlp_hub;

#[path = "hub_signin.rs"]
pub(crate) mod signin;

#[cfg(test)]
#[path = "hub_signin_tests.rs"]
mod signin_tests;

#[cfg(test)]
#[path = "hub_watchers_tests.rs"]
mod watchers_tests;

#[cfg(test)]
#[path = "hub_live_tests.rs"]
mod live_view_tests;

#[cfg(test)]
#[path = "hub_testing.rs"]
pub(crate) mod testing;

#[cfg(test)]
#[path = "hub_tests.rs"]
mod watch_tests;

#[cfg(test)]
#[path = "hub_asking_tests.rs"]
mod asking_tests;

#[cfg(test)]
#[path = "hub_floor_tests.rs"]
mod floor_tests;

#[cfg(test)]
#[path = "keyboard_tests.rs"]
pub(crate) mod keyboard_tests;
#[cfg(test)]
#[path = "passthrough_tests.rs"]
mod passthrough_tests;

#[cfg(test)]
#[path = "hub_promote_tests.rs"]
mod promote_tests;

#[cfg(test)]
#[path = "hub_restart_tests.rs"]
mod restart_tests;

#[cfg(test)]
#[path = "primary_tests.rs"]
mod primary_tests;

#[cfg(test)]
#[path = "hub_lean_tests.rs"]
mod lean_tests;

#[cfg(test)]
#[path = "hub_degraded_tests.rs"]
mod degraded_tests;
#[cfg(test)]
#[path = "epochs_hub_tests.rs"]
mod epochs_hub_tests;
#[cfg(test)]
#[path = "hub_first_tests.rs"]
mod first_tests;
#[cfg(test)]
#[path = "hub_hand_over_tests.rs"]
mod hand_over_tests;
#[cfg(test)]
#[path = "hub_jpeg_tests.rs"]
mod jpeg_tests;

#[cfg(test)]
#[path = "hub_video_tests.rs"]
mod video_tests;

#[cfg(test)]
#[path = "audio_hub_tests.rs"]
mod audio_hub_tests;

#[cfg(test)]
#[path = "resize_tests.rs"]
mod resize_tests;

#[cfg(test)]
#[path = "hub_clipboard_tests.rs"]
mod clipboard_tests;

#[cfg(test)]
#[path = "login_tests.rs"]
mod login_tests;

#[cfg(test)]
#[path = "hub_link_tests.rs"]
mod link_tests;
