//! Control-channel (channel 0) messages.

use crate::DecodeError;
use crate::files::{self, FilesMessage};
use crate::message::{self, MessageWriter, put, read_message, required};
use crate::terminal::{Theme, cell_px_value, theme_value};
use crate::video::VideoCodecs;
use zeroize::Zeroizing;

/// Control message type numbers.
pub mod msg_type {
    pub const HELLO: u64 = 1;
    pub const WELCOME: u64 = 2;
    pub const PING: u64 = 3;
    pub const PONG: u64 = 4;
    pub const ERROR: u64 = 5;
    pub const OPEN: u64 = 6;
    pub const OPENED: u64 = 7;
    pub const CLOSE: u64 = 8;
    pub const CLOSED: u64 = 9;
    pub const JOIN: u64 = 10;
    pub const JOINED: u64 = 11;
    pub const RESUME: u64 = 12;
    pub const RESUMED: u64 = 13;
    pub const CHALLENGE: u64 = 14;
    pub const PROOF: u64 = 15;
    pub const AUTH_PROMPT: u64 = 16;
    pub const AUTH_ANSWER: u64 = 17;
    pub const LEASE: u64 = 18;
    pub const WATCHERS: u64 = 19;
    pub const MARKS: u64 = 20;
}

/// The largest `Open.cols` and `Open.rows`. Both are at least 1.
pub const MAX_TERMINAL_SIZE: u16 = 1000;

/// The longest `Hello.user_agent`, in bytes.
pub const MAX_USER_AGENT: usize = 256;

/// The longest `Hello.ticket`, in bytes.
pub const MAX_TICKET: usize = 4096;

/// The most prompts in an `AuthPrompt`, and answers in an `AuthAnswer`.
pub const MAX_AUTH_PROMPTS: usize = 8;
/// The longest prompt, in bytes.
pub const MAX_PROMPT_BYTES: usize = 1024;
/// The longest answer, in bytes.
pub const MAX_ANSWER_BYTES: usize = 1024;
/// The longest `AuthPrompt.name`, in bytes.
pub const MAX_AUTH_NAME_BYTES: usize = 256;
/// The longest `AuthPrompt.instruction`, in bytes.
pub const MAX_AUTH_INSTRUCTION_BYTES: usize = 4096;

/// The kind of client, from `Hello.client_mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientMode {
    Desktop,
    Basic,
    Lite,
}

impl ClientMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Basic => "basic",
            Self::Lite => "lite",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "desktop" => Some(Self::Desktop),
            "basic" => Some(Self::Basic),
            "lite" => Some(Self::Lite),
            _ => None,
        }
    }
}

/// The client's first message. Tags 8–15 are reserved for later capability reports.
#[derive(Clone, PartialEq, Eq)]
pub struct Hello {
    /// Tag 1, required and non-empty: the SWP versions the client speaks.
    pub versions: Vec<u64>,
    /// Tag 2, required.
    pub client_mode: ClientMode,
    /// Tag 3, optional, at most [`MAX_USER_AGENT`] bytes.
    pub user_agent: Option<String>,
    /// Tag 4, optional at decode, at most [`MAX_TICKET`] bytes: the ticket that authorizes the
    /// connection. The server refuses a `Hello` without one.
    pub ticket: Option<String>,
    /// Tag 5, a bool, optional, false when absent: the client answers each `VideoFrame` of a V
    /// attachment with its `VideoReceived`, so the
    /// server's rate control may wait for them from the attachment's first access unit.
    pub video_received: bool,
    /// Tag 6, a bool, optional, false when absent: the client draws a `VideoFrame`'s `coded`
    /// parts alone and takes `Exact` (README §6c), so the server may send a still screen's
    /// pixels as they are over the video.
    pub exact: bool,
    /// Tag 7, a bool, optional, false when absent: the client takes `Screen` (README §6c), so
    /// the server may send a desktop's first picture as it is, ahead of its stream's key frame.
    pub screen: bool,
    /// Tag 8, a bool, optional, false when absent: the client unpacks a `Packed` that carries
    /// several display messages (its `count`), from a stream whose window is up to 2 MiB
    /// (README §6b). The server may then pack a batch's payloads together for an attachment
    /// that asked for `pack`.
    pub packed_many: bool,
    /// Tag 9, a bool, optional, false when absent: the client draws an `Exact` whose `zstd` is
    /// set (README §6c), so the server may send it a part of the picture as one zstd frame of
    /// its pixels. It says nothing without `exact`.
    pub exact_zstd: bool,
}

/// Never prints the ticket.
impl std::fmt::Debug for Hello {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hello")
            .field("versions", &self.versions)
            .field("client_mode", &self.client_mode)
            .field("user_agent", &self.user_agent)
            .field("ticket", &self.ticket.as_ref().map(|_| "…"))
            .field("video_received", &self.video_received)
            .field("exact", &self.exact)
            .field("screen", &self.screen)
            .field("exact_zstd", &self.exact_zstd)
            .field("packed_many", &self.packed_many)
            .finish()
    }
}

/// Server → client, after a `Hello` whose ticket passed: 32 random bytes for the client to sign.
#[derive(Clone, PartialEq, Eq)]
pub struct Challenge {
    /// Tag 1, required, exactly 32 bytes.
    pub nonce: [u8; 32],
}

/// Client → server, the answer to `Challenge`: an ECDSA P-256 signature, r ‖ s, over the PoP
/// input.
#[derive(Clone, PartialEq, Eq)]
pub struct Proof {
    /// Tag 1, required, exactly 64 bytes.
    pub signature: [u8; 64],
}

/// Never prints the nonce.
impl std::fmt::Debug for Challenge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Challenge")
    }
}

/// Never prints the signature.
impl std::fmt::Debug for Proof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Proof")
    }
}

/// Server → client: a round of the target's keyboard-interactive prompts, for the session's
/// opener, before `Opened`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthPrompt {
    /// Tag 1, required, at least 1: the session's relayed rounds, counted from 1.
    pub round: u64,
    /// Tag 2, required: 1–[`MAX_AUTH_PROMPTS`] prompts, each at most [`MAX_PROMPT_BYTES`].
    pub prompts: Vec<String>,
    /// Tag 3, required, one per prompt (*uints* of 0 or 1): whether the answer may be shown as it
    /// is typed.
    pub echo: Vec<bool>,
    /// Tag 4, optional, at most [`MAX_AUTH_NAME_BYTES`]; the server omits an empty one.
    pub name: Option<String>,
    /// Tag 5, optional, at most [`MAX_AUTH_INSTRUCTION_BYTES`]; the server omits an empty one.
    pub instruction: Option<String>,
}

/// Client → server: the answers to the last `AuthPrompt`, in order, one per prompt.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthAnswer {
    /// Tag 1, required, at least 1.
    pub round: u64,
    /// Tag 2, required: 1–[`MAX_AUTH_PROMPTS`] answers, each at most [`MAX_ANSWER_BYTES`].
    /// Zeroized on drop.
    pub answers: Zeroizing<Vec<String>>,
}

/// Never prints the answers, only how many there are.
impl std::fmt::Debug for AuthAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthAnswer")
            .field("round", &self.round)
            .field("answers", &self.answers.len())
            .finish()
    }
}

/// The server's reply to `Hello`. Every field is required.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Welcome {
    /// Tag 1: the negotiated version.
    pub version: u64,
    /// Tag 2.
    pub connection_id: String,
    /// Tag 3: the server's software version.
    pub server_version: String,
    /// Tag 4: the interval at which the server sends `Ping`.
    pub heartbeat_ms: u64,
}

/// Opens a session on a target.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Open {
    /// Tag 1, required: the target's name.
    pub target: String,
    /// Tag 2, optional at decode: 1–[`MAX_TERMINAL_SIZE`]. The server needs it and
    /// `rows` for a terminal target; a desktop target ignores both.
    pub cols: Option<u16>,
    /// Tag 3, optional at decode: 1–[`MAX_TERMINAL_SIZE`].
    pub rows: Option<u16>,
    /// Tag 4, optional: the browser's theme, as `Appearance.theme`. The server uses
    /// [`DEFAULT_THEME`](crate::terminal::DEFAULT_THEME) without one.
    pub theme: Option<Theme>,
    /// Tag 5, optional: the cell size in device pixels, as `Appearance.cell_px`. The server uses
    /// [`DEFAULT_CELL_PX`](crate::terminal::DEFAULT_CELL_PX) without one.
    pub cell_px: Option<[u16; 2]>,
    /// Tag 6, optional: how a desktop session's picture reaches this viewer. Without
    /// it, [`Egress::V`]. A terminal session ignores it.
    pub egress: Option<Egress>,
    /// Tag 7, optional: the desktop the client asks for, `[width, height]`: the width
    /// [`MIN_DESKTOP_SIDE`]–[`MAX_DESKTOP_SIDE`] and even, the height in the same range. An rdp
    /// target asks its server for it; terminal and vnc targets ignore it.
    pub size: Option<[u16; 2]>,
    /// Tag 8, optional: the keyboard layout an rdp target connects with, one of
    /// [`KEYBOARD_LAYOUTS`]; any other value is `invalid_value`. Without it the target connects
    /// with US. Terminal and vnc targets ignore it.
    pub keyboard: Option<String>,
    /// Tag 9, optional: the audio this viewer plays, `opus`, or `aac` for AAC-LC as well
    /// as Opus; any other value is `invalid_value`. An rdp session's attachment with it gets the
    /// session's sound on channel 7; terminal and vnc sessions ignore it.
    pub audio: Option<AudioCodec>,
    /// Tag 10, optional: the desktop scale factor in percent,
    /// [`MIN_DESKTOP_SCALE`]–[`MAX_DESKTOP_SCALE`], for an rdp desktop opened at `size`, which is
    /// then in device pixels. Terminal and vnc targets ignore it.
    pub scale: Option<u16>,
    /// Tag 11, optional: how this viewer takes the display stream's codec payloads packed,
    /// `zstd` alone; any other value is `invalid_value`. With it, a desktop session's channel 16
    /// may carry `Packed` messages (§6b). Terminal sessions ignore it.
    pub pack: Option<Pack>,
    /// Tag 12, optional: the codecs this viewer decodes the gateway's video with
    /// ([`VideoCodecs`]: `av1`, `vp9`, `h264`, in that order, none twice; any other value is
    /// `invalid_value`). A desktop session's V is one of them, and a viewer that decodes none
    /// the server makes is served rects (or, on an rdp desktop, refused). Without the field,
    /// `h264` alone. Terminal sessions ignore it.
    pub video: Option<VideoCodecs>,
}

/// How a viewer takes channel 16's codec payloads packed (`Open.pack`, `Join.pack` and
/// `Resume.pack`): the display stream's `Packed` messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pack {
    /// One zstd stream for the attachment, flushed at each `Packed` message.
    Zstd,
}

impl Pack {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Zstd => "zstd",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "zstd" => Some(Self::Zstd),
            _ => None,
        }
    }
}

/// The audio a viewer plays (`Open.audio`, `Join.audio` and `Resume.audio`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioCodec {
    /// Opus, 20 ms frames at 48 kHz, two channels (channel 7's `OpusFrame`).
    Opus,
    /// AAC-LC passed through from the host (channel 7's `AacFrame`), and Opus too: the session
    /// sends this viewer either.
    Aac,
}

impl AudioCodec {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Opus => "opus",
            Self::Aac => "aac",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "opus" => Some(Self::Opus),
            "aac" => Some(Self::Aac),
            _ => None,
        }
    }
}

/// `Open.keyboard`'s ids, in the page's order: US, UK, German, French, Spanish,
/// Italian, Swedish and Japanese (JIS). `salsa_ipc::layout::KeyboardLayout` holds each one's
/// Windows values; the edge tests that the two lists agree.
pub const KEYBOARD_LAYOUTS: [&str; 8] = ["us", "gb", "de", "fr", "es", "it", "se", "jp"];

/// `Open.size`'s smallest side.
pub const MIN_DESKTOP_SIDE: u16 = 200;

/// `Open.size`'s largest side.
pub const MAX_DESKTOP_SIDE: u16 = 8192;

/// `Open.scale`'s and `Resize.scale`'s smallest value: RDP's `DesktopScaleFactor`, in
/// percent.
pub const MIN_DESKTOP_SCALE: u16 = 100;

/// `Open.scale`'s and `Resize.scale`'s largest value.
pub const MAX_DESKTOP_SCALE: u16 = 500;

/// How a desktop session's picture reaches a viewer (`Open.egress`, `Join.egress` and
/// `Resume.egress`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Egress {
    /// The gateway's video stream, on channel 17 (`video/0`). The default.
    #[default]
    V,
    /// The lossless display stream, on channel 16 (`display/0`).
    Rects,
    /// The target's own display stream, decoded by the client, on channel 16: an
    /// `Open` of an rdp target only.
    Passthrough,
    /// JPEG stills on channel 17, at most two a second: a `Join` or `Resume` only.
    Stills,
}

impl Egress {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::V => "v",
            Self::Rects => "rects",
            Self::Passthrough => "passthrough",
            Self::Stills => "stills",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "v" => Some(Self::V),
            "rects" => Some(Self::Rects),
            "passthrough" => Some(Self::Passthrough),
            "stills" => Some(Self::Stills),
            _ => None,
        }
    }
}

/// Why a session ended, from `Closed.reason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    /// The shell exited.
    Exit,
    /// The client sent `Close`.
    ClientClosed,
    /// The session's adapter process died.
    AdapterFailed,
    /// The target ended the session without an exit status.
    TargetClosed,
    /// An RDP host ended the session because its account signed in from somewhere else: Windows
    /// gives an account one desktop at a time.
    SignedInElsewhere,
    /// The session's recording fell too far behind under `recording: fail_closed`.
    RecordingFailed,
    /// A desktop session's `salsa frame` or `salsa encode` died or broke.
    DisplayFailed,
    /// A `lean` session's primary lost its picture (`Lost`).
    DisplayLost,
    /// The server ended the session: the person's access was revoked (an admin turned
    /// their account off).
    Revoked,
    /// The server ended the session: its opener may no longer use its target (a role was taken
    /// from the person or from the target).
    AccessRevoked,
    /// The server ended the session: an admin removed its target.
    TargetRemoved,
    /// Live sessions and the audit log: an admin ended the session from the live sessions' list.
    EndedByAdmin,
    /// The outage model: the server couldn't read its store's kill log for too long (`locking:
    /// fail_closed` at twice the staleness allowed, or the authorization lease ran out).
    StoreLost,
    /// The node that held the session is gone, and the node this connection came
    /// through says so.
    NodeLost,
    Error,
}

impl CloseReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exit => "exit",
            Self::ClientClosed => "client_closed",
            Self::AdapterFailed => "adapter_failed",
            Self::TargetClosed => "target_closed",
            Self::SignedInElsewhere => "signed_in_elsewhere",
            Self::RecordingFailed => "recording_failed",
            Self::DisplayFailed => "display_failed",
            Self::DisplayLost => "display_lost",
            Self::Revoked => "revoked",
            Self::AccessRevoked => "access_revoked",
            Self::TargetRemoved => "target_removed",
            Self::EndedByAdmin => "ended_by_admin",
            Self::StoreLost => "store_lost",
            Self::NodeLost => "node_lost",
            Self::Error => "error",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "exit" => Some(Self::Exit),
            "client_closed" => Some(Self::ClientClosed),
            "adapter_failed" => Some(Self::AdapterFailed),
            "target_closed" => Some(Self::TargetClosed),
            "signed_in_elsewhere" => Some(Self::SignedInElsewhere),
            "recording_failed" => Some(Self::RecordingFailed),
            "display_failed" => Some(Self::DisplayFailed),
            "display_lost" => Some(Self::DisplayLost),
            "revoked" => Some(Self::Revoked),
            "access_revoked" => Some(Self::AccessRevoked),
            "target_removed" => Some(Self::TargetRemoved),
            "ended_by_admin" => Some(Self::EndedByAdmin),
            "store_lost" => Some(Self::StoreLost),
            "node_lost" => Some(Self::NodeLost),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

/// A viewer's role in a session: the viewer that opened it controls it, and joiners watch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Controller,
    Viewer,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Controller => "controller",
            Self::Viewer => "viewer",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "controller" => Some(Self::Controller),
            "viewer" => Some(Self::Viewer),
            _ => None,
        }
    }
}

/// Who acts on an agent's session: the agent, no one (paused), or a person holding
/// the input lease.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseState {
    Agent,
    Paused,
    Person,
}

impl LeaseState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Paused => "paused",
            Self::Person => "person",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "agent" => Some(Self::Agent),
            "paused" => Some(Self::Paused),
            "person" => Some(Self::Person),
            _ => None,
        }
    }
}

/// The kind of an agent's open request for a person: `Lease.request`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKind {
    Captcha,
    TwoFa,
    Login,
    Approval,
    Other,
}

impl RequestKind {
    pub const ALL: [Self; 5] = [
        Self::Captcha,
        Self::TwoFa,
        Self::Login,
        Self::Approval,
        Self::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Captcha => "captcha",
            Self::TwoFa => "2fa",
            Self::Login => "login",
            Self::Approval => "approval",
            Self::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// `Lease.reason`'s most bytes.
pub const MAX_REQUEST_REASON_BYTES: usize = 500;

/// The session has ended; its channel is closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closed {
    /// Tag 1, required.
    pub reason: CloseReason,
    /// Tag 2, optional: the shell's exit status.
    pub exit_status: Option<u64>,
    /// Tag 3, optional: the signal that ended the shell, such as `"KILL"`.
    pub exit_signal: Option<String>,
}

/// `Watchers.numbers`' most entries.
pub const MAX_WATCHERS_LISTED: usize = 64;
/// A `Watchers.names` entry's most bytes.
pub const MAX_WATCHER_NAME_BYTES: usize = 256;

/// Who is attached to the session, sent to every attached participant when the list
/// changes and it has (or had just before) two or more entries. Every field is required.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watchers {
    /// Tag 1, at least 1: the attached participants, listed or not.
    pub count: u64,
    /// Tag 2: the listed participants' numbers, 1–[`MAX_WATCHERS_LISTED`] of them, each at least
    /// 1, strictly increasing, at most `count` of them.
    pub numbers: Vec<u64>,
    /// Tag 3: their names, as many as `numbers`, each 1–[`MAX_WATCHER_NAME_BYTES`] bytes.
    pub names: Vec<String>,
    /// Tag 4: their roles, as many as `numbers`.
    pub roles: Vec<Role>,
    /// Tag 5: the receiving participant's number, one of `numbers`.
    pub you: u64,
}

impl Watchers {
    /// Whether the cross-field rules hold (each field's own were checked as it was read).
    pub fn valid(&self) -> bool {
        let n = self.numbers.len();
        self.count >= 1
            && (1..=MAX_WATCHERS_LISTED).contains(&n)
            && self.numbers.first().is_some_and(|&first| first >= 1)
            && self.numbers.windows(2).all(|w| w[0] < w[1])
            && n as u64 <= self.count
            && self.names.len() == n
            && self
                .names
                .iter()
                .all(|name| (1..=MAX_WATCHER_NAME_BYTES).contains(&name.len()))
            && self.roles.len() == n
            && self.numbers.contains(&self.you)
    }
}

/// `Marks`' most marks.
pub const MAX_MARKS: usize = 16;
/// A mark's label's most bytes: 64 characters of up to 4 bytes each.
pub const MAX_MARK_LABEL_BYTES: usize = 256;
/// A note's text's most bytes: 280 characters of up to 4 bytes each.
pub const MAX_MARK_TEXT_BYTES: usize = 1120;

/// What a mark draws: `Marks.kinds`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKind {
    /// A pointer at its rect's top left; the rect has no size.
    Point,
    Box,
    Circle,
    /// Text beside its rect's top left; the rect has no size.
    Note,
}

impl MarkKind {
    pub const ALL: [Self; 4] = [Self::Point, Self::Box, Self::Circle, Self::Note];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Point => "point",
            Self::Box => "box",
            Self::Circle => "circle",
            Self::Note => "note",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// Whether its rect has a size: a box's and a circle's; a point's and a note's are a point.
    pub fn sized(self) -> bool {
        matches!(self, Self::Box | Self::Circle)
    }
}

/// Server → client: every mark an agent draws over a watched desktop
/// now, sent at a watcher's attachment when there are any and at each change; none clears them.
/// Every field is required, and the lists are as long as `ids`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marks {
    /// Tag 1: the screen the rects are on, `[width, height]`, each 1–8192: a view draws them at
    /// their place on it, whatever size it shows the desktop at.
    pub screen: (u16, u16),
    /// Tag 2: the marks' ids, 0–[`MAX_MARKS`] of them, each at least 1, strictly increasing: a
    /// mark a person dismissed on their view stays dismissed while its id is sent.
    pub ids: Vec<u64>,
    /// Tag 3: their kinds.
    pub kinds: Vec<MarkKind>,
    /// Tag 4: their rects, four numbers each (x, y, width, height), within the screen: a box's and
    /// a circle's of at least 1 × 1, a point's and a note's 0 × 0.
    pub rects: Vec<u64>,
    /// Tag 5: their labels, empty for none, at most [`MAX_MARK_LABEL_BYTES`].
    pub labels: Vec<String>,
    /// Tag 6: a note's text, 1–[`MAX_MARK_TEXT_BYTES`]; empty for any other kind.
    pub texts: Vec<String>,
}

impl Marks {
    /// Whether the cross-field rules hold (each field's own were checked as it was read).
    pub fn valid(&self) -> bool {
        let n = self.ids.len();
        let (w, h) = (u64::from(self.screen.0), u64::from(self.screen.1));
        n <= MAX_MARKS
            && (1..=8192).contains(&w)
            && (1..=8192).contains(&h)
            && self.ids.first().is_none_or(|&first| first >= 1)
            && self.ids.windows(2).all(|p| p[0] < p[1])
            && self.kinds.len() == n
            && self.rects.len() == 4 * n
            && self.labels.len() == n
            && self.texts.len() == n
            && self.labels.iter().all(|l| l.len() <= MAX_MARK_LABEL_BYTES)
            && self.kinds.iter().enumerate().all(|(i, k)| {
                let r = &self.rects[4 * i..4 * i + 4];
                let text = self.texts[i].len();
                let inside = r[0] + r[2] <= w && r[1] + r[3] <= h && r[0] < w && r[1] < h;
                let shape = if k.sized() {
                    r[2] >= 1 && r[3] >= 1
                } else {
                    r[2] == 0 && r[3] == 0
                };
                let words = if *k == MarkKind::Note {
                    (1..=MAX_MARK_TEXT_BYTES).contains(&text)
                } else {
                    text == 0
                };
                inside && shape && words
            })
    }
}

/// A control message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlMessage {
    Hello(Hello),
    Welcome(Welcome),
    /// Either side; tag 1 `nonce` is required.
    Ping {
        nonce: u64,
    },
    /// The answer to a `Ping`, with its nonce; tag 1 is required.
    Pong {
        nonce: u64,
    },
    /// Either side; tag 1 `code` is required, tag 2 `message` optional.
    Error {
        code: String,
        message: Option<String>,
    },
    /// Client → server: open a session. Failures get `Error{code}`.
    Open(Open),
    /// Server → client: the session is open on its main `channel` (3 for a terminal, 16 for a
    /// desktop), and this connection is its controller, in the viewer slot `viewer_id`. Every field is required.
    Opened {
        session_id: String,
        channel: u64,
        viewer_id: String,
    },
    /// Client → server: end the session.
    Close,
    /// Server → client: the session has ended.
    Closed(Closed),
    /// Client → server: join a running session as a viewer. Tag 1 `session_id` is required;
    /// tag 2 `egress` is optional; tag 3 `audio` is optional, as `Open`'s;
    /// tag 4 `pack` is optional, as `Open`'s.
    Join {
        session_id: String,
        egress: Option<Egress>,
        audio: Option<AudioCodec>,
        pack: Option<Pack>,
        video: Option<VideoCodecs>,
    },
    /// Server → client: joined, on `channel`, in slot `viewer_id`, with `role`. Tags 1–4 are
    /// required. Tag 5 `recording`, optional: the id of the joined session's recording when it
    /// isn't `session_id` (a tty job's watch session, joined by `HANDLE/JOB`), where its
    /// skipped lines are read.
    Joined {
        session_id: String,
        channel: u64,
        viewer_id: String,
        role: Role,
        recording: Option<String>,
    },
    /// Client → server: reattach viewer slot `viewer_id` after a dropped connection, from the
    /// last diff the client applied (`last_seq`, 0 if none). Tags 1–3 are required; tag 4
    /// `egress` is optional, and may change the slot's egress. Tag 5 `display_seq`,
    /// optional, at least 1: how many messages of the session's display stream
    /// (channel 16, since its `Epoch`) the client holds; sent only with `egress: passthrough`.
    /// Tag 6 `audio`, optional, as `Open`'s: it replaces the slot's. Tag 7 `pack`,
    /// optional, as `Open`'s: for this attachment.
    Resume {
        session_id: String,
        viewer_id: String,
        last_seq: u64,
        egress: Option<Egress>,
        display_seq: Option<u64>,
        audio: Option<AudioCodec>,
        pack: Option<Pack>,
        video: Option<VideoCodecs>,
    },
    /// Server → client: resumed on `channel`, keeping `role`. Tags 1–3 are required. Tag 4
    /// `display_seq`, optional, at least 1: the attachment continues the display
    /// stream after that message, and equals the `Resume`'s.
    Resumed {
        session_id: String,
        channel: u64,
        role: Role,
        display_seq: Option<u64>,
    },
    Challenge(Challenge),
    Proof(Proof),
    AuthPrompt(AuthPrompt),
    AuthAnswer(AuthAnswer),
    /// Server → client: a watched agent session's input lease, and this connection's
    /// role under it. Both fields are required. The agent's open request for a person,
    /// if any, as its kind and reason, which come together or not at all.
    Lease {
        state: LeaseState,
        role: Role,
        request: Option<RequestKind>,
        reason: Option<String>,
    },
    /// Server → client: the session's attached participants.
    Watchers(Watchers),
    /// Server → client: the agent's marks over a watched desktop.
    Marks(Marks),
    /// Server → client: what there is to do with files, and where a transfer stands.
    Files(FilesMessage),
}

impl ControlMessage {
    pub fn msg_type(&self) -> u64 {
        match self {
            Self::Hello(_) => msg_type::HELLO,
            Self::Welcome(_) => msg_type::WELCOME,
            Self::Ping { .. } => msg_type::PING,
            Self::Pong { .. } => msg_type::PONG,
            Self::Error { .. } => msg_type::ERROR,
            Self::Open(_) => msg_type::OPEN,
            Self::Opened { .. } => msg_type::OPENED,
            Self::Close => msg_type::CLOSE,
            Self::Closed(_) => msg_type::CLOSED,
            Self::Join { .. } => msg_type::JOIN,
            Self::Joined { .. } => msg_type::JOINED,
            Self::Resume { .. } => msg_type::RESUME,
            Self::Resumed { .. } => msg_type::RESUMED,
            Self::Challenge(_) => msg_type::CHALLENGE,
            Self::Proof(_) => msg_type::PROOF,
            Self::AuthPrompt(_) => msg_type::AUTH_PROMPT,
            Self::AuthAnswer(_) => msg_type::AUTH_ANSWER,
            Self::Lease { .. } => msg_type::LEASE,
            Self::Watchers(_) => msg_type::WATCHERS,
            Self::Marks(_) => msg_type::MARKS,
            Self::Files(m) => m.msg_type(),
        }
    }

    /// The message's name, as in the spec and the golden vectors.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Hello(_) => "Hello",
            Self::Welcome(_) => "Welcome",
            Self::Ping { .. } => "Ping",
            Self::Pong { .. } => "Pong",
            Self::Error { .. } => "Error",
            Self::Open(_) => "Open",
            Self::Opened { .. } => "Opened",
            Self::Close => "Close",
            Self::Closed(_) => "Closed",
            Self::Join { .. } => "Join",
            Self::Joined { .. } => "Joined",
            Self::Resume { .. } => "Resume",
            Self::Resumed { .. } => "Resumed",
            Self::Challenge(_) => "Challenge",
            Self::Proof(_) => "Proof",
            Self::AuthPrompt(_) => "AuthPrompt",
            Self::AuthAnswer(_) => "AuthAnswer",
            Self::Lease { .. } => "Lease",
            Self::Watchers(_) => "Watchers",
            Self::Marks(_) => "Marks",
            Self::Files(m) => m.name(),
        }
    }

    /// The canonical payload: fields in ascending tag order, varints in their shortest form.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = MessageWriter::new(self.msg_type());
        match self {
            Self::Hello(h) => {
                w.uints(1, &h.versions).string(2, h.client_mode.as_str());
                if let Some(ua) = &h.user_agent {
                    w.string(3, ua);
                }
                if let Some(ticket) = &h.ticket {
                    w.string(4, ticket);
                }
                if h.video_received {
                    w.bool(5, true);
                }
                if h.exact {
                    w.bool(6, true);
                }
                if h.screen {
                    w.bool(7, true);
                }
                if h.packed_many {
                    w.bool(8, true);
                }
                if h.exact_zstd {
                    w.bool(9, true);
                }
            }
            Self::Welcome(m) => {
                w.uint(1, m.version)
                    .string(2, &m.connection_id)
                    .string(3, &m.server_version)
                    .uint(4, m.heartbeat_ms);
            }
            Self::Ping { nonce } | Self::Pong { nonce } => {
                w.uint(1, *nonce);
            }
            Self::Error { code, message } => {
                w.string(1, code);
                if let Some(message) = message {
                    w.string(2, message);
                }
            }
            Self::Open(o) => {
                w.string(1, &o.target);
                if let Some(cols) = o.cols {
                    w.uint(2, cols.into());
                }
                if let Some(rows) = o.rows {
                    w.uint(3, rows.into());
                }
                if let Some(theme) = &o.theme {
                    let theme: Vec<u64> = theme.iter().map(|&c| c.into()).collect();
                    w.uints(4, &theme);
                }
                if let Some(cell_px) = o.cell_px {
                    w.uints(5, &cell_px.map(u64::from));
                }
                if let Some(egress) = o.egress {
                    w.string(6, egress.as_str());
                }
                if let Some(size) = o.size {
                    w.uints(7, &size.map(u64::from));
                }
                if let Some(keyboard) = &o.keyboard {
                    w.string(8, keyboard);
                }
                if let Some(audio) = o.audio {
                    w.string(9, audio.as_str());
                }
                if let Some(scale) = o.scale {
                    w.uint(10, scale.into());
                }
                if let Some(pack) = o.pack {
                    w.string(11, pack.as_str());
                }
                if let Some(video) = o.video {
                    w.strings(12, &video.names());
                }
            }
            Self::Opened {
                session_id,
                channel,
                viewer_id,
            } => {
                w.string(1, session_id)
                    .uint(2, *channel)
                    .string(3, viewer_id);
            }
            Self::Close => {}
            Self::Closed(c) => {
                w.string(1, c.reason.as_str());
                if let Some(status) = c.exit_status {
                    w.uint(2, status);
                }
                if let Some(signal) = &c.exit_signal {
                    w.string(3, signal);
                }
            }
            Self::Join {
                session_id,
                egress,
                audio,
                pack,
                video,
            } => {
                w.string(1, session_id);
                if let Some(egress) = egress {
                    w.string(2, egress.as_str());
                }
                if let Some(audio) = audio {
                    w.string(3, audio.as_str());
                }
                if let Some(pack) = pack {
                    w.string(4, pack.as_str());
                }
                if let Some(video) = video {
                    w.strings(5, &video.names());
                }
            }
            Self::Joined {
                session_id,
                channel,
                viewer_id,
                role,
                recording,
            } => {
                w.string(1, session_id)
                    .uint(2, *channel)
                    .string(3, viewer_id)
                    .string(4, role.as_str());
                if let Some(recording) = recording {
                    w.string(5, recording);
                }
            }
            Self::Resume {
                session_id,
                viewer_id,
                last_seq,
                egress,
                display_seq,
                audio,
                pack,
                video,
            } => {
                w.string(1, session_id)
                    .string(2, viewer_id)
                    .uint(3, *last_seq);
                if let Some(egress) = egress {
                    w.string(4, egress.as_str());
                }
                if let Some(seq) = display_seq {
                    w.uint(5, *seq);
                }
                if let Some(audio) = audio {
                    w.string(6, audio.as_str());
                }
                if let Some(pack) = pack {
                    w.string(7, pack.as_str());
                }
                if let Some(video) = video {
                    w.strings(8, &video.names());
                }
            }
            Self::Resumed {
                session_id,
                channel,
                role,
                display_seq,
            } => {
                w.string(1, session_id)
                    .uint(2, *channel)
                    .string(3, role.as_str());
                if let Some(seq) = display_seq {
                    w.uint(4, *seq);
                }
            }
            Self::Challenge(c) => {
                w.bytes(1, &c.nonce);
            }
            Self::Proof(p) => {
                w.bytes(1, &p.signature);
            }
            Self::AuthPrompt(p) => {
                let echo: Vec<u64> = p.echo.iter().map(|&e| u64::from(e)).collect();
                w.uint(1, p.round).strings(2, &p.prompts).uints(3, &echo);
                if let Some(name) = &p.name {
                    w.string(4, name);
                }
                if let Some(instruction) = &p.instruction {
                    w.string(5, instruction);
                }
            }
            Self::AuthAnswer(a) => {
                w.uint(1, a.round).strings(2, &a.answers);
            }
            Self::Lease {
                state,
                role,
                request,
                reason,
            } => {
                w.string(1, state.as_str()).string(2, role.as_str());
                if let Some(request) = request {
                    w.string(3, request.as_str());
                }
                if let Some(reason) = reason {
                    w.string(4, reason);
                }
            }
            Self::Watchers(m) => {
                let roles: Vec<String> = m.roles.iter().map(|r| r.as_str().to_owned()).collect();
                w.uint(1, m.count)
                    .uints(2, &m.numbers)
                    .strings(3, &m.names)
                    .strings(4, &roles)
                    .uint(5, m.you);
            }
            Self::Files(m) => m.write(&mut w),
            Self::Marks(m) => {
                let kinds: Vec<String> = m.kinds.iter().map(|k| k.as_str().to_owned()).collect();
                w.uints(1, &[m.screen.0.into(), m.screen.1.into()])
                    .uints(2, &m.ids)
                    .strings(3, &kinds)
                    .uints(4, &m.rects)
                    .strings(5, &m.labels)
                    .strings(6, &m.texts);
            }
        }
        w.finish()
    }

    pub fn decode(payload: &[u8]) -> Result<Self, DecodeError> {
        let (ty, fields) = read_message(payload)?;
        match ty {
            msg_type::HELLO => {
                let (mut versions, mut mode, mut ua, mut ticket) = (None, None, None, None);
                let mut video_received = None;
                let (mut exact, mut exact_zstd, mut packed_many) = (None, None, None);
                let mut screen = None;
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut versions, raw, |raw| {
                            let v = message::uints(raw)?;
                            if v.is_empty() {
                                return Err(DecodeError::InvalidValue);
                            }
                            Ok(v)
                        })?,
                        2 => put(&mut mode, raw, |raw| {
                            ClientMode::parse(&message::string(raw)?)
                                .ok_or(DecodeError::InvalidValue)
                        })?,
                        3 => put(&mut ua, raw, |raw| {
                            let s = message::string(raw)?;
                            if s.len() > MAX_USER_AGENT {
                                return Err(DecodeError::InvalidValue);
                            }
                            Ok(s)
                        })?,
                        4 => put(&mut ticket, raw, |raw| {
                            let s = message::string(raw)?;
                            if s.len() > MAX_TICKET {
                                return Err(DecodeError::InvalidValue);
                            }
                            Ok(s)
                        })?,
                        5 => put(&mut video_received, raw, message::bool)?,
                        6 => put(&mut exact, raw, message::bool)?,
                        7 => put(&mut screen, raw, message::bool)?,
                        8 => put(&mut packed_many, raw, message::bool)?,
                        9 => put(&mut exact_zstd, raw, message::bool)?,
                        _ => {}
                    }
                }
                Ok(Self::Hello(Hello {
                    versions: required(versions)?,
                    client_mode: required(mode)?,
                    user_agent: ua,
                    ticket,
                    video_received: video_received.unwrap_or(false),
                    exact: exact.unwrap_or(false),
                    screen: screen.unwrap_or(false),
                    exact_zstd: exact_zstd.unwrap_or(false),
                    packed_many: packed_many.unwrap_or(false),
                }))
            }
            msg_type::WELCOME => {
                let (mut version, mut id, mut server, mut hb) = (None, None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut version, raw, message::uint)?,
                        2 => put(&mut id, raw, message::string)?,
                        3 => put(&mut server, raw, message::string)?,
                        4 => put(&mut hb, raw, message::uint)?,
                        _ => {}
                    }
                }
                Ok(Self::Welcome(Welcome {
                    version: required(version)?,
                    connection_id: required(id)?,
                    server_version: required(server)?,
                    heartbeat_ms: required(hb)?,
                }))
            }
            msg_type::PING | msg_type::PONG => {
                let mut nonce = None;
                for field in fields {
                    let (tag, raw) = field?;
                    if tag == 1 {
                        put(&mut nonce, raw, message::uint)?;
                    }
                }
                let nonce = required(nonce)?;
                Ok(if ty == msg_type::PING {
                    Self::Ping { nonce }
                } else {
                    Self::Pong { nonce }
                })
            }
            msg_type::ERROR => {
                let (mut code, mut msg) = (None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut code, raw, message::string)?,
                        2 => put(&mut msg, raw, message::string)?,
                        _ => {}
                    }
                }
                Ok(Self::Error {
                    code: required(code)?,
                    message: msg,
                })
            }
            msg_type::OPEN => {
                let (mut target, mut cols, mut rows) = (None, None, None);
                let (mut theme, mut cell_px, mut egress, mut size) = (None, None, None, None);
                let (mut keyboard, mut audio, mut scale, mut pack) = (None, None, None, None);
                let mut video = None;
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut target, raw, message::string)?,
                        2 => put(&mut cols, raw, terminal_size)?,
                        3 => put(&mut rows, raw, terminal_size)?,
                        4 => put(&mut theme, raw, theme_value)?,
                        5 => put(&mut cell_px, raw, cell_px_value)?,
                        6 => put(&mut egress, raw, egress_value)?,
                        7 => put(&mut size, raw, desktop_size)?,
                        8 => put(&mut keyboard, raw, keyboard_value)?,
                        9 => put(&mut audio, raw, audio_value)?,
                        10 => put(&mut scale, raw, desktop_scale)?,
                        11 => put(&mut pack, raw, pack_value)?,
                        12 => put(&mut video, raw, video_value)?,
                        _ => {}
                    }
                }
                Ok(Self::Open(Open {
                    target: required(target)?,
                    cols,
                    rows,
                    theme,
                    cell_px,
                    egress,
                    size,
                    keyboard,
                    audio,
                    scale,
                    pack,
                    video,
                }))
            }
            msg_type::OPENED => {
                let (mut id, mut channel, mut viewer) = (None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut id, raw, message::string)?,
                        2 => put(&mut channel, raw, message::uint)?,
                        3 => put(&mut viewer, raw, message::string)?,
                        _ => {}
                    }
                }
                Ok(Self::Opened {
                    session_id: required(id)?,
                    channel: required(channel)?,
                    viewer_id: required(viewer)?,
                })
            }
            msg_type::JOIN => {
                let (mut id, mut egress, mut audio, mut pack) = (None, None, None, None);
                let mut video = None;
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut id, raw, message::string)?,
                        2 => put(&mut egress, raw, egress_value)?,
                        3 => put(&mut audio, raw, audio_value)?,
                        4 => put(&mut pack, raw, pack_value)?,
                        5 => put(&mut video, raw, video_value)?,
                        _ => {}
                    }
                }
                Ok(Self::Join {
                    session_id: required(id)?,
                    egress,
                    audio,
                    pack,
                    video,
                })
            }
            msg_type::JOINED => {
                let (mut id, mut channel, mut viewer, mut role) = (None, None, None, None);
                let mut recording = None;
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut id, raw, message::string)?,
                        2 => put(&mut channel, raw, message::uint)?,
                        3 => put(&mut viewer, raw, message::string)?,
                        4 => put(&mut role, raw, role_value)?,
                        5 => put(&mut recording, raw, message::string)?,
                        _ => {}
                    }
                }
                Ok(Self::Joined {
                    session_id: required(id)?,
                    channel: required(channel)?,
                    viewer_id: required(viewer)?,
                    role: required(role)?,
                    recording,
                })
            }
            msg_type::RESUME => {
                let (mut id, mut viewer, mut last, mut egress, mut seq) =
                    (None, None, None, None, None);
                let (mut audio, mut pack, mut video) = (None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut id, raw, message::string)?,
                        2 => put(&mut viewer, raw, message::string)?,
                        3 => put(&mut last, raw, message::uint)?,
                        4 => put(&mut egress, raw, egress_value)?,
                        5 => put(&mut seq, raw, message::positive)?,
                        6 => put(&mut audio, raw, audio_value)?,
                        7 => put(&mut pack, raw, pack_value)?,
                        8 => put(&mut video, raw, video_value)?,
                        _ => {}
                    }
                }
                Ok(Self::Resume {
                    session_id: required(id)?,
                    viewer_id: required(viewer)?,
                    last_seq: required(last)?,
                    egress,
                    display_seq: seq,
                    audio,
                    pack,
                    video,
                })
            }
            msg_type::RESUMED => {
                let (mut id, mut channel, mut role, mut seq) = (None, None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut id, raw, message::string)?,
                        2 => put(&mut channel, raw, message::uint)?,
                        3 => put(&mut role, raw, role_value)?,
                        4 => put(&mut seq, raw, message::positive)?,
                        _ => {}
                    }
                }
                Ok(Self::Resumed {
                    session_id: required(id)?,
                    channel: required(channel)?,
                    role: required(role)?,
                    display_seq: seq,
                })
            }
            msg_type::CLOSE => {
                for field in fields {
                    field?;
                }
                Ok(Self::Close)
            }
            msg_type::CLOSED => {
                let (mut reason, mut status, mut signal) = (None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut reason, raw, |raw| {
                            CloseReason::parse(&message::string(raw)?)
                                .ok_or(DecodeError::InvalidValue)
                        })?,
                        2 => put(&mut status, raw, message::uint)?,
                        3 => put(&mut signal, raw, message::string)?,
                        _ => {}
                    }
                }
                Ok(Self::Closed(Closed {
                    reason: required(reason)?,
                    exit_status: status,
                    exit_signal: signal,
                }))
            }
            msg_type::CHALLENGE => {
                let mut nonce = None;
                for field in fields {
                    let (tag, raw) = field?;
                    if tag == 1 {
                        put(&mut nonce, raw, fixed_bytes)?;
                    }
                }
                Ok(Self::Challenge(Challenge {
                    nonce: required(nonce)?,
                }))
            }
            msg_type::PROOF => {
                let mut signature = None;
                for field in fields {
                    let (tag, raw) = field?;
                    if tag == 1 {
                        put(&mut signature, raw, fixed_bytes)?;
                    }
                }
                Ok(Self::Proof(Proof {
                    signature: required(signature)?,
                }))
            }
            msg_type::AUTH_PROMPT => {
                let (mut round, mut prompts, mut echo) = (None, None, None);
                let (mut name, mut instruction) = (None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut round, raw, auth_round)?,
                        2 => put(&mut prompts, raw, |raw| {
                            auth_strings(raw, MAX_PROMPT_BYTES).map(|mut p| std::mem::take(&mut *p))
                        })?,
                        3 => put(&mut echo, raw, |raw| {
                            message::uints(raw)?
                                .into_iter()
                                .map(|e| match e {
                                    0 => Ok(false),
                                    1 => Ok(true),
                                    _ => Err(DecodeError::InvalidValue),
                                })
                                .collect()
                        })?,
                        4 => put(&mut name, raw, |raw| {
                            bounded_string(raw, MAX_AUTH_NAME_BYTES)
                        })?,
                        5 => put(&mut instruction, raw, |raw| {
                            bounded_string(raw, MAX_AUTH_INSTRUCTION_BYTES)
                        })?,
                        _ => {}
                    }
                }
                let (round, prompts, echo): (u64, Vec<String>, Vec<bool>) =
                    (required(round)?, required(prompts)?, required(echo)?);
                // The cross-field rule, after missing_field.
                if echo.len() != prompts.len() {
                    return Err(DecodeError::InvalidValue);
                }
                Ok(Self::AuthPrompt(AuthPrompt {
                    round,
                    prompts,
                    echo,
                    name,
                    instruction,
                }))
            }
            msg_type::AUTH_ANSWER => {
                let (mut round, mut answers) = (None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut round, raw, auth_round)?,
                        2 => put(&mut answers, raw, |raw| auth_strings(raw, MAX_ANSWER_BYTES))?,
                        _ => {}
                    }
                }
                // The answers are zeroized whatever ends the decoding.
                Ok(Self::AuthAnswer(AuthAnswer {
                    round: required(round)?,
                    answers: required(answers)?,
                }))
            }
            msg_type::LEASE => {
                let (mut state, mut role, mut request, mut reason) = (None, None, None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut state, raw, |raw| {
                            LeaseState::parse(&message::string(raw)?)
                                .ok_or(DecodeError::InvalidValue)
                        })?,
                        2 => put(&mut role, raw, role_value)?,
                        3 => put(&mut request, raw, |raw| {
                            RequestKind::parse(&message::string(raw)?)
                                .ok_or(DecodeError::InvalidValue)
                        })?,
                        4 => put(&mut reason, raw, |raw| {
                            let reason = message::string(raw)?;
                            if !(1..=MAX_REQUEST_REASON_BYTES).contains(&reason.len()) {
                                return Err(DecodeError::InvalidValue);
                            }
                            Ok(reason)
                        })?,
                        _ => {}
                    }
                }
                let (state, role) = (required(state)?, required(role)?);
                // The pair rule, after missing_field: a request and its reason come together.
                if request.is_some() != reason.is_some() {
                    return Err(DecodeError::InvalidValue);
                }
                Ok(Self::Lease {
                    state,
                    role,
                    request,
                    reason,
                })
            }
            msg_type::WATCHERS => {
                let (mut count, mut numbers, mut names) = (None, None, None);
                let (mut roles, mut you) = (None, None);
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut count, raw, message::positive)?,
                        2 => put(&mut numbers, raw, |raw| {
                            let numbers = message::uints(raw)?;
                            let increasing = numbers.windows(2).all(|w| w[0] < w[1]);
                            if !(1..=MAX_WATCHERS_LISTED).contains(&numbers.len())
                                || numbers[0] == 0
                                || !increasing
                            {
                                return Err(DecodeError::InvalidValue);
                            }
                            Ok(numbers)
                        })?,
                        3 => put(&mut names, raw, |raw| {
                            let names = message::strings(raw)?;
                            if names.len() > MAX_WATCHERS_LISTED
                                || names
                                    .iter()
                                    .any(|n| !(1..=MAX_WATCHER_NAME_BYTES).contains(&n.len()))
                            {
                                return Err(DecodeError::InvalidValue);
                            }
                            Ok(names.to_vec())
                        })?,
                        4 => put(&mut roles, raw, |raw| {
                            let roles = message::strings(raw)?;
                            if roles.len() > MAX_WATCHERS_LISTED {
                                return Err(DecodeError::InvalidValue);
                            }
                            roles
                                .iter()
                                .map(|r| Role::parse(r).ok_or(DecodeError::InvalidValue))
                                .collect::<Result<Vec<_>, _>>()
                        })?,
                        5 => put(&mut you, raw, message::positive)?,
                        _ => {}
                    }
                }
                let watchers = Watchers {
                    count: required(count)?,
                    numbers: required(numbers)?,
                    names: required(names)?,
                    roles: required(roles)?,
                    you: required(you)?,
                };
                // The cross-field rules, after missing_field.
                if !watchers.valid() {
                    return Err(DecodeError::InvalidValue);
                }
                Ok(Self::Watchers(watchers))
            }
            msg_type::MARKS => {
                let (mut screen, mut ids, mut kinds) = (None, None, None);
                let (mut rects, mut labels, mut texts) = (None, None, None);
                // Each list's own bound as it is read; the rest after, as `valid` says.
                let most = |n: usize, of: usize| {
                    if n > of * MAX_MARKS {
                        Err(DecodeError::InvalidValue)
                    } else {
                        Ok(())
                    }
                };
                for field in fields {
                    let (tag, raw) = field?;
                    match tag {
                        1 => put(&mut screen, raw, |raw| match message::uints(raw)?[..] {
                            [w, h] if (1..=8192).contains(&w) && (1..=8192).contains(&h) => {
                                Ok((w as u16, h as u16))
                            }
                            _ => Err(DecodeError::InvalidValue),
                        })?,
                        2 => put(&mut ids, raw, |raw| {
                            let ids = message::uints(raw)?;
                            most(ids.len(), 1)?;
                            Ok(ids)
                        })?,
                        3 => put(&mut kinds, raw, |raw| {
                            let kinds = message::strings(raw)?;
                            most(kinds.len(), 1)?;
                            kinds
                                .iter()
                                .map(|k| MarkKind::parse(k).ok_or(DecodeError::InvalidValue))
                                .collect::<Result<Vec<_>, _>>()
                        })?,
                        4 => put(&mut rects, raw, |raw| {
                            let rects = message::uints(raw)?;
                            most(rects.len(), 4)?;
                            Ok(rects)
                        })?,
                        5 => put(&mut labels, raw, |raw| {
                            let labels = message::strings(raw)?;
                            most(labels.len(), 1)?;
                            Ok(labels.to_vec())
                        })?,
                        6 => put(&mut texts, raw, |raw| {
                            let texts = message::strings(raw)?;
                            most(texts.len(), 1)?;
                            Ok(texts.to_vec())
                        })?,
                        _ => {}
                    }
                }
                let marks = Marks {
                    screen: required(screen)?,
                    ids: required(ids)?,
                    kinds: required(kinds)?,
                    rects: required(rects)?,
                    labels: required(labels)?,
                    texts: required(texts)?,
                };
                // The cross-field rules, after missing_field.
                if !marks.valid() {
                    return Err(DecodeError::InvalidValue);
                }
                Ok(Self::Marks(marks))
            }
            files::msg_type::FILES_COPIED..=files::msg_type::FILE_NOTICE => {
                FilesMessage::read(ty, fields).map(Self::Files)
            }
            _ => Err(DecodeError::UnknownMessageType),
        }
    }
}

/// `AuthPrompt.round` and `AuthAnswer.round`: a *uint*, at least 1.
fn auth_round(raw: &[u8]) -> Result<u64, DecodeError> {
    match message::uint(raw)? {
        0 => Err(DecodeError::InvalidValue),
        n => Ok(n),
    }
}

/// Prompts or answers: *strings* of 1–[`MAX_AUTH_PROMPTS`] entries, each at most `max` bytes.
/// Zeroizing, since answers are secrets.
fn auth_strings(raw: &[u8], max: usize) -> Result<Zeroizing<Vec<String>>, DecodeError> {
    let values = message::strings(raw)?;
    if !(1..=MAX_AUTH_PROMPTS).contains(&values.len()) || values.iter().any(|v| v.len() > max) {
        return Err(DecodeError::InvalidValue);
    }
    Ok(values)
}

/// A *string* of at most `max` bytes.
fn bounded_string(raw: &[u8], max: usize) -> Result<String, DecodeError> {
    let s = message::string(raw)?;
    if s.len() > max {
        return Err(DecodeError::InvalidValue);
    }
    Ok(s)
}

/// *bytes* of exactly `N`.
fn fixed_bytes<const N: usize>(raw: &[u8]) -> Result<[u8; N], DecodeError> {
    raw.try_into().map_err(|_| DecodeError::InvalidValue)
}

/// A *string* naming a [`Role`].
fn role_value(raw: &[u8]) -> Result<Role, DecodeError> {
    Role::parse(&message::string(raw)?).ok_or(DecodeError::InvalidValue)
}

/// `egress`: a *string*, `v`, `rects`, `passthrough` or `stills`.
fn egress_value(raw: &[u8]) -> Result<Egress, DecodeError> {
    Egress::parse(&message::string(raw)?).ok_or(DecodeError::InvalidValue)
}

/// `audio`: a *string*, `opus`.
fn audio_value(raw: &[u8]) -> Result<AudioCodec, DecodeError> {
    AudioCodec::parse(&message::string(raw)?).ok_or(DecodeError::InvalidValue)
}

/// `video`: *strings*, the names of a [`VideoCodecs`].
fn video_value(raw: &[u8]) -> Result<VideoCodecs, DecodeError> {
    VideoCodecs::from_names(&message::strings(raw)?).ok_or(DecodeError::InvalidValue)
}

/// `pack`: a *string*, `zstd`.
fn pack_value(raw: &[u8]) -> Result<Pack, DecodeError> {
    Pack::parse(&message::string(raw)?).ok_or(DecodeError::InvalidValue)
}

/// `Open.keyboard`: a *string*, one of [`KEYBOARD_LAYOUTS`].
fn keyboard_value(raw: &[u8]) -> Result<String, DecodeError> {
    let id = message::string(raw)?;
    if !KEYBOARD_LAYOUTS.contains(&id.as_str()) {
        return Err(DecodeError::InvalidValue);
    }
    Ok(id)
}

/// `Open.size`: a *uints* holding exactly an even width and a height, each
/// [`MIN_DESKTOP_SIDE`]–[`MAX_DESKTOP_SIDE`].
fn desktop_size(raw: &[u8]) -> Result<[u16; 2], DecodeError> {
    let sides = u64::from(MIN_DESKTOP_SIDE)..=u64::from(MAX_DESKTOP_SIDE);
    match message::uints(raw)?.as_slice() {
        &[w, h] if sides.contains(&w) && w % 2 == 0 && sides.contains(&h) => {
            Ok([w as u16, h as u16])
        }
        _ => Err(DecodeError::InvalidValue),
    }
}

/// `Open.scale` and `Resize.scale`: a *uint*,
/// [`MIN_DESKTOP_SCALE`]–[`MAX_DESKTOP_SCALE`].
pub(crate) fn desktop_scale(raw: &[u8]) -> Result<u16, DecodeError> {
    message::uint_in(raw, MIN_DESKTOP_SCALE, MAX_DESKTOP_SCALE)
}

/// `Open.cols` and `Open.rows`: a *uint* from 1 to [`MAX_TERMINAL_SIZE`].
fn terminal_size(raw: &[u8]) -> Result<u16, DecodeError> {
    match message::uint(raw)? {
        n @ 1..=1000 => Ok(n as u16),
        _ => Err(DecodeError::InvalidValue),
    }
}
