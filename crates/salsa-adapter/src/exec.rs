//! Exec mode: an agent session's adapter.
//! The edge's first message is `OpenExec` instead of `Open`: the adapter connects and
//! authenticates as a shell session does, but requests no PTY and no shell. Each job request then
//! opens SSH channels as it needs them, each running a script under `/bin/sh -s` (`script`).
//!
//! - **Threads:** an IPC reader, which hands job requests to the runtime; an IPC writer; and the
//!   SSH connection on a current-thread tokio runtime, where each request is a task of its own,
//!   so a long wait never delays another request. The tasks run on a `LocalSet`, because the
//!   screens' emulators aren't `Send`.
//! - **Live jobs:** a job whose output a channel is streaming (the job's launcher, or an attached
//!   `tail -f`) is in [`Engine::live`], with its latest output bytes in a ring. So is a queued
//!   job. Every other job is read from its spool on the target, so a job this adapter didn't
//!   start (or whose spool was cleaned up) is answered from the target, never from memory.
//! - **Channels**: at most `max_sessions` at once, the target's
//!   `MaxSessions`. Job streams hold job slots, at most `max_sessions − 1`, so one channel is
//!   always left for short scripts (a write's actions, status checks, reads). A `shell_run` that
//!   finds no free job slot, or finds jobs queued, is queued: it has its id, and nothing exists on
//!   the target until a slot frees ([`Slots`]).
//! - **Screens**: each tty job's emulator is fed the job's output bytes in
//!   order, live from its stream, or from the ring or the spool when a screen is read.
//! - **Shutdown:** every waiting request returns at once with the job's current state; the
//!   adapter then closes the connection and exits. Jobs keep running on the target, and queued
//!   jobs never start.
//! - **The recording**: with fd 5 and `OpenExec.recording`, the recorder starts before
//!   the session connects. It records the session's events, the records the edge captured
//!   (`ToAdapter::Record`: each call and its reply), and the output of every job the session
//!   streams, masked ([`Engine::tape`]). Under `recording: fail_closed`, while the recording is
//!   behind, actions are refused with `RecordingBehind` ([`held`]).
//! - **The kill**: `ToAdapter::Kill` goes ahead of the requests. The
//!   session refuses new requests and drops its queued jobs, waits for its launches in progress
//!   to report, ends its streams and short scripts so a channel is free, then runs the kill
//!   script ([`script::kill`]) on every job it launched and the ids the edge names, and answers
//!   `Killed`. `held` never applies to it. The edge sends `Shutdown` after it.
//! - **The running count**: `Running` carries the launched jobs whose
//!   streams run plus the queued ones, whenever it changes, before the answer that starts or
//!   queues a job.

use std::cell::{Cell, RefCell};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use russh::ChannelMsg;
use russh::client::{Handle, Msg};
use salsa_ipc::{
    FailCode, FromAdapter, FsReply, FsRequest, FsResult, InheritedIpc, JobError, JobErrorCode,
    JobReply, JobRequest, JobResult, JobScreen, JobStatus, JobView, NamedSecret, RunJob, Secret,
    SshTarget, ToAdapter, TtySize, WriteJob,
};
use tokio::sync::{mpsc, watch};
use tokio::task::{JoinSet, spawn_local};
use tokio::time::Instant;

use crate::certs::{self, Exchange, SessionKey};
use crate::mask::Masker;
use crate::recorder::{End, Recorder};
use crate::script::{self, Actions, Control, Report, SudoLine};
use crate::sftp::{self, Sftp};
use crate::tape::Tape;
use crate::{Args, Client, disconnect};
use crate::{fs, window, winrelay, xrelay};

/// How many of a live job's latest output bytes stay in memory. A window's head and tail need at
/// most 100,003 bytes each (50,000 tokens); older bytes are read from the spool.
const RING: usize = 256 * 1024;
/// How long a starting job may take to report that it started.
const START_TIMEOUT: Duration = Duration::from_secs(30);
/// How long shutdown waits for requests to answer before it answers them itself.
const ANSWER_TIMEOUT: Duration = Duration::from_millis(1000);
/// How often the adapter checks that the SSH connection is still up, and drops idle screens.
const HEALTH_INTERVAL: Duration = Duration::from_secs(1);
/// How often a wait that can't attach a stream checks the job's status.
const POLL_INTERVAL: Duration = Duration::from_millis(500);
/// How long the emulator of a job no channel streams is kept after its last use.
const SCREEN_IDLE: Duration = Duration::from_secs(60);
/// How long a channel whose exec request failed may take to close.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
/// The most of a job's output read from its spool at once for the recording.
const TAPE_PIECE: u64 = 1024 * 1024;
/// A job's output is taped only while the recorder holds less than this: half of `MAX_PENDING`,
/// so a large output never drops a record.
const TAPE_PENDING_MAX: usize = crate::recorder::MAX_PENDING / 2;
/// How often a paced tape looks at the recorder again.
const TAPE_PACE: Duration = Duration::from_millis(5);
/// How long a kill waits for the launches in progress to report.
const KILL_LAUNCH_WAIT: Duration = Duration::from_millis(500);
/// How a request is refused once the session is being killed.
const KILLED: &str = "the session is being killed";

/// `OpenExec`'s fields.
pub(crate) struct OpenExec {
    pub(crate) target: SshTarget,
    pub(crate) ttl_s: u64,
    pub(crate) max_sessions: u16,
    pub(crate) sudo_path: String,
    pub(crate) secrets: Vec<NamedSecret>,
    pub(crate) password: Option<NamedSecret>,
    /// A target reached over WebSocket.
    pub(crate) websocket: Option<salsa_ipc::WebSocketTransport>,
}

/// `ToAdapter::Kill`'s fields.
struct KillOrder {
    id: u64,
    jobs: Vec<String>,
    grace_ms: u32,
}

/// A request from the edge, with its IPC id.
enum Request {
    Job(u64, JobRequest),
    Fs(u64, FsRequest),
    /// The dev stats: the adapter's PSS.
    Stats(u64),
    /// The title of the window an act is in on an X display of the target's machine
    /// (`xrelay`).
    Window(u64, u32, Option<(u16, u16)>),
    /// The title of the window an act is in on the Windows desktop of the session's account
    /// (`winrelay`).
    WindowsTitle(u64, Option<(u16, u16)>),
}

/// Runs an agent session: `OpenExec` has arrived, and the session key is made. With
/// `recording`, the session's recording file (fd 5) and its setup, it records.
pub(crate) fn run(
    args: &Args,
    ipc: InheritedIpc,
    open: OpenExec,
    dial: std::os::fd::OwnedFd,
    key: SessionKey,
    recording: Option<(std::fs::File, salsa_ipc::RecordingSetup)>,
) -> Result<()> {
    let (out_tx, out_rx) = std::sync::mpsc::channel::<FromAdapter>();
    let (certs_tx, certs_rx) = mpsc::unbounded_channel::<certs::Answer>();
    let exchange = Exchange::new(key, out_tx.clone(), certs_rx);
    let writer = std::thread::Builder::new()
        .name("ipc-writer".into())
        .spawn(move || crate::ipc_writer(ipc, out_rx))?;
    let (requests_tx, requests) = mpsc::unbounded_channel::<Request>();
    let (kills_tx, kills) = mpsc::unbounded_channel::<KillOrder>();
    let stop_tx = Arc::new(watch::Sender::new(false));
    let stop = stop_tx.subscribe();
    // The recorder starts before the session connects; a failure under `fail_closed` ends the
    // session as a shutdown does, its end already recorded.
    let (recorder, recorded) = match recording {
        Some((file, setup)) => {
            let (edge, stopping) = (out_tx.clone(), stop_tx.clone());
            let hooks = crate::recorder::Hooks {
                edge: Box::new(move |m| {
                    let _ = edge.send(m);
                }),
                stop: Box::new(move || {
                    stopping.send_replace(true);
                }),
            };
            let (recorder, done) = Recorder::start(&args.session, file, setup, hooks)?;
            (Some(recorder), Some(done))
        }
        None => (None, None),
    };
    let reader_recorder = recorder.clone();
    let replies = out_tx.clone();
    std::thread::Builder::new()
        .name("ipc-reader".into())
        .spawn(move || {
            let recorder = reader_recorder;
            loop {
                let request = match ipc.recv::<ToAdapter>() {
                    Ok(Some(ToAdapter::Job { id, request })) => Request::Job(id, request),
                    Ok(Some(ToAdapter::Fs { id, request })) => Request::Fs(id, request),
                    Ok(Some(ToAdapter::Window { id, display, at })) => {
                        Request::Window(id, display, at)
                    }
                    Ok(Some(ToAdapter::WindowsTitle { id, at })) => Request::WindowsTitle(id, at),
                    Ok(Some(ToAdapter::Query {
                        id,
                        query: salsa_ipc::Query::Stats,
                    })) => Request::Stats(id),
                    // The recorder's counters, and the dev stall.
                    Ok(Some(ToAdapter::Query {
                        id,
                        query:
                            query @ (salsa_ipc::Query::Recording | salsa_ipc::Query::StallSpool(_)),
                    })) => {
                        let json = Recorder::answer(recorder.as_ref(), query);
                        let _ = replies.send(FromAdapter::Reply { id, json });
                        continue;
                    }
                    // The outage model's freeze: actions are held as under a recording behind.
                    Ok(Some(ToAdapter::Lock { locked })) => {
                        if let Some(r) = recorder.as_ref() {
                            r.lock(locked);
                        }
                        continue;
                    }
                    // The edge's records of a call: recorded at once, so before the call's job
                    // request, which follows it on this channel.
                    Ok(Some(ToAdapter::Record { kind, payload })) => {
                        take_record(recorder.as_ref(), kind, payload);
                        continue;
                    }
                    // Ahead of the requests queued before it.
                    Ok(Some(ToAdapter::Kill { id, jobs, grace_ms })) => {
                        let _ = kills_tx.send(KillOrder { id, jobs, grace_ms });
                        continue;
                    }
                    Ok(Some(ToAdapter::Shutdown)) | Ok(None) => break,
                    Ok(Some(
                        message @ (ToAdapter::Certificate { .. }
                        | ToAdapter::CertificateRefused { .. }),
                    )) => {
                        // Nothing waits for it if the session failed.
                        let _ = certs_tx.send(certs::answer_of(message));
                        continue;
                    }
                    Ok(Some(ToAdapter::AuthAnswer { round, .. })) => {
                        tracing::warn!(
                            round,
                            "dropping a prompt's answer: agent sessions never prompt"
                        );
                        continue;
                    }
                    Ok(Some(_)) => {
                        tracing::warn!("ignoring a message that isn't for exec mode");
                        continue;
                    }
                    Err(e) => {
                        tracing::warn!("IPC receive failed: {e}");
                        break;
                    }
                };
                if requests_tx.send(request).is_err() {
                    break;
                }
            }
            stop_tx.send_replace(true);
        })?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let local = tokio::task::LocalSet::new();
    let result = runtime.block_on(local.run_until(session(
        &args.session,
        open,
        dial,
        exchange,
        out_tx,
        Inbox { requests, kills },
        stop,
        recorder.clone(),
    )));
    // A task the session left holds what closes on drop by spawning (an SSH channel's stream,
    // as the Windows relay keeps one): dropped in the runtime's context.
    {
        let _context = runtime.enter();
        drop(local);
    }
    runtime.shutdown_timeout(Duration::from_millis(100));
    // The session recorded its end on every way out. The final segment is written within
    // FINAL_WRITE.
    if let (Some(recorder), Some(done)) = (recorder, recorded) {
        drop(recorder);
        let _ = done.recv_timeout(crate::recorder::FINAL_WRITE + Duration::from_millis(200));
    }
    let _ = writer.join();
    result
}

/// The largest lease mark the edge may send.
pub(crate) const MAX_LEASE_MARK: usize = 1024;

/// The largest `evidence` or `approval` event the edge may send.
pub(crate) use salsa_rec::MAX_EVIDENCE_EVENT;

/// A record from the edge: kinds 16–19 only, of at most `MAX_RECORD` bytes; kind 7
/// when it is a JSON object whose `event` is `"lease"` (at most
/// [`MAX_LEASE_MARK`] bytes; or `"watched"`, an admin's unlisted watch's mark, invisible
/// monitoring), or `"evidence"` or `"approval"` or
/// `"secret_typed"` (the field a vault secret was typed into,
/// which players blank) or `"secret_field_gone"` (where its blank ended), or `"mark"` or
/// `"mark_ended"` (what the agent drew on the desktop), at most [`MAX_EVIDENCE_EVENT`] bytes,
/// or `"secret_blanks"` (what a screen of the agent's
/// greyed), at most [`salsa_rec::blanks::MAX_BLANKS_EVENT`]; and kind 21, an `image` piece of
/// 41 to 65,576 bytes. It is recorded at the time the adapter takes it. Others are refused. A
/// session that doesn't record drops it.
pub(crate) fn take_record(recorder: Option<&Recorder>, kind: u8, payload: Vec<u8>) {
    use salsa_rec::kind as k;
    let Some(recorder) = recorder else { return };
    let known = match kind {
        k::CALL | k::REQUEST | k::REPLY_DATA | k::REPLY => {
            payload.len() <= salsa_rec::MAX_RECORD as usize
        }
        k::EVENT if payload.len() <= salsa_rec::blanks::MAX_BLANKS_EVENT => {
            match event_name(&payload).as_deref() {
                Some("lease" | "watched") => payload.len() <= MAX_LEASE_MARK,
                Some(
                    "evidence" | "approval" | "secret_typed" | "secret_field_gone" | "mark"
                    | "mark_ended",
                ) => payload.len() <= MAX_EVIDENCE_EVENT,
                Some("secret_blanks") => true,
                _ => false,
            }
        }
        k::IMAGE => {
            (salsa_rec::MIN_IMAGE_RECORD..=salsa_rec::MAX_IMAGE_RECORD).contains(&payload.len())
        }
        _ => false,
    };
    if !known {
        tracing::warn!(kind, bytes = payload.len(), "record refused");
        return;
    }
    recorder.push(recorder.t_us(std::time::Instant::now()), kind, payload);
}

/// A record from the edge in a person's session, which takes no other: an
/// admin's unlisted watch's mark (invisible monitoring), kind 7 whose `event` is `"watched"`, at
/// most [`MAX_LEASE_MARK`] bytes; or `"mark"` or `"mark_ended"` (what an
/// Ask's guide drew on the person's desktop), at most [`MAX_EVIDENCE_EVENT`]. Others are refused.
/// A session that doesn't record drops it. Whether it was taken.
pub(crate) fn take_person_record(recorder: Option<&Recorder>, kind: u8, payload: Vec<u8>) -> bool {
    let known = kind == salsa_rec::kind::EVENT
        && match event_name(&payload).as_deref() {
            Some("watched") => payload.len() <= MAX_LEASE_MARK,
            Some("mark" | "mark_ended") => payload.len() <= MAX_EVIDENCE_EVENT,
            _ => false,
        };
    if !known {
        tracing::warn!(kind, bytes = payload.len(), "record refused");
        return false;
    }
    if let Some(recorder) = recorder {
        recorder.push(recorder.t_us(std::time::Instant::now()), kind, payload);
    }
    true
}

/// An event record's name: its payload's `event`, when it is a JSON object with a string one.
fn event_name(payload: &[u8]) -> Option<String> {
    serde_json::from_slice::<serde_json::Value>(payload)
        .ok()?
        .as_object()?
        .get("event")?
        .as_str()
        .map(str::to_owned)
}

/// Under `recording: fail_closed`, while the recording is behind, a request that acts is refused
/// without doing anything: `shell_run`, `shell_write` with `chars`, `eof` or
/// `signal`, and `fs_write`. Reads, polls and waits carry on.
fn held(recorder: Option<&Recorder>, request: &Request) -> Option<JobError> {
    let recorder = recorder.filter(|r| r.frozen())?;
    let acts = match request {
        Request::Job(_, JobRequest::Run { .. }) | Request::Fs(_, FsRequest::Write(_)) => true,
        Request::Job(_, JobRequest::Write(w)) => w.acts(),
        // A person's resize of a watched job's terminal is theirs, not the agent's act.
        Request::Job(_, JobRequest::Size { .. } | JobRequest::Resize { .. })
        | Request::Fs(_, FsRequest::Read(_))
        | Request::Stats(_)
        | Request::Window(..)
        | Request::WindowsTitle(..) => false,
    };
    acts.then(|| {
        error(
            JobErrorCode::RecordingBehind,
            format!(
                "the session's recording is {} s behind: actions are held until it catches up; \
                 try again",
                recorder.freeze_after_s()
            ),
        )
    })
}

/// What the IPC reader hands the session: the requests, and the kill on its own lane.
struct Inbox {
    requests: mpsc::UnboundedReceiver<Request>,
    kills: mpsc::UnboundedReceiver<KillOrder>,
}

/// The ids a kill stops: every job the session launched and every id the
/// edge named, each a job id, once, sorted.
fn kill_ids(launched: &[String], named: &[String]) -> Vec<String> {
    let mut ids: Vec<String> = launched
        .iter()
        .chain(named)
        .filter(|j| salsa_ipc::valid_job_id(j))
        .cloned()
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// A request's work, decided in arrival order.
enum Work {
    Run(Admitted),
    Write(WriteJob),
    Size(String),
    Resize(String),
    Fs(FsRequest),
}

#[allow(clippy::too_many_arguments)]
async fn session(
    id: &str,
    open: OpenExec,
    dial: std::os::fd::OwnedFd,
    mut exchange: Exchange,
    out: std::sync::mpsc::Sender<FromAdapter>,
    inbox: Inbox,
    mut stop: watch::Receiver<bool>,
    recorder: Option<Recorder>,
) -> Result<()> {
    let Inbox {
        mut requests,
        mut kills,
    } = inbox;
    let end = |end: End| {
        if let Some(r) = &recorder {
            r.end(std::time::Instant::now(), &end);
        }
    };
    let OpenExec {
        target,
        ttl_s,
        max_sessions,
        sudo_path,
        secrets,
        password,
        websocket,
    } = open;
    let login = crate::login::Login {
        password,
        prompts: None,
    };
    let connected = tokio::select! {
        connected = crate::connect(&target, dial, websocket, &mut exchange, login, crate::SSH_WINDOW) => connected,
        _ = stop.wait_for(|&s| s) => {
            end(End::Closed);
            return Ok(());
        }
    };
    let (handle, renew_at) = match connected {
        Ok(connected) => connected,
        Err((code, message)) => {
            tracing::info!(session = %id, code = code.as_str(), "{message}");
            end(End::OpenFailed(code));
            let _ = out.send(FromAdapter::Failed { code, message });
            return Ok(());
        }
    };
    tracing::debug!(session = %id, host = %target.host, port = target.port, max_sessions, "agent session open");
    if let Some(r) = &recorder {
        r.event(
            std::time::Instant::now(),
            serde_json::json!({"event": "opened"}),
        );
    }
    if let Err(e) = out
        .send(FromAdapter::Opened)
        .context("the IPC writer is gone")
    {
        end(End::Closed);
        return Err(e);
    }
    tokio::spawn(exchange.renew(renew_at));
    let engine = Rc::new(Engine {
        handle,
        ttl_s,
        max_sessions: max_sessions.max(2),
        live: Mutex::default(),
        slots: Mutex::default(),
        released: watch::Sender::new(0),
        screens: RefCell::default(),
        sizes: RefCell::default(),
        resizing: RefCell::default(),
        out: out.clone(),
        stop: stop.clone(),
        ending: Cell::new(false),
        sudo_path,
        masker: RefCell::new(Rc::new(Masker::new(secrets.into_iter().map(|s| s.value)))),
        recorder: recorder.clone(),
        tapes: RefCell::default(),
        launched: RefCell::default(),
        running: RefCell::default(),
        running_sent: Cell::new(None),
        killing: Cell::new(false),
        cut: watch::Sender::new(false),
        windows: tokio::sync::Mutex::default(),
    });

    // Requests in progress: whether each is an fs request, by IPC id, so shutdown can answer
    // any that don't answer themselves.
    let pending: Arc<Mutex<HashMap<u64, bool>>> = Arc::default();
    let mut tasks = JoinSet::new();
    let mut health = tokio::time::interval(HEALTH_INTERVAL);
    loop {
        tokio::select! {
            biased;
            Some(order) = kills.recv() => {
                if !engine.killing.get() {
                    tracing::info!(session = %id, jobs = order.jobs.len(), "killing the session's jobs");
                    engine.begin_kill();
                    spawn_local(engine.clone().kill(order));
                }
            }
            request = requests.recv() => {
                let Some(request) = request else { break };
                // Refused once the session is being killed, or while the recording is behind: it
                // does nothing, now or later.
                if let Some(e) = engine.refused().or_else(|| held(recorder.as_ref(), &request)) {
                    let answer = match request {
                        Request::Fs(rid, _) => Answer::Fs(Err(e)).message(rid),
                        Request::Job(rid, _) | Request::Stats(rid) => Answer::Job(Err(e)).message(rid),
                        Request::Window(rid, ..) | Request::WindowsTitle(rid, _) => {
                            FromAdapter::Window { id: rid, title: Err(e.message) }
                        }
                    };
                    let _ = out.send(answer);
                    continue;
                }
                // A shell_run starts or queues here, so queued jobs keep the requests' order.
                let (rid, work) = match request {
                    // The edge made the job's id, and recorded it before it sent the request.
                    Request::Job(rid, JobRequest::Run { job, .. }) if !salsa_ipc::valid_job_id(&job) => {
                        let e = internal(format!("the edge sent a job id {job:?} that isn't one"));
                        let _ = out.send(Answer::Job(Err(e)).message(rid));
                        continue;
                    }
                    Request::Job(rid, JobRequest::Run { job, run }) => {
                        (rid, Work::Run(engine.admit(job, run)))
                    }
                    Request::Job(rid, JobRequest::Write(w)) => (rid, Work::Write(w)),
                    Request::Job(rid, JobRequest::Size { job }) => (rid, Work::Size(job)),
                    // The emulator takes the size here, in the requests' order, before the job
                    // redraws at it; the target's terminal follows in the task.
                    Request::Job(rid, JobRequest::Resize { job, size }) => {
                        engine.want_size(&job, size);
                        (rid, Work::Resize(job))
                    }
                    Request::Fs(rid, f) => (rid, Work::Fs(f)),
                    Request::Stats(rid) => {
                        let json = serde_json::json!({ "pss_kb": salsa_sandbox::pss::pss_kb() });
                        let _ = out.send(FromAdapter::Reply { id: rid, json: json.to_string() });
                        continue;
                    }
                    // Answered by its task whatever happens, within its deadline: never pending
                    // at shutdown.
                    Request::Window(rid, display, at) => {
                        let (engine, out) = (engine.clone(), out.clone());
                        tasks.spawn_local(async move {
                            let title = engine.window(display, at).await;
                            let _ = out.send(FromAdapter::Window { id: rid, title });
                        });
                        continue;
                    }
                    // Answered by its task whatever happens: within its deadline, or, the first
                    // (the relay's start), within `winrelay::OPEN`.
                    Request::WindowsTitle(rid, at) => {
                        let (engine, out) = (engine.clone(), out.clone());
                        tasks.spawn_local(async move {
                            let title = engine.windows_title(at).await;
                            let _ = out.send(FromAdapter::Window { id: rid, title });
                        });
                        continue;
                    }
                };
                let fs = matches!(work, Work::Fs(_));
                pending.lock().unwrap_or_else(|e| e.into_inner()).insert(rid, fs);
                let (engine, out, pending) = (engine.clone(), out.clone(), pending.clone());
                tasks.spawn_local(async move {
                    let reply = match work {
                        Work::Run(a) => Answer::Job(engine.run(a).await),
                        Work::Write(w) => Answer::Job(engine.write(w).await),
                        Work::Size(job) => Answer::Job(engine.size(&job).await),
                        Work::Resize(job) => Answer::Job(engine.resize(&job).await),
                        Work::Fs(f) => Answer::Fs(engine.fs(f).await),
                    };
                    if pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&rid).is_some() {
                        let _ = out.send(reply.message(rid));
                    }
                });
            }
            Some(_) = tasks.join_next() => {}
            _ = stop.wait_for(|&s| s) => break,
            _ = health.tick() => {
                if engine.handle.is_closed() {
                    tracing::info!(session = %id, "the SSH connection closed");
                    engine.ending.set(true);
                    end(End::TargetClosed);
                    let _ = out.send(FromAdapter::Failed {
                        code: FailCode::TargetClosed,
                        message: "the SSH connection to the target closed".into(),
                    });
                    return Ok(());
                }
                engine.sweep_screens();
            }
        }
    }
    // Waiting requests see `stop` and answer with the job's current state.
    tracing::debug!(session = %id, "shutting down");
    let _ = tokio::time::timeout(ANSWER_TIMEOUT, async {
        while tasks.join_next().await.is_some() {}
    })
    .await;
    engine.ending.set(true);
    for (rid, fs) in pending.lock().unwrap_or_else(|e| e.into_inner()).drain() {
        let e = unavailable("the session is shutting down");
        let answer = if fs {
            Answer::Fs(Err(e))
        } else {
            Answer::Job(Err(e))
        };
        let _ = out.send(answer.message(rid));
    }
    end(End::Closed);
    disconnect(&engine.handle).await;
    Ok(())
}

/// A request's answer.
enum Answer {
    Job(JobReply),
    Fs(FsReply),
}

impl Answer {
    fn message(self, id: u64) -> FromAdapter {
        match self {
            Self::Job(reply) => FromAdapter::Job { id, reply },
            Self::Fs(reply) => FromAdapter::Fs { id, reply },
        }
    }
}

pub(crate) fn error(code: JobErrorCode, message: impl Into<String>) -> JobError {
    JobError {
        code,
        message: message.into(),
    }
}

fn unavailable(message: impl Into<String>) -> JobError {
    error(JobErrorCode::TargetUnavailable, message)
}

fn internal(message: impl Into<String>) -> JobError {
    error(JobErrorCode::Internal, message)
}

fn not_found(job: &str) -> JobError {
    error(JobErrorCode::NotFound, salsa_ipc::unknown_job_message(job))
}

fn out_of_bounds(offset: u64, size: u64) -> JobError {
    error(
        JobErrorCode::OutOfBounds,
        format!("offset {offset} is past the end of the output, which is {size} bytes"),
    )
}

fn no_tty(job: &str) -> JobError {
    error(
        JobErrorCode::PreconditionFailed,
        format!("job {job} has no terminal, so it has no screen: start it with tty: true"),
    )
}

fn broke() -> JobError {
    unavailable("the SSH connection to the target broke during the request")
}

/// A script's output, once its channel has closed.
#[derive(Debug, Default)]
struct Output {
    stdout: Vec<u8>,
    controls: Vec<Control>,
}

/// The error for a script whose `/bin/sh` printed `lines` instead of its control lines.
fn sh_failed<S: std::borrow::Borrow<str>>(lines: &[S]) -> JobError {
    internal(format!("the target's /bin/sh failed: {}", lines.join("; ")))
}

/// Splits a script's stderr into lines.
#[derive(Debug, Default)]
struct Lines(Vec<u8>);

impl Lines {
    /// The longest line kept whole.
    const MAX: usize = 64 * 1024;

    fn push(&mut self, data: &[u8]) -> Vec<String> {
        self.0.extend_from_slice(data);
        let mut lines = Vec::new();
        while let Some(i) = self.0.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.0.drain(..=i).collect();
            lines.push(String::from_utf8_lossy(&line[..i]).into_owned());
        }
        if self.0.len() > Self::MAX {
            lines.push(String::from_utf8_lossy(&std::mem::take(&mut self.0)).into_owned());
        }
        lines
    }

    fn rest(&mut self) -> Option<String> {
        (!self.0.is_empty())
            .then(|| String::from_utf8_lossy(&std::mem::take(&mut self.0)).into_owned())
    }
}

/// A job whose output a channel streams, or a queued job.
struct Job {
    id: String,
    /// The offset its stream starts at.
    from: u64,
    /// A tty job's size.
    tty: Option<TtySize>,
    state: Mutex<State>,
    /// Bumped on every change of `state` but its output.
    changed: watch::Sender<u64>,
    /// Notified when output arrives: the job's tape takes it.
    appended: tokio::sync::Notify,
}

struct State {
    /// Waiting for a job slot: nothing exists on the target yet.
    queued: bool,
    /// When the script reported `salsa:started`.
    started: Option<Instant>,
    /// Why the start failed.
    failed: Option<JobError>,
    /// A channel is streaming the job's output.
    streaming: bool,
    /// The final report, once the job has ended.
    end_report: Option<Report>,
    /// The latest bytes, from `ring_start` to `end()`.
    ring: Vec<u8>,
    ring_start: u64,
}

impl State {
    /// The output bytes known: the stream's start plus the bytes it delivered.
    fn end(&self) -> u64 {
        self.ring_start + self.ring.len() as u64
    }
}

impl Job {
    fn new(id: String, from: u64, tty: Option<TtySize>) -> Arc<Self> {
        Arc::new(Self {
            id,
            from,
            tty,
            state: Mutex::new(State {
                queued: false,
                started: None,
                failed: None,
                streaming: true,
                end_report: None,
                ring: Vec::new(),
                ring_start: from,
            }),
            changed: watch::Sender::new(0),
            appended: tokio::sync::Notify::new(),
        })
    }

    fn update<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        let result = f(&mut self.lock());
        self.changed.send_modify(|v| *v += 1);
        result
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn read<T>(&self, f: impl FnOnce(&State) -> T) -> T {
        f(&self.lock())
    }

    /// Appends output, and returns its offset. Waiters don't wait on output, so this doesn't
    /// bump `changed`.
    fn append(&self, data: &[u8]) -> u64 {
        let mut s = self.lock();
        let from = s.end();
        s.ring.extend_from_slice(data);
        if s.ring.len() > 2 * RING {
            let excess = s.ring.len() - RING;
            s.ring.drain(..excess);
            s.ring_start += excess as u64;
        }
        drop(s);
        self.appended.notify_one();
        from
    }

    /// The bytes `[from, to)`, if the ring still holds them.
    fn cached(&self, (from, to): (u64, u64)) -> Option<Vec<u8>> {
        self.read(|s| {
            (from >= s.ring_start && to <= s.end()).then(|| {
                s.ring[(from - s.ring_start) as usize..(to - s.ring_start) as usize].to_vec()
            })
        })
    }

    /// Waits until the start is reported (or failed, or the stream ended).
    async fn started(&self) -> Result<Instant, JobError> {
        let mut changed = self.changed.subscribe();
        let wait = async {
            loop {
                let state = self.read(|s| (s.started, s.failed.clone(), s.streaming));
                match state {
                    (_, Some(e), _) => return Err(e),
                    (Some(at), None, _) => return Ok(at),
                    (None, None, false) => {
                        return Err(unavailable(
                            "the target closed the channel before the job started",
                        ));
                    }
                    (None, None, true) => {}
                }
                if changed.changed().await.is_err() {
                    return Err(internal("the job's stream went away"));
                }
            }
        };
        tokio::time::timeout(START_TIMEOUT, wait)
            .await
            .unwrap_or_else(|_| Err(unavailable("the job didn't start within 30 s")))
    }
}

/// The channels in use, and the queued jobs.
///
/// Short scripts may use any channel no job slot holds or has reserved: `short + jobs <
/// max_sessions`. A reserved job slot opens its channel once `short + jobs <= max_sessions`, so
/// at most `max_sessions` channels are ever open.
#[derive(Default)]
struct Slots {
    /// Job slots held or reserved: at most `max_sessions − 1`.
    jobs: u16,
    /// Channels short scripts hold.
    short: u16,
    /// Queued jobs, in the order their `shell_run`s arrived.
    queue: VecDeque<(Arc<Job>, RunJob)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Short,
    Job,
}

/// A channel slot of either kind, held until the target has freed the channel's session. Dropped
/// before a channel opened, it frees the slot at once.
struct Lease {
    engine: Rc<Engine>,
    kind: Kind,
}

impl Lease {
    fn new(engine: Rc<Engine>, kind: Kind) -> Self {
        Self { engine, kind }
    }

    /// Frees the slot of a channel that opened, once the target has freed its session too: its
    /// CLOSE and ours have been sent, and sshd frees the session before it answers what follows
    /// our CLOSE (a ping), though not before it reads it.
    async fn release(self) {
        let _ = self.engine.handle.send_ping().await;
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.engine.release(self.kind);
    }
}

/// A tty job's emulator: the screen after the output bytes `[0, fed)`.
struct Emulator {
    term: salsa_term::Terminal,
    fed: u64,
    /// When a request last read it.
    used: Instant,
    /// Why feeding failed: the screen can't be trusted.
    broken: Option<String>,
    /// The output bytes it skips (`WriteJob::withheld`): a screen that read other ones is
    /// built again from offset 0.
    withheld: Vec<(u64, u64)>,
}

impl Emulator {
    fn new(size: TtySize, withheld: &[(u64, u64)]) -> Result<Self, JobError> {
        let term = salsa_term::Terminal::new(size.cols, size.rows, salsa_term::DEFAULT_SCROLLBACK)
            .map_err(|e| internal(format!("creating the screen's emulator: {e}")))?;
        Ok(Self {
            term,
            fed: 0,
            used: Instant::now(),
            broken: None,
            withheld: withheld.to_vec(),
        })
    }

    /// Feeds the bytes that start at offset `from`, skipping those it has already seen. Bytes
    /// that start past `fed` would leave a gap, so they are left for [`Engine::screen`] to read.
    fn feed_at(&mut self, from: u64, data: &[u8]) {
        if from > self.fed || from + data.len() as u64 <= self.fed {
            return;
        }
        let rest = &data[(self.fed - from) as usize..];
        let at = self.fed;
        for (a, b) in kept(&self.withheld, (at, at + rest.len() as u64)) {
            if let Err(e) = self.term.feed(&rest[(a - at) as usize..(b - at) as usize]) {
                self.broken.get_or_insert_with(|| e.to_string());
            }
        }
        // Query responses, clipboard writes and policy events are discarded.
        let _ = self.term.take_responses();
        let _ = self.term.take_clipboard();
        let _ = self.term.take_policy_events();
        self.fed += rest.len() as u64;
    }

    /// Takes the terminal's new size (a watched job's, resized by its lease holder): what it
    /// already shows is laid out again, and what follows is fed at it.
    fn resize(&mut self, size: TtySize) {
        if (self.term.cols(), self.term.rows()) == (size.cols, size.rows) {
            return;
        }
        if let Err(e) = self.term.resize(size.cols, size.rows) {
            self.broken.get_or_insert_with(|| e.to_string());
        }
    }

    /// The screen, as it is.
    #[cfg(test)]
    fn screen(&mut self) -> Result<JobScreen, JobError> {
        self.masked_screen(&Masker::new(std::iter::empty()))
    }

    /// The screen, with the secrets it shows masked: each byte of one is `*`, as in a window
    /// ([`Masker::mask`]).
    ///
    /// - **Found:** a secret within a row, and one the terminal wrapped onto the rows that
    ///   follow. Rows the terminal wrapped are searched as one text, each at its full width, so a
    ///   space of the secret in a row's last columns counts.
    /// - **Not found:** a secret across rows the terminal didn't wrap (a program that moved the
    ///   cursor or sent a newline inside it), and one drawn in pieces or out of order. Only the
    ///   output's bytes say that those were one, and a window of them masks it.
    fn masked_screen(&mut self, masker: &Masker) -> Result<JobScreen, JobError> {
        if let Some(e) = &self.broken {
            return Err(internal(format!("the screen's emulator failed: {e}")));
        }
        let s = self
            .term
            .snapshot()
            .map_err(|e| internal(format!("reading the screen: {e}")))?;
        let mut lines = s.lines();
        let mut y = 0;
        while !masker.is_empty() && y < s.rows {
            // A line: this row and each one the terminal wrapped it onto, untrimmed.
            let first = usize::from(y);
            let (mut text, mut ends) = (Vec::new(), Vec::new());
            loop {
                for cell in s.row(y) {
                    match (cell.width, cell.text.is_empty()) {
                        (0, _) => {}
                        (_, true) => text.push(b' '),
                        (_, false) => text.extend_from_slice(cell.text.as_bytes()),
                    }
                }
                ends.push(text.len());
                y += 1;
                if y >= s.rows || !self.term.wrapped(y - 1) {
                    break;
                }
            }
            masker.mask(&mut text);
            let mut from = 0;
            for (line, end) in lines[first..].iter_mut().zip(ends) {
                // A `*` is one byte: a character masked in part leaves bytes that are none.
                let row = String::from_utf8_lossy(&text[from..end]);
                *line = row.trim_end_matches(' ').to_owned();
                from = end;
            }
        }
        Ok(JobScreen {
            cols: s.cols,
            rows: s.rows,
            cursor_row: s.cursor.y.min(s.rows.saturating_sub(1)),
            cursor_col: s.cursor.x.min(s.cols.saturating_sub(1)),
            cursor_visible: s.cursor.visible,
            alt_screen: s.alt_screen,
            lines,
        })
    }
}

/// A `shell_run`, started or queued in arrival order.
struct Admitted {
    job: Arc<Job>,
    queued: bool,
    arrived: Instant,
    yield_ms: u64,
    max_output_tokens: u32,
    view: JobView,
}

struct Engine {
    handle: Handle<Client>,
    ttl_s: u64,
    max_sessions: u16,
    /// Jobs whose output a channel streams, and queued jobs, by id.
    live: Mutex<HashMap<String, Arc<Job>>>,
    slots: Mutex<Slots>,
    /// Bumped whenever a slot frees.
    released: watch::Sender<u64>,
    /// The tty jobs' emulators, by job id. Only this thread touches them.
    screens: RefCell<HashMap<String, Emulator>>,
    /// The tty jobs whose watch's lease holder resized their terminal, by job id: the newest size.
    /// Their screens are at it.
    sizes: RefCell<HashMap<String, TtySize>>,
    /// The jobs whose terminal a resize script is resizing on the target now.
    resizing: RefCell<HashSet<String>>,
    out: std::sync::mpsc::Sender<FromAdapter>,
    stop: watch::Receiver<bool>,
    /// The session is ending: no queued job starts any more.
    ending: Cell<bool>,
    /// The target's sudo.
    sudo_path: String,
    /// The vault secrets bound to the target when the session opened, and every sudo secret a
    /// job was given since, masked in every job's output.
    /// Shared, so a window's view of it is a cheap clone; adding copies it.
    masker: RefCell<Rc<Masker>>,
    /// The session's recorder, when it records.
    recorder: Option<Recorder>,
    /// Each streamed job's tape, by job id: what of its output is recorded.
    /// Each is driven by one stream's task at a time.
    tapes: RefCell<HashMap<String, Rc<tokio::sync::Mutex<Taping>>>>,
    /// Every job the session launched, in order: a kill stops each that still runs.
    launched: RefCell<Vec<String>>,
    /// The launched jobs whose streams run.
    running: RefCell<HashSet<String>>,
    /// The last `Running` count sent.
    running_sent: Cell<Option<u32>>,
    /// A kill is under way: requests are refused, and no job launches.
    killing: Cell<bool>,
    /// The kill ends the session's streams and short scripts, so a channel is free for it.
    cut: watch::Sender<bool>,
    /// The relay to the Windows window reader (`winrelay`), once a read started it.
    windows: tokio::sync::Mutex<winrelay::Slot<russh::ChannelStream<Msg>>>,
}

/// A job's tape.
struct Taping {
    tape: Tape,
    /// Its output is recorded through its final size, or a read failed: nothing more is recorded.
    done: bool,
}

impl Engine {
    fn live(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Job>>> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn slots(&self) -> std::sync::MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Reserves a job slot for a new stream if one is free and no job is queued for it.
    fn reserve_job_slot(&self, slots: &mut Slots) -> bool {
        let free = slots.queue.is_empty() && slots.jobs < self.max_sessions - 1;
        if free {
            slots.jobs += 1;
        }
        free
    }

    /// Tells the edge how many jobs are queued.
    fn report_queued(&self) {
        let count = self.slots().queue.len() as u32;
        let _ = self.out.send(FromAdapter::Queued { count });
    }

    /// Tells the edge how many of the session's jobs run or are queued, when that changed.
    fn report_running(&self) {
        let count = (self.running.borrow().len() + self.slots().queue.len()) as u32;
        if self.running_sent.replace(Some(count)) != Some(count) {
            let _ = self.out.send(FromAdapter::Running { count });
        }
    }

    /// Job `id` is about to launch: the kill stops it, and it counts as running.
    fn launching(&self, id: &str) {
        self.launched.borrow_mut().push(id.to_owned());
        self.running.borrow_mut().insert(id.to_owned());
    }

    /// Job `id`'s stream ended, or its start failed: it no longer counts as running.
    fn not_running(&self, id: &str) {
        if self.running.borrow_mut().remove(id) {
            self.report_running();
        }
    }

    /// Job `id` ended, or never started: the edge hears of it, before
    /// the `Running` count that no longer holds it. A stream cut while its job still runs (a
    /// suspend) isn't an end.
    fn ended(&self, id: &str) {
        let _ = self.out.send(FromAdapter::JobEnded { job: id.to_owned() });
    }

    /// Why a new request is refused: the session is being killed.
    fn refused(&self) -> Option<JobError> {
        self.killing.get().then(|| unavailable(KILLED))
    }

    /// The kill's first step, at once: refuse new requests, and drop the queued jobs, which never
    /// start.
    fn begin_kill(&self) {
        self.killing.set(true);
        self.ending.set(true);
        let dropped: Vec<_> = self.slots().queue.drain(..).collect();
        for (job, _) in dropped {
            tracing::info!(job = %job.id, "queued job dropped by the kill");
            job.update(|s| {
                s.queued = false;
                s.streaming = false;
                s.failed = Some(unavailable(KILLED));
            });
            self.forget(&job);
        }
        self.report_queued();
        self.report_running();
    }

    /// The rest of the kill: waits for the launches in progress to report,
    /// at most [`KILL_LAUNCH_WAIT`]; ends the streams and short scripts; then runs the kill script
    /// on every job the session launched and the ids the edge named, and answers `Killed`.
    async fn kill(self: Rc<Self>, order: KillOrder) {
        let launching: Vec<Arc<Job>> = {
            let running = self.running.borrow();
            self.live()
                .values()
                .filter(|j| running.contains(&j.id))
                .filter(|j| j.read(|s| s.started.is_none() && s.failed.is_none() && s.streaming))
                .cloned()
                .collect()
        };
        let _ = tokio::time::timeout(KILL_LAUNCH_WAIT, async {
            for job in &launching {
                let _ = job.started().await;
            }
        })
        .await;
        self.cut.send_replace(true);
        let ids = kill_ids(&self.launched.borrow(), &order.jobs);
        let (mut stopped, mut forced, mut error) = (Vec::new(), Vec::new(), None);
        match self
            .run_script(&script::kill(&ids, order.grace_ms), false)
            .await
        {
            Ok(out) => {
                let mut done = false;
                for c in &out.controls {
                    match c {
                        Control::Stopped(j) => stopped.push(j.clone()),
                        Control::Forced(j) => forced.push(j.clone()),
                        Control::Killed => done = true,
                        _ => {}
                    }
                }
                if !done {
                    error = Some(self.no_answer(&out).message);
                }
            }
            Err(e) => error = Some(e.message),
        }
        stopped.sort();
        forced.sort();
        tracing::info!(stopped = stopped.len(), forced = forced.len(), error = ?error, "the session's jobs killed");
        let _ = self.out.send(FromAdapter::Killed {
            id: order.id,
            stopped,
            forced,
            error,
        });
    }

    /// Frees a slot; a freed job slot starts the oldest queued job, unless the session is ending.
    fn release(self: &Rc<Self>, kind: Kind) {
        let promoted = {
            let mut slots = self.slots();
            match kind {
                Kind::Short => slots.short -= 1,
                Kind::Job => slots.jobs -= 1,
            }
            let ending = *self.stop.borrow() || self.ending.get();
            if !ending && slots.jobs < self.max_sessions - 1 {
                slots.queue.pop_front().inspect(|_| slots.jobs += 1)
            } else {
                None
            }
        };
        self.released.send_modify(|v| *v += 1);
        if let Some((job, run)) = promoted {
            tracing::info!(job = %job.id, "queued job starting");
            job.update(|s| {
                s.queued = false;
                s.streaming = true;
            });
            self.launching(&job.id);
            self.report_queued();
            self.report_running();
            spawn_local(self.clone().start(job, run));
        }
    }

    /// Waits until `ready` holds for the slots, checking again whenever a slot frees.
    async fn until(&self, mut ready: impl FnMut(&mut Slots) -> bool) {
        let mut released = self.released.subscribe();
        let _ = released.wait_for(|_| ready(&mut self.slots())).await;
    }

    /// A short script's channel, once one is free.
    async fn short(self: &Rc<Self>) -> Lease {
        self.until(|slots| {
            let free = slots.short + slots.jobs < self.max_sessions;
            if free {
                slots.short += 1;
            }
            free
        })
        .await;
        Lease::new(self.clone(), Kind::Short)
    }

    /// Waits until a reserved job slot's channel fits beside the short scripts' channels.
    async fn job_channel(&self) {
        self.until(|slots| slots.short + slots.jobs <= self.max_sessions)
            .await;
    }

    /// Opens a channel for `lease` and starts `script` under `/bin/sh -s`, its stdin closed after
    /// it.
    async fn exec(
        self: &Rc<Self>,
        script: &str,
        lease: Lease,
    ) -> Result<(russh::Channel<Msg>, Lease), JobError> {
        if lease.kind == Kind::Job {
            self.job_channel().await;
            // No job launches once the session is being killed.
            if self.killing.get() {
                return Err(unavailable(KILLED));
            }
        }
        let mut channel = self
            .handle
            .channel_open_session()
            .await
            .map_err(|e| self.broken("the target refused a new channel", e))?;
        match self.start_script(&mut channel, script).await {
            Ok(()) => Ok((channel, lease)),
            Err(e) => {
                // Close the channel, so the target frees its session, then free the slot.
                let _ = channel.close().await;
                let _ =
                    tokio::time::timeout(CLOSE_TIMEOUT, pump(&mut channel, |_| {}, |_| {})).await;
                spawn_local(lease.release());
                Err(e)
            }
        }
    }

    async fn start_script(
        &self,
        channel: &mut russh::Channel<Msg>,
        script: &str,
    ) -> Result<(), JobError> {
        channel
            .exec(true, "/bin/sh -s")
            .await
            .map_err(|e| self.broken("starting /bin/sh -s", e))?;
        crate::expect_success(channel, "the exec request")
            .await
            .map_err(|(_, message)| unavailable(message))?;
        channel
            .data(script.as_bytes())
            .await
            .map_err(|e| self.broken("sending the script", e))?;
        channel
            .eof()
            .await
            .map_err(|e| self.broken("sending the script", e))
    }

    fn broken(&self, what: &str, e: russh::Error) -> JobError {
        if self.handle.is_closed() {
            unavailable(format!(
                "the SSH connection to the target broke ({what}: {e})"
            ))
        } else {
            unavailable(format!("{what}: {e}"))
        }
    }

    /// Runs `script` to the end on a short script's channel and collects its output. A kill
    /// cuts it short.
    async fn script(self: &Rc<Self>, script: &str) -> Result<Output, JobError> {
        self.run_script(script, true).await
    }

    /// [`Engine::script`]; the kill's own script isn't `cuttable`.
    async fn run_script(self: &Rc<Self>, script: &str, cuttable: bool) -> Result<Output, JobError> {
        let lease = self.short().await;
        let (mut channel, lease) = self.exec(script, lease).await?;
        let mut stdout = Vec::new();
        let mut controls = Vec::new();
        let on_data = |data: &[u8]| stdout.extend_from_slice(data);
        let on_line = |line: &str| controls.push(Control::parse(line));
        if cuttable {
            self.pump_cut(&mut channel, on_data, on_line).await;
        } else {
            pump(&mut channel, on_data, on_line).await;
        }
        drop(channel);
        spawn_local(lease.release());
        Ok(Output { stdout, controls })
    }

    /// A file request: the `sftp` subsystem on a short script's channel,
    /// closed when the request is done. A kill cuts it short, so it never holds the channel the
    /// kill's script needs.
    async fn fs(self: &Rc<Self>, request: FsRequest) -> FsReply {
        let lease = self.short().await;
        let mut channel = self
            .handle
            .channel_open_session()
            .await
            .map_err(|e| self.broken("the target refused a new channel", e))?;
        let mut cut = self.cut.subscribe();
        let result = tokio::select! {
            biased;
            _ = cut.wait_for(|&c| c) => Err(unavailable(KILLED)),
            result = self.sftp(&mut channel, &request) => result,
        };
        // sftp-server exits at end-of-file, and then the target closes the channel.
        let _ = channel.eof().await;
        if tokio::time::timeout(CLOSE_TIMEOUT, pump(&mut channel, |_| {}, |_| {}))
            .await
            .is_err()
        {
            let _ = channel.close().await;
        }
        drop(channel);
        spawn_local(lease.release());
        result.map_err(|e| match e.code {
            JobErrorCode::TargetUnavailable if self.handle.is_closed() => broke(),
            _ => e,
        })
    }

    /// The title of the window at `at` (else with the focus) on X display `:display` of the
    /// target's machine (`xrelay`): over a short script's channel that runs the relay, closed as
    /// the read ends, all of it within `salsa_xwindow::DEADLINE`.
    async fn window(
        self: &Rc<Self>,
        display: u32,
        at: Option<(u16, u16)>,
    ) -> Result<String, String> {
        let deadline = Instant::now() + salsa_xwindow::DEADLINE;
        let read = async {
            let lease = self.short().await;
            let result = async {
                let channel = self
                    .handle
                    .channel_open_session()
                    .await
                    .map_err(|e| self.broken("the target refused a new channel", e).message)?;
                channel
                    .exec(true, xrelay::command(display))
                    .await
                    .map_err(|e| self.broken("starting the relay", e).message)?;
                // The exec's answer comes before the relay's bytes, on the stream.
                xrelay::title(channel.into_stream(), at, deadline).await
            }
            .await;
            spawn_local(lease.release());
            result
        };
        match tokio::time::timeout_at(deadline, read).await {
            Ok(result) => result,
            Err(_) => Err(format!("no title within {:?}", salsa_xwindow::DEADLINE)),
        }
    }

    /// The title of the window at `at` (else the foreground window) on the Windows desktop of the
    /// session's account (`winrelay`): over the session's relay to its window reader, started at
    /// the first read and kept, within `salsa_xwindow::DEADLINE` once it runs. Reads take turns
    /// on it. The relay holds no short script's slot: this session runs nothing else (the edge's
    /// window reader opened it).
    async fn windows_title(self: &Rc<Self>, at: Option<(u16, u16)>) -> Result<String, String> {
        let deadline = Instant::now() + salsa_xwindow::DEADLINE;
        let mut slot = self.windows.lock().await;
        if slot.relay.is_none() {
            if let Some((when, why)) = &slot.failed
                && when.elapsed() < winrelay::RETRY
            {
                return Err(format!(
                    "the relay failed to start {:?} ago: {why}",
                    when.elapsed()
                ));
            }
            match self.start_windows_relay().await {
                Ok(relay) => {
                    slot.relay = Some(relay);
                    slot.failed = None;
                }
                Err(why) => {
                    slot.failed = Some((Instant::now(), why.clone()));
                    return Err(why);
                }
            }
        }
        if Instant::now() >= deadline {
            return Err("the relay started after the read's deadline".to_owned());
        }
        let relay = slot.relay.as_mut().expect("started above");
        let title = relay.title(at, deadline).await;
        if title.is_err() {
            // Its state is unknown: the next read starts another.
            slot.relay = None;
        }
        title
    }

    /// Starts the relay to the Windows window reader, within `winrelay::OPEN`.
    async fn start_windows_relay(
        self: &Rc<Self>,
    ) -> Result<winrelay::Relay<russh::ChannelStream<Msg>>, String> {
        let deadline = Instant::now() + winrelay::OPEN;
        let start = async {
            let channel = self
                .handle
                .channel_open_session()
                .await
                .map_err(|e| self.broken("the target refused a new channel", e).message)?;
            channel
                .exec(true, winrelay::command())
                .await
                .map_err(|e| self.broken("starting the relay", e).message)?;
            winrelay::Relay::open(channel.into_stream(), deadline).await
        };
        tokio::time::timeout_at(deadline, start)
            .await
            .map_err(|_| format!("the relay didn't start within {:?}", winrelay::OPEN))?
    }

    async fn sftp(&self, channel: &mut russh::Channel<Msg>, request: &FsRequest) -> FsReply {
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|e| self.broken("requesting the sftp subsystem", e))?;
        match crate::expect_success(channel, "the sftp subsystem").await {
            Ok(()) => {}
            Err((FailCode::Internal, _)) => {
                return Err(internal("the target has no SFTP subsystem"));
            }
            Err((_, message)) => return Err(unavailable(message)),
        }
        let mut sftp = Sftp::init(ChannelWire(channel))
            .await
            .map_err(|e| fs::sftp_error(e, "the SFTP session"))?;
        match request {
            FsRequest::Read(r) => fs::read(&mut sftp, r).await.map(FsResult::Read),
            FsRequest::Write(w) => fs::write(&mut sftp, w).await.map(FsResult::Written),
        }
    }

    /// [`pump`], until a kill cuts the channel: then it closes it, and reads on until the target
    /// closes it too, for at most [`CLOSE_TIMEOUT`].
    async fn pump_cut(
        &self,
        channel: &mut russh::Channel<Msg>,
        on_data: impl FnMut(&[u8]),
        on_line: impl FnMut(&str),
    ) {
        let mut cut = self.cut.subscribe();
        let was_cut = tokio::select! {
            biased;
            () = pump(channel, on_data, on_line) => false,
            _ = cut.wait_for(|&c| c) => true,
        };
        if was_cut {
            let _ = channel.close().await;
            let _ = tokio::time::timeout(CLOSE_TIMEOUT, pump(channel, |_| {}, |_| {})).await;
        }
    }

    /// The error for a script that ended without the control line it should have printed.
    fn no_answer(&self, out: &Output) -> JobError {
        if self.handle.is_closed() {
            broke()
        } else {
            let other: Vec<&str> = out
                .controls
                .iter()
                .filter_map(|c| match c {
                    Control::Other(l) => Some(l.as_str()),
                    _ => None,
                })
                .collect();
            if other.is_empty() {
                internal("the target's /bin/sh ended without an answer")
            } else {
                sh_failed(&other)
            }
        }
    }

    /// Starts a `shell_run`'s job if a job slot is free and no job is queued, and queues it
    /// otherwise.
    fn admit(self: &Rc<Self>, id: String, run: RunJob) -> Admitted {
        let arrived = Instant::now();
        let job = Job::new(id, 0, run.tty);
        self.live().insert(job.id.clone(), job.clone());
        let mut slots = self.slots();
        let queued = !self.reserve_job_slot(&mut slots);
        let admitted = Admitted {
            job: job.clone(),
            queued,
            arrived,
            yield_ms: run.yield_ms,
            max_output_tokens: run.max_output_tokens,
            view: run.view,
        };
        if queued {
            job.update(|s| {
                s.queued = true;
                s.streaming = false;
            });
            slots.queue.push_back((job.clone(), run));
            drop(slots);
            tracing::info!(job = %job.id, "job queued");
            self.report_queued();
        } else {
            drop(slots);
            self.launching(&job.id);
            spawn_local(self.clone().start(job, run));
        }
        // Before the request's answer, so the edge's count holds the job when the answer comes.
        self.report_running();
        admitted
    }

    /// Starts a job whose job slot is reserved: launches it and streams its output.
    async fn start(self: Rc<Self>, job: Arc<Job>, run: RunJob) {
        let lease = Lease::new(self.clone(), Kind::Job);
        if let Some(size) = run.tty {
            match Emulator::new(size, &[]) {
                Ok(e) => {
                    self.screens.borrow_mut().insert(job.id.clone(), e);
                }
                Err(e) => return self.fail(&job, e),
            }
        }
        let (prompt, watch) = match run.sudo.as_ref().and_then(|s| s.secret.as_ref()) {
            None => (None, None),
            Some(secret) => {
                // Masked until the session ends, even once the vault's value is replaced.
                Rc::make_mut(&mut self.masker.borrow_mut()).add(secret.value.clone());
                // A new nonce for every job.
                let prompt = SudoLine::prompt(&salsa_ipc::random_id::<16>(""));
                let watch = PromptWatch::new(prompt.as_bytes().to_vec(), secret.value.clone());
                (Some(prompt), Some(watch))
            }
        };
        let sudo = run.sudo.as_ref().map(|_| SudoLine {
            path: self.sudo_path.clone(),
            prompt,
        });
        let launch = script::launch(&job.id, &run, self.ttl_s, sudo.as_ref());
        drop(run);
        match self.exec(&launch, lease).await {
            Ok((channel, lease)) => stream(self, job, channel, lease, watch).await,
            Err(e) => self.fail(&job, e),
        }
    }

    /// Answers a sudo job's prompt, once: the secret goes only into a short
    /// script's stdin, which writes it into the job's FIFO with `printf` and closes the FIFO.
    async fn answer(self: Rc<Self>, job: String, secret: Secret) {
        let text = std::str::from_utf8(secret.expose()).unwrap_or_default();
        let script = script::answer(&job, text);
        match self.script(&script).await {
            Ok(_) => tracing::debug!(job = %job, "answered sudo's prompt"),
            // Never the script's text, nor what the target said about it.
            Err(e) => tracing::info!(job = %job, code = ?e.code, "answering sudo's prompt failed"),
        }
    }

    /// Records that `job` failed to start.
    fn fail(&self, job: &Arc<Job>, e: JobError) {
        tracing::info!(job = %job.id, "the job didn't start: {}", e.message);
        job.update(|s| {
            s.failed = Some(e);
            s.streaming = false;
        });
        self.forget(job);
        self.screens.borrow_mut().remove(&job.id);
        self.ended(&job.id);
        self.not_running(&job.id);
    }

    /// `shell_run`.
    async fn run(self: &Rc<Self>, a: Admitted) -> JobReply {
        let wait = Duration::from_millis(a.yield_ms);
        // A queued job's wait counts from the request's arrival, a started one's from its start.
        let deadline = if a.queued {
            a.arrived + wait
        } else {
            a.job.started().await? + wait
        };
        self.wait(&a.job, deadline).await;
        self.result(
            &a.job.id,
            Some(&a.job),
            None,
            0,
            a.max_output_tokens,
            a.view,
            &[],
        )
        .await
    }

    /// `shell_write`.
    async fn write(self: &Rc<Self>, w: WriteJob) -> JobReply {
        if !salsa_ipc::valid_job_id(&w.job) {
            return Err(not_found(&w.job));
        }
        let deadline = Instant::now() + Duration::from_millis(w.yield_ms);
        let screen = w.view == JobView::Screen;
        let acts = w.acts();
        let live = self.live().get(&w.job).cloned();
        if let Some(job) = &live {
            if job.read(|s| s.queued) {
                return self.write_queued(job, &w, deadline).await;
            }
            if screen && job.tty.is_none() {
                return Err(no_tty(&w.job));
            }
            if acts {
                job.started().await?;
            }
        }
        let known = live
            .as_ref()
            .is_some_and(|j| j.read(|s| w.offset <= s.end()));
        let mut probe = if acts || !known {
            let actions = Actions {
                offset: w.offset,
                chars: &w.chars,
                eof: w.eof,
                signal: w.signal,
                screen,
            };
            Some(self.act(&w.job, &actions).await?)
        } else {
            None
        };
        let mut job = live;
        if let (None, Some(r)) = (&job, probe)
            && r.status == JobStatus::Running
            && w.yield_ms > 0
        {
            // Attach a stream only if that takes no queued job's turn.
            let reserved = self.reserve_job_slot(&mut self.slots());
            match reserved.then(|| Lease::new(self.clone(), Kind::Job)) {
                Some(lease) => job = Some(self.attach(&w.job, r.size, r.tty, lease).await?),
                None => probe = Some(self.poll(&w.job, r, w.offset, deadline).await?),
            }
        }
        if let Some(job) = &job {
            self.wait(job, deadline).await;
        }
        self.result(
            &w.job,
            job.as_ref(),
            probe,
            w.offset,
            w.max_output_tokens,
            w.view,
            &w.withheld,
        )
        .await
    }

    /// `shell_write` to a queued job: a poll, or a tty job's blank screen.
    async fn write_queued(
        self: &Rc<Self>,
        job: &Arc<Job>,
        w: &WriteJob,
        deadline: Instant,
    ) -> JobReply {
        if w.offset > 0 {
            return Err(out_of_bounds(w.offset, 0));
        }
        if w.acts() {
            return Err(error(
                JobErrorCode::PreconditionFailed,
                format!(
                    "job {} is queued and hasn't started, so it takes no chars, eof or signal yet",
                    job.id
                ),
            ));
        }
        if w.view == JobView::Screen && job.tty.is_none() {
            return Err(no_tty(&job.id));
        }
        self.wait(job, deadline).await;
        self.result(
            &job.id,
            Some(job),
            None,
            0,
            w.max_output_tokens,
            w.view,
            &w.withheld,
        )
        .await
    }

    /// Runs a `shell_write`'s actions (or only the status check) on the target.
    async fn act(self: &Rc<Self>, job: &str, actions: &Actions<'_>) -> Result<Report, JobError> {
        if actions.offset > i64::MAX as u64 {
            return Err(error(
                JobErrorCode::OutOfBounds,
                format!("offset {} is past the end of the output", actions.offset),
            ));
        }
        let out = self.script(&script::write(job, actions)).await?;
        for control in &out.controls {
            match control {
                Control::Status(r) => return Ok(*r),
                Control::NotFound => return Err(not_found(job)),
                Control::OutOfBounds(size) => return Err(out_of_bounds(actions.offset, *size)),
                Control::NoTty => return Err(no_tty(job)),
                Control::NoEof => {
                    return Err(error(
                        JobErrorCode::PreconditionFailed,
                        format!(
                            "job {job} runs on a terminal, which doesn't pass end-of-file on: \
                             write \\u0004 (Ctrl-D) in chars instead"
                        ),
                    ));
                }
                Control::Sudo => {
                    return Err(error(
                        JobErrorCode::PreconditionFailed,
                        format!(
                            "job {job} runs through sudo: its stdin carries only sudo's secret, so it takes no chars or eof"
                        ),
                    ));
                }
                Control::NoStdin => {
                    return Err(error(
                        JobErrorCode::PreconditionFailed,
                        format!(
                            "job {job}'s stdin is closed: start it with stdin: true to write to it"
                        ),
                    ));
                }
                Control::Ended => {
                    return Err(error(
                        JobErrorCode::PreconditionFailed,
                        format!("job {job} isn't running, so its stdin can't take writes"),
                    ));
                }
                Control::Error(message) => return Err(internal(message.clone())),
                _ => {}
            }
        }
        Err(self.no_answer(&out))
    }

    /// Streams a running job that no channel streams, from `from`, on a reserved job slot.
    async fn attach(
        self: &Rc<Self>,
        id: &str,
        from: u64,
        tty: Option<TtySize>,
        lease: Lease,
    ) -> Result<Arc<Job>, JobError> {
        let job = {
            let mut live = self.live();
            if let Some(job) = live.get(id) {
                return Ok(job.clone());
            }
            let job = Job::new(id.to_owned(), from, tty);
            live.insert(id.to_owned(), job.clone());
            job
        };
        let (channel, lease) = match self.exec(&script::attach(id, from), lease).await {
            Ok(opened) => opened,
            Err(e) => {
                self.forget(&job);
                return Err(e);
            }
        };
        spawn_local(stream(self.clone(), job.clone(), channel, lease, None));
        match job.started().await {
            Ok(_) => Ok(job),
            Err(e) => {
                self.forget(&job);
                Err(e)
            }
        }
    }

    /// Waits for a running job that no channel streams, without a stream: checks its status
    /// with short scripts until it isn't running, `deadline` passes, or shutdown.
    async fn poll(
        self: &Rc<Self>,
        id: &str,
        mut r: Report,
        offset: u64,
        deadline: Instant,
    ) -> Result<Report, JobError> {
        let mut stop = self.stop.clone();
        while r.status == JobStatus::Running {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            tokio::select! {
                _ = tokio::time::sleep(POLL_INTERVAL.min(deadline - now)) => {}
                _ = stop.wait_for(|&s| s) => break,
            }
            let actions = Actions {
                offset,
                ..Actions::default()
            };
            r = self.act(id, &actions).await?;
        }
        Ok(r)
    }

    /// Removes `job` from the live jobs, unless another stream has replaced it.
    fn forget(&self, job: &Arc<Job>) {
        let mut live = self.live();
        if live.get(&job.id).is_some_and(|j| Arc::ptr_eq(j, job)) {
            live.remove(&job.id);
        }
    }

    /// Waits until `job` is neither queued nor running, its stream ends, `deadline` passes, or
    /// shutdown.
    async fn wait(&self, job: &Job, deadline: Instant) {
        let mut changed = job.changed.subscribe();
        let mut stop = self.stop.clone();
        loop {
            if job.read(|s| !s.queued && (s.end_report.is_some() || !s.streaming)) {
                return;
            }
            tokio::select! {
                c = changed.changed() => if c.is_err() { return },
                _ = tokio::time::sleep_until(deadline) => return,
                _ = stop.wait_for(|&s| s) => return,
            }
        }
    }

    /// Records the output of `job`, whose stream has started, as `job_output` records:
    /// masked, from where the stream started (or where an earlier stream's tape stopped),
    /// through the job's final size, then its `job_ended` event. Output its stream delivers comes
    /// from the job's ring; the rest (the stream stopped short, F6) is read from the spool by
    /// offset, in pieces of at most [`TAPE_PIECE`], while the recorder holds less than
    /// [`TAPE_PENDING_MAX`]. A session that ends first leaves the rest unrecorded.
    async fn tape(self: Rc<Self>, job: Arc<Job>) {
        let Some(recorder) = self.recorder.clone() else {
            return;
        };
        let taping = self
            .tapes
            .borrow_mut()
            .entry(job.id.clone())
            .or_insert_with(|| {
                Rc::new(tokio::sync::Mutex::new(Taping {
                    tape: Tape::new(job.from, self.masker.borrow().reach()),
                    done: false,
                }))
            })
            .clone();
        let mut taping = taping.lock().await;
        if taping.done {
            return;
        }
        let mut changed = job.changed.subscribe();
        let mut stop = self.stop.clone();
        loop {
            if *stop.borrow() || self.ending.get() {
                return;
            }
            let (end, report, streaming) = job.read(|s| (s.end(), s.end_report, s.streaming));
            let size = report.map(|r| r.size.max(end));
            let known = size.unwrap_or(end);
            let fetched = taping.tape.fetched();
            if fetched < known {
                while recorder.pending_bytes() >= TAPE_PENDING_MAX {
                    tokio::select! {
                        _ = tokio::time::sleep(TAPE_PACE) => {}
                        _ = stop.wait_for(|&s| s) => return,
                    }
                }
                let to = known.min(fetched + TAPE_PIECE);
                let bytes = match job.cached((fetched, to)) {
                    Some(bytes) => bytes,
                    None => match self.read(&job.id, &[(fetched, to)]).await {
                        Ok(mut parts) => parts.pop().unwrap_or_default(),
                        Err(e) => {
                            tracing::warn!(job = %job.id, error = %e.message, "job output not recorded");
                            taping.done = true;
                            return;
                        }
                    },
                };
                let ended = size == Some(to);
                let masker = Rc::clone(&self.masker.borrow());
                let settled = taping.tape.feed(fetched, &bytes, &masker, ended);
                record_output(&recorder, &job.id, settled);
                continue;
            }
            if let (Some(size), Some(report)) = (size, report) {
                let masker = Rc::clone(&self.masker.borrow());
                let settled = taping.tape.feed(size, &[], &masker, true);
                record_output(&recorder, &job.id, settled);
                recorder.event(
                    std::time::Instant::now(),
                    serde_json::json!({
                        "event": "job_ended",
                        "job": job.id,
                        "status": report.status.as_str(),
                        "exit_code": report.exit_code,
                        "bytes": size,
                    }),
                );
                taping.done = true;
                return;
            }
            if !streaming {
                // The stream ended without the job's end: a later stream carries on from here.
                return;
            }
            tokio::select! {
                _ = job.appended.notified() => {}
                c = changed.changed() => if c.is_err() { return },
                _ = stop.wait_for(|&s| s) => return,
            }
        }
    }

    /// Feeds job `id`'s emulator, if it has one (a tty job's), the output bytes at `from`.
    fn feed(&self, id: &str, from: u64, data: &[u8]) {
        if let Some(e) = self.screens.borrow_mut().get_mut(id) {
            e.feed_at(from, data);
        }
    }

    /// Job `id`'s terminal is resized to `size` (`JobRequest::Resize`): its emulator, if it has
    /// one, takes it now, and every screen of it from here on.
    fn want_size(&self, id: &str, size: TtySize) {
        if !salsa_ipc::valid_job_id(id) {
            return;
        }
        self.sizes.borrow_mut().insert(id.to_owned(), size);
        if let Some(e) = self.screens.borrow_mut().get_mut(id) {
            e.resize(size);
        }
    }

    /// Resizes job `id`'s terminal on the target to the size [`Engine::want_size`] gave it, and
    /// its `tty` file; then the job's state. One resize script runs for a job at a time, and runs
    /// again while the size it set is no longer the newest, so the target ends at the newest.
    async fn resize(self: &Rc<Self>, id: &str) -> JobReply {
        if !salsa_ipc::valid_job_id(id) {
            return Err(not_found(id));
        }
        if !self.resizing.borrow_mut().insert(id.to_owned()) {
            // The one under way sets this size too, once its own is done.
            return self.size(id).await;
        }
        struct Done<'a>(&'a RefCell<HashSet<String>>, &'a str);
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                self.0.borrow_mut().remove(self.1);
            }
        }
        let _done = Done(&self.resizing, id);
        loop {
            let want = self.sizes.borrow().get(id).copied();
            let Some(want) = want else {
                return Err(not_found(id));
            };
            let out = self.script(&script::resize(id, want)).await?;
            let report = out.controls.iter().find_map(|c| match c {
                Control::Status(r) => Some(Ok(*r)),
                Control::NotFound => Some(Err(not_found(id))),
                Control::NoTty => Some(Err(no_tty(id))),
                Control::Error(message) => Some(Err(internal(message.clone()))),
                _ => None,
            });
            let r = report.unwrap_or_else(|| Err(self.no_answer(&out)))?;
            if self.sizes.borrow().get(id) != Some(&want) {
                continue;
            }
            let size = self
                .live()
                .get(id)
                .map_or(r.size, |j| j.read(|s| s.end()).max(r.size));
            return Ok(JobResult {
                job: id.to_owned(),
                status: r.status,
                exit_code: r.exit_code,
                timed_out: r.timed_out,
                offset: size,
                next_offset: size,
                head: String::new(),
                tail: String::new(),
                omitted: None,
                screen: None,
                withheld: Vec::new(),
            });
        }
    }

    /// The screen after the output bytes `[0, n)`, with `n` at least `upto`, and `n`: the job's
    /// emulator, fed what it lacks from the live job's ring or the spool, or a new one rebuilt
    /// from offset 0.
    async fn screen(
        self: &Rc<Self>,
        id: &str,
        job: Option<&Arc<Job>>,
        size: TtySize,
        upto: u64,
        withheld: &[(u64, u64)],
    ) -> Result<(JobScreen, u64), JobError> {
        // One view of the secrets for the screen.
        let masker = Rc::clone(&self.masker.borrow());
        loop {
            let fed = {
                let mut screens = self.screens.borrow_mut();
                let e = match screens.entry(id.to_owned()) {
                    // It skipped other bytes than these: built again from the start.
                    Entry::Occupied(e) if e.get().withheld != withheld => {
                        let e = e.into_mut();
                        *e = Emulator::new(size, withheld)?;
                        e
                    }
                    Entry::Occupied(e) => e.into_mut(),
                    Entry::Vacant(v) => v.insert(Emulator::new(size, withheld)?),
                };
                e.resize(size);
                e.used = Instant::now();
                if e.fed >= upto {
                    return e.masked_screen(&masker).map(|s| (s, e.fed));
                }
                e.fed
            };
            let bytes = match job.and_then(|j| j.cached((fed, upto))) {
                Some(bytes) => bytes,
                None => self
                    .read(id, &[(fed, upto)])
                    .await?
                    .pop()
                    .unwrap_or_default(),
            };
            self.feed(id, fed, &bytes);
        }
    }

    /// Drops the emulators of jobs no channel streams that nobody has read for a while.
    fn sweep_screens(&self) {
        let live = self.live();
        let now = Instant::now();
        self.screens
            .borrow_mut()
            .retain(|id, e| live.contains_key(id) || now - e.used < SCREEN_IDLE);
    }

    /// Builds the result: the window `[offset, end)`, or the screen in a screen view. The job's
    /// state comes from the live job if there is one, from `probe` otherwise, or from a new probe
    /// if the job's stream ended without a report. The `withheld` bytes are `*` in the window,
    /// and left out of the screen.
    #[allow(clippy::too_many_arguments)]
    async fn result(
        self: &Rc<Self>,
        id: &str,
        job: Option<&Arc<Job>>,
        probe: Option<Report>,
        offset: u64,
        tokens: u32,
        view: JobView,
        withheld: &[(u64, u64)],
    ) -> JobReply {
        let from_job = job
            .and_then(|j| {
                j.read(|s| {
                    let running = |size| Report {
                        size,
                        stdin: false,
                        timed_out: false,
                        tty: j.tty,
                        status: JobStatus::Running,
                        exit_code: None,
                    };
                    if s.queued {
                        return Some(Ok(Report {
                            status: JobStatus::Queued,
                            ..running(0)
                        }));
                    }
                    if s.started.is_none()
                        && let Some(e) = &s.failed
                    {
                        return Some(Err(e.clone()));
                    }
                    match s.end_report {
                        Some(r) => Some(Ok(Report {
                            size: r.size.max(s.end()),
                            ..r
                        })),
                        None if s.streaming => Some(Ok(running(s.end()))),
                        None => None,
                    }
                })
            })
            .transpose()?;
        let seen = match (from_job, probe) {
            (Some(seen), Some(p)) => Report {
                size: seen.size.max(p.size),
                ..seen
            },
            (Some(seen), None) => seen,
            (None, Some(p)) if job.is_none() => p,
            // The stream ended without a report (its channel broke): ask the target.
            _ => {
                self.act(
                    id,
                    &Actions {
                        offset,
                        ..Actions::default()
                    },
                )
                .await?
            }
        };
        if offset > seen.size {
            return Err(out_of_bounds(offset, seen.size));
        }
        // A screen view's terminal size.
        let screen_size = (view == JobView::Screen)
            .then(|| {
                seen.tty
                    .or(job.and_then(|j| j.tty))
                    .map(|t| self.sizes.borrow().get(id).copied().unwrap_or(t))
                    .ok_or_else(|| no_tty(id))
            })
            .transpose()?;
        let empty = |next_offset, screen| JobResult {
            job: id.to_owned(),
            status: seen.status,
            exit_code: seen.exit_code,
            timed_out: seen.timed_out,
            offset: next_offset,
            next_offset,
            head: String::new(),
            tail: String::new(),
            omitted: None,
            screen,
            withheld: Vec::new(),
        };
        if seen.status == JobStatus::Queued {
            return Ok(empty(0, screen_size.map(JobScreen::blank)));
        }
        if let Some(size) = screen_size {
            let (screen, n) = self.screen(id, job, size, seen.size, withheld).await?;
            return Ok(JobResult {
                withheld: within(withheld, (0, n)),
                ..empty(n, Some(screen))
            });
        }
        // While the job runs, the window stops before final bytes that may be the start of a
        // secret.
        let mut end = seen.size;
        // One view of the secrets for the whole window: a job that starts meanwhile adds its own.
        let masker = Rc::clone(&self.masker.borrow());
        if !masker.is_empty() && seen.status == JobStatus::Running {
            let tail = (seen.size.saturating_sub(masker.reach()), seen.size);
            let tail = self
                .output(id, job, &[tail])
                .await?
                .pop()
                .unwrap_or_default();
            end = (end - masker.hold_back(&tail) as u64).max(offset);
        }
        let budget = 4 * u64::from(tokens);
        let plan = window::plan(offset, end, budget);
        let ranges: Vec<(u64, u64)> = std::iter::once(plan.head).chain(plan.tail).collect();
        // Each range is masked with the bytes around it, so that occurrences across its edges are
        // masked too: offsets don't change.
        let wide: Vec<(u64, u64)> = ranges.iter().map(|&r| masker.widen(r, seen.size)).collect();
        let bytes = self.output(id, job, &wide).await?;
        let parts: Vec<Vec<u8>> = ranges
            .iter()
            .zip(&wide)
            .zip(bytes)
            .map(|((&r, &(from, _)), b)| {
                let mut part = masker.window(b, from, r);
                star(&mut part, r.0, withheld);
                part
            })
            .collect();
        let part = |i: usize| parts.get(i).map(Vec::as_slice).unwrap_or(&[]);
        let cut = window::cut(offset, end, budget, part(0), part(1));
        Ok(JobResult {
            job: id.to_owned(),
            status: seen.status,
            exit_code: seen.exit_code,
            timed_out: seen.timed_out,
            offset,
            next_offset: end,
            head: cut.head,
            tail: cut.tail,
            omitted: cut.omitted,
            screen: None,
            withheld: within(withheld, (offset, end)),
        })
    }

    /// The size of job `id`'s output on the target now (`JobRequest::Size`): the spool's, or a
    /// queued job's 0.
    async fn size(self: &Rc<Self>, id: &str) -> JobReply {
        if !salsa_ipc::valid_job_id(id) {
            return Err(not_found(id));
        }
        let live = self.live().get(id).cloned();
        let r = match &live {
            Some(job) if job.read(|s| s.queued) => Report {
                size: 0,
                stdin: false,
                timed_out: false,
                tty: job.tty,
                status: JobStatus::Queued,
                exit_code: None,
            },
            _ => self.act(id, &Actions::default()).await?,
        };
        // What the stream delivered is on the target already, if the spool says less.
        let size = live.map_or(r.size, |j| j.read(|s| s.end()).max(r.size));
        Ok(JobResult {
            job: id.to_owned(),
            status: r.status,
            exit_code: r.exit_code,
            timed_out: r.timed_out,
            offset: size,
            next_offset: size,
            head: String::new(),
            tail: String::new(),
            omitted: None,
            screen: None,
            withheld: Vec::new(),
        })
    }

    /// The output bytes of each range: from the live job's ring when it holds them, and from the
    /// spool otherwise, in one script.
    async fn output(
        self: &Rc<Self>,
        id: &str,
        job: Option<&Arc<Job>>,
        ranges: &[(u64, u64)],
    ) -> Result<Vec<Vec<u8>>, JobError> {
        let mut parts: Vec<Option<Vec<u8>>> = ranges
            .iter()
            .map(|&r| job.and_then(|j| j.cached(r)))
            .collect();
        let missing: Vec<usize> = (0..ranges.len())
            .filter(|&i| parts[i].is_none() && ranges[i].1 > ranges[i].0)
            .collect();
        if !missing.is_empty() {
            let wanted: Vec<(u64, u64)> = missing.iter().map(|&i| ranges[i]).collect();
            let bytes = self.read(id, &wanted).await?;
            for (&i, b) in missing.iter().zip(bytes) {
                parts[i] = Some(b);
            }
        }
        Ok(parts.into_iter().map(Option::unwrap_or_default).collect())
    }

    /// Reads the output bytes of each range from the spool.
    async fn read(
        self: &Rc<Self>,
        id: &str,
        ranges: &[(u64, u64)],
    ) -> Result<Vec<Vec<u8>>, JobError> {
        let out = self.script(&script::read(id, ranges)).await?;
        if out.controls.contains(&Control::NotFound) {
            return Err(not_found(id));
        }
        let want: u64 = ranges.iter().map(|(a, b)| b - a).sum();
        if out.stdout.len() as u64 != want {
            if self.handle.is_closed() {
                return Err(broke());
            }
            return Err(internal(format!(
                "reading job {id}'s output gave {} bytes, not {want}; was its spool changed?",
                out.stdout.len()
            )));
        }
        if ranges.len() == 1 {
            // A screen's rebuild reads one range, maybe the whole output: no copy.
            return Ok(vec![out.stdout]);
        }
        let mut rest = out.stdout.as_slice();
        Ok(ranges
            .iter()
            .map(|(a, b)| {
                let (part, tail) = rest.split_at((b - a) as usize);
                rest = tail;
                part.to_vec()
            })
            .collect())
    }
}

/// The parts of `ranges` (in order, `[from, to)`) within `[from, to)`.
fn within(ranges: &[(u64, u64)], (from, to): (u64, u64)) -> Vec<(u64, u64)> {
    ranges
        .iter()
        .map(|&(a, b)| (a.max(from), b.min(to)))
        .filter(|(a, b)| a < b)
        .collect()
}

/// The parts of `[from, to)` outside every one of `ranges` (in order), in order.
fn kept(ranges: &[(u64, u64)], (from, to): (u64, u64)) -> Vec<(u64, u64)> {
    let mut parts = Vec::new();
    let mut at = from;
    for (a, b) in within(ranges, (from, to)) {
        if a > at {
            parts.push((at, a));
        }
        at = at.max(b);
    }
    if at < to {
        parts.push((at, to));
    }
    parts
}

/// Makes each byte of `bytes`, which start at offset `from`, that one of `ranges` holds a `*`.
fn star(bytes: &mut [u8], from: u64, ranges: &[(u64, u64)]) {
    for (a, b) in within(ranges, (from, from + bytes.len() as u64)) {
        bytes[(a - from) as usize..(b - from) as usize].fill(b'*');
    }
}

/// Records a job's settled output, at its offset, in `job_output` records of at most 64 KiB.
fn record_output(recorder: &Recorder, job: &str, (at, bytes): (u64, Vec<u8>)) {
    let t_us = recorder.t_us(std::time::Instant::now());
    let mut offset = at;
    for piece in bytes.chunks(salsa_rec::MAX_AGENT_DATA) {
        recorder.push(
            t_us,
            salsa_rec::kind::JOB_OUTPUT,
            salsa_rec::job_output_payload(job, offset, piece),
        );
        offset += piece.len() as u64;
    }
}

/// Watches a sudo job's output, from offset 0, for the exact bytes of its prompt, which may arrive
/// split across chunks.
struct PromptWatch {
    prompt: Vec<u8>,
    secret: Secret,
    /// The last `prompt.len() - 1` bytes seen.
    tail: Vec<u8>,
}

impl PromptWatch {
    fn new(prompt: Vec<u8>, secret: Secret) -> Self {
        Self {
            prompt,
            secret,
            tail: Vec::new(),
        }
    }

    /// Whether the output so far, ending in `data`, contains the prompt.
    fn seen(&mut self, data: &[u8]) -> bool {
        self.tail.extend_from_slice(data);
        if memchr::memmem::find(&self.tail, &self.prompt).is_some() {
            return true;
        }
        let keep = self.prompt.len().saturating_sub(1);
        let excess = self.tail.len().saturating_sub(keep);
        self.tail.drain(..excess);
        false
    }
}

/// An SFTP session's byte stream: a channel's data, both ways.
pub(crate) struct ChannelWire<'a>(pub(crate) &'a mut russh::Channel<Msg>);

impl sftp::Wire for ChannelWire<'_> {
    async fn send(&mut self, data: &[u8]) -> std::io::Result<()> {
        self.0.data(data).await.map_err(std::io::Error::other)
    }

    async fn recv(&mut self, buf: &mut Vec<u8>) -> std::io::Result<bool> {
        loop {
            match self.0.wait().await {
                Some(ChannelMsg::Data { data }) => {
                    buf.extend_from_slice(&data);
                    return Ok(true);
                }
                Some(ChannelMsg::Eof | ChannelMsg::Close) | None => return Ok(false),
                Some(_) => {}
            }
        }
    }
}

/// Reads `channel` until it closes, passing stdout to `on_data` and stderr's lines to `on_line`.
async fn pump(
    channel: &mut russh::Channel<Msg>,
    mut on_data: impl FnMut(&[u8]),
    mut on_line: impl FnMut(&str),
) {
    let mut lines = Lines::default();
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Data { data }) => on_data(&data),
            Some(ChannelMsg::ExtendedData { data, ext: 1 }) => {
                for line in lines.push(&data) {
                    on_line(&line);
                }
            }
            Some(ChannelMsg::Close) | None => break,
            Some(_) => {}
        }
    }
    if let Some(line) = lines.rest() {
        on_line(&line);
    }
}

/// Streams a job's channel into its ring (and a tty job's emulator) until the channel closes,
/// records how the job ended, and frees the job slot. If the stream stopped short,
/// [`Engine::result`] reads the rest from the spool by offset.
async fn stream(
    engine: Rc<Engine>,
    job: Arc<Job>,
    mut channel: russh::Channel<Msg>,
    lease: Lease,
    mut prompt: Option<PromptWatch>,
) {
    spawn_local(engine.clone().tape(job.clone()));
    let mut end = None;
    let mut other = Vec::new();
    engine
        .pump_cut(
            &mut channel,
            |data| {
                if prompt.as_mut().is_some_and(|w| w.seen(data))
                    && let Some(w) = prompt.take()
                {
                    spawn_local(engine.clone().answer(job.id.clone(), w.secret));
                }
                engine.feed(&job.id, job.append(data), data)
            },
            |line| match Control::parse(line) {
                Control::Started => job.update(|s| s.started = Some(Instant::now())),
                Control::End(r) => end = Some(r),
                Control::Error(message) => job.update(|s| s.failed = Some(internal(message))),
                Control::NotFound => job.update(|s| s.failed = Some(not_found(&job.id))),
                Control::Other(line) if other.len() < 8 => other.push(line),
                _ => {}
            },
        )
        .await;
    drop(channel);
    let unstarted = job.read(|s| s.started.is_none() && s.failed.is_none());
    if unstarted && !other.is_empty() {
        job.update(|s| s.failed = Some(sh_failed(&other)));
    }
    let ended = end.as_ref().is_some_and(|r| r.status != JobStatus::Running);
    job.update(|s| {
        s.streaming = false;
        s.end_report = end.filter(|r| r.status != JobStatus::Running);
    });
    engine.forget(&job);
    if ended {
        engine.ended(&job.id);
    }
    engine.not_running(&job.id);
    lease.release().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_split_and_keep_the_rest() {
        let mut l = Lines::default();
        assert!(l.push(b"salsa:sta").is_empty());
        assert_eq!(l.push(b"rted\nab\ncd"), ["salsa:started", "ab"]);
        assert_eq!(l.rest().as_deref(), Some("cd"));
        assert_eq!(l.rest(), None);
    }

    /// A tty job's output: the alternate screen, cursor moves, wide characters, erase-in-line
    /// and trailing spaces.
    const TTY_OUTPUT: &[u8] =
        "hello world   \r\n\x1b[?1049h\x1b[H\x1b[2J日本 wide\x1b[3;5Habc   def\
        \x1b[3;8H\x1b[K\x1b[5;1Hlast   \x1b[2;3H"
            .as_bytes();

    fn feed_all(e: &mut Emulator, data: &[u8], chunks: &mut impl FnMut() -> usize) {
        let mut at = 0;
        while at < data.len() {
            let n = chunks().min(data.len() - at);
            e.feed_at(e.fed, &data[at..at + n]);
            at += n;
        }
    }

    #[test]
    fn tty_screen_from_output() {
        let size = TtySize { cols: 20, rows: 5 };
        let want = JobScreen {
            cols: 20,
            rows: 5,
            cursor_row: 1,
            cursor_col: 2,
            cursor_visible: true,
            alt_screen: true,
            lines: ["日本 wide", "", "    abc", "", "last"]
                .map(String::from)
                .to_vec(),
        };
        // Whole.
        let mut whole = Emulator::new(size, &[]).unwrap();
        whole.feed_at(0, TTY_OUTPUT);
        assert_eq!(whole.fed, TTY_OUTPUT.len() as u64);
        assert_eq!(whole.screen().unwrap(), want);

        // In random chunks (split inside escape sequences and UTF-8 characters too), and at
        // every point, the same screen as a new emulator rebuilt from offset 0.
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut chunks = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            1 + (seed % 7) as usize
        };
        let mut live = Emulator::new(size, &[]).unwrap();
        let mut at = 0;
        while at < TTY_OUTPUT.len() {
            let n = chunks().min(TTY_OUTPUT.len() - at);
            live.feed_at(at as u64, &TTY_OUTPUT[at..at + n]);
            at += n;
            let mut rebuilt = Emulator::new(size, &[]).unwrap();
            feed_all(&mut rebuilt, &TTY_OUTPUT[..at], &mut || usize::MAX);
            assert_eq!(live.screen().unwrap(), rebuilt.screen().unwrap(), "at {at}");
        }
        assert_eq!(live.screen().unwrap(), want);

        // Bytes it has already seen are skipped, and bytes past a gap are left out.
        let mut e = Emulator::new(size, &[]).unwrap();
        e.feed_at(0, &TTY_OUTPUT[..10]);
        e.feed_at(5, &TTY_OUTPUT[5..30]);
        e.feed_at(40, &TTY_OUTPUT[40..]);
        assert_eq!(e.fed, 30);
        e.feed_at(0, TTY_OUTPUT);
        assert_eq!(e.screen().unwrap(), want);

        // Leaving the alternate screen shows the primary screen again.
        whole.feed_at(whole.fed, b"\x1b[?1049l");
        let primary = whole.screen().unwrap();
        assert!(!primary.alt_screen);
        assert_eq!(primary.lines, ["hello world", "", "", "", ""]);
        assert_eq!((primary.cursor_row, primary.cursor_col), (1, 0));

        // A queued job's screen is blank.
        let blank = JobScreen::blank(size);
        assert_eq!(blank.lines, vec![String::new(); 5]);
        assert!(blank.cursor_visible && !blank.alt_screen);
    }

    /// The bytes a person's hold withheld are `*` in a
    /// window and left out of a screen, fed whole or in chunks, while the hold is open or closed.
    #[test]
    fn withheld_output_is_starred_in_windows_and_left_out_of_screens() {
        assert_eq!(within(&[(2, 5), (8, u64::MAX)], (3, 10)), [(3, 5), (8, 10)]);
        assert_eq!(within(&[(2, 5)], (5, 9)), []);
        assert_eq!(kept(&[(2, 5), (8, u64::MAX)], (0, 10)), [(0, 2), (5, 8)]);
        assert_eq!(kept(&[], (3, 4)), [(3, 4)]);
        assert_eq!(kept(&[(0, u64::MAX)], (3, 4)), []);
        let mut part = b"Code: 123456\r\nok".to_vec();
        star(&mut part, 100, &[(90, 102), (106, 112)]);
        assert_eq!(part, b"**de: ******\r\nok");

        let size = TtySize { cols: 20, rows: 3 };
        let before = b"Code: ";
        let typed = b"123456\r\n";
        let after = b"ok\r\n$ ";
        let output = [&before[..], typed, after].concat();
        let hold = (before.len() as u64, (before.len() + typed.len()) as u64);
        let mut skipped = Emulator::new(size, &[]).unwrap();
        skipped.feed_at(0, &[&before[..], after].concat());
        let want = skipped.screen().unwrap();
        assert_eq!(want.lines, ["Code: ok", "$", ""]);
        for withheld in [vec![hold], vec![(hold.0, u64::MAX)]] {
            let mut whole = Emulator::new(size, &withheld).unwrap();
            whole.feed_at(0, &output);
            assert_eq!(whole.fed, output.len() as u64);
            let mut chunked = Emulator::new(size, &withheld).unwrap();
            for (i, b) in output.iter().enumerate() {
                chunked.feed_at(i as u64, std::slice::from_ref(b));
            }
            let open = withheld[0].1 == u64::MAX;
            for e in [&mut whole, &mut chunked] {
                let screen = e.screen().unwrap();
                assert!(!screen.lines.concat().contains("123456"), "{screen:?}");
                if !open {
                    assert_eq!(screen, want);
                }
            }
        }
    }

    #[test]
    fn exec_sessions_hold_actions_while_frozen() {
        use crate::recorder::tests::{capture_hooks, recording, until};
        use salsa_ipc::{FsChange, FsRead, FsWrite, IfMatch, JobSignal, RecordingMode};

        let run = || RunJob {
            cmd: "true".into(),
            workdir: None,
            env: Vec::new(),
            login: false,
            shell: None,
            stdin: false,
            yield_ms: 0,
            timeout_ms: None,
            max_output_tokens: 100,
            tty: None,
            view: JobView::Stream,
            sudo: None,
        };
        let write = |chars: &str, eof: bool, signal: Option<JobSignal>| WriteJob {
            job: "j-000000000000000000000000".into(),
            chars: chars.into(),
            eof,
            signal,
            offset: 0,
            yield_ms: 0,
            max_output_tokens: 100,
            view: JobView::Stream,
            withheld: Vec::new(),
        };
        let acting = || {
            vec![
                Request::Job(
                    1,
                    JobRequest::Run {
                        job: salsa_ipc::new_job_id(),
                        run: run(),
                    },
                ),
                Request::Job(2, JobRequest::Write(write("y\n", false, None))),
                Request::Job(3, JobRequest::Write(write("", true, None))),
                Request::Job(4, JobRequest::Write(write("", false, Some(JobSignal::Int)))),
                Request::Fs(
                    5,
                    FsRequest::Write(FsWrite {
                        path: "f".into(),
                        if_match: IfMatch::Absent,
                        change: FsChange::Content(b"x".to_vec()),
                    }),
                ),
            ]
        };
        let reading = || {
            vec![
                Request::Job(6, JobRequest::Write(write("", false, None))),
                Request::Fs(
                    7,
                    FsRequest::Read(FsRead {
                        path: "f".into(),
                        offset: 0,
                        limit: 10,
                    }),
                ),
                Request::Stats(8),
            ]
        };

        // No recorder, or one that isn't frozen: nothing is held.
        assert!(acting().iter().all(|r| held(None, r).is_none()));
        let dir = tempfile::tempdir().unwrap();
        let (_path, file, mut setup) = recording(dir.path(), RecordingMode::FailClosed);
        setup.freeze_after_s = 1;
        let (hooks, _edge, _stopped) = capture_hooks();
        let (r, _done) = Recorder::start("s-0123456789abcdef01234567", file, setup, hooks).unwrap();
        assert!(acting().iter().all(|req| held(Some(&r), req).is_none()));

        // Frozen: every action is refused, with RecordingBehind and its message; reads aren't.
        r.stall(true);
        r.output(std::time::Instant::now(), b"held");
        until("input freezes", || r.frozen());
        for req in acting() {
            let e = held(Some(&r), &req).expect("refused while frozen");
            assert_eq!(e.code, JobErrorCode::RecordingBehind);
            assert_eq!(
                e.message,
                "the session's recording is 1 s behind: actions are held until it catches up; try again"
            );
        }
        assert!(reading().iter().all(|req| held(Some(&r), req).is_none()));

        // Resumed: nothing is refused.
        r.stall(false);
        until("input resumes", || !r.frozen());
        assert!(acting().iter().all(|req| held(Some(&r), req).is_none()));
        assert!(reading().iter().all(|req| held(Some(&r), req).is_none()));
    }

    /// An engine on a real OpenSSH (`salsa-dev testenv sshd`), logged in with a certificate as an
    /// agent session is, with `max_sessions` channels; and what it sends the edge.
    async fn engine_on_sshd(
        sshd: &salsa_devkit::testenv::Sshd,
        state: &std::path::Path,
        max_sessions: u16,
    ) -> (Rc<Engine>, std::sync::mpsc::Receiver<FromAdapter>) {
        use russh::keys::PrivateKey;
        use russh::keys::ssh_key::private::{Ed25519Keypair, KeypairData};
        use salsa_ipc::keys::{CertKind, UserCertRequest};
        use salsa_keys::template::{openssh, public_line, sign_user};

        let info = sshd.info();
        let (store, _) = salsa_keys::FileKeyStore::open(state).unwrap();
        info.trust_user_ca(&store.public_line()).unwrap();
        info.allow("kill-ssh").unwrap();
        let key = Arc::new(
            PrivateKey::new(
                KeypairData::Ed25519(Ed25519Keypair::from_seed(&[22; 32])),
                "",
            )
            .unwrap(),
        );
        let request = UserCertRequest {
            public_key: public_line(key.public_key()),
            target: "kill-ssh".into(),
            user: info.user.clone(),
            kind: CertKind::Agent,
            key_id: "agent:dev/s:s-0123456789abcdef01234567".into(),
            valid_for_s: 600,
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let cert = sign_user(&store, &request, now).unwrap();
        let cert = russh::keys::Certificate::from_openssh(&openssh(&cert).unwrap()).unwrap();
        let client = crate::Client::new(
            crate::hostkey::Trust::Pin(info.host_key_sha256.clone()),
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
        let (out, from) = std::sync::mpsc::channel();
        let engine = Rc::new(Engine {
            handle,
            ttl_s: 3600,
            max_sessions,
            live: Mutex::default(),
            slots: Mutex::default(),
            released: watch::Sender::new(0),
            screens: RefCell::default(),
            sizes: RefCell::default(),
            resizing: RefCell::default(),
            out,
            stop: watch::Sender::new(false).subscribe(),
            ending: Cell::new(false),
            sudo_path: "/usr/bin/sudo".into(),
            masker: RefCell::new(Rc::new(Masker::new(std::iter::empty()))),
            recorder: None,
            tapes: RefCell::default(),
            launched: RefCell::default(),
            running: RefCell::default(),
            running_sent: Cell::new(None),
            killing: Cell::new(false),
            cut: watch::Sender::new(false),
            windows: tokio::sync::Mutex::default(),
        });
        (engine, from)
    }

    /// A Windows title asked of a machine with no
    /// PowerShell (the test sshd's) fails and says so, and isn't tried again for
    /// `winrelay::RETRY`.
    #[test]
    fn a_windows_title_on_a_machine_with_no_powershell_fails_and_waits_to_retry() {
        let sshd = salsa_devkit::testenv::Sshd::start_with(&salsa_devkit::testenv::SshdOptions {
            no_host_cert: true,
            ..Default::default()
        })
        .unwrap();
        let state = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = tokio::task::LocalSet::new();
        let (engine, _from) = local.block_on(&runtime, engine_on_sshd(&sshd, state.path(), 2));
        local.block_on(&runtime, async {
            let e = engine.windows_title(Some((1, 2))).await.unwrap_err();
            assert!(e.contains("Windows machine with PowerShell"), "{e}");
            let started = Instant::now();
            let again = engine.windows_title(None).await.unwrap_err();
            assert!(again.starts_with("the relay failed to start"), "{again}");
            assert!(again.contains("Windows machine with PowerShell"), "{again}");
            assert!(started.elapsed() < Duration::from_millis(100));
        });
    }

    /// Over SSH, the reads share one relay, started at
    /// the first; one that ended is started again at the next read. The relay and the reader are
    /// a stand-in `powershell.exe` on the session's PATH, which speaks their lines: it answers two
    /// asks, then ends without answering the third.
    #[test]
    fn windows_titles_share_one_relay_until_it_ends() {
        let bin = tempfile::tempdir().unwrap();
        let starts = bin.path().join("starts");
        let fake = bin.path().join("powershell.exe");
        std::fs::write(
            &fake,
            format!(
                "#!/usr/bin/env python3\n\
                 import sys\n\
                 open({starts:?}, 'a').write(' '.join(sys.argv[1:5]) + '\\n')\n\
                 sys.stdout.write('salsa-w ok\\n'); sys.stdout.flush()\n\
                 for n, line in enumerate(sys.stdin):\n\
                 \x20   if n == 2: sys.exit(0)\n\
                 \x20   i, rest = line.split(' ', 1); rest = rest.strip()\n\
                 \x20   t = 'Notepad' if rest == '-' else 'Submit \\u00b7 at ' + rest\n\
                 \x20   sys.stdout.write(i + ' ok ' + t + '\\n'); sys.stdout.flush()\n"
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::var("PATH").unwrap_or_default();
        let sshd = salsa_devkit::testenv::Sshd::start_with(&salsa_devkit::testenv::SshdOptions {
            no_host_cert: true,
            session_env: vec![format!("PATH={}:{path}", bin.path().display())],
            ..Default::default()
        })
        .unwrap();
        let state = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = tokio::task::LocalSet::new();
        let (engine, _from) = local.block_on(&runtime, engine_on_sshd(&sshd, state.path(), 2));
        let started = || {
            std::fs::read_to_string(&starts)
                .unwrap_or_default()
                .lines()
                .count()
        };
        local.block_on(&runtime, async {
            assert_eq!(engine.windows_title(None).await.unwrap(), "Notepad");
            assert_eq!(
                engine.windows_title(Some((10, 20))).await.unwrap(),
                "Submit \u{b7} at 10 20"
            );
            assert_eq!(started(), 1);
            let e = engine.windows_title(None).await.unwrap_err();
            assert!(e.contains("the relay ended"), "{e}");
            assert_eq!(
                engine.windows_title(Some((3, 4))).await.unwrap(),
                "Submit \u{b7} at 3 4"
            );
            assert_eq!(started(), 2);
            // Its relay's channel closes by a task of the runtime's.
            drop(engine);
        });
        // It ran as PowerShell, with no shell of the exec mode's between.
        assert_eq!(
            std::fs::read_to_string(&starts).unwrap().lines().next(),
            Some("-NoLogo -NoProfile -NonInteractive -EncodedCommand")
        );
    }

    #[test]
    fn adapter_kill_reaches_launched_jobs() {
        let sshd = salsa_devkit::testenv::Sshd::start_with(&salsa_devkit::testenv::SshdOptions {
            no_host_cert: true,
            ..Default::default()
        })
        .unwrap();
        let home = sshd.info().dir.join("home");
        let state = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = tokio::task::LocalSet::new();
        let run = |cmd: &str| RunJob {
            cmd: cmd.into(),
            workdir: None,
            env: Vec::new(),
            login: false,
            shell: None,
            stdin: false,
            yield_ms: 0,
            timeout_ms: None,
            max_output_tokens: 100,
            tty: None,
            view: JobView::Stream,
            sudo: None,
        };
        let (engine, from) = local.block_on(&runtime, engine_on_sshd(&sshd, state.path(), 2));
        let sent = |from: &std::sync::mpsc::Receiver<FromAdapter>| -> Vec<FromAdapter> {
            from.try_iter().collect()
        };
        let running = |messages: &[FromAdapter]| -> Vec<u32> {
            messages
                .iter()
                .filter_map(|m| match m {
                    FromAdapter::Running { count } => Some(*count),
                    _ => None,
                })
                .collect()
        };

        local.block_on(&runtime, async {
            // A job another session launched, which only the edge's records name: its launcher
            // runs on a channel of its own.
            let outside = "j-0000000000000000000000aa";
            let mut channel = engine.handle.channel_open_session().await.unwrap();
            engine
                .start_script(
                    &mut channel,
                    &script::launch(outside, &run("sleep 3612"), 3600, None),
                )
                .await
                .unwrap();
            spawn_local(async move { pump(&mut channel, |_| {}, |_| {}).await });

            // The session's own: a job it launched (its one job slot), and a queued one. Each
            // counts as running before its answer.
            let a = engine.admit(salsa_ipc::new_job_id(), run("sleep 3611"));
            assert!(!a.queued);
            assert_eq!(running(&sent(&from)), [1]);
            let b = engine.admit(
                salsa_ipc::new_job_id(),
                run("echo ran >\"$HOME/queued-ran\""),
            );
            assert!(b.queued);
            assert_eq!(running(&sent(&from)), [2]);
            a.job.started().await.unwrap();
            let a_pid = loop {
                if let Ok(p) =
                    std::fs::read_to_string(home.join(script::SPOOL).join(&a.job.id).join("pid"))
                    && p.ends_with('\n')
                {
                    break p.trim().to_owned();
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            };
            while !home.join(script::SPOOL).join(outside).join("pid").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }

            // The kill: new requests are refused at once, and the queued job is dropped.
            assert!(engine.refused().is_none());
            engine.begin_kill();
            let e = engine.refused().expect("refused while killing");
            assert_eq!(
                (e.code, e.message.as_str()),
                (JobErrorCode::TargetUnavailable, KILLED)
            );
            assert!(b.job.read(|s| !s.queued && s.failed.is_some()));
            assert!(engine.slots().queue.is_empty());
            assert_eq!(
                running(&sent(&from)),
                [1],
                "the queued job no longer counts"
            );
            // A launch after it is refused too.
            let late = Job::new(salsa_ipc::new_job_id(), 0, None);
            engine.slots().jobs += 1;
            engine
                .clone()
                .start(late.clone(), run("echo late >\"$HOME/late-ran\""))
                .await;
            assert!(late.read(|s| s.failed.is_some()));

            // The script gets every job the session launched, plus the ids the edge named: the
            // outside job, an unknown one, and a malformed one, which never reach it.
            engine
                .clone()
                .kill(KillOrder {
                    id: 7,
                    jobs: vec![
                        outside.into(),
                        "j-0000000000000000000000bb".into(),
                        "j-x; touch $HOME/bad".into(),
                        a.job.id.clone(),
                    ],
                    grace_ms: 1000,
                })
                .await;
            let messages = sent(&from);
            let killed = messages.iter().find_map(|m| match m {
                FromAdapter::Killed {
                    id,
                    stopped,
                    forced,
                    error,
                } => Some((*id, stopped.clone(), forced.clone(), error.clone())),
                _ => None,
            });
            let mut want = vec![a.job.id.clone(), outside.to_owned()];
            want.sort();
            assert_eq!(killed, Some((7, want, Vec::new(), None)), "{messages:?}");

            // The jobs ended by TERM; the queued and the late jobs never ran.
            for job in [a.job.id.as_str(), outside] {
                let exit = home.join(script::SPOOL).join(job).join("exit");
                let deadline = Instant::now() + Duration::from_secs(5);
                while !exit.exists() {
                    assert!(Instant::now() < deadline, "{job} never ended");
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                assert_eq!(std::fs::read_to_string(exit).unwrap(), "143\n");
            }
            assert!(
                nix::sys::signal::kill(
                    nix::unistd::Pid::from_raw(-a_pid.parse::<i32>().unwrap()),
                    None
                )
                .is_err()
            );
            tokio::time::sleep(Duration::from_millis(500)).await;
            for never in ["queued-ran", "late-ran", "bad"] {
                assert!(!home.join(never).exists(), "{never}");
            }
            assert!(!home.join(script::SPOOL).join(&b.job.id).exists());
            // The streams ended: nothing counts as running.
            let deadline = Instant::now() + Duration::from_secs(5);
            while !engine.running.borrow().is_empty() {
                assert!(Instant::now() < deadline, "a stream still runs");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(running(&sent(&from)).last(), Some(&0));
        });
    }

    /// The edge hears of each job's end, once, before the `Running` count
    /// that no longer holds it; a job still running is never said to have ended.
    #[test]
    fn the_edge_hears_a_job_end() {
        let sshd = salsa_devkit::testenv::Sshd::start_with(&salsa_devkit::testenv::SshdOptions {
            no_host_cert: true,
            ..Default::default()
        })
        .unwrap();
        let state = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = tokio::task::LocalSet::new();
        let run = |cmd: &str| RunJob {
            cmd: cmd.into(),
            workdir: None,
            env: Vec::new(),
            login: false,
            shell: None,
            stdin: false,
            yield_ms: 0,
            timeout_ms: None,
            max_output_tokens: 100,
            tty: Some(salsa_ipc::TtySize { cols: 80, rows: 24 }),
            view: JobView::Stream,
            sudo: None,
        };
        let (engine, from) = local.block_on(&runtime, engine_on_sshd(&sshd, state.path(), 4));
        local.block_on(&runtime, async {
            let stays = engine.admit(salsa_ipc::new_job_id(), run("sleep 3613"));
            let ends = engine.admit(salsa_ipc::new_job_id(), run("exit 3"));
            // Each admit raised the count (1, then 2); the end brings it back to 1.
            let mut seen: Vec<FromAdapter> = from.try_iter().collect();
            assert!(
                seen.iter()
                    .any(|m| matches!(m, FromAdapter::Running { count: 2 })),
                "{seen:?}"
            );
            seen.clear();
            let deadline = Instant::now() + Duration::from_secs(10);
            while !seen
                .iter()
                .any(|m| matches!(m, FromAdapter::Running { count: 1 }))
            {
                assert!(Instant::now() < deadline, "the job never ended: {seen:?}");
                seen.extend(from.try_iter());
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let said: Vec<String> = seen
                .iter()
                .filter_map(|m| match m {
                    FromAdapter::JobEnded { job } => Some(job.clone()),
                    _ => None,
                })
                .collect();
            assert_eq!(said, std::slice::from_ref(&ends.job.id), "{seen:?}");
            let ended_at = seen
                .iter()
                .position(|m| matches!(m, FromAdapter::JobEnded { .. }))
                .unwrap();
            let counted_at = seen
                .iter()
                .position(|m| matches!(m, FromAdapter::Running { count: 1 }))
                .unwrap();
            assert!(ended_at < counted_at, "{seen:?}");
            assert!(!said.contains(&stays.job.id));

            // A job outlives its session, and so would this one the test: it is stopped.
            let order = KillOrder {
                id: 1,
                jobs: Vec::new(),
                grace_ms: 1000,
            };
            engine.clone().kill(order).await;
            let killed = from.try_iter().find_map(|m| match m {
                FromAdapter::Killed { stopped, error, .. } => Some((stopped, error)),
                _ => None,
            });
            assert_eq!(killed, Some((vec![stays.job.id.clone()], None)));
            let spool = sshd.info().dir.join("home").join(script::SPOOL);
            let exit = spool.join(&stays.job.id).join("exit");
            let deadline = Instant::now() + Duration::from_secs(5);
            while !exit.exists() {
                assert!(Instant::now() < deadline, "the job never stopped");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
    }

    /// A person's typing hidden from the agent, on a real OpenSSH: a tty job's output size is
    /// read from its spool, and the bytes written between two sizes (a code typed at a prompt,
    /// and its echo) are `*` in a window and left out of a screen, which a read with other
    /// withheld bytes builds again; a read with none shows them.
    #[test]
    fn a_tty_job_s_withheld_output_is_hidden_from_its_reads() {
        let sshd = salsa_devkit::testenv::Sshd::start_with(&salsa_devkit::testenv::SshdOptions {
            no_host_cert: true,
            ..Default::default()
        })
        .unwrap();
        let state = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = tokio::task::LocalSet::new();
        let (engine, _from) = local.block_on(&runtime, engine_on_sshd(&sshd, state.path(), 4));
        local.block_on(&runtime, async {
            let id = salsa_ipc::new_job_id();
            let a = engine.admit(
                id.clone(),
                RunJob {
                    cmd: "printf 'Code: '; read c; echo signed-in; sleep 3614".into(),
                    workdir: None,
                    env: Vec::new(),
                    login: false,
                    shell: None,
                    stdin: true,
                    yield_ms: 0,
                    timeout_ms: None,
                    max_output_tokens: 1000,
                    tty: Some(salsa_ipc::TtySize { cols: 40, rows: 5 }),
                    view: JobView::Stream,
                    sudo: None,
                },
            );
            assert!(!a.queued);
            a.job.started().await.unwrap();
            let read = |view, withheld: Vec<(u64, u64)>, chars: &str| WriteJob {
                job: id.clone(),
                chars: chars.into(),
                eof: false,
                signal: None,
                offset: 0,
                yield_ms: 0,
                max_output_tokens: 1000,
                view,
                withheld,
            };
            let output = |r: &JobResult| format!("{}{}", r.head, r.tail);
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let r = engine
                    .write(read(JobView::Stream, vec![], ""))
                    .await
                    .unwrap();
                if output(&r).contains("Code: ") {
                    break;
                }
                assert!(Instant::now() < deadline, "no prompt: {r:?}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            // The person takes the job over: what they type starts at its size then.
            let from = engine.size(&id).await.unwrap().next_offset;
            assert_eq!(from, 6, "after the prompt");
            engine
                .write(read(JobView::Stream, vec![], "424242\r"))
                .await
                .unwrap();
            loop {
                let r = engine
                    .write(read(JobView::Stream, vec![], ""))
                    .await
                    .unwrap();
                if output(&r).contains("signed-in") {
                    break;
                }
                assert!(Instant::now() < deadline, "never signed in: {r:?}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            // They hand it back: what they typed ends at its size then.
            let size = engine.size(&id).await.unwrap();
            assert_eq!(size.status, JobStatus::Running);
            let to = size.next_offset;
            assert!(to > from + 6, "{from}..{to}");
            let hidden = vec![(from, to)];

            let window = engine
                .write(read(JobView::Stream, hidden.clone(), ""))
                .await
                .unwrap();
            let text = output(&window);
            assert!(!text.contains("4242"), "{text:?}");
            assert_eq!(text, format!("Code: {}", "*".repeat((to - from) as usize)));
            assert_eq!(window.withheld, hidden);
            // A window from inside the range: its part only.
            let mut late = read(JobView::Stream, hidden.clone(), "");
            late.offset = from + 2;
            let late = engine.write(late).await.unwrap();
            assert_eq!(late.withheld, [(from + 2, to)]);
            assert!(output(&late).bytes().all(|b| b == b'*'));

            let lines = |r: &JobResult| r.screen.as_ref().unwrap().lines.concat();
            let shown = engine
                .write(read(JobView::Screen, vec![], ""))
                .await
                .unwrap();
            assert!(lines(&shown).contains("424242"), "{shown:?}");
            assert!(shown.withheld.is_empty());
            for _ in 0..2 {
                let screen = engine
                    .write(read(JobView::Screen, hidden.clone(), ""))
                    .await
                    .unwrap();
                assert!(!lines(&screen).contains("4242"), "{screen:?}");
                assert!(!lines(&screen).contains("signed-in"), "{screen:?}");
                assert_eq!(screen.screen.as_ref().unwrap().lines[0], "Code:");
                assert_eq!(screen.withheld, hidden);
            }
            // While the person still holds it, all that follows its start.
            let open = engine
                .write(read(JobView::Screen, vec![(from, u64::MAX)], ""))
                .await
                .unwrap();
            assert!(!lines(&open).contains("4242"), "{open:?}");
            assert_eq!(open.withheld, [(from, open.next_offset)]);
            let _ = engine
                .write(WriteJob {
                    signal: Some(salsa_ipc::JobSignal::Kill),
                    ..read(JobView::Stream, vec![], "")
                })
                .await;
        });
    }

    /// A secret a tty job prints is `*` on its screen as in its window, where it lies on one
    /// row and where the terminal wrapped it onto the next, a space of it in the last column
    /// too. Two rows the terminal didn't wrap are two texts: what ends one and starts the next
    /// is no secret.
    #[test]
    fn a_tty_job_s_screen_masks_secrets() {
        let sshd = salsa_devkit::testenv::Sshd::start_with(&salsa_devkit::testenv::SshdOptions {
            no_host_cert: true,
            ..Default::default()
        })
        .unwrap();
        let state = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = tokio::task::LocalSet::new();
        let (engine, _from) = local.block_on(&runtime, engine_on_sshd(&sshd, state.path(), 4));
        Rc::make_mut(&mut engine.masker.borrow_mut())
            .add(salsa_ipc::Secret::new(b"tok-s3cr3t-value".to_vec()));
        Rc::make_mut(&mut engine.masker.borrow_mut())
            .add(salsa_ipc::Secret::new(b"my pass phrase".to_vec()));
        local.block_on(&runtime, async {
            let id = salsa_ipc::new_job_id();
            let a = engine.admit(
                id.clone(),
                RunJob {
                    // The second one starts 8 columns before the right edge, and the passphrase
                    // 3 before it: its first space is in the last column.
                    cmd: "echo key tok-s3cr3t-value; printf '%32s' x; echo tok-s3cr3t-value; \
                          printf '%37s' x; echo my pass phrase; echo tok-s3cr; echo 3t-value; \
                          echo done; sleep 3614"
                        .into(),
                    workdir: None,
                    env: Vec::new(),
                    login: false,
                    shell: None,
                    stdin: true,
                    yield_ms: 0,
                    timeout_ms: None,
                    max_output_tokens: 1000,
                    tty: Some(salsa_ipc::TtySize { cols: 40, rows: 10 }),
                    view: JobView::Stream,
                    sudo: None,
                },
            );
            assert!(!a.queued);
            a.job.started().await.unwrap();
            let read = |view| WriteJob {
                job: id.clone(),
                chars: String::new(),
                eof: false,
                signal: None,
                offset: 0,
                yield_ms: 0,
                max_output_tokens: 1000,
                view,
                withheld: Vec::new(),
            };
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let r = engine.write(read(JobView::Stream)).await.unwrap();
                let text = format!("{}{}", r.head, r.tail);
                if text.contains("done") {
                    assert!(
                        !text.contains("s3cr3t") && !text.contains("pass"),
                        "{text:?}"
                    );
                    break;
                }
                assert!(Instant::now() < deadline, "never done: {r:?}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let r = engine.write(read(JobView::Screen)).await.unwrap();
            let lines = r.screen.unwrap().lines;
            assert_eq!(
                lines[..8],
                [
                    "key ****************".to_owned(),
                    format!("{:>32}********", "x"),
                    "********".to_owned(),
                    format!("{:>37}***", "x"),
                    "***********".to_owned(),
                    "tok-s3cr".to_owned(),
                    "3t-value".to_owned(),
                    "done".to_owned(),
                ],
            );
            let _ = engine
                .write(WriteJob {
                    signal: Some(salsa_ipc::JobSignal::Kill),
                    ..read(JobView::Stream)
                })
                .await;
        });
    }

    /// Resizing a watched tty job's terminal, on a real OpenSSH: the job's screen takes the new
    /// size at once, the job hears it (SIGWINCH, `stty size`), and its status says it. Two
    /// resizes at once end at the newer.
    #[test]
    fn a_tty_job_s_resize_reaches_its_screen_and_the_job() {
        let sshd = salsa_devkit::testenv::Sshd::start_with(&salsa_devkit::testenv::SshdOptions {
            no_host_cert: true,
            ..Default::default()
        })
        .unwrap();
        let state = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = tokio::task::LocalSet::new();
        let (engine, _from) = local.block_on(&runtime, engine_on_sshd(&sshd, state.path(), 4));
        local.block_on(&runtime, async {
            let id = salsa_ipc::new_job_id();
            let a = engine.admit(
                id.clone(),
                RunJob {
                    cmd: "trap 'echo size=$(stty size)' WINCH; echo ready; \
                          while :; do sleep 0.05; done"
                        .into(),
                    workdir: None,
                    env: Vec::new(),
                    login: false,
                    shell: None,
                    stdin: false,
                    yield_ms: 0,
                    timeout_ms: None,
                    max_output_tokens: 1000,
                    tty: Some(TtySize { cols: 40, rows: 10 }),
                    view: JobView::Stream,
                    sudo: None,
                },
            );
            a.job.started().await.unwrap();
            let screen = || {
                let engine = engine.clone();
                let id = id.clone();
                async move {
                    engine
                        .write(WriteJob {
                            job: id,
                            chars: String::new(),
                            eof: false,
                            signal: None,
                            offset: 0,
                            yield_ms: 0,
                            max_output_tokens: 1000,
                            view: JobView::Screen,
                            withheld: Vec::new(),
                        })
                        .await
                        .unwrap()
                        .screen
                        .unwrap()
                }
            };
            let shows = |want: &'static str| async move {
                let deadline = Instant::now() + Duration::from_secs(10);
                loop {
                    let s = screen().await;
                    if s.lines.iter().any(|l| l == want) {
                        return s;
                    }
                    assert!(Instant::now() < deadline, "never showed {want}: {s:?}");
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            };
            let s = shows("ready").await;
            assert_eq!((s.cols, s.rows), (40, 10));

            engine.want_size(&id, TtySize { cols: 60, rows: 12 });
            let s = screen().await;
            assert_eq!((s.cols, s.rows), (60, 12), "the screen at once");
            let r = engine.resize(&id).await.unwrap();
            assert_eq!(r.status, JobStatus::Running);
            let s = shows("size=12 60").await;
            assert_eq!((s.cols, s.rows), (60, 12));
            let status = engine.act(&id, &Actions::default()).await.unwrap();
            assert_eq!(status.tty, Some(TtySize { cols: 60, rows: 12 }));

            // A second while the first runs on the target: the target ends at the newer.
            engine.want_size(&id, TtySize { cols: 70, rows: 14 });
            let (one, two) = tokio::join!(engine.resize(&id), async {
                tokio::task::yield_now().await;
                engine.want_size(&id, TtySize { cols: 50, rows: 8 });
                engine.resize(&id).await
            });
            one.unwrap();
            two.unwrap();
            let status = engine.act(&id, &Actions::default()).await.unwrap();
            assert_eq!(status.tty, Some(TtySize { cols: 50, rows: 8 }));
            let s = shows("size=8 50").await;
            assert_eq!((s.cols, s.rows), (50, 8));
            let _ = engine
                .write(WriteJob {
                    job: id.clone(),
                    chars: String::new(),
                    eof: false,
                    signal: Some(salsa_ipc::JobSignal::Kill),
                    offset: 0,
                    yield_ms: 0,
                    max_output_tokens: 100,
                    view: JobView::Stream,
                    withheld: Vec::new(),
                })
                .await;
        });
    }

    /// A kill cuts the file requests in flight: with every channel held by one that never ends,
    /// the kill's script still runs (the channel limit doesn't delay it).
    #[test]
    fn a_kill_cuts_file_requests() {
        use std::os::unix::fs::PermissionsExt;

        // An sftp subsystem that reads its stdin and never answers, as a stalled target's would.
        let stand_in = tempfile::tempdir().unwrap();
        let mute = stand_in.path().join("mute-sftp");
        std::fs::write(&mute, "#!/bin/sh\nwhile read -r _; do :; done\n").unwrap();
        std::fs::set_permissions(&mute, std::fs::Permissions::from_mode(0o755)).unwrap();
        let sshd = salsa_devkit::testenv::Sshd::start_with(&salsa_devkit::testenv::SshdOptions {
            no_host_cert: true,
            sftp_server: Some(mute),
            ..Default::default()
        })
        .unwrap();
        let state = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = tokio::task::LocalSet::new();
        let (engine, from) = local.block_on(&runtime, engine_on_sshd(&sshd, state.path(), 2));
        local.block_on(&runtime, async {
            let requests: Vec<_> = (0..2)
                .map(|_| {
                    let engine = engine.clone();
                    spawn_local(async move {
                        engine
                            .fs(FsRequest::Read(salsa_ipc::FsRead {
                                path: "/etc/hostname".into(),
                                offset: 0,
                                limit: 10,
                            }))
                            .await
                    })
                })
                .collect();
            // Both requests hold a channel, and wait for an answer that never comes.
            let deadline = Instant::now() + Duration::from_secs(5);
            while engine.slots().short < 2 {
                assert!(Instant::now() < deadline, "the file requests never started");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert!(requests.iter().all(|r| !r.is_finished()));

            engine.begin_kill();
            let t0 = Instant::now();
            let order = KillOrder {
                id: 9,
                jobs: Vec::new(),
                grace_ms: 1000,
            };
            tokio::time::timeout(Duration::from_secs(5), engine.clone().kill(order))
                .await
                .expect("the kill waited for the file requests");
            // The requests' channels close at end-of-file, well before CLOSE_TIMEOUT.
            assert!(
                t0.elapsed() < Duration::from_millis(1500),
                "{:?}",
                t0.elapsed()
            );
            let messages: Vec<FromAdapter> = from.try_iter().collect();
            assert!(
                messages.iter().any(|m| matches!(
                    m,
                    FromAdapter::Killed {
                        id: 9,
                        error: None,
                        ..
                    }
                )),
                "{messages:?}"
            );
            for request in requests {
                let e = request.await.unwrap().unwrap_err();
                assert_eq!(
                    (e.code, e.message.as_str()),
                    (JobErrorCode::TargetUnavailable, KILLED)
                );
            }
        });
    }

    #[test]
    fn the_ring_keeps_the_latest_bytes() {
        let job = Job::new("j-000000000000000000000000".into(), 10, None);
        let chunk = vec![7u8; RING];
        for i in 0..3 {
            assert_eq!(job.append(&chunk), 10 + i * RING as u64);
        }
        let end = 10 + 3 * RING as u64;
        assert_eq!(job.read(State::end), end);
        assert_eq!(job.cached((end - 5, end)), Some(vec![7; 5]));
        assert_eq!(job.cached((10, 20)), None, "the start has left the ring");
        assert!(job.read(|s| s.ring.len() <= 2 * RING));
    }
}
