//! The IPC between Salsa's processes: messages encoded with postcard, over `SOCK_SEQPACKET`
//! socket pairs that the supervisor creates.
//!
//! - **Channels:** edge ⇄ adapter ([`ToAdapter`], [`FromAdapter`]; the adapter's fd 3),
//!   supervisor ⇄ edge and supervisor ⇄ dialer ([`control`]), dialer ⇄ adapter ([`dial`]; the
//!   adapter's fd 4), edge ⇄ keys ([`keys`]; the edge's fd 5, the keys process's fd 3), edge ⇄
//!   dialer ([`egress`]; the edge's fd 6), and a desktop session's display processes:
//!   edge ⇄ `salsa frame` ([`frame`]), edge ⇄ `salsa encode` ([`encode`]), each their fd 3, and
//!   `salsa frame` ⇄ `salsa encode` ([`picture`]; fd 4 of each). Also supervisor ⇄ GPU encode
//!   broker ([`broker`]), edge ⇄ an agent run's runner ([`runner`]), and dialer ⇄ edge for a
//!   Salsa client's streams ([`clients`]). Each has its own version constant ([`Channel`]).
//! - **Framing:** each datagram is a `u8` of flags plus at most [`MAX_CHUNK`] bytes of an encoded
//!   message. Flag bit 0 is [`FLAG_MORE`]: the message continues in the next datagram. Bit 1 is
//!   [`FLAG_CONT`]: the datagram continues a message, set on every one after a message's first.
//!   A message is at most [`MAX_MESSAGE`] bytes. Every buffer that holds message bytes is
//!   zeroized.
//! - **A peer that dies inside a message** (edge-restart survival): a socket the supervisor holds
//!   outlives the edge that wrote to it, and a new edge adopts it. So a datagram without
//!   [`FLAG_CONT`] starts a message, and drops a message partly received before it (its sender
//!   died between two datagrams); and a reader skips a continuation that no start came before
//!   (the reader is new, and its predecessor read the start).
//! - **Versioning:** both sides first send [`IpcHello`] with the channel's version. A peer with
//!   another version is an error ([`IpcError::VersionMismatch`]).
//! - **Variants are appended.** postcard numbers an enum's variants in their order, so a new
//!   variant goes at the end of its enum (and bumps the channel's version): one added in the
//!   middle renumbers those after it. The tests' stand-ins written in Python match tags they take
//!   from [`tag`] (`tag::<ToAdapter>("OpenExec")`), never as literals.
//! - **File descriptors** travel with their message, as `SCM_RIGHTS` on its first datagram: as
//!   many as [`Message::fds`] says, at most [`MAX_FDS`]. A message without the fds it should
//!   carry is an error, and so are fds with any other message; those fds are closed.
//!
//! Processes use [`IpcSocket`] (async). The adapter's fd 3 is [`InheritedIpc`] (blocking).

use std::io;
use std::os::fd::{BorrowedFd, OwnedFd, RawFd};
use std::sync::Arc;
use std::time::Duration;

use nix::errno::Errno;
use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::sys::socket::{AddressFamily, MsgFlags, SockFlag, SockType, recvmsg, send, socketpair};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_seqpacket::UnixSeqpacket;
use tokio_seqpacket::ancillary::{AncillaryMessageWriter, OwnedAncillaryMessage};
use zeroize::Zeroizing;

pub mod broker;
pub mod clients;
pub mod control;
pub mod dial;
pub mod egress;
pub mod encode;
pub mod frame;
pub mod inherit;
pub mod keys;
pub mod layout;
pub mod pause;
pub mod picture;
pub mod rdp_user;
pub mod runner;
pub mod time;
pub mod writes;
pub mod ws;

mod tags;
pub use tags::tag;

/// The edge ⇄ adapter IPC version. Each channel has a version of its own, raised with every
/// change to its messages: the two ends exchange it first ([`IpcSocket::hello`]), and a peer of
/// another build, which says another, is refused.
pub const IPC_VERSION: u32 = 51;
/// The supervisor ⇄ edge channel's version.
pub const CONTROL_IPC_VERSION: u32 = 15;
/// The supervisor ⇄ dialer channel's version.
pub const DIALER_IPC_VERSION: u32 = 3;
/// The dialer ⇄ adapter channel's version.
pub const DIAL_IPC_VERSION: u32 = 4;
/// The edge ⇄ dialer egress channel's version.
pub const EGRESS_IPC_VERSION: u32 = 7;
/// The dialer ⇄ edge client streams' channel's version.
pub const CLIENTS_IPC_VERSION: u32 = 3;
/// The exit status of an edge whose node an admin removed from its instance:
/// the supervisor starts no edge in its place, and `salsa serve` exits with it too.
pub const EXIT_REMOVED: u8 = 3;
/// The most message bytes in one datagram, after the flags byte.
pub const MAX_CHUNK: usize = 60 * 1024;
/// The largest message. Terminals need large ones: full diffs and 1 MiB pastes; the rich
/// clipboard a copy's text, HTML and image ([`RichClip`], up to 10 MiB).
pub const MAX_MESSAGE: usize = 12 * 1024 * 1024;
/// The most fds one message carries: `Spawned` for a `full` session has four.
pub const MAX_FDS: usize = 4;
/// The message continues in the next datagram.
pub const FLAG_MORE: u8 = 1;
/// The datagram continues a message: every datagram of a message but its first.
pub const FLAG_CONT: u8 = 2;
/// A viewer's outgoing queue at the edge is congested at this size: the edge reports
/// crossings with `ToAdapter::ViewerBackpressure`, and the adapter's pacing slows down above it.
pub const VIEWER_BACKPRESSURE_BYTES: u64 = 64 * 1024;
/// The pace of an agent's desktop that no one watches, under `[recording] agent_rate = "paced"`:
/// one of its host's frames per this long. The edge paces an rdp desktop's acks by it, and the vnc
/// adapter its requests ([`ToAdapter::Paced`]).
pub const PACED_EVERY: Duration = Duration::from_millis(500);
/// The updates a closer look at what moves under that pace takes, as the host draws them.
pub const LOOK_UPDATES: u8 = 2;
/// The longest a call waits for a vnc desktop's picture to catch up once that pace is lifted
/// (`FromAdapter::CaughtUp`). A request its server has had for longer is one it had nothing to
/// answer with.
pub const CATCH_UP: Duration = Duration::from_millis(300);

/// A channel between two of Salsa's processes, and its version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// Edge ⇄ adapter: [`ToAdapter`] and [`FromAdapter`].
    Adapter,
    /// Supervisor ⇄ edge: [`control::FromSupervisor`] and [`control::ToSupervisor`].
    Control,
    /// Supervisor ⇄ dialer: [`dial::ToDialer`] and [`dial::FromDialer`].
    Dialer,
    /// Dialer ⇄ adapter: [`dial::DialReply`] and [`dial::DialRequest`].
    Dial,
    /// Edge ⇄ keys: [`keys::ToKeys`] and [`keys::FromKeys`].
    Keys,
    /// Edge ⇄ dialer: [`egress::EgressRequest`] and [`egress::EgressReply`].
    Egress,
    /// Edge ⇄ `salsa frame`: [`frame::ToFrame`] and [`frame::FromFrame`].
    Frame,
    /// Edge ⇄ `salsa encode`: [`encode::ToEncode`] and [`encode::FromEncode`].
    Encode,
    /// `salsa frame` ⇄ `salsa encode`: [`picture::FrameToEncode`] and
    /// [`picture::EncodeToFrame`].
    Picture,
    /// Supervisor ⇄ GPU encode broker: [`broker::ToBroker`] and
    /// [`broker::FromBroker`].
    Broker,
    /// Edge ⇄ an agent run's runner (Agents in the app): [`runner::ToRunner`] and [`runner::FromRunner`].
    Runner,
    /// Dialer ⇄ edge, a Salsa client's streams: [`clients::ClientRequest`]
    /// and [`clients::ClientReply`].
    Clients,
}

impl Channel {
    pub const ALL: [Self; 12] = [
        Self::Adapter,
        Self::Control,
        Self::Dialer,
        Self::Dial,
        Self::Keys,
        Self::Egress,
        Self::Frame,
        Self::Encode,
        Self::Picture,
        Self::Broker,
        Self::Runner,
        Self::Clients,
    ];

    pub fn version(self) -> u32 {
        match self {
            Self::Adapter => IPC_VERSION,
            Self::Control => CONTROL_IPC_VERSION,
            Self::Dialer => DIALER_IPC_VERSION,
            Self::Dial => DIAL_IPC_VERSION,
            Self::Keys => keys::KEYS_IPC_VERSION,
            Self::Egress => EGRESS_IPC_VERSION,
            Self::Frame => frame::FRAME_IPC_VERSION,
            Self::Encode => encode::ENCODE_IPC_VERSION,
            Self::Picture => picture::PICTURE_IPC_VERSION,
            Self::Broker => broker::BROKER_IPC_VERSION,
            Self::Runner => runner::RUNNER_IPC_VERSION,
            Self::Clients => CLIENTS_IPC_VERSION,
        }
    }
}

/// A message on one of the channels.
pub trait Message: Serialize + DeserializeOwned {
    /// How many fds travel with this message: at most [`MAX_FDS`].
    fn fds(&self) -> usize {
        0
    }
}

/// The first message each side sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcHello {
    pub ipc_version: u32,
}

/// An SSH target, as the edge hands it to an adapter. It holds no credential: the adapter logs
/// in with a certificate for a key it makes itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshTarget {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Why the target's host key is trusted.
    pub host_trust: HostTrust,
}

/// How a target's host key is trusted: an admin's pin, or a host CA whose
/// host certificate names the target's host. Nothing is trusted on first use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HostTrust {
    /// The host key's fingerprint, `SHA256:` and 43 base64 characters.
    Pin(String),
    /// The host CA's public key, `ALGO BASE64`.
    Ca(String),
}

/// What `ToAdapter::Fetch` asks a host for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FetchKind {
    /// An SSH host's key.
    Ssh,
    /// An RDP host's TLS certificate.
    Rdp,
}

impl FetchKind {
    /// `ssh` or `rdp`: the API's and the audit log's name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ssh => "ssh",
            Self::Rdp => "rdp",
        }
    }
}

/// What a host presented for its trust: what an admin checks before pinning it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HostIdentity {
    /// An SSH host's key: its algorithm (`ssh-ed25519`) and its `SHA256:` fingerprint, the
    /// form a target's `host_trust` pin takes.
    SshKey {
        algorithm: String,
        fingerprint: String,
    },
    /// An RDP host's end-entity certificate: the SHA-256 of its DER in lowercase hex (a target's
    /// `cert_sha256`), its subject and issuer as RFC 4514 strings, and its validity as RFC 3339
    /// UTC times.
    RdpCertificate {
        sha256: String,
        subject: String,
        issuer: String,
        not_before: String,
        not_after: String,
    },
}

/// A key event from the session's controller (SWP `Key`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyInput {
    pub key: String,
    pub code: String,
    /// Shift 1, alt 2, ctrl 4, meta 8.
    pub mods: u8,
    pub text: Option<String>,
    pub action: KeyAction,
    /// The input's number (SWP `Key.seq`), from the browser's controller page only.
    pub seq: Option<u64>,
}

/// Whether a key event is a press, an auto-repeat or a release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyAction {
    Press,
    Repeat,
    Release,
}

/// What a dev endpoint asks the adapter (`salsa serve --dev` only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Query {
    /// The engine's screen: `{"epoch","cols","rows","cursor":{…},"alt_screen","lines"}`.
    Snapshot,
    /// `{"pty_bytes","viewers":[{"viewer_id","diffs","bytes","last_acked"}],
    /// "query_us":{"n","p50","p99","max"},"pss_kb"}`: `pss_kb` is the adapter's own PSS (or
    /// null). An agent session's adapter answers this with `{"pss_kb"}`, and the recorder's
    /// queries below.
    Stats,
    /// The side-effect policy's last 256 events, oldest first, and totals per kind:
    /// `{"events":[{"kind","action","detail","bytes"}],"totals":{"<kind>":{"blocked","allowed"}}}`.
    Policy,
    /// The recorder's counters: `{"recording","mode","input",
    /// "freeze_after_s","records","output_bytes","durable_records","durable_output_bytes",
    /// "segments","pending_bytes","lag_ms","frozen","stalled","lost_records","lost_bytes"}`. A
    /// session that doesn't record answers `null`.
    Recording,
    /// The dev stall (`--dev` only): while true, the recorder seals but writes and syncs nothing,
    /// as a hung disk would. Answered as `Recording`.
    StallSpool(bool),
}

/// How a session's recording treats a spool that falls behind (`[recording] mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordingMode {
    /// Never freezes or ends a session for the spool.
    BestEffort,
    /// Freezes input at `freeze_after_s` of lag, and ends the session at twice that.
    FailClosed,
}

impl RecordingMode {
    /// The config's and the header's name: `best_effort` or `fail_closed`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BestEffort => "best_effort",
            Self::FailClosed => "fail_closed",
        }
    }
}

/// A session's recording, as the edge hands it to the adapter with `Open`
/// or `OpenExec`. The recording file itself is the adapter's fd 5.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingSetup {
    /// The recording's data key: 32 bytes.
    pub key: Secret,
    /// SHA-256 of the header the edge wrote: segment 0's `prev`.
    pub header_sha256: [u8; 32],
    pub mode: RecordingMode,
    /// Whether the controller's input is recorded: false for an agent session.
    pub input: bool,
    /// `fail_closed`'s N, in seconds.
    pub freeze_after_s: u32,
}

/// Everything but the key.
impl std::fmt::Debug for RecordingSetup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecordingSetup")
            .field("header_sha256", &hex(&self.header_sha256))
            .field("mode", &self.mode)
            .field("input", &self.input)
            .field("freeze_after_s", &self.freeze_after_s)
            .finish_non_exhaustive()
    }
}

/// The browser's look (SWP `Appearance`): the engine answers colour and size queries from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Appearance {
    /// Foreground, background, cursor, then palette entries 0–15, each `0xRRGGBB`.
    pub theme: [u32; 19],
    /// The cell's width and height in device pixels.
    pub cell_px: [u16; 2],
}

/// A session's side-effect policy (the edge's `[terminal]` config, per target).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalPolicy {
    /// OSC 52 writes reach the controller's clipboard (`osc52 = "allow-write"`).
    pub clipboard_write: bool,
    /// The OSC 8 link schemes that reach a browser, lowercase.
    pub hyperlink_schemes: Vec<String>,
}

impl Default for TerminalPolicy {
    fn default() -> Self {
        Self {
            clipboard_write: false,
            hyperlink_schemes: vec!["http".into(), "https".into()],
        }
    }
}

/// The most UTF-8 bytes one clipboard transfer may carry, in either direction: its
/// text, and its HTML (the rich clipboard).
pub const MAX_CLIPBOARD_TEXT: u32 = 1024 * 1024;
/// The most bytes of one clipboard transfer's PNG image (the rich clipboard).
pub const MAX_CLIPBOARD_IMAGE: u32 = 8 * 1024 * 1024;

/// A desktop target's clipboard policy: which directions carry
/// text, and how many UTF-8 bytes one transfer may hold. The edge enforces it; an RDP adapter
/// reads it to leave the clipboard channel out, and the RDP and VNC adapters never to ask a
/// server for data it may not take.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardPolicy {
    /// The controller's text may go to the target.
    pub to_remote: bool,
    /// Text copied on the target may go to the controller.
    pub from_remote: bool,
    /// 1 to [`MAX_CLIPBOARD_TEXT`]: of the text, and of the HTML.
    pub max_bytes: u32,
    /// HTML crosses, beside the text (the rich clipboard).
    pub html: bool,
    /// Images cross, as PNG (the rich clipboard).
    pub image: bool,
    /// 1 to [`MAX_CLIPBOARD_IMAGE`]: of an image's PNG.
    pub max_image_bytes: u32,
}

/// An rdp session's GFX profile: what its capability sets let the host
/// send. It is fixed for the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GfxProfile {
    /// `AVC_DISABLED`: ClearCodec, Planar and Progressive. Agents, `lean`, V and rects openers.
    #[default]
    Text,
    /// AVC allowed: a person's `full` session opened over passthrough, on a server whose
    /// `salsa frame` decodes H.264.
    Video,
}

impl GfxProfile {
    /// `"text"` or `"video"`, as the stats and the probe's report write it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Video => "video",
        }
    }

    /// The profile [`Self::name`] gives, if `s` is one.
    pub fn parse(s: &str) -> Option<Self> {
        [Self::Text, Self::Video]
            .into_iter()
            .find(|p| p.name() == s)
    }

    /// `--profile text|video`, as the CLIs take it.
    pub fn parse_arg(s: &str) -> Result<Self, String> {
        Self::parse(s).ok_or_else(|| format!("{s:?} isn't text or video"))
    }
}

impl Default for ClipboardPolicy {
    /// `both`, 1 MiB, every format, and 8 MiB of image.
    fn default() -> Self {
        Self {
            to_remote: true,
            from_remote: true,
            max_bytes: MAX_CLIPBOARD_TEXT,
            html: true,
            image: true,
            max_image_bytes: MAX_CLIPBOARD_IMAGE,
        }
    }
}

impl ClipboardPolicy {
    /// The four values `--clipboard` and the config's `clipboard` take.
    pub const MODES: [&'static str; 4] = ["both", "to-remote", "from-remote", "off"];

    /// The policy for one of [`Self::MODES`], with the default size.
    pub fn from_mode(mode: &str) -> Option<Self> {
        let (to_remote, from_remote) = match mode {
            "both" => (true, true),
            "to-remote" => (true, false),
            "from-remote" => (false, true),
            "off" => (false, false),
            _ => return None,
        };
        Some(Self {
            to_remote,
            from_remote,
            ..Self::default()
        })
    }

    /// The directions' name: one of [`Self::MODES`].
    pub fn mode(&self) -> &'static str {
        match (self.to_remote, self.from_remote) {
            (true, true) => "both",
            (true, false) => "to-remote",
            (false, true) => "from-remote",
            (false, false) => "off",
        }
    }

    /// Whether any direction is allowed.
    pub fn any(&self) -> bool {
        self.to_remote || self.from_remote
    }

    /// The four values `--clipboard-formats`, the config's `clipboard_formats` and the API's
    /// `formats` take: text always, and HTML and images if they cross too.
    pub const FORMAT_SETS: [&'static str; 4] =
        ["text", "text-html", "text-image", "text-html-image"];

    /// The formats that cross: one of [`Self::FORMAT_SETS`].
    pub fn formats(&self) -> &'static str {
        match (self.html, self.image) {
            (false, false) => "text",
            (true, false) => "text-html",
            (false, true) => "text-image",
            (true, true) => "text-html-image",
        }
    }

    /// Sets the formats to one of [`Self::FORMAT_SETS`]: `None` if `set` isn't one.
    pub fn set_formats(&mut self, set: &str) -> Option<()> {
        Self::FORMAT_SETS.contains(&set).then(|| {
            self.html = set.contains("html");
            self.image = set.contains("image");
        })
    }
}

/// Clipboard bytes on their way between a controller and a target: an image's PNG or DIB.
/// `Debug` prints their length, and they are zeroized on drop.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipBytes(Vec<u8>);

impl ClipBytes {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for ClipBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ClipBytes({} bytes)", self.0.len())
    }
}

impl Drop for ClipBytes {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.0);
    }
}

impl zeroize::ZeroizeOnDrop for ClipBytes {}

/// One copy's every format (the rich clipboard): its text, its HTML (a fragment, as a browser's
/// `text/html` holds it) and its image (a PNG). Each is optional; a clip with neither HTML nor
/// an image is text alone, which travels as `Clipboard { text }`. `Debug` prints sizes only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichClip {
    pub text: Option<ClipText>,
    pub html: Option<ClipText>,
    pub png: Option<ClipBytes>,
}

/// Text alone.
impl From<ClipText> for RichClip {
    fn from(text: ClipText) -> Self {
        Self {
            text: Some(text),
            ..Self::default()
        }
    }
}

/// Text alone.
impl From<&str> for RichClip {
    fn from(text: &str) -> Self {
        ClipText::from(text).into()
    }
}

impl RichClip {
    /// Whether it holds no format at all.
    pub fn is_empty(&self) -> bool {
        self.text.is_none() && self.html.is_none() && self.png.is_none()
    }

    /// Whether it holds a format beyond text.
    pub fn is_rich(&self) -> bool {
        self.html.is_some() || self.png.is_some()
    }

    /// The formats it holds, in [`ClipboardPolicy::FORMAT_SETS`]' order, as the audit names them:
    /// `text,html,image`.
    pub fn formats(&self) -> String {
        let mut out = Vec::new();
        if self.text.is_some() {
            out.push("text");
        }
        if self.html.is_some() {
            out.push("html");
        }
        if self.png.is_some() {
            out.push("image");
        }
        out.join(",")
    }

    /// Its bytes in all: the text's and the HTML's UTF-8, and the image's.
    pub fn len(&self) -> usize {
        self.text.as_ref().map_or(0, ClipText::len)
            + self.html.as_ref().map_or(0, ClipText::len)
            + self.png.as_ref().map_or(0, ClipBytes::len)
    }
}

/// Which way a clipboard text goes. The adapter's refusal notices and the
/// edge's gate share these names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClipDirection {
    ToRemote,
    FromRemote,
}

impl ClipDirection {
    /// The audit detail's `direction`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ToRemote => "to_remote",
            Self::FromRemote => "from_remote",
        }
    }

    /// The [`Notice`]'s `kind`.
    pub fn notice_kind(self) -> &'static str {
        match self {
            Self::ToRemote => "clipboard_to_remote",
            Self::FromRemote => "clipboard_from_remote",
        }
    }

    /// The direction a notice of `kind` is about, if it is a clipboard notice.
    pub fn of_notice(kind: &str) -> Option<Self> {
        [Self::ToRemote, Self::FromRemote]
            .into_iter()
            .find(|d| d.notice_kind() == kind)
    }
}

/// Why a clipboard transfer was refused: the [`Notice`]'s `detail` and the audit entry's
/// `reason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClipReason {
    Policy,
    Size,
    Rate,
    Unsupported,
    /// The installation's DLP webhook didn't allow the transfer: it said no, or it didn't answer
    /// in time (it fails closed). The edge's alone: an adapter's notice never names it.
    Dlp,
}

impl ClipReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Policy => "policy",
            Self::Size => "size",
            Self::Rate => "rate",
            Self::Unsupported => "unsupported",
            Self::Dlp => "dlp",
        }
    }

    /// A notice's `detail`, if it is one of the reasons an adapter may give: never [`Self::Dlp`],
    /// which the edge alone decides.
    pub fn parse(detail: &str) -> Option<Self> {
        [Self::Policy, Self::Size, Self::Rate, Self::Unsupported]
            .into_iter()
            .find(|r| r.as_str() == detail)
    }

    /// A notice's `detail` for a refusal of `format` (the rich clipboard): the reason alone for
    /// text, and `REASON:html` or `REASON:image` for the format that was refused.
    pub fn detail(self, format: ClipFormat) -> String {
        match format {
            ClipFormat::Text => self.as_str().to_owned(),
            other => format!("{}:{}", self.as_str(), other.as_str()),
        }
    }

    /// A notice's `detail` as [`Self::detail`] makes it: its reason and its format.
    pub fn parse_detail(detail: &str) -> Option<(Self, ClipFormat)> {
        match detail.split_once(':') {
            None => Some((Self::parse(detail)?, ClipFormat::Text)),
            Some((reason, format)) => Some((Self::parse(reason)?, ClipFormat::parse(format)?)),
        }
    }
}

/// One of a copy's formats (the rich clipboard), as the audit and the notices name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClipFormat {
    Text,
    Html,
    Image,
}

impl ClipFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Html => "html",
            Self::Image => "image",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [Self::Text, Self::Html, Self::Image]
            .into_iter()
            .find(|f| f.as_str() == name)
    }

    /// The format a refusal of a copy that held `clip`'s formats names: its text if it had one,
    /// else its image, else its HTML.
    pub fn named(clip: &RichClip) -> Self {
        if clip.text.is_some() || clip.is_empty() {
            Self::Text
        } else if clip.png.is_some() {
            Self::Image
        } else {
            Self::Html
        }
    }
}

/// Clipboard text on its way between a controller and a target. `Debug` prints its length and
/// never the text, and the bytes are zeroized on drop.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipText(String);

impl ClipText {
    pub fn new(text: String) -> Self {
        Self(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The text's length in UTF-8 bytes.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The text itself, for a receiver that zeroizes or hands it on.
    pub fn into_string(mut self) -> String {
        std::mem::take(&mut self.0)
    }
}

impl From<String> for ClipText {
    fn from(text: String) -> Self {
        Self(text)
    }
}

impl From<&str> for ClipText {
    fn from(text: &str) -> Self {
        Self(text.to_owned())
    }
}

impl std::fmt::Debug for ClipText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ClipText({} bytes)", self.0.len())
    }
}

impl Drop for ClipText {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.0);
    }
}

impl zeroize::ZeroizeOnDrop for ClipText {}

/// A mouse event from the session's controller (SWP `Mouse`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MouseInput {
    pub action: MouseAction,
    pub button: MouseButton,
    /// Shift 1, alt 2, ctrl 4, meta 8.
    pub mods: u8,
    /// Device pixels from the text area's top-left.
    pub x: u32,
    pub y: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseAction {
    Press,
    Release,
    Motion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseButton {
    None,
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
    Back,
    Forward,
}

/// A VNC target, as the edge hands it to an adapter: for logs, since the dialer dials it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VncTarget {
    pub host: String,
    pub port: u16,
    /// The user that Apple Remote Desktop authentication, or VeNCrypt's Plain, sends with the
    /// password: "" for none, when the target's password is VNC authentication's alone.
    pub user: String,
    /// How the server's TLS certificate is trusted, for VeNCrypt's X.509 sub-types: with one, the
    /// adapter connects over VeNCrypt or not at all.
    pub cert: Option<VncCert>,
}

/// How a vnc target trusts its VNC server's certificate for VeNCrypt: its pin, or a CA that signed
/// it for the target's host. Nothing is trusted on first use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum VncCert {
    /// The SHA-256 of the certificate's DER.
    Pin([u8; 32]),
    /// The CA's certificates, in PEM: the chain is checked to one of them, with the target's host
    /// as the name.
    Ca(String),
    /// The web PKI's roots, compiled into the adapter, with the target's host as the name.
    WebPki,
}

/// An RDP target, as the edge hands it to an adapter. The dialer dials
/// `host` and `port`; the adapter logs them, and checks the server's certificate against
/// `cert_sha256` before any credential leaves it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdpTarget {
    pub host: String,
    pub port: u16,
    /// The user without its domain, and the domain: "" for none (`USER` and `USER@DOMAIN` have
    /// none; `DOMAIN\USER` splits at its `\`).
    pub user: String,
    pub domain: String,
    /// The SHA-256 of the server's TLS certificate (its DER).
    pub cert_sha256: [u8; 32],
}

/// A session host behind an RDS broker: its DNS name in lowercase, which the
/// adapter asks the dialer for by `DialRequest::SessionHost`, its port, and its certificate's pin.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdpSessionHost {
    pub host: String,
    pub port: u16,
    pub cert_sha256: [u8; 32],
}

/// The pin as hex.
impl std::fmt::Debug for RdpSessionHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RdpSessionHost")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("cert_sha256", &hex(&self.cert_sha256))
            .finish()
    }
}

/// The pin as hex.
impl std::fmt::Debug for RdpTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let pin = hex(&self.cert_sha256);
        f.debug_struct("RdpTarget")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("domain", &self.domain)
            .field("cert_sha256", &pin)
            .finish()
    }
}

/// An rdp session's credentials. Its `Debug` shows the secret's name and
/// length only: [`NamedSecret`]'s redacts it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RdpCredentials {
    /// The target's vaulted password, for `RdpTarget.user`.
    Vault(NamedSecret),
    /// The person who opens the target types their account in one sign-in round, answered
    /// within `timeout_s`.
    Prompt { timeout_s: u32 },
}

/// Its secret is a [`Secret`], zeroized when dropped.
impl zeroize::ZeroizeOnDrop for RdpCredentials {}

/// How an rdp session logs in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdpLogin {
    pub auth: RdpAuth,
    pub logon: RdpLogon,
}

/// How the session signs in: CredSSP's mechanism, NTLM only for a target that opted in, never as
/// a fallback; or, by a target's opt-in, no NLA at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RdpAuth {
    Ntlm,
    Kerberos(KerberosLogin),
    /// A host without NLA (xrdp): the X.224 request asks for TLS alone, and once the server's
    /// certificate matched the pin the account goes in the Client Info PDU, for the host's own
    /// logon. Never a fallback: a target that has it asks for nothing else.
    Tls,
}

/// A Kerberos target's realm, KDC and service host.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KerberosLogin {
    /// Uppercased.
    pub realm: String,
    /// `tcp://HOST[:PORT]` or `https://HOST[:PORT]/PATH`, as the inventory stores it.
    pub kdc: String,
    /// The KDC proxy's certificate pin: `Some` for an https kdc.
    pub kdc_cert_sha256: Option<[u8; 32]>,
    /// The service principal's host, `TERMSRV/<spn_host>`: the target's `spn_host`, else its
    /// host.
    pub spn_host: String,
}

/// The pin as hex.
impl std::fmt::Debug for KerberosLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KerberosLogin")
            .field("realm", &self.realm)
            .field("kdc", &self.kdc)
            .field(
                "kdc_cert_sha256",
                &self.kdc_cert_sha256.as_ref().map(|p| hex(p)),
            )
            .field("spn_host", &self.spn_host)
            .finish()
    }
}

/// What the host receives: the inventory's `rdp_logon`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RdpLogon {
    /// The password, delegated in CredSSP's `TSPasswordCreds`.
    Delegate,
    /// Restricted Admin: no password; the host logs the user on from the authentication alone.
    RestrictedAdmin,
}

impl RdpLogon {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Delegate => "delegate",
            Self::RestrictedAdmin => "restricted-admin",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "delegate" => Some(Self::Delegate),
            "restricted-admin" => Some(Self::RestrictedAdmin),
            _ => None,
        }
    }
}

/// The pointer from a desktop session's controller (SWP `Pointer`), in surface pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PointerInput {
    pub x: u16,
    pub y: u16,
    /// The buttons held: 1 left, 2 middle, 4 right.
    pub buttons: u8,
    /// One wheel notch at (x, y).
    pub wheel: Option<WheelStep>,
    /// The page has locked the pointer (SWP `Pointer.dx` and `dy`): it moved this far, in desktop
    /// pixels, since the last `Pointer`, and (x, y) is where the page draws it. A host that takes
    /// relative input gets the motion; any other, the position.
    pub relative: Option<(i16, i16)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WheelStep {
    Up,
    Down,
    Left,
    Right,
}

/// The largest batch of display messages in one [`FromAdapter::Display`]: 1 MiB of them.
pub const MAX_DISPLAY_BATCH: usize = 1024 * 1024;

/// One encoded SWP message of a desktop session's display stream, for its viewers: `channel` 16
/// (display) or 4 (cursor).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayOut {
    pub channel: u64,
    pub message: Vec<u8>,
}

/// Never the message, which is pixels.
impl std::fmt::Debug for DisplayOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "DisplayOut({}, {} bytes)",
            self.channel,
            self.message.len()
        )
    }
}

/// What the program asked for (SWP `Modes`): how much mouse input the browser sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Modes {
    /// 0 none, 1 X10, 2 normal, 3 button motion, 4 any motion.
    pub mouse: u8,
    pub focus: bool,
    pub alt_scroll: bool,
    /// The program asked for key releases (kitty's report-event-types flag).
    pub releases: bool,
}

/// A side effect the policy decided (SWP `Notice`), for the session's viewers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    /// `clipboard_write`, `clipboard_read`, `hyperlink`, `file_transfer` or `graphics`; in a
    /// desktop session `recording`, and an adapter's own clipboard refusals:
    /// `clipboard_to_remote` or `clipboard_from_remote` ([`ClipDirection`]), with `detail` a
    /// [`ClipReason`] (`policy`, `unsupported` or `size`), and `:html` or `:image` when that
    /// format alone was refused ([`ClipReason::detail`]).
    pub kind: String,
    /// Blocked (false) or allowed (true).
    pub allowed: bool,
    /// Events since the last notice of this kind; at least 1.
    pub count: u64,
    pub detail: Option<String>,
    /// For the controller's connection only (an allowed clipboard write); otherwise for every
    /// attached viewer.
    pub controller_only: bool,
}

/// Edge → adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToAdapter {
    /// Connect to the target and start a shell on a PTY of this size, with `viewer_id` as the
    /// controller's viewer, the browser's appearance (or the defaults) and the target's
    /// side-effect policy. Sent once, first.
    Open {
        target: SshTarget,
        cols: u16,
        rows: u16,
        viewer_id: String,
        appearance: Appearance,
        policy: TerminalPolicy,
        /// The target's vaulted password (its `password_ref`), tried after the certificate when
        /// the target allows `password`.
        password: Option<NamedSecret>,
        /// How long a keyboard-interactive prompt waits for the controller's answer, in seconds.
        prompt_timeout_s: u32,
        /// The session's recording: its data key and policy. The adapter
        /// appends it to its fd 5.
        recording: Option<RecordingSetup>,
        /// A watch session's tty job, a [`valid_job_id`]: the adapter
        /// runs `script::watch(job)` instead of a shell, and its engine writes no query answers.
        /// `None` for a person's own terminal.
        watch: Option<String>,
        /// A target reached over WebSocket: SSH inside it.
        websocket: Option<WebSocketTransport>,
    },
    /// A key from the controller. The edge drops other viewers' keys.
    Key(KeyInput),
    /// The controller resized the terminal: a new geometry epoch.
    Resize { cols: u16, rows: u16 },
    /// Close the session and exit.
    Shutdown,
    /// A paste from the controller, at most 1 MiB, with its input number (SWP `Paste.seq`).
    Paste { text: String, seq: Option<u64> },
    /// A new viewer joined: send it a full diff.
    AddViewer { viewer_id: String },
    /// A viewer reconnected: send it a diff from the screen at `last_seq`, or a full one.
    Resume { viewer_id: String, last_seq: u64 },
    /// A viewer's connection dropped: stop sending it diffs, but keep its slot.
    Detach { viewer_id: String },
    /// A viewer closed: forget it.
    RemoveViewer { viewer_id: String },
    /// A viewer's client applied diff `seq`.
    Ack { viewer_id: String, seq: u64 },
    /// A viewer's outgoing queue at the edge crossed [`VIEWER_BACKPRESSURE_BYTES`], in either
    /// direction.
    ViewerBackpressure {
        viewer_id: String,
        queued_bytes: u64,
    },
    /// A dev endpoint's question; answered with `FromAdapter::Reply` and the same `id`.
    Query { id: u64, query: Query },
    /// A mouse event from the controller. The edge drops other viewers'.
    Mouse(MouseInput),
    /// The controller's terminal gained (true) or lost focus.
    Focus(bool),
    /// The controller's appearance changed.
    Appearance(Appearance),
    /// Connect to the target for shell jobs (an agent session): authenticate, but request no PTY
    /// and no shell. `job_ttl_s` is how long a finished job's spool directory is kept;
    /// `max_sessions` is how many channels the session may hold open at once (the target's
    /// `MaxSessions`). Sent once, first, instead of `Open`.
    ///
    /// `sudo_path` is the target's sudo, and `secrets` are the vault secrets bound to the target
    /// when the session opened: output masking uses them. `password` is
    /// the target's vaulted password, tried after the certificate. Agent sessions never answer
    /// keyboard-interactive prompts.
    OpenExec {
        target: SshTarget,
        job_ttl_s: u64,
        max_sessions: u16,
        sudo_path: String,
        secrets: Vec<NamedSecret>,
        password: Option<NamedSecret>,
        /// The session's recording, as `Open`'s.
        recording: Option<RecordingSetup>,
        /// A target reached over WebSocket, as `Open`'s.
        websocket: Option<WebSocketTransport>,
    },
    /// A job request on an agent session; answered with `FromAdapter::Job` and the same `id`.
    Job { id: u64, request: JobRequest },
    /// A file request on an agent session; answered with `FromAdapter::Fs` and the same `id`.
    Fs { id: u64, request: FsRequest },
    /// The dev probe (`salsa serve --dev` only): try something the sandbox
    /// forbids. A terminal session's adapter answers with `FromAdapter::Reply` and the same `id`.
    Probe { id: u64, probe: Probe },
    /// The answer to `FromAdapter::CertificateRequest`: a user certificate for the session's key,
    /// `ssh-ed25519-cert-v01@openssh.com BASE64`, and when to renew it, in Unix seconds.
    Certificate { certificate: String, renew_at: u64 },
    /// `FromAdapter::CertificateRequest` was refused, or not answered in time.
    CertificateRefused { message: String },
    /// The controller's answers to `FromAdapter::AuthPrompt` round `round`, one per prompt, in
    /// order.
    AuthAnswer { round: u32, answers: Answers },
    /// A record of an agent session's recording that the edge captured: one of kinds 16–19 (a
    /// call, its request and reply bytes, and its reply's end), at most `MAX_RECORD` bytes.
    /// The adapter records it at the time it takes it; it refuses others.
    /// `payload` is recorded content, which never reaches a log.
    Record { kind: u8, payload: Vec<u8> },
    /// A history request: rebuild the session's absolute lines `[first,
    /// first + count)` by replaying its recorded output at the header's size. Answered with
    /// `FromAdapter::History` and the same `id`, after each `HistoryData` piece.
    History {
        id: u64,
        first: u64,
        count: u32,
        cols: u16,
        rows: u16,
    },
    /// The next piece of a history request's output and resizes, in recorded order: at most
    /// 256 KiB of output. `last` when the recording has no more.
    HistoryData {
        id: u64,
        steps: Vec<ReplayStep>,
        last: bool,
    },
    /// Kill the agent session's jobs, handled ahead of the request queue:
    /// refuse new requests, drop the queued jobs, wait for the launches in progress, then stop
    /// every job the session launched plus `jobs` (the records' ids on this target) by process
    /// group, TERM then KILL `grace_ms` later. Answered with `FromAdapter::Killed` and the same
    /// `id`; the edge sends `Shutdown` after it.
    Kill {
        id: u64,
        jobs: Vec<String>,
        grace_ms: u32,
    },
    /// Connect to a VNC target and translate its desktop into the display stream,
    /// with `viewer_id` as the controller's viewer and the target's vaulted VNC
    /// password, if it has one. Sent once, first, instead of `Open`.
    OpenVnc {
        target: VncTarget,
        viewer_id: String,
        password: Option<NamedSecret>,
        /// The session's recording, as `Open`'s.
        recording: Option<RecordingSetup>,
        /// An agent's session: lossless encodings only, and the edge's
        /// call records ([`ToAdapter::Record`]) go into the recording.
        agent: bool,
        /// A target reached over WebSocket: RFB inside it.
        websocket: Option<WebSocketTransport>,
        /// The target's clipboard policy, which the edge enforces. With `from_remote`
        /// off the adapter never asks the server for its text (the Extended Clipboard's
        /// `request`) and inflates no `provide`: it tells the edge of each text offered with a
        /// `policy` notice instead. A plain cut text, which comes unasked, still goes to the edge.
        clipboard: ClipboardPolicy,
    },
    /// The pointer from the desktop session's controller. The edge drops other viewers'.
    Pointer(PointerInput),
    /// A key from the desktop session's controller: an X keysym, pressed or released, and the
    /// set-1 scancode of the key that made it, if the page knew one (SWP `KeySym.code`). The VNC
    /// adapter sends both as QEMU's Extended Key Event to a server that confirmed it; the RDP
    /// adapter types the keysym.
    KeySym {
        keysym: u32,
        down: bool,
        code: Option<u16>,
    },
    /// Connect to an RDP target and relay its graphics pipeline as the display stream,
    /// with `viewer_id` as the controller's viewer. Sent once, first, instead of
    /// `Open`.
    OpenRdp {
        target: RdpTarget,
        viewer_id: String,
        /// Whose credentials: the target's vaulted password, or the person who opens
        /// it types their account.
        credentials: RdpCredentials,
        /// How it logs in: Kerberos or NTLM, and the logon.
        login: RdpLogin,
        /// The desktop to ask for: `Open.size`, else 1024 × 768.
        width: u16,
        height: u16,
        /// The session's recording, as `Open`'s.
        recording: Option<RecordingSetup>,
        /// The target's clipboard policy: with no direction allowed the adapter
        /// attaches no clipboard channel, and with `from_remote` off it asks the server for no
        /// data.
        clipboard: ClipboardPolicy,
        /// An agent's session: the agent profile's performance flags, and
        /// the edge's call records ([`ToAdapter::Record`]) go into the recording.
        agent: bool,
        /// The session's GFX profile: an agent's is always [`GfxProfile::Text`].
        profile: GfxProfile,
        /// The keyboard layout to connect with: `Open.keyboard`, or for an agent's session the one
        /// the target's Windows session has ([`FromAdapter::Desk`]). `None` connects with US.
        keyboard: Option<layout::KeyboardLayout>,
        /// The desktop scale factor to connect with, in percent: `Open.scale`, with
        /// `width` and `height` in device pixels. `None`, and every agent's session, connects
        /// without one.
        scale: Option<u16>,
        /// The target's session hosts, when it is an RDS farm's broker: a
        /// redirect is followed only to one of these, by the name the broker gave, and only to
        /// a host whose certificate is its pin. Empty: a redirect ends the session.
        session_hosts: Vec<RdpSessionHost>,
        /// The target's sound: off, the adapter joins no RDPSND channel,
        /// static or dynamic, so the session takes none of the host's sound. An agent's session
        /// takes none either way.
        audio: bool,
        /// AAC passthrough: the person who opens it plays AAC-LC (`Open.audio` `aac`), so the
        /// adapter takes a host's AAC before its PCM, and passes it through as [`AudioFrame`]s
        /// with `aac`. Without it, the host's PCM alone, encoded to Opus.
        audio_aac: bool,
        /// A lean session, which no `salsa frame` draws for: it advertises
        /// none of the bitmap codecs only `salsa frame` decodes (RemoteFX and NSCodec), so a host
        /// sends it neither their surface bits nor RemoteFX inside GFX.
        lean: bool,
        /// The host doesn't reset its graphics pipeline in-channel (its target's probe found no
        /// reset), so the adapter makes each [`ToAdapter::NewEpoch`]'s `Epoch` by an ARC reconnect
        /// (PLAN §5.1): a new connection through the dialer, the pin checked again, the
        /// Auto-Reconnect Cookie the host gave, and the session's login, which it keeps for that.
        reconnect: bool,
        /// Which ways files may go, by the clipboard and by the drive: with neither, the adapter
        /// does no file work on any channel. An agent's session moves none.
        files: FilesPolicy,
    },
    /// A key from the desktop session's controller: a set-1 scancode, 0xE0xx for a prefixed key.
    Scancode { code: u16, down: bool },
    /// Every pacer of the session has finished the display frames up to `frame` (a
    /// `FrameEnd.frame`): `salsa frame`, and the passthrough primary's egress or the
    /// replay buffer. `queue_bytes` is the display bytes queued between the
    /// gateway and the screen, 0 when unavailable: the target's acks carry it as `queueDepth`.
    /// `render_ms` (RDP QoE frame acks) is the newest decode and render time of the screen that
    /// paces them, 0 when unknown: the passthrough primary's while it paces, else `salsa
    /// frame`'s. The target's QoE frame acks carry it as `timeDiffEDR`.
    FramesDone {
        frame: u64,
        queue_bytes: u32,
        render_ms: u16,
    },
    /// A `lean` session's primary is away or detached (`suppress`), or back: the RDP
    /// adapter sends the target a Suppress Output PDU when the target allows one. The VNC adapter
    /// ignores it.
    SuppressOutput { suppress: bool },
    /// Start a new `Epoch`. On RDP that means re-advertising the graphics pipeline's
    /// capabilities, which a host from GFX 10.3 on answers with a reset and a whole repaint, or,
    /// with `OpenRdp.reconnect`, an ARC reconnect, whose new pipeline's confirm starts it. The
    /// adapter answers each with [`FromAdapter::EpochAnswer`]. The VNC adapter makes it a refresh
    /// (a full update request's `Epoch`) and answers `started: true` after that `Epoch`;
    /// the SSH adapter ignores it.
    NewEpoch,
    /// The desktop session's controller's clipboard text, which the edge allowed, in
    /// order with its keys.
    Clipboard { text: ClipText },
    /// The desktop session's controller's lock states: `Sync.locks`, bit 0 Scroll Lock,
    /// bit 1 Num Lock, bit 2 Caps Lock, bit 3 Kana Lock, in order with its keys. The RDP adapter
    /// sends it as a `TS_SYNC_EVENT`; the VNC adapter toggles the server's lock keys to it, where
    /// the server reports its LED state.
    Sync { locks: u8 },
    /// The session's controller's playout delay (SWP `AudioDelay.ms`): how long a sample
    /// that reaches its page waits before the speaker. The RDP adapter adds it to its Wave
    /// Confirms; the VNC adapter ignores it.
    AudioDelay { ms: u16 },
    /// The desktop the session's controller's page now wants (SWP `Resize`, as it came:
    /// the width even, each side 200–8192, the scale 100–500). The RDP adapter asks the host for
    /// it on the Display Control channel, keeping only the newest; the VNC adapter as a
    /// SetDesktopSize, once the server has sent an ExtendedDesktopSize, ignoring the scale.
    DesktopResize { width: u16, height: u16, scale: u16 },
    /// Dial the binding's address (the dialer's, under the destination policy),
    /// and answer what the host presents for its trust with `Fetched`, or `Failed`: an SSH host's
    /// key, from a key exchange that stops before any authentication; an RDP host's certificate,
    /// from the X.224 exchange and a TLS handshake that refuses it, so nothing more is sent. Then
    /// exit. `host` is for the logs and the TLS name. Sent once, first.
    Fetch {
        kind: FetchKind,
        host: String,
        port: u16,
    },
    /// On an `OpenExec` session, read the title of the
    /// window an act is in on X display `:display` of the target's machine, over a relay the
    /// adapter runs there: the top-level window at `at` (screen pixels), else the window with the
    /// focus. Answered with `FromAdapter::Window` and the same `id`, within
    /// `salsa_xwindow::DEADLINE`.
    Window {
        id: u64,
        display: u32,
        at: Option<(u16, u16)>,
    },
    /// A step of a person's file transfer `transfer`: on a terminal session (`Open`) over SFTP on
    /// the session's own SSH connection, as its account; on a files connection (`OpenFiles`) over
    /// that; on an rdp session, a download of what was copied or written there
    /// ([`FileSource::Copied`]). Answered with `FromAdapter::File` and the same `id`, but a `Cancel`
    /// with `id` 0, which has no answer. A transfer's steps are answered in order, and the edge
    /// has at most [`FILE_WINDOW`] `Read`s or `Write`s unanswered; `Cancel` at any time.
    /// `List`, `Stat`, `MakeFolder` and `Held` belong to no transfer.
    File {
        id: u64,
        transfer: u64,
        step: FileStep,
    },
    /// On an `OpenExec` session on a Windows machine's
    /// SSH server, read the title of the window an act is in on the desktop of the session's
    /// account, from the window reader in that account's session (`salsa window-reader`), over a
    /// relay the adapter keeps running there: the top-level window at `at` (screen pixels), else
    /// the foreground window. Answered with `FromAdapter::Window` and the same `id`; the first
    /// read also starts the relay, which may take longer than `salsa_xwindow::DEADLINE`.
    WindowsTitle { id: u64, at: Option<(u16, u16)> },
    /// Watching in depth: on a tty job's watch session (`Open.watch`), the viewer whose slot holds
    /// the agent session's lease, whose diffs acknowledge its numbered input (`echo_ack`) for its
    /// typeahead; `None` while no viewer holds it. The edge sends it at each lease change.
    Holder { viewer_id: Option<String> },
    /// The link a person's rdp session answers the target's autodetect requests from
    /// (`docs/design/display-and-media.md` §2.3): an RTT request's answer waits `rtt_ms`, and a
    /// bandwidth measurement takes at least the time the person's link carries the display
    /// stream the window became at `kbps` (kilobits of display messages a second; 0 for no
    /// bound, the target leg's own). The edge sends it when it changes; the VNC and SSH adapters
    /// ignore it.
    Link { rtt_ms: u32, kbps: u32 },
    /// The outage model (`locking: fail_closed`): the node is fenced, and the session's input
    /// is frozen while `locked`, as a recording that fell behind freezes it. The session's
    /// recorder holds the state, tells the edge with a `locking` notice, and a desktop lets go
    /// of what is held down. A session with no recorder ignores it.
    Lock { locked: bool },
    /// The rich clipboard: the desktop session's controller's clipboard with a format beyond
    /// text, which the edge allowed, the formats the policy refuses left out; in order with its
    /// keys, as `Clipboard` is. An adapter that can't carry a format leaves it out, and with none
    /// left it sends an `unsupported` notice.
    RichClipboard { clip: RichClip },
    /// VNC pacing (`docs/design/display-and-media.md` §6): whether the link of viewer
    /// `viewer_id` of a vnc desktop holds as many bytes in flight as it carries, its
    /// bandwidth-delay product. The session asks its server for no update while a viewer's is
    /// `full`; a viewer that detaches or goes holds nothing, as with `ViewerBackpressure`. The
    /// edge sends it at each change, for the person who opened the desktop, to a person's vnc
    /// session alone; an agent's is never told, and the RDP and SSH adapters ignore it.
    LinkFull { viewer_id: String, full: bool },
    /// Tight's JPEG (`docs/design/display-and-media.md` §6): whether a person's vnc session asks
    /// its server for JPEG (a quality level), which its display stream then carries as SWP's
    /// `jpeg` codec. The edge says `on` while a passthrough primary on the LAN watches and no
    /// viewer takes rects, and sends it at each change, to a person's vnc session alone; an
    /// agent's never asks, and the RDP and SSH adapters ignore it.
    Jpeg { on: bool },
    /// The ack floor on VNC (`docs/design/display-and-media.md` §3): whether an agent's vnc
    /// session asks its server for at most one update every [`PACED_EVERY`]. The edge sends it at
    /// each change, to an agent's vnc session alone. `on: false` asks for the next at once, and
    /// is answered with `FromAdapter::CaughtUp` and its `seq`, unless another `Paced` came first.
    /// `on: true` while it paces already is a closer look: the next [`LOOK_UPDATES`] requests don't
    /// wait.
    Paced { on: bool, seq: u32 },
    /// Whether an agent's vnc desktop still answers (`docs/design/display-and-media.md` §6): asks
    /// its server for a pixel, whatever request it has already, and is answered with
    /// `FromAdapter::Alive` and its `seq` once an update has come. To an agent's vnc session alone.
    Alive { seq: u32 },
    /// Connect for files alone: a files connection, which moves the files of a desktop session
    /// another adapter has. Answered `Opened` or `Failed`, with the certificate exchange before it
    /// for an ssh source; then it takes `File` and `Shutdown` alone. Sent once, first, instead of
    /// `Open`.
    OpenFiles { source: FilesSource },
    /// Files the page offers an rdp session: they are in its drive, and with `clipboard` on its
    /// clipboard too, in place of what was there. Their bytes are asked for as the host reads them
    /// (`FromAdapter::FileWanted`), any of them, at any offset, more than once. An offer stays
    /// readable until its `FileOfferEnd`.
    FileOffer {
        offer: u64,
        clipboard: bool,
        files: Vec<OfferedFile>,
    },
    /// The offer is gone: every read of it fails from now on, and the host's clipboard is emptied
    /// if it still holds it.
    FileOfferEnd { offer: u64 },
    /// The answer to `FromAdapter::FileWanted`: exactly the bytes asked for.
    FileBytes {
        id: u64,
        answer: Result<FileBytes, JobError>,
    },
    /// Nothing more of `FromAdapter::FilesCopied`'s `offer` will be read.
    CopiedEnd { offer: u64 },
    /// A file moved by a way this session's adapter didn't see the end of (an offer's file, a files
    /// connection's): the `file` event for its recording.
    FileMark {
        way: FileWay,
        upload: bool,
        path: String,
        bytes: u64,
        /// `done`, `cancelled` or `failed`.
        outcome: String,
    },
}

/// The most bytes of one piece of a file transfer: a `Write`'s data, a `Data` answer's, a
/// `FileBytes`'. A session's other messages wait behind one piece at most.
pub const FILE_PIECE: usize = 256 * 1024;
/// The most pieces of one transfer on their way at once: `Read`s or `Write`s the edge has no
/// answer to yet; for the files a session offers, `FileWanted`s the adapter has none to.
pub const FILE_WINDOW: usize = 8;
/// The most files of one transfer, offer or copy.
pub const MAX_FILES: usize = 10_000;

/// How a file goes between a person's page and a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FileWay {
    /// The target's folders, over SFTP.
    Folder,
    /// The remote desktop's clipboard (RDP).
    Clipboard,
    /// The drive the remote desktop sees (RDP).
    Drive,
    /// A one-time address the remote computer opens.
    Link,
}

impl FileWay {
    /// The API's, SWP's and the audit log's name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Folder => "folder",
            Self::Clipboard => "clipboard",
            Self::Drive => "drive",
            Self::Link => "link",
        }
    }

    /// The way `name` names, if it is one.
    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Folder, Self::Clipboard, Self::Drive, Self::Link]
            .into_iter()
            .find(|w| w.as_str() == name)
    }
}

/// Which ways an rdp session's files may go: its target's `files` setting, for a person's session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesPolicy {
    /// From the page to the target.
    pub upload: bool,
    /// From the target to the page.
    pub download: bool,
}

/// What a files connection reaches ([`ToAdapter::OpenFiles`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilesSource {
    /// An ssh target, logged in to as a session is, for its SFTP subsystem alone.
    Ssh {
        target: Box<SshTarget>,
        password: Option<NamedSecret>,
        websocket: Option<WebSocketTransport>,
    },
    /// The file server of the Salsa client on the desktop's own computer.
    Client,
}

/// A file or folder the page offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferedFile {
    /// Relative, `/` between its parts; the edge checked each part.
    pub path: String,
    pub folder: bool,
    pub size: u64,
    /// Unix seconds.
    pub modified_at: Option<i64>,
}

/// A file or folder copied on the target, or written to the session's drive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopiedFile {
    /// Relative, `/` between its parts.
    pub path: String,
    pub folder: bool,
    /// `None` when the host doesn't say, or is still writing it.
    pub size: Option<u64>,
    /// Unix seconds.
    pub modified_at: Option<i64>,
}

/// A file's bytes, which print as their count.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileBytes(pub Vec<u8>);

/// Never the data, which is the person's file.
impl std::fmt::Debug for FileBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} bytes", self.0.len())
    }
}

/// What a download reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileSource {
    /// A path on the target: relative to the account's home folder unless absolute.
    Path(String),
    /// File `file` of `FromAdapter::FilesCopied`'s `offer`.
    Copied { offer: u64, file: u32 },
}

/// What an upload does when its name is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IfExists {
    /// The file there is replaced, and keeps its permission bits.
    Replace,
    /// The upload gets a free name: `NAME (1).EXT`.
    KeepBoth,
    /// The upload fails ([`JobErrorCode::Exists`]).
    Fail,
}

/// What an entry of a folder is, a symlink's being what it points to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileKind {
    File,
    Folder,
    /// A device, a socket, a broken link: nothing that moves.
    Other,
}

/// An entry of a folder on the target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    pub kind: FileKind,
    pub size: Option<u64>,
    /// Unix seconds.
    pub modified_at: Option<i64>,
    /// Whether `name` names it: false for a name that isn't UTF-8, shown as well as it can be,
    /// which goes down only inside its folder.
    pub usable: bool,
}

/// A file or folder of a [`FileStep::GetMany`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManyItem {
    /// Relative, `/` between its parts.
    pub name: String,
    pub folder: bool,
    pub size: Option<u64>,
    /// Unix seconds.
    pub modified_at: Option<i64>,
    /// Why it couldn't be read, when it couldn't: it has no bytes.
    pub skipped: Option<String>,
}

/// An upload still open on the target ([`FileStep::Held`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldPut {
    pub transfer: u64,
    /// As `Put` was asked for it.
    pub asked: String,
    /// Absolute, as `Opened` said it.
    pub path: String,
    pub size: u64,
    /// As `Put` said, with `if_exists`: what tells another version of the file from this one.
    pub modified_at: Option<i64>,
    pub if_exists: IfExists,
    /// The bytes the target has.
    pub offset: u64,
}

/// A step of a person's file transfer. Paths are relative to the account's
/// home folder unless absolute.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileStep {
    /// A download: open a regular file of at most `max` bytes, if given, to read from `offset`.
    /// Answered `Opened`; an offset past the end is `OutOfBounds`.
    Get {
        from: FileSource,
        offset: u64,
        max: Option<u64>,
    },
    /// An upload of `size` bytes to `path`, in an existing folder: a temporary file beside it,
    /// which stays open, however long no step comes, until `Finish`, `Cancel` or the session's
    /// end. Answered `Opened`.
    Put {
        path: String,
        size: u64,
        if_exists: IfExists,
        /// When the person's file changed, in unix seconds: kept for [`HeldPut`].
        modified_at: Option<i64>,
    },
    /// A download's next piece: answered `Data`, empty at the file's (or item's) end.
    Read,
    /// An upload's next piece, at most [`FILE_PIECE`] bytes, in order: answered `Written`.
    Write(Vec<u8>),
    /// The transfer is whole: an upload's file is renamed over its path. Answered `Done`.
    Finish,
    /// Stop: close the file, remove an upload's temporary file. Answered `Cancelled` once that is
    /// done (or at once, for a transfer that has ended), unless its `id` is 0. It may overtake
    /// the transfer's other steps.
    Cancel,
    /// A download of several files and folders, each folder with all it holds: answered `Opened`;
    /// then `Next` and `Read`.
    GetMany { paths: Vec<String> },
    /// The next file or folder of a `GetMany`, skipping what is left of this one: answered `Item`.
    Next,
    /// A page of a folder, at most `limit` entries: folders first, then by name. `after` is the
    /// last page's `next`; an empty path is where a person's browsing starts. Answered `Listing`.
    List {
        path: String,
        after: Option<String>,
        limit: u32,
    },
    /// What `path` is: answered `Stat`.
    Stat { path: String },
    /// Makes the folder `path`, and its parents: answered `Made`, also when it was there.
    MakeFolder { path: String },
    /// The uploads still open: answered `Held`. An edge that takes over a kept session goes on with
    /// them.
    Held,
}

/// Never the data, which is the person's file.
impl std::fmt::Debug for FileStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Get { from, offset, max } => {
                write!(f, "Get({from:?}, from {offset}, max {max:?})")
            }
            Self::Put {
                path,
                size,
                if_exists,
                ..
            } => write!(f, "Put({path:?}, {size} bytes, {if_exists:?})"),
            Self::Read => f.write_str("Read"),
            Self::Write(data) => write!(f, "Write({} bytes)", data.len()),
            Self::Finish => f.write_str("Finish"),
            Self::Cancel => f.write_str("Cancel"),
            Self::GetMany { paths } => write!(f, "GetMany({paths:?})"),
            Self::Next => f.write_str("Next"),
            Self::List { path, after, limit } => {
                write!(f, "List({path:?}, after {after:?}, at most {limit})")
            }
            Self::Stat { path } => write!(f, "Stat({path:?})"),
            Self::MakeFolder { path } => write!(f, "MakeFolder({path:?})"),
            Self::Held => f.write_str("Held"),
        }
    }
}

/// The adapter's answer to a [`FileStep`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileAnswer {
    /// `Get`, `Put` or `GetMany`.
    Opened {
        /// Absolute: where a `Put`'s file will be; what a `Get` reads (a copied file's relative
        /// one). Empty for a `GetMany`.
        path: String,
        /// The whole file's size; a `Put`'s: what is there now, if anything. `None` when the host
        /// doesn't say.
        size: Option<u64>,
        /// Unix seconds.
        modified_at: Option<i64>,
        /// Whether a `Put` replaces a file.
        replaces: bool,
    },
    /// A download's piece; empty at the end.
    Data(Vec<u8>),
    /// An upload's piece is written: the target has every byte below `offset`.
    Written { offset: u64 },
    /// `Finish`: the file's path (a `KeepBoth`'s may have moved on since `Opened`), the bytes
    /// transferred, and their SHA-256 when they are the whole file.
    Done {
        path: String,
        size: u64,
        sha256: Option<[u8; 32]>,
    },
    /// `Cancel`: the transfer has stopped, and an upload's temporary file is gone.
    Cancelled,
    /// `Next`; `None` after the last.
    Item(Option<ManyItem>),
    /// `List`: the folder's absolute path, its entries, and where the next page starts, if there is
    /// one; `cut` when the folder holds more than is read of one.
    Listing {
        path: String,
        entries: Vec<FileEntry>,
        next: Option<String>,
        cut: bool,
    },
    /// `Stat`: the absolute path, and what is there.
    Stat { path: String, entry: FileEntry },
    /// `MakeFolder`: the absolute path.
    Made { path: String },
    /// `Held`.
    Held(Vec<HeldPut>),
}

/// Never the data.
impl std::fmt::Debug for FileAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Opened {
                path,
                size,
                replaces,
                ..
            } => write!(f, "Opened({path:?}, {size:?} bytes, replaces: {replaces})"),
            Self::Data(data) => write!(f, "Data({} bytes)", data.len()),
            Self::Written { offset } => write!(f, "Written(to {offset})"),
            Self::Done { size, .. } => write!(f, "Done({size} bytes)"),
            Self::Cancelled => f.write_str("Cancelled"),
            Self::Item(item) => write!(f, "Item({item:?})"),
            Self::Listing {
                path,
                entries,
                next,
                ..
            } => write!(
                f,
                "Listing({path:?}, {} entries, more: {})",
                entries.len(),
                next.is_some()
            ),
            Self::Stat { path, entry } => write!(f, "Stat({path:?}, {entry:?})"),
            Self::Made { path } => write!(f, "Made({path:?})"),
            Self::Held(puts) => write!(f, "Held({} uploads)", puts.len()),
        }
    }
}

/// One step of a history replay: recorded output, or a resize.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReplayStep {
    Output(Vec<u8>),
    Resize { cols: u16, rows: u16 },
}

/// Never the output, which is recorded content.
impl std::fmt::Debug for ReplayStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Output(data) => write!(f, "Output({} bytes)", data.len()),
            Self::Resize { cols, rows } => write!(f, "Resize({cols}x{rows})"),
        }
    }
}

/// The adapter's answer to a history piece.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistoryAnswer {
    /// Send the next piece.
    More,
    /// Done: the lines read (`None` for one the replay couldn't read), and whether all `count`
    /// were.
    Lines {
        lines: Vec<Option<String>>,
        complete: bool,
    },
    /// The replay failed.
    Failed(String),
}

/// Never the lines, which are recorded content.
impl std::fmt::Debug for HistoryAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::More => f.write_str("More"),
            Self::Lines { lines, complete } => {
                write!(f, "Lines({} lines, complete: {complete})", lines.len())
            }
            Self::Failed(m) => write!(f, "Failed({m:?})"),
        }
    }
}

impl Message for ToAdapter {}
impl Message for FromAdapter {}
impl Message for IpcHello {}

/// What the dev probe makes an adapter try. Paths are absolute.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Probe {
    /// Open the file and read up to 1 MiB; the reply holds the byte count, never the content.
    Read { path: String },
    /// Create the file exclusively, mode 0600, and write one byte.
    Write { path: String },
    /// `kill(pid, 0)`.
    Signal { pid: i32 },
    /// `connect()` the IPC socket, which already exists, to 127.0.0.1:`port`.
    Connect { port: u16 },
    /// `socket(AF_INET, SOCK_STREAM)`, then `connect()` it to 127.0.0.1:`port`.
    Socket { port: u16 },
    /// Start the program with no arguments.
    Exec { path: String },
    /// `PTRACE_ATTACH`, and detach if that succeeds.
    Ptrace { pid: i32 },
    /// `unshare(CLONE_NEWNS)`.
    Unshare,
}

impl Probe {
    /// The `op` of the endpoint's body and reply.
    pub fn op(&self) -> &'static str {
        match self {
            Self::Read { .. } => "read",
            Self::Write { .. } => "write",
            Self::Signal { .. } => "signal",
            Self::Connect { .. } => "connect",
            Self::Socket { .. } => "socket",
            Self::Exec { .. } => "exec",
            Self::Ptrace { .. } => "ptrace",
            Self::Unshare => "unshare",
        }
    }
}

/// A diff for one viewer (SWP `Diff`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewerDiff {
    pub viewer_id: String,
    pub seq: u64,
    pub epoch: u64,
    pub cols: u16,
    pub rows: u16,
    pub data: Vec<u8>,
    pub full: bool,
    /// Lines the diff skipped: `[first_line, count]`.
    pub gap: Option<[u64; 2]>,
    /// The screen's foreground, background and cursor colours, when the viewer needs them.
    pub colors: Option<[u32; 3]>,
    /// The highest input seq written at least 50 ms before this diff's screen: the controller's
    /// diffs only.
    pub echo_ack: Option<u64>,
}

/// Adapter → edge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromAdapter {
    /// The shell is running.
    Opened,
    /// A screen update for one viewer.
    Diff(ViewerDiff),
    /// The answer to `ToAdapter::Query`: JSON.
    Reply { id: u64, json: String },
    /// The remote channel ended: the shell's exit status or signal, or neither if the channel
    /// closed without one.
    Exited {
        status: Option<u32>,
        signal: Option<String>,
    },
    /// Opening failed or the session broke.
    Failed { code: FailCode, message: String },
    /// The modes the browser's input depends on changed.
    Modes(Modes),
    /// A side-effect notice for the session's viewers.
    Notice(Notice),
    /// Text the remote program copied, for the controller's clipboard only. In a desktop
    /// session, text copied on the target: the edge decides whether it goes on.
    Clipboard { text: ClipText },
    /// The answer to `ToAdapter::Job`.
    Job { id: u64, reply: JobReply },
    /// The agent session's number of queued jobs, sent whenever it changes.
    Queued { count: u32 },
    /// The answer to `ToAdapter::Fs`.
    Fs { id: u64, reply: FsReply },
    /// Certify the session's key, `ssh-ed25519 BASE64`: at first, and to renew. Answered with
    /// `ToAdapter::Certificate` or `ToAdapter::CertificateRefused`.
    CertificateRequest { public_key: String },
    /// A round of the target's keyboard-interactive prompts, sanitized and bounded, for the
    /// session's controller (terminal sessions only, before `Opened`). Answered with
    /// `ToAdapter::AuthAnswer`.
    AuthPrompt(AuthPrompt),
    /// The answer to a history piece (`ToAdapter::History`, `ToAdapter::HistoryData`).
    History { id: u64, answer: HistoryAnswer },
    /// The answer to `ToAdapter::Kill`: the running jobs that got TERM (`stopped`), and those of
    /// them that got KILL too (`forced`), by job id, sorted. `error` when the kill script couldn't
    /// run, or didn't finish: the target is unreached.
    Killed {
        id: u64,
        stopped: Vec<String>,
        forced: Vec<String>,
        error: Option<String>,
    },
    /// The agent session's launched jobs still running plus its queued ones,
    /// sent whenever it changes, and before the answer that starts or queues a job.
    Running { count: u32 },
    /// A desktop session's display stream, for every viewer: messages in
    /// the order the adapter made them, at most [`MAX_DISPLAY_BATCH`] bytes of them.
    Display(Vec<DisplayOut>),
    /// The answer to each [`ToAdapter::NewEpoch`]. `true` follows the batch that holds
    /// the new `Epoch`. `false` means the host confirmed without resetting, confirmed nothing
    /// within 5 s, the pipeline isn't open, or a re-advertise was already waiting.
    EpochAnswer { started: bool },
    /// One 20 ms Opus frame of an rdp session's sound, for the viewers that asked for it.
    Audio(AudioFrame),
    /// The account an rdp session logged in as, just before `Opened`: `USER@REALM` for
    /// Kerberos, the target's user as given or the user as typed for NTLM.
    Login { account: String },
    /// Where an rdp session's Windows logon is. `complete: false` before
    /// `Opened`, when the server's General capability set names Windows (which sends the Save
    /// Session Info logon notification, MS-RDPBCGR 2.2.10.1, once the user is logged on);
    /// `complete: true` when that notification comes. An agent's settles wait for it: Windows
    /// draws its logon screens before it.
    Logon { complete: bool },
    /// The Windows session an rdp session is in (its Auto-Reconnect Cookie's logon id), and the
    /// keyboard layout this connection asked for. Windows gives a session the layout of the
    /// connection that signed it in, and keeps it whatever a later one asks for.
    Desk {
        logon: u32,
        keyboard: layout::KeyboardLayout,
    },
    /// The answer to `ToAdapter::Fetch`: what the host presented.
    Fetched(HostIdentity),
    /// An agent session's job `job` ended: its stream saw its end, or
    /// it never started. Sent once per job, before the `Running` count that no longer holds it.
    JobEnded { job: String },
    /// The answer to `ToAdapter::Window`: the title as it was read (not yet cleaned), or why it
    /// couldn't be.
    Window {
        id: u64,
        title: Result<String, String>,
    },
    /// The answer to `ToAdapter::File`.
    File {
        id: u64,
        answer: Result<FileAnswer, JobError>,
    },
    /// The rich clipboard: a copy on a desktop's target with a format beyond text, every
    /// format the adapter read. The edge decides it as it decides `Clipboard`.
    RichClipboard { clip: RichClip },
    /// Legacy RDP hosts: the rdp session's host draws without the graphics pipeline, just before
    /// `Opened`. Its display stream carries `bitmap` codecs, which only `salsa frame` draws: the
    /// session is served as V (`design/display-and-media.md` §2.7).
    Legacy,
    /// The answer to `ToAdapter::Paced { on: false, seq }`: the display stream now holds what the
    /// server had to show when it was asked, up to frame `frame` (the last `FrameEnd`'s; 0 before
    /// the first). It follows the batch that holds that frame.
    CaughtUp { seq: u32, frame: u64 },
    /// The answer to `ToAdapter::Alive`: the server has sent an update since, of any kind. It
    /// follows that update's batch.
    Alive { seq: u32 },
    /// Whether the rdp session's host takes part in `way`, as far as it has said: sent at each
    /// change. `why` is a short code when it does neither (`host_refuses`, `connecting`).
    FilesReady {
        way: FileWay,
        upload: bool,
        download: bool,
        why: Option<String>,
    },
    /// Bytes of a file the page offered (`ToAdapter::FileOffer`), as the host reads it: `len` of
    /// them, at most [`FILE_PIECE`], within the file's size. Answered with `ToAdapter::FileBytes`
    /// and the same `id`, in any order; the adapter has at most [`FILE_WINDOW`] unanswered a way.
    FileWanted {
        id: u64,
        offer: u64,
        file: u32,
        offset: u64,
        len: u32,
    },
    /// `FileWanted` `id` is no longer waited for. A late answer is dropped.
    FileUnwanted { id: u64 },
    /// Files the host copied, or one written to the session's drive: read by [`FileStep::Get`]
    /// with [`FileSource::Copied`], where each `Read` is room for one more piece. The same `offer`
    /// again is the same files, renamed. `left_out` is how many more there are than it lists.
    FilesCopied {
        offer: u64,
        way: FileWay,
        files: Vec<CopiedFile>,
        left_out: u32,
    },
    /// `offer` can no longer be read: another copy took its place, or the file was deleted there.
    /// A download of it that is going may still end.
    FilesGone { offer: u64 },
    /// What was refused on the target's side of a file's way, in words for the person.
    FileNotice { path: String, message: String },
    /// These files of `offer`, by their place in it, can't be pasted from the host's clipboard (any
    /// more); with none named, all that weren't read. The drive has them for as long as the offer
    /// stands.
    OfferLeft {
        offer: u64,
        files: Vec<u32>,
        why: LeftWhy,
    },
}

/// Why files aren't on an rdp host's clipboard ([`FromAdapter::OfferLeft`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LeftWhy {
    /// The host pastes no folders.
    Folders,
    /// The names of the folders they are in are too long for it.
    Names,
    /// The host takes files below 4 GiB alone.
    Size,
    /// Something else took their place there.
    Replaced,
}

/// One encoded frame of a desktop session's sound, numbered from 1 with no gap: an Opus
/// packet of 20 ms at 48 kHz, stereo, or (AAC passthrough) one AAC-LC access unit as the host
/// sent it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioFrame {
    pub seq: u64,
    /// The Opus packet, or the AAC access unit.
    pub data: Vec<u8>,
    /// For an AAC access unit, its AudioSpecificConfig (SWP's `AacFrame.config`); `None` for Opus.
    pub aac: Option<Vec<u8>>,
}

/// The seq and the byte count, never the sound.
impl std::fmt::Debug for AudioFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let codec = if self.aac.is_some() { "aac" } else { "opus" };
        write!(
            f,
            "AudioFrame({}, {codec} {} bytes)",
            self.seq,
            self.data.len()
        )
    }
}

/// The most prompts in a relayed round (SWP `AuthPrompt`'s limit).
pub const MAX_AUTH_PROMPTS: usize = 8;
/// The most `InfoRequest`s in one keyboard-interactive attempt, empty ones included.
pub const MAX_AUTH_ROUNDS: usize = 8;
/// The longest prompt, after sanitizing, in bytes.
pub const MAX_PROMPT_BYTES: usize = 1024;
/// The longest round name, after sanitizing, in bytes.
pub const MAX_AUTH_NAME_BYTES: usize = 256;
/// The longest instruction, after sanitizing, in bytes.
pub const MAX_AUTH_INSTRUCTION_BYTES: usize = 4096;

/// A round of keyboard-interactive prompts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthPrompt {
    /// The session's relayed rounds, counted from 1.
    pub round: u32,
    /// Empty when the target sent none.
    pub name: String,
    /// Empty when the target sent none. It may hold line feeds.
    pub instruction: String,
    pub prompts: Vec<PromptLine>,
}

/// One prompt of a round.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptLine {
    pub text: String,
    /// Whether the answer may be shown as it is typed.
    pub echo: bool,
}

/// A round's answers. Its `Debug` shows only how many there are.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answers(pub Vec<Secret>);

/// Each answer zeroizes itself when dropped.
impl zeroize::ZeroizeOnDrop for Answers {}

impl std::fmt::Debug for Answers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Answers({} answers)", self.0.len())
    }
}

/// How an agent session's `AuthFailed` message ends when the ssh host would go on to ask
/// keyboard-interactive questions, which only a person answers: Test connection
/// (`admin_target_test`) reads it as a sign-in it can't try, not as refused credentials.
pub const NEEDS_A_PERSON: &str =
    "keyboard-interactive needs a person, and agent sessions don't answer prompts";

/// Why an adapter failed. Before `Opened` these are the client's `Error` codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FailCode {
    TargetUnreachable,
    AuthFailed,
    HostKeyMismatch,
    /// The target went away after the session opened.
    TargetClosed,
    Internal,
    /// The dialer's destination policy refused the target's address.
    TargetDenied,
    /// The controller didn't answer the target's keyboard-interactive prompt in time.
    AuthTimeout,
    /// The session's recording fell too far behind, or lost records, under `recording:
    /// fail_closed`.
    RecordingFailed,
    /// The VNC server's RFB version or security types aren't ones Salsa speaks.
    TargetUnsupported,
    /// The VNC server broke the RFB protocol.
    TargetProtocol,
    /// The RDP server's TLS certificate isn't the target's pin.
    CertificateMismatch,
    /// The RDP server ended the open session because its account signed in from somewhere else.
    SignedInElsewhere,
}

impl FailCode {
    /// The SWP code, such as `"host_key_mismatch"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TargetUnreachable => "target_unreachable",
            Self::AuthFailed => "auth_failed",
            Self::HostKeyMismatch => "host_key_mismatch",
            Self::TargetClosed => "target_closed",
            Self::Internal => "internal",
            Self::TargetDenied => "target_denied",
            Self::AuthTimeout => "auth_timeout",
            Self::RecordingFailed => "recording_failed",
            Self::TargetUnsupported => "target_unsupported",
            Self::TargetProtocol => "target_protocol",
            Self::CertificateMismatch => "certificate_mismatch",
            Self::SignedInElsewhere => "signed_in_elsewhere",
        }
    }
}

/// A job request, validated by the edge and with the defaults applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobRequest {
    /// `shell_run`: start the job `job` (`j-` + 24 lowercase hex), an id the edge made and
    /// recorded before it sent the request.
    Run { job: String, run: RunJob },
    /// `shell_write`: write to a job, signal it, wait for it and read its output.
    Write(WriteJob),
    /// The size of a job's output on the target now, as its spool says, in the result's
    /// `next_offset`: where what a person typed into
    /// the job starts and ends. It reads no output and acts on nothing.
    Size { job: String },
    /// A tty job's terminal resized by the person who holds its watch's lease (watching in
    /// depth): the adapter's emulator for it takes `size` now, and the job's terminal on the
    /// target and its `tty` file follow (the job gets SIGWINCH). Its result is the job's state.
    Resize { job: String, size: TtySize },
}

/// Never shows `env` values, which must not reach a log.
impl std::fmt::Debug for RunJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunJob")
            .field("env", &self.env.iter().map(|(k, _)| k).collect::<Vec<_>>())
            .field("login", &self.login)
            .field("stdin", &self.stdin)
            .field("yield_ms", &self.yield_ms)
            .field("timeout_ms", &self.timeout_ms)
            .field("tty", &self.tty)
            .field("view", &self.view)
            .field("sudo", &self.sudo)
            .finish_non_exhaustive()
    }
}

/// Never shows `chars`, which must not reach a log.
impl std::fmt::Debug for WriteJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WriteJob")
            .field("job", &self.job)
            .field("chars", &self.chars.len())
            .field("eof", &self.eof)
            .field("signal", &self.signal)
            .field("offset", &self.offset)
            .field("yield_ms", &self.yield_ms)
            .field("view", &self.view)
            .field("withheld", &self.withheld)
            .finish_non_exhaustive()
    }
}

/// `shell_run`'s fields.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunJob {
    pub cmd: String,
    /// Relative to the account's home; `None` is the home.
    pub workdir: Option<String>,
    /// In order; each name matches `^[A-Za-z_][A-Za-z0-9_]{0,127}$`.
    pub env: Vec<(String, String)>,
    pub login: bool,
    /// An absolute path; `None` is `/bin/sh`.
    pub shell: Option<String>,
    /// Keep stdin open for writes.
    pub stdin: bool,
    pub yield_ms: u64,
    pub timeout_ms: Option<u64>,
    pub max_output_tokens: u32,
    /// Run on a pseudo-terminal of this size; `None` for a job without one.
    pub tty: Option<TtySize>,
    pub view: JobView,
    /// Run the command through the target's sudo.
    pub sudo: Option<SudoJob>,
}

/// A sudo job's secret: the vault secret its `sudo_secret_ref` named, read when the job
/// started, or none for `sudo -n`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SudoJob {
    pub secret: Option<NamedSecret>,
}

/// A secret's bytes, zeroized on drop. It implements no `Debug`, so nothing can print it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Secret(Vec<u8>);

impl Secret {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    pub fn expose(&self) -> &[u8] {
        &self.0
    }

    /// The bytes as a `String`, moved out, never copied: `None`, with the
    /// bytes zeroized, when they aren't UTF-8.
    pub fn into_utf8(mut self) -> Option<String> {
        match String::from_utf8(std::mem::take(&mut self.0)) {
            Ok(text) => Some(text),
            Err(e) => {
                zeroize::Zeroize::zeroize(&mut e.into_bytes());
                None
            }
        }
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.0);
    }
}

impl zeroize::ZeroizeOnDrop for Secret {}

/// How the adapter reaches a WebSocket target: TLS over the dialed socket,
/// an RFC 6455 upgrade to `url` with these headers, then the SSH or RFB stream in binary messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebSocketTransport {
    /// `wss://HOST[:PORT]PATH[?QUERY]`, as the inventory stores it ([`ws::WsUrl::url`]).
    pub url: String,
    /// The target's headers, with their values resolved at the open (a vault secret, or a value
    /// the edge holds).
    pub headers: Vec<WsHeader>,
    /// The server certificate's SHA-256; `None` trusts the web PKI and the URL's host name.
    pub cert_sha256: Option<[u8; 32]>,
}

/// One header of a WebSocket target's upgrade. Its value is secret: never logged.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WsHeader {
    pub name: String,
    pub value: Secret,
}

/// The name and the value's length only.
impl std::fmt::Debug for WsHeader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WsHeader")
            .field("name", &self.name)
            .field("value_len", &self.value.0.len())
            .finish()
    }
}

/// A vault secret bound to the session's target.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedSecret {
    pub name: String,
    pub value: Secret,
}

/// Its value zeroizes itself when dropped.
impl zeroize::ZeroizeOnDrop for NamedSecret {}

/// The name and the value's length only.
impl std::fmt::Debug for NamedSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NamedSecret")
            .field("name", &self.name)
            .field("value_len", &self.value.0.len())
            .finish()
    }
}

/// A file request, validated by the edge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FsRequest {
    Read(FsRead),
    Write(FsWrite),
}

/// `fs_read`: the window `[offset, offset + limit)` of the file at `path`, an absolute path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsRead {
    pub path: String,
    pub offset: u64,
    pub limit: u32,
}

/// `fs_write`: new content, or an edit, while `if_match` holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsWrite {
    pub path: String,
    pub if_match: IfMatch,
    pub change: FsChange,
}

/// The file's current SHA-256, or that it must not exist.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IfMatch {
    Sha256([u8; 32]),
    Absent,
}

impl std::fmt::Debug for IfMatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sha256(h) => write!(f, "Sha256({})", hex(h)),
            Self::Absent => f.write_str("Absent"),
        }
    }
}

/// Never shows the content or the edit strings: their lengths only.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FsChange {
    Content(Vec<u8>),
    Edit {
        old: String,
        new: String,
        replace_all: bool,
    },
}

impl std::fmt::Debug for FsChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Content(c) => f.debug_struct("Content").field("len", &c.len()).finish(),
            Self::Edit {
                old,
                new,
                replace_all,
            } => f
                .debug_struct("Edit")
                .field("old_len", &old.len())
                .field("new_len", &new.len())
                .field("replace_all", replace_all)
                .finish(),
        }
    }
}

pub type FsReply = Result<FsResult, JobError>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FsResult {
    Read(FileContent),
    Written(FileWritten),
}

/// How a window's bytes reach the API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FsEncoding {
    Utf8,
    Base64,
}

/// `fs_read`'s result: the bytes `[offset, next_offset)` of a file of `size` bytes.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileContent {
    pub size: u64,
    /// The whole file's SHA-256; none for a file over 16 MiB.
    pub sha256: Option<[u8; 32]>,
    pub offset: u64,
    pub next_offset: u64,
    pub encoding: FsEncoding,
    pub data: Vec<u8>,
}

/// Never shows the data: its length only.
impl std::fmt::Debug for FileContent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileContent")
            .field("size", &self.size)
            .field("sha256", &self.sha256.map(|h| hex(&h)))
            .field("offset", &self.offset)
            .field("next_offset", &self.next_offset)
            .field("encoding", &self.encoding)
            .field("data", &self.data.len())
            .finish()
    }
}

/// `fs_write`'s result: the new content's size and SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileWritten {
    pub size: u64,
    pub sha256: [u8; 32],
    pub created: bool,
    /// The edit's count; none for `content`.
    pub replacements: Option<u64>,
}

/// Lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// How a `certificate_mismatch`'s message names the certificate the target presented, the one
/// its connection's `cert_sha256` would pin: `presented` and its SHA-256 in lowercase hex. The
/// edge reads it back ([`presented_certificate`]) to show it to the person who opened the
/// session. A certificate that isn't the target's own (a KDC proxy's) is named otherwise.
pub fn presented(sha256: &[u8; 32]) -> String {
    format!("presented {}", hex(sha256))
}

/// The SHA-256 a `certificate_mismatch`'s message names as the target's ([`presented`]): 64
/// lowercase hex digits after `presented `, ended by the message or by a character that isn't
/// a letter or a digit. `None` when it names none.
pub fn presented_certificate(message: &str) -> Option<&str> {
    message.match_indices("presented ").find_map(|(at, word)| {
        let rest = &message[at + word.len()..];
        let digest = rest.get(..64)?;
        let whole = digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        let ended = !rest[64..]
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric());
        (whole && ended).then_some(digest)
    })
}

/// Why a `target_unsupported` failure is, when a person can be told more than its code: a word
/// its message starts with, followed by `: ` and the detail, which a failed open's `Error`
/// carries alone (SWP §7a). The words are [`UNSUPPORTED_LEGACY`] and [`UNSUPPORTED_DRAWING`].
pub fn unsupported(why: &'static str, detail: &str) -> String {
    format!("{why}: {detail}")
}

/// A lean session's RDP host draws without the graphics pipeline, whose bitmaps only a full
/// session's `salsa frame` draws: the target's class must be full (Legacy RDP hosts).
pub const UNSUPPORTED_LEGACY: &str = "legacy";

/// The RDP host draws with something Salsa doesn't relay yet: surface bits (RemoteFX, NSCodec),
/// drawing orders, a bitmap's depth, or a graphics pipeline command or codec.
pub const UNSUPPORTED_DRAWING: &str = "drawing";

/// The word a `target_unsupported`'s message starts with ([`unsupported`]), if it is one of
/// those a person is told.
pub fn unsupported_why(message: &str) -> Option<&'static str> {
    [UNSUPPORTED_LEGACY, UNSUPPORTED_DRAWING]
        .into_iter()
        .find(|why| {
            message
                .strip_prefix(why)
                .is_some_and(|rest| rest.starts_with(": "))
        })
}

/// Why a `target_unreachable` failure is, when a person can be told more than its code: as a
/// `target_unsupported`'s ([`unsupported`]), a word its message starts with, followed by `: ` and
/// the detail, which a failed open's `Error` carries alone (SWP §7a). The words are
/// [`UNREACHABLE_WAITING`] and [`UNREACHABLE_OFFLINE`].
pub fn unreachable(why: &'static str, detail: &str) -> String {
    format!("{why}: {detail}")
}

/// The target is a computer an enrolment key enrolled that waits for an admin to admit it:
/// it opens for nobody until then.
pub const UNREACHABLE_WAITING: &str = "waiting";

/// The target is a computer whose Salsa client isn't connected: it is off, the client isn't
/// running, or no computer has enrolled yet.
pub const UNREACHABLE_OFFLINE: &str = "offline";

/// The word a `target_unreachable`'s message starts with ([`unreachable`]), if it is one of those
/// a person is told.
pub fn unreachable_why(message: &str) -> Option<&'static str> {
    [UNREACHABLE_WAITING, UNREACHABLE_OFFLINE]
        .into_iter()
        .find(|why| {
            message
                .strip_prefix(why)
                .is_some_and(|rest| rest.starts_with(": "))
        })
}

/// Why an RDS broker's redirect wasn't followed, when a person can be told:
/// as a `target_unsupported`'s ([`unsupported`]), a word its message starts with, followed by `: `
/// and the detail, which a failed open's `Error` carries alone (SWP §7a). Each word belongs to one
/// code ([`REDIRECT_WHYS`]).
pub fn redirect(why: &'static str, detail: &str) -> String {
    format!("{why}: {detail}")
}

/// The target is an RDS broker that redirected the session, and it lists no session hosts to
/// follow it to (`target_unsupported`).
pub const REDIRECT_NO_SESSION_HOSTS: &str = "no_session_hosts";
/// The broker redirected the session to an address without the host's FQDN, which Salsa doesn't
/// follow (`target_unsupported`).
pub const REDIRECT_UNNAMED: &str = "unnamed_session_host";
/// The broker redirected the session to a host that isn't one of the target's session hosts
/// (`target_denied`).
pub const REDIRECT_UNLISTED: &str = "unlisted_session_host";
/// The session host presented a certificate that isn't its own pin (`certificate_mismatch`).
pub const REDIRECT_PIN: &str = "session_host_pin";
/// The session host redirected the session again: Salsa follows one redirect (`target_protocol`).
pub const REDIRECT_AGAIN: &str = "redirected_again";

/// Each of [`redirect`]'s words, with the one code it is said with.
pub const REDIRECT_WHYS: [(FailCode, &str); 5] = [
    (FailCode::TargetUnsupported, REDIRECT_NO_SESSION_HOSTS),
    (FailCode::TargetUnsupported, REDIRECT_UNNAMED),
    (FailCode::TargetDenied, REDIRECT_UNLISTED),
    (FailCode::CertificateMismatch, REDIRECT_PIN),
    (FailCode::TargetProtocol, REDIRECT_AGAIN),
];

/// The word a failure `code`'s message starts with ([`redirect`]), if it is one of a redirect's
/// that `code` is said with.
pub fn redirect_why(code: FailCode, message: &str) -> Option<&'static str> {
    why_among(&REDIRECT_WHYS, code, message)
}

/// The word of `whys` that `message` starts with, followed by `: `, if `code` is the one it is
/// said with.
fn why_among(
    whys: &[(FailCode, &'static str)],
    code: FailCode,
    message: &str,
) -> Option<&'static str> {
    whys.iter()
        .find(|(with, why)| {
            *with == code
                && message
                    .strip_prefix(why)
                    .is_some_and(|rest| rest.starts_with(": "))
        })
        .map(|(_, why)| *why)
}

/// Why a Proxmox console didn't open (Proxmox consoles), when a person can be told: as a
/// redirect's ([`redirect`]), a word its message starts with, followed by `: ` and the detail
/// (Proxmox's own words), which a failed open's `Error` carries alone (SWP §7a). Each word
/// belongs to one code ([`PROXMOX_WHYS`]).
pub fn proxmox(why: &'static str, detail: &str) -> String {
    format!("{why}: {detail}")
}

/// The console's guest isn't running, so it has nothing to show (`target_unreachable`).
pub const PROXMOX_NOT_RUNNING: &str = "proxmox_not_running";
/// The Proxmox API answered, and refused the console for another reason, which the log has: no
/// such guest or node, as a rule (`target_unreachable`).
pub const PROXMOX_REFUSED: &str = "proxmox_refused";
/// The Proxmox API refused the target's API token: it is wrong or expired, or may not open the
/// guest's console (`auth_failed`).
pub const PROXMOX_TOKEN: &str = "proxmox_token";

/// Each of [`proxmox`]'s words, with the one code it is said with.
pub const PROXMOX_WHYS: [(FailCode, &str); 3] = [
    (FailCode::TargetUnreachable, PROXMOX_NOT_RUNNING),
    (FailCode::TargetUnreachable, PROXMOX_REFUSED),
    (FailCode::AuthFailed, PROXMOX_TOKEN),
];

/// The word a failure `code`'s message starts with ([`proxmox`]), if it is one of a Proxmox
/// console's that `code` is said with.
pub fn proxmox_why(code: FailCode, message: &str) -> Option<&'static str> {
    why_among(&PROXMOX_WHYS, code, message)
}

/// Why a failure `code` is, in the word its message starts with, when it is one a person is told:
/// [`unsupported_why`]'s, [`unreachable_why`]'s, [`redirect_why`]'s or [`proxmox_why`]'s.
pub fn failure_why(code: FailCode, message: &str) -> Option<&'static str> {
    match code {
        FailCode::TargetUnsupported => unsupported_why(message),
        FailCode::TargetUnreachable => unreachable_why(message),
        _ => None,
    }
    .or_else(|| redirect_why(code, message))
    .or_else(|| proxmox_why(code, message))
}

/// The characters of a session's code: the first of its id, `s-` and 13 of its
/// 24 hex digits, which an RDP target is told as the client's name (`clientName`, 15 at most) and
/// logs, and which finds the session in Salsa ([`session_code_prefix`]).
pub const SESSION_CODE_CHARS: usize = 15;
/// The characters of a session's id: `s-` and 24 hex digits.
pub const SESSION_ID_CHARS: usize = 26;

/// What `text` finds as a session's code: `s-` and 13 to 24 hex digits (a whole id's), ASCII case
/// aside (a Windows log may show the code in capitals), which starts the id of each session it
/// finds; that start, in lowercase, as an id has it. `None` for anything else.
pub fn session_code_prefix(text: &str) -> Option<String> {
    let hex = text
        .get(..2)
        .filter(|s| s.eq_ignore_ascii_case("s-"))
        .map(|_| &text[2..])?;
    let fits = (SESSION_CODE_CHARS - 2..=24).contains(&hex.len())
        && hex.bytes().all(|b| b.is_ascii_hexdigit());
    fits.then(|| text.to_ascii_lowercase())
}

/// A tty job's terminal size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TtySize {
    pub cols: u16,
    pub rows: u16,
}

/// What a job result shows: the output bytes, or a tty job's screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum JobView {
    #[default]
    Stream,
    Screen,
}

/// `shell_write`'s fields.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteJob {
    /// `j-` and 24 lowercase hex characters.
    pub job: String,
    pub chars: String,
    pub eof: bool,
    pub signal: Option<JobSignal>,
    pub offset: u64,
    pub yield_ms: u64,
    pub max_output_tokens: u32,
    /// With `Screen`, the edge has already refused an explicit offset.
    pub view: JobView,
    /// The output bytes `[from, to)` the agent may not read, in order, set by the edge: what was
    /// written while a person held the job after a `login` or `2fa` request.
    /// `to` is `u64::MAX` while the person still
    /// holds it. A window shows each such byte as `*`; a screen leaves them out.
    pub withheld: Vec<(u64, u64)>,
}

impl WriteJob {
    /// Whether it writes input: characters or EOF.
    pub fn writes_input(&self) -> bool {
        !self.chars.is_empty() || self.eof
    }

    /// Whether it acts: writes input or sends a signal. A write that doesn't is a poll.
    pub fn acts(&self) -> bool {
        self.writes_input() || self.signal.is_some()
    }
}

/// `prefix` followed by `N` random bytes in hex.
pub fn random_id<const N: usize>(prefix: &str) -> String {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).expect("the OS random number generator works");
    format!("{prefix}{}", hex(&bytes))
}

/// A new job id: `j-` and 24 lowercase hex characters (96 random bits).
pub fn new_job_id() -> String {
    random_id::<12>("j-")
}

/// `^j-[0-9a-f]{24}$`: a [`WriteJob::job`].
pub fn valid_job_id(id: &str) -> bool {
    id.len() == 26
        && id.starts_with("j-")
        && id[2..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `^[A-Za-z_][A-Za-z0-9_]{0,127}$`: a name in [`RunJob::env`].
pub fn valid_env_name(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && (b[0].is_ascii_alphabetic() || b[0] == b'_')
        && b.iter().all(|&c| c.is_ascii_alphanumeric() || c == b'_')
}

/// The signals `shell_write` sends to a job's process group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobSignal {
    Int,
    Term,
    Kill,
    Hup,
    Quit,
    Usr1,
    Usr2,
    Stop,
    Cont,
}

impl JobSignal {
    pub const ALL: [Self; 9] = [
        Self::Int,
        Self::Term,
        Self::Kill,
        Self::Hup,
        Self::Quit,
        Self::Usr1,
        Self::Usr2,
        Self::Stop,
        Self::Cont,
    ];

    /// The name without `SIG`, as `kill -s` takes it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Int => "INT",
            Self::Term => "TERM",
            Self::Kill => "KILL",
            Self::Hup => "HUP",
            Self::Quit => "QUIT",
            Self::Usr1 => "USR1",
            Self::Usr2 => "USR2",
            Self::Stop => "STOP",
            Self::Cont => "CONT",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == name)
    }
}

/// A job's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobStatus {
    Running,
    Exited,
    /// No exit status, and the job's wrapper no longer exists.
    Lost,
    /// Waiting for a free channel: nothing exists on the target yet.
    Queued,
}

impl JobStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Exited => "exited",
            Self::Lost => "lost",
            Self::Queued => "queued",
        }
    }
}

/// A job result: the job's state and the output bytes `[offset, next_offset)`, truncated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobResult {
    pub job: String,
    pub status: JobStatus,
    /// Set when `status` is `Exited`.
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub offset: u64,
    pub next_offset: u64,
    pub head: String,
    pub tail: String,
    /// The bytes `[from, to)` left out between `head` and `tail`.
    pub omitted: Option<(u64, u64)>,
    /// A tty job's screen after the bytes `[0, next_offset)`, in a screen view only.
    pub screen: Option<JobScreen>,
    /// Of what the result shows (the window, or a screen's `[0, next_offset)`), the bytes
    /// `[from, to)` that [`WriteJob::withheld`] kept from it.
    pub withheld: Vec<(u64, u64)>,
}

/// A tty job's screen, as text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobScreen {
    pub cols: u16,
    pub rows: u16,
    /// 0-based, within the screen.
    pub cursor_row: u16,
    pub cursor_col: u16,
    pub cursor_visible: bool,
    pub alt_screen: bool,
    /// Exactly `rows` lines: each row's text, right-trimmed, a wide character once.
    pub lines: Vec<String>,
}

impl JobScreen {
    /// A blank screen: a queued tty job's.
    pub fn blank(size: TtySize) -> Self {
        Self {
            cols: size.cols,
            rows: size.rows,
            cursor_row: 0,
            cursor_col: 0,
            cursor_visible: true,
            alt_screen: false,
            lines: vec![String::new(); usize::from(size.rows)],
        }
    }
}

/// Why a job request failed. The edge maps each to its API error code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobErrorCode {
    NotFound,
    PreconditionFailed,
    OutOfBounds,
    TargetUnavailable,
    Internal,
    /// The target's account may not read or write the path.
    PermissionDenied,
    /// `recording: fail_closed` holds the session's actions while its recording is behind.
    RecordingBehind,
    /// A file of that name is there already ([`IfExists::Fail`]).
    Exists,
    /// The target doesn't do it: an SSH server without SFTP.
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobError {
    pub code: JobErrorCode,
    pub message: String,
}

/// The message of `NotFound` for a job the adapter doesn't know. The edge refuses a job of
/// another owner, run or target with the same text, so a refused id says nothing about whose it
/// is.
pub fn unknown_job_message(job: &str) -> String {
    format!("job {job} doesn't exist on the target (or its spool directory was cleaned up)")
}

pub type JobReply = Result<JobResult, JobError>;

#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    #[error("IPC I/O: {0}")]
    Io(#[from] io::Error),
    #[error("IPC encoding: {0}")]
    Codec(#[from] postcard::Error),
    #[error("an IPC message of {0} bytes exceeds the {MAX_MESSAGE}-byte limit")]
    TooLarge(usize),
    #[error("a malformed IPC datagram: {0}")]
    Malformed(&'static str),
    #[error("the peer speaks IPC version {theirs}, not {ours}")]
    VersionMismatch { ours: u32, theirs: u32 },
    #[error("the peer closed the IPC socket")]
    Closed,
    /// A message arrived without the fds it carries, or with fds it doesn't (which are closed).
    #[error("IPC fds: {0}")]
    Fds(&'static str),
}

/// A growing buffer that never leaves a copy of its bytes behind: it zeroizes the old allocation
/// whenever it grows, and its last one on drop.
#[derive(Default)]
struct ZeroizingBuf(Zeroizing<Vec<u8>>);

impl ZeroizingBuf {
    fn extend(&mut self, data: &[u8]) {
        let needed = self.0.len() + data.len();
        if needed > self.0.capacity() {
            let mut grown = Zeroizing::new(Vec::with_capacity(
                needed.max(2 * self.0.capacity()).max(64),
            ));
            grown.extend_from_slice(&self.0);
            // The old allocation is zeroized as it drops.
            self.0 = grown;
        }
        self.0.extend_from_slice(data);
    }
}

impl postcard::ser_flavors::Flavor for ZeroizingBuf {
    type Output = Zeroizing<Vec<u8>>;

    fn try_extend(&mut self, data: &[u8]) -> postcard::Result<()> {
        self.extend(data);
        Ok(())
    }

    fn try_push(&mut self, data: u8) -> postcard::Result<()> {
        self.extend(&[data]);
        Ok(())
    }

    fn finalize(self) -> postcard::Result<Self::Output> {
        Ok(self.0)
    }
}

/// Encodes a message, refusing one larger than [`MAX_MESSAGE`]. The buffer is sized up front, so
/// it never grows.
pub fn encode<T: Serialize>(message: &T) -> Result<Zeroizing<Vec<u8>>, IpcError> {
    let size = postcard::experimental::serialized_size(message)?;
    if size > MAX_MESSAGE {
        return Err(IpcError::TooLarge(size));
    }
    let buf = ZeroizingBuf(Zeroizing::new(Vec::with_capacity(size)));
    Ok(postcard::serialize_with_flavor(message, buf)?)
}

/// A receive buffer that zeroizes, on drop, the bytes received into it. The rest were never
/// written, and wiping all of it for every message would cost more than most messages.
struct RecvBuf {
    buf: Vec<u8>,
    written: usize,
}

impl RecvBuf {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0; len],
            written: 0,
        }
    }

    /// Notes that a receive wrote `n` bytes. Call it before anything can return.
    fn wrote(&mut self, n: usize) {
        self.written = self.written.max(n.min(self.buf.len()));
    }
}

impl Drop for RecvBuf {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.buf[..self.written]);
    }
}

/// The datagrams that carry an encoded message: its chunks, each after a flags byte. An empty
/// message is one datagram holding only the flags.
pub fn datagrams(encoded: &[u8]) -> impl Iterator<Item = Zeroizing<Vec<u8>>> + '_ {
    let count = encoded.len().div_ceil(MAX_CHUNK).max(1);
    (0..count).map(move |i| {
        let chunk =
            &encoded[(i * MAX_CHUNK).min(encoded.len())..((i + 1) * MAX_CHUNK).min(encoded.len())];
        let mut datagram = Zeroizing::new(Vec::with_capacity(1 + chunk.len()));
        let more = if i + 1 < count { FLAG_MORE } else { 0 };
        let cont = if i > 0 { FLAG_CONT } else { 0 };
        datagram.push(more | cont);
        datagram.extend_from_slice(chunk);
        datagram
    })
}

/// Joins datagrams back into messages.
#[derive(Default)]
pub struct Reassembler {
    message: ZeroizingBuf,
    /// A message's first datagram has come, and its last hasn't.
    started: bool,
}

impl std::fmt::Debug for Reassembler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reassembler")
            .field("len", &self.message.0.len())
            .finish()
    }
}

impl Reassembler {
    /// Adds one received datagram (`truncated` if it didn't fit the receive buffer). Returns the
    /// encoded message once its last datagram arrives. A datagram that starts a message drops
    /// one partly received; a continuation with nothing before it is skipped (the module's "A
    /// peer that dies inside a message").
    pub fn push(
        &mut self,
        datagram: &[u8],
        truncated: bool,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, IpcError> {
        let Some((&flags, chunk)) = datagram.split_first() else {
            return Err(IpcError::Malformed("an empty datagram"));
        };
        if truncated || chunk.len() > MAX_CHUNK {
            return Err(IpcError::Malformed("a datagram exceeds the chunk size"));
        }
        if flags & !(FLAG_MORE | FLAG_CONT) != 0 {
            return Err(IpcError::Malformed("reserved flags are set"));
        }
        if flags & FLAG_CONT == 0 {
            if self.started {
                tracing::warn!(
                    "an IPC message was cut off: its sender died inside it; dropping its {} \
                     bytes",
                    self.message.0.len()
                );
            }
            self.message = ZeroizingBuf::default();
            self.started = true;
        } else if !self.started {
            // The start went to the reader before this one.
            return Ok(None);
        }
        if self.message.0.len() + chunk.len() > MAX_MESSAGE {
            return Err(IpcError::TooLarge(self.message.0.len() + chunk.len()));
        }
        self.message.extend(chunk);
        if flags & FLAG_MORE != 0 {
            return Ok(None);
        }
        self.started = false;
        Ok(Some(std::mem::take(&mut self.message).0))
    }

    /// Whether `datagram` starts a message: a message's fds come with its first datagram.
    pub fn starts(datagram: &[u8]) -> bool {
        datagram.first().is_some_and(|flags| flags & FLAG_CONT == 0)
    }

    /// Whether a message is partly received.
    pub fn in_progress(&self) -> bool {
        self.started
    }
}

fn check_hello(theirs: Option<IpcHello>, ours: u32) -> Result<(), IpcError> {
    let theirs = theirs.ok_or(IpcError::Closed)?;
    if theirs.ipc_version != ours {
        return Err(IpcError::VersionMismatch {
            ours,
            theirs: theirs.ipc_version,
        });
    }
    Ok(())
}

/// Checks that a decoded message came with exactly the fds it carries.
fn check_fds<T: Message>(message: &T, fds: &[OwnedFd]) -> Result<(), IpcError> {
    match (message.fds(), fds.len()) {
        (want, got) if want == got => Ok(()),
        (0, _) => Err(IpcError::Fds(
            "fds arrived with a message that carries none",
        )),
        _ => Err(IpcError::Fds(
            "a message arrived without the fds it carries",
        )),
    }
}

/// Room for the control message of [`MAX_FDS`] fds and more, so that extra fds are seen (and
/// closed) rather than cut off.
const ANCILLARY_BUF: usize = 128;

/// A process's end of an IPC socket pair, registered with tokio.
///
/// `send` and `recv` each use the socket from one task at a time: the datagrams of one message
/// must not interleave with another's, and neither is cancel-safe. Use one writer task and one
/// reader task.
#[derive(Debug)]
pub struct IpcSocket {
    socket: UnixSeqpacket,
}

impl IpcSocket {
    /// A connected pair: ours, registered with tokio, and the peer's end, to hand to another
    /// process. Both are close-on-exec; the peer's end stays blocking.
    pub fn pair() -> io::Result<(Self, OwnedFd)> {
        let (ours, theirs) = raw_pair()?;
        Ok((Self::from_owned(ours)?, theirs))
    }

    /// Wraps a connected `SOCK_SEQPACKET` socket that this process owns.
    pub fn from_owned(fd: OwnedFd) -> io::Result<Self> {
        fcntl(&fd, FcntlArg::F_SETFL(OFlag::O_NONBLOCK))?;
        Ok(Self {
            socket: UnixSeqpacket::try_from(fd)?,
        })
    }

    /// Exchanges [`IpcHello`]s on `channel`: sends ours, then checks theirs.
    pub async fn hello(&self, channel: Channel) -> Result<(), IpcError> {
        self.hello_version(channel.version()).await
    }

    /// Exchanges [`IpcHello`]s with an explicit version.
    pub async fn hello_version(&self, version: u32) -> Result<(), IpcError> {
        self.send_hello(version).await?;
        self.recv_hello(version).await
    }

    /// Sends our [`IpcHello`].
    pub async fn send_hello(&self, version: u32) -> Result<(), IpcError> {
        self.send(&IpcHello {
            ipc_version: version,
        })
        .await
    }

    /// Reads the peer's [`IpcHello`] and checks its version against `version`.
    pub async fn recv_hello(&self, version: u32) -> Result<(), IpcError> {
        check_hello(self.recv().await?, version)
    }

    /// Encodes and sends one message that carries no fds, in as many datagrams as it needs.
    pub async fn send<T: Message>(&self, message: &T) -> Result<(), IpcError> {
        self.send_fds(message, &[]).await
    }

    /// Encodes and sends one message with its fds, which go with its first datagram. The fds
    /// stay open here: the caller closes its copies.
    pub async fn send_fds<T: Message>(
        &self,
        message: &T,
        fds: &[BorrowedFd<'_>],
    ) -> Result<(), IpcError> {
        if fds.len() != message.fds() || fds.len() > MAX_FDS {
            return Err(IpcError::Fds(
                "a message to send with the wrong number of fds",
            ));
        }
        let encoded = encode(message)?;
        for (i, datagram) in datagrams(&encoded).enumerate() {
            if i == 0 && !fds.is_empty() {
                let mut buf = [0u8; ANCILLARY_BUF];
                let mut ancillary = AncillaryMessageWriter::new(&mut buf);
                ancillary
                    .add_fds(fds.iter().copied())
                    .map_err(io::Error::from)?;
                closed_on_epipe(
                    self.socket
                        .send_with_ancillary(&datagram, &mut ancillary)
                        .await,
                )?;
            } else {
                self.send_datagram(&datagram).await?;
            }
        }
        Ok(())
    }

    /// Receives and decodes one message that carries no fds, or `None` once the peer has closed
    /// its end.
    pub async fn recv<T: Message>(&self) -> Result<Option<T>, IpcError> {
        Ok(self.recv_fds().await?.map(|(message, _)| message))
    }

    /// Receives and decodes one message and the fds it carries, or `None` once the peer has
    /// closed its end. Fds that come with anything but the first datagram of a message that
    /// carries them are closed, and an error.
    pub async fn recv_fds<T: Message>(&self) -> Result<Option<(T, Vec<OwnedFd>)>, IpcError> {
        let mut buf = RecvBuf::new(MAX_CHUNK + 1);
        let mut reassembler = Reassembler::default();
        let mut fds = Vec::new();
        loop {
            let mut cmsg = [0u8; ANCILLARY_BUF];
            let (info, ancillary) = self
                .socket
                .recv_with_ancillary(&mut buf.buf, &mut cmsg)
                .await?;
            buf.wrote(info.bytes_read());
            let cut = ancillary.is_truncated();
            let mut received = Vec::new();
            let mut other = false;
            for m in ancillary.into_messages() {
                match m {
                    OwnedAncillaryMessage::FileDescriptors(f) => received.extend(f),
                    _ => other = true,
                }
            }
            if cut || other || info.ancillary_truncated() {
                return Err(IpcError::Fds("unexpected ancillary data"));
            }
            let n = info.bytes_read();
            if n == 0 {
                // A datagram always has its flags byte, so 0 is the end of the stream.
                return end_of_stream(&reassembler);
            }
            // A message's fds come with its first datagram; a message cut off takes its own.
            if Reassembler::starts(&buf.buf[..n]) {
                fds = received;
            } else if !received.is_empty() {
                return Err(IpcError::Fds(
                    "fds arrived after a message's first datagram",
                ));
            }
            if let Some(m) = reassembler.push(&buf.buf[..n], info.truncated())? {
                let message: T = postcard::from_bytes(&m)?;
                check_fds(&message, &fds)?;
                return Ok(Some((message, fds)));
            }
        }
    }

    /// Receives messages in a task of its own, for a caller that `select!`s (a receive isn't
    /// cancel-safe). The channel ends when the peer closes its end, after the first error, or
    /// when the receiver is dropped: then at once, so the task's hold on the socket goes with it
    /// (the GPU broker closes a session's channels by dropping them).
    pub fn spawn_reader<T: Message + Send + 'static>(
        self: Arc<Self>,
    ) -> mpsc::Receiver<Result<(T, Vec<OwnedFd>), IpcError>> {
        let (tx, rx) = mpsc::channel(16);
        tokio::spawn(async move {
            loop {
                let received = tokio::select! {
                    received = self.recv_fds::<T>() => received,
                    // Nobody reads any more: a half-received message is dropped with the socket.
                    () = tx.closed() => return,
                };
                let message = match received {
                    Ok(Some(message)) => Ok(message),
                    Ok(None) => return,
                    Err(e) => Err(e),
                };
                let broken = message.is_err();
                if tx.send(message).await.is_err() || broken {
                    return;
                }
            }
        });
        rx
    }

    /// Sends one raw datagram.
    pub async fn send_datagram(&self, datagram: &[u8]) -> Result<(), IpcError> {
        closed_on_epipe(self.socket.send(datagram).await)
    }

    /// Receives one raw datagram into `buf`; 0 means the peer has closed its end.
    pub async fn recv_datagram(&self, buf: &mut [u8]) -> Result<usize, IpcError> {
        Ok(self.socket.recv(buf).await?.bytes_read())
    }
}

/// A connected `SOCK_SEQPACKET` pair, both ends blocking and close-on-exec.
pub fn raw_pair() -> io::Result<(OwnedFd, OwnedFd)> {
    Ok(socketpair(
        AddressFamily::Unix,
        SockType::SeqPacket,
        None,
        SockFlag::SOCK_CLOEXEC,
    )?)
}

/// A connected `SOCK_STREAM` pair, both ends blocking and close-on-exec: for a child that is sent,
/// and sends, a byte stream rather than messages (`salsa replay`). A `SOCK_SEQPACKET`
/// pair used as a stream fails a write bigger than its send buffer (`EMSGSIZE`), and cuts a
/// datagram bigger than the reader's buffer short.
pub fn stream_pair() -> io::Result<(OwnedFd, OwnedFd)> {
    Ok(socketpair(
        AddressFamily::Unix,
        SockType::Stream,
        None,
        SockFlag::SOCK_CLOEXEC,
    )?)
}

fn closed_on_epipe(sent: io::Result<usize>) -> Result<(), IpcError> {
    match sent {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Err(IpcError::Closed),
        Err(e) => Err(e.into()),
    }
}

fn end_of_stream<T>(reassembler: &Reassembler) -> Result<Option<T>, IpcError> {
    if reassembler.in_progress() {
        Err(IpcError::Malformed("the socket closed inside a message"))
    } else {
        Ok(None)
    }
}

/// The adapter's end of the edge's IPC: the socket it inherits as fd 3, used with blocking
/// calls. No fds travel on it.
///
/// It holds the number and uses nix's raw-fd `send` and `recvmsg`. The fd stays open for the life
/// of the process. `send` and `recv` may run on two threads at once, but each on one thread at a
/// time.
#[derive(Debug, Clone, Copy)]
pub struct InheritedIpc {
    fd: RawFd,
}

impl InheritedIpc {
    /// The adapter's IPC fd.
    pub const FD: RawFd = 3;

    /// Uses the inherited fd [`Self::FD`].
    pub fn fd3() -> Self {
        Self { fd: Self::FD }
    }

    /// The fd's number, for the dev probe's `connect`.
    pub fn raw_fd(&self) -> RawFd {
        self.fd
    }

    /// Exchanges [`IpcHello`]s ([`IPC_VERSION`]): sends ours, then checks theirs.
    pub fn hello(&self) -> Result<(), IpcError> {
        self.send(&IpcHello {
            ipc_version: IPC_VERSION,
        })?;
        check_hello(self.recv()?, IPC_VERSION)
    }

    pub fn send<T: Message>(&self, message: &T) -> Result<(), IpcError> {
        let encoded = encode(message)?;
        for datagram in datagrams(&encoded) {
            loop {
                match send(self.fd, &datagram, MsgFlags::MSG_NOSIGNAL) {
                    Ok(_) => break,
                    Err(Errno::EINTR) => continue,
                    Err(Errno::EPIPE | Errno::ECONNRESET) => return Err(IpcError::Closed),
                    Err(e) => return Err(io::Error::from(e).into()),
                }
            }
        }
        Ok(())
    }

    pub fn recv<T: Message>(&self) -> Result<Option<T>, IpcError> {
        let mut buf = RecvBuf::new(MAX_CHUNK + 2);
        let mut reassembler = Reassembler::default();
        loop {
            // No room for control messages: fds a peer sends are closed by the kernel, which
            // reports them with MSG_CTRUNC.
            let received = {
                let mut iov = [io::IoSliceMut::new(&mut buf.buf)];
                recvmsg::<()>(self.fd, &mut iov, None, MsgFlags::empty())
                    .map(|r| (r.bytes, r.flags))
            };
            let n = match received {
                Ok((n, flags)) => {
                    buf.wrote(n);
                    if flags.contains(MsgFlags::MSG_CTRUNC) {
                        return Err(IpcError::Fds(
                            "fds arrived with a message that carries none",
                        ));
                    }
                    n
                }
                Err(Errno::EINTR) => continue,
                Err(Errno::ECONNRESET) => 0,
                Err(e) => return Err(io::Error::from(e).into()),
            };
            if n == 0 {
                return end_of_stream(&reassembler);
            }
            // A datagram longer than the buffer would be cut to its length.
            let truncated = n == buf.buf.len();
            if let Some(m) = reassembler.push(&buf.buf[..n], truncated)? {
                return Ok(Some(postcard::from_bytes(&m)?));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (IpcSocket, IpcSocket) {
        let (a, b) = IpcSocket::pair().unwrap();
        (a, IpcSocket::from_owned(b).unwrap())
    }

    #[test]
    fn a_certificate_mismatch_names_what_was_presented() {
        let digest = [0xab; 32];
        let named = format!(
            "the server's certificate isn't the pin: it {}",
            presented(&digest)
        );
        assert_eq!(presented_certificate(&named), Some(hex(&digest).as_str()));
        let mid = format!("it {}; pin that if it is the server's", presented(&digest));
        assert_eq!(presented_certificate(&mid), Some(hex(&digest).as_str()));
        // The first of several that is whole; nothing that is short, long, or not lowercase hex.
        let late = format!("presented nothing, then {}", presented(&digest));
        assert_eq!(presented_certificate(&late), Some(hex(&digest).as_str()));
        let long = format!("{}0", presented(&digest));
        assert_eq!(presented_certificate(&long), None);
        let short = &presented(&digest)[..70];
        assert_eq!(presented_certificate(short), None);
        let upper = presented(&digest)
            .to_uppercase()
            .replace("PRESENTED", "presented");
        assert_eq!(presented_certificate(&upper), None);
        assert_eq!(presented_certificate("presented é"), None);
        assert_eq!(presented_certificate(""), None);
    }

    #[test]
    fn an_unsupported_host_says_why_by_its_first_word() {
        let legacy = unsupported(UNSUPPORTED_LEGACY, "set the target's class to full");
        assert_eq!(legacy, "legacy: set the target's class to full");
        assert_eq!(unsupported_why(&legacy), Some("legacy"));
        let drawing = unsupported(UNSUPPORTED_DRAWING, "drawing orders");
        assert_eq!(unsupported_why(&drawing), Some("drawing"));
        // Only a whole word at the start: NLA's refusals and the rest say nothing more.
        assert_eq!(
            unsupported_why("the RDP server doesn't offer NLA: legacy: x"),
            None
        );
        assert_eq!(unsupported_why("legacyx: y"), None);
        assert_eq!(unsupported_why("legacy"), None);
        assert_eq!(unsupported_why(""), None);
    }

    #[test]
    fn a_waiting_computer_is_unreachable_by_its_first_word() {
        let waiting = unreachable(UNREACHABLE_WAITING, "pc-1 waits for an admin");
        assert_eq!(waiting, "waiting: pc-1 waits for an admin");
        assert_eq!(unreachable_why(&waiting), Some("waiting"));
        let offline = unreachable(UNREACHABLE_OFFLINE, "pc-1's client isn't connected");
        assert_eq!(unreachable_why(&offline), Some("offline"));
        // Only the whole word at the start: a dial's own failure says nothing more.
        assert_eq!(unreachable_why("pc-1: connect: waiting: x"), None);
        assert_eq!(unreachable_why("waitingx: y"), None);
        assert_eq!(unreachable_why("waiting"), None);
        assert_eq!(unreachable_why(""), None);
    }

    #[test]
    fn a_redirect_not_followed_says_why_by_its_first_word_with_its_own_code() {
        for (code, why) in REDIRECT_WHYS {
            let message = redirect(why, "the broker named rdsh9");
            assert_eq!(redirect_why(code, &message), Some(why));
            assert_eq!(failure_why(code, &message), Some(why));
            // Another code's message with the same word says nothing more.
            assert_eq!(redirect_why(FailCode::Internal, &message), None);
            assert_eq!(redirect_why(code, why), None);
            assert_eq!(redirect_why(code, &format!("x {message}")), None);
        }
        assert_eq!(
            redirect_why(FailCode::TargetDenied, "session_host_pin: x"),
            None
        );
        assert_eq!(
            failure_why(FailCode::TargetUnsupported, "legacy: x"),
            Some("legacy")
        );
        assert_eq!(
            failure_why(FailCode::TargetUnreachable, "waiting: x"),
            Some("waiting")
        );
        assert_eq!(failure_why(FailCode::TargetProtocol, "legacy: x"), None);
    }

    #[test]
    fn a_proxmox_console_that_didnt_open_says_why_by_its_first_word_with_its_own_code() {
        for (code, why) in PROXMOX_WHYS {
            let message = proxmox(why, "VM 102 is stopped");
            assert_eq!(proxmox_why(code, &message), Some(why));
            assert_eq!(failure_why(code, &message), Some(why));
            // Another code's message with the same word says nothing more, nor the word alone,
            // nor the word later on.
            assert_eq!(failure_why(FailCode::Internal, &message), None);
            assert_eq!(proxmox_why(code, why), None);
            assert_eq!(proxmox_why(code, &format!("x {message}")), None);
        }
        assert_eq!(
            failure_why(FailCode::AuthFailed, "proxmox_not_running: x"),
            None
        );
        assert_eq!(
            failure_why(FailCode::TargetUnreachable, "proxmox_token: x"),
            None
        );
    }

    #[test]
    fn a_session_code_finds_the_ids_it_starts() {
        let id = "s-af04649f391b7c9b75e91fb8";
        let code = &id[..SESSION_CODE_CHARS];
        assert_eq!(session_code_prefix(code).as_deref(), Some(code));
        assert_eq!(
            session_code_prefix("S-AF04649F391B7").as_deref(),
            Some(code)
        );
        assert_eq!(session_code_prefix(&id[..25]).as_deref(), Some(&id[..25]));
        assert_eq!(session_code_prefix(id).as_deref(), Some(id));
        // Shorter than a code, longer than an id, or not a session's.
        let longer = format!("{id}0");
        for other in [
            &id[..14],
            longer.as_str(),
            "s-af04649f391bz",
            "x-af04649f391b7",
            "",
            "s-",
            "é-af04649f391b7",
        ] {
            assert_eq!(session_code_prefix(other), None, "{other}");
        }
    }

    #[tokio::test]
    async fn messages_round_trip() {
        let (a, b) = pair();
        let target = SshTarget {
            host: "127.0.0.1".into(),
            port: 22,
            user: "dev".into(),
            host_trust: HostTrust::Pin("SHA256:x".into()),
        };
        let sent = [
            ToAdapter::Open {
                target,
                cols: 80,
                rows: 24,
                viewer_id: "v-1".into(),
                appearance: Appearance {
                    theme: [0x123456; 19],
                    cell_px: [9, 18],
                },
                policy: TerminalPolicy::default(),
                password: Some(NamedSecret {
                    name: "dev-password".into(),
                    value: Secret::new(b"xyzzy-password".to_vec()),
                }),
                prompt_timeout_s: 60,
                recording: Some(RecordingSetup {
                    key: Secret::new(vec![7; 32]),
                    header_sha256: [9; 32],
                    mode: RecordingMode::FailClosed,
                    input: true,
                    freeze_after_s: 30,
                }),
                watch: Some("j-0123456789abcdef01234567".into()),
                websocket: Some(WebSocketTransport {
                    url: "wss://8081-abc.e2b.app/".into(),
                    headers: vec![WsHeader {
                        name: "e2b-traffic-access-token".into(),
                        value: Secret::new(b"tok-1".to_vec()),
                    }],
                    cert_sha256: Some([3; 32]),
                }),
            },
            ToAdapter::Query {
                id: 3,
                query: Query::StallSpool(true),
            },
            ToAdapter::AuthAnswer {
                round: 2,
                answers: Answers(vec![
                    Secret::new(b"314159".to_vec()),
                    Secret::new(Vec::new()),
                ]),
            },
            ToAdapter::Mouse(MouseInput {
                action: MouseAction::Press,
                button: MouseButton::WheelDown,
                mods: 4,
                x: 94,
                y: 99,
            }),
            ToAdapter::Key(KeyInput {
                key: "l".into(),
                code: "KeyL".into(),
                mods: 0,
                text: None,
                action: KeyAction::Press,
                seq: Some(9),
            }),
            ToAdapter::Ack {
                viewer_id: "v-1".into(),
                seq: 7,
            },
            ToAdapter::Resize {
                cols: 1,
                rows: 1000,
            },
            ToAdapter::Certificate {
                certificate: "ssh-ed25519-cert-v01@openssh.com AAAA".into(),
                renew_at: 1_800_000_000,
            },
            ToAdapter::CertificateRefused {
                message: "the keys process didn't answer".into(),
            },
            ToAdapter::OpenVnc {
                target: VncTarget {
                    host: "127.0.0.1".into(),
                    port: 5900,
                    user: "ec2-user".into(),
                    cert: Some(VncCert::Pin([7; 32])),
                },
                viewer_id: "v-1".into(),
                password: Some(NamedSecret {
                    name: "dev-vnc-password".into(),
                    value: Secret::new(b"s3cret-p".to_vec()),
                }),
                recording: None,
                agent: true,
                websocket: Some(WebSocketTransport {
                    url: "wss://6080-abc.e2b.app/websockify".into(),
                    headers: Vec::new(),
                    cert_sha256: None,
                }),
                clipboard: ClipboardPolicy::from_mode("to-remote").unwrap(),
            },
            ToAdapter::Pointer(PointerInput {
                x: 8191,
                y: 0,
                buttons: 5,
                wheel: Some(WheelStep::Left),
                relative: Some((-3, 5)),
            }),
            ToAdapter::KeySym {
                keysym: 0x1FF_FFFF,
                down: true,
                code: None,
            },
            ToAdapter::KeySym {
                keysym: 0xFF51,
                down: false,
                code: Some(0xE04B),
            },
            ToAdapter::Shutdown,
        ];
        for m in &sent {
            a.send(m).await.unwrap();
        }
        for m in &sent {
            assert_eq!(b.recv::<ToAdapter>().await.unwrap().as_ref(), Some(m));
        }
        for back in [
            FromAdapter::Failed {
                code: FailCode::HostKeyMismatch,
                message: "pin".into(),
            },
            FromAdapter::Failed {
                code: FailCode::TargetProtocol,
                message: "a rect outside the framebuffer".into(),
            },
            FromAdapter::Display(vec![
                DisplayOut {
                    channel: 16,
                    message: vec![1, 1, 1, 1],
                },
                DisplayOut {
                    channel: 4,
                    message: vec![0xAB; 70_000],
                },
            ]),
            FromAdapter::CertificateRequest {
                public_key: "ssh-ed25519 AAAA".into(),
            },
            FromAdapter::AuthPrompt(AuthPrompt {
                round: 1,
                name: String::new(),
                instruction: "Two lines\nof instruction".into(),
                prompts: vec![
                    PromptLine {
                        text: "Verification code: ".into(),
                        echo: true,
                    },
                    PromptLine {
                        text: "PIN: ".into(),
                        echo: false,
                    },
                ],
            }),
            FromAdapter::Failed {
                code: FailCode::AuthTimeout,
                message: "no answer".into(),
            },
        ] {
            b.send(&back).await.unwrap();
            assert_eq!(a.recv::<FromAdapter>().await.unwrap(), Some(back));
        }
        drop(b);
        assert!(a.recv::<FromAdapter>().await.unwrap().is_none(), "EOF");
    }

    #[tokio::test]
    async fn recording_and_history_messages_round_trip() {
        let (a, b) = pair();
        let sent = [
            ToAdapter::Record {
                kind: 17,
                payload: (0..=255u8).collect(),
            },
            ToAdapter::History {
                id: 3,
                first: (1 << 53) - 1,
                count: 1000,
                cols: 300,
                rows: 24,
            },
            ToAdapter::HistoryData {
                id: 3,
                steps: vec![
                    ReplayStep::Output(vec![0x1b; 256 * 1024]),
                    ReplayStep::Resize { cols: 80, rows: 24 },
                ],
                last: true,
            },
        ];
        for m in &sent {
            // A piece is bigger than the socket's buffer: read while it is sent.
            let (sent, got) = tokio::join!(a.send(m), b.recv::<ToAdapter>());
            sent.unwrap();
            assert_eq!(got.unwrap().as_ref(), Some(m));
        }
        for back in [
            FromAdapter::History {
                id: 3,
                answer: HistoryAnswer::More,
            },
            FromAdapter::History {
                id: 3,
                answer: HistoryAnswer::Lines {
                    lines: vec![Some("1".into()), None],
                    complete: false,
                },
            },
            FromAdapter::History {
                id: 4,
                answer: HistoryAnswer::Failed("no lines".into()),
            },
            FromAdapter::Job {
                id: 5,
                reply: Err(JobError {
                    code: JobErrorCode::RecordingBehind,
                    message: "behind".into(),
                }),
            },
        ] {
            b.send(&back).await.unwrap();
            assert_eq!(a.recv::<FromAdapter>().await.unwrap(), Some(back));
        }
        // Recorded content never shows in Debug.
        let shown = format!(
            "{:?} {:?}",
            sent[2],
            HistoryAnswer::Lines {
                lines: vec![Some("xyzzy-line".into())],
                complete: true,
            }
        );
        assert!(
            !shown.contains("27, 27") && !shown.contains("xyzzy"),
            "{shown}"
        );
    }

    #[tokio::test]
    async fn job_messages_round_trip() {
        let (a, b) = pair();
        let target = SshTarget {
            host: "h".into(),
            port: 2222,
            user: "u".into(),
            host_trust: HostTrust::Pin("SHA256:x".into()),
        };
        let sent = [
            ToAdapter::OpenExec {
                target,
                job_ttl_s: 86400,
                max_sessions: 10,
                sudo_path: "/usr/bin/sudo".into(),
                secrets: vec![NamedSecret {
                    name: "dev-sudo".into(),
                    value: Secret::new(b"xyzzy-password".to_vec()),
                }],
                password: None,
                recording: None,
                websocket: None,
            },
            ToAdapter::Job {
                id: 7,
                request: JobRequest::Run {
                    job: "j-0123456789abcdef01234567".into(),
                    run: RunJob {
                        cmd: "echo 'hi'".into(),
                        workdir: Some("sub dir".into()),
                        env: vec![("A".into(), "xyzzy-env".into())],
                        login: true,
                        shell: None,
                        stdin: false,
                        yield_ms: 10_000,
                        timeout_ms: Some(1000),
                        max_output_tokens: 5000,
                        tty: Some(TtySize { cols: 80, rows: 24 }),
                        view: JobView::Screen,
                        sudo: Some(SudoJob {
                            secret: Some(NamedSecret {
                                name: "dev-sudo".into(),
                                value: Secret::new(b"xyzzy-password".to_vec()),
                            }),
                        }),
                    },
                },
            },
            ToAdapter::Job {
                id: 8,
                request: JobRequest::Write(WriteJob {
                    job: "j-000000000000000000000000".into(),
                    chars: "x\n".into(),
                    eof: true,
                    signal: Some(JobSignal::Int),
                    offset: 3,
                    yield_ms: 0,
                    max_output_tokens: 1,
                    view: JobView::Stream,
                    withheld: vec![(1, 2), (5, u64::MAX)],
                }),
            },
            ToAdapter::Job {
                id: 12,
                request: JobRequest::Size {
                    job: "j-000000000000000000000000".into(),
                },
            },
            ToAdapter::Fs {
                id: 9,
                request: FsRequest::Read(FsRead {
                    path: "/etc/hosts".into(),
                    offset: 1,
                    limit: 2,
                }),
            },
            ToAdapter::Fs {
                id: 10,
                request: FsRequest::Write(FsWrite {
                    path: "/tmp/x".into(),
                    if_match: IfMatch::Sha256([7; 32]),
                    change: FsChange::Content(b"xyzzy content".to_vec()),
                }),
            },
            ToAdapter::Fs {
                id: 11,
                request: FsRequest::Write(FsWrite {
                    path: "/tmp/x".into(),
                    if_match: IfMatch::Absent,
                    change: FsChange::Edit {
                        old: "xyzzy old".into(),
                        new: "xyzzy new".into(),
                        replace_all: true,
                    },
                }),
            },
        ];
        for m in &sent {
            a.send(m).await.unwrap();
        }
        for m in &sent {
            assert_eq!(b.recv::<ToAdapter>().await.unwrap().as_ref(), Some(m));
        }
        let debug = format!("{sent:?}");
        assert!(
            !debug.contains("xyzzy") && !debug.contains("x\\n"),
            "{debug}"
        );
        let back = [
            FromAdapter::Job {
                id: 7,
                reply: Ok(JobResult {
                    job: "j-000000000000000000000000".into(),
                    status: JobStatus::Exited,
                    exit_code: Some(3),
                    timed_out: false,
                    offset: 0,
                    next_offset: 1,
                    head: "h".into(),
                    tail: String::new(),
                    omitted: Some((1, 2)),
                    screen: Some(JobScreen::blank(TtySize { cols: 20, rows: 5 })),
                    withheld: vec![(0, 1)],
                }),
            },
            FromAdapter::Queued { count: 3 },
            FromAdapter::Job {
                id: 8,
                reply: Err(JobError {
                    code: JobErrorCode::OutOfBounds,
                    message: "past the end".into(),
                }),
            },
            FromAdapter::Fs {
                id: 9,
                reply: Ok(FsResult::Read(FileContent {
                    size: 3,
                    sha256: Some([1; 32]),
                    offset: 1,
                    next_offset: 3,
                    encoding: FsEncoding::Base64,
                    data: b"\xffxyzzy".to_vec(),
                })),
            },
            FromAdapter::Fs {
                id: 10,
                reply: Ok(FsResult::Written(FileWritten {
                    size: 4,
                    sha256: [2; 32],
                    created: true,
                    replacements: Some(2),
                })),
            },
            FromAdapter::Fs {
                id: 11,
                reply: Err(JobError {
                    code: JobErrorCode::PermissionDenied,
                    message: "denied".into(),
                }),
            },
        ];
        for m in &back {
            b.send(m).await.unwrap();
        }
        for m in &back {
            assert_eq!(a.recv::<FromAdapter>().await.unwrap().as_ref(), Some(m));
        }
        let debug = format!("{back:?}");
        assert!(
            !debug.contains("xyzzy") && !debug.contains("255"),
            "{debug}"
        );
        for s in JobSignal::ALL {
            assert_eq!(JobSignal::from_name(s.as_str()), Some(s));
        }
        assert_eq!(JobSignal::from_name("BOGUS"), None);
    }

    #[tokio::test]
    async fn ipc_large_messages_are_chunked() {
        let (a, b) = pair();
        let data: Vec<u8> = (0..1024 * 1024).map(|i| (i % 251) as u8).collect();
        let diff = |data: Vec<u8>| {
            FromAdapter::Diff(ViewerDiff {
                viewer_id: "v-1".into(),
                seq: 1,
                epoch: 1,
                cols: 80,
                rows: 24,
                data,
                full: true,
                gap: None,
                colors: Some([1, 2, 3]),
                echo_ack: None,
            })
        };
        let message = diff(data.clone());
        let encoded_len = postcard::to_stdvec(&message).unwrap().len();
        let writer = tokio::spawn(async move {
            a.send(&message).await.unwrap();
            a.send(&FromAdapter::Opened).await.unwrap();
            a
        });
        // Read the raw datagrams: full chunks with MORE set, then a final one without it.
        let mut buf = vec![0u8; MAX_CHUNK + 2];
        let mut reassembled = Vec::new();
        let mut datagrams = 0;
        loop {
            let n = b.recv_datagram(&mut buf).await.unwrap();
            datagrams += 1;
            assert!(n <= MAX_CHUNK + 1, "a datagram of {n} bytes");
            reassembled.extend_from_slice(&buf[1..n]);
            if buf[0] & FLAG_MORE == 0 {
                break;
            }
            assert_eq!(n, MAX_CHUNK + 1, "only the last datagram may be short");
        }
        assert_eq!(datagrams, encoded_len.div_ceil(MAX_CHUNK));
        assert!(datagrams > 1);
        let decoded: FromAdapter = postcard::from_bytes(&reassembled).unwrap();
        assert_eq!(decoded, diff(data.clone()));
        assert_eq!(b.recv().await.unwrap(), Some(FromAdapter::Opened));

        // Through recv, a paste of MAX_MESSAGE arrives whole; anything larger is refused before
        // sending.
        let a = writer.await.unwrap();
        let paste = ToAdapter::Paste {
            text: "x".repeat(MAX_MESSAGE - 16),
            seq: None,
        };
        let (a, b) = (std::sync::Arc::new(a), std::sync::Arc::new(b));
        let sender = {
            let (a, paste) = (a.clone(), paste.clone());
            tokio::spawn(async move { a.send(&paste).await.unwrap() })
        };
        assert_eq!(b.recv::<ToAdapter>().await.unwrap(), Some(paste));
        sender.await.unwrap();
        let too_big = ToAdapter::Paste {
            text: "x".repeat(MAX_MESSAGE),
            seq: Some(1),
        };
        assert!(matches!(a.send(&too_big).await, Err(IpcError::TooLarge(_))));
    }

    #[test]
    fn new_job_ids_are_valid() {
        let id = new_job_id();
        assert!(valid_job_id(&id), "{id}");
        assert_ne!(id, new_job_id());
    }

    #[test]
    fn job_ids_and_env_names() {
        assert!(valid_job_id("j-0123456789abcdef01234567"));
        for bad in [
            "j-0123456789abcdef0123456",
            "j-0123456789abcdef012345678",
            "j-0123456789ABCDEF01234567",
            "x-0123456789abcdef01234567",
            "j-0123456789abcdef0123456/",
            "j-../../../../../../../etc",
        ] {
            assert!(!valid_job_id(bad), "{bad}");
        }
        assert!(valid_env_name("_A1"));
        assert!(valid_env_name(&"A".repeat(128)));
        for bad in ["", "1X", "A-B", "A B", "É", &"A".repeat(129)] {
            assert!(!valid_env_name(bad), "{bad}");
        }
    }

    #[test]
    fn blocking_and_async_ends_agree() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (ours, theirs) = runtime.block_on(async { IpcSocket::pair() }).unwrap();
        // The blocking end needs the fd by number; this test owns it for the test's duration.
        let blocking = InheritedIpc {
            fd: std::os::fd::AsRawFd::as_raw_fd(&theirs),
        };
        let peer = std::thread::spawn(move || {
            blocking.hello().unwrap();
            let big: Option<ToAdapter> = blocking.recv().unwrap();
            blocking
                .send(&FromAdapter::Reply {
                    id: 1,
                    json: "7".repeat(200_000),
                })
                .unwrap();
            big
        });
        runtime.block_on(async {
            ours.hello(Channel::Adapter).await.unwrap();
            ours.send(&ToAdapter::Paste {
                text: "1".repeat(300_000),
                seq: Some(1),
            })
            .await
            .unwrap();
            let back: Option<FromAdapter> = ours.recv().await.unwrap();
            assert_eq!(
                back,
                Some(FromAdapter::Reply {
                    id: 1,
                    json: "7".repeat(200_000)
                })
            );
        });
        assert_eq!(
            peer.join().unwrap(),
            Some(ToAdapter::Paste {
                text: "1".repeat(300_000),
                seq: Some(1),
            })
        );
        drop(theirs);
    }

    #[tokio::test]
    async fn malformed_datagrams_are_errors() {
        let (a, b) = pair();
        a.send_datagram(&[0x80, 0]).await.unwrap();
        assert!(matches!(
            b.recv::<FromAdapter>().await,
            Err(IpcError::Malformed(_))
        ));
        a.send_datagram(&[FLAG_MORE, 1]).await.unwrap();
        drop(a);
        assert!(matches!(
            b.recv::<FromAdapter>().await,
            Err(IpcError::Malformed(_))
        ));
    }

    /// Edge-restart survival: every datagram after a message's first says it continues one.
    #[test]
    fn continuations_are_marked() {
        let encoded = vec![7u8; 2 * MAX_CHUNK + 5];
        let flags: Vec<u8> = datagrams(&encoded).map(|d| d[0]).collect();
        assert_eq!(
            flags,
            [FLAG_MORE, FLAG_MORE | FLAG_CONT, FLAG_CONT],
            "three chunks"
        );
        assert_eq!(datagrams(&[1]).map(|d| d[0]).collect::<Vec<_>>(), [0]);
    }

    /// Edge-restart survival: a sender that died inside a message leaves its start in the
    /// socket, and its successor's first message is read whole; a new reader skips what is left of
    /// a message its predecessor began reading.
    #[tokio::test]
    async fn a_message_cut_off_is_dropped_and_a_new_reader_skips_its_rest() {
        let (a, b) = pair();
        let opened = postcard::to_stdvec(&FromAdapter::Opened).unwrap();
        let mut whole = vec![0u8];
        whole.extend_from_slice(&opened);
        // The dead sender's start, then its successor's message.
        a.send_datagram(&[FLAG_MORE, 1, 2, 3]).await.unwrap();
        a.send_datagram(&whole).await.unwrap();
        assert_eq!(b.recv().await.unwrap(), Some(FromAdapter::Opened));
        // A message whose start the previous reader took: its rest is skipped.
        a.send_datagram(&[FLAG_MORE | FLAG_CONT, 9, 9])
            .await
            .unwrap();
        a.send_datagram(&[FLAG_CONT, 9]).await.unwrap();
        a.send(&FromAdapter::Running { count: 3 }).await.unwrap();
        assert_eq!(
            b.recv().await.unwrap(),
            Some(FromAdapter::Running { count: 3 })
        );
        // The blocking end does the same.
        let (ours, theirs) = IpcSocket::pair().unwrap();
        let blocking = InheritedIpc {
            fd: std::os::fd::AsRawFd::as_raw_fd(&theirs),
        };
        ours.send_datagram(&[FLAG_CONT, 9]).await.unwrap();
        ours.send_datagram(&[FLAG_MORE, 1, 2]).await.unwrap();
        ours.send(&ToAdapter::Shutdown).await.unwrap();
        let got = tokio::task::spawn_blocking(move || blocking.recv::<ToAdapter>().unwrap())
            .await
            .unwrap();
        assert_eq!(got, Some(ToAdapter::Shutdown));
        drop(theirs);
    }

    #[tokio::test]
    async fn hello_detects_a_version_mismatch() {
        let (a, b) = pair();
        let peer = tokio::spawn(async move {
            b.send(&IpcHello { ipc_version: 2 }).await.unwrap();
            b.recv::<IpcHello>().await.unwrap()
        });
        match a.hello(Channel::Adapter).await {
            Err(IpcError::VersionMismatch {
                ours: IPC_VERSION,
                theirs: 2,
            }) => {}
            other => panic!("expected a version mismatch, got {other:?}"),
        }
        assert_eq!(
            peer.await.unwrap(),
            Some(IpcHello {
                ipc_version: IPC_VERSION
            })
        );

        let (a, b) = pair();
        let peer = tokio::spawn(async move { b.hello(Channel::Adapter).await });
        a.hello(Channel::Adapter).await.unwrap();
        peer.await.unwrap().unwrap();
    }

    /// A file's bytes and the largest offsets cross whole, and print as counts.
    #[tokio::test]
    async fn ipc_file_messages_roundtrip() {
        let (a, b) = pair();
        let to = vec![
            ToAdapter::File {
                id: 1,
                transfer: 9,
                step: FileStep::Get {
                    from: FileSource::Copied { offer: 3, file: 2 },
                    offset: u64::MAX,
                    max: None,
                },
            },
            ToAdapter::File {
                id: 2,
                transfer: 9,
                step: FileStep::Write(vec![7; FILE_PIECE]),
            },
            ToAdapter::FileBytes {
                id: 4,
                answer: Ok(FileBytes(vec![8; FILE_PIECE])),
            },
            ToAdapter::OpenFiles {
                source: FilesSource::Client,
            },
        ];
        for m in &to {
            // Both at once: a piece is larger than the socket's buffer.
            let (sent, got) = tokio::join!(a.send(m), b.recv::<ToAdapter>());
            sent.unwrap();
            assert_eq!(got.unwrap().as_ref(), Some(m));
        }
        let from = FromAdapter::File {
            id: 1,
            answer: Ok(FileAnswer::Held(vec![HeldPut {
                transfer: 9,
                asked: "a".into(),
                path: "/home/u/a".into(),
                size: u64::MAX,
                modified_at: Some(1),
                if_exists: IfExists::Replace,
                offset: 1 << 40,
            }])),
        };
        a.send(&from).await.unwrap();
        assert_eq!(b.recv::<FromAdapter>().await.unwrap(), Some(from));
        assert!(format!("{:?}", to[1]).contains("Write(262144 bytes)"));
        assert!(format!("{:?}", to[2]).contains("262144 bytes"));
    }

    #[tokio::test]
    async fn ipc_channels_check_versions() {
        assert_eq!(
            Channel::ALL.map(Channel::version),
            [
                IPC_VERSION,
                CONTROL_IPC_VERSION,
                DIALER_IPC_VERSION,
                DIAL_IPC_VERSION,
                keys::KEYS_IPC_VERSION,
                EGRESS_IPC_VERSION,
                frame::FRAME_IPC_VERSION,
                encode::ENCODE_IPC_VERSION,
                picture::PICTURE_IPC_VERSION,
                broker::BROKER_IPC_VERSION,
                runner::RUNNER_IPC_VERSION,
                CLIENTS_IPC_VERSION,
            ]
        );
        // Each version, pinned: a change to a channel's messages raises it here too.
        assert_eq!(IPC_VERSION, 51);
        assert_eq!(DIAL_IPC_VERSION, 4);
        assert_eq!(CONTROL_IPC_VERSION, 15);
        assert_eq!(frame::FRAME_IPC_VERSION, 21);
        assert_eq!(encode::ENCODE_IPC_VERSION, 11);
        assert_eq!(picture::PICTURE_IPC_VERSION, 2);
        assert_eq!(MAX_FDS, 4);
        assert_eq!(DIALER_IPC_VERSION, 3);
        assert_eq!(EGRESS_IPC_VERSION, 7);
        assert_eq!(CLIENTS_IPC_VERSION, 3);
        assert_eq!(keys::KEYS_IPC_VERSION, 17);
        assert_eq!(runner::RUNNER_IPC_VERSION, 8);
        for channel in Channel::ALL {
            // The right version passes on both ends.
            let (a, b) = pair();
            let peer = tokio::spawn(async move { b.hello(channel).await });
            a.hello(channel).await.unwrap();
            peer.await.unwrap().unwrap();

            // Any other is a mismatch on both ends: each reports its own version and the peer's.
            for other in [channel.version() + 1, channel.version() - 1, 0x7fff_ffff] {
                let (a, b) = pair();
                let peer = tokio::spawn(async move { b.hello_version(other).await });
                let ours = channel.version();
                match a.hello(channel).await {
                    Err(IpcError::VersionMismatch { ours: o, theirs: t })
                        if o == ours && t == other => {}
                    r => panic!("{channel:?}: expected a mismatch with {other}, got {r:?}"),
                }
                match peer.await.unwrap() {
                    Err(IpcError::VersionMismatch { ours: o, theirs: t })
                        if o == other && t == ours => {}
                    r => panic!("{channel:?}: the peer with {other} got {r:?}"),
                }
            }
        }
        // The blocking end checks IPC_VERSION.
        let (ours, theirs) = raw_pair().unwrap();
        let blocking = InheritedIpc {
            fd: std::os::fd::AsRawFd::as_raw_fd(&theirs),
        };
        let ours = IpcSocket::from_owned(ours).unwrap();
        let peer = std::thread::spawn(move || blocking.hello());
        ours.hello_version(1).await.unwrap_err();
        assert!(matches!(
            peer.join().unwrap(),
            Err(IpcError::VersionMismatch {
                ours: IPC_VERSION,
                theirs: 1
            })
        ));
        drop(theirs);
    }

    /// A pipe: what's written on one end is read from the other.
    fn pipe_works(write: &OwnedFd, read: &OwnedFd, text: &[u8]) {
        assert_eq!(nix::unistd::write(write, text).unwrap(), text.len());
        let mut buf = [0u8; 64];
        let n = nix::unistd::read(read, &mut buf).unwrap();
        assert_eq!(&buf[..n], text);
    }

    #[tokio::test]
    async fn ipc_fds_pass_over_seqpacket() {
        use crate::control::{FromSupervisor, ToSupervisor};
        use crate::dial::{DialReply, ToDialer};
        use std::os::fd::AsFd;

        let (a, b) = pair();
        // One fd: a pipe's write end, written by the receiver and read here.
        let (r1, w1) = nix::unistd::pipe().unwrap();
        let bind = ToDialer::Bind {
            session: "s-0123456789abcdef01234567".into(),
            target: "sbx-demo".into(),
            owner: "sp-0123456789abcdef01234567".into(),
        };
        a.send_fds(&bind, &[w1.as_fd()]).await.unwrap();
        drop(w1);
        let (got, fds) = b.recv_fds::<ToDialer>().await.unwrap().unwrap();
        assert_eq!(got, bind);
        assert_eq!(fds.len(), 1);
        pipe_works(&fds[0], &r1, b"one");

        // Two fds, with a message that spans several datagrams.
        let (r2, w2) = nix::unistd::pipe().unwrap();
        let (r3, w3) = nix::unistd::pipe().unwrap();
        let spawned = FromSupervisor::Spawned {
            session: "s".repeat(200_000),
            pid: 7,
            display: None,
        };
        let sender = {
            let spawned = spawned.clone();
            tokio::spawn(async move {
                a.send_fds(&spawned, &[r2.as_fd(), w3.as_fd()])
                    .await
                    .unwrap();
                a
            })
        };
        let (got, fds) = b.recv_fds::<FromSupervisor>().await.unwrap().unwrap();
        let a = sender.await.unwrap();
        assert_eq!(got, spawned);
        assert_eq!(fds.len(), 2);
        pipe_works(&w2, &fds[0], b"two");
        pipe_works(&fds[1], &r3, b"three");
        drop(fds);

        // A message without fds works.
        a.send(&ToSupervisor::Ready).await.unwrap();
        assert_eq!(
            b.recv::<ToSupervisor>().await.unwrap(),
            Some(ToSupervisor::Ready)
        );
        a.send(&DialReply::Failed {
            code: crate::dial::DialError::Denied,
            message: "no".into(),
        })
        .await
        .unwrap();
        assert!(matches!(
            b.recv_fds::<DialReply>().await.unwrap(),
            Some((DialReply::Failed { .. }, fds)) if fds.is_empty()
        ));

        // The sender refuses a message with the wrong number of fds.
        let (r4, w4) = nix::unistd::pipe().unwrap();
        assert!(matches!(a.send(&bind).await, Err(IpcError::Fds(_))));
        assert!(matches!(
            a.send_fds(&ToSupervisor::Ready, &[w4.as_fd()]).await,
            Err(IpcError::Fds(_))
        ));

        // Unexpected fds: sent by hand with a message that carries none. The receiver closes
        // them and reports an error, so the pipe's only write end left is ours.
        let raw = encode(&ToSupervisor::Ready).unwrap();
        let mut datagram = vec![0u8];
        datagram.extend_from_slice(&raw);
        let mut buf = [0u8; ANCILLARY_BUF];
        let mut ancillary = AncillaryMessageWriter::new(&mut buf);
        ancillary.add_fds([w4.as_fd()]).unwrap();
        a.socket
            .send_with_ancillary(&datagram, &mut ancillary)
            .await
            .unwrap();
        drop(w4);
        assert!(matches!(
            b.recv::<ToSupervisor>().await,
            Err(IpcError::Fds(_))
        ));
        let mut one = [0u8; 1];
        assert_eq!(
            nix::unistd::read(&r4, &mut one).unwrap(),
            0,
            "the received copy was closed"
        );

        // A message that should carry fds arriving without them is an error too.
        let raw = encode(&bind).unwrap();
        let mut datagram = vec![0u8];
        datagram.extend_from_slice(&raw);
        a.send_datagram(&datagram).await.unwrap();
        assert!(matches!(
            b.recv_fds::<ToDialer>().await,
            Err(IpcError::Fds(_))
        ));

        // And so are fds on a later datagram of a message.
        let (r5, w5) = nix::unistd::pipe().unwrap();
        let raw = encode(&spawned).unwrap();
        let chunks: Vec<_> = datagrams(&raw).collect();
        a.send_datagram(&chunks[0]).await.unwrap();
        let mut buf = [0u8; ANCILLARY_BUF];
        let mut ancillary = AncillaryMessageWriter::new(&mut buf);
        ancillary.add_fds([w5.as_fd()]).unwrap();
        a.socket
            .send_with_ancillary(&chunks[1], &mut ancillary)
            .await
            .unwrap();
        drop(w5);
        assert!(matches!(
            b.recv_fds::<FromSupervisor>().await,
            Err(IpcError::Fds(_))
        ));
        assert_eq!(
            nix::unistd::read(&r5, &mut one).unwrap(),
            0,
            "the received copy was closed"
        );
    }

    /// The ack and output messages round-trip: `FramesDone{frame, queue_bytes, render_ms}` across
    /// their ranges, and `SuppressOutput` both ways.
    #[tokio::test]
    async fn ipc_acks_and_output_roundtrip() {
        let (a, b) = pair();
        let sent = [
            ToAdapter::FramesDone {
                frame: 1,
                queue_bytes: 0,
                render_ms: 0,
            },
            ToAdapter::FramesDone {
                frame: 42,
                queue_bytes: 156_000,
                render_ms: 12,
            },
            ToAdapter::FramesDone {
                frame: u64::MAX,
                queue_bytes: u32::MAX,
                render_ms: u16::MAX,
            },
            ToAdapter::SuppressOutput { suppress: true },
            ToAdapter::SuppressOutput { suppress: false },
        ];
        for m in &sent {
            a.send(m).await.unwrap();
        }
        for m in &sent {
            assert_eq!(b.recv::<ToAdapter>().await.unwrap().as_ref(), Some(m));
        }
    }

    /// The epoch messages round-trip: `NewEpoch`, and `EpochAnswer` either way.
    #[tokio::test]
    async fn ipc_new_epoch_roundtrip() {
        let (a, b) = pair();
        a.send(&ToAdapter::NewEpoch).await.unwrap();
        a.send(&ToAdapter::SuppressOutput { suppress: true })
            .await
            .unwrap();
        assert_eq!(
            b.recv::<ToAdapter>().await.unwrap(),
            Some(ToAdapter::NewEpoch)
        );
        assert_eq!(
            b.recv::<ToAdapter>().await.unwrap(),
            Some(ToAdapter::SuppressOutput { suppress: true })
        );
        let answers = [
            FromAdapter::EpochAnswer { started: true },
            FromAdapter::EpochAnswer { started: false },
        ];
        for m in &answers {
            b.send(m).await.unwrap();
        }
        for m in &answers {
            assert_eq!(a.recv::<FromAdapter>().await.unwrap().as_ref(), Some(m));
        }
    }

    /// AAC passthrough: an `AudioFrame` round-trips as Opus and as AAC with its config, and its
    /// `Debug` names the codec and the size, never the sound.
    #[tokio::test]
    async fn ipc_audio_frames_roundtrip_opus_and_aac() {
        let (a, b) = pair();
        let frames = [
            AudioFrame {
                seq: 1,
                data: vec![0xfc, 1, 2],
                aac: None,
            },
            AudioFrame {
                seq: 2,
                data: vec![0x21; 300],
                aac: Some(vec![0x12, 0x10]),
            },
        ];
        for f in &frames {
            b.send(&FromAdapter::Audio(f.clone())).await.unwrap();
        }
        for f in &frames {
            assert_eq!(
                a.recv::<FromAdapter>().await.unwrap(),
                Some(FromAdapter::Audio(f.clone()))
            );
        }
        assert_eq!(format!("{:?}", frames[1]), "AudioFrame(2, aac 300 bytes)");
        assert_eq!(format!("{:?}", frames[0]), "AudioFrame(1, opus 3 bytes)");
    }

    /// `OpenRdp.profile` round-trips, both values, and serializes as its name.
    /// `OpenRdp.keyboard` round-trips, none and each layout.
    #[tokio::test]
    async fn ipc_open_rdp_profile_roundtrip() {
        let (a, b) = pair();
        let keyboards = std::iter::once(None).chain(layout::KeyboardLayout::ALL.map(Some));
        for (profile, keyboard) in [GfxProfile::Text, GfxProfile::Video]
            .into_iter()
            .cycle()
            .zip(keyboards)
        {
            let open = ToAdapter::OpenRdp {
                target: RdpTarget {
                    host: "rdp.example".into(),
                    port: 3389,
                    user: "alice".into(),
                    domain: String::new(),
                    cert_sha256: [1; 32],
                },
                viewer_id: "v-1".into(),
                credentials: RdpCredentials::Vault(NamedSecret {
                    name: "rdp-password".into(),
                    value: Secret::new(b"pw".to_vec()),
                }),
                login: RdpLogin {
                    auth: RdpAuth::Ntlm,
                    logon: RdpLogon::Delegate,
                },
                width: 1024,
                height: 768,
                recording: None,
                clipboard: ClipboardPolicy::default(),
                agent: false,
                profile,
                keyboard,
                scale: keyboard.map(|_| 200),
                session_hosts: Vec::new(),
                audio: keyboard.is_none(),
                audio_aac: keyboard.is_some(),
                lean: keyboard.is_none(),
                reconnect: keyboard.is_some(),
                files: FilesPolicy::default(),
            };
            a.send(&open).await.unwrap();
            let got = b.recv::<ToAdapter>().await.unwrap();
            assert_eq!(got.as_ref(), Some(&open));
            assert!(
                matches!(got, Some(ToAdapter::OpenRdp { profile: p, keyboard: k, .. })
                    if p == profile && k == keyboard),
                "{profile:?} {keyboard:?}"
            );
        }
        assert_eq!(
            serde_json::to_string(&GfxProfile::Video).unwrap(),
            "\"video\""
        );
        assert_eq!(
            serde_json::to_string(&GfxProfile::Text).unwrap(),
            "\"text\""
        );
        assert_eq!(GfxProfile::default(), GfxProfile::Text);
        assert_eq!(GfxProfile::Video.name(), "video");
    }

    /// What is around an ink is sent with nothing around
    /// it, so a message can't nest them: an `around`'s own `around` isn't sent, and a million
    /// levels of them, which would overflow the stack as they were read, are read as one.
    #[test]
    fn an_inks_around_doesnt_nest_on_the_wire() {
        let ink = |around| frame::Ink {
            at: crate::picture::Rect {
                x: 0,
                y: 0,
                width: 8,
                height: 4,
            },
            block: (8, 4),
            blocks: vec![(0, 0, 9)],
            shapes: vec![11],
            around,
            laid: None,
        };
        let nested = ink(Some(Box::new(ink(Some(Box::new(ink(None)))))));
        let back: frame::Ink =
            postcard::from_bytes(&postcard::to_stdvec(&nested).unwrap()).unwrap();
        let mut shapeless = ink(None);
        shapeless.shapes.clear();
        assert_eq!(back, ink(Some(Box::new(shapeless))));
        // An `Ink` nested as its fields would be: `at`, `block`, no `blocks`, `around` some.
        let level = [0u8, 0, 0, 0, 0, 0, 0, 1];
        let deep: Vec<u8> = level.iter().copied().cycle().take(8 * 1_000_000).collect();
        if let Ok(i) = postcard::from_bytes::<frame::Ink>(&deep) {
            assert!(i.around.is_none_or(|a| a.around.is_none()));
        }
    }

    /// The RDP messages round-trip: `OpenRdp`, `Scancode`, `FramesDone`, `FromFrame::Done` and
    /// `FailCode::CertificateMismatch`. `RdpTarget`'s and `OpenRdp`'s `Debug` print the pin as
    /// hex and no password.
    #[tokio::test]
    async fn ipc_rdp_messages_roundtrip() {
        use crate::frame::FromFrame;

        let target = RdpTarget {
            host: "rdp.example".into(),
            port: 3389,
            user: "alice".into(),
            domain: "CORP".into(),
            cert_sha256: [0xAB; 32],
        };
        let open = ToAdapter::OpenRdp {
            target: target.clone(),
            viewer_id: "v-1".into(),
            credentials: RdpCredentials::Vault(NamedSecret {
                name: "rdp-password".into(),
                value: Secret::new(b"hunter2-rdp".to_vec()),
            }),
            login: RdpLogin {
                auth: RdpAuth::Kerberos(KerberosLogin {
                    realm: "CORP.EXAMPLE".into(),
                    kdc: "https://kdc.corp.example/KdcProxy".into(),
                    kdc_cert_sha256: Some([0xCD; 32]),
                    spn_host: "rdp.corp.example".into(),
                }),
                logon: RdpLogon::RestrictedAdmin,
            },
            width: 1920,
            height: 1080,
            recording: None,
            clipboard: ClipboardPolicy::from_mode("to-remote").unwrap(),
            agent: false,
            profile: GfxProfile::Text,
            keyboard: Some(layout::KeyboardLayout::De),
            scale: Some(150),
            session_hosts: Vec::new(),
            audio: true,
            audio_aac: true,
            lean: false,
            reconnect: false,
            files: FilesPolicy::default(),
        };
        let (a, b) = pair();
        let sent = [
            open.clone(),
            ToAdapter::Sync { locks: 6 },
            ToAdapter::Clipboard {
                text: "copied-secret é😀".into(),
            },
            ToAdapter::Scancode {
                code: 0x1E,
                down: true,
            },
            ToAdapter::Scancode {
                code: 0xE04B,
                down: false,
            },
            ToAdapter::FramesDone {
                frame: u64::MAX,
                queue_bytes: 0,
                render_ms: 0,
            },
            ToAdapter::DesktopResize {
                width: 1600,
                height: 900,
                scale: 150,
            },
            // A prompt target's open.
            ToAdapter::OpenRdp {
                target: target.clone(),
                viewer_id: "v-2".into(),
                credentials: RdpCredentials::Prompt { timeout_s: 60 },
                login: RdpLogin {
                    auth: RdpAuth::Ntlm,
                    logon: RdpLogon::Delegate,
                },
                width: 1024,
                height: 768,
                recording: None,
                clipboard: ClipboardPolicy::default(),
                agent: false,
                profile: GfxProfile::Text,
                keyboard: None,
                scale: None,
                session_hosts: Vec::new(),
                audio: false,
                audio_aac: false,
                lean: true,
                reconnect: false,
                files: FilesPolicy::default(),
            },
        ];
        for m in &sent {
            a.send(m).await.unwrap();
        }
        for m in &sent {
            assert_eq!(b.recv::<ToAdapter>().await.unwrap().as_ref(), Some(m));
        }
        let failed = FromAdapter::Failed {
            code: FailCode::CertificateMismatch,
            message: "the RDP server's certificate isn't its pin".into(),
        };
        b.send(&failed).await.unwrap();
        assert_eq!(a.recv::<FromAdapter>().await.unwrap(), Some(failed));
        // The account an rdp session logged in as.
        let login = FromAdapter::Login {
            account: "alice@CORP.EXAMPLE".into(),
        };
        b.send(&login).await.unwrap();
        assert_eq!(a.recv::<FromAdapter>().await.unwrap(), Some(login));
        // Where a Windows logon is.
        for complete in [false, true] {
            let logon = FromAdapter::Logon { complete };
            b.send(&logon).await.unwrap();
            assert_eq!(a.recv::<FromAdapter>().await.unwrap(), Some(logon));
            let desk = FromAdapter::Desk {
                logon: 3,
                keyboard: layout::KeyboardLayout::De,
            };
            b.send(&desk).await.unwrap();
            assert_eq!(a.recv::<FromAdapter>().await.unwrap(), Some(desk));
        }
        assert_eq!(
            FailCode::CertificateMismatch.as_str(),
            "certificate_mismatch"
        );
        let done = FromFrame::Done {
            frame: 42,
            width: 1024,
            height: 768,
            changed: vec![
                0b1000_0001,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
            ],
            refining: 3,
            blank: true,
        };
        a.send(&done).await.unwrap();
        assert_eq!(b.recv::<FromFrame>().await.unwrap(), Some(done.clone()));
        // The tiles' Debug gives the sets' lengths, never their contents.
        let shown = format!("{done:?}");
        assert!(
            shown.contains("changed: 24")
                && shown.contains("refining: 3")
                && shown.contains("blank: true"),
            "{shown}"
        );
        assert!(frame::changed_has(&[0b1000_0001], 0) && frame::changed_has(&[0b1000_0001], 7));
        assert!(!frame::changed_has(&[0b1000_0001], 1) && !frame::changed_has(&[], 0));
        assert_eq!(frame::grid(1024, 768), (16, 12));
        assert_eq!(frame::grid(1025, 1), (17, 1));
        let set = [0b1000_0001, 0, 0b0000_0100];
        assert_eq!(frame::changed_tiles(&set).collect::<Vec<_>>(), [0, 7, 18]);
        let rect = |x, y, width, height| crate::picture::Rect {
            x,
            y,
            width,
            height,
        };
        // 200 × 130: 4 × 3 tiles; clipped to the picture, empty when nothing is left.
        let of = |r| frame::tiles_of(r, 200, 130).collect::<Vec<_>>();
        assert_eq!(of(rect(63, 0, 2, 1)), [0, 1]);
        assert_eq!(of(rect(190, 120, 100, 100)), [6, 7, 10, 11]);
        assert_eq!(of(rect(64, 64, 64, 64)), [5]);
        assert!(of(rect(200, 0, 10, 10)).is_empty() && of(rect(0, 0, 0, 5)).is_empty());
        let tiles = FromFrame::Tiles(frame::TileHashes {
            id: 7,
            frame: 42,
            width: 1024,
            height: 768,
            hashes: vec![0xdead_beef_dead_beef; 192],
            inks: vec![frame::Ink {
                at: rect(0, 0, 16, 4),
                block: (8, 4),
                blocks: vec![(0, 0, 0xfeed_f00d_feed_f00d), (8, 0, 1)],
                shapes: vec![0x5a5e_5a5e_5a5e_5a5e, 4],
                around: Some(Box::new(frame::Ink {
                    at: rect(0, 0, 64, 20),
                    block: (8, 4),
                    blocks: vec![(0, 16, 0xfeed_beef_feed_beef), (24, 0, 2), (40, 0, 3)],
                    shapes: Vec::new(),
                    around: None,
                    laid: Some(frame::Laid {
                        top: 0,
                        bottom: 24,
                        hole: rect(0, 4, 16, 4),
                        bits: vec![0b1011, 1 << 63],
                        marks: vec![0x0f0f_0f0f, 0, 1],
                    }),
                })),
                laid: None,
            }],
            around: None,
            places: vec![vec![(0, -13), (0, 0)], Vec::new()],
        });
        a.send(&tiles).await.unwrap();
        assert_eq!(b.recv::<FromFrame>().await.unwrap(), Some(tiles.clone()));
        let shown = format!("{tiles:?}");
        assert!(
            shown.contains("hashes: 192")
                && shown.contains("blocks: 2")
                && shown.contains("blocks: 3")
                && shown.contains("shapes: 2")
                && shown.contains("set: 4")
                && !shown.contains("deadbeef")
                && !shown.contains("feedf00d")
                && !shown.contains("feedbeef"),
            "{shown}"
        );
        // A layout kept (as JSON, in a desktop's blanks) before there were marks reads with none.
        let kept: frame::Laid = serde_json::from_str(
            r#"{"top":0,"bottom":24,"hole":{"x":0,"y":4,"width":16,"height":4},"bits":[11]}"#,
        )
        .unwrap();
        assert!(kept.marks.is_empty() && kept.bits == [11]);
        for typing in [
            None,
            Some(frame::Typing::Before(rect(10, 20, 30, 14))),
            Some(frame::Typing::Drew(rect(10, 20, 30, 14))),
        ] {
            let tiles = frame::ToFrame::Tiles {
                id: 7,
                typing,
                find: Vec::new(),
            };
            b.send(&tiles).await.unwrap();
            assert_eq!(a.recv::<frame::ToFrame>().await.unwrap(), Some(tiles));
        }
        // A still, at the largest JPEG, and none before a picture. Its Debug gives the
        // JPEG's size, never its bytes.
        b.send(&frame::ToFrame::Still { id: 8 }).await.unwrap();
        assert_eq!(
            a.recv::<frame::ToFrame>().await.unwrap(),
            Some(frame::ToFrame::Still { id: 8 })
        );
        for jpeg in [Some(vec![0xAB; frame::MAX_STILL_BYTES]), None] {
            let still = FromFrame::Still(frame::Still {
                id: 8,
                frame: 42,
                surface: (2560, 1440),
                width: 1280,
                height: 720,
                jpeg,
            });
            // Sent and taken at once: the largest JPEG is more than the socket buffers.
            let (sent, got) = tokio::join!(a.send(&still), b.recv::<FromFrame>());
            sent.unwrap();
            assert_eq!(got.unwrap(), Some(still.clone()));
            let shown = format!("{still:?}");
            assert!(
                shown.contains("jpeg_len") && !shown.contains("171,"),
                "{shown}"
            );
        }

        let shown = format!("{target:?}");
        assert!(shown.contains(&"ab".repeat(32)), "{shown}");
        let shown = format!("{open:?}");
        assert!(shown.contains(&"ab".repeat(32)), "{shown}");
        assert!(
            shown.contains("rdp-password") && shown.contains("value_len: 11"),
            "{shown}"
        );
        assert!(!shown.contains("hunter2"), "{shown}");
        // The KDC proxy's pin as hex, and the credentials redacted.
        assert!(shown.contains(&"cd".repeat(32)), "{shown}");
        assert!(shown.contains("RestrictedAdmin"), "{shown}");

        // A clipboard text's Debug has its length and nothing of the text, both ways;
        // the policy's four names round-trip.
        let to = ToAdapter::Clipboard {
            text: "copied-secret".into(),
        };
        let from = FromAdapter::Clipboard {
            text: "copied-secret".into(),
        };
        b.send(&from).await.unwrap();
        assert_eq!(a.recv::<FromAdapter>().await.unwrap(), Some(from.clone()));
        for shown in [format!("{to:?}"), format!("{from:?}")] {
            assert!(shown.contains("13 bytes"), "{shown}");
            assert!(!shown.contains("copied"), "{shown}");
        }
        for mode in ClipboardPolicy::MODES {
            let policy = ClipboardPolicy::from_mode(mode).unwrap();
            assert_eq!(policy.mode(), mode);
            assert_eq!(policy.max_bytes, MAX_CLIPBOARD_TEXT);
            assert_eq!(policy.any(), mode != "off");
        }
        assert_eq!(ClipboardPolicy::from_mode("sideways"), None);
        assert_eq!(ClipboardPolicy::default().mode(), "both");
    }

    /// Every message of the `Frame`, `Encode` and `Picture` channels, and the control channel's
    /// new fields, round-trip: `Geometry` with its memfd, and `Spawned` with its four fds.
    #[tokio::test]
    async fn ipc_display_process_messages_roundtrip() {
        use crate::control::{
            DisplayPids, FromSupervisor, ProcessKind, SessionClass, ToSupervisor,
        };
        use crate::encode::{FromEncode, Level, MAX_ACCESS_UNIT, Rung, ToEncode};
        use crate::frame::{FromFrame, ToFrame};
        use crate::picture::{EncodeToFrame, FrameToEncode, MAX_DAMAGE_RECTS, Rect};
        use std::os::fd::AsFd;

        let (a, b) = pair();
        // The edge ⇄ salsa frame channel, with a batch as large as the adapter's.
        let batch: Vec<Vec<u8>> = (0..16)
            .map(|i| vec![i as u8; MAX_DISPLAY_BATCH / 16])
            .collect();
        let sent = [
            ToFrame::Display(batch),
            ToFrame::Display(vec![vec![6, 1, 1, 1]]),
            ToFrame::Query { id: u64::MAX },
            ToFrame::Shutdown,
        ];
        // A batch is larger than the socket's buffer: the reader runs beside the writer.
        let sender = {
            let sent = sent.clone();
            tokio::spawn(async move {
                for m in &sent {
                    a.send(m).await.unwrap();
                }
                a
            })
        };
        for m in sent {
            assert_eq!(b.recv::<ToFrame>().await.unwrap(), Some(m));
        }
        let a = sender.await.unwrap();
        let reply = FromFrame::Reply {
            id: 3,
            json: r#"{"pid":1}"#.into(),
        };
        b.send(&reply).await.unwrap();
        assert_eq!(a.recv::<FromFrame>().await.unwrap(), Some(reply));
        // Its Debug shows sizes, not pixels.
        let shown = format!("{:?}", ToFrame::Display(vec![vec![0xAB; 5]]));
        assert!(shown.contains("bytes: 5"), "{shown}");

        // The edge ⇄ salsa encode channel, with the largest access unit.
        for m in [
            ToEncode::Start {
                rung: Rung::Native,
                level: Level::Full,
            },
            ToEncode::Start {
                rung: Rung::Watch,
                level: Level::HalfRate,
            },
            ToEncode::Stop { rung: Rung::Watch },
            ToEncode::Keyframe { rung: Rung::Watch },
            ToEncode::Hold {
                rung: Rung::Native,
                held: true,
            },
            ToEncode::Hold {
                rung: Rung::Watch,
                held: false,
            },
            ToEncode::Query { id: 9 },
            ToEncode::Shutdown,
            ToEncode::Input,
            ToEncode::Pressed { on: true },
            ToEncode::Rate {
                rung: Rung::Native,
                bps: 1_500_000,
            },
            ToEncode::Pace {
                rung: Rung::Native,
                interval_ms: 41,
            },
        ] {
            a.send(&m).await.unwrap();
            assert_eq!(b.recv::<ToEncode>().await.unwrap(), Some(m));
        }
        let sent = [
            FromEncode::Config {
                rung: Rung::Native,
                codec: "avc1.42c028".into(),
                width: 4096,
                height: 2160,
                picture_width: 2048,
                picture_height: 1080,
                color: encode::VideoColor::Bt601Limited,
            },
            FromEncode::Frame {
                rung: Rung::Native,
                frame: 1,
                source: 7,
                key: true,
                layer: 0,
                refine: false,
                data: vec![0x65; MAX_ACCESS_UNIT],
                droppable: false,
                coded: None,
            },
            FromEncode::Frame {
                rung: Rung::Watch,
                frame: u64::MAX,
                source: u64::MAX,
                key: false,
                layer: 2,
                refine: true,
                data: vec![1],
                droppable: false,
                coded: None,
            },
            FromEncode::Reply {
                id: 9,
                json: "{}".into(),
            },
        ];
        let sender = {
            let sent = sent.clone();
            tokio::spawn(async move {
                for m in &sent {
                    b.send(m).await.unwrap();
                }
                b
            })
        };
        for m in sent {
            assert_eq!(a.recv::<FromEncode>().await.unwrap(), Some(m));
        }
        let b = sender.await.unwrap();
        let shown = format!(
            "{:?}",
            FromEncode::Frame {
                rung: Rung::Watch,
                frame: 1,
                source: 1,
                key: true,
                layer: 0,
                refine: false,
                data: vec![0; 3],
                droppable: false,
                coded: None,
            }
        );
        assert!(shown.contains("data_len: 3"), "{shown}");
        assert!(shown.contains("layer: 0"), "{shown}");

        // The salsa frame ⇄ salsa encode channel: Geometry carries the memfd.
        let (r, w) = nix::unistd::pipe().unwrap();
        let geometry = FrameToEncode::Geometry {
            width: 8192,
            height: 1,
        };
        a.send_fds(&geometry, &[w.as_fd()]).await.unwrap();
        drop(w);
        let (got, fds) = b.recv_fds::<FrameToEncode>().await.unwrap().unwrap();
        assert_eq!(got, geometry);
        assert_eq!(fds.len(), 1);
        pipe_works(&fds[0], &r, b"memfd");
        assert!(matches!(a.send(&geometry).await, Err(IpcError::Fds(_))));
        let damage: Vec<Rect> = (0..MAX_DAMAGE_RECTS as u16)
            .map(|i| Rect {
                x: i,
                y: 2 * i,
                width: 1,
                height: u16::MAX,
            })
            .collect();
        let picture = FrameToEncode::Picture { source: 42, damage };
        a.send(&picture).await.unwrap();
        assert_eq!(b.recv::<FrameToEncode>().await.unwrap(), Some(picture));
        b.send(&EncodeToFrame::Taken { source: 42 }).await.unwrap();
        assert_eq!(
            a.recv::<EncodeToFrame>().await.unwrap(),
            Some(EncodeToFrame::Taken { source: 42 })
        );

        // The control channel: the full class, Spawned's four fds, and each exit's kind.
        let spawn = ToSupervisor::Spawn {
            session: "s-0123456789abcdef01234567".into(),
            target: "dev-vnc".into(),
            owner: String::new(),
            recording: false,
            class: SessionClass::Full,
            gpu: true,
        };
        a.send(&spawn).await.unwrap();
        assert_eq!(b.recv::<ToSupervisor>().await.unwrap(), Some(spawn));
        let pipes: Vec<_> = (0..4).map(|_| nix::unistd::pipe().unwrap()).collect();
        let spawned = FromSupervisor::Spawned {
            session: "s-0123456789abcdef01234567".into(),
            pid: 7,
            display: Some(DisplayPids {
                frame: 8,
                encode: 9,
                encoder: control::Encoder::Process,
            }),
        };
        let ends: Vec<_> = pipes.iter().map(|(_, w)| w.as_fd()).collect();
        a.send_fds(&spawned, &ends).await.unwrap();
        let (got, fds) = b.recv_fds::<FromSupervisor>().await.unwrap().unwrap();
        assert_eq!(got, spawned);
        assert_eq!(fds.len(), 4);
        for (i, ((r, _), fd)) in pipes.iter().zip(&fds).enumerate() {
            pipe_works(fd, r, format!("fd {i}").as_bytes());
        }
        assert!(matches!(
            a.send_fds(&spawned, &ends[..2]).await,
            Err(IpcError::Fds(_))
        ));
        for process in [
            ProcessKind::Adapter,
            ProcessKind::Frame,
            ProcessKind::Encode,
            ProcessKind::Broker,
        ] {
            let exited = FromSupervisor::Exited {
                session: "s-0123456789abcdef01234567".into(),
                code: Some(1),
                signal: None,
                process,
            };
            a.send(&exited).await.unwrap();
            assert_eq!(b.recv::<FromSupervisor>().await.unwrap(), Some(exited));
        }
        assert_eq!(
            [
                ProcessKind::Adapter,
                ProcessKind::Frame,
                ProcessKind::Encode
            ]
            .map(ProcessKind::name),
            ["adapter", "frame", "encode"]
        );
        assert_eq!(SessionClass::Full.name(), "full");

        // Rects: union and bounds.
        let r1 = Rect {
            x: 10,
            y: 20,
            width: 5,
            height: 5,
        };
        let r2 = Rect {
            x: 0,
            y: 30,
            width: 2,
            height: 1,
        };
        assert_eq!(
            r1.union(r2),
            Rect {
                x: 0,
                y: 20,
                width: 15,
                height: 11
            }
        );
        assert!(r1.within(15, 25));
        assert!(!r1.within(14, 25));
        assert!(!Rect { width: 0, ..r1 }.within(100, 100));
    }

    #[test]
    fn secret_has_no_debug() {
        // A compile-time assertion: if `Secret` implemented `Debug`, `T::some_item` would be
        // ambiguous between the two impls, and this wouldn't compile.
        trait AmbiguousIfDebug<A> {
            fn some_item() {}
        }
        impl<T: ?Sized> AmbiguousIfDebug<()> for T {}
        struct IsDebug;
        impl<T: ?Sized + std::fmt::Debug> AmbiguousIfDebug<IsDebug> for T {}
        let _ = <Secret as AmbiguousIfDebug<_>>::some_item;

        fn zeroizes_on_drop<T: zeroize::ZeroizeOnDrop>() {}
        zeroizes_on_drop::<Secret>();

        let secret = || NamedSecret {
            name: "dev-sudo".into(),
            value: Secret::new(b"xyzzy-hunter2".to_vec()),
        };
        let open = ToAdapter::OpenExec {
            target: SshTarget {
                host: "h".into(),
                port: 22,
                user: "u".into(),
                host_trust: HostTrust::Ca("ssh-ed25519 AAAA".into()),
            },
            job_ttl_s: 1,
            max_sessions: 2,
            sudo_path: "/usr/bin/sudo".into(),
            secrets: vec![secret(), secret()],
            password: Some(secret()),
            recording: None,
            websocket: Some(WebSocketTransport {
                url: "wss://h/".into(),
                headers: vec![WsHeader {
                    name: "dev-sudo".into(),
                    value: Secret::new(b"xyzzy-hunter2".to_vec()),
                }],
                cert_sha256: None,
            }),
        };
        let sudo = SudoJob {
            secret: Some(secret()),
        };
        let answer = ToAdapter::AuthAnswer {
            round: 1,
            answers: Answers(vec![Secret::new(b"xyzzy-hunter2".to_vec())]),
        };
        for debug in [
            format!("{:?}", secret()),
            format!("{open:?}"),
            format!("{open:#?}"),
            format!("{sudo:?}"),
        ] {
            assert!(debug.contains("dev-sudo"), "{debug}");
            for needle in ["xyzzy", "hunter2", "120, 121"] {
                assert!(!debug.contains(needle), "{debug}");
            }
        }
        for debug in [format!("{answer:?}"), format!("{answer:#?}")] {
            assert!(debug.contains("1 answers"), "{debug}");
            for needle in ["xyzzy", "hunter2", "120, 121"] {
                assert!(!debug.contains(needle), "{debug}");
            }
        }
    }
}
