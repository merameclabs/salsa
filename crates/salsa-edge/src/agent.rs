//! Agent sessions: one SSH connection each, in its own adapter process,
//! started with `OpenExec`. The API (`api`) opens them, finds them by handle, and forwards job
//! requests to them; the adapter does the jobs.
//!
//! - **Handles** are `sh-` and 24 lowercase hex characters. The adapter's `--session` id is
//!   internal and never a handle.
//! - **Owners**: each session records the id of the principal that opened
//!   it, and only that principal finds it: another principal's handle is as if it didn't exist.
//! - **Runs**: each session also records the run that opened it, the RUN of
//!   an MCP `run_id` `RUN/LANE`, or `""` for the unnamed run (no `run_id`, one without `/`, and
//!   every REST call). A handle is found only by its owner in its run ([`Agents::get`]): another
//!   run of the same principal gets `session_expired`.
//! - **`open_key`** is per principal and run: an open session of the principal in the run with
//!   the key and its target is reused, which restarts its idle timer. The same key with another
//!   target is `precondition_failed`. Concurrent opens with one key make one session: the first
//!   opens it and the others wait for its result.
//! - **Ending:** a session ends on `close` (`DELETE`), when its adapter exits or fails (its
//!   recording failed, say), and at shutdown. A connection to the target that closes (a sandbox
//!   paused by its provider, a target that restarted) doesn't end it: it suspends, as below. At
//!   shutdown the adapter first answers the requests that are waiting. A session's jobs are never
//!   touched: they keep running on the target. Its queued jobs never start.
//! - **An edge's death** (edge-restart survival, [`kept`]): an ssh session on a target of the
//!   inventory outlives it, kept by its task and adopted by the edge started in its place with
//!   its handle, adapter and jobs. A suspended one, a desktop, and one on a sandbox target end.
//! - **Suspend and resume**: after its idle TTL with no request in progress,
//!   no job queued, the lease the agent's, no watcher attached and no call
//!   held ([`Agent::live`]), or at once when its connection to the target closes (its requests
//!   still waiting answer `target_unavailable`), a session suspends: its adapter (and a desktop's
//!   display processes and frame-budget place) stop, `session.closed` says `suspended`, and it
//!   keeps its handle, lease, steps, memory and place in the registry. Its task stays. The next
//!   call, an open's reuse, or a person's `Join` resumes it: the target read again, a new
//!   connection and session id, `session.opened` with the same handle (a desktop gets a new
//!   `Desk`). One that fails leaves it suspended; one whose target went ends it. A day suspended
//!   ends it.
//! - **Recording**: each session is recorded by its adapter. The calls made on it and
//!   their replies (`crate::calls`) reach the adapter through the session's task, on a queue of
//!   their own that the task empties before each request it forwards, so a call's records always
//!   precede what it does. A close waits for its own reply to be recorded, at most
//!   [`CLOSE_RECORD_WAIT`], before the adapter is shut down.
//! - **Killing**: a kill takes the agent's sessions out of the registry
//!   ([`Agents::take_all`]), so no call finds them, and reaches each session's task on a path of
//!   its own that it takes ahead of its queue ([`Agent::kill`]): the requests queued answer
//!   `agent_killed` and none reaches the adapter; the adapter stops the session's jobs (`Kill`,
//!   then `Killed`); then the session ends, audited `killed`. A session that opens while its
//!   agent is killed is closed at once.
//! - **Desktops**: a session on a vnc or rdp target runs in a hub
//!   ([`crate::hub::open_agent`]) with its display processes; its task here ([`DeskTask`]) owns
//!   the registry's side (the idle TTL, close, kill, records, the dev stats), and its calls go
//!   to the session's [`crate::desktop::Desk`]. It opens once its first picture is composed and
//!   quiet, within 10 s of `Opened`. It has no jobs: a kill ends its acts, which release what
//!   they hold, then the session.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use salsa_control::Principal;
use salsa_ipc::keys::CertKind;
use salsa_ipc::{
    FailCode, FromAdapter, FsRequest, FsResult, JobErrorCode, JobRequest, JobResult, JobStatus,
    RunJob, ToAdapter, WriteJob,
};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use crate::api::{ApiError, Code, detached};
use crate::certs::CertPlan;
use crate::config::{Config, Target};
use crate::keys::{Keys, NoSecrets};
use crate::limits::Place;
use crate::session::{Event, KILL_AFTER, Session};
use crate::supervisor::Supervisor;

/// Requests queued to a session's task.
const QUEUE: usize = 64;
/// How long a closed session waits for the close's reply to be recorded.
pub(crate) const CLOSE_RECORD_WAIT: Duration = Duration::from_secs(1);

/// What came of a request sent to the adapter.
#[derive(Debug)]
pub(crate) enum Sent<T> {
    /// The adapter's answer, or why the request never reached it.
    Done(Result<T, ApiError>),
    /// The session ended after the request was sent and before the answer: the request may have
    /// reached the adapter, and done what it asked.
    Ended,
}

impl<T> Sent<T> {
    /// The answer, with a session that ended during the request as an error.
    pub(crate) fn answer(self) -> Result<T, ApiError> {
        match self {
            Self::Done(answer) => answer,
            Self::Ended => Err(ApiError::new(
                Code::TargetUnavailable,
                "the session ended during the request",
            )),
        }
    }
}

/// An open agent session.
#[derive(Debug)]
pub(crate) struct Agent {
    pub(crate) handle: String,
    /// The id of the principal that opened it, its owner: `dev`, `sp-…`, `u-…`, or a composite
    /// `mc-…/for:u-…` or `ct-…/for:u-…`.
    pub(crate) principal: String,
    /// That principal, whose rights the access sweep checks again while it runs
    /// ([`crate::access`]): set by every open; a test's session, which no open checked, has none
    /// unless its test sets it.
    pub(crate) opener: std::sync::OnceLock<Principal>,
    /// The run that opened it: a `run_id`'s RUN, or `""` for the unnamed run.
    pub(crate) run: String,
    /// The adapter's session id, which the dev endpoints use: a new one at each resume.
    session_id: Mutex<String>,
    pub(crate) target: String,
    pub(crate) open_key: Option<String>,
    pub(crate) idle_ttl: Duration,
    /// MCP's steps, lanes and execute-once memory, which end with the
    /// session.
    pub(crate) mcp: crate::mcp::once::Memory,
    tx: mpsc::Sender<Cmd>,
    /// Records for the adapter: never waits.
    records: mpsc::UnboundedSender<crate::calls::Rec>,
    /// The last call number given out.
    calls: Mutex<u64>,
    /// The number of the call that closed it, 0 until one did. Set before the close reaches its
    /// task, since the close's reply can be recorded first.
    closed_by: Arc<AtomicU64>,
    /// The kill's path to its task, ahead of its queue: taken once.
    kill: Mutex<Option<oneshot::Sender<KillReq>>>,
    /// Its jobs running and queued, as its adapter last reported them.
    running: Arc<AtomicU32>,
    /// A desktop session's state; `None` for an ssh session's. A resume gives it a new
    /// one.
    desk: Mutex<Option<Arc<crate::desktop::Desk>>>,
    /// Its input lease.
    pub(crate) lease: Arc<crate::lease::Lease>,
    /// Its target's kind: `ssh`, `vnc` or `rdp`.
    pub(crate) kind: &'static str,
    /// When it opened, in seconds since the epoch.
    pub(crate) created: i64,
    /// The tty jobs it started, newest last: at most [`TTY_JOBS`].
    tty_jobs: Mutex<VecDeque<TtyJob>>,
    /// The jobs it started with no tty, while they run: at most [`PLAIN_JOBS`]. No person takes
    /// one over, so nothing is ever withheld from its reads, which read no store for it
    /// ([`Agent::call`]).
    plain_jobs: Mutex<HashSet<String>>,
    /// How many of its tty jobs have ended: a run follows it.
    tty_ends: tokio::sync::watch::Sender<u64>,
    /// Its tty jobs' watch sessions, by job: one each, opened by the first watcher.
    watches: Mutex<HashMap<String, Arc<tokio::sync::Mutex<Option<crate::hub::Hub>>>>>,
    /// The SHA-256s of the approval screens its recording holds as `image` records:
    /// each is recorded once.
    images: Mutex<std::collections::HashSet<[u8; 32]>>,
    /// Suspend and resume.
    life: Arc<Life>,
    /// Where its calls' spans go, with `[telemetry]`.
    pub(crate) spans: Option<Arc<crate::telemetry::spans::Spans>>,
}

/// A session's suspend and resume: whether it is suspended, whether a
/// resume is still to be said, and the calls that keep it from suspending.
#[derive(Debug, Default)]
struct Life {
    /// Set by its task while it is suspended (and while it decides to suspend).
    suspended: std::sync::atomic::AtomicBool,
    /// Why it is suspended, while it is: its connection to the target closed, rather than it
    /// idling out.
    lost: std::sync::atomic::AtomicBool,
    /// A resume no MCP result or REST answer has said yet.
    resumed: std::sync::atomic::AtomicBool,
    /// Calls between their [`Agent::live`] and their end.
    holds: std::sync::atomic::AtomicUsize,
    /// What a person's list shows of it changed, other than its lease and its tty jobs' ends: a
    /// suspend, a resume, a tty job started.
    changed: tokio::sync::Notify,
    /// Its tty jobs changed: its task keeps its record again ([`kept`]).
    kept: tokio::sync::Notify,
    /// Its task has asked the supervisor to keep it ([`kept`]): a change of its lease waits
    /// until the supervisor has it ([`Agent::kept`]).
    keeps: std::sync::atomic::AtomicBool,
    /// What the store has of it for its person's list on every node ([`Agents::follow`]): `None`
    /// while nothing keeps it there.
    carded: tokio::sync::watch::Sender<Option<serde_json::Value>>,
}

/// How long a change of a session waits for the store to have it ([`Agent::carded`]).
const CARDED: Duration = Duration::from_secs(1);

/// A call on a session that is connected: while any is held, the session doesn't suspend.
#[derive(Debug)]
pub(crate) struct Hold(Arc<Life>);

impl Drop for Hold {
    fn drop(&mut self) {
        self.0.holds.fetch_sub(1, Ordering::SeqCst);
    }
}

/// How many tty jobs a session remembers.
pub(crate) const TTY_JOBS: usize = 8;
/// How many running jobs with no tty a session remembers: past them, a job's reads read what is
/// withheld from the store, as another session's reads of it do.
const PLAIN_JOBS: usize = 64;
/// The longest `command` a tty job is listed with, in characters.
const TTY_COMMAND: usize = 200;

/// A tty job an ssh session started: what the page lists and a watch session needs.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct TtyJob {
    pub(crate) job: String,
    /// `cmd`, cut to 200 characters (its first 199 and `…` when longer).
    pub(crate) command: String,
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    pub(crate) created: i64,
    /// Its shell has ended: nothing is left to watch or take over.
    pub(crate) ended: bool,
}

/// A kill of a session: the ids of the records' jobs on its target, the
/// refusal its queued requests answer, and when its target is unreached.
#[derive(Debug)]
pub(crate) struct KillReq {
    jobs: Vec<String>,
    refused: ApiError,
    deadline: Instant,
    /// What its `session.closed` says ([`Agent::end_stopping`]): `killed`, `closed` for a run
    /// that ended, or `revoked`.
    end: &'static str,
    /// What it stopped, or why it couldn't; `None` for a session with no connection to stop
    /// jobs on, whose jobs a kill session stops.
    reply: oneshot::Sender<Option<Result<crate::kills::Stopped, String>>>,
}

#[derive(Debug)]
pub(crate) enum Cmd {
    Job {
        request: JobRequest,
        /// A run's place in the jobs budget, until the adapter's count holds its job.
        place: Option<Place>,
        reply: oneshot::Sender<Result<JobResult, ApiError>>,
    },
    Fs {
        request: FsRequest,
        reply: oneshot::Sender<Result<FsResult, ApiError>>,
    },
    /// A dev query (the stats, or the recorder's); `None` if the session ends first.
    Query {
        query: salsa_ipc::Query,
        reply: oneshot::Sender<Option<String>>,
    },
    /// A request that didn't reach the adapter: an open that reused the session.
    Touch,
    /// `DELETE`, or `session_close`: the call's number, whose reply the session waits for.
    Close { after: Option<u64> },
    /// Its sandbox target went: `session.closed` says `reason`.
    End { reason: &'static str },
    /// A call found it suspended: reconnect it. A connected session
    /// answers at once.
    Resume {
        reply: oneshot::Sender<Result<(), ApiError>>,
    },
    /// Keep its record as it is now ([`kept`]), and answer once the supervisor has it.
    Keep { reply: oneshot::Sender<()> },
}

impl Agent {
    /// The adapter's session id: the current connection's.
    pub(crate) fn session_id(&self) -> String {
        self.session_id
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// A desktop session's state, the current connection's; `None` for an ssh session.
    pub(crate) fn desk(&self) -> Option<Arc<crate::desktop::Desk>> {
        self.desk.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Whether its session has ended: its task no longer takes commands.
    pub(crate) fn ended(&self) -> bool {
        self.tx.is_closed()
    }

    /// Once its record as it is now, its lease's with it, is kept for the next edge, should this
    /// one die ([`kept`]): at once for a session that isn't kept. A lease change waits for it
    /// before it is answered or its watchers hear it, so that what a person was told goes on
    /// after a restart.
    pub(crate) async fn kept(&self) {
        if !self.life.keeps.load(Ordering::SeqCst) {
            return;
        }
        let (reply, kept) = oneshot::channel();
        if self.tx.send(Cmd::Keep { reply }).await.is_ok() {
            // Dropped unanswered: the session or the control channel ended.
            let _ = kept.await;
        }
    }

    /// As a session whose task has asked the supervisor to keep it: a test that plays its task
    /// answers [`Cmd::Keep`].
    #[cfg(test)]
    pub(crate) fn keeps_for_test(&self) {
        self.life.keeps.store(true, Ordering::SeqCst);
    }

    /// Whether it is a desktop session (vnc or rdp).
    pub(crate) fn is_desktop(&self) -> bool {
        self.kind != "ssh"
    }

    /// Whether it is suspended.
    pub(crate) fn suspended(&self) -> bool {
        self.life.suspended.load(Ordering::SeqCst)
    }

    /// Why it is suspended: `idle`, it idled out, or `lost`, its connection
    /// to the target closed; `None` while it is
    /// connected.
    pub(crate) fn suspended_reason(&self) -> Option<&'static str> {
        if !self.suspended() {
            return None;
        }
        Some(if self.life.lost.load(Ordering::SeqCst) {
            "lost"
        } else {
            "idle"
        })
    }

    /// The session, connected: a suspended one resumes first, and calls that find it resuming
    /// wait for that one resume. The hold keeps it from suspending until
    /// the call ends. A resume that fails answers its error, and the session stays suspended;
    /// one whose target went, or whose principal may no longer use it, ends it:
    /// `session_expired`.
    pub(crate) async fn live(&self) -> Result<Hold, ApiError> {
        // The hold first: its task suspends only after it saw no hold with `suspended` set.
        self.life.holds.fetch_add(1, Ordering::SeqCst);
        let hold = Hold(self.life.clone());
        if !self.life.suspended.load(Ordering::SeqCst) {
            return Ok(hold);
        }
        let (reply, answer) = oneshot::channel();
        if self.tx.send(Cmd::Resume { reply }).await.is_err() {
            return Err(expired(&self.handle));
        }
        answer
            .await
            .unwrap_or_else(|_| Err(expired(&self.handle)))?;
        Ok(hold)
    }

    /// Returns once its person's list has it on every node as it is now, or after [`CARDED`]. An
    /// answer that says it changed waits for this: the page reads its list next, through any node.
    pub(crate) async fn carded(&self) {
        let mut carded = self.life.carded.subscribe();
        let now = |c: &Option<serde_json::Value>| {
            c.as_ref()
                .is_none_or(|c| self.ended() || *c == crate::agents_api::card(self))
        };
        if tokio::time::timeout(CARDED, carded.wait_for(now))
            .await
            .is_err()
        {
            tracing::warn!(
                handle = %self.handle,
                "the store doesn't have an agent session's change yet: another node's lists show \
                 what it was until it does"
            );
        }
    }

    /// Whether a resume happened that no MCP result or REST answer has said yet; the first that
    /// asks says it (REST's `Salsa-Resumed`).
    pub(crate) fn take_resumed(&self) -> bool {
        self.life.resumed.swap(false, Ordering::SeqCst)
    }

    /// Notes a tty job it started: the newest [`TTY_JOBS`] are kept.
    pub(crate) fn note_tty_job(&self, job: &str, cmd: &str, size: salsa_ipc::TtySize) {
        let command = crate::policy::cut(cmd, TTY_COMMAND);
        let mut jobs = self.tty_jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.push_back(TtyJob {
            job: job.to_owned(),
            command,
            cols: size.cols,
            rows: size.rows,
            created: salsa_control::store::now(),
            ended: false,
        });
        while jobs.len() > TTY_JOBS {
            jobs.pop_front();
        }
        drop(jobs);
        self.life.changed.notify_one();
        self.life.kept.notify_one();
    }

    /// Notes a job it started with no tty, still running: its reads read no store for what is
    /// withheld from them, until it ends.
    pub(crate) fn note_plain_job(&self, job: &str) {
        let mut jobs = self.plain_jobs.lock().unwrap_or_else(|e| e.into_inner());
        if jobs.len() < PLAIN_JOBS {
            jobs.insert(job.to_owned());
        }
    }

    /// Its tty job `job`'s terminal was resized by the person who holds its watch's lease
    /// (watching in depth): it is listed, and its next watch session opens, at `size`, and its
    /// adapter resizes the job's emulator now and its terminal on the target. Sent in the order
    /// the resizes came, so the adapter ends at the newest; a size it already has, or an ended
    /// job's, sends nothing.
    pub(crate) fn resize_tty_job(&self, job: &str, size: salsa_ipc::TtySize) {
        {
            let mut jobs = self.tty_jobs.lock().unwrap_or_else(|e| e.into_inner());
            let Some(j) = jobs.iter_mut().find(|j| j.job == job && !j.ended) else {
                return;
            };
            if (j.cols, j.rows) == (size.cols, size.rows) {
                return;
            }
            (j.cols, j.rows) = (size.cols, size.rows);
        }
        self.life.changed.notify_one();
        self.life.kept.notify_one();
        // No one waits for its answer: the job's next screen view is at the new size.
        let (reply, _) = oneshot::channel();
        let request = JobRequest::Resize {
            job: job.to_owned(),
            size,
        };
        if self
            .tx
            .try_send(Cmd::Job {
                request,
                place: None,
                reply,
            })
            .is_err()
        {
            tracing::warn!(handle = %self.handle, job, "a tty job's resize didn't reach its session");
        }
    }

    /// The slot of `job`'s watch session: its hub while one runs.
    pub(crate) fn watch_slot(&self, job: &str) -> Arc<tokio::sync::Mutex<Option<crate::hub::Hub>>> {
        let mut watches = self.watches.lock().unwrap_or_else(|e| e.into_inner());
        watches.retain(|_, slot| {
            slot.try_lock()
                .map_or(true, |hub| hub.as_ref().is_some_and(|h| !h.is_closed()))
        });
        watches.entry(job.to_owned()).or_default().clone()
    }

    /// The tty job whose running watch session's id (its recording's) is `id`, and its hub. A
    /// slot held this moment (a watch session opening, a join or resume finding it) is passed
    /// over: one opening has no hub yet.
    pub(crate) fn watch_recording(&self, id: &str) -> Option<(String, crate::hub::Hub)> {
        let watches = self.watches.lock().unwrap_or_else(|e| e.into_inner());
        watches.iter().find_map(|(job, slot)| {
            let hub = slot.try_lock().ok()?.clone()?;
            (!hub.is_closed() && hub.recording() == Some(id)).then(|| (job.clone(), hub))
        })
    }

    /// Its job `job` ended (`FromAdapter::JobEnded`). A tty job is marked so, and its watch
    /// session, if one is open or opening, ends as a terminal whose shell exited does: its
    /// watchers hear `Closed{exit}`, so no tab of it says the agent's request needs them or
    /// offers a take-over of a terminal that takes no input.
    pub(crate) fn job_ended(&self, job: &str) {
        self.plain_jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(job);
        let tty = {
            let mut jobs = self.tty_jobs.lock().unwrap_or_else(|e| e.into_inner());
            jobs.iter_mut()
                .find(|j| j.job == job)
                .map(|j| j.ended = true)
                .is_some()
        };
        if !tty {
            return;
        }
        self.tty_ends.send_modify(|n| *n += 1);
        self.life.kept.notify_one();
        let slot = self
            .watches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(job)
            .cloned();
        if let Some(slot) = slot {
            // A watch session still opening holds the slot: it ends once it has opened.
            tokio::spawn(async move {
                let hub = slot.lock().await.clone();
                if let Some(hub) = hub {
                    hub.send(crate::hub::Cmd::End(
                        salsa_proto::control::CloseReason::Exit,
                    ))
                    .await;
                }
            });
        }
    }

    /// Its tty jobs' ends, from now on: a change at each.
    pub(crate) fn tty_ends(&self) -> tokio::sync::watch::Receiver<u64> {
        self.tty_ends.subscribe()
    }

    /// Whether its tty job `job` has ended.
    pub(crate) fn tty_job_ended(&self, job: &str) -> bool {
        let jobs = self.tty_jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.iter().any(|j| j.job == job && j.ended)
    }

    /// Its tty jobs, newest first.
    pub(crate) fn tty_jobs(&self) -> Vec<TtyJob> {
        let jobs = self.tty_jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.iter().rev().cloned().collect()
    }

    /// Whether the principal whose id is `owner` reaches it in `run`: the binding to (subject,
    /// actor, run) every lookup by owner checks.
    fn bound_to(&self, owner: &str, run: &str) -> bool {
        self.principal == owner && self.run == run
    }

    /// Sends a job request to the adapter and waits for its answer.
    pub(crate) async fn call(&self, request: JobRequest) -> Result<JobResult, ApiError> {
        let JobRequest::Write(mut w) = request else {
            return self.job(request).await;
        };
        // What a person typed into the job is withheld from every read of it,
        // from whichever session of its run, on
        // whichever node, after a restart too: the ranges are kept with the job's record.
        // A read waits up to its `yield_ms`, and a
        // person may take the job over meanwhile: an answer read with other ranges than those
        // now is read again at once (no input, no wait) with those, until they agree, so no
        // answer the agent gets shows what a take-over began to withhold. A range is kept before
        // the take-over it is for is in force, so an answer built before then holds none of the
        // person's keys, and one built after it is read again. A job it started with no tty has
        // nothing withheld, and its reads read none of that from the store (a waiting run's check
        // polls its command's job each time).
        let plain = self
            .plain_jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&w.job);
        if plain {
            let result = self.job(JobRequest::Write(w)).await?;
            if matches!(result.status, JobStatus::Exited | JobStatus::Lost) {
                self.job_ended(&result.job);
            }
            return Ok(result);
        }
        w.withheld = self.lease.withheld(&w.job).await?;
        let again = WriteJob {
            chars: String::new(),
            eof: false,
            signal: None,
            yield_ms: 0,
            ..w.clone()
        };
        let mut sent = w.withheld.clone();
        let mut result = self.job(JobRequest::Write(w)).await?;
        loop {
            let now = self.lease.withheld(&again.job).await?;
            if now == sent {
                return Ok(result);
            }
            sent.clone_from(&now);
            result = self
                .job(JobRequest::Write(WriteJob {
                    withheld: now,
                    ..again.clone()
                }))
                .await?;
        }
    }

    async fn job(&self, request: JobRequest) -> Result<JobResult, ApiError> {
        self.send(|reply| Cmd::Job {
            request,
            place: None,
            reply,
        })
        .await
    }

    /// Sends a `shell_run` of the job `job`, whose id the edge made and recorded, to the adapter
    /// and waits for its answer. Its `place` in the jobs budget
    /// goes once the adapter's `Running` count holds the job, which comes before the answer, or
    /// with the answer if the adapter refused the run: never both at once.
    pub(crate) async fn run(&self, job: String, run: RunJob, place: Place) -> Sent<JobResult> {
        self.ask(|reply| Cmd::Job {
            request: JobRequest::Run { job, run },
            place: Some(place),
            reply,
        })
        .await
    }

    /// Sends a file request to the adapter and waits for its answer.
    pub(crate) async fn fs(&self, request: FsRequest) -> Result<FsResult, ApiError> {
        self.send(|reply| Cmd::Fs { request, reply }).await
    }

    async fn send<T>(
        &self,
        cmd: impl FnOnce(oneshot::Sender<Result<T, ApiError>>) -> Cmd,
    ) -> Result<T, ApiError> {
        self.ask(cmd).await.answer()
    }

    async fn ask<T>(
        &self,
        cmd: impl FnOnce(oneshot::Sender<Result<T, ApiError>>) -> Cmd,
    ) -> Sent<T> {
        let (reply, answer) = oneshot::channel();
        if self.tx.send(cmd(reply)).await.is_err() {
            return Sent::Done(Err(expired(&self.handle)));
        }
        answer.await.map_or(Sent::Ended, Sent::Done)
    }

    /// The adapter's answer to a dev query.
    pub(crate) async fn query(&self, query: salsa_ipc::Query) -> Option<String> {
        let (reply, answer) = oneshot::channel();
        self.tx.send(Cmd::Query { query, reply }).await.ok()?;
        answer.await.ok().flatten()
    }

    /// Restarts the idle timer, for a request that doesn't reach the adapter.
    pub(crate) fn touch(&self) {
        let _ = self.tx.try_send(Cmd::Touch);
    }

    /// Numbers the next call, and queues the records `make` gives for that number: its `call`
    /// and `request` records, in the order the numbers are given.
    pub(crate) fn record_call(&self, make: impl FnOnce(u64) -> Vec<crate::calls::Rec>) -> u64 {
        let mut last = self.calls.lock().unwrap_or_else(|e| e.into_inner());
        *last += 1;
        for rec in make(*last) {
            self.record(rec);
        }
        *last
    }

    /// Queues a record for the adapter. A session that has ended drops it.
    pub(crate) fn record(&self, rec: crate::calls::Rec) {
        let _ = self.records.send(rec);
    }

    /// Queues an image's `image` records, unless its recording already has
    /// that image.
    pub(crate) fn record_image(&self, png: &[u8]) {
        use sha2::{Digest, Sha256};
        let sha: [u8; 32] = Sha256::digest(png).into();
        if !self
            .images
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(sha)
        {
            return;
        }
        for payload in salsa_rec::image_payloads(&sha, png) {
            self.record(crate::calls::Rec {
                kind: salsa_rec::kind::IMAGE,
                payload,
                reply_of: None,
            });
        }
    }

    /// Ends the session ahead of whatever its queue holds, as a kill does:
    /// its adapter stops every job it launched and `jobs`, then the session ends, its
    /// `session.closed` saying `end` (`killed` for a kill; `closed` for an agent run that ended,
    /// whose commands nobody could reach again; `revoked` for a person an admin turned off or
    /// removed). A suspended ssh session stops them through a kill session.
    /// What it stopped, or why it couldn't; `None` when the session's task had ended, or another
    /// stop took it.
    pub(crate) async fn end_stopping(
        &self,
        jobs: Vec<String>,
        refused: ApiError,
        deadline: Instant,
        end: &'static str,
    ) -> Option<Result<crate::kills::Stopped, String>> {
        let tx = self.kill.lock().unwrap_or_else(|e| e.into_inner()).take()?;
        let (reply, answer) = oneshot::channel();
        tx.send(KillReq {
            jobs,
            refused,
            deadline,
            end,
            reply,
        })
        .ok()?;
        answer.await.ok().flatten()
    }
}

/// `^[A-Za-z0-9._:-]{1,64}$`: a run's or a lane's name.
fn run_part(s: &str) -> bool {
    crate::api::token(s, 64)
}

/// Whether `run_id` is `LANE` or `RUN/LANE`.
pub(crate) fn valid_run_id(run_id: &str) -> bool {
    match run_id.split_once('/') {
        Some((run, lane)) => run_part(run) && run_part(lane),
        None => run_part(run_id),
    }
}

/// The run of a call with `run_id` (valid): its RUN, or `""` for the unnamed run when it has no
/// `run_id` or one without `/`.
pub(crate) fn run_of(run_id: Option<&str>) -> &str {
    run_id
        .and_then(|r| r.split_once('/'))
        .map_or("", |(run, _)| run)
}

/// How many of the handles the access sweep ended [`Agents::gone`] remembers.
const REVOKED_KEPT: usize = 256;

pub(crate) fn expired(handle: &str) -> ApiError {
    ApiError::new(
        Code::SessionExpired,
        format!(
            "session {handle} doesn't exist: it was closed, it was suspended for a day, it failed, or it was never opened"
        ),
    )
}

/// An open's result, once it has one.
type Opened = Option<Result<Arc<Agent>, ApiError>>;
/// The open result an `open_key`'s other openers wait for.
type Opening = watch::Receiver<Opened>;

/// Every agent session.
#[derive(Debug)]
pub(crate) struct Agents {
    supervisor: Supervisor,
    /// Signs each session's certificates.
    keys: Keys,
    /// The config: the certificates' lifetime and the jobs' settings.
    config: Arc<Config>,
    shutdown: CancellationToken,
    /// Where sessions' openings and ends are audited.
    audit: Arc<crate::audit::Audit>,
    /// The spool, where each session's recording is made.
    spool: std::path::PathBuf,
    /// The kills in force: a session that opens for a killed agent is closed.
    kills: Arc<crate::kills::Kills>,
    /// `--session-linger`: how long a desktop's lease holder whose connection dropped keeps the
    /// lease, for a `Resume`; and an adopted session's holder (`kept`).
    linger: std::time::Duration,
    /// The frame budget: a desktop's open takes a place in it.
    budget: Arc<crate::budget::Ledger>,
    /// `--lease-idle`: how long a person who took a session over may send nothing before it goes
    /// back to the agent (watching in depth); `None` never.
    lease_idle: Option<std::time::Duration>,
    inner: Mutex<Inner>,
    /// The store, where a session's ephemeral sandbox target goes when it ends.
    db: Option<crate::db::Db>,
    /// Sessions opened with `ephemeral`, by handle: their sandbox targets.
    ephemerals: Mutex<HashMap<String, crate::sandboxes::Ephemeral>>,
    /// The owners and handles of the sessions the access sweep ended, newest last, at most
    /// [`REVOKED_KEPT`]: a later call of the owner's on one says why it is gone ([`Agents::gone`]).
    revoked: Mutex<VecDeque<(String, String)>>,
    /// The desktop sessions' window readers over SSH.
    readers: crate::xwindow_over::Readers,
    /// Each desktop target's blanks, by its name: what a `type_secret` typed there, which every
    /// agent session on it blanks, kept in the store, where
    /// every node reads them.
    blanks: Mutex<HashMap<String, crate::desktop::Blanks>>,
    /// The edge's tracker: its shutdown waits for an agent desktop's hub to end, which clears a
    /// holder's text from the target first.
    tracker: tokio_util::task::TaskTracker,
    /// Whose sessions changed, for their Inbox's poll.
    changes: Arc<crate::changes::Changes>,
    /// Where the sessions' calls' spans go, with `[telemetry]`.
    spans: Option<Arc<crate::telemetry::spans::Spans>>,
}

#[derive(Debug, Default)]
struct Inner {
    /// Oldest first.
    sessions: Vec<Arc<Agent>>,
    /// Opens in progress, by (principal id, run, `open_key`): the target, and the result to wait
    /// for.
    opening: HashMap<(String, String, String), (String, Opening)>,
}

impl Inner {
    /// The open session an open by `owner` in `run` with `key` reuses, if there is one.
    fn reusable(&self, owner: &str, run: &str, key: &str) -> Option<&Arc<Agent>> {
        self.sessions
            .iter()
            .find(|a| a.bound_to(owner, run) && a.open_key.as_deref() == Some(key))
    }
}

impl Agents {
    pub(crate) fn new(
        supervisor: Supervisor,
        keys: Keys,
        config: Arc<Config>,
        shutdown: CancellationToken,
        audit: Arc<crate::audit::Audit>,
        spool: std::path::PathBuf,
        kills: Arc<crate::kills::Kills>,
    ) -> Self {
        Self {
            supervisor,
            keys,
            config,
            shutdown,
            audit,
            spool,
            kills,
            linger: std::time::Duration::from_secs(60),
            budget: crate::budget::Ledger::new(crate::config::Budget::host_defaults()),
            lease_idle: Some(crate::DEFAULT_LEASE_IDLE),
            inner: Mutex::default(),
            db: None,
            ephemerals: Mutex::default(),
            revoked: Mutex::default(),
            readers: crate::xwindow_over::Readers::default(),
            blanks: Mutex::default(),
            tracker: tokio_util::task::TaskTracker::new(),
            changes: Arc::default(),
            spans: None,
        }
    }

    /// How an agent session's recording is made: in the spool, under `[recording]`, its row in
    /// the recordings' index when the store is set.
    fn recording_plan(&self) -> crate::recording::Plan {
        crate::recording::Plan {
            spool: self.spool.clone(),
            policy: self.config.recording.clone(),
            embed_user: None,
            index: self.db.clone().map(|db| crate::recording::Index {
                db,
                spool: self.spool.clone(),
                tracker: self.tracker.clone(),
            }),
        }
    }

    /// The blanks of the desktop target `target`, which its agent sessions share, kept in the
    /// store.
    pub(crate) fn blanks_of(&self, target: &str) -> crate::desktop::Blanks {
        self.blanks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(target.to_owned())
            .or_insert_with(|| {
                Arc::new(crate::desktop::DesktopBlanks::kept(self.db.clone(), target))
            })
            .clone()
    }

    /// The desktop sessions' window readers over SSH.
    pub(crate) fn readers(&self) -> &crate::xwindow_over::Readers {
        &self.readers
    }

    /// `[x_displays]`'s display for the desktop target `target`.
    pub(crate) fn x_display(&self, target: &str) -> Option<crate::config::XDisplay> {
        self.config.x_displays.get(target).cloned()
    }

    /// The audit log, where sessions' openings and ends go.
    pub(crate) fn audit(&self) -> Arc<crate::audit::Audit> {
        self.audit.clone()
    }

    /// Cancelled as the server shuts down.
    pub(crate) fn shutdown_token(&self) -> CancellationToken {
        self.shutdown.clone()
    }

    /// The ssh target named `name` in the inventory (a window reader's, which `[x_displays]`
    /// names), or why there is none.
    pub(crate) async fn ssh_target(&self, name: &str) -> Result<Target, String> {
        let db = self.db.clone().ok_or("no store")?;
        let wanted = name.to_owned();
        let target = db
            .run(move |s| s.target(&wanted))
            .await
            .map_err(|e| format!("reading the inventory failed: {e:#}"))?
            .ok_or_else(|| format!("no target is named {name:?}"))?;
        if target.kind != crate::config::TargetKind::Ssh {
            return Err(format!(
                "{name} is a {} target, not ssh",
                target.kind.as_str()
            ));
        }
        Ok(target)
    }

    /// Sets the store, where ephemeral sandbox targets go when their sessions end.
    pub(crate) fn with_db(mut self, db: crate::db::Db) -> Self {
        self.db = Some(db);
        self
    }

    /// Sets whom a session's change is told to: the edge's.
    pub(crate) fn with_changes(mut self, changes: Arc<crate::changes::Changes>) -> Self {
        self.changes = changes;
        self
    }

    /// Sets where the sessions' calls' spans go: `[telemetry]`'s exporter's queue.
    pub(crate) fn with_spans(mut self, spans: Option<Arc<crate::telemetry::spans::Spans>>) -> Self {
        self.spans = spans;
        self
    }

    /// Notes that the session `handle` was opened with `ephemeral`: its
    /// target goes when it ends. A retry's open names a target already noted.
    pub(crate) fn mark_ephemeral(&self, handle: &str, ephemeral: &crate::sandboxes::Ephemeral) {
        self.ephemerals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(handle.to_owned())
            .or_insert_with(|| ephemeral.clone());
    }

    /// Takes the ephemeral sandbox the session `handle` was opened with out of the registry: its
    /// close removes it now.
    pub(crate) fn take_ephemeral(&self, handle: &str) -> Option<crate::sandboxes::Ephemeral> {
        self.ephemerals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(handle)
    }

    /// The ephemeral sandbox the session `handle` was opened with, if any.
    pub(crate) fn ephemeral_of(&self, handle: &str) -> Option<crate::sandboxes::Ephemeral> {
        self.ephemerals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(handle)
            .cloned()
    }

    /// The session `handle` ended: its ephemeral sandbox target, if it has one, goes
    /// (`session_ended`): the registration it made alone, not one made since under its name.
    pub(crate) fn ephemeral_ended(self: &Arc<Self>, handle: &str) {
        let Some(ephemeral) = self.take_ephemeral(handle) else {
            return;
        };
        let Some(db) = self.db.clone() else {
            return;
        };
        let agents = self.clone();
        tokio::spawn(async move {
            let removed = crate::sandboxes::remove_from(
                &db,
                &agents.keys,
                &agents,
                &ephemeral.target,
                salsa_control::inventory::SandboxRow::Exactly(ephemeral.registration()),
                crate::sandboxes::Reason::SessionEnded,
            )
            .await;
            if let Err(e) = removed {
                tracing::warn!(target = %ephemeral.target, "an ephemeral sandbox target's end: {}", e.message);
            }
        });
    }

    /// Sets the edge's tracker of what its shutdown waits for (one of its own until then).
    pub(crate) fn with_tracker(mut self, tracker: tokio_util::task::TaskTracker) -> Self {
        self.tracker = tracker;
        self
    }

    /// Sets the edge's frame budget (the host's defaults until then).
    pub(crate) fn with_budget(mut self, budget: Arc<crate::budget::Ledger>) -> Self {
        self.budget = budget;
        self
    }

    /// Sets `--session-linger`, a dropped lease holder's grace (60 s until then).
    pub(crate) fn with_linger(mut self, linger: std::time::Duration) -> Self {
        self.linger = linger;
        self
    }

    /// `--lease-idle` (watching in depth): zero never times a take-over out.
    pub(crate) fn with_lease_idle(mut self, idle: std::time::Duration) -> Self {
        self.lease_idle = (!idle.is_zero()).then_some(idle);
        self
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A new session's MCP memory, and its lease, which shares the memory's epoch.
    fn lease(
        &self,
        handle: &str,
        session_id: &str,
        records: &mpsc::UnboundedSender<crate::calls::Rec>,
    ) -> (crate::mcp::once::Memory, Arc<crate::lease::Lease>) {
        let mcp = crate::mcp::once::Memory::default();
        let lease = crate::lease::Lease::new(
            handle.to_owned(),
            session_id.to_owned(),
            self.audit.clone(),
            records.clone(),
            mcp.epoch_cell(),
            self.lease_idle,
            self.db.clone(),
        );
        (mcp, lease)
    }

    /// `principal`'s open sessions in `run`, oldest first.
    pub(crate) fn list(&self, principal: &Principal, run: &str) -> Vec<Arc<Agent>> {
        self.inner()
            .sessions
            .iter()
            .filter(|a| a.bound_to(principal.id(), run))
            .cloned()
            .collect()
    }

    /// The session whose adapter has the session id `id`: none for a suspended session, whose
    /// session id names an ended connection and a complete recording.
    pub(crate) fn by_session_id(&self, id: &str) -> Option<Arc<Agent>> {
        self.inner()
            .sessions
            .iter()
            .find(|a| a.session_id() == id && !a.suspended())
            .cloned()
    }

    /// `principal`'s session with `handle` in `run`: the binding to (subject, actor, run), since
    /// the principal's id names both subject and actor.
    pub(crate) fn get(&self, principal: &Principal, run: &str, handle: &str) -> Option<Arc<Agent>> {
        self.inner()
            .sessions
            .iter()
            .find(|a| a.handle == handle && a.bound_to(principal.id(), run))
            .cloned()
    }

    /// Ends `principal`'s session with `handle` in `run`; false if it has none. With `after`, the
    /// closing call's number, its adapter is shut down once that call's reply is recorded.
    pub(crate) fn close(
        &self,
        principal: &Principal,
        run: &str,
        handle: &str,
        after: Option<u64>,
    ) -> bool {
        let agent = {
            let mut inner = self.inner();
            let Some(i) = inner
                .sessions
                .iter()
                .position(|a| a.handle == handle && a.bound_to(principal.id(), run))
            else {
                return false;
            };
            inner.sessions.remove(i)
        };
        agent.closed_by.store(after.unwrap_or(0), Ordering::SeqCst);
        let _ = agent.tx.try_send(Cmd::Close { after });
        true
    }

    /// Takes every session of the principal whose id is `owner`, in every run, out of the
    /// registry, so no call finds them: a kill's, and [`Agents::close_all`]'s.
    pub(crate) fn take_all(&self, owner: &str) -> Vec<Arc<Agent>> {
        self.take_where(|a| a.principal == owner)
    }

    /// Takes every session `which` accepts out of the registry.
    fn take_where(&self, which: impl Fn(&Agent) -> bool) -> Vec<Arc<Agent>> {
        let mut inner = self.inner();
        let (taken, kept) = std::mem::take(&mut inner.sessions)
            .into_iter()
            .partition(|a| which(a));
        inner.sessions = kept;
        taken
    }

    /// Closes sessions already taken out of the registry: how many.
    pub(crate) fn close_taken(closing: &[Arc<Agent>]) -> usize {
        for agent in closing {
            agent.closed_by.store(0, Ordering::SeqCst);
            let _ = agent.tx.try_send(Cmd::Close { after: None });
        }
        closing.len()
    }

    /// Takes every open session of user `user`'s hosted MCP clients and connector tokens (their
    /// principals are `mc-…/for:USER` and `ct-…/for:USER`) out of the registry, so no call finds
    /// them: an admin turned the user off or removed them, and their jobs stop with them.
    pub(crate) fn take_all_for_user(&self, user: &str) -> Vec<Arc<Agent>> {
        self.take_where(|a| {
            salsa_ipc::keys::split_composite(&a.principal).is_some_and(|(actor, u)| {
                u == user && (actor.starts_with("mc-") || actor.starts_with("ct-"))
            })
        })
    }

    /// The number of open sessions of the principal whose id is `owner`, in every run.
    pub(crate) fn count(&self, owner: &str) -> usize {
        self.inner()
            .sessions
            .iter()
            .filter(|a| a.principal == owner)
            .count()
    }

    /// The running and queued jobs of the open sessions of the principal whose id is `owner`,
    /// in every run, as their adapters report them.
    pub(crate) fn running(&self, owner: &str) -> u32 {
        self.inner()
            .sessions
            .iter()
            .filter(|a| a.principal == owner)
            .map(|a| a.running.load(Ordering::SeqCst))
            .sum()
    }

    /// Whether an open by the principal whose id is `owner` in `run` with `open_key` would reuse
    /// a session, open or opening, rather than open a new one: then no budget applies.
    pub(crate) fn would_reuse(&self, owner: &str, run: &str, open_key: Option<&str>) -> bool {
        let Some(key) = open_key else {
            return false;
        };
        let inner = self.inner();
        inner.reusable(owner, run, key).is_some()
            || inner
                .opening
                .contains_key(&(owner.to_owned(), run.to_owned(), key.to_owned()))
    }

    /// The open session an open by `owner` in `run` with `open_key` would reuse, if there is one.
    pub(crate) fn reusable(
        &self,
        owner: &str,
        run: &str,
        open_key: Option<&str>,
    ) -> Option<Arc<Agent>> {
        self.inner().reusable(owner, run, open_key?).cloned()
    }

    /// Whether a session of `run` with `open_key`, anyone's, is open or opening here: an open with
    /// the key is this node's, not carried.
    pub(crate) fn has_key(&self, run: &str, open_key: &str) -> bool {
        let inner = self.inner();
        inner
            .sessions
            .iter()
            .any(|a| a.run == run && a.open_key.as_deref() == Some(open_key))
            || inner
                .opening
                .keys()
                .any(|(_, r, k)| r == run && k == open_key)
    }

    /// Every open session, oldest first.
    pub(crate) fn all(&self) -> Vec<Arc<Agent>> {
        self.inner().sessions.clone()
    }

    /// The open session with `handle`, whoever owns it: for the page's check of who may watch it.
    pub(crate) fn by_handle(&self, handle: &str) -> Option<Arc<Agent>> {
        self.inner()
            .sessions
            .iter()
            .find(|a| a.handle == handle)
            .cloned()
    }

    /// Ends every session of the principal whose id is `owner`, in every run (a revoked grant's
    /// client principal, or a revoked connector token's): how many.
    pub(crate) fn close_all(&self, owner: &str) -> usize {
        Self::close_taken(&self.take_all(owner))
    }

    /// Ends every session the principal `owner` has on the target `name` (its sandbox target
    /// went), each `session.closed` with `reason`: how many. Only its owner
    /// opens a sandbox target; another principal's session on that name was on an earlier
    /// registration an admin removed, and goes on.
    pub(crate) fn end_on_target(&self, name: &str, owner: &str, reason: &'static str) -> usize {
        let ending: Vec<Arc<Agent>> = {
            let mut inner = self.inner();
            let (ending, kept) = std::mem::take(&mut inner.sessions)
                .into_iter()
                .partition(|a| a.target == name && a.principal == owner);
            inner.sessions = kept;
            ending
        };
        for agent in &ending {
            agent.closed_by.store(0, Ordering::SeqCst);
            let _ = agent.tx.try_send(Cmd::End { reason });
        }
        ending.len()
    }

    /// Ends the running session whose adapter has the session id `id`, its `session.closed` with
    /// `reason` (an admin's end from the live sessions): the session, if one had it.
    pub(crate) fn end_session(&self, id: &str, reason: &'static str) -> Option<Arc<Agent>> {
        let agent = {
            let mut inner = self.inner();
            let i = inner
                .sessions
                .iter()
                .position(|a| a.session_id() == id && !a.suspended())?;
            inner.sessions.remove(i)
        };
        agent.closed_by.store(0, Ordering::SeqCst);
        let _ = agent.tx.try_send(Cmd::End { reason });
        Some(agent)
    }

    /// Ends the open sessions with these handles, suspended or not, each `session.closed` with its
    /// reason: `access_revoked` (their principal may no longer use their target) or
    /// `target_removed` ([`crate::access`]). A later call on one says so ([`Agents::gone`]).
    pub(crate) fn end_revoked(&self, handles: &[(String, salsa_proto::control::CloseReason)]) {
        let reason_of = |handle: &str| {
            handles
                .iter()
                .find(|(h, _)| h == handle)
                .map(|(_, reason)| *reason)
        };
        let ending = self.take_where(|a| reason_of(&a.handle).is_some());
        {
            let mut revoked = self.revoked.lock().unwrap_or_else(|e| e.into_inner());
            for agent in &ending {
                if revoked.len() == REVOKED_KEPT {
                    revoked.pop_front();
                }
                revoked.push_back((agent.principal.clone(), agent.handle.clone()));
            }
        }
        for agent in &ending {
            if let Some(reason) = reason_of(&agent.handle) {
                Self::end_taken(std::slice::from_ref(agent), reason.as_str());
            }
        }
    }

    /// The refusal of `principal`'s call on `handle`, which none of its open sessions has:
    /// `session_expired`, which says that its access was revoked when the access sweep ended its
    /// session (another principal's call isn't told).
    pub(crate) fn gone(&self, principal: &Principal, handle: &str) -> ApiError {
        let revoked = self
            .revoked
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|(owner, h)| owner == principal.id() && h == handle);
        if !revoked {
            return expired(handle);
        }
        ApiError::new(
            Code::SessionExpired,
            format!(
                "session {handle} was ended because its access was revoked: an admin took away the \
                 role that let you use its target, or removed the target"
            ),
        )
    }

    /// Ends every open session, each `session.closed` with `reason` (the outage model: the store
    /// is lost): how many.
    pub(crate) fn end_all(&self, reason: &'static str) -> usize {
        Self::end_taken(&self.take_where(|_| true), reason)
    }

    /// Ends sessions already taken out of the registry, each `session.closed` with `reason`: how
    /// many.
    fn end_taken(ending: &[Arc<Agent>], reason: &'static str) -> usize {
        for agent in ending {
            agent.closed_by.store(0, Ordering::SeqCst);
            let _ = agent.tx.try_send(Cmd::End { reason });
        }
        ending.len()
    }

    fn remove(&self, handle: &str) {
        let mut gone = None;
        self.inner().sessions.retain(|a| {
            if a.handle == handle {
                gone = Some(a.principal.clone());
            }
            a.handle != handle
        });
        if let Some(person) = gone.as_deref().and_then(crate::changes::person_of) {
            self.changes.changed(person);
        }
        if let Some(db) = self.db.clone() {
            let handle = handle.to_owned();
            tokio::spawn(async move {
                if let Err(e) = db.run(move |s| s.unplace_agent(&handle)).await {
                    tracing::warn!("an agent session's place in the store: {e:#}");
                }
            });
        }
    }

    /// Places a new session in the store, by its handle, before its open answers, so that a call
    /// on it that reaches another node is carried here. A store that fails
    /// leaves it unplaced: this node still answers for it.
    ///
    /// Its card goes with it, for the list of the person its agent acts for:
    /// then [`Agents::follow`] keeps it as it changes.
    async fn place(&self, agent: &Agent) {
        let Some(db) = self.db.clone() else {
            return;
        };
        if let Err(e) = db.run(Self::placing(agent)).await {
            tracing::warn!(handle = %agent.handle, "placing an agent session in the store: {e:#}");
        }
    }

    /// [`Agents::place`], now, on this thread, and [`Agents::follow`]: what a test's session
    /// that opened no adapter has, as an open session would.
    #[cfg(test)]
    fn place_for_test(&self, agent: &Arc<Agent>) {
        if let Some(db) = &self.db
            && let Err(e) = db.block(Self::placing(agent))
        {
            tracing::warn!(handle = %agent.handle, "placing an agent session in the store: {e:#}");
        }
        self.follow(agent);
    }

    /// What [`Agents::place`] writes of `agent`: its place, and its card.
    fn placing(
        agent: &Agent,
    ) -> impl FnOnce(&mut salsa_control::Store) -> anyhow::Result<()> + Send + 'static {
        let card = crate::changes::person_of(&agent.principal).map(|person| {
            (
                person.to_owned(),
                crate::agents_api::card(agent).to_string(),
            )
        });
        let place = salsa_control::nodes::AgentPlace {
            handle: agent.handle.clone(),
            principal: agent.principal.clone(),
            run: agent.run.clone(),
            open_key: agent.open_key.clone(),
            target: agent.target.clone(),
            idle_ttl_ms: agent.idle_ttl.as_millis() as u64,
            created: agent.created,
        };
        move |s| {
            s.place_agent(&place)?;
            if let Some((person, card)) = card {
                s.card_agent(&place.handle, &person, &card)?;
            }
            Ok(())
        }
    }

    /// A new session is in the registry: its person's Inbox reads it, and its card in the store
    /// is kept as it changes, until it ends: its lease (a take-over, a hand
    /// back, a pause, its request for a person), its tty jobs, and its suspend and resume. Its
    /// place goes when it ends ([`Agents::remove`]), and its card with it.
    fn follow(&self, agent: &Arc<Agent>) {
        let Some(person) = crate::changes::person_of(&agent.principal).map(str::to_owned) else {
            return;
        };
        self.changes.changed(&person);
        let Some(db) = self.db.clone() else {
            return;
        };
        let weak = Arc::downgrade(agent);
        let handle = agent.handle.clone();
        let mut lease = agent.lease.subscribe();
        let mut ends = agent.tty_ends();
        let life = agent.life.clone();
        let changes = self.changes.clone();
        let shutdown = self.shutdown.clone();
        let mut written = crate::agents_api::card(agent);
        life.carded.send_replace(Some(written.clone()));
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    changed = lease.changed() => if changed.is_err() { return },
                    changed = ends.changed() => if changed.is_err() { return },
                    () = life.changed.notified() => {}
                    () = shutdown.cancelled() => return,
                }
                let card = {
                    let Some(agent) = weak.upgrade() else { return };
                    if agent.ended() {
                        return;
                    }
                    crate::agents_api::card(&agent)
                };
                if card == written {
                    continue;
                }
                let (handle, who, text) = (handle.clone(), person.clone(), card.to_string());
                if let Err(e) = db.run(move |s| s.card_agent(&handle, &who, &text)).await {
                    tracing::warn!("an agent session's card in the store: {e:#}");
                }
                written = card;
                life.carded.send_replace(Some(written.clone()));
                changes.changed(&person);
            }
        });
    }

    /// Opens a session on `target` for `principal` in `run`, or returns its open one in the run
    /// with `open_key`: the session, and whether it is new. `place` is the open's place in the
    /// sessions budget, held until a new session is in the registry or has failed.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn open(
        self: &Arc<Self>,
        principal: &Principal,
        run: &str,
        target: &Target,
        open_key: Option<String>,
        idle_ttl: Duration,
        profile: Option<(u16, u16)>,
        place: Option<Place>,
    ) -> Result<(Arc<Agent>, bool), ApiError> {
        refuse_prompt_target(target)?;
        let owner = principal.id().to_owned();
        let run = run.to_owned();
        let Some(key) = open_key else {
            return self
                .spawn_open(principal, run, target, None, idle_ttl, profile, place)
                .await
                .map(|a| (a, true));
        };
        let opening_key = (owner.clone(), run.clone(), key.clone());
        let conflict = |other: &str| {
            ApiError::new(
                Code::PreconditionFailed,
                format!("open_key {key:?} belongs to a session on target {other:?}"),
            )
        };
        let publish = loop {
            let reused = self.inner().reusable(&owner, &run, &key).cloned();
            if let Some(agent) = reused {
                if agent.target != target.name {
                    return Err(conflict(&agent.target));
                }
                // A person's take-over refuses its reuse.
                agent.lease.admit(false)?;
                // A suspended session resumes.
                drop(agent.live().await?);
                agent.touch();
                return Ok((agent, false));
            }
            let mut wait = {
                let mut inner = self.inner();
                if inner.reusable(&owner, &run, &key).is_some() {
                    // It opened meanwhile: reuse it.
                    continue;
                }
                // An open whose task ended without publishing (it panicked) is no longer one.
                match inner
                    .opening
                    .get(&opening_key)
                    .filter(|(_, opening)| opening.has_changed().is_ok())
                {
                    Some((other, _)) if *other != target.name => return Err(conflict(other)),
                    Some((_, opening)) => opening.clone(),
                    None => {
                        let (tx, rx) = watch::channel(None);
                        inner
                            .opening
                            .insert(opening_key.clone(), (target.name.clone(), rx));
                        break tx;
                    }
                }
            };
            // Another request is opening a session with this key: share its result.
            if let Ok(result) = wait.wait_for(Option::is_some).await {
                let result = result.clone().expect("waited for Some");
                return result.map(|agent| {
                    agent.touch();
                    (agent, false)
                });
            }
            // Its open ended without a result; try again.
        };
        self.spawn_open(
            principal,
            run,
            target,
            Some((key, publish)),
            idle_ttl,
            profile,
            place,
        )
        .await
        .map(|a| (a, true))
    }

    /// Opens a new session in a task of its own, so a client that goes away doesn't abandon it.
    /// The task holds the open's `place` until the open ends, and with an `open_key`, publishes
    /// the result to the opens that share it, then forgets the open in progress.
    #[allow(clippy::too_many_arguments)]
    async fn spawn_open(
        self: &Arc<Self>,
        opener: &Principal,
        run: String,
        target: &Target,
        open_key: Option<(String, watch::Sender<Opened>)>,
        idle_ttl: Duration,
        profile: Option<(u16, u16)>,
        place: Option<Place>,
    ) -> Result<Arc<Agent>, ApiError> {
        let this = self.clone();
        let target = target.clone();
        let opener = opener.clone();
        let owner = opener.id().to_owned();
        // An open another node placed here takes the place held for it, in its
        // task too.
        let held = crate::placement::held_now();
        detached(
            "opening",
            crate::placement::with_held(held, async move {
                let key = open_key.as_ref().map(|(key, _)| key.clone());
                let opening = this.clone();
                let result = if target.kind == crate::config::TargetKind::Ssh {
                    opening
                        .open_new(opener, run.clone(), target, key, idle_ttl)
                        .await
                } else {
                    let profile = profile.unwrap_or(crate::desktop::DEFAULT_PROFILE);
                    opening
                        .open_desktop(opener, run.clone(), target, key, idle_ttl, profile)
                        .await
                };
                if let Some((key, publish)) = open_key {
                    this.inner().opening.remove(&(owner, run, key));
                    publish.send_replace(Some(result.clone()));
                }
                drop(place);
                result
            }),
        )
        .await
    }

    async fn open_new(
        self: Arc<Self>,
        opener: Principal,
        run: String,
        target: Target,
        open_key: Option<String>,
        idle_ttl: Duration,
    ) -> Result<Arc<Agent>, ApiError> {
        let owner = opener.id().to_owned();
        let session = self.connect_ssh(&owner, &target).await?;
        let (agent, task) = self.begin(Begun {
            handle: crate::random_id::<12>("sh-"),
            opener,
            run,
            target,
            open_key,
            idle_ttl,
            created: salsa_control::store::now(),
            session,
            tty_jobs: VecDeque::new(),
            running: 0,
            queued: 0,
            epoch: 0,
        });
        tracing::info!(
            handle = %agent.handle,
            target = %agent.target,
            session = %task.session.id,
            principal = %agent.principal,
            run = %agent.run,
            "agent session open"
        );
        self.audit.opened(
            &task.session.id,
            &agent.principal,
            "agent",
            &task.target.name,
            &task.target.ssh.user,
            Some(&agent.handle),
            None,
        );
        self.place(&agent).await;
        self.run_task(&agent, task);
        self.unless_killed(agent)
    }

    /// An ssh session and its task, made of an open's connection or an adoption's ([`kept`]).
    fn begin(self: &Arc<Self>, begun: Begun) -> (Arc<Agent>, Task) {
        let Begun {
            handle,
            opener,
            run,
            target,
            open_key,
            idle_ttl,
            created,
            session,
            tty_jobs,
            running,
            queued,
            epoch,
        } = begun;
        let (tx, rx) = mpsc::channel(QUEUE);
        let (records, records_rx) = mpsc::unbounded_channel();
        let (kill, kill_rx) = oneshot::channel();
        let (mcp, lease) = self.lease(&handle, &session.id, &records);
        let agent = Arc::new(Agent {
            handle,
            principal: opener.id().to_owned(),
            opener: std::sync::OnceLock::from(opener.clone()),
            run,
            session_id: Mutex::new(session.id.clone()),
            target: target.name.clone(),
            open_key,
            idle_ttl,
            mcp,
            tx,
            records,
            calls: Mutex::new(0),
            closed_by: Arc::default(),
            kill: Mutex::new(Some(kill)),
            running: Arc::new(AtomicU32::new(running)),
            desk: Mutex::new(None),
            lease: lease.clone(),
            kind: target.kind.as_str(),
            created,
            tty_jobs: Mutex::new(tty_jobs),
            plain_jobs: Mutex::default(),
            tty_ends: tokio::sync::watch::Sender::new(0),
            watches: Mutex::default(),
            images: Mutex::default(),
            life: Arc::default(),
            spans: self.spans.clone(),
        });
        agent.lease.set_agent(&agent);
        let task = Task {
            agents: self.clone(),
            agent: Arc::downgrade(&agent),
            opener,
            target,
            handle: agent.handle.clone(),
            idle_ttl,
            session,
            rx,
            records: records_rx,
            closed_by: agent.closed_by.clone(),
            running: agent.running.clone(),
            close_replied: false,
            pending: HashMap::new(),
            places: VecDeque::new(),
            queries: HashMap::new(),
            next_id: kept::first_id(epoch),
            epoch,
            kept: None,
            queued,
            kill: Some(kill_rx),
            lease,
            life: agent.life.clone(),
        };
        (agent, task)
    }

    /// Puts a new ssh session in the registry, and runs its task.
    fn run_task(&self, agent: &Arc<Agent>, task: Task) {
        self.inner().sessions.push(agent.clone());
        self.follow(agent);
        let span = tracing::info_span!("agent", handle = %agent.handle);
        tokio::spawn(task.run().instrument(span));
    }

    /// An ssh session's connection to `target` for the principal `owner`: its adapter, once it
    /// said `Opened`. An open's, and each resume's: the vault's secrets
    /// and the header values are read again, and the dialer checks and pins anew.
    pub(crate) async fn connect_ssh(
        &self,
        owner: &str,
        target: &Target,
    ) -> Result<Session, ApiError> {
        // Every secret bound to the target, for masking, and its password. The session has them as
        // they are now until it ends, and its recording is masked by them: what another node bound
        // a moment ago is read from the store first.
        self.keys.caught_up().await;
        let (secrets, password) = crate::keys::session_secrets(&self.keys, target)
            .await
            .map_err(|why| match why {
                NoSecrets::NoPassword => ApiError::new(
                    Code::AuthFailed,
                    format!(
                        "target {:?}'s password_ref names no vault secret bound to it",
                        target.name
                    ),
                ),
                NoSecrets::Unreadable => ApiError::new(
                    Code::Internal,
                    format!("the vault can't be read for target {:?}", target.name),
                ),
            })?;
        if let Some(why) = crate::keys::unmaskable(&target.name, &secrets) {
            return Err(ApiError::new(Code::AuthFailed, why));
        }
        let websocket = self.keys.websocket(target).await.map_err(header_refused)?;
        let plan = CertPlan {
            keys: self.keys.clone(),
            target: target.name.clone(),
            target_owner: target.owner().to_owned(),
            user: target.ssh.user.clone(),
            kind: CertKind::Agent,
            principal: owner.to_owned(),
            ttl_s: self.config.cert_ttl_s,
        };
        let mut session = Session::spawn(
            &self.supervisor,
            plan,
            ToAdapter::OpenExec {
                target: target.ssh.clone(),
                job_ttl_s: self.config.jobs.ttl_s,
                max_sessions: target.max_sessions,
                sudo_path: target.sudo_path.clone(),
                secrets,
                password,
                recording: None,
                websocket,
            },
            // Every agent session is recorded.
            Some(self.recording_plan()),
        )
        .await
        .map_err(|e| {
            tracing::error!(target = %target.name, error = %e, "couldn't start an adapter");
            ApiError::new(
                Code::Internal,
                format!("starting the session's adapter: {e}"),
            )
        })?;
        let failure = loop {
            match session.event().await {
                Event::Message(FromAdapter::Opened) => break None,
                Event::Message(FromAdapter::Failed { code, message }) => {
                    break Some(open_error(code, message));
                }
                // An agent session has no display processes.
                Event::Message(_)
                | Event::Frame(_)
                | Event::Encode(_)
                | Event::FrameWritten { .. }
                | Event::DisplayFailed { .. } => {}
                Event::Broken(reason) => {
                    tracing::error!(%reason, "the adapter's IPC broke; killing it");
                    session.kill();
                    break Some(ApiError::new(
                        Code::Internal,
                        "the session's adapter failed",
                    ));
                }
                Event::Exited(status) => {
                    tracing::warn!(?status, "the adapter exited before the session opened");
                    return Err(ApiError::new(
                        Code::Internal,
                        "the session's adapter exited",
                    ));
                }
            }
        };
        if let Some(error) = failure {
            // A failed open leaves no adapter: it stops, and the session's monitor kills it if it
            // hasn't exited within KILL_AFTER. The answer doesn't wait for its exit, which ends its
            // recording and can take seconds when the disk is busy: a denial is known now
            // (within 1 s), and as a desktop's failed open, it is no longer an open in progress
            // in the sessions budget.
            tracing::info!(target = %target.name, code = error.code.as_str(), "{}", error.message);
            session.stop();
            return Err(error);
        }
        Ok(session)
    }

    /// An agent killed while its session opened: the session is closed as soon as it opens,
    /// after the registry has it, so the kill's own sweep or this one takes it.
    fn unless_killed(&self, agent: Arc<Agent>) -> Result<Arc<Agent>, ApiError> {
        if let Some(refused) = self.kills.refusal(&agent.principal) {
            let mut inner = self.inner();
            let registered = inner.sessions.len();
            inner.sessions.retain(|a| !Arc::ptr_eq(a, &agent));
            let ours = inner.sessions.len() < registered;
            drop(inner);
            if ours {
                let (killing, error) = (agent.clone(), refused.clone());
                tokio::spawn(async move {
                    let deadline =
                        Instant::now() + Duration::from_secs(crate::kills::KILL_TARGET_TIMEOUT_S);
                    killing
                        .end_stopping(Vec::new(), error, deadline, "killed")
                        .await;
                });
            }
            return Err(refused);
        }
        Ok(agent)
    }

    /// Opens a desktop session on a vnc or rdp target: its hub, with the
    /// adapter in agent mode and its display processes; then waits for `Opened`, and for the
    /// first picture composed and quiet within 10 s of it.
    async fn open_desktop(
        self: Arc<Self>,
        opener: Principal,
        run: String,
        target: Target,
        open_key: Option<String>,
        idle_ttl: Duration,
        profile: (u16, u16),
    ) -> Result<Arc<Agent>, ApiError> {
        let owner = opener.id().to_owned();
        let handle = crate::random_id::<12>("sh-");
        let (records, records_rx) = mpsc::unbounded_channel();
        let conn = self
            .connect_desktop(&owner, &target, &handle, profile, &records)
            .await?;
        let DeskConn {
            session_id,
            desk,
            events,
            account,
        } = conn;
        let (tx, rx) = mpsc::channel(QUEUE);
        let (kill, kill_rx) = oneshot::channel();
        let (mcp, lease) = self.lease(&handle, &session_id, &records);
        self.watch_desk(&lease, &desk, true).await;
        let agent = Arc::new(Agent {
            handle,
            principal: owner,
            opener: std::sync::OnceLock::from(opener.clone()),
            run,
            session_id: Mutex::new(session_id.clone()),
            target: target.name.clone(),
            open_key,
            idle_ttl,
            mcp,
            tx,
            records,
            calls: Mutex::new(0),
            closed_by: Arc::default(),
            kill: Mutex::new(Some(kill)),
            running: Arc::default(),
            desk: Mutex::new(Some(desk.clone())),
            lease: lease.clone(),
            kind: target.kind.as_str(),
            created: salsa_control::store::now(),
            tty_jobs: Mutex::default(),
            plain_jobs: Mutex::default(),
            tty_ends: tokio::sync::watch::Sender::new(0),
            watches: Mutex::default(),
            images: Mutex::default(),
            life: Arc::default(),
            spans: self.spans.clone(),
        });
        tracing::info!(
            handle = %agent.handle,
            target = %agent.target,
            session = %session_id,
            principal = %agent.principal,
            run = %agent.run,
            "agent desktop session open"
        );
        // Its window's reader over SSH, if [x_displays] names one, starts now: the first act
        // doesn't wait for its handshake.
        self.readers.warm(&self, &agent);
        self.audit.opened(
            &session_id,
            &agent.principal,
            "agent",
            &target.name,
            // An rdp session's account; a vnc session has none.
            &account,
            Some(&agent.handle),
            None,
        );
        self.place(&agent).await;
        self.inner().sessions.push(agent.clone());
        self.follow(&agent);
        let span = tracing::info_span!("agent", handle = %agent.handle);
        let task = DeskTask {
            agents: self.clone(),
            agent: Arc::downgrade(&agent),
            opener,
            target,
            profile,
            handle: agent.handle.clone(),
            session_id,
            idle_ttl,
            desk,
            events,
            rx,
            records: records_rx,
            closed_by: agent.closed_by.clone(),
            close_replied: false,
            kill: Some(kill_rx),
            lease,
            life: agent.life.clone(),
        };
        tokio::spawn(task.run().instrument(span));
        self.unless_killed(agent)
    }

    /// A desktop's hub takes watchers under the session's lease, whose revoke reaches its desk:
    /// at the open (`fresh`), and at each resume. The edge's shutdown waits
    /// for its end, and before the agent acts, the target is cleared of a holder's text an earlier
    /// connection left.
    async fn watch_desk(
        &self,
        lease: &Arc<crate::lease::Lease>,
        desk: &Arc<crate::desktop::Desk>,
        fresh: bool,
    ) {
        lease.set_desk(desk.clone());
        let tracked = Some(self.tracker.token());
        desk.hub()
            .send(crate::hub::Cmd::Watched(
                lease.clone(),
                self.linger,
                tracked,
            ))
            .await;
        desk.hub().send(crate::hub::Cmd::Connected { fresh }).await;
        lease.add_hub(desk.hub().clone());
    }

    /// Whether an agent's session of `target` forces `Epoch`s (a lease holder's return to
    /// passthrough, a display restart), and how: where the target's stored readiness data says a
    /// re-advertise asked as Text, an agent's profile, resets in-channel, or doesn't (an ARC
    /// reconnect then) ([`crate::hub::rdp_profile`]).
    async fn rdp_epochs(&self, target: &Target) -> crate::epochs::RdpEpochs {
        let off = crate::epochs::RdpEpochs::Off;
        let Some(db) = self.db.clone() else {
            return off;
        };
        if target.kind != crate::config::TargetKind::Rdp {
            return off;
        }
        let (name, host, port) = (
            target.name.clone(),
            target.ssh.host.clone(),
            target.ssh.port,
        );
        let readiness = db
            .run(move |s| Ok(s.rdp_readiness(&name)?.filter(|r| r.is_for(&host, port))))
            .await;
        match readiness {
            Ok(readiness) => {
                let v = salsa_proto::control::Egress::V;
                crate::hub::rdp_profile(readiness.as_ref(), false, true, v, true, false, None).1
            }
            Err(e) => {
                tracing::warn!(target = %target.name, error = %format!("{e:#}"), "reading the target's readiness failed");
                off
            }
        }
    }

    /// The keyboard layout an agent's session of `target` connects with: the one its account's
    /// Windows session was last seen with, `None` (US) when Salsa saw none.
    async fn rdp_keyboard(&self, target: &Target) -> Option<salsa_ipc::layout::KeyboardLayout> {
        if target.kind != crate::config::TargetKind::Rdp {
            return None;
        }
        let name = target.name.clone();
        let kept = self.db.clone()?.run(move |s| s.rdp_keyboard(&name)).await;
        match kept {
            Ok(id) => salsa_ipc::layout::KeyboardLayout::from_id(&id?),
            Err(e) => {
                tracing::warn!(target = %target.name, error = %format!("{e:#}"), "reading the Windows session's layout failed");
                None
            }
        }
    }

    /// A desktop session's connection to `target` for the principal `owner`: its hub, its
    /// adapter and display processes, and a new [`crate::desktop::Desk`], once its first picture
    /// is composed and quiet. An open's, and each resume's: the vault and
    /// the header values are read again, the dialer checks and pins anew, and it takes a new
    /// place in the frame budget.
    async fn connect_desktop(
        &self,
        owner: &str,
        target: &Target,
        handle: &str,
        profile: (u16, u16),
        records: &mpsc::UnboundedSender<crate::calls::Rec>,
    ) -> Result<DeskConn, ApiError> {
        use crate::hub::AgentEvent;
        let mut password = crate::keys::terminal_password(&self.keys, target)
            .await
            .map_err(|code| match code {
                "auth_failed" => ApiError::new(
                    Code::AuthFailed,
                    format!(
                        "target {:?}'s password_ref names no vault secret bound to it",
                        target.name
                    ),
                ),
                _ => ApiError::new(
                    Code::Internal,
                    format!("the vault can't be read for target {:?}", target.name),
                ),
            })?;
        // An rdp session asks its server for the profile's size, the width even.
        // The target's clipboard policy: the agent sends and gets no text, but a person who
        // takes the session over does, under it (the hub's `clip_person`).
        let size = (profile.0 & !1, profile.1);
        let opening = crate::hub::desktop_opening(
            target,
            &mut password,
            size,
            target.clipboard,
            salsa_ipc::GfxProfile::Text,
            self.rdp_keyboard(target).await,
            // And with no scale.
            None,
            // An agent never opens a prompt target (`refuse_prompt_target`).
            0,
        )
        .map_err(|code| {
            ApiError::new(
                if code == "auth_failed" {
                    Code::AuthFailed
                } else {
                    Code::Internal
                },
                format!(
                    "target {:?} has no password or certificate pin",
                    target.name
                ),
            )
        })?;
        // A target over WebSocket: its header values, resolved now.
        let opening =
            opening.with_websocket(self.keys.websocket(target).await.map_err(header_refused)?);
        let rdp = target.kind == crate::config::TargetKind::Rdp;
        let epochs = self.rdp_epochs(target).await;
        // A place in the frame budget, after the policy's decision (the
        // caller's) and before the spawn.
        let place = match crate::placement::admit(&self.budget, owner) {
            Ok(place) => place,
            Err(refused) => {
                // On a node of several, it was this node's only because no other up had room.
                let words = match &self.db {
                    Some(db) => crate::placement::at_capacity(db, &refused).await,
                    None => refused.message(),
                };
                return Err(ApiError::limited(
                    format!("{words}; retry after {} s", crate::budget::RETRY_AFTER_S),
                    crate::api::Limited {
                        retry_after: crate::budget::RETRY_AFTER_S,
                        limit: "desktops",
                    },
                ));
            }
        };
        let spawned = crate::hub::open_agent(crate::hub::AgentSpawn {
            supervisor: self.supervisor.clone(),
            certs: CertPlan {
                keys: self.keys.clone(),
                target: target.name.clone(),
                target_owner: target.owner().to_owned(),
                // A desktop's recording has no SSH user.
                user: String::new(),
                kind: CertKind::Agent,
                principal: owner.to_owned(),
                ttl_s: self.config.cert_ttl_s,
            },
            opening,
            password,
            owner: owner.to_owned(),
            recording: self.recording_plan(),
            audit: self.audit.clone(),
            budget: Some(place),
            epochs,
        })
        .await;
        let (session_id, hub, mut link) = spawned.map_err(|e| {
            tracing::error!(target = %target.name, error = %e, "couldn't start an adapter");
            ApiError::new(
                Code::Internal,
                format!("starting the session's adapter: {e}"),
            )
        })?;
        let desk = Arc::new(crate::desktop::Desk::new(
            handle.to_owned(),
            rdp,
            profile,
            hub.clone(),
            link.composed.clone(),
            link.screen.clone(),
            self.config.recording.freeze_after_s,
            self.blanks_of(&target.name),
            records.clone(),
        ));
        let mut account = String::new();
        let opened = match link.events.recv().await {
            Some(AgentEvent::Opened { account: a }) => {
                account = a;
                desk.first_picture().await
            }
            Some(AgentEvent::OpenFailed(code, message)) => {
                Err(desktop_open_error(target.kind, code, message))
            }
            // Nothing is greyed before a screen was taken: its first word is on the open.
            Some(AgentEvent::Ended(_) | AgentEvent::Greyed(_)) | None => Err(ApiError::new(
                Code::Internal,
                "the session's adapter exited",
            )),
        };
        if let Err(error) = opened {
            tracing::info!(target = %target.name, code = error.code.as_str(), "{}", error.message);
            // Its hub stops its processes, and ends.
            hub.send(crate::hub::Cmd::Stop).await;
            return Err(error);
        }
        Ok(DeskConn {
            session_id,
            desk,
            events: link.events,
            account,
        })
    }

    /// What a suspended session resumes with: the session, unless it went;
    /// a refusal while its principal is killed; and its target read again from the inventory, as
    /// `opener` may use it now. [`Unresumed::Ends`] when the target is gone, isn't the session's
    /// kind any more, or `opener` may no longer use it. Without a store (the in-process tests),
    /// the target it opened.
    async fn resumable(
        &self,
        agent: &std::sync::Weak<Agent>,
        opener: &Principal,
        opened: &Target,
    ) -> Result<(Arc<Agent>, Target), Unresumed> {
        let Some(agent) = agent.upgrade() else {
            return Err(Unresumed::Ends);
        };
        if let Some(refused) = self.kills.refusal(&agent.principal) {
            return Err(Unresumed::Failed(refused));
        }
        let Some(db) = &self.db else {
            return Ok((agent, opened.clone()));
        };
        let (who, name) = (opener.clone(), opened.name.clone());
        let target = db
            .run(move |s| s.usable_target(&who, &name))
            .await
            .map_err(|e| {
                tracing::error!(error = %format!("{e:#}"), "reading the inventory failed");
                Unresumed::Failed(ApiError::new(
                    Code::Internal,
                    "reading the target inventory failed",
                ))
            })?;
        match target.filter(|t| t.kind == opened.kind) {
            Some(target) => Ok((agent, target)),
            None => Err(Unresumed::Ends),
        }
    }
}

/// A desktop session's connection: what a resume replaces.
struct DeskConn {
    session_id: String,
    desk: Arc<crate::desktop::Desk>,
    events: mpsc::UnboundedReceiver<crate::hub::AgentEvent>,
    /// An rdp session's account; a vnc session has none.
    account: String,
}

/// Stops an adapter and waits, a while, for it to exit.
async fn stop_and_wait(session: &mut Session) {
    session.stop();
    let _ = tokio::time::timeout(KILL_AFTER + Duration::from_secs(1), async {
        while !matches!(session.event().await, Event::Exited(_)) {}
    })
    .await;
}

/// The API error for a desktop adapter's open failure: an rdp target's
/// certificate is its pin's (a fixed message), and a session host's behind its broker the
/// adapter's message, which names the host; a vnc target's is its WebSocket server's,
/// whose message the adapter gives, pinned or not.
fn desktop_open_error(
    kind: crate::config::TargetKind,
    code: FailCode,
    message: String,
) -> ApiError {
    match code {
        // A session host's behind an RDS broker: the adapter's message names the host, whose
        // pin it is, not the target's.
        FailCode::CertificateMismatch
            if kind == crate::config::TargetKind::Rdp
                && salsa_ipc::redirect_why(code, &message).is_none() =>
        {
            ApiError::new(
                Code::HostKeyMismatch,
                "the rdp target's certificate doesn't match its pin",
            )
        }
        other => open_error(other, message),
    }
}

#[cfg(test)]
impl Agent {
    /// Sets its running and queued jobs, as its adapter's `Running` would.
    pub(crate) fn set_running_for_test(&self, count: u32) {
        self.running.store(count, Ordering::SeqCst);
    }
}

#[cfg(test)]
impl Agents {
    /// A session of the principal `owner` on `target` in the unnamed run, with no adapter, for
    /// in-process tests: the flag says whether a close reached it.
    pub(crate) fn insert_for_test(
        &self,
        owner: &str,
        target: &str,
    ) -> (Arc<Agent>, Arc<std::sync::atomic::AtomicBool>) {
        self.insert_for_test_in(owner, "", target)
    }

    /// [`Agents::insert_for_test`], in `run`.
    pub(crate) fn insert_for_test_in(
        &self,
        owner: &str,
        run: &str,
        target: &str,
    ) -> (Arc<Agent>, Arc<std::sync::atomic::AtomicBool>) {
        let (agent, mut rx) = self.insert_test_agent(owner, run, target);
        let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = closed.clone();
        tokio::spawn(async move {
            while let Some(cmd) = rx.recv().await {
                if let Cmd::Close { .. } = cmd {
                    flag.store(true, Ordering::SeqCst);
                }
            }
        });
        (agent, closed)
    }

    /// A session of `owner` on `target` in `run`, with no adapter: the receiver gets what is sent
    /// to it.
    fn insert_test_agent(
        &self,
        owner: &str,
        run: &str,
        target: &str,
    ) -> (Arc<Agent>, mpsc::Receiver<Cmd>) {
        self.insert_test_agent_with(
            owner,
            run,
            target,
            crate::random_id::<12>("sh-"),
            None,
            None,
        )
    }

    /// A desktop session of `owner` on `target` in `run`, whose hub the test plays
    /// ([`crate::desktop::testing`]): what its calls send, and how they are observed.
    pub(crate) fn insert_desk(
        &self,
        owner: &str,
        run: &str,
        target: &str,
        rdp: bool,
    ) -> (Arc<Agent>, crate::desktop::testing::Played) {
        let handle = crate::random_id::<12>("sh-");
        let played = crate::desktop::testing::played_as(&handle, rdp);
        let (agent, mut rx) = self.insert_test_agent_with(
            owner,
            run,
            target,
            handle,
            Some(played.desk.clone()),
            None,
        );
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        (agent, played)
    }

    /// A desktop session of `owner` on `target` whose hub is a real one, its adapter and display
    /// processes played ([`crate::hub::testing::agent_desktop`]), watched under its lease. The
    /// target's clipboard is off.
    pub(crate) fn insert_watched_desk(
        &self,
        owner: &str,
        target: &str,
    ) -> (Arc<Agent>, crate::hub::testing::PlayedHub) {
        let off = salsa_ipc::ClipboardPolicy::from_mode("off").expect("off is a mode");
        self.insert_watched_desk_with(owner, target, off)
    }

    /// [`Self::insert_watched_desk`], on a target whose clipboard policy is `clipboard`.
    pub(crate) fn insert_watched_desk_with(
        &self,
        owner: &str,
        target: &str,
        clipboard: salsa_ipc::ClipboardPolicy,
    ) -> (Arc<Agent>, crate::hub::testing::PlayedHub) {
        self.insert_watched_desk_floor(owner, target, clipboard, None)
    }

    /// [`Self::insert_watched_desk_with`], its hub an rdp desktop's with the ack floor
    /// when `floor` says whether its recording is paced.
    pub(crate) fn insert_watched_desk_floor(
        &self,
        owner: &str,
        target: &str,
        clipboard: salsa_ipc::ClipboardPolicy,
        floor: Option<bool>,
    ) -> (Arc<Agent>, crate::hub::testing::PlayedHub) {
        let (records, _) = mpsc::unbounded_channel();
        let handle = crate::random_id::<12>("sh-");
        let session_id = crate::random_id::<12>("s-");
        let (mcp, lease) = self.lease(&handle, &session_id, &records);
        let mut played = crate::hub::testing::agent_desktop(
            self.audit.clone(),
            lease.clone(),
            self.linger,
            clipboard,
            floor,
        );
        let link = played.agent.as_ref().expect("an agent's hub");
        let desk = Arc::new(crate::desktop::Desk::new(
            handle.clone(),
            false,
            crate::desktop::DEFAULT_PROFILE,
            played.hub.clone(),
            link.composed.clone(),
            link.screen.clone(),
            30,
            self.blanks_of(target),
            records.clone(),
        ));
        // Opened and settled already: its open holds full rate no longer.
        desk.open_settled();
        lease.set_desk(desk.clone());
        lease.add_hub(played.hub.clone());
        let (tx, mut rx) = mpsc::channel(QUEUE);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        let agent = Arc::new(Agent {
            handle,
            principal: owner.to_owned(),
            opener: std::sync::OnceLock::new(),
            run: String::new(),
            session_id: Mutex::new(session_id),
            target: target.to_owned(),
            open_key: None,
            idle_ttl: Duration::from_secs(600),
            mcp,
            tx,
            records,
            calls: Mutex::new(0),
            closed_by: Arc::default(),
            kill: Mutex::new(None),
            running: Arc::default(),
            desk: Mutex::new(Some(desk)),
            lease,
            kind: "vnc",
            created: salsa_control::store::now(),
            tty_jobs: Mutex::default(),
            plain_jobs: Mutex::default(),
            tty_ends: tokio::sync::watch::Sender::new(0),
            watches: Mutex::default(),
            images: Mutex::default(),
            life: Arc::default(),
            spans: self.spans.clone(),
        });
        self.inner().sessions.push(agent.clone());
        self.place_for_test(&agent);
        let _ = played.inputs();
        (agent, played)
    }

    /// [`Agents::insert_desk`], run by its own [`DeskTask`] with `idle_ttl`: its idle TTL, close
    /// and records are the task's, and its records reach the played hub.
    pub(crate) fn insert_desk_task(
        self: &Arc<Self>,
        owner: &str,
        target: &str,
        idle_ttl: Duration,
    ) -> (Arc<Agent>, crate::desktop::testing::Played) {
        let handle = crate::random_id::<12>("sh-");
        let (records, records_rx) = mpsc::unbounded_channel();
        let played = crate::desktop::testing::played_with(
            &handle,
            false,
            crate::desktop::Blanks::default(),
            records.clone(),
        );
        let (tx, rx) = mpsc::channel(QUEUE);
        let (kill, kill_rx) = oneshot::channel();
        let session_id = crate::random_id::<12>("s-");
        let (mcp, lease) = self.lease(&handle, &session_id, &records);
        lease.set_desk(played.desk.clone());
        let agent = Arc::new(Agent {
            handle: handle.clone(),
            principal: owner.to_owned(),
            opener: std::sync::OnceLock::new(),
            run: String::new(),
            session_id: Mutex::new(session_id.clone()),
            target: target.to_owned(),
            open_key: None,
            idle_ttl,
            mcp,
            tx,
            records,
            calls: Mutex::new(0),
            closed_by: Arc::default(),
            kill: Mutex::new(Some(kill)),
            running: Arc::default(),
            desk: Mutex::new(Some(played.desk.clone())),
            lease: lease.clone(),
            kind: "vnc",
            created: salsa_control::store::now(),
            tty_jobs: Mutex::default(),
            plain_jobs: Mutex::default(),
            tty_ends: tokio::sync::watch::Sender::new(0),
            watches: Mutex::default(),
            images: Mutex::default(),
            life: Arc::default(),
            spans: self.spans.clone(),
        });
        self.audit
            .opened(&session_id, owner, "agent", target, "", Some(&handle), None);
        self.inner().sessions.push(agent.clone());
        self.place_for_test(&agent);
        let (events_tx, events) = mpsc::unbounded_channel();
        // The hub's side lives as long as the session: it never ends the session.
        tokio::spawn(async move {
            events_tx.closed().await;
        });
        let task = DeskTask {
            agents: self.clone(),
            agent: Arc::downgrade(&agent),
            opener: Principal::Dev,
            target: Target::vnc(
                target.to_owned(),
                "127.0.0.1".into(),
                5900,
                None,
                Vec::new(),
            ),
            profile: crate::desktop::DEFAULT_PROFILE,
            handle,
            session_id,
            idle_ttl,
            desk: played.desk.clone(),
            events,
            rx,
            records: records_rx,
            closed_by: agent.closed_by.clone(),
            close_replied: false,
            kill: Some(kill_rx),
            lease,
            life: agent.life.clone(),
        };
        tokio::spawn(task.run());
        (agent, played)
    }

    pub(crate) fn insert_test_agent_with(
        &self,
        owner: &str,
        run: &str,
        target: &str,
        handle: String,
        desk: Option<Arc<crate::desktop::Desk>>,
        open_key: Option<&str>,
    ) -> (Arc<Agent>, mpsc::Receiver<Cmd>) {
        let (tx, rx) = mpsc::channel(QUEUE);
        let (records, _) = mpsc::unbounded_channel();
        let session_id = crate::random_id::<12>("s-");
        let (mcp, lease) = self.lease(&handle, &session_id, &records);
        if let Some(desk) = &desk {
            lease.set_desk(desk.clone());
        }
        let agent = Arc::new(Agent {
            handle,
            principal: owner.to_owned(),
            opener: std::sync::OnceLock::new(),
            run: run.to_owned(),
            session_id: Mutex::new(session_id),
            target: target.to_owned(),
            open_key: open_key.map(str::to_owned),
            idle_ttl: Duration::from_secs(600),
            mcp,
            tx,
            records,
            calls: Mutex::new(0),
            closed_by: Arc::default(),
            kill: Mutex::new(None),
            running: Arc::default(),
            kind: match &desk {
                Some(d) if d.rdp => "rdp",
                Some(_) => "vnc",
                None => "ssh",
            },
            desk: Mutex::new(desk),
            lease,
            created: salsa_control::store::now(),
            tty_jobs: Mutex::default(),
            plain_jobs: Mutex::default(),
            tty_ends: tokio::sync::watch::Sender::new(0),
            watches: Mutex::default(),
            images: Mutex::default(),
            life: Arc::default(),
            spans: self.spans.clone(),
        });
        agent.lease.set_agent(&agent);
        self.inner().sessions.push(agent.clone());
        self.place_for_test(&agent);
        (agent, rx)
    }

    /// A session of `owner` on `target` in `run` whose stand-in adapter answers every job and
    /// file request at once, and logs each one it gets (for tests: what reached it). A job
    /// exits 0 with `ran: CMD`; a write or a poll answers the job, exited, and logs what it
    /// withheld if anything; a size is 100 more each time.
    pub(crate) fn insert_fake(
        &self,
        owner: &str,
        run: &str,
        target: &str,
    ) -> (Arc<Agent>, Arc<Mutex<Vec<String>>>) {
        self.insert_fake_keyed(owner, run, target, None)
    }

    /// [`Agents::insert_fake`], with `open_key`.
    pub(crate) fn insert_fake_keyed(
        &self,
        owner: &str,
        run: &str,
        target: &str,
        open_key: Option<&str>,
    ) -> (Arc<Agent>, Arc<Mutex<Vec<String>>>) {
        use salsa_ipc::{FileContent, FileWritten, FsEncoding, FsRequest, FsResult, JobStatus};
        let (agent, mut rx) = self.insert_test_agent_with(
            owner,
            run,
            target,
            crate::random_id::<12>("sh-"),
            None,
            open_key,
        );
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        tokio::spawn(async move {
            let result = |job: String, head: String| JobResult {
                job,
                status: JobStatus::Exited,
                exit_code: Some(0),
                timed_out: false,
                offset: 0,
                next_offset: head.len() as u64,
                head,
                tail: String::new(),
                omitted: None,
                screen: None,
                withheld: Vec::new(),
            };
            let mut sizes = 0;
            while let Some(cmd) = rx.recv().await {
                let mut seen = seen.lock().unwrap_or_else(|e| e.into_inner());
                match cmd {
                    Cmd::Job { request, reply, .. } => {
                        let answer = match request {
                            JobRequest::Run { job, run } => {
                                seen.push(format!("run {}", run.cmd));
                                result(job, format!("ran: {}", run.cmd))
                            }
                            // What was withheld from it, as it was asked.
                            JobRequest::Write(write) if !write.withheld.is_empty() => {
                                seen.push(format!(
                                    "write {} withheld {:?}",
                                    write.job, write.withheld
                                ));
                                JobResult {
                                    withheld: write.withheld,
                                    ..result(write.job, String::new())
                                }
                            }
                            JobRequest::Write(write) => {
                                seen.push(format!("write {}", write.job));
                                result(write.job, String::new())
                            }
                            JobRequest::Resize { job, size } => {
                                seen.push(format!("resize {job} {}x{}", size.cols, size.rows));
                                result(job, String::new())
                            }
                            // Each size is 100 more than the last.
                            JobRequest::Size { job } => {
                                seen.push(format!("size {job}"));
                                sizes += 100;
                                JobResult {
                                    status: JobStatus::Running,
                                    exit_code: None,
                                    offset: sizes,
                                    next_offset: sizes,
                                    ..result(job, String::new())
                                }
                            }
                        };
                        let _ = reply.send(Ok(answer));
                    }
                    Cmd::Fs { request, reply } => {
                        let answer = match request {
                            FsRequest::Read(read) => {
                                seen.push(format!("read {}", read.path));
                                FsResult::Read(FileContent {
                                    size: 1,
                                    sha256: Some([0; 32]),
                                    offset: 0,
                                    next_offset: 1,
                                    encoding: FsEncoding::Utf8,
                                    data: b"x".to_vec(),
                                })
                            }
                            FsRequest::Write(write) => {
                                seen.push(format!("write {}", write.path));
                                FsResult::Written(FileWritten {
                                    size: 1,
                                    sha256: [0; 32],
                                    created: true,
                                    replacements: None,
                                })
                            }
                        };
                        let _ = reply.send(Ok(answer));
                    }
                    Cmd::Query { reply, .. } => {
                        let _ = reply.send(None);
                    }
                    Cmd::Resume { reply } => {
                        let _ = reply.send(Ok(()));
                    }
                    Cmd::Keep { reply } => {
                        let _ = reply.send(());
                    }
                    Cmd::Touch | Cmd::Close { .. } | Cmd::End { .. } => {}
                }
            }
        });
        (agent, log)
    }
}

/// The API error for a WebSocket target's header values that couldn't be resolved.
pub(crate) fn header_refused(refused: crate::keys::HeaderRefused) -> ApiError {
    let code = match refused.code {
        "auth_failed" => Code::AuthFailed,
        _ => Code::Internal,
    };
    ApiError::new(code, refused.message)
}

/// The API error for an adapter's open failure.
fn open_error(code: FailCode, message: String) -> ApiError {
    let code = match code {
        FailCode::TargetUnreachable | FailCode::TargetClosed | FailCode::SignedInElsewhere => {
            Code::TargetUnavailable
        }
        // Agent sessions never prompt, so they never time out at one.
        FailCode::AuthFailed | FailCode::AuthTimeout => Code::AuthFailed,
        // A WebSocket server's certificate, on every kind.
        FailCode::HostKeyMismatch | FailCode::CertificateMismatch => Code::HostKeyMismatch,
        // A recording can fail only after `Opened`; before it, it is the adapter's fault. A
        // desktop's unsupported server or broken protocol is internal, with the adapter's message.
        FailCode::Internal
        | FailCode::RecordingFailed
        | FailCode::TargetUnsupported
        | FailCode::TargetProtocol => Code::Internal,
        FailCode::TargetDenied => Code::TargetDenied,
    };
    ApiError::new(code, message)
}

/// The API error for an adapter's job error.
pub(crate) fn job_error(code: JobErrorCode, message: String) -> ApiError {
    let code = match code {
        JobErrorCode::NotFound => Code::NotFound,
        JobErrorCode::PreconditionFailed => Code::PreconditionFailed,
        JobErrorCode::OutOfBounds => Code::OutOfBounds,
        JobErrorCode::TargetUnavailable => Code::TargetUnavailable,
        JobErrorCode::Internal => Code::Internal,
        JobErrorCode::PermissionDenied => Code::PermissionDenied,
        JobErrorCode::RecordingBehind => Code::RecordingBehind,
        JobErrorCode::Exists => Code::Exists,
        JobErrorCode::Unsupported => Code::PreconditionFailed,
    };
    ApiError::new(code, message)
}

/// A request waiting for the adapter's answer.
enum Waiter {
    Job(oneshot::Sender<Result<JobResult, ApiError>>),
    Fs(oneshot::Sender<Result<FsResult, ApiError>>),
}

/// The error of a request in progress when its session's connection to the target closed:
/// what became of it is unknown.
fn lost_error() -> ApiError {
    ApiError::new(
        Code::TargetUnavailable,
        "the connection to the target closed during the request; the session's next call reconnects it",
    )
}

/// The request for a person that stands while an RDP session's account is signed in elsewhere: as
/// long as the session may stay suspended, since who took the desktop may be at work on it.
const SIGNED_IN_ELSEWHERE: &str = "Someone signed in to this computer with the account the agent \
     uses, which took the desktop from it: Windows gives an account one desktop at a time. When you \
     are done there, hand it back. Opening it here, or handing it back, signs the agent in again \
     and closes the other sign-in.";

/// How long a session may stay suspended: then it ends.
pub(crate) const SUSPENDED_FOR: Duration = Duration::from_secs(86_400);

/// Why a resume didn't connect a session.
enum Unresumed {
    /// It stays suspended, and the call fails with this; the next call tries again.
    Failed(ApiError),
    /// Its target went, or its principal may no longer use it: the session ends.
    Ends,
}

impl Life {
    /// Its task decides to suspend it: false, and it stays connected, while a call holds it.
    fn try_suspend(&self) -> bool {
        self.lost.store(false, Ordering::SeqCst);
        self.suspended.store(true, Ordering::SeqCst);
        if self.holds.load(Ordering::SeqCst) > 0 {
            self.suspended.store(false, Ordering::SeqCst);
            return false;
        }
        self.changed.notify_one();
        true
    }

    /// Its connection to the target closed: it
    /// suspends whatever holds it, since nothing is connected any more. A call that holds it
    /// already resumes it with its request, as one that finds it suspended does.
    fn lost(&self) {
        self.lost.store(true, Ordering::SeqCst);
        self.suspended.store(true, Ordering::SeqCst);
        self.changed.notify_one();
    }

    /// It resumed: the next MCP result says so.
    fn resumed(&self) {
        self.resumed.store(true, Ordering::SeqCst);
        self.suspended.store(false, Ordering::SeqCst);
        self.changed.notify_one();
    }
}

/// What an ssh session's [`Agent`] and [`Task`] are made of ([`Agents::begin`]): a new open's,
/// or what an edge that died kept of one ([`kept`]).
struct Begun {
    handle: String,
    opener: Principal,
    run: String,
    target: Target,
    open_key: Option<String>,
    idle_ttl: Duration,
    created: i64,
    session: Session,
    tty_jobs: VecDeque<TtyJob>,
    running: u32,
    queued: u32,
    epoch: u64,
}

/// The task that owns a session's adapter.
struct Task {
    agents: Arc<Agents>,
    /// Its session: weak, so the registry alone keeps it.
    agent: std::sync::Weak<Agent>,
    /// The principal that opened it: a resume checks its right to the target again.
    opener: Principal,
    /// Its target as it opened: what a resume reads again.
    target: Target,
    handle: String,
    idle_ttl: Duration,
    session: Session,
    rx: mpsc::Receiver<Cmd>,
    records: mpsc::UnboundedReceiver<crate::calls::Rec>,
    /// The agent's `closed_by`.
    closed_by: Arc<AtomicU64>,
    /// The agent's `running`.
    running: Arc<AtomicU32>,
    /// The closing call's reply is recorded.
    close_replied: bool,
    /// Requests sent to the adapter, by IPC id.
    pending: HashMap<u64, Waiter>,
    /// The places of the runs sent to the adapter that its `Running` count doesn't hold yet, by
    /// IPC id, in the order they were sent.
    places: VecDeque<(u64, Place)>,
    /// Dev queries sent to the adapter, by IPC id. They don't keep the session from idling out.
    queries: HashMap<u64, oneshot::Sender<Option<String>>>,
    next_id: u64,
    /// How many edges have run its adapter before this one: its IPC ids start at
    /// [`kept::first_id`] of it, past every id an edge before gave out ([`kept`]).
    epoch: u64,
    /// The record it last asked the supervisor to keep ([`kept`]).
    kept: Option<Vec<u8>>,
    /// The adapter's queued jobs: while there are any, the session doesn't idle out.
    queued: u32,
    /// Where its kill comes from, ahead of `rx`: `None` once taken or gone.
    kill: Option<oneshot::Receiver<KillReq>>,
    /// Its lease: the idle TTL runs only while the agent holds it.
    lease: Arc<crate::lease::Lease>,
    /// The agent's suspend and resume.
    life: Arc<Life>,
}

/// The session's kill, when it comes: never, once its sender is gone.
async fn next_kill(kill: &mut Option<oneshot::Receiver<KillReq>>) -> KillReq {
    if let Some(rx) = kill.as_mut()
        && let Ok(req) = rx.await
    {
        *kill = None;
        return req;
    }
    *kill = None;
    std::future::pending().await
}

impl Task {
    /// Sends the adapter a request, `message` with a new IPC id, and keeps `waiter` for its
    /// answer.
    async fn submit(&mut self, waiter: Waiter, message: impl FnOnce(u64) -> ToAdapter) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.pending.insert(id, waiter);
        self.session.send(message(id)).await;
        id
    }

    /// Forwards a record to the adapter, noting when it is the closing call's reply.
    async fn forward(&mut self, rec: crate::calls::Rec) {
        if rec
            .reply_of
            .is_some_and(|call| call == self.closed_by.load(Ordering::SeqCst))
        {
            self.close_replied = true;
        }
        self.session
            .send(ToAdapter::Record {
                kind: rec.kind,
                payload: rec.payload,
            })
            .await;
    }

    /// The kill: the requests queued and in flight answer `refused`, and
    /// none more reaches the adapter; the adapter stops the session's jobs; then the session ends
    /// (`Shutdown` follows when the task drops it).
    async fn killed(&mut self, req: KillReq) {
        let KillReq {
            jobs,
            refused,
            deadline,
            end,
            reply,
        } = req;
        // A run that ended keeps what its calls recorded so far; a kill waits for nothing.
        if end != "killed" {
            while let Ok(rec) = self.records.try_recv() {
                self.forward(rec).await;
            }
        }
        self.rx.close();
        while let Ok(cmd) = self.rx.try_recv() {
            refuse(cmd, &refused);
        }
        for (_, waiter) in self.pending.drain() {
            match waiter {
                Waiter::Job(tx) => {
                    let _ = tx.send(Err(refused.clone()));
                }
                Waiter::Fs(tx) => {
                    let _ = tx.send(Err(refused.clone()));
                }
            }
        }
        let id = self.next_id;
        self.next_id += 1;
        let session = &mut self.session;
        let result = tokio::time::timeout_at(deadline, async {
            session
                .send(ToAdapter::Kill {
                    id,
                    jobs,
                    grace_ms: crate::kills::KILL_GRACE_MS,
                })
                .await;
            crate::kills::killed_answer(session, id).await
        })
        .await
        .unwrap_or_else(|_| {
            Err(format!(
                "the target didn't answer within {} s",
                crate::kills::KILL_TARGET_TIMEOUT_S
            ))
        });
        tracing::info!(ok = result.is_ok(), end, "agent session killed");
        let _ = reply.send(Some(result));
    }

    /// A suspended session's kill: no reconnect, but its jobs on the target
    /// still stop, through a kill session, before the session ends and
    /// takes an ephemeral target with it.
    async fn killed_suspended(&mut self, mut req: KillReq) {
        let (jobs, deadline) = (std::mem::take(&mut req.jobs), req.deadline);
        let reply = killed_suspended(&mut self.rx, req, "agent session");
        let agents = &self.agents;
        let result = match (&agents.db, jobs.is_empty()) {
            (_, true) => Ok(crate::kills::Stopped::default()),
            (Some(db), false) => {
                let via = crate::kills::Via {
                    supervisor: &agents.supervisor,
                    keys: &agents.keys,
                    config: &agents.config,
                    db,
                };
                via.kill_session(self.opener.id(), &self.target.name, jobs, deadline)
                    .await
            }
            (None, false) => Err("the inventory can't be read".to_owned()),
        };
        let _ = reply.send(Some(result));
    }

    /// Suspends the session: the records queued reach its recording, its
    /// adapter stops, `session.closed` says `suspended`. It keeps its handle and the rest.
    async fn suspend(&mut self) {
        tracing::info!("agent session idle for {:?}; suspending it", self.idle_ttl);
        while let Ok(rec) = self.records.try_recv() {
            self.forward(rec).await;
        }
        self.stopped().await;
    }

    /// Suspends the session whose connection to its target closed,
    /// as [`Task::suspend`] does: a sandbox paused
    /// by its provider, say. Its requests still waiting answer `target_unavailable`, since what
    /// became of them is unknown; the records queued wait for its next recording, as a suspended
    /// session's do. The next call reconnects it.
    async fn lost(&mut self) {
        self.life.lost();
        let error = lost_error();
        for (_, waiter) in self.pending.drain() {
            match waiter {
                Waiter::Job(tx) => {
                    let _ = tx.send(Err(error.clone()));
                }
                Waiter::Fs(tx) => {
                    let _ = tx.send(Err(error.clone()));
                }
            }
        }
        self.stopped().await;
    }

    /// A suspend's end: its adapter stops, `session.closed` says `suspended`.
    async fn stopped(&mut self) {
        stop_and_wait(&mut self.session).await;
        // Its adapter is gone, and what the supervisor kept of it with it.
        self.kept = None;
        self.places.clear();
        self.queries.clear();
        self.queued = 0;
        // Its jobs went with it, and it says nothing of them now: none runs.
        self.running.store(0, Ordering::SeqCst);
        self.agents.audit.closed(&self.session.id, "suspended");
        // Its tty jobs' watch sessions, which no one watches, end with the connection.
        self.lease.end_watches().await;
    }

    /// Reconnects the suspended session: the target read again, a new
    /// adapter and session id, `session.opened` with the same handle, a new recording.
    async fn resume(&mut self) -> Result<(), Unresumed> {
        let (agent, target) = self
            .agents
            .resumable(&self.agent, &self.opener, &self.target)
            .await?;
        let session = self
            .agents
            .connect_ssh(&agent.principal, &target)
            .await
            .map_err(|e| {
                tracing::info!(handle = %self.handle, error = %e.message, "resume failed");
                Unresumed::Failed(e)
            })?;
        self.session = session;
        self.close_replied = false;
        *agent.session_id.lock().unwrap_or_else(|e| e.into_inner()) = self.session.id.clone();
        self.lease.set_session_id(&self.session.id);
        self.agents.audit.opened(
            &self.session.id,
            &agent.principal,
            "agent",
            &target.name,
            &target.ssh.user,
            Some(&agent.handle),
            None,
        );
        tracing::info!(handle = %self.handle, session = %self.session.id, "agent session resumed");
        self.target = target;
        self.life.resumed();
        // Its new adapter is kept as the one before was.
        self.keep();
        Ok(())
    }

    /// A request that reaches the connected session's adapter. A close or an end gives why the
    /// session ends.
    async fn command(
        &mut self,
        cmd: Option<Cmd>,
        idle: &mut Instant,
        closing: &mut Option<Instant>,
    ) -> Option<&'static str> {
        match cmd {
            Some(Cmd::Job {
                request,
                place,
                reply,
            }) => {
                let id = self
                    .submit(Waiter::Job(reply), |id| ToAdapter::Job { id, request })
                    .await;
                if let Some(place) = place {
                    self.places.push_back((id, place));
                }
            }
            Some(Cmd::Fs { request, reply }) => {
                self.submit(Waiter::Fs(reply), |id| ToAdapter::Fs { id, request })
                    .await;
            }
            Some(Cmd::Query { query, reply }) => {
                let id = self.next_id;
                self.next_id += 1;
                self.queries.insert(id, reply);
                self.session.send(ToAdapter::Query { id, query }).await;
            }
            Some(Cmd::Touch) => *idle = Instant::now() + self.idle_ttl,
            Some(Cmd::Resume { reply }) => {
                let _ = reply.send(Ok(()));
            }
            Some(Cmd::Keep { reply }) => {
                self.keep();
                self.session.synced(reply);
            }
            Some(Cmd::Close { after }) => {
                tracing::info!("agent session closed");
                // Its reply may be recorded already: records go first.
                if after.is_none() || self.close_replied {
                    return Some("closed");
                }
                *closing = Some(Instant::now() + CLOSE_RECORD_WAIT);
            }
            Some(Cmd::End { reason }) => {
                tracing::info!(reason, "agent session ended by the server");
                return Some(reason);
            }
            None => {
                tracing::info!("agent session closed");
                return Some("closed");
            }
        }
        None
    }

    /// A request to the suspended session: a job, a file request or a call's resume reconnects
    /// it first; a close, an end or the session's end end it. `Err` when it ends.
    async fn suspended_command(
        &mut self,
        cmd: Option<Cmd>,
        idle: &mut Instant,
        closing: &mut Option<Instant>,
    ) -> Result<bool, &'static str> {
        let handle = self.handle.clone();
        let resume = |e: &Unresumed| match e {
            Unresumed::Failed(e) => e.clone(),
            Unresumed::Ends => expired(&handle),
        };
        match cmd {
            Some(Cmd::Resume { reply }) => match self.resume().await {
                Ok(()) => {
                    let _ = reply.send(Ok(()));
                    Ok(true)
                }
                Err(e) => {
                    let _ = reply.send(Err(resume(&e)));
                    match e {
                        Unresumed::Ends => Err(ENDED_UNUSABLE),
                        Unresumed::Failed(_) => Ok(false),
                    }
                }
            },
            Some(cmd @ (Cmd::Job { .. } | Cmd::Fs { .. })) => match self.resume().await {
                Ok(()) => match self.command(Some(cmd), idle, closing).await {
                    Some(reason) => Err(reason),
                    None => Ok(true),
                },
                Err(e) => {
                    refuse(cmd, &resume(&e));
                    match e {
                        Unresumed::Ends => Err(ENDED_UNUSABLE),
                        Unresumed::Failed(_) => Ok(false),
                    }
                }
            },
            Some(Cmd::Query { reply, .. }) => {
                let _ = reply.send(None);
                Ok(false)
            }
            // A suspended session isn't kept.
            Some(Cmd::Touch | Cmd::Keep { .. }) => Ok(false),
            Some(Cmd::Close { .. }) | None => {
                tracing::info!("suspended agent session closed");
                Err("closed")
            }
            Some(Cmd::End { reason }) => {
                tracing::info!(reason, "suspended agent session ended by the server");
                Err(reason)
            }
        }
    }

    async fn run(mut self) {
        let shutdown = self.agents.shutdown.clone();
        let mut stopping = false;
        let mut idle = Instant::now() + self.idle_ttl;
        // Closed, waiting for the closing call's reply to be recorded: the latest it may end.
        let mut closing: Option<Instant> = None;
        // Suspended: since when.
        let mut suspended: Option<Instant> = None;
        let far = Instant::now() + Duration::from_secs(86_400 * 365);
        let mut records_open = true;
        let mut lease = self.lease.subscribe();
        // Kept for the next edge, should this one die ([`kept`]).
        self.keep();
        // Why it ended, for the audit log: `closed`, `failed`, `recording_failed`, `shutdown`,
        // `killed`, `suspended_day`, `target_unusable`, or its sandbox target's
        // `target_expired` or `target_removed`. (A suspend is audited `suspended` as it happens.)
        let end = loop {
            let connected = suspended.is_none();
            tokio::select! {
                biased;
                req = next_kill(&mut self.kill) => {
                    let end = req.end;
                    if connected {
                        self.killed(req).await;
                    } else {
                        self.killed_suspended(req).await;
                    }
                    break end;
                }
                // The idle TTL starts afresh when the agent holds the lease again. What is kept
                // for the next edge follows the lease.
                Ok(()) = lease.changed() => {
                    if lease.borrow_and_update().state == salsa_proto::control::LeaseState::Agent {
                        idle = Instant::now() + self.idle_ttl;
                    }
                    if connected {
                        self.keep();
                    }
                }
                event = self.session.event(), if connected => match event {
                    Event::Message(FromAdapter::Job { id, reply }) => {
                        // A run the adapter refused never raised its count.
                        self.places.retain(|(run, _)| *run != id);
                        if let Some(Waiter::Job(tx)) = self.pending.remove(&id) {
                            let _ = tx.send(reply.map_err(|e| job_error(e.code, e.message)));
                        }
                        idle = Instant::now() + self.idle_ttl;
                    }
                    Event::Message(FromAdapter::Fs { id, reply }) => {
                        if let Some(Waiter::Fs(tx)) = self.pending.remove(&id) {
                            let _ = tx.send(reply.map_err(|e| job_error(e.code, e.message)));
                        }
                        idle = Instant::now() + self.idle_ttl;
                    }
                    Event::Message(FromAdapter::Failed { code, message }) => {
                        // A lost connection suspends it, as its idle timer does, so that the
                        // next call reconnects it.
                        if code == FailCode::TargetClosed && !stopping {
                            tracing::info!(%message, "the agent session lost its connection; suspending it");
                            self.lost().await;
                            suspended = Some(Instant::now());
                            continue;
                        }
                        tracing::info!(code = code.as_str(), %message, "the agent session failed");
                        break if code == FailCode::RecordingFailed {
                            "recording_failed"
                        } else {
                            "failed"
                        };
                    }
                    Event::Message(FromAdapter::Reply { id, json }) => {
                        if let Some(reply) = self.queries.remove(&id) {
                            let _ = reply.send(Some(json));
                        }
                    }
                    Event::Message(FromAdapter::Running { count }) => {
                        // The adapter admits runs in the order they were sent, each raising its
                        // count before its answer, and answers a refused one before it reads the
                        // next: a rise is the oldest runs' jobs, whose places go once the count
                        // holds them.
                        let before = self.running.swap(count, Ordering::SeqCst);
                        let rise = count.saturating_sub(before) as usize;
                        self.places.drain(..rise.min(self.places.len()));
                        self.keep();
                    }
                    Event::Message(FromAdapter::JobEnded { job }) => {
                        if let Some(agent) = self.agent.upgrade() {
                            agent.job_ended(&job);
                        }
                    }
                    Event::Message(FromAdapter::Queued { count }) => {
                        // The idle timer restarts when the queue empties.
                        if count == 0 && self.queued > 0 {
                            idle = Instant::now() + self.idle_ttl;
                        }
                        self.queued = count;
                        self.keep();
                    }
                    // An agent session has no display processes.
                    Event::Message(_)
                    | Event::Frame(_)
                    | Event::Encode(_)
                    | Event::FrameWritten { .. }
                    | Event::DisplayFailed { .. } => {}
                    Event::Broken(reason) => {
                        tracing::error!(%reason, "the adapter's IPC broke; killing it");
                        self.session.kill();
                        break "failed";
                    }
                    Event::Exited(status) => {
                        if stopping {
                            break "shutdown";
                        }
                        tracing::info!(?status, "the agent session's adapter exited");
                        break "failed";
                    }
                },
                () = self.life.kept.notified(), if connected => self.keep(),
                // A suspended session's records wait for its next recording.
                rec = self.records.recv(), if records_open && connected => match rec {
                    Some(rec) => {
                        self.forward(rec).await;
                        if closing.is_some() && self.close_replied {
                            break "closed";
                        }
                    }
                    // The agent is gone: nothing more will be recorded.
                    None => records_open = false,
                },
                _ = sleep_until(closing.unwrap_or(far)), if closing.is_some() => {
                    break "closed";
                }
                cmd = self.rx.recv(), if !stopping && closing.is_none() => {
                    if !connected {
                        match self.suspended_command(cmd, &mut idle, &mut closing).await {
                            Ok(true) => {
                                suspended = None;
                                idle = Instant::now() + self.idle_ttl;
                            }
                            Ok(false) => {}
                            Err(reason) => break reason,
                        }
                        continue;
                    }
                    // A call's records go before what it does.
                    while let Ok(rec) = self.records.try_recv() {
                        self.forward(rec).await;
                    }
                    if let Some(reason) = self.command(cmd, &mut idle, &mut closing).await {
                        break reason;
                    }
                },
                _ = sleep_until(idle), if connected && self.pending.is_empty() && self.queued == 0
                    && !stopping && self.lease.agents() => {
                    // A watcher, or a call between its resume and its end, keeps it connected.
                    if self.lease.watched().await || !self.life.try_suspend() {
                        idle = Instant::now() + self.idle_ttl;
                        continue;
                    }
                    self.suspend().await;
                    suspended = Some(Instant::now());
                }
                _ = sleep_until(suspended.map_or(far, |at| at + SUSPENDED_FOR)), if !connected => {
                    tracing::info!("agent session suspended for 24h; ending it");
                    break "suspended_day";
                }
                _ = shutdown.cancelled(), if !stopping => {
                    if !connected {
                        break "shutdown";
                    }
                    // The adapter answers the waiting requests, then exits.
                    stopping = true;
                    self.session.stop();
                }
            }
            if stopping && self.pending.is_empty() {
                break "shutdown";
            }
        };
        // A connected session's `session.closed` is audited; a suspended one's was, at its
        // suspend.
        if suspended.is_none() {
            self.agents.audit.closed(&self.session.id, end);
        }
        self.agents.remove(&self.handle);
        self.agents.ephemeral_ended(&self.handle);
        // Its open request for a person is `closed`.
        self.lease.session_ended();
        // Its tty jobs' watch sessions end with it.
        self.lease.end_watches().await;
        // Dropping the session stops its adapter; requests still waiting hear that it ended.
    }
}

/// Why a suspended session whose target went, or became unusable, ended: never audited, as it
/// had no connection.
const ENDED_UNUSABLE: &str = "target_unusable";

/// The task that owns a desktop session's side of the registry: its idle
/// TTL, close, kill, call records and dev queries. Its hub owns the processes.
struct DeskTask {
    agents: Arc<Agents>,
    /// Its session: weak, so the registry alone keeps it.
    agent: std::sync::Weak<Agent>,
    /// The principal that opened it: a resume checks its right to the target again.
    opener: Principal,
    /// Its target as it opened: what a resume reads again.
    target: Target,
    /// Its image profile, fixed at the open.
    profile: (u16, u16),
    handle: String,
    session_id: String,
    idle_ttl: Duration,
    desk: Arc<crate::desktop::Desk>,
    events: mpsc::UnboundedReceiver<crate::hub::AgentEvent>,
    rx: mpsc::Receiver<Cmd>,
    records: mpsc::UnboundedReceiver<crate::calls::Rec>,
    closed_by: Arc<AtomicU64>,
    close_replied: bool,
    kill: Option<oneshot::Receiver<KillReq>>,
    lease: Arc<crate::lease::Lease>,
    /// The agent's suspend and resume.
    life: Arc<Life>,
}

impl DeskTask {
    /// Forwards a record to the adapter, through the hub.
    async fn forward(&mut self, rec: crate::calls::Rec) {
        if rec
            .reply_of
            .is_some_and(|call| call == self.closed_by.load(Ordering::SeqCst))
        {
            self.close_replied = true;
        }
        self.desk
            .hub()
            .send(crate::hub::Cmd::Record {
                kind: rec.kind,
                payload: rec.payload,
            })
            .await;
    }

    /// A kill: the acts in progress stop and release what they hold, the
    /// queued requests answer the refusal, and the session ends. It has no jobs to stop.
    async fn killed(&mut self, req: KillReq) {
        let KillReq { refused, reply, .. } = req;
        self.desk.end(Some(refused.clone())).await;
        self.rx.close();
        while let Ok(cmd) = self.rx.try_recv() {
            refuse(cmd, &refused);
        }
        tracing::info!("agent desktop session killed");
        let _ = reply.send(Some(Ok(crate::kills::Stopped::default())));
    }

    /// Suspends the desktop: the records queued reach its recording, its
    /// acts end, its hub stops its processes and gives back its place in the frame budget,
    /// `session.closed` says `suspended`.
    async fn suspend(&mut self) {
        tracing::info!(
            "agent desktop session idle for {:?}; suspending it",
            self.idle_ttl
        );
        while let Ok(rec) = self.records.try_recv() {
            self.forward(rec).await;
        }
        self.stopped(None).await;
    }

    /// Suspends the desktop whose connection to its target closed,
    /// as [`DeskTask::suspend`] does: its hub has
    /// ended and given back its place; its acts in progress answer `target_unavailable`. The
    /// records queued wait for its next recording. The next call, or a person's `Join`,
    /// reconnects it.
    async fn lost(&mut self) {
        tracing::info!(
            "the agent desktop session lost its connection to its target; suspending it"
        );
        self.life.lost();
        self.stopped(Some(lost_error())).await;
    }

    /// A suspend's end: its acts end (those in progress with `error`, else `session_expired`),
    /// its hub stops what is left of its processes, `session.closed` says `suspended`.
    async fn stopped(&mut self, error: Option<ApiError>) {
        self.desk.end(error).await;
        self.desk.hub().send(crate::hub::Cmd::Stop).await;
        self.agents.audit.closed(&self.session_id, "suspended");
    }

    /// Reconnects the suspended desktop (a new `Desk`, with its new hub): the
    /// target read again, a new place in the frame budget, a new adapter, display processes and
    /// session id, the first picture, `session.opened` with the same handle, a new recording.
    async fn resume(&mut self) -> Result<(), Unresumed> {
        let (agent, target) = self
            .agents
            .resumable(&self.agent, &self.opener, &self.target)
            .await?;
        let conn = self
            .agents
            .connect_desktop(
                &agent.principal,
                &target,
                &self.handle,
                self.profile,
                &agent.records,
            )
            .await
            .map_err(|e| {
                tracing::info!(handle = %self.handle, error = %e.message, "resume failed");
                Unresumed::Failed(e)
            })?;
        let DeskConn {
            session_id,
            desk,
            events,
            account,
        } = conn;
        self.agents.watch_desk(&self.lease, &desk, false).await;
        *agent.desk.lock().unwrap_or_else(|e| e.into_inner()) = Some(desk.clone());
        *agent.session_id.lock().unwrap_or_else(|e| e.into_inner()) = session_id.clone();
        self.lease.set_session_id(&session_id);
        // The observations returned before it are from another connection.
        agent.mcp.resumed();
        self.agents.audit.opened(
            &session_id,
            &agent.principal,
            "agent",
            &target.name,
            &account,
            Some(&agent.handle),
            None,
        );
        tracing::info!(handle = %self.handle, session = %session_id, "agent session resumed");
        self.desk = desk;
        self.events = events;
        self.session_id = session_id;
        self.close_replied = false;
        self.target = target;
        self.life.resumed();
        Ok(())
    }

    async fn run(mut self) {
        let shutdown = self.agents.shutdown.clone();
        let mut idle = Instant::now() + self.idle_ttl;
        let mut closing: Option<Instant> = None;
        // Suspended: since when.
        let mut suspended: Option<Instant> = None;
        let far = Instant::now() + Duration::from_secs(86_400 * 365);
        let mut records_open = true;
        let mut lease = self.lease.subscribe();
        let end = loop {
            let connected = suspended.is_none();
            tokio::select! {
                biased;
                req = next_kill(&mut self.kill) => {
                    let end = req.end;
                    if connected {
                        self.killed(req).await;
                    } else {
                        // A desktop session has no jobs to stop.
                        let reply = killed_suspended(&mut self.rx, req, "agent desktop session");
                        let _ = reply.send(Some(Ok(crate::kills::Stopped::default())));
                    }
                    break end;
                }
                Ok(()) = lease.changed() => {
                    if lease.borrow_and_update().state == salsa_proto::control::LeaseState::Agent {
                        idle = Instant::now() + self.idle_ttl;
                    }
                }
                event = self.events.recv(), if connected => match event {
                    // A lost connection suspends it, as its idle timer does, so that the next call
                    // reconnects it.
                    Some(crate::hub::AgentEvent::Ended(
                        salsa_proto::control::CloseReason::TargetClosed,
                    )) => {
                        self.lost().await;
                        suspended = Some(Instant::now());
                    }
                    // Someone signed in to the desktop's account. Reconnecting would put them out,
                    // so the agent waits for them, as for a person it asked for: the lease first,
                    // so that no call of its reconnects the session meanwhile.
                    Some(crate::hub::AgentEvent::Ended(
                        salsa_proto::control::CloseReason::SignedInElsewhere,
                    )) => {
                        let asked = self.lease.request(
                            self.opener.id(),
                            salsa_proto::control::RequestKind::Other,
                            SIGNED_IN_ELSEWHERE,
                            SUSPENDED_FOR.as_millis() as u64,
                        );
                        // Refused while a person holds the lease: they are asked already.
                        let _ = asked.await;
                        self.lost().await;
                        suspended = Some(Instant::now());
                    }
                    // What the typings drew, found again between the agent's screens: the
                    // recording marks where it is greyed.
                    Some(crate::hub::AgentEvent::Greyed(inks)) => self.desk.inks_greyed(inks),
                    Some(crate::hub::AgentEvent::Ended(reason)) => {
                        tracing::info!(reason = reason.as_str(), "the agent desktop session ended");
                        break if reason == salsa_proto::control::CloseReason::RecordingFailed {
                            "recording_failed"
                        } else {
                            "failed"
                        };
                    }
                    Some(_) => {}
                    None => break "failed",
                },
                // A suspended session's records wait for its next recording.
                rec = self.records.recv(), if records_open && connected => match rec {
                    Some(rec) => {
                        self.forward(rec).await;
                        if closing.is_some() && self.close_replied {
                            break "closed";
                        }
                    }
                    None => records_open = false,
                },
                _ = sleep_until(closing.unwrap_or(far)), if closing.is_some() => {
                    break "closed";
                }
                cmd = self.rx.recv(), if closing.is_none() => {
                    if connected {
                        while let Ok(rec) = self.records.try_recv() {
                            self.forward(rec).await;
                        }
                    }
                    match cmd {
                        Some(Cmd::Query { query, reply }) => {
                            if connected {
                                let hub = self.desk.hub().clone();
                                tokio::spawn(async move {
                                    let _ = reply.send(hub.query(query).await);
                                });
                            } else {
                                let _ = reply.send(None);
                            }
                        }
                        Some(Cmd::Touch) => idle = Instant::now() + self.idle_ttl,
                        // A desktop isn't kept: its answer is dropped.
                        Some(Cmd::Keep { .. }) => {}
                        Some(Cmd::Resume { reply }) if connected => {
                            let _ = reply.send(Ok(()));
                        }
                        Some(Cmd::Resume { reply }) => match self.resume().await {
                            Ok(()) => {
                                let _ = reply.send(Ok(()));
                                suspended = None;
                                idle = Instant::now() + self.idle_ttl;
                            }
                            Err(Unresumed::Failed(e)) => {
                                let _ = reply.send(Err(e));
                            }
                            Err(Unresumed::Ends) => {
                                let _ = reply.send(Err(expired(&self.handle)));
                                break ENDED_UNUSABLE;
                            }
                        },
                        Some(Cmd::Close { after }) => {
                            tracing::info!("agent desktop session closed");
                            if !connected || after.is_none() || self.close_replied {
                                break "closed";
                            }
                            closing = Some(Instant::now() + CLOSE_RECORD_WAIT);
                        }
                        Some(Cmd::End { reason }) => {
                            tracing::info!(reason, "agent desktop session ended by the server");
                            break reason;
                        }
                        Some(cmd @ (Cmd::Job { .. } | Cmd::Fs { .. })) => {
                            refuse(cmd, &ApiError::invalid("a desktop session has no jobs or files"));
                        }
                        None => break "closed",
                    }
                },
                _ = sleep_until(idle), if connected && self.lease.agents() => {
                    // Calls in progress, a call between its resume and its end, and a watcher
                    // keep it connected.
                    if self.desk.busy() || self.lease.watched().await || !self.life.try_suspend() {
                        idle = Instant::now() + self.idle_ttl;
                        continue;
                    }
                    self.suspend().await;
                    suspended = Some(Instant::now());
                }
                _ = sleep_until(suspended.map_or(far, |at| at + SUSPENDED_FOR)), if !connected => {
                    tracing::info!("agent session suspended for 24h; ending it");
                    break "suspended_day";
                }
                _ = shutdown.cancelled() => break "shutdown",
            }
        };
        self.agents.remove(&self.handle);
        self.agents.ephemeral_ended(&self.handle);
        // Its open request for a person is `closed`.
        self.lease.session_ended();
        // A connected session's `session.closed` is audited; a suspended one's was, at its
        // suspend.
        if suspended.is_none() {
            // Its acts stop and release what they hold, then its hub stops its processes.
            self.desk.end(None).await;
            self.desk.hub().send(crate::hub::Cmd::Stop).await;
            self.agents.audit.closed(&self.session_id, end);
        }
    }
}

/// A suspended session's kill: it doesn't reconnect; its queued requests
/// answer the refusal. `what` names it in the log. The kill's reply, for the caller to send.
fn killed_suspended(
    rx: &mut mpsc::Receiver<Cmd>,
    req: KillReq,
    what: &str,
) -> oneshot::Sender<Option<Result<crate::kills::Stopped, String>>> {
    rx.close();
    while let Ok(cmd) = rx.try_recv() {
        refuse(cmd, &req.refused);
    }
    tracing::info!("suspended {what} killed");
    req.reply
}

/// Answers a request that won't reach the adapter with `error`.
fn refuse(cmd: Cmd, error: &ApiError) {
    match cmd {
        Cmd::Job { reply, .. } => {
            let _ = reply.send(Err(error.clone()));
        }
        Cmd::Fs { reply, .. } => {
            let _ = reply.send(Err(error.clone()));
        }
        Cmd::Query { reply, .. } => {
            let _ = reply.send(None);
        }
        Cmd::Resume { reply } => {
            let _ = reply.send(Err(error.clone()));
        }
        Cmd::Touch | Cmd::Close { .. } | Cmd::End { .. } | Cmd::Keep { .. } => {}
    }
}

/// An agent opens only targets with vaulted credentials: a prompt target
/// asks the person who opens it for an account, which an agent has none of. Refused before any
/// vault read or adapter.
pub(crate) fn refuse_prompt_target(target: &Target) -> Result<(), ApiError> {
    if target.kind == crate::config::TargetKind::Rdp
        && target.rdp.credentials == salsa_control::rdp_login::Credentials::Prompt
    {
        return Err(ApiError::invalid(format!(
            "{} asks the person who opens it for an account: agent sessions open rdp targets with \
             vaulted credentials",
            target.name
        )));
    }
    Ok(())
}

#[path = "agent_kept.rs"]
pub(crate) mod kept;

#[cfg(test)]
#[path = "suspend_tests.rs"]
mod suspend_tests;

#[cfg(test)]
mod open_error_tests {
    use super::*;
    use crate::config::TargetKind;

    /// A desktop's certificate failure is `host_key_mismatch` on every kind; only an rdp target's
    /// says the fixed words about its pin, and a vnc target's (its WebSocket server's)
    /// keeps the adapter's message, pinned or not.
    #[test]
    fn a_desktops_certificate_failure_says_what_failed() {
        let rdp = desktop_open_error(
            TargetKind::Rdp,
            FailCode::CertificateMismatch,
            "the adapter's words".into(),
        );
        assert_eq!(rdp.code, Code::HostKeyMismatch);
        assert_eq!(
            rdp.message,
            "the rdp target's certificate doesn't match its pin"
        );
        // A session host's behind an RDS broker names the host, not the
        // target, whose (the broker's) pin is right.
        let host = salsa_ipc::redirect(
            salsa_ipc::REDIRECT_PIN,
            "the session host rdsh1.corp.example's certificate isn't its pin",
        );
        let rdsh = desktop_open_error(TargetKind::Rdp, FailCode::CertificateMismatch, host.clone());
        assert_eq!((rdsh.code, rdsh.message), (Code::HostKeyMismatch, host));
        for adapter in [
            "wss://localhost:9443/websockify: the server's certificate isn't the target's pin",
            "wss://localhost:9443/websockify: the server's certificate doesn't verify: UnknownIssuer",
        ] {
            let vnc = desktop_open_error(
                TargetKind::Vnc,
                FailCode::CertificateMismatch,
                adapter.into(),
            );
            assert_eq!(vnc.code, Code::HostKeyMismatch);
            assert_eq!(vnc.message, adapter);
            assert!(!vnc.message.contains("rdp"), "{}", vnc.message);
        }
        let other = desktop_open_error(TargetKind::Vnc, FailCode::AuthFailed, "403".into());
        assert_eq!(
            (other.code, other.message.as_str()),
            (Code::AuthFailed, "403")
        );
    }
}
