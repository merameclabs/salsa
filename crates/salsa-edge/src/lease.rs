//! The input lease of an agent's session: who acts on it.
//!
//! - **States:** `agent` (the agent acts; the start), `paused` (no one acts), `person` (one
//!   watcher's slot, the **holder**, drives). `pause`, `take_over` and `hand_back` move it from
//!   any state; an op that changes nothing answers the lease as it is, and is no change.
//!   `released` is the holder's slot going (its `Close`, or its watch session's end): the lease
//!   becomes `paused`, its actor the holder's person.
//! - **The epoch** counts the changes: 0 at open, plus 1 for each. A step's E is the epoch when it
//!   was given out ([`crate::mcp::once`] reads it from the cell this lease shares), and an acting
//!   call whose step names another E is refused ([`Lease::check_step`]).
//! - **The agent's calls** ([`Lease::admit`]): while `person`, every call is `control_revoked`
//!   (the caller exempts `wait_event` without a job); while `paused`, acting calls are `paused`.
//! - **The revoke** (the lease leaves `agent`): the desktop's act in progress stops and releases
//!   what it holds before the op answers ([`crate::desktop::Desk::revoke`]). Ops run one at a
//!   time.
//! - **The hand-back's summary** (`human_activity`): who took the lease from the agent and when
//!   (`by`: after the agent's own `request` op, the first person to act after it, or null if none
//!   did), whether a person held it, the holders' presses as the hubs counted them, and on an ssh
//!   session the watched job whose slot held it last. Counts only: never a key or a character.
//! - **Each change** is a `session.lease` audit entry and a `lease` mark in the agent session's
//!   recording, and every hub that has the session's watchers hears of it ([`Cmd::LeaseChanged`]).
//! - **The take-over clipboard**: only the holder's
//!   slot sends text to the desktop's target and gets the target's text, under the target's
//!   policy ([`Lease::holder`]). Once a holder's text reached the target ([`Lease::clipped`]),
//!   the holder's leaving (any change of holder) clears the target's clipboard before the agent
//!   may act again ([`Cmd::HolderLeft`]): the agent and the next person get nothing of it. So
//!   does the session's end while they hold it (the hub's `stop_session`), and a resume
//!   ([`Cmd::Connected`]) what an end that couldn't reach the target left.
//! - **Lease timeouts** (watching in depth): a person who holds the lease and sends none of
//!   their input for the server's `--lease-idle` hands it back on their own, with the op
//!   `timed_out` (a hand-back in all else: the agent's `lease_returned`, the request `done`), its
//!   actor the holder's person. A holder whose slot went is `released` (paused) at
//!   `--session-linger` instead, unless `--lease-idle` is the shorter.
//! - **Edge-restart survival:** an ssh session's record keeps its lease ([`Kept`]), and the edge
//!   that adopts the session takes it on as it was ([`Lease::restore`]): a take-over goes on if its
//!   holder's page resumes its slot within `--session-linger`, else it is `released`.
//! - **Requests for a person**: a session has at most one open
//!   request (`pending` or `taken`). A new one pauses an agent-held lease with the op `request`;
//!   one made while `paused` changes no lease. A `take_over` takes a pending request; a
//!   `hand_back` ends it, `declined` if pending and `done` if taken; a pending one past its
//!   `timeout_ms` is `expired`, and if the lease is still paused by its own `request` op, it goes
//!   back to the agent with the op `expired`; the session's end makes an open one `closed`.
//!   Watchers see the open request's kind and reason with the lease ([`View::asked`]).
//! - **A person's typing hidden from the agent**: a
//!   take-over of a watched tty job while a `login` or `2fa` request is open withholds from the
//!   agent's reads of that job the output it writes while that person holds it (a password's
//!   echo, a code's line). Its start is the job's output size on the target, read before the
//!   take-over is in force, so before any of the person's keys; its end the size read as the
//!   holder leaves, before that change is in force, so before any call of the agent's
//!   ([`Lease::withheld`]). What reaches the job after (the echo of a key pressed with the
//!   hand-back) is the agent's. While the person holds it the range is open: a read withholds all
//!   that follows its start. The adapter shows each withheld byte of a window
//!   as `*`, leaves them out of a screen, and says which it withheld. A read still waiting when
//!   the ranges change (let in before the take-over) is read again as it is answered, with the
//!   ranges as they are then ([`crate::agent::Agent::call`]). The store keeps each range with the
//!   job's record as it opens and as it ends, both before the change is in force, and every read
//!   takes them from there, so every session of the job's run withholds them, on any node and
//!   after a restart.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use salsa_control::store::{now, rfc3339};
use salsa_proto::control::{LeaseState, RequestKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::api::{ApiError, Code};
use crate::hub::{Cmd, Hub};

/// A lease operation, and `released`; `request` (the agent asks for a
/// person) and `expired` (its request expired, and the lease goes back to it); `timed_out`, the
/// hand-back of a holder who sent no input for `--lease-idle` (watching in depth).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    Pause,
    TakeOver,
    HandBack,
    Released,
    Request,
    Expired,
    TimedOut,
}

impl Op {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Pause => "pause",
            Self::TakeOver => "take_over",
            Self::HandBack => "hand_back",
            Self::Released => "released",
            Self::Request => "request",
            Self::Expired => "expired",
            Self::TimedOut => "timed_out",
        }
    }
}

/// A request's state: `pending` and `taken` are open; the rest ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RequestState {
    Pending,
    Taken,
    Done,
    Declined,
    Expired,
    Closed,
}

impl RequestState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Taken => "taken",
            Self::Done => "done",
            Self::Declined => "declined",
            Self::Expired => "expired",
            Self::Closed => "closed",
        }
    }

    fn open(self) -> bool {
        matches!(self, Self::Pending | Self::Taken)
    }
}

/// An agent's request for a person.
#[derive(Debug, Clone)]
pub(crate) struct HumanRequest {
    pub(crate) id: String,
    pub(crate) kind: RequestKind,
    pub(crate) reason: Arc<str>,
    pub(crate) state: RequestState,
    pub(crate) created: i64,
    /// While `pending`: when it expires.
    pub(crate) expires_at: Option<i64>,
    /// The epoch its own `request` op made, if it paused the lease: its expiry gives the lease
    /// back only while the epoch is still that.
    paused_at: Option<u64>,
    /// The agent's principal id: the actor of its `request` and `expired` ops.
    by: String,
}

impl HumanRequest {
    /// REQUEST: exactly `{"id", "kind", "reason", "state", "created", "expires_at"}`.
    pub(crate) fn json(&self) -> Value {
        json!({
            "id": self.id,
            "kind": self.kind.as_str(),
            "reason": &*self.reason,
            "state": self.state.as_str(),
            "created": rfc3339(self.created),
            "expires_at": self.expires_at.map(rfc3339),
        })
    }

    /// `wait_event`'s: `{"id", "kind", "state"}`.
    pub(crate) fn brief(&self) -> Value {
        json!({"id": self.id, "kind": self.kind.as_str(), "state": self.state.as_str()})
    }
}

/// The lease as everyone sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct View {
    pub(crate) state: LeaseState,
    pub(crate) epoch: u64,
    /// The holder's viewer id while `person`.
    pub(crate) holder: Option<String>,
    /// The agent's open request for a person, as watchers see it.
    pub(crate) asked: Option<Asked>,
}

/// An open request's kind and reason, as `Lease` carries them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Asked {
    pub(crate) kind: salsa_proto::control::RequestKind,
    pub(crate) reason: Arc<str>,
}

impl View {
    /// Lease JSON: `{"state", "epoch"}`.
    pub(crate) fn json(&self) -> Value {
        json!({"state": self.state.as_str(), "epoch": self.epoch})
    }
}

/// The holder: a watcher's slot, the person who took it over, and the watched tty job its slot
/// is in (`None` on a desktop).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Holder {
    viewer: String,
    by: String,
    job: Option<String>,
    /// An embed view's: the embedder's user, for whom `by` took it over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    user: Option<String>,
}

/// Since the lease left the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Away {
    /// Who took the lease from the agent: after its own `request`, the first person whose op
    /// changed the lease, or none yet.
    by: Option<String>,
    at: i64,
    took_control: bool,
    job: Option<String>,
}

#[derive(Debug)]
struct Inner {
    state: LeaseState,
    epoch: u64,
    holder: Option<Holder>,
    away: Option<Away>,
    /// The latest hand-back's `human_activity`.
    returned: Option<Value>,
    /// The session's newest request for a person, open or ended.
    request: Option<HumanRequest>,
    /// The output bytes `[from, to)` withheld from the agent, by tty job, in order: `to` is
    /// `u64::MAX` while the person who typed them still holds the job, at most one per job.
    withheld: std::collections::HashMap<String, Vec<(u64, u64)>>,
    /// How many times the lease has left `person`: a hub that hasn't
    /// handled the newest keeps the desktop from the agent's live views until it has.
    returns: u64,
}

impl Inner {
    fn view(&self) -> View {
        View {
            state: self.state,
            epoch: self.epoch,
            holder: self.holder.as_ref().map(|h| h.viewer.clone()),
            asked: self.open_request().map(|r| Asked {
                kind: r.kind,
                reason: r.reason.clone(),
            }),
        }
    }

    fn open_request(&self) -> Option<&HumanRequest> {
        self.request.as_ref().filter(|r| r.state.open())
    }

    /// The tty job whose output a take-over by `holder` withholds from the agent: its watched
    /// job, while the open request is a `login` or `2fa` one.
    fn hides(&self, op: Op, holder: Option<&Holder>) -> Option<String> {
        let asked = self.open_request()?.kind;
        if op != Op::TakeOver || !matches!(asked, RequestKind::Login | RequestKind::TwoFa) {
            return None;
        }
        holder?.job.clone()
    }

    /// Ends `job`'s open withheld range at `end`, its output's size as its holder leaves. Unknown,
    /// it stays open: all the job's later output is withheld.
    fn close_withheld(&mut self, handle: &str, job: &str, end: Result<u64, ApiError>) {
        let open = self
            .withheld
            .get_mut(job)
            .and_then(|r| r.last_mut())
            .filter(|r| r.1 == u64::MAX);
        match (open, end) {
            (Some(open), Ok(end)) => open.1 = end.max(open.0),
            (_, Err(e)) => {
                tracing::warn!(handle, job, error = %e.message, "couldn't read a held job's output size: withholding the rest of it");
            }
            (None, Ok(_)) => {}
        }
    }

    /// The jobs with an open withheld range, and where it starts.
    fn hiding(&self) -> Vec<(String, u64)> {
        self.withheld
            .iter()
            .filter_map(|(job, r)| match r.last() {
                Some(&(from, u64::MAX)) => Some((job.clone(), from)),
                _ => None,
            })
            .collect()
    }

    /// The state and the holder `op` with `holder` leaves the lease in, or `None` when it changes
    /// nothing: a release by a slot that no longer holds it, or a state and holder it has already.
    fn next(&self, op: Op, holder: Option<Holder>) -> Option<(LeaseState, Option<Holder>)> {
        let (state, holder) = match op {
            Op::Pause | Op::Request => (LeaseState::Paused, None),
            Op::HandBack | Op::Expired | Op::TimedOut => (LeaseState::Agent, None),
            Op::TakeOver => (LeaseState::Person, holder),
            Op::Released => {
                // Only the holder's slot releases it, and only while it still holds it.
                let still = matches!(
                    (&self.holder, &holder),
                    (Some(h), Some(r)) if h.viewer == r.viewer
                );
                if !still {
                    return None;
                }
                (LeaseState::Paused, None)
            }
        };
        let same_holder = match (&self.holder, &holder) {
            (None, None) => true,
            (Some(a), Some(b)) => a.viewer == b.viewer,
            _ => false,
        };
        (state != self.state || !same_holder).then_some((state, holder))
    }

    /// The refusal of a call while the agent doesn't hold the lease. While the
    /// pause is the agent's own request's (its `request` op made this
    /// epoch, and the request still waits), it says so: no person paused the session, and the
    /// request's expiry returns it too.
    fn refusal(&self, handle: &str) -> ApiError {
        let own = self.request.as_ref().filter(|r| {
            self.state == LeaseState::Paused
                && r.state == RequestState::Pending
                && r.paused_at == Some(self.epoch)
        });
        match own {
            Some(r) => ApiError::new(
                Code::Paused,
                format!(
                    "session {handle} is paused for your request for a person ({}): call wait_event with only the handle to wait until they hand it back or the request expires",
                    r.id
                ),
            ),
            None => revoked(handle, self.state),
        }
    }
}

/// What [`Lease::request`] answers: the request, whether it is new, and the lease.
#[derive(Debug, Clone)]
pub(crate) struct Requested {
    pub(crate) request: HumanRequest,
    pub(crate) created: bool,
    pub(crate) view: View,
}

/// What the holders pressed since the lease left the agent.
#[derive(Debug, Default)]
struct Counts {
    keys: AtomicU64,
    pointers: AtomicU64,
    pastes: AtomicU64,
}

/// One of the holder's presses that reached the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Press {
    Key,
    Pointer,
    Paste,
}

/// An agent session's lease.
pub(crate) struct Lease {
    handle: String,
    /// The agent session's id: the audit entries' subject. A resume gives it a new one.
    session_id: Mutex<String>,
    audit: Arc<crate::audit::Audit>,
    /// The agent session's records, for its recording.
    records: mpsc::UnboundedSender<crate::calls::Rec>,
    /// A desktop session's state: its act stops at a revoke. A resume gives it a new one.
    desk: Mutex<Option<Arc<crate::desktop::Desk>>>,
    /// The hubs that have the session's watchers: a desktop's own, and a tty job's watch
    /// sessions. A hub that has ended is dropped from it.
    hubs: Mutex<Vec<Hub>>,
    /// The epoch, shared with the session's steps.
    epoch: Arc<AtomicU64>,
    inner: Mutex<Inner>,
    view: watch::Sender<View>,
    counts: Counts,
    /// Ops run one at a time: a revoke completes before the next op begins.
    ops: tokio::sync::Mutex<()>,
    /// `--lease-idle`: how long a holder may send no input before the lease goes back to the
    /// agent; `None` never.
    idle: Option<Duration>,
    /// When the holder's input last reached the session, or the take-over if later.
    touched: Mutex<Instant>,
    /// The session ended: nothing times out after.
    ended: std::sync::atomic::AtomicBool,
    /// A holder's clipboard text reached the target since the target's clipboard was last
    /// cleared: kept here, not in the hub, so that a resumed session's new hub clears it too.
    clipped: std::sync::atomic::AtomicBool,
    /// An ssh session's agent, whose adapter reads a tty job's output size for what is withheld
    /// from it; none on a desktop.
    agent: Mutex<Option<std::sync::Weak<crate::agent::Agent>>>,
    /// The store, where what is withheld from the agent is kept with each job's record, for every
    /// session of the job's run on every node, and after a restart, to read;
    /// none for an edge without one (some tests).
    db: Option<crate::db::Db>,
    /// The agent's marks on a desktop: its watchers draw them, as
    /// they hear of the lease.
    pub(crate) marks: crate::marks::Marks,
}

impl std::fmt::Debug for Lease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lease")
            .field("handle", &self.handle)
            .field("view", &*self.view.borrow())
            .finish_non_exhaustive()
    }
}

/// How long a revoke waits for the act in progress to stop and release.
const REVOKE_WAIT: Duration = Duration::from_secs(1);
/// `ranges` in order and apart: those that overlap or touch made one.
fn joined(mut ranges: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    ranges.sort_unstable();
    let mut out: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());
    for (from, to) in ranges {
        match out.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => out.push((from, to)),
        }
    }
    out
}

/// How long a lease op waits for a tty job's output size, for what is withheld from the agent: a
/// person's take-over isn't held up longer by a target that doesn't answer.
const SIZE_WAIT: Duration = Duration::from_secs(5);

impl Lease {
    pub(crate) fn new(
        handle: String,
        session_id: String,
        audit: Arc<crate::audit::Audit>,
        records: mpsc::UnboundedSender<crate::calls::Rec>,
        epoch: Arc<AtomicU64>,
        idle: Option<Duration>,
        db: Option<crate::db::Db>,
    ) -> Arc<Self> {
        epoch.store(0, Ordering::SeqCst);
        let (view, _) = watch::channel(View {
            state: LeaseState::Agent,
            epoch: 0,
            holder: None,
            asked: None,
        });
        Arc::new(Self {
            handle,
            session_id: Mutex::new(session_id),
            audit,
            records,
            desk: Mutex::default(),
            hubs: Mutex::default(),
            epoch,
            inner: Mutex::new(Inner {
                state: LeaseState::Agent,
                epoch: 0,
                holder: None,
                away: None,
                returned: None,
                request: None,
                withheld: Default::default(),
                returns: 0,
            }),
            view,
            counts: Counts::default(),
            ops: tokio::sync::Mutex::new(()),
            idle,
            touched: Mutex::new(Instant::now()),
            ended: std::sync::atomic::AtomicBool::new(false),
            clipped: std::sync::atomic::AtomicBool::new(false),
            agent: Mutex::default(),
            db,
            marks: crate::marks::Marks::default(),
        })
    }

    /// An ssh session's agent: its adapter reads the sizes of what is withheld from it.
    pub(crate) fn set_agent(&self, agent: &Arc<crate::agent::Agent>) {
        *self.agent.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(agent));
    }

    /// The output bytes of tty job `job` withheld from the agent's reads, in order and apart:
    /// `to` is `u64::MAX` while the person still holds it. The store's, which any session of the
    /// job's run may have kept there, on any node, before a restart too; and this lease's own,
    /// which hold for its session's reads while the store can't be written. A store that can't be
    /// read refuses the read.
    pub(crate) async fn withheld(&self, job: &str) -> Result<Vec<(u64, u64)>, ApiError> {
        let mut ranges = self.inner().withheld.get(job).cloned().unwrap_or_default();
        if let Some(db) = &self.db {
            let name = job.to_owned();
            let kept = db.run(move |s| s.job_withheld(&name)).await.map_err(|e| {
                ApiError::store_or(&e, || {
                    tracing::error!(job, error = %format!("{e:#}"), "reading what is withheld from a job's reads failed");
                    ApiError::new(
                        Code::Internal,
                        "reading what is withheld from the job's output failed",
                    )
                })
            })?;
            ranges.extend(
                kept.into_iter()
                    .map(|(from, to)| (from, to.unwrap_or(u64::MAX))),
            );
        }
        Ok(joined(ranges))
    }

    /// Keeps a change of what is withheld from the agent's reads of `job` with the job's record
    /// (`change`). One that fails is logged: this lease's own ranges still hold for its session,
    /// and a range the store keeps open withholds more, never less.
    async fn keep_withheld<F>(&self, job: &str, change: F)
    where
        F: FnOnce(&mut salsa_control::store::Store) -> anyhow::Result<()> + Send + 'static,
    {
        let Some(db) = &self.db else {
            return;
        };
        if let Err(e) = db.run(change).await {
            tracing::warn!(handle = %self.handle, job, error = %format!("{e:#}"), "couldn't keep what is withheld from the agent with the job's record");
        }
    }

    /// The lease holder resized tty job `job`'s terminal (watching in depth): the agent's session
    /// resizes it on the target, and lists it, and opens its next watch, at `size`.
    pub(crate) fn resize_job(&self, job: &str, size: salsa_ipc::TtySize) {
        let agent = self.agent.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(agent) = agent.and_then(|a| a.upgrade()) {
            agent.resize_tty_job(job, size);
        }
    }

    /// The size of `job`'s output on its target now, by the agent's adapter.
    async fn output_size(&self, job: &str) -> Result<u64, ApiError> {
        let agent = self.agent.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let agent = agent.and_then(|a| a.upgrade()).ok_or_else(|| {
            ApiError::new(Code::Internal, format!("session {} has ended", self.handle))
        })?;
        let job = job.to_owned();
        let size = agent.call(salsa_ipc::JobRequest::Size { job });
        match tokio::time::timeout(SIZE_WAIT, size).await {
            Ok(size) => Ok(size?.next_offset),
            Err(_) => Err(ApiError::new(
                Code::TargetUnavailable,
                format!("the target didn't answer within {} s", SIZE_WAIT.as_secs()),
            )),
        }
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A desktop session's state, whose act a revoke stops: a resumed session's new one starts
    /// under the lease as it is.
    pub(crate) fn set_desk(&self, desk: Arc<crate::desktop::Desk>) {
        {
            let inner = self.inner();
            if inner.state != LeaseState::Agent {
                desk.set_refusal(inner.refusal(&self.handle));
            }
        }
        *self.desk.lock().unwrap_or_else(|e| e.into_inner()) = Some(desk);
    }

    /// The session's new id, at a resume: the subject of its audit entries
    /// from now on.
    pub(crate) fn set_session_id(&self, session_id: &str) {
        *self.session_id.lock().unwrap_or_else(|e| e.into_inner()) = session_id.to_owned();
    }

    fn session_id(&self) -> String {
        self.session_id
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Whether a watcher is attached to one of the session's hubs: its desktop's, or one of its
    /// tty jobs' watch sessions (a page's or a live view's). While one is, the session doesn't
    /// suspend.
    pub(crate) async fn watched(&self) -> bool {
        for hub in self.hubs() {
            if hub.attached().await {
                return true;
            }
        }
        false
    }

    /// Whether a person watches the session in a visible tab (require_observer), by one of its
    /// hubs ([`Hub::observed`]): its desktop's, or one of its tty jobs' watch sessions.
    pub(crate) async fn observed(&self) -> bool {
        for hub in self.hubs() {
            if hub.observed().await {
                return true;
            }
        }
        false
    }

    /// Adds a hub whose watchers hear of the lease's changes.
    pub(crate) fn add_hub(&self, hub: Hub) {
        let mut hubs = self.hubs.lock().unwrap_or_else(|e| e.into_inner());
        hubs.retain(|h| !h.is_closed());
        hubs.push(hub);
    }

    /// The hubs that have the session's watchers, still running: its desktop's, or its tty jobs'
    /// watch sessions.
    pub(crate) fn hubs(&self) -> Vec<Hub> {
        let mut hubs = self.hubs.lock().unwrap_or_else(|e| e.into_inner());
        hubs.retain(|h| !h.is_closed());
        hubs.clone()
    }

    /// The agent's marks changed: every hub that has the session's watchers tells them.
    pub(crate) async fn marks_changed(&self) {
        for hub in self.hubs() {
            hub.send(Cmd::MarksChanged).await;
        }
    }

    /// The agent's session ended: so do the hubs that watch it.
    pub(crate) async fn end_watches(&self) {
        for hub in self.hubs() {
            hub.send(Cmd::Stop).await;
        }
    }

    pub(crate) fn view(&self) -> View {
        self.view.borrow().clone()
    }

    /// The lease's changes, from now on.
    pub(crate) fn subscribe(&self) -> watch::Receiver<View> {
        self.view.subscribe()
    }

    /// Whether the agent holds the lease.
    pub(crate) fn agents(&self) -> bool {
        self.inner().state == LeaseState::Agent
    }

    /// Whether `viewer`'s slot holds the lease.
    pub(crate) fn holds(&self, viewer: &str) -> bool {
        self.inner()
            .holder
            .as_ref()
            .is_some_and(|h| h.viewer == viewer)
    }

    /// The holder's slot and the person who took it over, by the lease's own state (the
    /// clipboard's: a holder's text goes from the take-over, as its input does).
    pub(crate) fn holder(&self) -> Option<(String, String)> {
        self.inner()
            .holder
            .as_ref()
            .map(|h| (h.viewer.clone(), h.by.clone()))
    }

    /// A holder's clipboard text reached the target: the holder's leaving clears it there.
    pub(crate) fn clip(&self) {
        self.clipped.store(true, Ordering::SeqCst);
    }

    /// Whether a holder's text reached the target since the last call: the caller clears it.
    pub(crate) fn clipped(&self) -> bool {
        self.clipped.swap(false, Ordering::SeqCst)
    }

    /// For the hold of the agent's live views: whether a person holds the
    /// lease, and how many times one has handed it back or lost it. Both are the lease's own
    /// state, not [`Self::view`]: a take-over is in force, and its holder's input taken, from
    /// before the act in progress has stopped, and the view says so only after.
    pub(crate) fn hold(&self) -> (bool, u64) {
        let inner = self.inner();
        (inner.state == LeaseState::Person, inner.returns)
    }

    /// The role of `viewer`'s slot under the lease.
    pub(crate) fn role_of(&self, viewer: &str) -> salsa_proto::control::Role {
        if self.holds(viewer) {
            salsa_proto::control::Role::Controller
        } else {
            salsa_proto::control::Role::Viewer
        }
    }

    /// The holder's input reached the session (any of it, a pointer's move too): their
    /// `--lease-idle` starts again.
    pub(crate) fn touch(&self) {
        *self.touched.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }

    fn touched(&self) -> Instant {
        *self.touched.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Counts a holder's press that reached the target.
    pub(crate) fn count(&self, press: Press) {
        let n = match press {
            Press::Key => &self.counts.keys,
            Press::Pointer => &self.counts.pointers,
            Press::Paste => &self.counts.pastes,
        };
        n.fetch_add(1, Ordering::SeqCst);
    }

    /// The check of a call on the session: while `person`, every call is
    /// `control_revoked`; while `paused`, an `acting` one is `paused`.
    pub(crate) fn admit(&self, acting: bool) -> Result<(), ApiError> {
        let inner = self.inner();
        match inner.state {
            LeaseState::Agent => Ok(()),
            LeaseState::Paused if !acting => Ok(()),
            LeaseState::Person | LeaseState::Paused => Err(inner.refusal(&self.handle)),
        }
    }

    /// The check of an acting call's `step`: one whose E isn't the session's epoch is
    /// `precondition_failed`. A call without a step isn't checked.
    pub(crate) fn check_step(&self, step: Option<&str>) -> Result<(), ApiError> {
        let Some(step) = step else { return Ok(()) };
        let e = step.split('.').next().and_then(|e| e.parse::<u64>().ok());
        if e == Some(self.inner().epoch) {
            return Ok(());
        }
        Err(ApiError::new(
            Code::PreconditionFailed,
            format!(
                "step {step} is from before the input lease changed: call wait_event with only the handle for the new step"
            ),
        ))
    }

    /// `pause` or `hand_back` by the person whose principal id is `by`: the lease once the
    /// change is in force.
    pub(crate) async fn op(self: &Arc<Self>, op: Op, by: &str) -> View {
        debug_assert!(matches!(op, Op::Pause | Op::HandBack));
        self.apply(op, by, None).await
    }

    /// The live view's `lease{pause | take_over}`: `pause` by `by` if the
    /// agent holds the lease, else no change. It never takes the lease from a person, ends a
    /// pause, or gives the session back to the agent.
    pub(crate) async fn stop_agent(self: &Arc<Self>, by: &str) -> View {
        let (me, by) = (self.clone(), by.to_owned());
        to_its_end(async move {
            let _turn = me.ops.lock().await;
            if !me.agents() {
                return me.view();
            }
            me.apply_in_turn(Op::Pause, &by, None).await
        })
        .await
    }

    /// `take_over` by `by`, for the watcher slot `viewer`: the lease once the change is in force,
    /// or `precondition_failed` when `viewer` isn't an attached watcher of the session.
    pub(crate) async fn take_over(
        self: &Arc<Self>,
        by: &str,
        viewer: &str,
    ) -> Result<View, ApiError> {
        let mut found = None;
        for hub in self.hubs() {
            if let Some(watcher) = hub.watching(viewer).await {
                found = Some(watcher);
                break;
            }
        }
        let Some(watcher) = found else {
            return Err(ApiError::new(
                Code::PreconditionFailed,
                format!("viewer {viewer} isn't watching session {}", self.handle),
            ));
        };
        // A live view never holds the lease.
        if watcher.live {
            return Err(ApiError::new(
                Code::PreconditionFailed,
                format!(
                    "viewer {viewer} is a live view: take over from Salsa's page, or, for a \
                     view in an embedder's own page, ask for its ticket with \"control\": true \
                     (embed_ticket)"
                ),
            ));
        }
        let job = watcher.job;
        let user = watcher.embed.map(|user| user.to_string());
        self.touch();
        let view = self
            .apply(
                Op::TakeOver,
                by,
                Some(Holder {
                    viewer: viewer.to_owned(),
                    by: by.to_owned(),
                    job,
                    user,
                }),
            )
            .await;
        if view.state == LeaseState::Person {
            self.time_out_idle(view.epoch);
        }
        Ok(view)
    }

    /// Watches the take-over that made `epoch` for its holder's inactivity: once they have sent
    /// nothing for `--lease-idle`, the lease goes back to the agent (`timed_out`). It stops when the
    /// lease changes otherwise, or the session ends or is dropped.
    fn time_out_idle(self: &Arc<Self>, epoch: u64) {
        let Some(idle) = self.idle else { return };
        let lease = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                let due = match lease.upgrade() {
                    Some(me) if me.taken_at(epoch) => me.touched() + idle,
                    _ => return,
                };
                tokio::time::sleep_until(due).await;
                let Some(me) = lease.upgrade() else { return };
                let _turn = me.ops.lock().await;
                if !me.taken_at(epoch) {
                    return;
                }
                if me.touched() + idle > Instant::now() {
                    continue;
                }
                let by = me.inner().holder.as_ref().map(|h| h.by.clone());
                if let Some(by) = by {
                    tracing::info!(handle = %me.handle, epoch, idle_ms = idle.as_millis(), "the lease's holder sent nothing: handing it back");
                    me.apply_in_turn(Op::TimedOut, &by, None).await;
                }
                return;
            }
        });
    }

    /// Whether the take-over that made `epoch` still holds, on a session that hasn't ended.
    fn taken_at(&self, epoch: u64) -> bool {
        let inner = self.inner();
        inner.state == LeaseState::Person
            && inner.epoch == epoch
            && !self.ended.load(Ordering::SeqCst)
    }

    /// `released`: `viewer`'s slot went. If it held the lease, the lease is `paused`, its actor
    /// the holder's person; otherwise nothing changes.
    pub(crate) async fn released(self: &Arc<Self>, viewer: &str) {
        let by = match &self.inner().holder {
            Some(h) if h.viewer == viewer => h.by.clone(),
            _ => return,
        };
        let _ = self
            .apply(
                Op::Released,
                &by,
                Some(Holder {
                    viewer: viewer.to_owned(),
                    by: by.clone(),
                    job: None,
                    user: None,
                }),
            )
            .await;
    }

    /// Applies an op: the table of ops, the revoke, the audit entry, the mark and the hubs.
    /// In a task of its own ([`to_its_end`]): the state changes before the revoke's wait, and
    /// a caller that went away meanwhile must not leave the change unpublished and unaudited.
    async fn apply(self: &Arc<Self>, op: Op, by: &str, holder: Option<Holder>) -> View {
        let (me, by) = (self.clone(), by.to_owned());
        to_its_end(async move {
            let _turn = me.ops.lock().await;
            me.apply_in_turn(op, &by, holder).await
        })
        .await
    }

    /// [`Self::apply`], for a caller that holds the `ops` turn.
    async fn apply_in_turn(&self, op: Op, by: &str, holder: Option<Holder>) -> View {
        // What the op changes is decided in this turn, which every change of the state and the
        // holder takes: what it withholds is kept before it is in force.
        let decided = {
            let inner = self.inner();
            inner.next(op, holder).map(|next| {
                let hides = inner.hides(op, next.1.as_ref());
                (next, hides, inner.hiding())
            })
        };
        let Some(((state, holder), hides, hiding)) = decided else {
            return self.view();
        };
        // What the take-over withholds from the agent starts before it is in force: before any
        // of the person's keys reach the job. Unknown, it is all the job's output. The store has
        // it before then too, for the job's other sessions.
        let mut start = None;
        if let Some(job) = hides
            .as_ref()
            .filter(|j| !hiding.iter().any(|(h, _)| h == *j))
        {
            let size = self.output_size(job).await.unwrap_or_else(|e| {
                tracing::warn!(handle = %self.handle, job, error = %e.message, "couldn't read a held job's output size: withholding all of it");
                0
            });
            let kept = job.clone();
            self.keep_withheld(job, move |s| s.withhold_job_output(&kept, size))
                .await;
            start = Some((job.clone(), size));
        }
        // And it ends before the change too, in this turn: no call of the agent's comes between,
        // whose own output would be withheld with the person's. An end that can't be read leaves
        // it open, here and in the store.
        let mut ends = Vec::new();
        for (job, from) in hiding.iter().filter(|(j, _)| Some(j) != hides.as_ref()) {
            let end = self.output_size(job).await;
            if let Ok(end) = end {
                let (kept, from) = (job.clone(), *from);
                self.keep_withheld(job, move |s| s.end_withheld(&kept, from, end.max(from)))
                    .await;
            }
            ends.push((job.clone(), end));
        }
        // The embedder's user a take-over is for.
        let user = match op {
            Op::TakeOver => holder.as_ref().and_then(|h| h.user.clone()),
            _ => None,
        };
        let (view, refusal, leaving_agent, job, holder_left) = {
            let mut inner = self.inner();
            let leaving_agent = inner.state == LeaseState::Agent;
            // A request's own pause and expiry are the agent's, and a timeout no one's: `by` stays
            // who came first after.
            let persons = !matches!(op, Op::Request | Op::Expired | Op::TimedOut);
            if leaving_agent {
                inner.away = Some(Away {
                    by: persons.then(|| by.to_owned()),
                    at: now(),
                    took_control: false,
                    job: None,
                });
                self.counts.keys.store(0, Ordering::SeqCst);
                self.counts.pointers.store(0, Ordering::SeqCst);
                self.counts.pastes.store(0, Ordering::SeqCst);
            }
            if persons
                && let Some(away) = inner.away.as_mut()
                && away.by.is_none()
            {
                away.by = Some(by.to_owned());
            }
            if let (Some(away), Some(h)) = (inner.away.as_mut(), &holder) {
                away.took_control = true;
                away.job.clone_from(&h.job);
            }
            // The open request follows the person's ops.
            if let Some(r) = inner.request.as_mut().filter(|r| r.state.open()) {
                match (op, r.state) {
                    (Op::TakeOver, RequestState::Pending) => {
                        r.state = RequestState::Taken;
                        r.expires_at = None;
                    }
                    (Op::HandBack, RequestState::Pending) => r.state = RequestState::Declined,
                    (Op::HandBack | Op::TimedOut, RequestState::Taken) => {
                        r.state = RequestState::Done;
                    }
                    _ => {}
                }
            }
            if state == LeaseState::Agent
                && let Some(away) = inner.away.take()
            {
                inner.returned = Some(json!({
                    "by": away.by,
                    "took_control": away.took_control,
                    "revoked_at": rfc3339(away.at),
                    "returned_at": rfc3339(now()),
                    "key_presses": self.counts.keys.load(Ordering::SeqCst),
                    "pointer_presses": self.counts.pointers.load(Ordering::SeqCst),
                    "pastes": self.counts.pastes.load(Ordering::SeqCst),
                    "job": away.job,
                }));
            }
            let job = match op {
                Op::TakeOver => holder.as_ref().and_then(|h| h.job.clone()),
                _ => None,
            };
            if inner.state == LeaseState::Person && state != LeaseState::Person {
                inner.returns += 1;
            }
            let holder_left = inner
                .holder
                .as_ref()
                .is_some_and(|h| holder.as_ref().is_none_or(|n| n.viewer != h.viewer));
            if let Some((job, from)) = start {
                inner
                    .withheld
                    .entry(job)
                    .or_default()
                    .push((from, u64::MAX));
            }
            for (job, end) in ends {
                inner.close_withheld(&self.handle, &job, end);
            }
            inner.state = state;
            inner.epoch += 1;
            inner.holder = holder;
            let epoch = inner.epoch;
            if op == Op::Request
                && let Some(r) = inner.request.as_mut()
            {
                r.paused_at = Some(epoch);
            }
            self.epoch.store(inner.epoch, Ordering::SeqCst);
            (
                inner.view(),
                inner.refusal(&self.handle),
                leaving_agent,
                job,
                holder_left,
            )
        };
        // Kept for the next edge before anyone hears of it (edge-restart survival): a take-over
        // its holder was told of goes on after a kill -9 of this edge that comes after.
        let agent = self.agent.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(agent) = agent.and_then(|a| a.upgrade()) {
            agent.kept().await;
        }
        // The holder's clipboard leaves the target before the agent may act again, or another
        // person's input is taken: the hubs hear it ahead of any input the restore lets in.
        if holder_left {
            for hub in self.hubs() {
                hub.send(Cmd::HolderLeft).await;
            }
        }
        // The desktop's act: refused from now on while the agent doesn't hold the lease, and the
        // one in progress stops and releases what it holds before the op answers.
        let desk = self.desk.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(desk) = desk {
            if view.state == LeaseState::Agent {
                desk.restore();
            } else if leaving_agent {
                desk.revoke(refusal, REVOKE_WAIT).await;
            } else {
                desk.set_refusal(refusal);
            }
        }
        self.view.send_replace(view.clone());
        tracing::info!(
            handle = %self.handle,
            op = op.as_str(),
            state = view.state.as_str(),
            epoch = view.epoch,
            by,
            "lease changed"
        );
        self.audit.append(
            by,
            &self.session_id(),
            salsa_control::audit::Event::SessionLease {
                handle: self.handle.clone(),
                op: op.as_str(),
                state: view.state.as_str(),
                epoch: view.epoch,
                job: job.clone(),
                user,
            },
        );
        let mark = json!({
            "event": "lease", "op": op.as_str(), "state": view.state.as_str(),
            "epoch": view.epoch, "by": by, "job": job,
        });
        let _ = self.records.send(crate::calls::Rec {
            kind: salsa_rec::kind::EVENT,
            payload: mark.to_string().into_bytes(),
            reply_of: None,
        });
        for hub in self.hubs() {
            hub.send(Cmd::LeaseChanged).await;
        }
        view
    }

    /// `request_human` by the agent `by`: the open request, answered again
    /// with nothing changed; or a new one, which pauses an agent-held lease with the op
    /// `request`, and is audited. While a person holds the lease it is `control_revoked`: a person
    /// is already there. That is read in the ops' turn, so no take-over comes between the check
    /// and the request, which would leave a pending request under `person`.
    pub(crate) async fn request(
        self: &Arc<Self>,
        by: &str,
        kind: RequestKind,
        reason: &str,
        timeout_ms: u64,
    ) -> Result<Requested, ApiError> {
        let (me, by, reason) = (self.clone(), by.to_owned(), reason.to_owned());
        to_its_end(async move { me.request_in_task(&by, kind, &reason, timeout_ms).await }).await
    }

    /// [`Self::request`], in its own task.
    async fn request_in_task(
        self: &Arc<Self>,
        by: &str,
        kind: RequestKind,
        reason: &str,
        timeout_ms: u64,
    ) -> Result<Requested, ApiError> {
        let _turn = self.ops.lock().await;
        let (request, agent_holds) = {
            let mut inner = self.inner();
            if inner.state == LeaseState::Person {
                return Err(revoked(&self.handle, LeaseState::Person));
            }
            if let Some(open) = inner.open_request() {
                return Ok(Requested {
                    request: open.clone(),
                    created: false,
                    view: inner.view(),
                });
            }
            let created = now();
            let request = HumanRequest {
                id: crate::random_id::<12>("hr-"),
                kind,
                reason: reason.into(),
                state: RequestState::Pending,
                created,
                expires_at: Some(created + (timeout_ms / 1000) as i64),
                paused_at: None,
                by: by.to_owned(),
            };
            inner.request = Some(request.clone());
            (request, inner.state == LeaseState::Agent)
        };
        tracing::info!(
            handle = %self.handle,
            request = %request.id,
            kind = kind.as_str(),
            timeout_ms,
            "an agent asked for a person"
        );
        self.audit.append(
            by,
            &self.session_id(),
            salsa_control::audit::Event::SessionHumanRequest {
                handle: self.handle.clone(),
                request: request.id.clone(),
                kind: kind.as_str(),
                reason: reason.to_owned(),
                timeout_ms,
            },
        );
        self.expire_after(request.id.clone(), Duration::from_millis(timeout_ms));
        let view = if agent_holds {
            self.apply_in_turn(Op::Request, by, None).await
        } else {
            // No lease change: the watchers hear of the request all the same.
            self.changed().await
        };
        let request = self.inner().request.clone().unwrap_or(request);
        Ok(Requested {
            request,
            created: true,
            view,
        })
    }

    /// The session's newest request, open or ended.
    pub(crate) fn newest_request(&self) -> Option<HumanRequest> {
        self.inner().request.clone()
    }

    /// The open request, if any.
    pub(crate) fn open_request(&self) -> Option<HumanRequest> {
        self.inner().open_request().cloned()
    }

    /// The session ended: an open request is `closed`, no take-over times out, and the agent's
    /// marks are gone.
    pub(crate) fn session_ended(&self) {
        self.ended.store(true, Ordering::SeqCst);
        self.marks.clear();
        let view = {
            let mut inner = self.inner();
            match inner.request.as_mut().filter(|r| r.state.open()) {
                Some(r) => {
                    r.state = RequestState::Closed;
                    r.expires_at = None;
                }
                None => return,
            }
            inner.view()
        };
        self.view.send_replace(view);
    }

    /// Expires request `id` after `wait`, if it is still pending then.
    fn expire_after(self: &Arc<Self>, id: String, wait: Duration) {
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            if let Some(lease) = me.upgrade() {
                lease.expire(&id).await;
            }
        });
    }

    /// Request `id`'s time ran out: if still pending it is `expired`, and the lease goes back to
    /// the agent with the op `expired` if its own `request` op paused it and no op came since.
    pub(crate) async fn expire(&self, id: &str) {
        let _turn = self.ops.lock().await;
        let (gives_back, by) = {
            let mut inner = self.inner();
            let epoch = inner.epoch;
            let paused = inner.state == LeaseState::Paused;
            let Some(r) = inner
                .request
                .as_mut()
                .filter(|r| r.id == id && r.state == RequestState::Pending)
            else {
                return;
            };
            r.state = RequestState::Expired;
            r.expires_at = None;
            (paused && r.paused_at == Some(epoch), r.by.clone())
        };
        tracing::info!(handle = %self.handle, request = id, gives_back, "a request for a person expired");
        if gives_back {
            self.apply_in_turn(Op::Expired, &by, None).await;
        } else {
            self.changed().await;
        }
    }

    /// The lease's view changed without an op (a request's): watchers hear of it.
    async fn changed(&self) -> View {
        let view = self.inner().view();
        self.view.send_replace(view.clone());
        for hub in self.hubs() {
            hub.send(Cmd::LeaseChanged).await;
        }
        view
    }

    /// `wait_event`'s lease form: waits until the agent holds the lease, at most
    /// until `until`. The lease then, and the latest hand-back's summary when the agent holds it.
    pub(crate) async fn wait_returned(&self, until: Instant) -> (View, Option<Value>) {
        let mut rx = self.view.subscribe();
        let _ = tokio::time::timeout_at(until, rx.wait_for(|v| v.state == LeaseState::Agent)).await;
        let inner = self.inner();
        let view = inner.view();
        let summary = (inner.state == LeaseState::Agent)
            .then(|| inner.returned.clone())
            .flatten();
        (view, summary)
    }
}

/// What an ssh session's record keeps of its lease for the next edge (`agent::kept`): its state,
/// epoch and holder, the hand-back's summary so far (its presses as of the newest keep), the
/// newest request, and what is withheld from the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Kept {
    /// `agent`, `paused` or `person`.
    state: String,
    epoch: u64,
    holder: Option<Holder>,
    away: Option<Away>,
    request: Option<KeptRequest>,
    withheld: std::collections::BTreeMap<String, Vec<(u64, u64)>>,
    returns: u64,
    /// The holders' key presses, pointer presses and pastes since the lease left the agent.
    presses: [u64; 3],
}

/// A [`HumanRequest`], as [`Kept`] keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct KeptRequest {
    id: String,
    kind: String,
    reason: String,
    state: RequestState,
    created: i64,
    expires_at: Option<i64>,
    paused_at: Option<u64>,
    by: String,
}

impl Lease {
    /// The lease as an edge started in this one's place takes it on ([`Self::restore`]).
    pub(crate) fn kept(&self) -> Kept {
        let inner = self.inner();
        Kept {
            state: inner.state.as_str().to_owned(),
            epoch: inner.epoch,
            holder: inner.holder.clone(),
            away: inner.away.clone(),
            request: inner.request.as_ref().map(|r| KeptRequest {
                id: r.id.clone(),
                kind: r.kind.as_str().to_owned(),
                reason: r.reason.to_string(),
                state: r.state,
                created: r.created,
                expires_at: r.expires_at,
                paused_at: r.paused_at,
                by: r.by.clone(),
            }),
            withheld: inner
                .withheld
                .iter()
                .map(|(job, ranges)| (job.clone(), ranges.clone()))
                .collect(),
            returns: inner.returns,
            presses: [
                self.counts.keys.load(Ordering::SeqCst),
                self.counts.pointers.load(Ordering::SeqCst),
                self.counts.pastes.load(Ordering::SeqCst),
            ],
        }
    }

    /// Takes on the lease a dead edge kept (edge-restart survival), before anyone acts on the
    /// adopted session: as it was, with nothing audited. A person's take-over goes on: their
    /// watch session's slot is theirs again when their page resumes it within `grace` (a dropped
    /// holder's, `--session-linger`), else it is `released`, and their `--lease-idle` starts
    /// afresh. A pending request expires when it would have. A state it can't read is `paused`:
    /// no one acts until a person says.
    pub(crate) fn restore(self: &Arc<Self>, kept: Kept, grace: Duration) {
        let [keys, pointers, pastes] = kept.presses;
        self.counts.keys.store(keys, Ordering::SeqCst);
        self.counts.pointers.store(pointers, Ordering::SeqCst);
        self.counts.pastes.store(pastes, Ordering::SeqCst);
        let (view, taken, pending) = {
            let mut inner = self.inner();
            inner.state = LeaseState::parse(&kept.state).unwrap_or(LeaseState::Paused);
            inner.epoch = kept.epoch;
            inner.holder = kept.holder.filter(|_| inner.state == LeaseState::Person);
            inner.away = kept.away;
            inner.request = kept.request.and_then(|r| {
                Some(HumanRequest {
                    kind: RequestKind::parse(&r.kind)?,
                    id: r.id,
                    reason: r.reason.into(),
                    state: r.state,
                    created: r.created,
                    expires_at: r.expires_at,
                    paused_at: r.paused_at,
                    by: r.by,
                })
            });
            inner.withheld = kept.withheld.into_iter().collect();
            inner.returns = kept.returns;
            let taken = inner
                .holder
                .as_ref()
                .map(|h| (inner.epoch, h.viewer.clone()));
            let pending = inner
                .request
                .as_ref()
                .filter(|r| r.state == RequestState::Pending)
                .map(|r| (r.id.clone(), r.expires_at.unwrap_or(r.created)));
            (inner.view(), taken, pending)
        };
        self.epoch.store(view.epoch, Ordering::SeqCst);
        self.view.send_replace(view);
        if let Some((epoch, viewer)) = taken {
            self.touch();
            self.time_out_idle(epoch);
            self.release_unless_back(epoch, viewer, grace);
        }
        if let Some((id, expires_at)) = pending {
            let left = u64::try_from(expires_at - now()).unwrap_or(0);
            self.expire_after(id, Duration::from_secs(left));
        }
    }

    /// The restored take-over that made `epoch` is `released` after `grace` unless its holder's
    /// slot `viewer` is attached by then: their page didn't resume it, or no watch session of
    /// theirs was taken on.
    fn release_unless_back(self: &Arc<Self>, epoch: u64, viewer: String, grace: Duration) {
        let lease = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(grace).await;
            let Some(me) = lease.upgrade() else { return };
            if !me.taken_at(epoch) {
                return;
            }
            for hub in me.hubs() {
                if hub.watching(&viewer).await.is_some() {
                    return;
                }
            }
            tracing::info!(handle = %me.handle, viewer, "the lease's holder didn't come back to the restarted edge");
            me.released(&viewer).await;
        });
    }
}

/// Runs a lease op in a task of its own, so that it runs to its end even if its caller is dropped
/// part-way (an HTTP request whose client went away): an op waits, for the act in progress and
/// for the hubs, after it has changed the state.
async fn to_its_end<T: Send + 'static>(op: impl Future<Output = T> + Send + 'static) -> T {
    match tokio::spawn(op).await {
        Ok(done) => done,
        Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
        // The runtime is shutting down, and the caller with it.
        Err(_) => std::future::pending().await,
    }
}

/// The refusal of a call while the lease is `state`.
pub(crate) fn revoked(handle: &str, state: LeaseState) -> ApiError {
    let (code, what) = match state {
        LeaseState::Paused => (Code::Paused, "paused"),
        _ => (Code::ControlRevoked, "taken over"),
    };
    ApiError::new(
        code,
        format!(
            "a person has {what} session {handle}: call wait_event with only the handle to wait until they hand it back"
        ),
    )
}

#[cfg(test)]
#[path = "request_tests.rs"]
mod request_tests;
#[cfg(test)]
#[path = "lease_tests.rs"]
pub(crate) mod tests;
