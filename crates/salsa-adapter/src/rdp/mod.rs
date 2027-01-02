//! A desktop session over RDP: IronRDP in the adapter's sandbox, with the adapter's own
//! processor for the graphics pipeline, whose commands it checks and relays as SWP's display
//! stream. `salsa frame` decodes and composes them; the adapter decodes nothing (D1, D2).
//!
//! - **The connection** comes from the dialer, as VNC's does ([`crate::Dialer`]); then X.224, TLS
//!   with the pin, CredSSP ([`credssp`]: Kerberos with the KDC through the dialer ([`kdc`]), or
//!   NTLM by the target's opt-in) and IronRDP's connection sequence ([`connect`]). A prompt
//!   target asks the person who opens it for an account first ([`signin`]). `Opened`
//!   goes to the edge at the first `CapabilitiesConfirm`, within 15 s of the dial; a server that
//!   doesn't open the graphics channel within 10 s of activation is refused.
//! - **One task** on a current-thread runtime serves the session: it reads the server's PDUs,
//!   checks and translates the graphics pipeline's ([`gfx`]), and writes the controller's input as
//!   it arrives, between PDUs, never behind one being read. The IPC reader is a thread of its
//!   own, as VNC's is.
//! - **The display stream** goes to the recorder (kinds 32 and 33) and then to the edge, through
//!   VNC's `Emit` and `Batch`.
//! - **Acks** (`FrameAcknowledge`) follow the edge's `FramesDone` and the recorder, one per GFX
//!   frame, in order ([`gfx::Translator::take_acks`]). The edge paces `FramesDone` by `salsa
//!   frame` and the passthrough primary's egress, and its `queue_bytes` is
//!   each ack's `queueDepth`. Each ack is followed by its frame's QoE frame ack, whose
//!   `timeDiffEDR` is `FramesDone`'s `render_ms`.
//! - **Suppress Output**: the edge's `SuppressOutput` for a `lean` session whose primary
//!   is away or detached ([`suppress`]).
//! - **Reactivation** (a resize on the server, F10): after a Deactivate All, the io channel's
//!   PDUs go to IronRDP's activation sequence until it is finalized, other PDUs to the active
//!   stage ([`stage`]), and the controller's input waits. The graphics channel and its state
//!   carry on. The client's own PDUs of the sequence go without waiting for the server
//!   ([`stage::reactivate`]): xrdp waits for them in silence.
//! - **Keys** come as keysyms by default: *translated* mode, where the
//!   adapter finds a character's key in the server's layout, or sends it as a Unicode event
//!   ([`keys`]). `Scancode` is physical mode.
//! - **The clipboard** is the CLIPRDR static channel, for text, HTML and images ([`clip`]) and
//!   files ([`clip_files`]), attached only when the target's policy allows a direction of either.
//!   The controller's keys wait for the server's answer to an advertisement, at most a second.
//! - **Autodetect**: a person's session connects with `connectionType = AUTODETECT`,
//!   and its continuous autodetect requests are answered from the person's link, which the edge
//!   tells it (`Link`), not by IronRDP from the target leg's ([`autodetect`]).
//! - **Display Control**: a person's session asks the host for the size
//!   its controller's page wants, one layout in flight ([`disp`]).
//! - **Sound** is RDPSND's static channel, in a person's session alone: the
//!   host's PCM becomes 20 ms Opus frames for the edge, and each Wave Confirm adds the
//!   controller's playout delay ([`sound`]).
//! - **An RDS broker's redirect** is followed once, to one of the target's
//!   session hosts by the FQDN the broker gave, with that host's pin, through the dialer
//!   ([`redirect`]). The session's `clientName` is its code ([`connect::session_code`]).
//! - **`salsa rdp probe`** connects and reads the server through the same code
//!   ([`watch`]), with a display model of its own in place of the edge.

use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use ironrdp_connector::ConnectionResult;
use ironrdp_dvc::DrdynvcClient;
use ironrdp_pdu::Action;
use ironrdp_pdu::input::fast_path::FastPathInputEvent;
use ironrdp_pdu::input::mouse::PointerFlags;
use ironrdp_pdu::input::mouse_rel::PointerRelFlags;
use ironrdp_tokio::split_tokio_framed;
use salsa_ipc::layout::KeyboardLayout;
use salsa_ipc::{
    Answers, ClipboardPolicy, FailCode, FromAdapter, InheritedIpc, NamedSecret, PointerInput,
    RdpCredentials, RdpLogin, RdpTarget, RecordingSetup, RichClip, ToAdapter,
};
use salsa_proto::display::DisplayMessage;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::recorder::{self, End, Recorder, lock};
use crate::vnc::translate;
use crate::vnc::{Batch, DisplayBytes, Emit, RECORDER_HOLD};
use crate::{Args, Failure, fail, ipc_writer};

pub mod autodetect;
mod bulk;
pub mod clip;
mod clip_files;
pub mod connect;
pub mod credssp;
pub mod cursor;
pub mod disp;
pub mod drive;
pub mod drive_file;
pub mod drive_large;
pub mod drive_names;
pub mod dvc;
mod files;
pub mod gfx;
pub mod input;
pub mod kdc;
pub mod keys;
pub mod legacy;
mod offered;
pub mod reconnect;
pub mod redirect;
pub mod resample;
pub mod sgfx;
pub mod signin;
pub mod sound;
pub mod stage;
pub mod suppress;
pub mod watch;

use stage::{Ended, Reader, Stage, Step, Writer, write};

/// From the dial to the first `CapabilitiesConfirm`, a pause of the whole VM not
/// counted (`pause::Deadline`).
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(15);
/// From activation to the graphics channel's start, a pause not counted either.
pub const GFX_TIMEOUT: Duration = Duration::from_secs(10);
/// How many of the session's turns a slice of a file waits at most ([`Serve::bulk`]).
const BULK_TURNS: u32 = 4;
/// How often waiting acks look at the recorder again.
pub const ACK_CHECK: Duration = Duration::from_millis(10);

/// The server's certificate isn't the target's pin: what a session or a probe fails with.
fn pin_mismatch(presented: &[u8; 32]) -> Failure {
    fail(
        FailCode::CertificateMismatch,
        format!(
            "the RDP server's certificate isn't the target's pin: it {}",
            salsa_ipc::presented(presented)
        ),
    )
}

/// The graphics pipeline didn't open in time: what a session or a probe fails with. `gfx_late`
/// when it was the graphics channel that didn't start, within [`GFX_TIMEOUT`] of activation.
fn open_timeout(gfx_late: bool) -> Failure {
    if gfx_late {
        fail(
            FailCode::TargetUnsupported,
            "the RDP server didn't open the graphics pipeline (GFX) within 10 s",
        )
    } else {
        fail(FailCode::TargetUnreachable, "timed out")
    }
}

/// Ends when an open that hasn't opened yet runs out of time: the open's `deadline`, shared with
/// its connection, or with `gfx_waited` (no graphics channel yet) the GFX wait's from activation.
/// Its failure is [`open_timeout`]'s. A session's and a watch's loops wait on it at each turn:
/// the deadlines keep their count between turns, and a pause of the whole VM isn't counted.
async fn open_expired(
    deadline: &mut crate::pause::Deadline,
    gfx_deadline: &mut crate::pause::Deadline,
    gfx_waited: bool,
) -> Failure {
    tokio::select! {
        biased;
        () = deadline.expired() => open_timeout(false),
        () = gfx_deadline.expired(), if gfx_waited => open_timeout(true),
    }
}

/// `OpenRdp`'s fields.
pub struct OpenRdp {
    pub target: RdpTarget,
    pub controller: String,
    /// Whose credentials: the vault's, or the person's who opens the target.
    pub credentials: RdpCredentials,
    /// How it logs in: Kerberos or NTLM, and the logon.
    pub login: RdpLogin,
    pub width: u16,
    pub height: u16,
    /// The target's clipboard policy: with no direction allowed, and none of `files`, no
    /// clipboard channel.
    pub clipboard: ClipboardPolicy,
    /// Which ways files may go.
    pub files: salsa_ipc::FilesPolicy,
    /// An agent's session.
    pub agent: bool,
    /// The session's GFX profile: the capability sets it advertises.
    pub profile: salsa_ipc::GfxProfile,
    /// The keyboard layout it connects with: `None` is US.
    pub keyboard: Option<KeyboardLayout>,
    /// The desktop scale factor it connects with, `None` for none.
    pub scale: Option<u16>,
    /// The target's session hosts, when it is an RDS broker.
    pub session_hosts: Vec<salsa_ipc::RdpSessionHost>,
    /// The target's sound: off, the session joins no RDPSND channel.
    pub audio: bool,
    /// AAC passthrough: the person who opens it plays AAC-LC, so the host's AAC is taken first.
    pub audio_aac: bool,
    /// A lean session: no bitmap codec advertised ([`connect::lean`]).
    pub lean: bool,
    /// The host doesn't reset in-channel: a `NewEpoch` is an ARC reconnect ([`reconnect`]).
    pub reconnect: bool,
}

/// What the session hears from the IPC reader and the recorder.
#[derive(Debug)]
pub enum Event {
    Pointer(PointerInput),
    /// Physical mode: a set-1 scancode.
    Scancode {
        code: u16,
        down: bool,
    },
    /// Translated mode: an X keysym.
    KeySym {
        keysym: u32,
        down: bool,
    },
    /// The controller's lock states: a `TS_SYNC_EVENT`, in order with its keys.
    Sync(u8),
    /// The controller's clipboard, which the edge allowed: plain text, or the rich
    /// clipboard's formats.
    Clipboard(RichClip),
    /// The files the page offers and downloads.
    File(files::FileEvent),
    /// Every pacer finished the frames up to this one; the edge's queue, for `queueDepth`,
    /// and the pacing screen's decode and render time, for QoE acks'
    /// `timeDiffEDR`.
    FramesDone {
        frame: u64,
        queue_bytes: u32,
        render_ms: u16,
    },
    /// The target's output, suppressed or allowed.
    SuppressOutput(bool),
    /// The edge asks for a new `Epoch`: a re-advertise of the graphics pipeline.
    NewEpoch,
    /// The desktop the controller's page now wants.
    DesktopResize(disp::Size),
    /// The link the target's autodetect requests are answered from.
    Link(autodetect::Link),
    /// The controller's answer to the sign-in round.
    AuthAnswer {
        round: u32,
        answers: Answers,
    },
    Detach(String),
    /// Input froze (`fail_closed`): release what is held.
    Freeze,
    /// End the session.
    Stop,
}

/// The dev stats: `{"pss_kb", "cpu_ms", "frames", "display_bytes", "epochs",
/// "gfx": …, "keys": …, "agent", "keyboard": …, "audio": …, "disp": …}`, with `gfx` the counts
/// as [`gfx::GfxCounts::json`] gives them, `keys` as [`keys::KeyCounts::json`] does,
/// `keyboard` as [`keyboard_json`] does, and `disp` as
/// [`disp::Disp::json`] does, `null` without the channel.
#[derive(Debug, Default)]
pub struct Stats {
    pub display_bytes: AtomicU64,
    pub gfx: Mutex<gfx::GfxCounts>,
    pub keys: Arc<keys::KeyCounts>,
    /// An agent's session.
    pub agent: bool,
    /// The layout the session connected with.
    pub keyboard: Option<KeyboardLayout>,
    /// The session's sound: a person's session's, `None` for an agent's.
    pub audio: Option<sound::Audio>,
    /// The session's Display Control state: a person's session's, `None` for an
    /// agent's.
    pub disp: Mutex<Option<disp::Disp>>,
    /// The login, once CredSSP succeeds.
    pub login: Mutex<Option<connect::LoginReport>>,
    /// What the session's autodetect answered.
    pub autodetect: Arc<Mutex<autodetect::Report>>,
    /// A legacy host's counts ([`legacy`]): `None` while the session draws through the graphics
    /// pipeline, or hasn't drawn yet.
    pub legacy: Mutex<Option<legacy::LegacyCounts>>,
}

/// A session's sound: a person's session takes the host's, and an agent's
/// takes none, nor does any session of a target whose sound is off (`target_audio` false);
/// with `aac`, the host's AAC passed through first. Its frames are recorded.
/// Without it, the session joins no RDPSND channel, static or dynamic.
pub fn session_audio(
    agent: bool,
    target_audio: bool,
    aac: bool,
    out: &Sender<FromAdapter>,
    recorder: Option<&Recorder>,
) -> Option<sound::Audio> {
    (!agent && target_audio)
        .then(|| sound::Audio::new(out.clone(), recorder.cloned()).with_aac(aac))
}

/// The events for the controller's pointer input, none while input is frozen. A move is a new
/// position, and is recorded; a locked pointer's relative motion records
/// where the page draws it.
pub(crate) fn pointer_input(
    controls: &mut keys::Controls,
    recorder: Option<&Recorder>,
    p: PointerInput,
) -> Vec<FastPathInputEvent> {
    if recorder.is_some_and(Recorder::frozen) {
        return Vec::new();
    }
    let events = controls.pointer(p);
    for e in &events {
        match e {
            FastPathInputEvent::MouseEvent(m) if m.flags.contains(PointerFlags::MOVE) => {
                crate::vnc::record_pointer(recorder, m.x_position, m.y_position);
            }
            FastPathInputEvent::MouseEventRel(m) if m.flags.contains(PointerRelFlags::MOVE) => {
                crate::vnc::record_pointer(recorder, p.x, p.y);
            }
            _ => {}
        }
    }
    events
}

/// A person's controls on a 1024 × 768 output, for tests.
#[cfg(test)]
pub(crate) fn test_controls() -> keys::Controls {
    keys::Controls::new(input::Input::new(1024, 768), true, Arc::default())
}

/// The dev stats' `keyboard`: `{"layout": ID or null, "klid", "type",
/// "subtype"}`, the numbers in decimal, as the session's connection sent them.
pub fn keyboard_json(keyboard: Option<KeyboardLayout>) -> serde_json::Value {
    let layout = keyboard.unwrap_or(KeyboardLayout::Us);
    serde_json::json!({
        "layout": keyboard.map(KeyboardLayout::id),
        "klid": layout.klid(),
        "type": layout.keyboard_type(),
        "subtype": layout.subtype(),
    })
}

impl DisplayBytes for Stats {
    fn display_bytes(&self) -> &AtomicU64 {
        &self.display_bytes
    }
}

impl Stats {
    pub fn json(&self) -> String {
        let g = lock(&self.gfx).clone();
        let legacy = lock(&self.legacy).clone();
        // A legacy host's session has one epoch, and its frames are its bitmaps'.
        let (frames, epochs) = match &legacy {
            Some(l) => (l.frames, 1),
            None => (g.forwarded, g.epochs),
        };
        serde_json::json!({
            "pss_kb": salsa_sandbox::pss::pss_kb(),
            "cpu_ms": salsa_sandbox::pss::cpu_ms(),
            "frames": frames,
            "display_bytes": self.display_bytes.load(Ordering::Relaxed),
            "epochs": epochs,
            "legacy": legacy.as_ref().map(legacy::LegacyCounts::json),
            "gfx": g.json(),
            "keys": self.keys.json(),
            "agent": self.agent,
            "keyboard": keyboard_json(self.keyboard),
            "audio": self.audio.as_ref().map(sound::Audio::json),
            "disp": lock(&self.disp).as_ref().map(disp::Disp::json),
            "login": lock(&self.login).as_ref().map(connect::LoginReport::json),
            "autodetect": lock(&self.autodetect).json(),
        })
        .to_string()
    }
}

/// A login that succeeded: the `rdp login` log line, the dev stats'
/// `login`, and `FromAdapter::Login`, which goes before `Opened`.
fn report_login(id: &str, target: &RdpTarget, login: &connect::LoginReport, emit: &Emit<Stats>) {
    tracing::info!(
        session = %id,
        target = %format!("{}:{}", target.host, target.port),
        mechanism = login.mechanism,
        logon = login.logon.as_str(),
        account = %login.account,
        kdc_requests = login.kdc_requests,
        credssp_ms = login.credssp_ms,
        "rdp login"
    );
    *lock(&emit.stats.login) = Some(login.clone());
    let _ = emit.out.send(FromAdapter::Login {
        account: login.account.clone(),
    });
}

/// Runs a desktop session to its end: called after the sandbox, with `OpenRdp`.
pub fn run(
    args: &Args,
    ipc: InheritedIpc,
    open: OpenRdp,
    dial: OwnedFd,
    recording: Option<(std::fs::File, RecordingSetup)>,
) -> Result<()> {
    let (out_tx, out_rx) = std::sync::mpsc::channel::<FromAdapter>();
    let (events_tx, events_rx) = unbounded_channel::<Event>();
    let writer = std::thread::Builder::new()
        .name("ipc-writer".into())
        .spawn(move || ipc_writer(ipc, out_rx))?;
    let (recorder, recorded) = match recording {
        Some((file, setup)) => {
            let (freeze, stop) = (events_tx.clone(), events_tx.clone());
            let hooks = crate::vnc::desktop_hooks(
                out_tx.clone(),
                move || {
                    let _ = freeze.send(Event::Freeze);
                },
                move || {
                    let _ = stop.send(Event::Stop);
                },
            );
            let (recorder, done) = Recorder::start(&args.session, file, setup, hooks)?;
            (Some(recorder), Some(done))
        }
        None => (None, None),
    };
    let stats = Arc::new(Stats {
        agent: open.agent,
        keyboard: open.keyboard,
        audio: session_audio(
            open.agent,
            open.audio,
            open.audio_aac,
            &out_tx,
            recorder.as_ref(),
        ),
        ..Stats::default()
    });
    {
        let (events, out, recorder, stats) = (
            events_tx.clone(),
            out_tx.clone(),
            recorder.clone(),
            stats.clone(),
        );
        std::thread::Builder::new()
            .name("ipc-reader".into())
            .spawn(move || ipc_reader(ipc, &events, &out, recorder.as_ref(), &stats))?;
    }
    drop(events_tx);
    let emit = Emit {
        out: out_tx.clone(),
        recorder: recorder.clone(),
        stats,
    };
    let ended = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => {
            let ended = runtime.block_on(session(&args.session, open, dial, events_rx, emit));
            runtime.shutdown_timeout(Duration::from_millis(100));
            ended
        }
        Err(e) => {
            let message = format!("a runtime for the session: {e}");
            tracing::error!(session = %args.session, "{message}");
            let _ = out_tx.send(FromAdapter::Failed {
                code: FailCode::Internal,
                message,
            });
            End::OpenFailed(FailCode::Internal)
        }
    };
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

/// Reads the edge's messages: input, acks and the controller's detach go to the session; the
/// queries and the dev probe are answered here; `Shutdown`, or the end of the socket, stops the
/// session.
fn ipc_reader(
    ipc: InheritedIpc,
    events: &UnboundedSender<Event>,
    out: &Sender<FromAdapter>,
    recorder: Option<&Recorder>,
    stats: &Stats,
) {
    let to_session = |e| events.send(e).is_ok();
    loop {
        let forwarded = match ipc.recv::<ToAdapter>() {
            Ok(Some(
                m @ (ToAdapter::Pointer(_)
                | ToAdapter::Scancode { .. }
                | ToAdapter::FramesDone { .. }
                | ToAdapter::SuppressOutput { .. }
                | ToAdapter::NewEpoch
                | ToAdapter::Detach { .. }
                | ToAdapter::KeySym { .. }
                | ToAdapter::Sync { .. }
                | ToAdapter::Clipboard { .. }
                | ToAdapter::RichClipboard { .. }
                | ToAdapter::DesktopResize { .. }
                | ToAdapter::Link { .. }
                | ToAdapter::File { .. }
                | ToAdapter::FileOffer { .. }
                | ToAdapter::FileOfferEnd { .. }
                | ToAdapter::FileBytes { .. }
                | ToAdapter::CopiedEnd { .. }
                | ToAdapter::FileMark { .. }
                | ToAdapter::AuthAnswer { .. }),
            )) => match route(m) {
                Some(event) => to_session(event),
                None => true,
            },
            // Every viewer gets V: the frame queue's backpressure reaches the source through the
            // acks, and the rects path's viewer messages never come. A full link is a vnc
            // session's to hear of: an rdp host hears of the link through its autodetect, and
            // Tight's JPEG is VNC's, and so is the floor on requests (its own is on its acks).
            Ok(Some(
                ToAdapter::ViewerBackpressure { .. }
                | ToAdapter::LinkFull { .. }
                | ToAdapter::Jpeg { .. }
                | ToAdapter::Paced { .. }
                | ToAdapter::Alive { .. }
                | ToAdapter::AddViewer { .. }
                | ToAdapter::Resume { .. }
                | ToAdapter::RemoveViewer { .. },
            )) => true,
            // The controller's playout delay: the Wave Confirms add it.
            Ok(Some(ToAdapter::AudioDelay { ms })) => {
                if let Some(audio) = &stats.audio {
                    audio.set_delay(ms);
                }
                true
            }
            // An agent's call records.
            Ok(Some(ToAdapter::Record { kind, payload })) => {
                crate::vnc::record(stats.agent, recorder, kind, payload);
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
            Ok(Some(ToAdapter::Shutdown)) | Ok(None) => false,
            Ok(Some(other)) => {
                match crate::vnc::desktop_answer(&other, ipc, recorder, || stats.json()) {
                    Some(answer) => out.send(answer).is_ok(),
                    None => {
                        tracing::warn!("ignoring a message that isn't for a desktop session");
                        true
                    }
                }
            }
            Err(e) => {
                tracing::warn!("IPC receive failed: {e}");
                false
            }
        };
        if !forwarded {
            break;
        }
    }
    let _ = events.send(Event::Stop);
}

/// The session's event for the controller's input, its clipboard text, `salsa frame`'s acks and
/// a detach. A `KeySym` reaches the session as a `Scancode` does: an rdp session takes both.
pub(crate) fn route(m: ToAdapter) -> Option<Event> {
    match m {
        ToAdapter::Pointer(p) => Some(Event::Pointer(p)),
        ToAdapter::Scancode { code, down } => Some(Event::Scancode { code, down }),
        // The key's scancode is QEMU's Extended Key Event's, a vnc server's: an rdp session types
        // the keysym (physical mode sends `Scancode`s).
        ToAdapter::KeySym { keysym, down, .. } => Some(Event::KeySym { keysym, down }),
        ToAdapter::Sync { locks } => Some(Event::Sync(locks)),
        ToAdapter::Clipboard { text } => Some(Event::Clipboard(text.into())),
        ToAdapter::RichClipboard { clip } => Some(Event::Clipboard(clip)),
        ToAdapter::FramesDone {
            frame,
            queue_bytes,
            render_ms,
        } => Some(Event::FramesDone {
            frame,
            queue_bytes,
            render_ms,
        }),
        ToAdapter::SuppressOutput { suppress } => Some(Event::SuppressOutput(suppress)),
        ToAdapter::NewEpoch => Some(Event::NewEpoch),
        ToAdapter::DesktopResize {
            width,
            height,
            scale,
        } => Some(Event::DesktopResize(disp::Size::new(width, height, scale))),
        ToAdapter::Detach { viewer_id } => Some(Event::Detach(viewer_id)),
        ToAdapter::Link { rtt_ms, kbps } => Some(Event::Link(autodetect::Link {
            rtt: Duration::from_millis(u64::from(rtt_ms)),
            kbps,
        })),
        ToAdapter::AuthAnswer { round, answers } => Some(Event::AuthAnswer { round, answers }),
        m => files::FileEvent::from_edge(m).map(Event::File),
    }
}

/// Dials, connects and serves: the recording's end.
async fn session(
    id: &str,
    open: OpenRdp,
    dial: OwnedFd,
    mut events: UnboundedReceiver<Event>,
    emit: Emit<Stats>,
) -> End {
    let out = emit.out.clone();
    let failed = |(code, message): Failure| {
        tracing::info!(session = %id, code = code.as_str(), "{message}");
        let _ = out.send(FromAdapter::Failed { code, message });
        End::OpenFailed(code)
    };
    let OpenRdp {
        mut target,
        controller,
        credentials,
        login,
        width,
        height,
        clipboard,
        files,
        agent,
        profile,
        keyboard,
        scale,
        session_hosts,
        audio: _,
        audio_aac: _,
        lean,
        reconnect,
    } = open;
    // The account: the vault's password, or the person's own
    // account, asked for before the target is dialed so that no connection waits on a person.
    let account = match credentials {
        RdpCredentials::Vault(NamedSecret { value, .. }) => {
            match credssp::Account::vault(&target, value) {
                Ok(account) => account,
                Err(failure) => return failed(failure),
            }
        }
        RdpCredentials::Prompt { timeout_s } => {
            match signin::ask(&out, &mut events, &mut target, &login.auth, timeout_s).await {
                Ok(account) => account,
                Err(signin::NoAccount::Stopped) => return End::Closed,
                Err(signin::NoAccount::Failed(failure)) => return failed(failure),
            }
        }
    };
    let login = credssp::Login {
        auth: login.auth,
        logon: login.logon,
        account,
    };
    let tls = login.auth == salsa_ipc::RdpAuth::Tls;
    // ARC (PLAN §5.1): the login is kept for the session where it may reconnect, on a host that
    // doesn't reset in-channel, or a Video session's whose first H.264 frame after an `Epoch`
    // isn't an IDR ([`reconnect`]); zeroized when the session ends.
    let kept = (reconnect || profile == salsa_ipc::GfxProfile::Video).then(|| login.spare());
    // The connection and then the GFX wait share it, a pause of the whole VM not counted.
    let mut deadline = crate::pause::Deadline::after(OPEN_TIMEOUT);
    let clip = clip::Clip::new(clipboard).with_files(files);
    let drive = drive::Drive::new(files);
    let inbox: Arc<Mutex<gfx::Inbox>> = Arc::default();
    let channels = || connect::Channels {
        // An agent's session advertises SMALL_CACHE, and holds its server to it.
        drdynvc: drdynvc(
            gfx::Relay::new(inbox.clone())
                .with_profile(profile)
                .with_small_cache(agent),
            session_display_control(agent),
            emit.stats.audio.as_ref().map(sound::Audio::dvc_channels),
        ),
        cliprdr: clip.processor(),
        rdpsnd: emit.stats.audio.as_ref().map(sound::Audio::channel),
        drive: drive.as_ref().map(|d| d.channel(connect::session_code(id))),
    };
    let config_for = |target: &RdpTarget| {
        let config = connect::config(target, width, height, agent, keyboard, scale);
        let mut config = if lean { connect::lean(config) } else { config };
        config.client_name = connect::session_code(id);
        config
    };
    let opening = async {
        let (tcp, mut dialer) = crate::Dialer::target(dial)
            .await
            .map_err(connect::ConnectFailure::Failed)?;
        bulk::prompt(&tcp);
        let local = local_addr(&tcp).map_err(connect::ConnectFailure::Failed)?;
        // A broker target's login is kept for its session host.
        let spare = (!session_hosts.is_empty()).then(|| login.spare());
        // The login, and its password, are gone once CredSSP ends.
        let first = connect::connect(
            tcp,
            local,
            &target,
            config_for(&target),
            channels(),
            login,
            Some(&mut dialer),
            &redirect::Redirection::first(&session_hosts),
            None,
        )
        .await;
        let pdu = match first {
            Err(connect::ConnectFailure::Redirected(pdu)) => pdu,
            other => {
                return other.map(|connected| (connected, target.clone(), dialer, None));
            }
        };
        let hop =
            redirect::follow(&pdu, &session_hosts).map_err(connect::ConnectFailure::Failed)?;
        let spare = spare.ok_or_else(|| {
            connect::ConnectFailure::Failed(fail(FailCode::Internal, "no login kept for the host"))
        })?;
        tracing::info!(
            session = %id,
            broker = %format!("{}:{}", target.host, target.port),
            host = %format!("{}:{}", hop.host.host, hop.host.port),
            redirected_session = hop.session_id,
            routing_token = hop.routing_token.is_some(),
            "rdp redirected"
        );
        let tcp = dialer
            .session_host(&hop.host.host)
            .await
            .map_err(connect::ConnectFailure::Failed)?;
        bulk::prompt(&tcp);
        let local = local_addr(&tcp).map_err(connect::ConnectFailure::Failed)?;
        let host = hop.target(&target);
        let session_host = hop.host.host.clone();
        let login = spare.for_host(&session_host);
        let connected = connect::connect(
            tcp,
            local,
            &host,
            config_for(&host),
            channels(),
            login,
            Some(&mut dialer),
            &redirect::Redirection::Followed(hop.clone()),
            None,
        )
        .await
        .map_err(|failure| match failure {
            connect::ConnectFailure::Redirected(_) => {
                connect::ConnectFailure::Failed(redirect::again(&hop))
            }
            connect::ConnectFailure::Mismatch { presented } => {
                connect::ConnectFailure::Failed(redirect::host_mismatch(&hop, &presented))
            }
            failed => failed,
        })?;
        Ok((connected, host, dialer, Some(session_host)))
    };
    let connected = tokio::select! {
        connected = deadline.within(opening) => connected,
        () = stopped(&mut events) => return End::Closed,
    };
    let (connected, target, dialer, session_host) = match connected {
        Ok(Ok(connected)) => connected,
        Ok(Err(connect::ConnectFailure::Mismatch { presented })) => {
            tracing::info!(
                session = %id,
                presented = %salsa_ipc::hex(&presented),
                "the RDP server's certificate isn't its pin"
            );
            return failed(pin_mismatch(&presented));
        }
        Ok(Err(connect::ConnectFailure::Failed(failure))) => return failed(failure),
        // Without session hosts the redirect fails in `follow`: never here.
        Ok(Err(connect::ConnectFailure::Redirected(_))) => {
            return failed(fail(
                FailCode::Internal,
                "an RDS broker's redirect, unfollowed",
            ));
        }
        Err(_) => return failed(open_timeout(false)),
    };
    report_login(id, &target, &connected.login, &emit);
    // A Windows server's logon is pending until its notification.
    let windows = connected.windows;
    if windows {
        let _ = emit.out.send(FromAdapter::Logon { complete: false });
    }
    let mut serve = Serve::new(
        id,
        connected.result,
        inbox,
        emit,
        Seat {
            controller,
            clip,
            drive,
        },
        &target,
        (width, height),
    );
    serve.arc = kept.map(|login| {
        reconnect::Arc::new(
            dialer,
            login,
            session_host,
            target.clone(),
            config_for(&target),
        )
    });
    // Only Windows says when somebody is signed in, and not every host that calls itself Windows:
    // xrdp, a tls target, does too.
    if (tls || !windows)
        && let Some(drive) = &mut serve.drive
    {
        drive.signed_in(Instant::now());
    }
    serve.epoch_by_arc = reconnect;
    serve.agent = agent;
    serve.controls = serve.controls.for_agent(agent);
    // A person's session wants what it opened at; an agent's has no channel.
    if session_display_control(agent) {
        let scale = scale.unwrap_or(disp::DEFAULT_SCALE);
        let (w, h) = serve.desktop;
        serve.disp = Some(disp::Disp::new(
            disp::Size::new(width, height, scale),
            disp::Size::new(w, h, scale),
        ));
        serve.disp_stats();
    }
    // The session's profile, which its re-advertises send too.
    serve.translator = gfx::Translator::with_profile(profile)
        .with_small_cache(agent)
        .with_remotefx(!lean);
    let (reader, writer) = split_tokio_framed(connected.framed);
    let ended = serve
        .run(reader, writer, connected.early, &mut events, &mut deadline)
        .await;
    match ended {
        Ended::Stopped => End::Closed,
        Ended::TargetClosed if serve.opened => {
            tracing::info!(session = %id, "the RDP server closed the connection");
            let _ = serve.emit.out.send(FromAdapter::Exited {
                status: None,
                signal: None,
            });
            End::TargetClosed
        }
        Ended::TargetClosed => failed(fail(
            FailCode::TargetClosed,
            "the RDP server closed the connection before the session opened",
        )),
        Ended::Failed(failure) if serve.opened => {
            tracing::warn!(session = %id, code = failure.0.as_str(), "{}", failure.1);
            let _ = serve.emit.out.send(FromAdapter::Failed {
                code: failure.0,
                message: failure.1,
            });
            End::Failed(failure.0)
        }
        Ended::Failed(failure) => failed(failure),
    }
}

/// The local address of the dialed socket, for the Client Info PDU.
fn local_addr(tcp: &tokio::net::TcpStream) -> Result<std::net::SocketAddr, Failure> {
    tcp.local_addr().map_err(|e| {
        fail(
            FailCode::TargetUnreachable,
            format!("the dialed socket: {e}"),
        )
    })
}

/// Whether a session opens the Display Control channel: a person's does;
/// an agent's keeps the size its observations use.
pub fn session_display_control(agent: bool) -> bool {
    !agent
}

/// The session's DRDYNVC client: the graphics relay (made again each time the host opens the
/// graphics channel again: [`gfx::Relay::factory`]), and for a person's session (`display`) the
/// Display Control channel and, with its sound, `AUDIO_PLAYBACK_DVC` and
/// `AUDIO_PLAYBACK_LOSSY_DVC` ([`sound::SoundDvcs`]), made again each time the host opens them.
/// An agent's session and `salsa rdp probe`'s connection have neither:
/// their desktop keeps the size they opened at, and they take no sound. [`dvc::open`] names each
/// type registered here: the server's data for any other channel is dropped.
pub fn drdynvc(relay: gfx::Relay, display: bool, sound: Option<sound::SoundDvcs>) -> DrdynvcClient {
    let mut drdynvc =
        DrdynvcClient::new().with_dynamic_channel_factory(gfx::CHANNEL_NAME, relay.factory());
    if display {
        drdynvc = drdynvc.with_dynamic_channel(disp::client());
    }
    if let Some(sound) = sound {
        let lossy = sound.clone();
        drdynvc = drdynvc
            .with_dynamic_channel_factory(ironrdp_rdpsnd::client::DVC_CHANNEL_NAME, move || {
                sound.channel()
            })
            .with_dynamic_channel_factory(
                ironrdp_rdpsnd::client::LOSSY_DVC_CHANNEL_NAME,
                move || lossy.lossy_channel(),
            );
    }
    drdynvc
}

/// Waits for a `Stop` (or the end of the queue), dropping anything else: while connecting, no
/// input has anywhere to go.
async fn stopped(events: &mut UnboundedReceiver<Event>) {
    while let Some(event) = events.recv().await {
        if matches!(event, Event::Stop) {
            return;
        }
    }
}

/// A reconnect's new connection, and the edge's events that waited for it.
struct Rejoined {
    framed: ironrdp_tokio::TokioFramed<stage::Stream>,
    early: Vec<(
        Action,
        ironrdp_tokio::bytes::BytesMut,
        Option<ironrdp_core::MonotonicInstant>,
    )>,
    waiting: Vec<Event>,
}

/// Whose input the session takes, and that controller's clipboard.
struct Seat {
    /// The controller's viewer id: its `Detach` releases the input it holds.
    controller: String,
    clip: clip::Clip,
    drive: Option<drive::Drive>,
}

/// The connected session.
struct Serve<'a> {
    id: &'a str,
    stage: Stage,
    inbox: Arc<Mutex<gfx::Inbox>>,
    translator: gfx::Translator,
    cursor: cursor::Cursor,
    /// The controller's pointer and keys, and the keys that wait for the clipboard.
    controls: keys::Controls,
    /// The session's clipboard.
    clip: clip::Clip,
    /// The session's drive, when the target's files setting allows a direction.
    drive: Option<drive::Drive>,
    /// The files the page offers, and the host's reads of them.
    offers: offered::Offers<offered::Reader>,
    /// The loop's turns since a slice of the files that wait was written.
    bulk_turns: u32,
    emit: Emit<Stats>,
    controller: String,
    /// For the `rdp connected` line: the user as given.
    target: RdpTarget,
    requested: (u16, u16),
    opened: bool,
    /// The newest frame every pacer finished, and the edge's queue and its
    /// pacing screen's decode and render time then.
    frames_done: u64,
    queue_bytes: u32,
    render_ms: u16,
    /// What the target was told of its output.
    suppression: suppress::Suppression,
    /// The desktop's size, from the current `Layout`: Suppress Output allows the whole of it.
    desktop: (u16, u16),
    /// The recorder held acks back when they were last looked at.
    recorder_held: bool,
    /// The input that waits for a reactivation's end.
    held_input: Vec<FastPathInputEvent>,
    /// The last pointer output not sent yet: one that came before `Opened`.
    pointer: Option<cursor::Pointer>,
    /// A `NewEpoch` that came during a reactivation, sent when it ends.
    epoch_held: bool,
    /// A person's session's Display Control state; `None` for an agent's.
    disp: Option<disp::Disp>,
    /// A legacy host's display stream, once it drew without the graphics pipeline ([`legacy`]).
    legacy: Option<legacy::Legacy>,
    /// The session stopped reading a legacy host for `salsa frame` and the recorder.
    legacy_held: bool,
    /// An agent's session: its channels, made again at a reconnect.
    agent: bool,
    /// What the session keeps to reconnect by ARC, where it may ([`reconnect`]).
    arc: Option<reconnect::Arc>,
    /// The edge's `NewEpoch`s are ARC reconnects: the host doesn't reset in-channel.
    epoch_by_arc: bool,
    /// A reconnect to make once the step that decided it is done.
    arc_due: Option<reconnect::Why>,
    /// Since a reconnect, until its graphics pipeline confirms: the GFX wait's time holds again.
    rejoining: bool,
    /// The H.264 IDRs forwarded when a non-IDR first frame last reconnected: one more before any
    /// new IDR ends the session, as it does where no reconnect is tried.
    idr_fallback: Option<u64>,
}

impl<'a> Serve<'a> {
    fn new(
        id: &'a str,
        result: ConnectionResult,
        inbox: Arc<Mutex<gfx::Inbox>>,
        emit: Emit<Stats>,
        Seat {
            controller,
            clip,
            drive,
        }: Seat,
        target: &RdpTarget,
        requested: (u16, u16),
    ) -> Self {
        let desktop = (result.desktop_size.width, result.desktop_size.height);
        let mut stage = Stage::new(id, result, clip.max_message());
        stage.autodetect().share(emit.stats.clone());
        Self {
            id,
            inbox,
            translator: gfx::Translator::new(),
            cursor: cursor::Cursor::default(),
            controls: keys::Controls::new(
                input::Input::new(requested.0, requested.1).with_relative(stage.relative_input()),
                stage.unicode_input(),
                emit.stats.keys.clone(),
            )
            .with_layout(emit.stats.keyboard),
            stage,
            clip,
            drive,
            offers: offered::Offers::default(),
            bulk_turns: 0,
            emit,
            controller,
            target: target.clone(),
            requested,
            opened: false,
            frames_done: 0,
            queue_bytes: 0,
            render_ms: 0,
            suppression: suppress::Suppression::default(),
            desktop,
            recorder_held: false,
            held_input: Vec::new(),
            pointer: None,
            epoch_held: false,
            disp: None,
            legacy: None,
            legacy_held: false,
            agent: false,
            arc: None,
            epoch_by_arc: false,
            arc_due: None,
            rejoining: false,
            idr_fallback: None,
        }
    }

    async fn run(
        &mut self,
        mut reader: Reader,
        mut writer: Writer,
        early: Vec<(
            Action,
            ironrdp_tokio::bytes::BytesMut,
            Option<ironrdp_core::MonotonicInstant>,
        )>,
        events: &mut UnboundedReceiver<Event>,
        deadline: &mut crate::pause::Deadline,
    ) -> Ended {
        // Run is called at activation: the graphics channel must start within [`GFX_TIMEOUT`] of
        // it, a pause of the whole VM not counted.
        let mut gfx_deadline = crate::pause::Deadline::after(GFX_TIMEOUT);
        // What came during the connection sequence, first.
        for (action, frame, at) in early {
            if let Err(ended) = self.frame(action, &frame, at, &mut writer).await {
                return ended;
            }
        }
        let mut ack_check = tokio::time::interval(ACK_CHECK);
        ack_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let step = loop {
            // Until `Opened`: the graphics channel within its time of activation, then the
            // first `CapabilitiesConfirm` by the deadline. Both are kept across the loop's turns
            // (`pause::Deadline`), so a frame that ends a turn takes none of their count.
            let opening = !self.opened || self.rejoining;
            let gfx_waited = opening && lock(&self.inbox).channel_id.is_none();
            // A legacy host is read only while its frames are within the window (no acks).
            let legacy_held = self.legacy_holds();
            let step = tokio::select! {
                biased;
                event = events.recv() => match event {
                    Some(event) => self.event(event, &mut writer).await,
                    None => Err(Ended::Stopped),
                },
                frame = stage::read(&mut reader), if !legacy_held && !self.stage.behind() => match frame {
                    Ok((action, frame, at)) => self.frame(action, &frame, at, &mut writer).await,
                    Err(ended) => Err(ended),
                },
                // `FramesDone` is an event; only the recorder's hold has to be looked at again.
                _ = ack_check.tick(), if legacy_held
                    || (self.recorder_held && self.translator.unacked() > 0) => {
                    self.acks(&mut writer).await
                }
                failure = open_expired(deadline, &mut gfx_deadline, gfx_waited), if opening => {
                    Err(Ended::Failed(failure))
                }
                // The clipboard's timers: the keys' wait for an answer, and a text's for a
                // channel that never became ready.
                () = sleep_until_some(self.clip_deadline()) => self.clip_timers(&mut writer).await,
                // The files' timers: bytes that didn't come, and the clipboard's locks.
                () = sleep_until_some(self.files_deadline()) => {
                    self.files_timers(&mut writer).await
                }
                // A re-advertise's confirm that never came.
                () = sleep_until_some(self.confirm_deadline()) => {
                    self.confirm_expired(&mut writer).await
                }
                // Autodetect's RTT answers that wait for the person's link.
                () = sleep_until_some(self.autodetect_due()) => {
                    self.stage.autodetect_due(&mut writer).await
                }
                // A monitor layout the host never answered.
                () = sleep_until_some(self.disp_deadline()) => self.disp_expired(&mut writer).await,
                // A partial sound frame whose next wave didn't come.
                () = sleep_until_some(self.sound_deadline()) => {
                    if let Some(audio) = &self.emit.stats.audio {
                        audio.tick(Instant::now());
                    }
                    Ok(())
                }
                // With nothing else to do, a slice of the files that wait.
                () = std::future::ready(()), if self.stage.bulk_waits() => {
                    self.bulk_turns = BULK_TURNS;
                    Ok(())
                }
            };
            if let Err(ended) = step {
                break ended;
            }
            if let Err(ended) = self.bulk(&mut writer).await {
                break ended;
            }
            // An ARC reconnect: the connection's halves are the new one's from here, its time to
            // the graphics pipeline counted again.
            if let Some(why) = self.arc_due.take() {
                let rejoined = match self.reconnect(why, &mut writer, events, deadline).await {
                    Ok(rejoined) => rejoined,
                    Err(ended) => return ended,
                };
                (reader, writer) = split_tokio_framed(rejoined.framed);
                gfx_deadline = crate::pause::Deadline::after(GFX_TIMEOUT);
                let early = rejoined.early;
                if let Err(ended) = self.rejoined(early, rejoined.waiting, &mut writer).await {
                    break ended;
                }
            }
        };
        if matches!(step, Ended::Stopped) {
            self.disconnect(&mut writer).await;
        }
        step
    }

    /// Writes a slice of the files that wait, when the session has nothing else to do, and every
    /// [`BULK_TURNS`] turns when it always has: a screen that never rests doesn't stop a file.
    async fn bulk(&mut self, writer: &mut Writer) -> Step {
        if !self.stage.bulk_waits() {
            return Ok(());
        }
        self.bulk_turns += 1;
        if self.bulk_turns < BULK_TURNS {
            return Ok(());
        }
        self.bulk_turns = 0;
        self.stage.write_bulk(writer).await?;
        // There may be room for the host's next request now.
        self.files_go(writer).await
    }

    /// The edge's and the recorder's events.
    async fn event(&mut self, event: Event, writer: &mut Writer) -> Step {
        let frozen = self.emit.recorder.as_ref().is_some_and(Recorder::frozen);
        let events = match event {
            Event::Stop => return Err(Ended::Stopped),
            Event::FramesDone {
                frame,
                queue_bytes,
                render_ms,
            } => {
                self.frames_done = self.frames_done.max(frame);
                self.queue_bytes = queue_bytes;
                self.render_ms = render_ms;
                return self.acks(writer).await;
            }
            Event::SuppressOutput(suppress) => {
                self.suppression.want(suppress);
                return self.suppress_output(writer).await;
            }
            Event::NewEpoch => return self.new_epoch(writer).await,
            // A sign-in answer after the round: the account is already in use.
            Event::AuthAnswer { .. } => return Ok(()),
            Event::File(event) => return self.file_event(event, writer).await,
            Event::Link(link) => {
                self.stage.autodetect().set_link(link);
                return Ok(());
            }
            Event::DesktopResize(size) => {
                if let Some(disp) = &mut self.disp {
                    disp.want(size);
                }
                return self.disp_step(writer).await;
            }
            // A frozen recorder drops the controller's text as it does its keys; the edge's clear
            // (an empty text) goes even then: it sends the target nothing new.
            Event::Clipboard(ref clip) if !self.opened || (frozen && !clip::is_clear(clip)) => {
                return Ok(());
            }
            Event::Pointer(_) | Event::Scancode { .. } | Event::KeySym { .. } | Event::Sync(_)
                if frozen || !self.opened =>
            {
                return Ok(());
            }
            Event::Pointer(p) => pointer_input(&mut self.controls, self.emit.recorder.as_ref(), p),
            Event::Scancode { code, down } => self.controls.key(keys::Key::Scancode { code, down }),
            Event::KeySym { keysym, down } => self.controls.key(keys::Key::KeySym { keysym, down }),
            Event::Sync(locks) => self.controls.key(keys::Key::Sync { locks }),
            // A text that comes while keys wait goes after them (`Controls::text`).
            Event::Clipboard(text) => match self.controls.text(text) {
                Some(text) => {
                    let did = self.clip.text(self.stage.cliprdr(), text, Instant::now());
                    return self.clip_did(did, writer).await;
                }
                None => return Ok(()),
            },
            Event::Detach(viewer) if viewer == self.controller => self.controls.release(),
            Event::Detach(_) => return Ok(()),
            Event::Freeze => self.controls.release(),
        };
        self.send_input(events, writer).await
    }

    /// Does what the clipboard decided: its messages to the server, its text and notices to the
    /// edge, and the keys' wait for an advertisement's answer, or its end.
    async fn clip_did(&mut self, did: clip::Did, writer: &mut Writer) -> Step {
        let answered = did.answered;
        self.clip_send(did, writer).await?;
        if answered {
            return self.resume_keys(writer).await;
        }
        Ok(())
    }

    /// Sends what the clipboard decided, and starts the keys' hold if it advertised a text.
    async fn clip_send(&mut self, did: clip::Did, writer: &mut Writer) -> Step {
        if !did.server.is_empty() {
            self.stage.send_clip(did.server, writer).await?;
        }
        for message in did.edge {
            let _ = self.emit.out.send(message);
        }
        if let Some(until) = did.hold_until {
            self.controls.hold(until);
        }
        if let Some(until) = did.drop_paste {
            self.controls.drop_paste(until);
        }
        Ok(())
    }

    /// The keys' hold is over: what waited goes, in order ([`clip::Clip::resume`]).
    async fn resume_keys(&mut self, writer: &mut Writer) -> Step {
        let resumed = self
            .clip
            .resume(&mut self.controls, self.stage.cliprdr(), Instant::now());
        for next in resumed {
            match next {
                clip::Resumed::Keys(keys) => self.send_input(keys, writer).await?,
                clip::Resumed::Clip(did) => self.clip_send(did, writer).await?,
            }
        }
        Ok(())
    }

    /// When the clipboard's next timer is due: the held keys' deadline, or a waiting text's.
    fn clip_deadline(&self) -> Option<tokio::time::Instant> {
        [self.controls.hold_deadline(), self.clip.deadline()]
            .into_iter()
            .flatten()
            .min()
            .map(tokio::time::Instant::from_std)
    }

    /// The clipboard's timers: keys that waited a second for an answer go without one, and a
    /// text that waited two for a channel gets its `unsupported` notice.
    async fn clip_timers(&mut self, writer: &mut Writer) -> Step {
        let now = Instant::now();
        if let Some(notice) = self.clip.tick(now) {
            let _ = self.emit.out.send(notice);
        }
        if self.controls.hold_deadline().is_some_and(|at| at <= now) {
            return self.resume_keys(writer).await;
        }
        Ok(())
    }

    /// Writes input as it arrives, or holds it while the server reactivates.
    async fn send_input(&mut self, events: Vec<FastPathInputEvent>, writer: &mut Writer) -> Step {
        if self.stage.reactivating() {
            self.held_input.extend(events);
            return Ok(());
        }
        for frame in input::encode(&events) {
            write(writer, &frame).await?;
        }
        Ok(())
    }

    /// One PDU from the server.
    async fn frame(
        &mut self,
        action: Action,
        frame: &[u8],
        at: Option<ironrdp_core::MonotonicInstant>,
        writer: &mut Writer,
    ) -> Step {
        let framed = self.stage.frame(action, frame, at, writer).await?;
        if framed.reactivated {
            self.controls.set_unicode(self.stage.unicode_input());
            self.controls
                .input
                .set_relative(self.stage.relative_input());
            // The server forgot a suppressed output: it is told again.
            self.suppression.reactivated();
            self.suppress_output(writer).await?;
            // A NewEpoch that waited for the reactivation's end goes now.
            if std::mem::take(&mut self.epoch_held) {
                self.new_epoch(writer).await?;
            }
            // A legacy host's new desktop: its surface made again at the new size.
            if let (Some(legacy), Some((width, height))) = (&mut self.legacy, framed.desktop) {
                let messages = legacy.resize(width, height).map_err(failed)?;
                let mut batch = Batch::new();
                self.legacy_display(messages, &mut batch);
                self.emit.send(batch.take());
            }
            // The server takes input again: what waited goes now.
            let held = std::mem::take(&mut self.held_input);
            self.send_input(held, writer).await?;
            // And a monitor layout that waited for the end.
            return self.disp_step(writer).await;
        }
        if framed.reactivating {
            return Ok(());
        }
        if framed.logged_on {
            let _ = self.emit.out.send(FromAdapter::Logon { complete: true });
            if let Some(drive) = &mut self.drive {
                drive.signed_in(Instant::now());
            }
        }
        if let Some(cookie) = framed.cookie {
            let _ = self.emit.out.send(FromAdapter::Desk {
                logon: cookie.logon_id,
                keyboard: self.emit.stats.keyboard.unwrap_or(KeyboardLayout::Us),
            });
            if let Some(arc) = &mut self.arc {
                arc.cookie(cookie);
            }
        }
        // What the clipboard channel heard in this PDU, and one too large to read.
        let now = Instant::now();
        if framed.clip_too_large
            && let Some(notice) = self.clip.too_large(now)
        {
            let _ = self.emit.out.send(notice);
        }
        if let Some(cliprdr) = self.stage.cliprdr() {
            let did = self.clip.heard(cliprdr, &self.offers, now);
            self.clip_did(did, writer).await?;
        }
        // And what the drive's did.
        if let Some(drive) = &mut self.drive {
            let did = drive.heard(now);
            self.drive_did(did, writer).await?;
        }
        self.files_go(writer).await?;
        if framed.pointer.is_some() {
            self.pointer = framed.pointer;
        }
        let ended = framed.ended;
        let mut batch = Batch::new();
        let drawn = self.legacy_draw(framed.drawing, framed.drawn, &mut batch);
        let relayed = drawn.and_then(|()| self.relay(&mut batch));
        // The pointer's shape once the session is open: the edge takes no display message
        // before `Opened`, and a shape is sent only when it changes.
        if self.opened
            && let Some(pointer) = self.pointer.take()
            && let Some(shape) = self.cursor.update(&pointer)
        {
            batch.push(&self.emit, translate::cursor(shape));
        }
        self.emit.send(batch.take());
        relayed?;
        if let Some(ended) = ended {
            return Err(ended);
        }
        // The Display Control channel's caps, once, and a layout the rule now allows.
        if let Some(disp) = &mut self.disp
            && !disp.ready()
            && let Some(caps) = self.stage.display_control_caps()
        {
            tracing::info!(session = %self.id, monitors = caps.monitors, area = caps.area, "rdp display control ready");
            disp.caps(caps);
        }
        self.disp_step(writer).await?;
        self.acks(writer).await
    }

    /// Translates what the graphics relay queued, into `batch`. The answers to the edge's
    /// `NewEpoch` go once the batch they follow has gone.
    fn relay(&mut self, batch: &mut Batch) -> Step {
        // A legacy host's session never takes the graphics pipeline: the two don't mix.
        if self.legacy.is_some() {
            let inbox = lock(&self.inbox);
            if inbox.channel_id.is_some() || !inbox.items.is_empty() {
                return Err(Ended::Failed(fail(
                    FailCode::TargetProtocol,
                    "the RDP server opened the graphics pipeline after drawing without it",
                )));
            }
            return Ok(());
        }
        // What was translated before a broken item is still emitted.
        let mut outs = Vec::new();
        let result = gfx::drain(&self.inbox, &mut self.translator, &mut outs);
        self.relayed(outs, batch);
        *lock(&self.emit.stats.gfx) = self.translator.counts.clone();
        // A surface's first H.264 frame that isn't an IDR reconnects by ARC
        // where the session may, once before the next IDR; else it ends the session.
        let idr = self.translator.counts.h264.idr;
        let not_idr = result.is_err() && self.translator.not_idr();
        if reconnect::past_not_idr(not_idr, self.arc.is_some(), idr, self.idr_fallback) {
            self.idr_fallback = Some(idr);
            self.arc_due = Some(reconnect::Why::NotIdr);
            return Ok(());
        }
        result.map_err(failed)
    }

    /// What the translator made, into `batch`: the answers to the edge's `NewEpoch` go once the
    /// batch they follow has gone.
    fn relayed(&mut self, outs: Vec<gfx::Out>, batch: &mut Batch) {
        for out in outs {
            match out {
                gfx::Out::Opened { caps } => self.open(gfx::version_name(caps), batch),
                gfx::Out::Confirmed { caps } => {
                    tracing::info!(session = %self.id, gfx = gfx::version_name(caps), "rdp gfx confirmed again");
                    self.rejoining = false;
                }
                gfx::Out::EpochAnswer { started } => {
                    self.emit.send(batch.take());
                    tracing::info!(session = %self.id, started, "rdp epoch answered");
                    self.answer_epoch(started);
                }
                gfx::Out::Display(m) => self.display(&m, batch),
                // RemoteFX inside GFX: what came before goes first, then `Legacy`, so the edge
                // serves the session as V before the first payload only `salsa frame` draws.
                gfx::Out::FramedOnly => {
                    self.emit.send(batch.take());
                    tracing::info!(session = %self.id, "rdp gfx sends RemoteFX: served as V");
                    let _ = self.emit.out.send(FromAdapter::Legacy);
                }
            }
        }
    }

    /// One display message into `batch`: a `Layout` is the desktop's new size.
    fn display(&mut self, m: &DisplayMessage, batch: &mut Batch) {
        if let DisplayMessage::Layout { width, height } = *m {
            self.controls.input.resize(width, height);
            self.desktop = (width, height);
            if let Some(disp) = &mut self.disp {
                disp.layout(width, height);
            }
        }
        batch.push(&self.emit, translate::display(m));
    }

    /// A legacy host's display messages into `batch`, and its counts to the stats.
    fn legacy_display(&mut self, messages: Vec<DisplayMessage>, batch: &mut Batch) {
        for m in &messages {
            self.display(m, batch);
        }
        *lock(&self.emit.stats.legacy) = self.legacy.as_ref().map(|l| l.counts.clone());
    }

    /// A PDU's drawing updates ([`legacy`]). The first, before the graphics pipeline opened, makes
    /// the session a legacy host's: the edge hears `Legacy`, then `Opened`, then the epoch. In a
    /// session whose pipeline opened (or is opening) they are dropped: the pipeline draws.
    fn legacy_draw(&mut self, drawing: bool, drawn: Vec<legacy::Drawn>, batch: &mut Batch) -> Step {
        if !drawing {
            return Ok(());
        }
        if self.legacy.is_none() {
            if self.opened || lock(&self.inbox).channel_id.is_some() {
                tracing::debug!(session = %self.id, drawn = drawn.len(), "rdp drawing outside the graphics pipeline dropped");
                return Ok(());
            }
            let (width, height) = self.desktop;
            let (legacy, start) = legacy::Legacy::start(width, height).map_err(failed)?;
            self.legacy = Some(legacy);
            self.emit.send(batch.take());
            let _ = self.emit.out.send(FromAdapter::Legacy);
            self.open("none", batch);
            self.legacy_display(start, batch);
        }
        let legacy = self.legacy.as_mut().expect("made above");
        let messages = legacy.draw(drawn).map_err(failed)?;
        self.legacy_display(messages, batch);
        Ok(())
    }

    /// Whether a legacy host waits for `salsa frame` and the recorder: more than
    /// [`legacy::WINDOW`] frames not done, or the recorder over its hold. Each start of a wait is
    /// counted.
    fn legacy_holds(&mut self) -> bool {
        let Some(legacy) = &mut self.legacy else {
            return false;
        };
        let recorder_ok = self
            .emit
            .recorder
            .as_ref()
            .is_none_or(|r| r.pending_bytes() < RECORDER_HOLD);
        let held = !recorder_ok || legacy.frame() > self.frames_done + legacy::WINDOW;
        if held && !self.legacy_held {
            legacy.counts.held += 1;
            *lock(&self.emit.stats.legacy) = Some(legacy.counts.clone());
        }
        self.legacy_held = held;
        held
    }

    /// The session opens: `Opened`, before any display message. `gfx` is the confirmed version of
    /// the graphics pipeline, `none` for a legacy host.
    fn open(&mut self, gfx: &'static str, batch: &mut Batch) {
        // What came before (the cursor) goes first; `Opened` precedes the epoch.
        self.emit.send(batch.take());
        if let Some(r) = &self.emit.recorder {
            r.event(Instant::now(), serde_json::json!({"event": "opened"}));
        }
        let _ = self.emit.out.send(FromAdapter::Opened);
        self.opened = true;
        // An RDP client's pointer is the system default until the server sends one: the shadow
        // server, for one, sends a shape only when it changes.
        if self.pointer.is_none() {
            self.pointer = Some(cursor::Pointer::Default);
        }
        let t = &self.target;
        let user = if t.domain.is_empty() {
            t.user.clone()
        } else {
            format!("{}\\{}", t.domain, t.user)
        };
        tracing::info!(
            session = %self.id,
            host = %t.host,
            port = t.port,
            user = %user,
            gfx,
            requested = %format!("{}x{}", self.requested.0, self.requested.1),
            "rdp connected"
        );
    }

    /// Sends the acks that may go now.
    async fn acks(&mut self, writer: &mut Writer) -> Step {
        let recorder_ok = self
            .emit
            .recorder
            .as_ref()
            .is_none_or(|r| r.pending_bytes() < RECORDER_HOLD);
        self.recorder_held = !recorder_ok;
        // A legacy host's frame markers, on the io channel.
        if let Some(legacy) = &mut self.legacy {
            if self.stage.reactivating() {
                return Ok(());
            }
            let ids = legacy.take_acks(self.frames_done, recorder_ok);
            if ids.is_empty() {
                return Ok(());
            }
            *lock(&self.emit.stats.legacy) = Some(legacy.counts.clone());
            let encoded = self.stage.encode_frame_acks(&ids)?;
            return write(writer, &encoded).await;
        }
        let acks = self.translator.take_acks(
            self.frames_done,
            self.queue_bytes,
            self.render_ms,
            recorder_ok,
        );
        if acks.is_empty() {
            return Ok(());
        }
        let Some(channel_id) = lock(&self.inbox).channel_id else {
            return Ok(());
        };
        let encoded = self.stage.encode_gfx(channel_id, acks)?;
        *lock(&self.emit.stats.gfx) = self.translator.counts.clone();
        write(writer, &encoded).await
    }

    /// The edge's `NewEpoch`: a `CapabilitiesAdvertise` on the graphics
    /// channel, or `EpochAnswer{started: false}` at once when the pipeline isn't open or a
    /// re-advertise of ours waits for its answer.
    async fn new_epoch(&mut self, writer: &mut Writer) -> Step {
        // During a reactivation nothing goes to the graphics channel: it waits for the end, so
        // that a transient state never marks the host as one that doesn't reset.
        if self.stage.reactivating() {
            self.epoch_held = true;
            return Ok(());
        }
        // A reconnect's new pipeline that hasn't confirmed yet: its confirm answers this too.
        if self.rejoining && self.translator.ask_at_confirm() {
            return Ok(());
        }
        // A host that doesn't reset in-channel: an ARC reconnect, once the session is open on
        // the graphics pipeline.
        if self.epoch_by_arc {
            if !self.opened || self.legacy.is_some() || self.arc.is_none() {
                self.answer_epoch(false);
            } else {
                self.arc_due = Some(reconnect::Why::Epoch);
            }
            return Ok(());
        }
        let profile = self.translator.profile();
        let readvertised = readvertise(
            &self.inbox,
            &mut self.translator,
            &mut self.stage,
            profile,
            Instant::now(),
        )?;
        let Some(encoded) = readvertised else {
            self.answer_epoch(false);
            return Ok(());
        };
        tracing::info!(session = %self.id, "rdp re-advertise");
        *lock(&self.emit.stats.gfx) = self.translator.counts.clone();
        write(writer, &encoded).await
    }

    /// Sends the monitor layout the Display Control rule allows now, if any.
    async fn disp_step(&mut self, writer: &mut Writer) -> Step {
        let reactivating = self.stage.reactivating();
        // An agent's session has no channel: nothing to send, nor to copy to the stats.
        let Some(disp) = self.disp.as_mut() else {
            return Ok(());
        };
        let Some(size) = disp.next(reactivating, Instant::now()) else {
            self.disp_stats();
            return Ok(());
        };
        tracing::info!(
            session = %self.id,
            size = %format!("{}x{}", size.width, size.height),
            scale = size.scale,
            "rdp display layout"
        );
        let encoded = self.stage.encode_display_layout(size)?;
        self.disp_stats();
        write(writer, &encoded).await
    }

    /// When the next autodetect answer that waits for the person's link is due.
    fn autodetect_due(&self) -> Option<tokio::time::Instant> {
        self.stage
            .autodetect_next()
            .map(tokio::time::Instant::from_std)
    }

    /// When the monitor layout in flight times out.
    fn disp_deadline(&self) -> Option<tokio::time::Instant> {
        self.disp
            .as_ref()
            .and_then(disp::Disp::deadline)
            .map(tokio::time::Instant::from_std)
    }

    /// No `ResetGraphics` in 5 s: the flight ends unanswered, and the newest may go.
    async fn disp_expired(&mut self, writer: &mut Writer) -> Step {
        if let Some(disp) = &mut self.disp
            && disp.expire(Instant::now())
        {
            tracing::info!(session = %self.id, "rdp display layout unanswered");
        }
        self.disp_step(writer).await
    }

    /// The dev stats' copy of the Display Control state.
    fn disp_stats(&self) {
        *lock(&self.emit.stats.disp) = self.disp.clone();
    }

    /// When a partial sound frame goes out filled with silence.
    fn sound_deadline(&self) -> Option<tokio::time::Instant> {
        self.emit
            .stats
            .audio
            .as_ref()
            .and_then(sound::Audio::deadline)
            .map(tokio::time::Instant::from_std)
    }

    /// When the re-advertise that waits for its confirm times out.
    fn confirm_deadline(&self) -> Option<tokio::time::Instant> {
        self.translator
            .confirm_deadline()
            .map(tokio::time::Instant::from_std)
    }

    /// No confirm in 5 s: the edge hears `started: false`, and the held frames' acks go.
    async fn confirm_expired(&mut self, writer: &mut Writer) -> Step {
        if self.translator.confirm_expired(Instant::now()) {
            tracing::info!(session = %self.id, "rdp re-advertise unconfirmed");
            self.answer_epoch(false);
        }
        self.acks(writer).await
    }

    /// The answer to the edge's `NewEpoch`.
    fn answer_epoch(&self, started: bool) {
        let _ = self.emit.out.send(FromAdapter::EpochAnswer { started });
    }

    /// Tells the target the output state the edge wants, if it takes Suppress Output and doesn't
    /// have it; nothing during a reactivation, whose end sends it.
    async fn suppress_output(&mut self, writer: &mut Writer) -> Step {
        if self.stage.reactivating() {
            return Ok(());
        }
        let supported = self.stage.suppress_output_support();
        if let Some(pdu) = self.suppression.next(supported, self.desktop) {
            tracing::debug!(session = %self.id, suppress = pdu.desktop_rect.is_none(), "suppress output");
            let encoded = self.stage.encode_suppress_output(pdu)?;
            write(writer, &encoded).await?;
        }
        self.suppression.record(&mut self.translator.counts);
        *lock(&self.emit.stats.gfx) = self.translator.counts.clone();
        Ok(())
    }

    /// An ARC reconnect ([`reconnect`]): the connection ends as a client's disconnect does, and a
    /// new one is made with the session's channels, at the desktop's size. Meanwhile a `Stop` ends
    /// the session, the controller's input is dropped (its keys were released, and there is no
    /// connection to send it on), and the edge's other events wait for the new connection; a
    /// `NewEpoch` among them is answered by its `Epoch`.
    async fn reconnect(
        &mut self,
        why: reconnect::Why,
        writer: &mut Writer,
        events: &mut UnboundedReceiver<Event>,
        deadline: &mut crate::pause::Deadline,
    ) -> Step<Rejoined> {
        let Some(arc) = &self.arc else {
            return Err(Ended::Failed(fail(
                FailCode::Internal,
                "a reconnect with no login kept",
            )));
        };
        tracing::info!(session = %self.id, why = why.as_str(), cookie = arc.has_cookie(), "rdp auto-reconnect");
        self.disconnect(writer).await;
        *lock(&self.inbox) = gfx::Inbox::default();
        let did = self.clip.reconnected(&mut self.offers, Instant::now());
        for message in did.edge {
            let _ = self.emit.out.send(message);
        }
        self.drive_reconnects();
        let channels = self.channels();
        let size = self.desktop;
        *deadline = crate::pause::Deadline::after(OPEN_TIMEOUT);
        let arc = self.arc.as_mut().expect("looked at above");
        let mut waiting = Vec::new();
        let mut asked = why == reconnect::Why::Epoch;
        let connected = {
            let connecting = deadline.within(arc.connect(size, channels));
            tokio::pin!(connecting);
            loop {
                tokio::select! {
                    connected = &mut connecting => break connected,
                    event = events.recv() => match event {
                        None | Some(Event::Stop) => return Err(Ended::Stopped),
                        Some(Event::NewEpoch) => asked = true,
                        Some(
                            Event::Pointer(_)
                            | Event::Scancode { .. }
                            | Event::KeySym { .. }
                            | Event::Sync(_)
                            | Event::Clipboard(_),
                        ) => {}
                        Some(event) => waiting.push(event),
                    },
                }
            }
        };
        let connected = match connected {
            Ok(Ok(connected)) => connected,
            Ok(Err(failure)) => return Err(Ended::Failed(failure)),
            Err(_) => return Err(Ended::Failed(open_timeout(false))),
        };
        // The old pipeline's state goes; the new one's confirm is the `Epoch`.
        let mut outs = Vec::new();
        self.translator.reconnected(asked, &mut outs);
        let mut batch = Batch::new();
        self.relayed(outs, &mut batch);
        self.emit.send(batch.take());
        *lock(&self.emit.stats.gfx) = self.translator.counts.clone();
        let connect::Connected {
            framed,
            result,
            early,
            ..
        } = connected;
        self.desktop = (result.desktop_size.width, result.desktop_size.height);
        // The person's link, which the edge told the old stage's autodetect, holds for the new.
        let link = lock(&self.emit.stats.autodetect).link;
        let mut stage = Stage::new(self.id, result, self.clip.max_message());
        stage.autodetect().share(self.emit.stats.clone());
        stage.autodetect().set_link(link);
        self.stage = stage;
        self.controls.set_unicode(self.stage.unicode_input());
        self.controls
            .input
            .set_relative(self.stage.relative_input());
        self.controls.input.resize(self.desktop.0, self.desktop.1);
        if let Some(disp) = &mut self.disp {
            disp.layout(self.desktop.0, self.desktop.1);
        }
        // The new connection's server knows nothing of a suppressed output.
        self.suppression.reactivated();
        self.held_input.clear();
        self.epoch_held = false;
        self.rejoining = true;
        tracing::info!(session = %self.id, size = %format!("{}x{}", self.desktop.0, self.desktop.1), "rdp reconnected");
        Ok(Rejoined {
            framed,
            early,
            waiting,
        })
    }

    /// The new connection's first PDUs, the events that waited for it, and the output state the
    /// edge wants.
    async fn rejoined(
        &mut self,
        early: Vec<(
            Action,
            ironrdp_tokio::bytes::BytesMut,
            Option<ironrdp_core::MonotonicInstant>,
        )>,
        waiting: Vec<Event>,
        writer: &mut Writer,
    ) -> Step {
        for (action, frame, at) in early {
            self.frame(action, &frame, at, writer).await?;
        }
        for event in waiting {
            self.event(event, writer).await?;
        }
        self.suppress_output(writer).await
    }

    /// The session's channels, for a new connection: the graphics relay into the same inbox,
    /// Display Control and sound for a person's session, and the clipboard.
    fn channels(&self) -> connect::Channels {
        let audio = self.emit.stats.audio.as_ref();
        connect::Channels {
            drdynvc: drdynvc(
                gfx::Relay::new(self.inbox.clone())
                    .with_profile(self.translator.profile())
                    .with_small_cache(self.agent),
                session_display_control(self.agent),
                audio.map(sound::Audio::dvc_channels),
            ),
            cliprdr: self.clip.processor(),
            rdpsnd: audio.map(sound::Audio::channel),
            drive: self
                .drive
                .as_ref()
                .map(|d| d.channel(connect::session_code(self.id))),
        }
    }

    /// The session's end: release what the controller holds, then a graceful disconnect.
    async fn disconnect(&mut self, writer: &mut Writer) {
        let release = if self.opened {
            self.controls.release()
        } else {
            Vec::new()
        };
        self.stage.disconnect(writer, &release).await;
    }
}

/// The `CapabilitiesAdvertise` that asks the host for an in-channel reset
/// ([`gfx::Translator::readvertise`]), as bytes for the server; `None` while the graphics channel
/// isn't open or the translator can't take one. The session's `NewEpoch` and the probe's
/// `--epoch` both send it.
///
/// It advertises `profile`'s capability sets: the translator's own for the session, the probe's
/// `--epoch-profile` for the probe.
fn readvertise(
    inbox: &Mutex<gfx::Inbox>,
    translator: &mut gfx::Translator,
    stage: &mut Stage,
    profile: gfx::GfxProfile,
    now: Instant,
) -> Step<Option<Vec<u8>>> {
    let Some(channel_id) = lock(inbox).channel_id else {
        return Ok(None);
    };
    let Some(pdu) = translator.readvertise_as(profile, now) else {
        return Ok(None);
    };
    stage.encode_gfx(channel_id, [pdu]).map(Some)
}

/// A broken stream's end: its code and detail. The display stream's `target_unsupported` is
/// what the host draws with, which the person who opens it is told (`salsa_ipc::unsupported`):
/// not the NLA a refused sign-in needs.
fn failed(broken: gfx::Broken) -> Ended {
    let detail = if broken.code == FailCode::TargetUnsupported {
        salsa_ipc::unsupported(salsa_ipc::UNSUPPORTED_DRAWING, &broken.detail)
    } else {
        broken.detail
    };
    Ended::Failed((broken.code, detail))
}

/// Sleeps until `at`, or forever.
async fn sleep_until_some(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod drive_tests;

#[cfg(test)]
mod open_tests;
