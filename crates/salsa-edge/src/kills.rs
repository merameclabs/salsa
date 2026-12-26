//! The kill lane: kills and lifts of agents, from the kill log in
//! `salsa.db` (`salsa_control::kills`).
//!
//! - **In memory:** the kills in force, by agent id, loaded at start before the edge serves.
//!   While an agent's is there, each of its calls is refused first with `agent_killed`
//!   ([`Kills::refusal`]), and its calls in flight end with the same refusal
//!   ([`Kills::until_killed`]).
//! - **Rows reach the edge** two ways: the page's kills and lifts are written here, then applied
//!   at once; the CLI's, and another node's, are read by a poll every [`KILL_POLL_MS`]. Each row
//!   is applied once on each node, in `seq` order, and an agent's rows one at a time, by a worker
//!   of its own: a lift waits for the kill being enforced. A row another node applied first is
//!   applied here too; its `done_at` and outcome are the first node's.
//! - **A kill** goes into memory when it is submitted, then its worker enforces it ([`enforce`]):
//!   approvals withdrawn, sessions closed ahead of their queues, jobs stopped on every target where
//!   the agent may have one, then `done_at` and the outcome. **A lift** leaves memory once the
//!   kill before it is enforced, then gets its `done_at`.
//! - **At start,** a lift with no `done_at` gets one, and a kill in force with no `done_at` is
//!   enforced (only its jobs can be left) once the edge has told the supervisor it is ready.
//!
//! Kill sessions are short-lived exec sessions that stop the records' jobs on a
//! target where the agent has no session open: unrecorded, with no handle and no audit entry, and
//! never in the registry, so no call finds them.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use salsa_control::kills::{Action, KillRow, Killed, Lifted, Outcome};
use salsa_control::store::{now, rfc3339};
use salsa_ipc::keys::CertKind;
use salsa_ipc::{FromAdapter, JobResult, JobStatus, ToAdapter};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use crate::AppState;
use crate::api::{ApiError, Code};
use crate::certs::CertPlan;
use crate::session::{Event, Session};

/// How often the edge looks at the kill log for the CLI's rows.
pub(crate) const KILL_POLL_MS: u64 = 100;
/// The longest the edge goes without reading the kill log, however long nothing is committed:
/// the outage model's view ([`crate::node`]) is this fresh at least, far under its T (5 s or
/// more).
pub(crate) const KILL_READ_EVERY: Duration = Duration::from_secs(1);
/// How long a job's process group has after TERM before it gets KILL.
pub(crate) const KILL_GRACE_MS: u32 = 1000;
/// How long a target has to answer a kill, from the kill's start: then it is unreached.
pub(crate) const KILL_TARGET_TIMEOUT_S: u64 = 10;
/// How often `kill log unreadable` is logged at most.
const UNREADABLE_LOG_EVERY: Duration = Duration::from_secs(60);

/// A kill in force, as the edge holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InForce {
    pub(crate) kill: i64,
    pub(crate) at: i64,
    pub(crate) by: String,
    pub(crate) reason: String,
}

impl InForce {
    fn of(row: &KillRow) -> Self {
        Self {
            kill: row.seq,
            at: row.at,
            by: row.by.clone(),
            reason: row.reason.clone(),
        }
    }
}

/// `agent_killed`'s refusal of `agent`'s calls.
pub(crate) fn refusal(agent: &str, kill: &InForce) -> ApiError {
    let reason = if kill.reason.is_empty() {
        String::new()
    } else {
        format!(" ({})", kill.reason)
    };
    ApiError::new(
        Code::AgentKilled,
        format!(
            "agent {agent} was killed at {}{reason}; its calls are refused until a person lifts \
             the kill",
            rfc3339(kill.at)
        ),
    )
}

/// What a session's adapter, or a kill session, stopped on its target.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Stopped {
    pub(crate) stopped: Vec<String>,
    pub(crate) forced: Vec<String>,
}

/// A row to apply, and who waits for it: the page, for the row once it is applied.
struct Work {
    row: KillRow,
    done: Option<oneshot::Sender<KillRow>>,
}

/// The rows read or written so far.
#[derive(Default)]
struct Lane {
    /// Every row up to it has been submitted.
    last_seq: i64,
    /// Rows past `last_seq` the page has submitted.
    seen: BTreeSet<i64>,
    /// The kills in force with no `done_at` at start, for [`enforce_undone`].
    undone: Vec<KillRow>,
}

/// The edge's kills.
pub(crate) struct Kills {
    in_force: Mutex<HashMap<String, InForce>>,
    /// Bumped whenever a kill goes into memory: calls in flight look again.
    landed: watch::Sender<u64>,
    lane: tokio::sync::Mutex<Lane>,
    /// Each agent's worker, while it has rows to apply.
    workers: Mutex<HashMap<String, mpsc::UnboundedSender<Work>>>,
    /// When `kill log unreadable` was last logged.
    unreadable_logged: Mutex<Option<Instant>>,
}

impl std::fmt::Debug for Kills {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Kills").finish_non_exhaustive()
    }
}

impl Default for Kills {
    fn default() -> Self {
        Self {
            in_force: Mutex::default(),
            landed: watch::Sender::new(0),
            lane: tokio::sync::Mutex::default(),
            workers: Mutex::default(),
            unreadable_logged: Mutex::default(),
        }
    }
}

impl Kills {
    fn in_force_map(&self) -> std::sync::MutexGuard<'_, HashMap<String, InForce>> {
        self.in_force.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// How far this edge has applied the kill log (the outage model): every row up to this `seq`
    /// is in memory or done.
    pub(crate) async fn applied(&self) -> i64 {
        self.lane.lock().await.last_seq
    }

    /// `agent`'s kill in force, if any.
    pub(crate) fn in_force(&self, agent: &str) -> Option<InForce> {
        self.in_force_map().get(agent).cloned()
    }

    /// The refusal of `agent`'s calls while it is killed: `agent_killed`.
    pub(crate) fn refusal(&self, agent: &str) -> Option<ApiError> {
        self.in_force(agent).map(|k| refusal(agent, &k))
    }

    /// Waits until `agent` is killed: the refusal its calls in flight end with.
    pub(crate) async fn until_killed(&self, agent: &str) -> ApiError {
        let mut landed = self.landed.subscribe();
        loop {
            if let Some(e) = self.refusal(agent) {
                return e;
            }
            if landed.changed().await.is_err() {
                return std::future::pending().await;
            }
        }
    }

    /// Runs `call`, a call of `agent` that passed the kill check, unless a kill lands first: then
    /// it ends with the refusal.
    pub(crate) async fn guard<T>(
        &self,
        agent: &str,
        call: impl Future<Output = T>,
        refused: impl FnOnce(ApiError) -> T,
    ) -> T {
        tokio::select! {
            biased;
            e = self.until_killed(agent) => {
                tracing::debug!(agent, "a call in flight refused: the agent was killed");
                refused(e)
            }
            out = call => out,
        }
    }

    /// Puts row `row`'s kill into memory, unless a later row is there already.
    fn land(&self, row: &KillRow) {
        let mut map = self.in_force_map();
        if map.get(&row.principal).is_none_or(|k| k.kill < row.seq) {
            map.insert(row.principal.clone(), InForce::of(row));
            drop(map);
            self.landed.send_modify(|n| *n += 1);
        }
    }

    /// Takes the kill before `lift` out of memory: the kill it lifted, if it was there.
    fn unland(&self, lift: &KillRow) -> Option<InForce> {
        let mut map = self.in_force_map();
        if map.get(&lift.principal).is_some_and(|k| k.kill < lift.seq) {
            return map.remove(&lift.principal);
        }
        None
    }
}

/// Admits a call of `agent`: `agent_killed` while it is killed,
/// before any other check; `target_unavailable` while `locking: fail_closed` holds a fenced
/// node's sessions (the outage model); then `rate_limited` over its calls budget, which a refused call takes
/// nothing from; else `call` runs, and ends with `agent_killed` if a kill lands first.
pub(crate) async fn admit<T>(
    state: &AppState,
    agent: &str,
    call: impl Future<Output = T>,
    refused: impl Fn(ApiError) -> T,
) -> T {
    admit_as(state, agent, true, call, refused).await
}

/// [`admit`], the calls budget checked only when the call is `metered`: a waiting run's check
/// isn't.
pub(crate) async fn admit_as<T>(
    state: &AppState,
    agent: &str,
    metered: bool,
    call: impl Future<Output = T>,
    refused: impl Fn(ApiError) -> T,
) -> T {
    if let Some(e) = state.kills.refusal(agent) {
        tracing::debug!(agent, "a killed agent's call refused");
        return refused(e);
    }
    // The outage model, `locking: fail_closed`: while the node is fenced an agent acts on
    // nothing, as a person's input is frozen. It may try again.
    if let Some(fenced) = state.node.frozen() {
        tracing::debug!(agent, "a call refused: the node is fenced");
        return refused(fenced.api());
    }
    if metered && let Err(e) = state.limits.call_anywhere(agent).await {
        return refused(e);
    }
    state.kills.guard(agent, call, refused).await
}

/// Loads the kills in force and gives undone lifts their `done_at`: at start, before the edge
/// serves. The undone kills wait for [`enforce_undone`].
pub(crate) async fn start(state: &AppState) -> anyhow::Result<()> {
    let (in_force, last_seq) = state
        .db
        .run(|s| {
            for lift in s.lifts_undone()? {
                s.kill_done(lift.seq, now(), None)?;
            }
            Ok((s.kills_in_force()?, s.kills_last_seq()?))
        })
        .await?;
    {
        let mut map = state.kills.in_force_map();
        for row in &in_force {
            map.insert(row.principal.clone(), InForce::of(row));
        }
    }
    if !in_force.is_empty() {
        tracing::info!(count = in_force.len(), "kills in force");
    }
    let mut lane = state.kills.lane.lock().await;
    lane.last_seq = last_seq;
    lane.undone = in_force
        .into_iter()
        .filter(|r| r.done_at.is_none())
        .collect();
    Ok(())
}

/// Has the kills [`start`] found undone enforced. Only once the edge has told the supervisor it is
/// ready: their kill sessions ask it for adapters, and it takes no `Spawn` before `Ready`.
pub(crate) async fn enforce_undone(state: &AppState) {
    let undone = std::mem::take(&mut state.kills.lane.lock().await.undone);
    for row in undone {
        submit(state, row, None);
    }
}

/// Looks at the kill log for the rows the CLI wrote, until shutdown: at least every
/// [`KILL_POLL_MS`] after a write to the store, as before, and now at the write itself.
///
/// **A look** reads the log, unless the store is a SQLite file whose change counter says no
/// connection has committed since the last reading ([`crate::db::Watch::version`], SQLite's
/// `PRAGMA data_version` on a connection that only watches). The counter is exact: it moves at
/// every commit of any other connection, this process's or another's. With nothing committed
/// the log holds what the last reading found.
///
/// **When it looks.** After a look that found such a store unchanged, the lane waits for a
/// write to the store's files ([`crate::db::Db::writes`]: inotify on the file and its
/// write-ahead log, where every commit of every process lands) and looks then, so a row the
/// CLI writes is read as it is written, not up to [`KILL_POLL_MS`] later; two looks are still
/// [`KILL_POLL_MS`] apart at least. While it waits it stands for the node's view
/// ([`crate::node::Node::stand`]): nothing was written, so the view is fresh. It looks
/// every [`KILL_READ_EVERY`] whatever happens, and that look reads, which proves the store can
/// be read and bounds what a lost watch could cost.
///
/// Anything else is looked at every [`KILL_POLL_MS`], as it always was: a store whose files
/// can't be watched or whose counter can't be asked, a store elsewhere (Postgres, read at every
/// look), and any store after a reading that failed.
pub(crate) async fn poll(state: AppState) {
    let every = Duration::from_millis(KILL_POLL_MS);
    let mut tick = tokio::time::interval(every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let watch = state.db.watch().await;
    // Watched from before the first look: a write after any look is in its queue.
    let mut writes = watch.as_ref().and_then(|_| state.db.writes());
    // The counter just before the last reading that succeeded, and when that was.
    let mut read: Option<(i64, Instant)> = None;
    let mut looked = Instant::now();
    // The last look found the store unchanged or read it: the lane may wait for a write.
    let mut quiet = false;
    // The counter at the last look that could ask it.
    let mut seen: Option<i64> = None;
    loop {
        match (&mut writes, read) {
            (Some(written), Some((_, at))) if quiet => {
                // The view is fresh until a write, and the lane says so before it acts on one.
                state.node.stand(Some(KILL_READ_EVERY * 2));
                tokio::select! {
                    () = state.shutdown.cancelled() => return,
                    result = written.written() => {
                        state.node.stand(None);
                        if result.is_err() {
                            writes = None;
                        }
                        tokio::select! {
                            () = state.shutdown.cancelled() => return,
                            () = tokio::time::sleep_until(looked + every) => {}
                        }
                    }
                    () = tokio::time::sleep_until(at + KILL_READ_EVERY) => {}
                }
            }
            _ => {
                tokio::select! {
                    () = state.shutdown.cancelled() => return,
                    _ = tick.tick() => {}
                }
            }
        }
        looked = Instant::now();
        // Asked before the reading: a commit that lands between the two is read again.
        let version = watch.as_ref().and_then(crate::db::Watch::version);
        // Whoever else reads the store when it changes hears of every commit here
        // ([`crate::db::Db::looks`]).
        state
            .db
            .looked(version.is_some(), version.is_some() && version != seen);
        seen = version.or(seen);
        if let (Some(now), Some((then, at))) = (version, read)
            && now == then
            && at.elapsed() < KILL_READ_EVERY
        {
            // The outage model: nothing was committed since the log was read to its end.
            state.node.stand(None);
            quiet = true;
            continue;
        }
        let ok = read_log(&state).await;
        read = version.filter(|_| ok).map(|v| (v, Instant::now()));
        quiet = read.is_some();
    }
}

/// Reads the kill log past what this node has applied, and submits its rows: the poll's, and a
/// stopped job's answer's ([`job_answer`]).
async fn read_log(state: &AppState) -> bool {
    let mut lane = state.kills.lane.lock().await;
    let after = lane.last_seq;
    let rows = match state.db.run(move |s| s.kill_rows_after(after)).await {
        Ok(rows) => rows,
        Err(e) => {
            let mut logged = state
                .kills
                .unreadable_logged
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if logged.is_none_or(|at| at.elapsed() >= UNREADABLE_LOG_EVERY) {
                *logged = Some(Instant::now());
                tracing::error!(error = %format!("{e:#}"), "kill log unreadable");
            }
            return false;
        }
    };
    for row in rows {
        lane.last_seq = lane.last_seq.max(row.seq);
        // A row another node applied first has its `done_at` already:
        // every node applies every row, to its own sessions and memory, and the first to
        // finish records the outcome (`kill_done` keeps it). Only the page's rows, which
        // this node submitted itself, are skipped.
        if lane.seen.remove(&row.seq) {
            continue;
        }
        submit(state, row, None);
    }
    let last = lane.last_seq;
    lane.seen.retain(|&seq| seq > last);
    // The outage model: the log was read to its end just now.
    state.node.read(last);
    true
}

/// The answer to a call of `agent`'s that `result` ends, or `agent_killed`. Every
/// node enforces every kill, and stops every job the records name, whichever node's session
/// started it: another node can stop this node's job before this node's poll has the kill. So a
/// job that ended by a signal has the kill log read once before it is answered, and a kill there
/// refuses the call, as it would have had this node read it first.
pub(crate) async fn job_answer(
    state: &AppState,
    agent: &str,
    result: JobResult,
) -> Result<JobResult, ApiError> {
    // A shell's exit code for a signal's end: 128 + its number.
    let signalled = result.status == JobStatus::Exited && result.exit_code.is_some_and(|c| c > 128);
    if !signalled {
        return Ok(result);
    }
    if state.kills.refusal(agent).is_none() {
        read_log(state).await;
    }
    state.kills.refusal(agent).map_or(Ok(result), Err)
}

/// Hands `row` to its agent's worker, which applies the agent's rows one at a time, in order. A
/// kill goes into memory at once.
fn submit(state: &AppState, row: KillRow, done: Option<oneshot::Sender<KillRow>>) {
    if row.action == Action::Kill {
        state.kills.land(&row);
        tracing::info!(agent = %row.principal, kill = row.seq, by = %row.by, "agent killed");
    }
    let agent = row.principal.clone();
    let mut workers = state
        .kills
        .workers
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut work = Work { row, done };
    if let Some(tx) = workers.get(&agent) {
        match tx.send(work) {
            Ok(()) => return,
            Err(mpsc::error::SendError(w)) => work = w,
        }
    }
    let (tx, rx) = mpsc::unbounded_channel();
    let _ = tx.send(work);
    workers.insert(agent.clone(), tx);
    tokio::spawn(worker(state.clone(), agent, rx));
}

/// Applies an agent's rows in order; it ends when it has none left.
async fn worker(state: AppState, agent: String, mut rx: mpsc::UnboundedReceiver<Work>) {
    loop {
        let next = {
            let mut workers = state
                .kills
                .workers
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match rx.try_recv() {
                Ok(work) => work,
                Err(_) => {
                    workers.remove(&agent);
                    return;
                }
            }
        };
        let Work { row, done } = next;
        let applied = match row.action {
            Action::Kill => apply_kill(&state, row).await,
            Action::Lift => apply_lift(&state, row).await,
        };
        if let Some(done) = done {
            let _ = done.send(applied);
        }
    }
}

/// Enforces a kill, then records its `done_at` and outcome: the row, as recorded.
async fn apply_kill(state: &AppState, mut row: KillRow) -> KillRow {
    let t0 = Instant::now();
    let outcome = enforce(state, &row).await;
    let done_at = now();
    let (seq, recorded) = (row.seq, outcome.clone());
    if let Err(e) = state
        .db
        .run(move |s| s.kill_done(seq, done_at, Some(&recorded)))
        .await
    {
        tracing::error!(kill = seq, error = %format!("{e:#}"), "recording a kill's outcome failed");
    }
    tracing::info!(
        agent = %row.principal,
        kill = row.seq,
        sessions = outcome.sessions,
        jobs = outcome.jobs,
        unreached = %outcome.unreached.join(","),
        ms = t0.elapsed().as_millis() as u64,
        "agent kill enforced"
    );
    row.done_at = Some(done_at);
    row.outcome = Some(outcome);
    row
}

/// Takes the kill out of memory, then records the lift's `done_at`: the row, as recorded.
async fn apply_lift(state: &AppState, mut row: KillRow) -> KillRow {
    if let Some(kill) = state.kills.unland(&row) {
        tracing::info!(agent = %row.principal, kill = kill.kill, by = %row.by, "agent kill lifted");
    }
    let done_at = now();
    let seq = row.seq;
    if let Err(e) = state.db.run(move |s| s.kill_done(seq, done_at, None)).await {
        tracing::error!(kill = seq, error = %format!("{e:#}"), "recording a lift failed");
    }
    row.done_at = Some(done_at);
    row
}

/// What a kill does once it is in memory: the agent's approvals withdrawn; its open
/// sessions, in every run, out of the registry and closed, each stopping its jobs first; and on
/// every other target its records name, a kill session stopping those. Targets go in parallel,
/// each for at most [`KILL_TARGET_TIMEOUT_S`] from the start.
async fn enforce(state: &AppState, row: &KillRow) -> Outcome {
    let agent = row.principal.clone();
    let refused = refusal(&agent, &InForce::of(row));
    let withdrawn = state.approvals.withdraw(&agent);
    if withdrawn > 0 {
        tracing::info!(agent = %agent, count = withdrawn, "approvals withdrawn");
    }
    // A service principal's runs (an embedder's, the embed kit) stop with it: their runners call
    // as the run, not as the principal, so no refusal reaches them.
    let runs = state.runs.stop_all_of(&agent, "a kill");
    // A run whose own principal is killed ends killed by itself, at once, wherever it is (its
    // driver waits for the kill beside its runner).
    if runs > 0 {
        tracing::info!(agent = %agent, count = runs, "runs stopped");
    }
    // And its open embed sessions end: what an embedder's pages opened
    // with its tickets is the principal's, and goes with its access, as
    // a person's sessions do when an admin turns them off. Its pages' views of its agents'
    // desktops end with those sessions, just above and below.
    let embedded = end_embed_sessions(state, &agent).await;
    if embedded > 0 {
        tracing::info!(agent = %agent, count = embedded, "embed sessions ended");
    }
    let sessions = state.agents.take_all(&agent);
    let mut outcome = stop_jobs(state, &agent, sessions, refused, Stop::Kill).await;
    // The sessions it closed count its embed sessions too: the kill's answer says so.
    outcome.sessions += embedded as u64;
    outcome
}

/// Ends every open embed session of `agent`'s, the embedder's principal, with `revoked`: how many.
/// No other session of a principal's ends here (in `--dev`, the page's own are `dev`'s too).
async fn end_embed_sessions(state: &AppState, agent: &str) -> usize {
    let hubs: Vec<_> = crate::hub::owned_by(&state.sessions, agent)
        .into_iter()
        .filter(|hub| hub.embed_user().is_some() && !hub.is_closed())
        .collect();
    for hub in &hubs {
        hub.send(crate::hub::Cmd::End(
            salsa_proto::control::CloseReason::Revoked,
        ))
        .await;
    }
    hubs.len()
}

/// Why [`stop_jobs`] stops an agent's jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stop {
    /// A kill.
    Kill,
    /// The end of an agent run (Agents in the app).
    RunEnded,
    /// An admin turned the agent's person off or removed them.
    PersonGone,
}

impl Stop {
    /// What its sessions' `session.closed` says.
    fn end(self) -> &'static str {
        match self {
            Self::Kill => "killed",
            Self::RunEnded => "closed",
            Self::PersonGone => "revoked",
        }
    }
}

/// The jobs of `agent`'s that the records name, by target, but the jobs of this
/// node's waiting runs' checks that ended, whose records go next.
pub(crate) async fn named(state: &AppState, agent: &str) -> BTreeMap<String, Vec<String>> {
    let who = agent.to_owned();
    let records = match state.db.run(move |s| s.jobs_of(&who)).await {
        Ok(records) => records,
        Err(e) => {
            tracing::error!(agent = %agent, error = %format!("{e:#}"), "reading the agent's jobs failed");
            Vec::new()
        }
    };
    let mut named: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for r in records
        .into_iter()
        .filter(|r| !state.runs.ended.has(&r.job))
    {
        named.entry(r.target).or_default().push(r.job);
    }
    named
}

/// Ends `sessions` of `agent`'s, already out of the registry, each stopping its jobs first, and
/// stops the jobs its records name on every other target through a kill session.
/// `why` says what does it, and so what its sessions' `session.closed` says. Targets go in
/// parallel, each for at most [`KILL_TARGET_TIMEOUT_S`] from the start.
pub(crate) async fn stop_jobs(
    state: &AppState,
    agent: &str,
    sessions: Vec<Arc<crate::agent::Agent>>,
    refused: ApiError,
    why: Stop,
) -> Outcome {
    let agent = agent.to_owned();
    let deadline = Instant::now() + Duration::from_secs(KILL_TARGET_TIMEOUT_S);
    let named = named(state, &agent).await;
    let mut tasks = tokio::task::JoinSet::new();
    let with_sessions: HashSet<String> = sessions.iter().map(|s| s.target.clone()).collect();
    for session in &sessions {
        let jobs = named.get(&session.target).cloned().unwrap_or_default();
        let (state, agent, session, refused) = (
            state.clone(),
            agent.clone(),
            session.clone(),
            refused.clone(),
        );
        tasks.spawn(async move {
            let target = session.target.clone();
            let ended = tokio::time::timeout_at(
                deadline,
                session.end_stopping(jobs.clone(), refused, deadline, why.end()),
            )
            .await;
            let result = match ended {
                Ok(Some(result)) => result,
                // Its task had ended: its records' jobs go through a kill session.
                Ok(None) => kill_session(&state, &agent, &target, jobs, deadline).await,
                Err(_) => Err(format!(
                    "the session didn't answer within {KILL_TARGET_TIMEOUT_S} s"
                )),
            };
            (target, result)
        });
    }
    for (target, jobs) in named {
        if with_sessions.contains(&target) {
            continue;
        }
        let (state, agent) = (state.clone(), agent.clone());
        tasks.spawn(async move {
            let result = kill_session(&state, &agent, &target, jobs, deadline).await;
            (target, result)
        });
    }
    let mut stopped: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> = BTreeMap::new();
    let mut unreached: BTreeMap<String, String> = BTreeMap::new();
    while let Some(joined) = tasks.join_next().await {
        let Ok((target, result)) = joined else {
            continue;
        };
        match result {
            Ok(s) => {
                let entry = stopped.entry(target).or_default();
                entry.0.extend(s.stopped);
                entry.1.extend(s.forced);
            }
            Err(error) => {
                unreached.entry(target).or_insert(error);
            }
        }
    }
    let mut jobs = 0;
    for (target, (s, f)) in &stopped {
        jobs += s.len() as u64;
        if !s.is_empty() {
            tracing::info!(
                agent = %agent,
                target = %target,
                stopped = s.len(),
                forced = f.len(),
                "agent jobs stopped"
            );
        }
    }
    for (target, error) in &unreached {
        match why {
            Stop::Kill => {
                tracing::warn!(agent = %agent, target = %target, error = %error, "agent kill unreached");
            }
            Stop::RunEnded => {
                tracing::warn!(agent = %agent, target = %target, error = %error, "run's jobs unreached");
            }
            Stop::PersonGone => {
                tracing::warn!(agent = %agent, target = %target, error = %error, "agent jobs unreached");
            }
        }
    }
    Outcome {
        sessions: sessions.len() as u64,
        jobs,
        unreached: unreached.into_keys().collect(),
    }
}

/// Stops `jobs` of `agent` on `target` through a kill session.
async fn kill_session(
    state: &AppState,
    agent: &str,
    target: &str,
    jobs: Vec<String>,
    deadline: Instant,
) -> Result<Stopped, String> {
    let via = Via {
        supervisor: &state.supervisor,
        keys: &state.keys,
        config: &state.config.targets,
        db: &state.db,
    };
    via.kill_session(agent, target, jobs, deadline).await
}

/// What a kill session needs: the agent sessions' registry holds them too, for a suspended
/// session's jobs.
pub(crate) struct Via<'a> {
    pub(crate) supervisor: &'a crate::supervisor::Supervisor,
    pub(crate) keys: &'a crate::keys::Keys,
    pub(crate) config: &'a crate::config::Config,
    pub(crate) db: &'a crate::db::Db,
}

impl Via<'_> {
    /// Stops `jobs` of `agent` on `target` through a kill session: a short-lived
    /// exec session as the agent, on the inventory's target, unrecorded, that no call can find.
    pub(crate) async fn kill_session(
        &self,
        agent: &str,
        target: &str,
        jobs: Vec<String>,
        deadline: Instant,
    ) -> Result<Stopped, String> {
        let name = target.to_owned();
        let found = self
            .db
            .run(move |s| s.target(&name))
            .await
            .map_err(|e| format!("reading the inventory: {e:#}"))?;
        // A sandbox target is its owner's alone: one of that name that another
        // principal registered since isn't the agent's target, whatever its jobs' records name.
        let Some(target) = found.filter(|t| t.sandbox.as_ref().is_none_or(|s| s.owner == agent))
        else {
            return Err("the target is no longer in the inventory".into());
        };
        let (secrets, password) = crate::keys::session_secrets(self.keys, &target)
            .await
            .map_err(|_| "the target's secrets can't be read".to_owned())?;
        // A target over WebSocket: its header values, resolved now.
        let websocket = self
            .keys
            .websocket(&target)
            .await
            .map_err(|refused| refused.message)?;
        let plan = CertPlan {
            keys: self.keys.clone(),
            target: target.name.clone(),
            target_owner: target.owner().to_owned(),
            user: target.ssh.user.clone(),
            kind: CertKind::Agent,
            principal: agent.to_owned(),
            ttl_s: self.config.cert_ttl_s,
        };
        let open = ToAdapter::OpenExec {
            target: target.ssh.clone(),
            job_ttl_s: self.config.jobs.ttl_s,
            max_sessions: target.max_sessions,
            sudo_path: target.sudo_path.clone(),
            secrets,
            password,
            recording: None,
            websocket,
        };
        let mut session = Session::spawn(self.supervisor, plan, open, None)
            .await
            .map_err(|e| format!("starting an adapter: {e}"))?;
        let result = tokio::time::timeout_at(deadline, async {
            loop {
                match session.event().await {
                    Event::Message(FromAdapter::Opened) => break,
                    Event::Message(FromAdapter::Failed { message, .. }) => return Err(message),
                    // A kill session has no display processes.
                    Event::Message(_)
                    | Event::Frame(_)
                    | Event::Encode(_)
                    | Event::FrameWritten { .. }
                    | Event::DisplayFailed { .. } => {}
                    Event::Broken(reason) => {
                        return Err(format!("the adapter's IPC broke: {reason}"));
                    }
                    Event::Exited(_) => return Err("the adapter exited".to_owned()),
                }
            }
            session
                .send(ToAdapter::Kill {
                    id: 0,
                    jobs,
                    grace_ms: KILL_GRACE_MS,
                })
                .await;
            killed_answer(&mut session, 0).await
        })
        .await
        .unwrap_or_else(|_| {
            Err(format!(
                "the target didn't answer within {KILL_TARGET_TIMEOUT_S} s"
            ))
        });
        session.stop();
        result
    }
}

/// Waits for the adapter's `Killed` with IPC id `id`.
pub(crate) async fn killed_answer(session: &mut Session, id: u64) -> Result<Stopped, String> {
    loop {
        match session.event().await {
            Event::Message(FromAdapter::Killed {
                id: answered,
                stopped,
                forced,
                error,
            }) if answered == id => {
                return match error {
                    Some(e) => Err(e),
                    None => Ok(Stopped { stopped, forced }),
                };
            }
            Event::Message(FromAdapter::Failed { message, .. }) => return Err(message),
            Event::Message(_)
            | Event::Frame(_)
            | Event::Encode(_)
            | Event::FrameWritten { .. }
            | Event::DisplayFailed { .. } => {}
            Event::Broken(reason) => return Err(format!("the adapter's IPC broke: {reason}")),
            Event::Exited(_) => return Err("the session's adapter exited".to_owned()),
        }
    }
}

/// The app's kill of `agent`, by `by` (the user's `u-…`, or `dev`; an admin's of any agent), with
/// `reason`: the row and its audit entry in one transaction, then applied at once. The kill once it
/// is enforced, or the kill in force (`false`), unchanged.
pub(crate) async fn kill_as(
    state: &AppState,
    agent: &str,
    by: &str,
    reason: &str,
) -> Result<(KillRow, bool), ApiError> {
    let rx = {
        let mut lane = state.kills.lane.lock().await;
        let (who, killer, why) = (agent.to_owned(), by.to_owned(), reason.to_owned());
        let killed = state
            .db
            .run(move |s| s.kill(&who, &killer, &why, now()))
            .await
            .map_err(store_failed)?;
        let row = match killed {
            Killed::Already(row) => return Ok((row, false)),
            Killed::New(row) => row,
        };
        submit_from_page(state, &mut lane, row)
    };
    rx.await
        .map(|row| (row, true))
        .map_err(|_| ApiError::new(Code::Internal, "the kill wasn't applied"))
}

/// The app's lift of `agent`'s kill, by `by`: with `only_own`, only a kill `by` made (a person's
/// lift of their agent); else any kill, a CLI's too (an admin's lift, agents' access). What the
/// store did, once the lift is applied.
pub(crate) async fn lift_as(
    state: &AppState,
    agent: &str,
    by: &str,
    only_own: bool,
) -> Result<Lifted, ApiError> {
    let (lifted, rx) = {
        let mut lane = state.kills.lane.lock().await;
        let (who, lifter) = (agent.to_owned(), by.to_owned());
        let lifted = state
            .db
            .run(move |s| {
                let only = only_own.then_some(lifter.as_str());
                s.lift(&who, &lifter, only, now())
            })
            .await
            .map_err(store_failed)?;
        let Lifted::Lifted { lift, .. } = &lifted else {
            return Ok(lifted);
        };
        let rx = submit_from_page(state, &mut lane, lift.clone());
        (lifted, rx)
    };
    let _ = rx.await;
    Ok(lifted)
}

/// Submits the page's `row`, written under `lane`'s lock, so the poll skips it: it answers once
/// the row is applied.
fn submit_from_page(state: &AppState, lane: &mut Lane, row: KillRow) -> oneshot::Receiver<KillRow> {
    lane.seen.insert(row.seq);
    let (tx, rx) = oneshot::channel();
    submit(state, row, Some(tx));
    rx
}

fn store_failed(e: anyhow::Error) -> ApiError {
    ApiError::store_or(&e, || {
        tracing::error!(error = %format!("{e:#}"), "the kill log failed");
        ApiError::new(Code::Internal, "the kill log can't be written")
    })
}
