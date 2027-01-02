//! `salsa adapter`: one process per session, started by the supervisor when the edge asks
//! (`salsa_edge::session`).
//!
//! The edge's first message says what the session is: an SSH terminal (`Open`, this module), an
//! agent's SSH session of jobs (`OpenExec`, `exec`), a VNC or an RDP desktop (`OpenVnc`, [`vnc`];
//! `OpenRdp`, [`rdp`]), or one fetch of what a host presents for its trust (`Fetch`, [`fetch`]).
//!
//! It is the only process that holds the session's credential. For SSH, after its sandbox it
//! makes an Ed25519 key that never leaves its memory, and the edge has it certified (`certs`);
//! it logs in with the certificate only once the target's host key is trusted (`hostkey`). A
//! desktop's credentials come in its open. It reads no file. It talks to the edge over its
//! inherited fd 3 (`salsa_ipc`), gets its target connection from the dialer over fd 4 and never
//! opens one itself, never writes to stdout, and dies with the supervisor (`PR_SET_PDEATHSIG`).
//!
//! Inside an SSH terminal's adapter, four activities run independently, so a stall in one
//! direction never blocks the other:
//! - an IPC reader thread: keys, pastes, mouse events and focus changes go on the engine's input
//!   lane, which it drains before each piece of output it feeds, so input never queues behind
//!   output; other messages go to the engine's channel; `Shutdown` stops the session;
//! - the engine thread (`engine`): the authoritative terminal, which encodes input from its live
//!   state and answers queries, the side-effect policy, and each viewer's diffs and pacing;
//! - an IPC writer thread, which drains an unbounded queue of messages for the edge;
//! - the SSH session on a single-threaded tokio runtime. Its reader hands PTY output to the
//!   engine without ever waiting, so a slow viewer never slows the SSH channel.

use std::os::fd::OwnedFd;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use russh::client::{self, Handle};
use russh::keys::PublicKeyOrCertificate;
use russh::{ChannelMsg, Disconnect, Sig};
use salsa_ipc::dial::{DialError, DialReply, DialRequest};
// `crate::pause`: the timeouts a pause of the whole VM doesn't spend, shared with the edge.
use salsa_ipc::pause;
use salsa_ipc::{
    self as ipc, FailCode, FromAdapter, InheritedIpc, IpcSocket, SshTarget, ToAdapter,
    WebSocketTransport,
};
use salsa_term::{KeyAction, KeyEvent, MouseAction, MouseButton, MouseEvent};
use tokio::sync::mpsc;

use certs::{Answer, Exchange, SessionKey};

mod certs;
pub mod clip_html;
pub mod clip_image;
mod clipnote;
pub mod engine;
mod exec;
pub mod fetch;
mod files;
pub mod fs;
pub mod history;
pub mod hostkey;
pub mod login;
pub mod mask;
pub mod policy;
pub mod probe;
mod proxmox;
pub mod rdp;
pub mod recorder;
pub mod redact;
pub mod sandbox;
pub mod script;
pub mod sftp;
mod tape;
pub mod vnc;
pub mod window;
mod winrelay;
pub mod ws;
mod xrelay;

use engine::{Engine, EngineMsg, Input, InputLane, Outputs, Pacing};
use recorder::{End, Recorder};

/// How long the SSH handshake may take, a pause of the adapter not counted (`pause`).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the dialer may take to answer `Dial`: its own 10 s, and some, a pause of the adapter
/// not counted (`pause`).
const DIAL_TIMEOUT: Duration = Duration::from_secs(12);
/// The dial socket to the dialer.
const DIAL_FD: i32 = 4;
/// The session's recording file, with `--recording`.
const RECORDING_FD: i32 = 5;
/// How long closing the session may take after `Shutdown`. The adapter must exit within 2 s.
pub(crate) const SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(1000);
/// SSH keepalives: one after 15 s of silence, and the session fails after 3 unanswered.
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
const KEEPALIVE_MAX: usize = 3;
/// Each channel's SSH window: how much output the target may send ahead of the adapter (russh's
/// default is 2 MiB). It bounds what is still to come after Ctrl-C when the adapter can't keep up,
/// as under a class's `cpu_percent`: `yes` at 20% of a CPU showed its prompt 0.7–0.9 s
/// after Ctrl-C, against 1.9–3.2 s with 2 MiB. 512 KiB is still 10 MB/s at a 50 ms round trip.
/// russh grants window as it receives, so it bounds the output still to come only because the
/// reader stops when the engine is behind (`engine::Backlog`).
const SSH_WINDOW: u32 = 512 * 1024;
/// The terminal type of the PTY request.
const TERM: &str = "xterm-256color";

/// The adapter's command line, after `salsa adapter`.
#[derive(Debug, Clone)]
pub struct Args {
    /// The session id, for logs.
    pub session: String,
    /// The supervisor's pid. The adapter exits at once if its parent is already someone else.
    pub parent: u32,
    /// `--recording`: fd 5 is the session's recording, open for appending.
    pub recording: bool,
}

/// Runs the adapter to completion.
pub fn main(args: Args) -> ExitCode {
    // Die with the supervisor, and hold only fds 0–4: stdio (stderr is a pipe to the edge), the
    // IPC socket at 3, and the dial socket at 4; and with `--recording`, the recording at 5.
    let owned: &[i32] = if args.recording {
        &[DIAL_FD, RECORDING_FD]
    } else {
        &[DIAL_FD]
    };
    let mut inherited = vec![InheritedIpc::FD];
    inherited.extend_from_slice(owned);
    if let Err(e) = ipc::inherit::start(args.parent, &inherited) {
        eprintln!("salsa adapter: {e}");
        return ExitCode::FAILURE;
    }
    // Before the sandbox, whose seccomp filter kills pidfd_getfd. The IPC socket keeps its
    // number, for the blocking `InheritedIpc`.
    let (dial, recording) = match ipc::inherit::claim(owned) {
        Ok(mut fds) => {
            let recording = (fds.len() > 1).then(|| fds.remove(1));
            (fds.remove(0), recording)
        }
        Err(e) => {
            eprintln!("salsa adapter: taking the inherited fds: {e}");
            return ExitCode::FAILURE;
        }
    };
    init_logging();
    // Before the sandbox: what fd 5 is.
    let recording = recording.map(recorder::check_fd);
    // Before the sandbox, after which nothing under /proc opens.
    salsa_sandbox::pss::open();
    match run(&args, dial, recording) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(session = %args.session, "{e:#}");
            ExitCode::FAILURE
        }
    }
}

/// Logs go to stderr, which the edge reads and tags with the session id. No timestamps: the
/// edge adds its own.
fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .without_time()
        .with_target(false)
        .init();
}

/// What the IPC reader thread tells the session.
enum Control {
    /// `Shutdown`, or the edge closed the socket.
    Stop,
}

/// What the SSH writer task writes.
#[derive(Debug)]
enum SshInput {
    Data(Vec<u8>),
    Resize { cols: u16, rows: u16 },
}

fn run(args: &Args, dial: OwnedFd, recording: Option<Result<std::fs::File, String>>) -> Result<()> {
    let ipc = InheritedIpc::fd3();
    ipc.hello().context("the IPC handshake")?;
    let mut first = match ipc.recv::<ToAdapter>()? {
        Some(
            open @ (ToAdapter::Open { .. }
            | ToAdapter::OpenExec { .. }
            | ToAdapter::OpenVnc { .. }
            | ToAdapter::OpenRdp { .. }
            | ToAdapter::OpenFiles { .. }
            | ToAdapter::Fetch { .. }),
        ) => open,
        Some(ToAdapter::Shutdown) | None => return Ok(()),
        Some(other) => {
            anyhow::bail!("expected an Open, OpenFiles or Fetch, got {other:?}")
        }
    };
    // It records exactly when it has fd 5 and `Open.recording` (or `OpenExec.recording`); any
    // mismatch fails the session.
    let setup = match &mut first {
        ToAdapter::Open { recording, .. }
        | ToAdapter::OpenExec { recording, .. }
        | ToAdapter::OpenVnc { recording, .. }
        | ToAdapter::OpenRdp { recording, .. } => recording.take(),
        _ => None,
    };
    let recording = match (recording, setup) {
        (None, None) => None,
        (Some(Ok(file)), Some(setup)) => Some((file, setup)),
        (fd, setup) => {
            let message = match fd {
                Some(Err(e)) => e,
                Some(Ok(_)) => "fd 5 is a recording, but the open has no recording".into(),
                None => "the open has a recording, but there is no fd 5".into(),
            };
            drop(setup);
            tracing::error!(session = %args.session, "the recording: {message}");
            let _ = ipc.send(&FromAdapter::Failed {
                code: FailCode::Internal,
                message: format!("the recording: {message}"),
            });
            return Ok(());
        }
    };
    // The sandbox, while this is the only thread: before any thread starts, before the dial,
    // and before the session key exists.
    if !sandbox(&args.session, ipc) {
        return Ok(());
    }
    // A fetch holds no key and no credential; it answers once and exits.
    if let ToAdapter::Fetch { kind, host, port } = first {
        return fetch::run(&args.session, ipc, kind, &host, port, dial);
    }
    if let ToAdapter::OpenFiles { source } = first {
        return files::connection::run(&args.session, ipc, source, dial);
    }
    // A desktop session holds no SSH key.
    if let ToAdapter::OpenVnc {
        target,
        viewer_id,
        password,
        agent,
        websocket,
        clipboard,
        ..
    } = first
    {
        let open = vnc::OpenVnc {
            target,
            controller: viewer_id,
            password,
            agent,
            websocket,
            clipboard,
        };
        return vnc::run(args, ipc, open, dial, recording);
    }
    if let ToAdapter::OpenRdp {
        target,
        viewer_id,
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
        audio,
        audio_aac,
        lean,
        reconnect,
        ..
    } = first
    {
        let open = rdp::OpenRdp {
            target,
            controller: viewer_id,
            credentials,
            login,
            width,
            height,
            clipboard,
            files,
            agent,
            // An agent's session is always Text, whatever it was sent.
            profile: if agent {
                salsa_ipc::GfxProfile::Text
            } else {
                profile
            },
            keyboard,
            // And with no scale.
            scale: if agent { None } else { scale },
            session_hosts,
            audio,
            audio_aac,
            lean,
            reconnect,
        };
        return rdp::run(args, ipc, open, dial, recording);
    }
    // The session key, made after the sandbox: only this process's memory ever holds it.
    let key = match SessionKey::new() {
        Ok(key) => key,
        Err(e) => {
            tracing::error!(session = %args.session, "{e}");
            let _ = ipc.send(&FromAdapter::Failed {
                code: FailCode::Internal,
                message: e,
            });
            return Ok(());
        }
    };
    if let ToAdapter::OpenExec {
        target,
        job_ttl_s,
        max_sessions,
        sudo_path,
        secrets,
        password,
        websocket,
        ..
    } = first
    {
        let open = exec::OpenExec {
            target,
            ttl_s: job_ttl_s,
            max_sessions,
            sudo_path,
            secrets,
            password,
            websocket,
        };
        return exec::run(args, ipc, open, dial, key, recording);
    }
    let ToAdapter::Open {
        target,
        cols,
        rows,
        viewer_id: controller,
        appearance,
        policy,
        password,
        prompt_timeout_s,
        watch,
        websocket,
        ..
    } = first
    else {
        unreachable!("matched as Open or OpenExec: {first:?}");
    };
    // A watch session's job id is checked before anything uses it.
    if let Some(job) = &watch
        && !salsa_ipc::valid_job_id(job)
    {
        return Err(anyhow::anyhow!("Open.watch isn't a job id"));
    }

    // Unbounded queues: nothing that reads the PTY or runs the engine ever waits on the edge.
    // Pacing bounds what the engine queues for each viewer. The engine's own queue is bounded in
    // bytes of PTY output by `backlog` (`engine::Backlog`): the SSH reader waits on the engine.
    let (out_tx, out_rx) = std::sync::mpsc::channel::<FromAdapter>();
    let (input_tx, input_rx) = mpsc::unbounded_channel::<SshInput>();
    let (engine_tx, engine_rx) = std::sync::mpsc::channel::<EngineMsg>();
    let (control_tx, control_rx) = mpsc::channel::<Control>(1);
    let (certs_tx, certs_rx) = mpsc::unbounded_channel::<Answer>();
    let exchange = Exchange::new(key, out_tx.clone(), certs_rx);
    let (answers_tx, answers_rx) = mpsc::unbounded_channel::<(u32, ipc::Answers)>();
    let (files_tx, files_rx) = mpsc::unbounded_channel::<files::Step>();
    let login = login::Login {
        password,
        prompts: Some(login::Relay::new(
            out_tx.clone(),
            answers_rx,
            Duration::from_secs(prompt_timeout_s.into()),
        )),
    };
    let lane = Arc::new(InputLane::default());
    let backlog = Arc::new(engine::Backlog::default());
    let writer = std::thread::Builder::new()
        .name("ipc-writer".into())
        .spawn(move || ipc_writer(ipc, out_rx))?;
    // The recorder's threads start after the sandbox, as every other thread does.
    let (recorder, recorded) = match recording {
        Some((file, setup)) => {
            let (edge, stop) = (out_tx.clone(), control_tx.clone());
            let hooks = recorder::Hooks {
                edge: Box::new(move |m| {
                    let _ = edge.send(m);
                }),
                stop: Box::new(move || {
                    let _ = stop.try_send(Control::Stop);
                }),
            };
            let (recorder, done) = Recorder::start(&args.session, file, setup, hooks)?;
            (Some(recorder), Some(done))
        }
        None => (None, None),
    };
    {
        let (out, pty, lane) = (out_tx.clone(), input_tx.clone(), lane.clone());
        let engine_backlog = backlog.clone();
        let engine_recorder = recorder.clone();
        let watching = watch.is_some();
        let appearance = term_appearance(appearance);
        let policy = salsa_term::Policy {
            clipboard_write: policy.clipboard_write,
            hyperlink_schemes: policy.hyperlink_schemes,
        };
        std::thread::Builder::new()
            .name("engine".into())
            .spawn(move || {
                // However the engine ends, or fails to start, the reader stops waiting on it.
                struct Closer(Arc<engine::Backlog>);
                impl Drop for Closer {
                    fn drop(&mut self) {
                        self.0.close();
                    }
                }
                let closer = Closer(engine_backlog);
                let outputs = Outputs {
                    edge: Box::new(move |m| {
                        let _ = out.send(m);
                    }),
                    pty: Box::new(move |data| {
                        let _ = pty.send(SshInput::Data(data));
                    }),
                };
                let engine = Engine::new(
                    (cols, rows),
                    controller,
                    appearance,
                    policy,
                    Pacing::default(),
                    lane,
                    outputs,
                );
                let engine = engine
                    .map(|e| if watching { e.watching() } else { e })
                    .map(|e| e.with_backlog(closer.0.clone()));
                match engine {
                    Ok(engine) => engine::run(engine.with_recorder(engine_recorder), engine_rx),
                    Err(e) => tracing::error!("starting the terminal engine: {e}"),
                }
            })?;
    }
    {
        let (engine, out) = (engine_tx.clone(), out_tx.clone());
        let recorder = recorder.clone();
        std::thread::Builder::new()
            .name("ipc-reader".into())
            .spawn(move || {
                ipc_reader(
                    ipc, &lane, input_tx, engine, out, certs_tx, answers_tx, control_tx, recorder,
                    files_tx,
                );
            })?;
    }

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let session_recorder = recorder.clone();
    // A Proxmox console's terminal has no SSH in it: the login and the certificates go unused.
    let console = websocket.as_ref().and_then(proxmox::console_of);
    let result = match (console, websocket) {
        (Some((_, console)), Some(transport)) => runtime.block_on(proxmox::terminal(
            &args.session,
            dial,
            transport,
            &console,
            (cols, rows),
            proxmox::Session {
                recorder: session_recorder,
                out: out_tx,
                input: input_rx,
                engine: engine_tx,
                backlog,
                control: control_rx,
                files: files_rx,
            },
        )),
        (_, websocket) => runtime.block_on(session(
            &args.session,
            session_recorder,
            target,
            (dial, websocket),
            exchange,
            login,
            (cols, rows),
            watch,
            out_tx,
            input_rx,
            (engine_tx, backlog),
            control_rx,
            files_rx,
        )),
    };
    // Don't wait for russh's background tasks: the session is over.
    runtime.shutdown_timeout(Duration::from_millis(100));
    // The session sent the recording's end on every way out. The final segment is written
    // within FINAL_WRITE.
    if let (Some(recorder), Some(done)) = (recorder, recorded) {
        drop(recorder);
        let _ = done.recv_timeout(recorder::FINAL_WRITE + Duration::from_millis(200));
    }
    // Every message queued for the edge, such as `Exited`, goes out before the process exits.
    let _ = writer.join();
    result
}

/// Applies the sandbox and logs it. If it fails, tells the edge and returns false: the adapter
/// must exit without touching its target.
fn sandbox(session: &str, ipc: InheritedIpc) -> bool {
    match sandbox::profile().and_then(|p| p.apply()) {
        Ok(applied) => {
            applied.log(Some(session));
            true
        }
        Err(e) => {
            tracing::error!(session, "the sandbox: {e}");
            let _ = ipc.send(&FromAdapter::Failed {
                code: FailCode::Internal,
                message: format!("the sandbox: {e}"),
            });
            false
        }
    }
}

/// Sends queued messages to the edge until the queue closes or the edge goes away.
pub(crate) fn ipc_writer(ipc: InheritedIpc, out: std::sync::mpsc::Receiver<FromAdapter>) {
    let mut next = out.recv().ok();
    while let Some(message) = next.take() {
        // The display batches that queued behind this one go with it, and those of a frame
        // still being drawn that come within a moment.
        let (message, after) = gather(message, &out, HOLD);
        if let Err(e) = ipc.send(&message) {
            tracing::debug!("IPC send failed: {e}");
            break;
        }
        next = after.or_else(|| out.recv().ok());
    }
}

/// How long a display batch that ends in the middle of a frame's drawing waits for more of the
/// frame, and the bytes from which it doesn't wait.
const HOLD: Duration = Duration::from_millis(4);
const HOLD_BYTES: usize = 64 * 1024;
/// While it waits for more of a frame, the writer looks at its queue this often, and is not
/// woken by what is put on it: a thread that waits on the queue is woken by each message, a
/// system call for the session's thread that sent it and a turn of this one, 3,700 times a
/// second for a host that sends a tile a PDU (the writer's thread took 1.4 % of a core while a
/// window was dragged, and takes 0.9 %). So a frame's end goes within this of when it came,
/// not at once.
const NAP: Duration = Duration::from_millis(1);

/// Whether a display batch ends in the middle of a frame's drawing: its last message is on the
/// display channel and draws (a `Codec` or its part, a fill, a copy, a cache's) or begins a
/// frame. Nobody shows a frame before its `FrameEnd`.
fn drawing(batch: &[ipc::DisplayOut]) -> bool {
    use salsa_proto::display::msg_type as ty;
    batch.last().is_some_and(|m| {
        m.channel == salsa_proto::channel::DISPLAY
            && matches!(
                salsa_proto::varint::decode(&m.message).map(|(ty, _)| ty),
                Ok(ty::CODEC
                    | ty::CODEC_PART
                    | ty::FRAME_BEGIN
                    | ty::SOLID_FILL
                    | ty::SURFACE_TO_SURFACE
                    | ty::SURFACE_TO_CACHE
                    | ty::CACHE_TO_SURFACE)
            )
    })
}

/// `message`, and with a `Display` the `Display`s behind it as one batch, in their order, up to
/// [`ipc::MAX_DISPLAY_BATCH`] bytes; and the message taken from the queue that didn't go with
/// it, if one was. What is queued already is gathered at once. And while the batch ends in the
/// middle of a frame's drawing ([`drawing`]) and is under [`HOLD_BYTES`], more is waited for,
/// `hold` from the first at most, the queue looked at every [`NAP`]: a frame's end, a pointer's
/// shape and every message of another kind go within a nap of when they came.
///
/// An RDP host that sends a frame as a tile a PDU (xrdp: 160 tiles a frame of a dragged window,
/// 3,700 a second, about 270 µs apart) had each tile cross to the edge, and from it to `salsa
/// frame`, as a message of its own: a write, a read and a wake-up each, three times over.
fn gather(
    message: FromAdapter,
    out: &std::sync::mpsc::Receiver<FromAdapter>,
    hold: Duration,
) -> (FromAdapter, Option<FromAdapter>) {
    let FromAdapter::Display(mut batch) = message else {
        return (message, None);
    };
    let size = |batch: &[ipc::DisplayOut]| batch.iter().map(|m| m.message.len()).sum::<usize>();
    let mut bytes = size(&batch);
    let mut after = None;
    let until = Instant::now() + hold;
    loop {
        let queued = match out.try_recv() {
            Ok(queued) => queued,
            Err(std::sync::mpsc::TryRecvError::Empty) if bytes < HOLD_BYTES && drawing(&batch) => {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                std::thread::sleep(left.min(NAP));
                continue;
            }
            Err(_) => break,
        };
        match queued {
            FromAdapter::Display(more) if bytes + size(&more) <= ipc::MAX_DISPLAY_BATCH => {
                bytes += size(&more);
                batch.extend(more);
            }
            other => {
                after = Some(other);
                break;
            }
        }
    }
    (FromAdapter::Display(batch), after)
}

/// Reads the edge's messages. Keys, pastes, mouse events and focus changes go on the engine's
/// input lane, ahead of any output queued on its channel; certificates go to the session's
/// certificate exchange, and keyboard-interactive answers to the login chain; other messages go
/// to the channel; a person's file transfer's steps to the session's transfers; the dev probe
/// runs here; `Shutdown`, or the end of the socket, stops the session.
#[allow(clippy::too_many_arguments)]
fn ipc_reader(
    ipc: InheritedIpc,
    lane: &InputLane,
    input: mpsc::UnboundedSender<SshInput>,
    engine: std::sync::mpsc::Sender<EngineMsg>,
    out: std::sync::mpsc::Sender<FromAdapter>,
    certs: mpsc::UnboundedSender<Answer>,
    answers: mpsc::UnboundedSender<(u32, ipc::Answers)>,
    control: mpsc::Sender<Control>,
    recorder: Option<Recorder>,
    files: mpsc::UnboundedSender<files::Step>,
) {
    let to_engine = |m| engine.send(m).is_ok();
    let mut history: Option<std::sync::mpsc::Sender<ToAdapter>> = None;
    let to_lane = |i| {
        lane.push(i);
        to_engine(EngineMsg::Input)
    };
    loop {
        let forwarded = match ipc.recv::<ToAdapter>() {
            Ok(Some(ToAdapter::Key(k))) => to_lane(Input::Key {
                key: KeyEvent {
                    key: k.key,
                    code: k.code,
                    mods: k.mods,
                    text: k.text,
                    action: match k.action {
                        ipc::KeyAction::Press => KeyAction::Press,
                        ipc::KeyAction::Repeat => KeyAction::Repeat,
                        ipc::KeyAction::Release => KeyAction::Release,
                    },
                },
                seq: k.seq,
            }),
            Ok(Some(ToAdapter::Paste { text, seq })) => to_lane(Input::Paste { text, seq }),
            Ok(Some(ToAdapter::Mouse(m))) => to_lane(Input::Mouse(mouse_event(m))),
            Ok(Some(ToAdapter::Focus(focused))) => to_lane(Input::Focus(focused)),
            Ok(Some(ToAdapter::Appearance(a))) => {
                to_engine(EngineMsg::Appearance(term_appearance(a)))
            }
            Ok(Some(ToAdapter::Resize { cols, rows })) => {
                input.send(SshInput::Resize { cols, rows }).is_ok()
                    && to_engine(EngineMsg::Resize { cols, rows })
            }
            Ok(Some(ToAdapter::AddViewer { viewer_id })) => {
                to_engine(EngineMsg::AddViewer { viewer_id })
            }
            Ok(Some(ToAdapter::Resume {
                viewer_id,
                last_seq,
            })) => to_engine(EngineMsg::Resume {
                viewer_id,
                last_seq,
            }),
            Ok(Some(ToAdapter::Detach { viewer_id })) => to_engine(EngineMsg::Detach { viewer_id }),
            Ok(Some(ToAdapter::RemoveViewer { viewer_id })) => {
                to_engine(EngineMsg::Remove { viewer_id })
            }
            Ok(Some(ToAdapter::Ack { viewer_id, seq })) => {
                to_engine(EngineMsg::Ack { viewer_id, seq })
            }
            // A watch session's lease holder, whose diffs carry `echo_ack`.
            Ok(Some(ToAdapter::Holder { viewer_id })) => to_engine(EngineMsg::Holder { viewer_id }),
            Ok(Some(ToAdapter::ViewerBackpressure {
                viewer_id,
                queued_bytes,
            })) => to_engine(EngineMsg::Backpressure {
                viewer_id,
                queued_bytes,
            }),
            // The recorder's counters, never behind output in the engine's queue.
            Ok(Some(ToAdapter::Query {
                id,
                query: query @ (ipc::Query::Recording | ipc::Query::StallSpool(_)),
            })) => {
                let json = Recorder::answer(recorder.as_ref(), query);
                out.send(FromAdapter::Reply { id, json }).is_ok()
            }
            Ok(Some(ToAdapter::Query { id, query })) => to_engine(EngineMsg::Query { id, query }),
            // The outage model's freeze: the recorder holds it, as it does its own.
            Ok(Some(ToAdapter::Lock { locked })) => {
                if let Some(r) = recorder.as_ref() {
                    r.lock(locked);
                }
                true
            }
            Ok(Some(
                ToAdapter::Open { .. }
                | ToAdapter::OpenExec { .. }
                | ToAdapter::OpenVnc { .. }
                | ToAdapter::OpenRdp { .. }
                | ToAdapter::OpenFiles { .. }
                | ToAdapter::Fetch { .. },
            )) => {
                tracing::warn!("ignoring a second Open");
                true
            }
            Ok(Some(
                ToAdapter::Pointer(_)
                | ToAdapter::KeySym { .. }
                | ToAdapter::Scancode { .. }
                | ToAdapter::FramesDone { .. }
                | ToAdapter::SuppressOutput { .. }
                | ToAdapter::NewEpoch
                | ToAdapter::Clipboard { .. }
                | ToAdapter::RichClipboard { .. }
                | ToAdapter::Sync { .. }
                | ToAdapter::AudioDelay { .. }
                | ToAdapter::Link { .. }
                | ToAdapter::LinkFull { .. }
                | ToAdapter::Jpeg { .. }
                | ToAdapter::Paced { .. }
                | ToAdapter::Alive { .. }
                | ToAdapter::DesktopResize { .. }
                | ToAdapter::FileOffer { .. }
                | ToAdapter::FileOfferEnd { .. }
                | ToAdapter::FileBytes { .. }
                | ToAdapter::CopiedEnd { .. }
                | ToAdapter::FileMark { .. },
            )) => {
                tracing::warn!("ignoring desktop input in a terminal session");
                true
            }
            Ok(Some(ToAdapter::Probe { id, probe })) => {
                tracing::info!(op = probe.op(), "the dev probe");
                let json = probe::run(&probe, ipc.raw_fd()).to_string();
                out.send(FromAdapter::Reply { id, json }).is_ok()
            }
            Ok(Some(ToAdapter::File { id, transfer, step })) => {
                let _ = files.send((id, transfer, step));
                true
            }
            Ok(Some(
                ToAdapter::Job { .. }
                | ToAdapter::Fs { .. }
                | ToAdapter::Window { .. }
                | ToAdapter::WindowsTitle { .. },
            )) => {
                tracing::warn!("ignoring an agent request in a terminal session");
                true
            }
            // Only agent sessions take the edge's records, but for an
            // admin's unlisted watch's mark (invisible monitoring).
            Ok(Some(ToAdapter::Record { kind, payload })) => {
                let _ = exec::take_person_record(recorder.as_ref(), kind, payload);
                true
            }
            // The history replay, on a thread of its own, made at the first request.
            Ok(Some(message @ (ToAdapter::History { .. } | ToAdapter::HistoryData { .. }))) => {
                let replays = match &history {
                    Some(tx) => tx.clone(),
                    None => {
                        let (tx, rx) = std::sync::mpsc::channel();
                        let out = out.clone();
                        let spawned = std::thread::Builder::new()
                            .name("history".into())
                            .spawn(move || history::run(rx, out));
                        if let Err(e) = spawned {
                            tracing::warn!("starting the history thread: {e}");
                        }
                        history.insert(tx).clone()
                    }
                };
                let _ = replays.send(message);
                true
            }
            Ok(Some(
                message @ (ToAdapter::Certificate { .. } | ToAdapter::CertificateRefused { .. }),
            )) => {
                // The exchange may have ended (the session failed): nothing waits for it then.
                let _ = certs.send(certs::answer_of(message));
                true
            }
            Ok(Some(ToAdapter::AuthAnswer { round, answers: a })) => {
                // Nothing waits for it once the session is logged in, or failed.
                let _ = answers.send((round, a));
                true
            }
            // A terminal session runs no jobs: nothing to stop.
            Ok(Some(ToAdapter::Kill { id, .. })) => out
                .send(FromAdapter::Killed {
                    id,
                    stopped: Vec::new(),
                    forced: Vec::new(),
                    error: None,
                })
                .is_ok(),
            Ok(Some(ToAdapter::Shutdown)) | Ok(None) => false,
            Err(e) => {
                tracing::warn!("IPC receive failed: {e}");
                false
            }
        };
        if !forwarded {
            break;
        }
    }
    let _ = control.blocking_send(Control::Stop);
}

fn term_appearance(a: ipc::Appearance) -> salsa_term::Appearance {
    salsa_term::Appearance {
        theme: a.theme,
        cell_px: a.cell_px,
    }
}

fn mouse_event(m: ipc::MouseInput) -> MouseEvent {
    MouseEvent {
        action: match m.action {
            ipc::MouseAction::Press => MouseAction::Press,
            ipc::MouseAction::Release => MouseAction::Release,
            ipc::MouseAction::Motion => MouseAction::Motion,
        },
        button: match m.button {
            ipc::MouseButton::None => MouseButton::None,
            ipc::MouseButton::Left => MouseButton::Left,
            ipc::MouseButton::Middle => MouseButton::Middle,
            ipc::MouseButton::Right => MouseButton::Right,
            ipc::MouseButton::WheelUp => MouseButton::WheelUp,
            ipc::MouseButton::WheelDown => MouseButton::WheelDown,
            ipc::MouseButton::WheelLeft => MouseButton::WheelLeft,
            ipc::MouseButton::WheelRight => MouseButton::WheelRight,
            ipc::MouseButton::Back => MouseButton::Back,
            ipc::MouseButton::Forward => MouseButton::Forward,
        },
        mods: m.mods,
        x: m.x,
        y: m.y,
    }
}

/// A terminal session's ends towards the edge, the engine and the recording, whatever carries its
/// bytes: an SSH channel ([`session`]) or a Proxmox console ([`proxmox::terminal`]).
pub(crate) struct Terminal<'a> {
    pub(crate) id: &'a str,
    pub(crate) recorder: Option<Recorder>,
    pub(crate) out: std::sync::mpsc::Sender<FromAdapter>,
    pub(crate) engine: std::sync::mpsc::Sender<EngineMsg>,
    pub(crate) backlog: Arc<engine::Backlog>,
}

impl Terminal<'_> {
    /// The recording's end goes through the engine, behind every output it has yet to record.
    fn end(&self, end: End) {
        if let Err(std::sync::mpsc::SendError(EngineMsg::End(end))) =
            self.engine.send(EngineMsg::End(end))
            && let Some(r) = &self.recorder
        {
            r.end(Instant::now(), &end);
        }
    }

    /// The edge stopped the session.
    pub(crate) fn stopped(&self) {
        tracing::debug!(session = %self.id, "shutting down");
        self.end(End::Closed);
    }

    /// The open failed: the edge is told why.
    pub(crate) fn open_failed(&self, (code, message): Failure) {
        tracing::info!(session = %self.id, code = code.as_str(), "{message}");
        self.end(End::OpenFailed(code));
        let _ = self.out.send(FromAdapter::Failed { code, message });
    }

    /// The session is open: the edge is told, unless it is gone. The engine records output only
    /// after this.
    pub(crate) fn opened(&self) -> bool {
        if let Some(r) = &self.recorder {
            r.event(Instant::now(), serde_json::json!({"event": "opened"}));
        }
        let told = self.out.send(FromAdapter::Opened).is_ok();
        if !told {
            self.end(End::Closed);
        }
        told
    }

    /// The target's output goes to the engine, whose queue holds at most `PTY_BACKLOG` bytes of
    /// it: while it is full the target isn't read, and waits (`engine::Backlog`). Reading never
    /// waits on a viewer: the engine doesn't. `false` when the session is stopping.
    pub(crate) async fn output(
        &self,
        data: Vec<u8>,
        control: &mut mpsc::Receiver<Control>,
    ) -> bool {
        let at = Instant::now();
        let reserved = tokio::select! {
            reserved = self.backlog.reserve(data.len()) => reserved,
            _ = control.recv() => return false,
        };
        reserved && self.engine.send(EngineMsg::Pty(data, at)).is_ok()
    }

    /// The target closed the session, with what its program ended with, if it said.
    pub(crate) fn closed(&self, status: Option<u32>, signal: Option<String>) {
        let ended = if status.is_some() || signal.is_some() {
            End::Exit {
                status,
                signal: signal.clone(),
            }
        } else {
            End::TargetClosed
        };
        // The engine sends `Exited` behind the shell's last diffs. If it's gone, send it here.
        if let Err(std::sync::mpsc::SendError(EngineMsg::Exited { status, signal })) =
            self.engine.send(EngineMsg::Exited { status, signal })
        {
            let _ = self.out.send(FromAdapter::Exited { status, signal });
        }
        self.end(ended);
    }
}

#[allow(clippy::too_many_arguments)]
async fn session(
    id: &str,
    recorder: Option<Recorder>,
    target: SshTarget,
    (dial, websocket): (OwnedFd, Option<WebSocketTransport>),
    mut exchange: Exchange,
    login: login::Login,
    (cols, rows): (u16, u16),
    watch: Option<String>,
    out: std::sync::mpsc::Sender<FromAdapter>,
    mut input: mpsc::UnboundedReceiver<SshInput>,
    (engine, backlog): (std::sync::mpsc::Sender<EngineMsg>, Arc<engine::Backlog>),
    mut control: mpsc::Receiver<Control>,
    files: mpsc::UnboundedReceiver<files::Step>,
) -> Result<()> {
    let terminal = Terminal {
        id,
        recorder: recorder.clone(),
        out: out.clone(),
        engine,
        backlog,
    };
    let opened = tokio::select! {
        opened = open(&target, dial, websocket, &mut exchange, login, cols, rows, watch.as_deref()) => opened,
        _ = control.recv() => {
            terminal.stopped();
            return Ok(());
        }
    };
    let (handle, channel, renew_at) = match opened {
        Ok(opened) => opened,
        Err(failure) => {
            terminal.open_failed(failure);
            return Ok(());
        }
    };
    tracing::debug!(session = %id, host = %target.host, port = target.port, "session open");
    if !terminal.opened() {
        return Ok(());
    }
    tokio::spawn(exchange.renew(renew_at));
    let handle = Arc::new(handle);
    // A watch session's account is the agent's: a person moves no files there.
    let transfers = match watch {
        None => Ok(files::Source::Ssh(handle.clone())),
        Some(_) => Err("a watched job's terminal moves no files"),
    };
    let (files_stop, files_stopped) = tokio::sync::watch::channel(false);
    let transfers = tokio::spawn(files::serve(
        transfers,
        files,
        out.clone(),
        recorder.clone(),
        files_stopped,
    ));

    let (mut read, write) = channel.split();
    tokio::spawn(async move {
        while let Some(i) = input.recv().await {
            let sent = match i {
                SshInput::Data(data) => write.data_bytes(data).await,
                SshInput::Resize { cols, rows } => {
                    write.window_change(cols.into(), rows.into(), 0, 0).await
                }
            };
            if sent.is_err() {
                break;
            }
        }
    });

    let (mut status, mut signal) = (None, None);
    let stopped = loop {
        let message = tokio::select! {
            m = read.wait() => m,
            _ = control.recv() => break true,
        };
        let data = match message {
            Some(ChannelMsg::Data { data }) => data.to_vec(),
            Some(ChannelMsg::ExtendedData { data, .. }) => data.to_vec(),
            Some(ChannelMsg::ExitStatus { exit_status }) => {
                status = Some(exit_status);
                continue;
            }
            Some(ChannelMsg::ExitSignal { signal_name, .. }) => {
                signal = Some(signal_name_of(&signal_name));
                continue;
            }
            Some(ChannelMsg::Close) | None => break false,
            Some(_) => continue,
        };
        if !terminal.output(data, &mut control).await {
            break true;
        }
    };
    if stopped {
        terminal.stopped();
    } else {
        tracing::info!(session = %id, ?status, ?signal, "the remote channel closed");
        terminal.closed(status, signal);
    }
    // The transfers going stop first, an upload's temporary file removed while the connection is
    // still there to remove it.
    let _ = files_stop.send(true);
    let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, transfers).await;
    disconnect(&handle).await;
    Ok(())
}

/// Ends the SSH connection, waiting at most [`SHUTDOWN_TIMEOUT`].
pub(crate) async fn disconnect(handle: &Handle<Client>) {
    let _ = tokio::time::timeout(
        SHUTDOWN_TIMEOUT,
        handle.disconnect(Disconnect::ByApplication, "session closed", "en"),
    )
    .await;
}

/// The name OpenSSH uses for a signal, without `SIG`.
fn signal_name_of(sig: &Sig) -> String {
    match sig {
        Sig::ABRT => "ABRT",
        Sig::ALRM => "ALRM",
        Sig::FPE => "FPE",
        Sig::HUP => "HUP",
        Sig::ILL => "ILL",
        Sig::INT => "INT",
        Sig::KILL => "KILL",
        Sig::PIPE => "PIPE",
        Sig::QUIT => "QUIT",
        Sig::SEGV => "SEGV",
        Sig::TERM => "TERM",
        Sig::USR1 => "USR1",
        Sig::Custom(name) => name,
    }
    .to_owned()
}

pub(crate) type Failure = (FailCode, String);

pub(crate) fn fail(code: FailCode, message: impl Into<String>) -> Failure {
    (code, message.into())
}

/// Connects, verifies the host key, logs in (the session's first certificate, then the login
/// chain), and starts a shell on a PTY, or a watch session's command. Returns the
/// certificate's `renew_at` too.
#[allow(clippy::too_many_arguments)]
async fn open(
    target: &SshTarget,
    dial: OwnedFd,
    websocket: Option<WebSocketTransport>,
    exchange: &mut Exchange,
    login: login::Login,
    cols: u16,
    rows: u16,
    watch: Option<&str>,
) -> Result<(Handle<Client>, russh::Channel<client::Msg>, u64), Failure> {
    let (handle, renew_at) = connect(target, dial, websocket, exchange, login, SSH_WINDOW).await?;
    let channel = pty_session(&handle, cols, rows, watch).await?;
    Ok((handle, channel, renew_at))
}

/// Opens the session's channel with a `cols × rows` PTY, and starts its program on it.
async fn pty_session(
    handle: &Handle<Client>,
    cols: u16,
    rows: u16,
    watch: Option<&str>,
) -> Result<russh::Channel<client::Msg>, Failure> {
    let internal = |what: &str, e: russh::Error| fail(FailCode::Internal, format!("{what}: {e}"));
    let mut channel = handle
        .channel_open_session()
        .await
        .map_err(|e| internal("opening a session channel", e))?;
    channel
        .request_pty(true, TERM, cols.into(), rows.into(), 0, 0, &[])
        .await
        .map_err(|e| internal("requesting a PTY", e))?;
    expect_success(&mut channel, "the PTY request").await?;
    start(&mut channel, watch).await?;
    Ok(channel)
}

/// Starts the session's program on its PTY: a shell, or in a watch session the watch command,
/// which follows the job's output and copies the PTY's input into the job's stdin.
async fn start(
    channel: &mut russh::Channel<client::Msg>,
    watch: Option<&str>,
) -> Result<(), Failure> {
    let internal = |what: &str, e: russh::Error| fail(FailCode::Internal, format!("{what}: {e}"));
    match watch {
        Some(job) => {
            channel
                .exec(true, script::watch(job))
                .await
                .map_err(|e| internal("starting the watch command", e))?;
            expect_success(channel, "the watch command").await
        }
        None => {
            channel
                .request_shell(true)
                .await
                .map_err(|e| internal("requesting a shell", e))?;
            expect_success(channel, "the shell request").await
        }
    }
}

/// Gets the target connection from the dialer: `Dial` on the dial socket, and the connected
/// socket in the reply. The adapter names no address, and resolves and connects nothing itself.
async fn dial(dial: OwnedFd) -> Result<tokio::net::TcpStream, Failure> {
    Dialer::target(dial).await.map(|(tcp, _)| tcp)
}

/// What a dial's request got back: the dialer's reply, or its error, or nothing in time.
type DialAnswer =
    Result<Result<Option<(DialReply, Vec<OwnedFd>)>, salsa_ipc::IpcError>, pause::Elapsed>;

/// The adapter's end of its dial socket: the target's connection, and
/// its KDC's. The socket stays open while this lives: the dialer's binding, with its two
/// pins, ends when it drops.
pub(crate) struct Dialer {
    socket: IpcSocket,
}

impl Dialer {
    /// The dialer's socket with nothing dialed yet: a Salsa client's files, whose streams
    /// [`Self::files`] gives.
    pub(crate) async fn connect(dial: OwnedFd) -> Result<Self, Failure> {
        let unreachable = |message: String| {
            fail(
                FailCode::TargetUnreachable,
                format!("the dialer: {message}"),
            )
        };
        let socket = IpcSocket::from_owned(dial).map_err(|e| unreachable(e.to_string()))?;
        let version = ipc::DIAL_IPC_VERSION;
        let greeted = pause::timeout(DIAL_TIMEOUT, async {
            socket.send_hello(version).await?;
            socket.recv_hello(version).await
        })
        .await;
        match greeted {
            Ok(Ok(())) => Ok(Self { socket }),
            Ok(Err(e)) => Err(unreachable(e.to_string())),
            Err(_) => Err(unreachable("it didn't answer".into())),
        }
    }

    /// A stream to the file server of the binding's Salsa client, which speaks SFTP.
    pub(crate) async fn files(&mut self) -> Result<tokio::net::UnixStream, ipc::JobError> {
        let unavailable =
            |message: String| exec::error(ipc::JobErrorCode::TargetUnavailable, message);
        let socket = &self.socket;
        let asked = pause::timeout(DIAL_TIMEOUT, async {
            socket.send(&DialRequest::Files).await?;
            socket.recv_fds::<DialReply>().await
        })
        .await;
        match asked {
            Ok(Ok(Some((DialReply::Dialed { .. }, fds)))) => {
                let fd = fds.into_iter().next().expect("Dialed carries one fd");
                let stream = std::os::unix::net::UnixStream::from(fd);
                stream
                    .set_nonblocking(true)
                    .and_then(|()| tokio::net::UnixStream::from_std(stream))
                    .map_err(|e| unavailable(format!("the client's stream: {e}")))
            }
            // Its words are for the person: nobody is signed in there, its files are off.
            Ok(Ok(Some((DialReply::Failed { message, .. }, _)))) => Err(unavailable(message)),
            Ok(Ok(None)) | Err(_) => Err(unavailable("the dialer didn't answer".into())),
            Ok(Err(e)) => Err(unavailable(format!("the dialer: {e}"))),
        }
    }

    /// Dials the binding's target: its connection, and the dialer for later `Kdc` dials.
    pub(crate) async fn target(dial: OwnedFd) -> Result<(tokio::net::TcpStream, Self), Failure> {
        let unreachable = |message: String| fail(FailCode::TargetUnreachable, message);
        let socket = IpcSocket::from_owned(dial)
            .map_err(|e| unreachable(format!("the dial socket: {e}")))?;
        let version = ipc::DIAL_IPC_VERSION;
        let asked = pause::timeout(DIAL_TIMEOUT, async {
            socket.send_hello(version).await?;
            socket.send(&DialRequest::Dial).await?;
            socket.recv_hello(version).await?;
            socket.recv_fds::<DialReply>().await
        })
        .await;
        let tcp = Self::dialed(asked, "")?;
        Ok((tcp, Self { socket }))
    }

    /// Dials the binding's target once more (a Proxmox console's API calls, and then its
    /// WebSocket): the dialer connects to the address the binding's first dial pinned.
    pub(crate) async fn again(&mut self) -> Result<tokio::net::TcpStream, Failure> {
        let socket = &self.socket;
        let asked = pause::timeout(DIAL_TIMEOUT, async {
            socket.send(&DialRequest::Dial).await?;
            socket.recv_fds::<DialReply>().await
        })
        .await;
        Self::dialed(asked, "")
    }

    /// Dials the binding's target's KDC: the dialer reads it from the
    /// inventory.
    pub(crate) async fn kdc(&mut self) -> Result<tokio::net::TcpStream, Failure> {
        let socket = &self.socket;
        let asked = pause::timeout(DIAL_TIMEOUT, async {
            socket.send(&DialRequest::Kdc).await?;
            socket.recv_fds::<DialReply>().await
        })
        .await;
        Self::dialed(asked, "the KDC: ")
    }

    /// Dials the binding's target's session host `host`, by the name its broker gave:
    /// the dialer dials it only when the target lists it.
    pub(crate) async fn session_host(
        &mut self,
        host: &str,
    ) -> Result<tokio::net::TcpStream, Failure> {
        let socket = &self.socket;
        let asked = pause::timeout(DIAL_TIMEOUT, async {
            socket
                .send(&DialRequest::SessionHost {
                    host: host.to_owned(),
                })
                .await?;
            socket.recv_fds::<DialReply>().await
        })
        .await;
        Self::dialed(asked, "the session host: ")
    }

    fn dialed(asked: DialAnswer, what: &str) -> Result<tokio::net::TcpStream, Failure> {
        let unreachable = |message: String| fail(FailCode::TargetUnreachable, message);
        match asked {
            Err(_) | Ok(Ok(None)) => Err(unreachable(format!("{what}the dialer didn't answer"))),
            Ok(Err(e)) => Err(unreachable(format!("{what}the dialer: {e}"))),
            Ok(Ok(Some((DialReply::Dialed { peer }, fds)))) => {
                let fd = fds.into_iter().next().expect("Dialed carries one fd");
                tracing::debug!(%peer, "the dialer connected");
                let tcp = std::net::TcpStream::from(fd);
                tcp.set_nonblocking(true)
                    .and_then(|()| tokio::net::TcpStream::from_std(tcp))
                    .map_err(|e| unreachable(format!("{what}the dialed socket: {e}")))
            }
            // The dialer's message names the KDC, its address and the rule.
            Ok(Ok(Some((DialReply::Failed { code, message }, _)))) => Err(fail(
                match code {
                    DialError::Denied => FailCode::TargetDenied,
                    DialError::Unresolvable | DialError::Unreachable => FailCode::TargetUnreachable,
                },
                message,
            )),
        }
    }
}

/// A Kerberos login's KDC dials go through the session's dial socket.
impl rdp::kdc::DialKdc for &mut Dialer {
    type Stream = tokio::net::TcpStream;
    async fn dial_kdc(&mut self) -> Result<Self::Stream, Failure> {
        let stream = self.kdc().await?;
        let _ = stream.set_nodelay(true);
        Ok(stream)
    }
}

/// Connects through the dialer, verifies the host key during the key exchange, and only then logs
/// in: with the session's first certificate, then with whatever else
/// the login chain may use ([`login`]). The certificate is asked for before
/// the dial, so its round trip overlaps the connection's. Shell sessions and agent sessions
/// (`exec`) share it, and a files connection, whose channels have a larger `window`. Returns the
/// certificate's `renew_at`.
pub(crate) async fn connect(
    target: &SshTarget,
    dial_fd: OwnedFd,
    websocket: Option<WebSocketTransport>,
    exchange: &mut Exchange,
    login: login::Login,
    window: u32,
) -> Result<(Handle<Client>, u64), Failure> {
    // A person's terminal on a Proxmox console is `proxmox::terminal`'s; nothing else opens one
    // (the edge refuses an agent's session before this).
    if websocket.as_ref().and_then(proxmox::console_of).is_some() {
        return Err(fail(
            FailCode::TargetUnsupported,
            "a Proxmox console is a terminal for a person: it has no SSH to run shell jobs over",
        ));
    }
    let addr = format!("{}:{}", target.host, target.port);
    let trust =
        hostkey::Trust::parse(&target.host_trust).map_err(|e| fail(FailCode::Internal, e))?;
    let no_certificate = |e: String| {
        fail(
            FailCode::Internal,
            format!("no certificate for the session: {e}"),
        )
    };
    let asked = exchange.ask().map_err(no_certificate)?;
    let tcp = dial(dial_fd).await?;
    // Over WebSocket, SSH runs on the relay's end of a socketpair.
    let (stream, relay_failure): (Box<dyn ws::Duplex>, _) = match websocket {
        None => (Box::new(tcp), None),
        Some(transport) => {
            let socket = ws::open(tcp, &transport).await?;
            // The header values zeroize here.
            drop(transport);
            let link = ws::spawn_relay(socket)?;
            let failure = link.failure.clone();
            let local = link
                .local
                .set_nonblocking(true)
                .and_then(|()| tokio::net::UnixStream::from_std(link.local))
                .map_err(|e| fail(FailCode::Internal, format!("the WebSocket's socket: {e}")))?;
            (Box::new(local), Some(failure))
        }
    };

    let config = Arc::new(client::Config {
        keepalive_interval: Some(KEEPALIVE_INTERVAL),
        keepalive_max: KEEPALIVE_MAX,
        nodelay: true,
        window_size: window,
        // A pinned target is offered no certificate algorithm, so it presents the key it pinned;
        // a host-CA target is offered them ahead of plain keys.
        preferred: russh::Preferred {
            host_key_certificates: std::borrow::Cow::Borrowed(trust.certificate_algorithms()),
            ..russh::Preferred::default()
        },
        ..client::Config::default()
    });
    let client = Client::new(trust, &target.host, target.port);
    let mut handle = handshake(config, stream, client, &addr, relay_failure.as_ref()).await?;

    // Only now, with the host verified, log in with the certificate.
    let (certificate, renew_at) = exchange.first(asked).await.map_err(no_certificate)?;
    let principal = certificate
        .valid_principals()
        .first()
        .cloned()
        .unwrap_or_default();
    let certificate = handle
        .authenticate_openssh_cert(target.user.clone(), exchange.key().private(), certificate)
        .await
        .map_err(|e| fail(FailCode::TargetUnreachable, format!("authenticating: {e}")))?
        .into();
    let authenticated = login::authenticate(
        &mut handle,
        &target.user,
        &addr,
        &principal,
        certificate,
        login,
    )
    .await;
    if let Err(failure) = authenticated {
        // The target sees the connection end now, not when the process exits.
        disconnect(&handle).await;
        return Err(failure);
    }
    Ok((handle, renew_at))
}

/// The SSH handshake on `stream`, the host key checked during the key exchange in
/// `Client::check_server_key`: no authentication request, and no certificate, is sent before it
/// passes. It has [`CONNECT_TIMEOUT`] of the time the adapter ran: a pause of the whole VM isn't
/// the target's silence (`pause`). A failure of the stream over WebSocket is the relay's, when it
/// has one (`ws::relayed`).
async fn handshake<S>(
    config: Arc<client::Config>,
    stream: S,
    client: Client,
    addr: &str,
    relay_failure: Option<&Arc<std::sync::Mutex<Option<Failure>>>>,
) -> Result<Handle<Client>, Failure>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let refused = client.refused.clone();
    let connected = pause::timeout(
        CONNECT_TIMEOUT,
        client::connect_stream(config, stream, client),
    )
    .await;
    let refusal = refused.lock().unwrap_or_else(|e| e.into_inner()).take();
    match (connected, refusal) {
        (Ok(Ok(handle)), None) => Ok(handle),
        (Ok(_), Some(r)) => Err(fail(
            FailCode::HostKeyMismatch,
            format!(
                "{addr}: the host key isn't trusted ({}): {}",
                r.reason, r.detail
            ),
        )),
        (Ok(Err(e)), None) => Err(ws::relayed(
            relay_failure,
            fail(
                FailCode::TargetUnreachable,
                format!("{addr}: SSH handshake: {e}"),
            ),
        )),
        (Err(pause::Elapsed), _) => Err(fail(
            FailCode::TargetUnreachable,
            format!("{addr}: the SSH handshake timed out"),
        )),
    }
}

/// Waits for the reply to a request sent with `want_reply`.
pub(crate) async fn expect_success(
    channel: &mut russh::Channel<client::Msg>,
    what: &str,
) -> Result<(), Failure> {
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => return Ok(()),
            Some(ChannelMsg::Failure) => {
                return Err(fail(
                    FailCode::Internal,
                    format!("the target refused {what}"),
                ));
            }
            Some(ChannelMsg::Close) | None => {
                return Err(fail(
                    FailCode::TargetClosed,
                    format!("the target closed the channel during {what}"),
                ));
            }
            Some(_) => {}
        }
    }
}

/// The russh client handler: it trusts the host key only as the target's host trust says
/// (`hostkey`), and logs the outcome.
pub(crate) struct Client {
    trust: hostkey::Trust,
    host: String,
    port: u16,
    /// Set when the host key is refused, to tell that failure from others.
    refused: Arc<std::sync::Mutex<Option<hostkey::Refused>>>,
}

impl Client {
    fn new(trust: hostkey::Trust, host: &str, port: u16) -> Self {
        Self {
            trust,
            host: host.to_owned(),
            port,
            refused: Arc::default(),
        }
    }
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let now = certs::now_ms() / 1000;
        match hostkey::check(&self.trust, &self.host, server_public_key, now) {
            Ok(verified) => {
                tracing::info!(
                    trust = verified.trust,
                    fingerprint = %verified.fingerprint,
                    "host verified"
                );
                Ok(true)
            }
            Err(refused) => {
                tracing::warn!(
                    reason = refused.reason,
                    fingerprint = %refused.fingerprint,
                    host = %self.host,
                    port = self.port,
                    detail = %refused.detail,
                    "host key refused"
                );
                *self.refused.lock().unwrap_or_else(|e| e.into_inner()) = Some(refused);
                Ok(false)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_key_has_no_debug() {
        // A compile-time assertion: if `SessionKey` implemented `Debug`, `T::some_item` would be
        // ambiguous between the two impls, and this wouldn't compile.
        trait AmbiguousIfDebug<A> {
            fn some_item() {}
        }
        impl<T: ?Sized> AmbiguousIfDebug<()> for T {}
        struct IsDebug;
        impl<T: ?Sized + std::fmt::Debug> AmbiguousIfDebug<IsDebug> for T {}
        let _ = <SessionKey as AmbiguousIfDebug<_>>::some_item;
        let _ = <certs::Exchange as AmbiguousIfDebug<_>>::some_item;

        fn zeroizes_on_drop<T: zeroize::ZeroizeOnDrop>() {}
        // The key it holds is ssh-key's Ed25519PrivateKey, whose Drop zeroizes it.
        zeroizes_on_drop::<SessionKey>();

        // A session key's public line is all that leaves it: an Ed25519 public key.
        let key = SessionKey::new().unwrap();
        let line = key.public_line();
        assert!(
            line.starts_with("ssh-ed25519 ") && line.split(' ').count() == 2,
            "{line}"
        );
        assert_ne!(
            SessionKey::new().unwrap().public_line(),
            line,
            "a new key each time"
        );
    }

    /// A watch session's PTY is the job's size and runs `script::watch`,
    /// whose only variable content is the job id; it replays and follows the job's output and
    /// copies keys into the job's stdin; its engine writes no query answers, but keys.
    #[test]
    fn watch_mode_follows_a_job_and_writes_no_query_replies() {
        use russh::keys::PrivateKey;
        use russh::keys::ssh_key::private::{Ed25519Keypair, KeypairData};
        use salsa_ipc::keys::{CertKind, UserCertRequest};
        use salsa_keys::template::{openssh, public_line, sign_user};
        use std::io::{Read as _, Write as _};
        use std::sync::Mutex;

        // The command: one line, no `!`, the job id its only variable content.
        let (j1, j2) = ("j-0123456789abcdef01234567", "j-fedcba9876543210fedcba98");
        let w = script::watch(j1);
        assert!(!w.contains('\n') && !w.contains('!'), "{w}");
        assert!(w.starts_with("/bin/sh -c '") && w.ends_with('\''), "{w}");
        assert_eq!(w.replace(j1, j2), script::watch(j2));
        assert!(std::panic::catch_unwind(|| script::watch("j-x; rm -rf /")).is_err());

        // A tty job's spool: its output (a query in it), its stdin FIFO, its size.
        let sshd = salsa_devkit::testenv::Sshd::start().unwrap();
        let info = sshd.info();
        let spool = info.dir.join("home").join(script::SPOOL).join(j1);
        std::fs::create_dir_all(&spool).unwrap();
        std::fs::write(
            spool.join("out"),
            b"job$ echo hi\r\nhi\r\n\x1b[c\x1b[6njob$ ",
        )
        .unwrap();
        std::fs::write(spool.join("tty"), b"100 30\n").unwrap();
        nix::unistd::mkfifo(
            &spool.join("in"),
            nix::sys::stat::Mode::from_bits_truncate(0o600),
        )
        .unwrap();

        let state = tempfile::tempdir().unwrap();
        let (store, _) = salsa_keys::FileKeyStore::open(state.path()).unwrap();
        info.trust_user_ca(&store.public_line()).unwrap();
        info.allow("watch-ssh").unwrap();
        let key = Arc::new(
            PrivateKey::new(
                KeypairData::Ed25519(Ed25519Keypair::from_seed(&[31; 32])),
                "",
            )
            .unwrap(),
        );
        let request = UserCertRequest {
            public_key: public_line(key.public_key()),
            target: "watch-ssh".into(),
            user: info.user.clone(),
            kind: CertKind::Terminal,
            key_id: "user:dev/s:s-0123456789abcdef01234567".into(),
            valid_for_s: 600,
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let cert = sign_user(&store, &request, now).unwrap();
        let cert = russh::keys::Certificate::from_openssh(&openssh(&cert).unwrap()).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let fifo = spool.join("in");
        let (screen, pty) = runtime.block_on(async {
            let client = Client::new(
                hostkey::Trust::Pin(info.host_key_sha256.clone()),
                "127.0.0.1",
                info.port,
            );
            let mut handle = russh::client::connect(
                Arc::new(russh::client::Config::default()),
                ("127.0.0.1", info.port),
                client,
            )
            .await
            .unwrap();
            let auth = handle
                .authenticate_openssh_cert(info.user.clone(), key, cert)
                .await
                .unwrap();
            assert!(auth.success(), "the test sshd refused the certificate");
            let mut channel = pty_session(&handle, 100, 30, Some(j1)).await.unwrap();
            // The job's output from its first byte.
            let mut got = Vec::new();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while !got.ends_with(b"job$ ") {
                match tokio::time::timeout_at(deadline, channel.wait()).await {
                    Ok(Some(russh::ChannelMsg::Data { data })) => got.extend_from_slice(&data),
                    Ok(Some(_)) => {}
                    other => panic!("the watch ended early: {other:?}, {got:?}"),
                }
            }
            // Its PTY: the job's size, raw, without echo. The watch's `tail` is the one in this
            // spool: another watch on the machine (another check's, beside this one) runs the
            // same command, and the newest of them was once that one.
            let tail = std::process::Command::new("pgrep")
                .args(["-f", "tail -c [+]1 -f out"])
                .output()
                .unwrap();
            let here = std::fs::canonicalize(&spool).unwrap();
            let pid = String::from_utf8_lossy(&tail.stdout)
                .lines()
                .map(str::trim)
                .find(|pid| {
                    std::fs::read_link(format!("/proc/{pid}/cwd")).is_ok_and(|cwd| cwd == here)
                })
                .unwrap_or_else(|| panic!("no watch's tail in {}", here.display()))
                .to_owned();
            let pty = std::fs::read_link(format!("/proc/{pid}/fd/1")).unwrap();
            let size = std::process::Command::new("stty")
                .args(["-F", pty.to_str().unwrap(), "-a"])
                .output()
                .unwrap();
            let size = String::from_utf8_lossy(&size.stdout).into_owned();
            assert!(
                size.contains("rows 30") && size.contains("columns 100"),
                "{size}"
            );
            assert!(
                size.contains(" -echo ") && size.contains(" -icanon"),
                "{size}"
            );
            // A key goes into the job's stdin, as it is: read on a thread of its own, since this
            // runtime's one thread sends it.
            let reader = std::thread::spawn(move || {
                let mut f = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&fifo)
                    .unwrap();
                let mut buf = [0u8; 3];
                f.read_exact(&mut buf).unwrap();
                buf
            });
            channel.data(&b"ls\r"[..]).await.unwrap();
            let start = tokio::time::Instant::now();
            while !reader.is_finished() {
                assert!(
                    start.elapsed() < Duration::from_secs(10),
                    "the key never reached `in`"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(&reader.join().unwrap(), b"ls\r");
            // More output is followed.
            std::fs::OpenOptions::new()
                .append(true)
                .open(spool.join("out"))
                .unwrap()
                .write_all(b"more")
                .unwrap();
            let mut more = Vec::new();
            while !more.ends_with(b"more") {
                match tokio::time::timeout_at(deadline, channel.wait()).await {
                    Ok(Some(russh::ChannelMsg::Data { data })) => more.extend_from_slice(&data),
                    Ok(Some(_)) => {}
                    other => panic!("the watch stopped following: {other:?}"),
                }
            }
            (got, pty)
        });
        assert!(screen.starts_with(b"job$ echo hi\r\nhi\r\n"));
        drop(pty);

        // Its engine answers no query into the PTY; keys still go.
        let written = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
        let w2 = written.clone();
        let outputs = Outputs {
            edge: Box::new(|_| {}),
            pty: Box::new(move |d| w2.lock().unwrap().push(d)),
        };
        let lane = Arc::new(InputLane::default());
        let mut engine = Engine::new(
            (100, 30),
            "phantom".into(),
            salsa_term::Appearance::default(),
            salsa_term::Policy::default(),
            Pacing::default(),
            lane.clone(),
            outputs,
        )
        .unwrap()
        .watching();
        engine.handle(
            EngineMsg::Pty(b"\x1b[c\x1b[6n\x1b]11;?\x07".to_vec(), Instant::now()),
            Instant::now(),
        );
        assert!(written.lock().unwrap().is_empty(), "a query was answered");
        lane.push(engine::Input::Paste {
            text: "x".into(),
            seq: None,
        });
        engine.handle(EngineMsg::Input, Instant::now());
        assert!(!written.lock().unwrap().is_empty(), "a key wasn't written");
        // A person's engine answers the same queries.
        let answered = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
        let a2 = answered.clone();
        let mut own = Engine::new(
            (100, 30),
            "c".into(),
            salsa_term::Appearance::default(),
            salsa_term::Policy::default(),
            Pacing::default(),
            Arc::new(InputLane::default()),
            Outputs {
                edge: Box::new(|_| {}),
                pty: Box::new(move |d| a2.lock().unwrap().push(d)),
            },
        )
        .unwrap();
        own.handle(
            EngineMsg::Pty(b"\x1b[c".to_vec(), Instant::now()),
            Instant::now(),
        );
        assert!(!answered.lock().unwrap().is_empty());
    }

    #[test]
    fn signal_names() {
        assert_eq!(signal_name_of(&Sig::KILL), "KILL");
        assert_eq!(signal_name_of(&Sig::Custom("WINCH".into())), "WINCH");
    }

    /// An SSH server's config, with the host key from `seed`, and the pin a client trusts it by.
    fn ssh_server(seed: [u8; 32]) -> (Arc<russh::server::Config>, hostkey::Trust) {
        use russh::keys::ssh_key::{
            HashAlg,
            private::{Ed25519Keypair, KeypairData},
        };
        let key = russh::keys::PrivateKey::new(
            KeypairData::Ed25519(Ed25519Keypair::from_seed(&seed)),
            "",
        )
        .unwrap();
        let pin = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        let config = russh::server::Config {
            keys: vec![key],
            ..russh::server::Config::default()
        };
        (Arc::new(config), hostkey::Trust::Pin(pin))
    }

    struct Server;
    impl russh::server::Handler for Server {
        type Error = russh::Error;
    }

    /// The handshake of an `Open` that a pause of the whole VM interrupts, on a paused clock:
    /// the client has sent its banner and waits 2 s,
    /// the clock jumps 15 s at once as it does over the pause, and the target answers as soon as
    /// it runs again. The handshake ends with the host verified, not `target_unreachable`.
    #[tokio::test(start_paused = true)]
    async fn an_ssh_handshake_across_a_pause_opens() {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let (server, trust) = ssh_server([7; 32]);
        let client = Client::new(trust, "127.0.0.1", 22);
        let shaking = tokio::spawn(handshake(
            Arc::new(client::Config::default()),
            ours,
            client,
            "127.0.0.1:22",
            None,
        ));
        tokio::time::sleep(Duration::from_secs(2)).await;
        tokio::time::advance(Duration::from_secs(15)).await;
        assert!(!shaking.is_finished());
        let serving = tokio::spawn(async move {
            let running = russh::server::run_stream(server, theirs, Server).await;
            running.unwrap().await
        });
        let handle = shaking.await.unwrap().map_err(|f| f.1).unwrap();
        assert!(!handle.is_closed());
        drop(handle);
        serving.abort();
    }

    /// A target that never answers still fails as `target_unreachable` at
    /// [`CONNECT_TIMEOUT`].
    #[tokio::test(start_paused = true)]
    async fn a_silent_ssh_target_times_out() {
        let (ours, _theirs) = tokio::io::duplex(1 << 16);
        let (_, trust) = ssh_server([7; 32]);
        let started = tokio::time::Instant::now();
        let failure = handshake(
            Arc::new(client::Config::default()),
            ours,
            Client::new(trust, "127.0.0.1", 22),
            "127.0.0.1:22",
            None,
        )
        .await
        .err()
        .unwrap();
        assert_eq!(failure.0, FailCode::TargetUnreachable);
        assert_eq!(failure.1, "127.0.0.1:22: the SSH handshake timed out");
        assert_eq!(started.elapsed(), CONNECT_TIMEOUT);
    }
}

#[cfg(test)]
mod gather_tests {
    use super::*;

    fn display(n: usize, len: usize) -> FromAdapter {
        FromAdapter::Display(
            (0..n)
                .map(|i| ipc::DisplayOut {
                    channel: 16,
                    message: vec![i as u8; len],
                })
                .collect(),
        )
    }

    fn messages(m: &FromAdapter) -> Vec<usize> {
        match m {
            FromAdapter::Display(batch) => batch.iter().map(|m| m.message.len()).collect(),
            _ => panic!("no Display"),
        }
    }

    /// The display batches queued behind one go with it, in their order; a message of another
    /// kind ends the gathering and is handed back, as is a batch that would take the whole past
    /// the IPC's bound; an empty queue is not waited for, and another kind gathers nothing.
    #[test]
    fn queued_display_batches_go_as_one() {
        let (tx, rx) = std::sync::mpsc::channel();
        // Nothing queued: the batch as it is.
        let (one, after) = gather(display(2, 10), &rx, HOLD);
        assert_eq!(messages(&one), [10, 10]);
        assert!(after.is_none());
        // Three queued, then a login, then one more.
        for m in [display(1, 5), display(2, 6), display(1, 7)] {
            tx.send(m).unwrap();
        }
        tx.send(FromAdapter::Logon { complete: true }).unwrap();
        tx.send(display(1, 8)).unwrap();
        let (all, after) = gather(display(1, 4), &rx, HOLD);
        assert_eq!(messages(&all), [4, 5, 6, 6, 7]);
        assert!(matches!(after, Some(FromAdapter::Logon { complete: true })));
        // Another kind gathers nothing: the batch behind it stays queued.
        let (logon, none) = gather(after.unwrap(), &rx, HOLD);
        assert!(matches!(logon, FromAdapter::Logon { .. }) && none.is_none());
        let (last, after) = gather(rx.recv().unwrap(), &rx, HOLD);
        assert_eq!(messages(&last), [8]);
        assert!(after.is_none());
        // The bound: a batch that would pass it is the next message.
        tx.send(display(1, ipc::MAX_DISPLAY_BATCH - 10)).unwrap();
        tx.send(display(1, 3)).unwrap();
        let (first, after) = gather(display(1, 20), &rx, HOLD);
        assert_eq!(messages(&first), [20]);
        let (big, after) = gather(after.unwrap(), &rx, HOLD);
        assert_eq!(messages(&big), [ipc::MAX_DISPLAY_BATCH - 10, 3]);
        assert!(after.is_none());
    }

    fn message(ty: u8) -> FromAdapter {
        FromAdapter::Display(vec![ipc::DisplayOut {
            channel: salsa_proto::channel::DISPLAY,
            message: vec![ty, 1, 2],
        }])
    }

    /// What comes while the writer sleeps between its looks at the queue goes with the batch:
    /// a frame's tiles that come faster than it looks, 100 µs apart, and its end, are one batch
    /// in their order, gone soon after the end came and long before the moment is over.
    #[test]
    fn a_frame_s_tiles_that_come_between_looks_go_together() {
        use salsa_proto::display::msg_type as ty;
        let (tx, rx) = std::sync::mpsc::channel();
        let sender = std::thread::spawn(move || {
            for i in 0..100u8 {
                std::thread::sleep(Duration::from_micros(100));
                tx.send(FromAdapter::Display(vec![ipc::DisplayOut {
                    channel: salsa_proto::channel::DISPLAY,
                    message: vec![ty::CODEC as u8, i],
                }]))
                .unwrap();
            }
            tx.send(message(ty::FRAME_END as u8)).unwrap();
        });
        let started = Instant::now();
        let (frame, after) = gather(message(ty::FRAME_BEGIN as u8), &rx, Duration::from_secs(30));
        let took = started.elapsed();
        sender.join().unwrap();
        assert!(after.is_none());
        let FromAdapter::Display(batch) = frame else {
            panic!("no Display");
        };
        assert_eq!(batch.len(), 102);
        for (i, m) in batch[1..101].iter().enumerate() {
            assert_eq!(m.message, [ty::CODEC as u8, i as u8]);
        }
        assert_eq!(batch[101].message[0], ty::FRAME_END as u8);
        assert!(took < Duration::from_secs(20), "gone at its end: {took:?}");
    }

    /// A batch that ends in the middle of a frame's drawing waits a moment for more of the
    /// frame, and goes at its `FrameEnd`; with no more coming it goes when the moment is over;
    /// and a batch that ends a frame, or is a pointer's shape, waits for nothing.
    #[test]
    fn a_frame_still_being_drawn_waits_a_moment_for_its_end() {
        use salsa_proto::display::msg_type as ty;
        let (tx, rx) = std::sync::mpsc::channel();
        let later = tx.clone();
        let sender = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            later.send(message(ty::CODEC as u8)).unwrap();
            std::thread::sleep(Duration::from_millis(20));
            later.send(message(ty::FRAME_END as u8)).unwrap();
        });
        let started = Instant::now();
        let (frame, after) = gather(message(ty::FRAME_BEGIN as u8), &rx, Duration::from_secs(5));
        sender.join().unwrap();
        assert_eq!(messages(&frame).len(), 3, "the frame whole");
        assert!(after.is_none());
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "gone at its end"
        );
        // No more comes: gone when the moment is over, and not before.
        let started = Instant::now();
        let (alone, _) = gather(message(ty::CODEC as u8), &rx, Duration::from_millis(30));
        assert_eq!(messages(&alone).len(), 1);
        assert!(started.elapsed() >= Duration::from_millis(30));
        // A frame's end and a pointer's shape wait for nothing.
        let started = Instant::now();
        gather(message(ty::FRAME_END as u8), &rx, Duration::from_secs(5));
        let cursor = FromAdapter::Display(vec![ipc::DisplayOut {
            channel: salsa_proto::channel::CURSOR,
            message: vec![ty::CODEC as u8, 1],
        }]);
        gather(cursor, &rx, Duration::from_secs(5));
        assert!(started.elapsed() < Duration::from_secs(4));
    }
}
