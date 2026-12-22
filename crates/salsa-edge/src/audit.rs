//! The edge's audit entries: sessions opened and closed, terminal and agent,
//! and recordings played. They go through one queue to one writer task, in the order they happen,
//! so that no session, input or open waits for the store.
//!
//! - **The writer appends what is queued together,** up to [`BATCH`] entries in one transaction:
//!   one commit, so one sync of the disk, for all
//!   that queued up during the last. At an entry a commit the writer fell behind on a store
//!   whose disk syncs 250 times a second, and a stop then lost what it hadn't reached.
//! - **Exactly one `session.closed` per `session.opened`:** the queue keeps the sessions it has
//!   opened, and closes each once. A session whose open failed gets neither.
//! - **A failed append** logs `audit append failed`, and the session goes on: the audit log doesn't
//!   fail closed. When the failure is another process holding `salsa.db`'s write lock past the
//!   busy timeout, or the store being away (Postgres stopped or unreachable),
//!   the entries are tried again every second, and the entries behind them wait, in order: they
//!   are lost only as below. Any other failure is one entry's: the others of its transaction are
//!   appended each alone, and only it is lost.
//! - **At shutdown** ([`Audit::shutdown`]) every session still open gets `session.closed` with
//!   `shutdown`, and what is queued is written within the grace period; what isn't is lost, with
//!   `audit entries lost`. A SIGKILL loses what is queued.
//! - **Refused tries are bounded** ([`Audit::refused`]): a failed
//!   sign-in, a failed step-up and an agent's refused credential. The first try of a run of like
//!   ones (the same kind, actor, address and reason) is written at once, with `tries: 1`; the
//!   others of the next [`RUN_WINDOW`] are only counted, and written as one entry with their count
//!   when it ends (or at shutdown). So a guesser costs at most two entries a minute for each
//!   address and reason, and at most [`MAX_RUNS`] runs are counted at once: a try past them joins
//!   one run of its kind with the address `*` and the reason `many`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use salsa_control::audit::Event;
use salsa_control::store::is_passing;
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

use crate::db::Db;

/// How long the writer waits before it tries an entry again after the store was busy or away.
const BUSY_RETRY: std::time::Duration = std::time::Duration::from_secs(1);

/// The most entries the writer appends in one transaction: the file's write lock is held for
/// their appends (a few milliseconds), and the queue behind them for one commit.
const BATCH: usize = 256;

/// How long a run of like refused tries is counted after its first, before its count is written.
pub(crate) const RUN_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);
/// The most runs of refused tries counted at once.
pub(crate) const MAX_RUNS: usize = 256;
/// The longest reason a refused try's entry keeps, in characters.
const MAX_REASON: usize = 200;

/// What kind of try was refused, and how it was made.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Refused {
    /// `login.failed`: a sign-in, by its method (`oidc` or `passkey`).
    Login(&'static str),
    /// `step_up.failed`.
    StepUp,
    /// `credential.refused`: an agent's credential, by its check (`client`, `dpop`, `token`).
    Credential(&'static str),
}

/// A refused try: its kind, who it named (`anonymous` when no one), the address it came from, and
/// why. Like tries are equal.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Attempt {
    pub(crate) kind: Refused,
    pub(crate) actor: String,
    pub(crate) address: String,
    pub(crate) reason: String,
}

/// The actor of a refused try that named no one.
pub(crate) const ANONYMOUS: &str = "anonymous";

impl Attempt {
    /// Its entry, standing for `tries` tries: the actor, the subject (the address) and the event.
    fn entry(&self, tries: u64) -> (String, String, Event) {
        let (address, reason) = (self.address.clone(), self.reason.clone());
        let event = match self.kind {
            Refused::Login(method) => Event::LoginFailed {
                method,
                address,
                reason,
                tries,
            },
            Refused::StepUp => Event::StepUpFailed {
                reason,
                address,
                tries,
            },
            Refused::Credential(check) => Event::CredentialRefused {
                check,
                reason,
                address,
                tries,
            },
        };
        (self.actor.clone(), self.address.clone(), event)
    }

    /// The run a try joins when [`MAX_RUNS`] are counted: its kind's, from anywhere.
    fn overflow(&self) -> Self {
        Self {
            kind: self.kind.clone(),
            actor: ANONYMOUS.to_owned(),
            address: "*".to_owned(),
            reason: "many".to_owned(),
        }
    }
}

/// The runs of refused tries being counted: each one's tries not yet written.
type Runs = Arc<Mutex<HashMap<Attempt, u64>>>;

/// One entry, waiting for the writer: its actor, its subject, the event, and the Unix seconds
/// when it happened.
type Item = (String, String, Event, i64);

/// A session that opened and hasn't closed: who owns it, and what kind it is; and what its
/// `session.ended` event says of it.
struct Open {
    actor: String,
    kind: &'static str,
    said: serde_json::Value,
}

/// The edge's audit queue.
pub(crate) struct Audit {
    tx: mpsc::UnboundedSender<Item>,
    open: Mutex<Sessions>,
    /// Entries queued and not yet written.
    queued: Arc<AtomicUsize>,
    /// Told whenever the writer finishes an entry.
    written: Arc<Notify>,
    /// Where a session's start and end go too, for its owner to follow.
    events: Arc<crate::events::Events>,
    /// The runs of refused tries being counted.
    runs: Runs,
    /// What each desktop's clipboard gate is given, set once as the edge starts.
    clipboard: std::sync::OnceLock<crate::clipboard::Checks>,
}

impl std::fmt::Debug for Audit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Audit")
            .field("queued", &self.queued.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct Sessions {
    open: HashMap<String, Open>,
    /// Set at shutdown: a session that opens after it is closed at once.
    closed_all: bool,
    /// Since the edge started: sessions opened, by kind, and closed,
    /// by kind and reason.
    opened: HashMap<&'static str, u64>,
    closed: HashMap<(&'static str, String), u64>,
}

/// The sessions' counts the telemetry sends, with no session's own label.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    /// Sessions open now, by kind.
    pub(crate) open: Vec<(&'static str, u64)>,
    /// Sessions opened since the edge started, by kind.
    pub(crate) opened: Vec<(&'static str, u64)>,
    /// Sessions closed since the edge started, by kind and reason.
    pub(crate) closed: Vec<((&'static str, String), u64)>,
}

impl Audit {
    /// Sets what each desktop's clipboard gate is given: once, as the edge
    /// starts.
    pub(crate) fn set_clipboard(&self, checks: crate::clipboard::Checks) {
        let _ = self.clipboard.set(checks);
    }

    /// What a desktop's clipboard gate is given: none before [`Self::set_clipboard`].
    pub(crate) fn clipboard(&self) -> crate::clipboard::Checks {
        self.clipboard.get().cloned().unwrap_or_default()
    }

    /// The queue, and its writer task, which appends to the store through `db`.
    pub(crate) fn start(db: Db, events: Arc<crate::events::Events>) -> Arc<Self> {
        let (tx, mut rx) = mpsc::unbounded_channel::<Item>();
        let queued = Arc::new(AtomicUsize::new(0));
        let written = Arc::new(Notify::new());
        let (count, notify) = (queued.clone(), written.clone());
        tokio::spawn(async move {
            let mut batch = Vec::new();
            while rx.recv_many(&mut batch, BATCH).await > 0 {
                let items = Arc::new(std::mem::take(&mut batch));
                // A failure that isn't the store's being busy or away is one entry's: each alone,
                // so that only that one is lost.
                if append(&db, &items, 0..items.len()).await.is_err() && items.len() > 1 {
                    for i in 0..items.len() {
                        let _ = append(&db, &items, i..i + 1).await;
                    }
                }
                count.fetch_sub(items.len(), Ordering::SeqCst);
                notify.notify_waiters();
            }
        });
        Arc::new(Self {
            tx,
            open: Mutex::new(Sessions::default()),
            queued,
            written,
            events,
            runs: Runs::default(),
            clipboard: std::sync::OnceLock::new(),
        })
    }

    fn push(&self, actor: &str, subject: &str, event: Event) {
        send(&self.tx, &self.queued, actor, subject, event);
    }

    /// A refused try, bounded: written at once when it starts a run of like tries, else counted
    /// into its run, whose count is written when [`RUN_WINDOW`] ends. Its reason is clipped to
    /// [`MAX_REASON`] characters.
    pub(crate) fn refused(&self, mut attempt: Attempt) {
        if let Some((cut, _)) = attempt.reason.char_indices().nth(MAX_REASON) {
            attempt.reason.truncate(cut);
        }
        let mut runs = lock(&self.runs);
        let attempt = if runs.contains_key(&attempt) || runs.len() < MAX_RUNS {
            attempt
        } else {
            attempt.overflow()
        };
        if let Some(count) = runs.get_mut(&attempt) {
            *count += 1;
            return;
        }
        runs.insert(attempt.clone(), 0);
        let (actor, subject, event) = attempt.entry(1);
        self.push(&actor, &subject, event);
        let (all, tx, queued) = (self.runs.clone(), self.tx.clone(), self.queued.clone());
        tokio::spawn(async move {
            tokio::time::sleep(RUN_WINDOW).await;
            let count = lock(&all).remove(&attempt).unwrap_or_default();
            if count > 0 {
                let (actor, subject, event) = attempt.entry(count);
                send(&tx, &queued, &actor, &subject, event);
            }
        });
    }

    fn sessions(&self) -> std::sync::MutexGuard<'_, Sessions> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The sessions' counts now, each list sorted.
    pub(crate) fn counts(&self) -> Counts {
        let sessions = self.sessions();
        let mut open: HashMap<&'static str, u64> = HashMap::new();
        for o in sessions.open.values() {
            *open.entry(o.kind).or_default() += 1;
        }
        let mut counts = Counts {
            open: open.into_iter().collect(),
            opened: sessions.opened.iter().map(|(k, n)| (*k, *n)).collect(),
            closed: sessions
                .closed
                .iter()
                .map(|(k, n)| (k.clone(), *n))
                .collect(),
        };
        counts.open.sort();
        counts.opened.sort();
        counts.closed.sort();
        counts
    }

    /// `session.opened`, when the adapter says `Opened`. `kind` is `terminal` or `agent`;
    /// `handle` is an agent session's.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn opened(
        &self,
        session: &str,
        actor: &str,
        kind: &'static str,
        target: &str,
        ssh_user: &str,
        handle: Option<&str>,
        user: Option<&str>,
    ) {
        let mut sessions = self.sessions();
        *sessions.opened.entry(kind).or_default() += 1;
        self.push(
            actor,
            session,
            Event::SessionOpened {
                kind,
                target: target.to_owned(),
                ssh_user: ssh_user.to_owned(),
                handle: handle.map(str::to_owned),
                user: user.map(str::to_owned),
            },
        );
        if sessions.closed_all {
            *sessions
                .closed
                .entry((kind, "shutdown".into()))
                .or_default() += 1;
            self.push(
                actor,
                session,
                Event::SessionClosed {
                    kind,
                    reason: "shutdown".into(),
                },
            );
        } else {
            // The events stream's: an agent's handle, an embed session's user, a run's id.
            let said = serde_json::json!({
                "session": session,
                "kind": kind,
                "target": target,
                "handle": handle,
                "user": user,
                "run": crate::events::run_of(actor),
            });
            self.events.publish(
                crate::events::owner_of(actor),
                "session.started",
                said.clone(),
            );
            sessions.open.insert(
                session.to_owned(),
                Open {
                    actor: actor.to_owned(),
                    kind,
                    said,
                },
            );
        }
    }

    /// Edge-restart survival (`hub::kept`, `agent::kept`): a session a dead edge opened (a
    /// `terminal`, or an `agent`'s with its handle), whose `session.opened` is in the log, runs on
    /// here: its `session.closed` is this edge's to write, as if it had opened here. Nothing is
    /// written now.
    pub(crate) fn adopted(
        &self,
        session: &str,
        actor: &str,
        kind: &'static str,
        target: &str,
        handle: Option<&str>,
        user: Option<&str>,
    ) {
        let said = serde_json::json!({
            "session": session,
            "kind": kind,
            "target": target,
            "handle": handle,
            "user": user,
            "run": crate::events::run_of(actor),
        });
        self.sessions().open.insert(
            session.to_owned(),
            Open {
                actor: actor.to_owned(),
                kind,
                said,
            },
        );
    }

    /// `session.closed`, once, for a session that opened: why it ended.
    pub(crate) fn closed(&self, session: &str, reason: &str) {
        let mut sessions = self.sessions();
        if let Some(open) = sessions.open.remove(session) {
            *sessions
                .closed
                .entry((open.kind, reason.to_owned()))
                .or_default() += 1;
            crate::flight::closed(session, reason);
            let mut said = open.said;
            said["reason"] = reason.into();
            self.events
                .publish(crate::events::owner_of(&open.actor), "session.ended", said);
            self.push(
                &open.actor,
                session,
                Event::SessionClosed {
                    kind: open.kind,
                    reason: reason.to_owned(),
                },
            );
        }
    }

    /// An entry the edge makes outside sessions: a decision or an approval.
    pub(crate) fn append(&self, actor: &str, subject: &str, event: Event) {
        self.push(actor, subject, event);
    }

    /// `recording.played`: `actor` played the recording, as a cast or as the lines of
    /// the history view.
    pub(crate) fn played(&self, recording: &str, actor: &str, format: &'static str) {
        self.push(actor, recording, Event::RecordingPlayed { format });
    }

    /// Waits until every queued entry is written (tests, and `POST /api/dev/audit`).
    pub(crate) async fn written(&self) {
        loop {
            let written = self.written.notified();
            if self.queued.load(Ordering::SeqCst) == 0 {
                return;
            }
            written.await;
        }
    }

    /// Forgets every session open now, writing nothing: the node that gave
    /// this one up closed them in the log (`node_lost`), and their ends here say nothing more.
    pub(crate) fn forget_open(&self) {
        let forgotten = self.sessions().open.drain().count();
        if forgotten > 0 {
            tracing::info!(
                forgotten,
                "the audit log forgets the sessions another node closed"
            );
        }
    }

    /// Closes every session still open with `shutdown`, then waits until `deadline` for the
    /// queue to be written. Logs what is lost.
    pub(crate) async fn shutdown(&self, deadline: Instant) {
        {
            let mut sessions = self.sessions();
            sessions.closed_all = true;
            let open: Vec<(String, Open)> = sessions.open.drain().collect();
            for (session, open) in open {
                *sessions
                    .closed
                    .entry((open.kind, "shutdown".into()))
                    .or_default() += 1;
                // On the stream too, for a follower that reads it before the server is gone; one
                // that comes back after a restart reads that it missed events, and the sessions
                // open then (none of these).
                let mut said = open.said;
                said["reason"] = "shutdown".into();
                self.events
                    .publish(crate::events::owner_of(&open.actor), "session.ended", said);
                self.push(
                    &open.actor,
                    &session,
                    Event::SessionClosed {
                        kind: open.kind,
                        reason: "shutdown".into(),
                    },
                );
            }
        }
        self.end_runs();
        self.flush(deadline).await;
    }

    /// Writes the count of every run of refused tries now, at shutdown.
    fn end_runs(&self) {
        let runs: Vec<(Attempt, u64)> = lock(&self.runs).drain().collect();
        for (attempt, count) in runs {
            if count > 0 {
                let (actor, subject, event) = attempt.entry(count);
                self.push(&actor, &subject, event);
            }
        }
    }

    /// Waits until `deadline` for the queue to be written. Logs what is lost. At shutdown, after
    /// [`Self::shutdown`] and the connections: what they appended as they closed (a file
    /// transfer the shutdown stopped) is written too.
    pub(crate) async fn flush(&self, deadline: Instant) {
        let drained = tokio::time::timeout_at(deadline, async {
            loop {
                let written = self.written.notified();
                if self.queued.load(Ordering::SeqCst) == 0 {
                    break;
                }
                written.await;
            }
        })
        .await;
        if drained.is_err() {
            let count = self.queued.load(Ordering::SeqCst);
            tracing::error!(count, "audit entries lost");
        }
    }
}

/// Appends `items[range]` in order, in one transaction. While another process holds salsa.db's
/// write lock past the busy timeout, or the store is away, they are tried again, and those behind
/// them wait rather than being lost. Any other failure is returned, with nothing appended; it is
/// logged when it is one entry's, which is then lost.
async fn append(
    db: &Db,
    items: &Arc<Vec<Item>>,
    range: std::ops::Range<usize>,
) -> anyhow::Result<()> {
    let action = items[range.start].2.action();
    let mut waited = false;
    loop {
        let (all, range) = (items.clone(), range.clone());
        let one = range.len() == 1;
        match db.run(move |s| s.audit_append_all(&all[range])).await {
            Ok(()) => {
                if waited {
                    tracing::info!(action, "audit append resumed");
                }
                return Ok(());
            }
            Err(e) if is_passing(&e) => {
                if !waited {
                    tracing::error!(action, error = %format!("{e:#}"), retrying = true, "audit append failed");
                    waited = true;
                }
                tokio::time::sleep(BUSY_RETRY).await;
            }
            Err(e) => {
                if one {
                    tracing::error!(action, error = %format!("{e:#}"), "audit append failed");
                }
                return Err(e);
            }
        }
    }
}

fn lock(runs: &Runs) -> std::sync::MutexGuard<'_, HashMap<Attempt, u64>> {
    runs.lock().unwrap_or_else(|e| e.into_inner())
}

/// Queues an entry for the writer.
fn send(
    tx: &mpsc::UnboundedSender<Item>,
    queued: &AtomicUsize,
    actor: &str,
    subject: &str,
    event: Event,
) {
    queued.fetch_add(1, Ordering::SeqCst);
    let item = (
        actor.to_owned(),
        subject.to_owned(),
        event,
        salsa_control::store::now(),
    );
    if tx.send(item).is_err() {
        queued.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
#[path = "audit_tests.rs"]
mod tests;
