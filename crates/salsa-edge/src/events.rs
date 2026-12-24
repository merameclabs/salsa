//! The events stream: `GET /api/v1/embed/events`, what an embedder's
//! backend follows to learn what happens to what it started, with no part of Salsa's UI: its
//! sessions started and ended, the confirmations it decides that are pending, and its runs' states.
//!
//! - **Whose:** an event is its owner's, the principal it concerns: a session's opener (a run's
//!   session is its run's owner's, `ru-…/for:sp-…` is `sp-…`'s), a confirmation's approver, a
//!   run's owner. A principal reads only its own; the route is an embedder's, as embed tickets
//!   are (`[embed] principals`), and anything else is `not_found`.
//! - **In the store** (`salsa_control::embed_events`): each node writes what
//!   happens on it, and any node reads what happened on all of them, so a follower whose requests
//!   reach different nodes follows one stream. A node writes its events in the order they happen,
//!   through one queue ([`Events::publish`] never waits for the store), and a read at a node first
//!   waits for what that node had queued before it.
//! - **Followed by `after`**, as `run_events` is: every event has a `seq`, the store's, increasing
//!   over the whole instance, so one principal's are increasing with gaps. The answer has the events
//!   after `after` (all those kept, without it or with 0), or waits up to `wait_ms` for one, and the
//!   `after` to ask with next (the newest `seq` given). A node waits for its own events by being
//!   told, and for another's by looking at the store's newest `seq` every [`LOOK`] while a follower
//!   waits on it.
//! - **Across restarts:** a node's restart ends its sessions and forgets the confirmations held on
//!   it, with no event of their own; so an `after` from before a node's restart, or one the store
//!   never gave (beyond its newest `seq`, or from before the store numbered events), is `missed`,
//!   and the answer has the events from the restart on. The store's `seq`s start at the microsecond
//!   its first node started: above any a server gave when its events were in its memory.
//! - **Kept,** the newest [`salsa_control::embed_events::KEEP`] of each owner's, for the owners that may follow them: service
//!   principals and `--dev`'s `dev`. A person's are never kept: no person reads the stream.
//!   `missed` says that some after `after` are gone: dropped as older than those kept, or lost to
//!   a restart. A follower that reads it reads the state again (`run_list`, and the answer's
//!   `sessions`) and goes on from the answer's `after`.
//! - **`sessions`:** the owner's sessions open now on every node, each as its `session.started`,
//!   in an answer to a request with no `after` (or 0) and in one that says `missed`: where a
//!   backend that keeps who is connected starts, or starts again. It is read in the same snapshot
//!   of the store as the events, so it is the state as of the answer's `after`. A node's restart
//!   ends its sessions: none of them is open after it.
//! - **Each event** is `{seq, at, type, …}`: `session.started` and `session.ended` (`session`,
//!   `kind`, `target`, an agent's `handle`, an embed session's `user`, a run's `run`, and an end's
//!   `reason`), `confirmation.pending` (`approval`, `run`, `target`, `action`, `command`,
//!   `expires_at`), and `run.state` (`run`, `state`, `target`): every member of its type, null
//!   where it doesn't apply (the API's `EmbedEvent`). Its body is sealed in the store with the
//!   instance's key: a held command is the agent's words.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use axum::http::Uri;
use salsa_control::embed_events::{NewEvent, Sessions};
use salsa_control::store::is_passing;
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::db::Db;

/// `embed_events`' longest wait, in milliseconds: `run_events`' own.
pub(crate) const MAX_WAIT_MS: u64 = crate::runs_api::MAX_WAIT_MS;
/// How often a node looks for other nodes' events while a follower waits on it: as often as a
/// parked call looks for another node's decision.
pub(crate) const LOOK: Duration = Duration::from_millis(100);
/// The most events one write takes.
const BATCH: usize = 256;
/// How long the writer waits before it tries again after the store was busy or away.
const RETRY: Duration = Duration::from_millis(500);
/// How long a read waits at least for this node's queued events to be written.
const FLUSH: Duration = Duration::from_secs(2);

/// One event queued: its owner, its members (`at`, `type`, …; the `seq` is the store's), and what
/// it does to the owner's open sessions.
struct Queued {
    owner: String,
    event: Map<String, Value>,
    session: Option<(bool, String)>,
}

/// What the writer, the looker and the readers share.
struct Shared {
    db: Db,
    /// Events queued on this node, and written (or given up on).
    queued: AtomicU64,
    written: watch::Sender<u64>,
    /// The newest `seq` this node knows was given, for followers.
    changed: watch::Sender<u64>,
    /// Followers waiting on this node now.
    waiting: AtomicUsize,
    /// The first of them came: the looker, which sleeps while nobody waits, looks again.
    came: tokio::sync::Notify,
}

/// The edge's events.
pub(crate) struct Events {
    shared: Arc<Shared>,
    tx: mpsc::UnboundedSender<Queued>,
    /// The queue's end, until [`Events::start`] gives it to the writer.
    rx: Mutex<Option<mpsc::UnboundedReceiver<Queued>>>,
}

impl std::fmt::Debug for Events {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Events").finish_non_exhaustive()
    }
}

/// One answer: the events, the `after` to ask with next, whether some were missed, and the
/// sessions open now when the follower starts or starts again.
#[derive(Debug, PartialEq)]
pub(crate) struct Page {
    pub(crate) events: Vec<Value>,
    pub(crate) after: u64,
    pub(crate) missed: bool,
    pub(crate) sessions: Option<Vec<Value>>,
}

/// The principal an actor's events are owned by: a run's (`ru-…/for:OWNER`) is its owner's.
pub(crate) fn owner_of(actor: &str) -> &str {
    match actor.split_once("/for:") {
        Some((run, owner)) if run.starts_with("ru-") => owner,
        _ => actor,
    }
}

/// The run an actor is, if it is one: `ru-…` of `ru-…/for:OWNER`.
pub(crate) fn run_of(actor: &str) -> Option<&str> {
    actor
        .split_once("/for:")
        .map(|(run, _)| run)
        .filter(|run| run.starts_with("ru-"))
}

/// What an owner's event bodies are sealed with: theirs alone.
fn aad(owner: &str) -> Vec<u8> {
    [b"salsa embed event v1\0".as_slice(), owner.as_bytes()].concat()
}

/// Now, in microseconds since the Unix epoch: where a store's `seq`s start (under 2^53 for
/// centuries, so a page's JavaScript reads one whole).
fn now_us() -> i64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(now.as_micros()).unwrap_or(i64::MAX / 2)
}

impl Shared {
    /// The store gave `seq`: the followers waiting here are told, when it is newer than they knew.
    fn given(&self, seq: i64) {
        let seq = u64::try_from(seq).unwrap_or_default();
        self.changed.send_if_modified(|v| {
            let newer = seq > *v;
            *v = (*v).max(seq);
            newer
        });
    }
}

/// A follower waiting on this node, counted while it waits (a request ended early too).
struct Waiting<'a>(&'a AtomicUsize);

impl<'a> Waiting<'a> {
    fn of(shared: &'a Shared) -> Self {
        if shared.waiting.fetch_add(1, Ordering::SeqCst) == 0 {
            shared.came.notify_one();
        }
        Self(&shared.waiting)
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Waits until `n` of this node's events are written, or `deadline`.
async fn written(shared: &Shared, n: u64, deadline: Instant) {
    let mut written = shared.written.subscribe();
    let _ = tokio::time::timeout_at(deadline, written.wait_for(|&w| w >= n)).await;
}

impl Events {
    /// The events of the node whose store is `db`: queued from now, written once
    /// [`Self::start`] has marked the node's start.
    pub(crate) fn on(db: Db) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            shared: Arc::new(Shared {
                db,
                queued: AtomicU64::new(0),
                written: watch::channel(0).0,
                changed: watch::channel(0).0,
                waiting: AtomicUsize::new(0),
                came: tokio::sync::Notify::new(),
            }),
            tx,
            rx: Mutex::new(Some(rx)),
        }
    }

    /// The node's start, before it serves: its open sessions forgotten and its restart marked in
    /// the store, then the queue's writer, and the look for other nodes' events until `stop`.
    pub(crate) async fn start(
        &self,
        stop: tokio_util::sync::CancellationToken,
    ) -> anyhow::Result<()> {
        let Some(rx) = self.rx.lock().unwrap_or_else(|e| e.into_inner()).take() else {
            return Ok(());
        };
        let base = now_us();
        let last = self
            .shared
            .db
            .run(move |s| s.embed_events_start(base))
            .await?;
        self.shared
            .changed
            .send_replace(u64::try_from(last).unwrap_or_default());
        tokio::spawn(write(self.shared.clone(), rx));
        tokio::spawn(look(self.shared.clone(), stop));
        Ok(())
    }

    /// Queues an event of `kind` for `owner`, with `members` (an object, every member of its
    /// kind's, null where it doesn't apply). Nothing for an owner that can't follow the stream.
    pub(crate) fn publish(&self, owner: &str, kind: &str, members: Value) {
        if owner != "dev" && !salsa_control::is_id(owner, "sp-") {
            return;
        }
        let mut event = Map::new();
        event.insert(
            "at".into(),
            salsa_control::store::rfc3339(salsa_control::store::now()).into(),
        );
        event.insert("type".into(), kind.into());
        if let Value::Object(members) = members {
            event.extend(members);
        }
        let session = event
            .get("session")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let session = match kind {
            "session.started" => session.map(|s| (true, s)),
            "session.ended" => session.map(|s| (false, s)),
            _ => None,
        };
        self.shared.queued.fetch_add(1, Ordering::SeqCst);
        let queued = Queued {
            owner: owner.to_owned(),
            event,
            session,
        };
        if self.tx.send(queued).is_err() {
            self.shared.written.send_modify(|w| *w += 1);
        }
    }

    /// Waits until every event queued on this node so far is written, or `deadline`: the
    /// shutdown's, after the audit closed the sessions still open.
    pub(crate) async fn flush(&self, deadline: Instant) {
        let n = self.shared.queued.load(Ordering::SeqCst);
        written(&self.shared, n, deadline).await;
    }

    /// `owner`'s events after `after` (all kept, without it), waiting up to `wait` for one when
    /// there are none.
    pub(crate) async fn after(
        &self,
        owner: &str,
        after: Option<u64>,
        wait: Duration,
    ) -> anyhow::Result<Page> {
        let shared = &self.shared;
        let mut changed = shared.changed.subscribe();
        let deadline = Instant::now() + wait;
        // What this node did before the request is in its answer.
        self.flush(deadline.max(Instant::now() + FLUSH)).await;
        let _waiting = Waiting::of(shared);
        loop {
            let page = self.read(owner, after).await?;
            if !page.events.is_empty() || page.missed {
                return Ok(page);
            }
            if tokio::time::timeout_at(deadline, changed.changed())
                .await
                .is_err()
            {
                return self.read(owner, after).await;
            }
        }
    }

    async fn read(&self, owner: &str, after: Option<u64>) -> anyhow::Result<Page> {
        let o = owner.to_owned();
        let a = after.map(|a| i64::try_from(a).unwrap_or(i64::MAX));
        let read = self
            .shared
            .db
            .run(move |s| s.embed_events_read(&o, a))
            .await?;
        let sealer = self.shared.db.sealer();
        let aad = aad(owner);
        let open = |list: Vec<(i64, Vec<u8>)>| -> Vec<Value> {
            list.into_iter()
                .filter_map(|(seq, sealed)| {
                    let body = sealer.open_bytes(&aad, &sealed);
                    let event =
                        body.and_then(|b| serde_json::from_slice::<Map<String, Value>>(&b).ok());
                    let Some(mut event) = event else {
                        tracing::warn!(
                            seq,
                            "an embed event in the store doesn't open: passed over"
                        );
                        return None;
                    };
                    event.insert("seq".into(), seq.into());
                    Some(Value::Object(event))
                })
                .collect()
        };
        Ok(Page {
            events: open(read.events),
            after: u64::try_from(read.after).unwrap_or_default(),
            missed: read.missed,
            sessions: read.sessions.map(open),
        })
    }
}

/// The queue's writer: its events in order, as many at once as are queued (up to [`BATCH`]),
/// sealed; a store that is busy or away is waited for, as the audit's writer waits.
async fn write(shared: Arc<Shared>, mut rx: mpsc::UnboundedReceiver<Queued>) {
    let sealer = shared.db.sealer();
    while let Some(first) = rx.recv().await {
        let mut batch = vec![first];
        while batch.len() < BATCH {
            match rx.try_recv() {
                Ok(next) => batch.push(next),
                Err(_) => break,
            }
        }
        let n = batch.len() as u64;
        // Each event's owner, sealed body, and what it does to the owner's open sessions.
        type Sealed = (String, Vec<u8>, Option<(bool, String)>);
        let sealed: Arc<Vec<Sealed>> = Arc::new(
            batch
                .into_iter()
                .map(|q| {
                    let body = serde_json::to_vec(&q.event).unwrap_or_default();
                    (
                        q.owner.clone(),
                        sealer.seal_bytes(&aad(&q.owner), &body),
                        q.session,
                    )
                })
                .collect(),
        );
        let mut waited = false;
        loop {
            let these = sealed.clone();
            let appended = shared
                .db
                .run(move |s| {
                    let events: Vec<NewEvent<'_>> = these
                        .iter()
                        .map(|(owner, body, session)| NewEvent {
                            owner,
                            body,
                            sessions: match session {
                                Some((true, s)) => Sessions::Opens(s),
                                Some((false, s)) => Sessions::Ends(s),
                                None => Sessions::Same,
                            },
                        })
                        .collect();
                    s.embed_events_append(&events, now_us())
                })
                .await;
            match appended {
                Ok(seqs) => {
                    if waited {
                        tracing::info!("embed events: writing resumed");
                    }
                    if let Some(&last) = seqs.last() {
                        shared.given(last);
                    }
                }
                Err(e) if is_passing(&e) => {
                    if !waited {
                        tracing::error!(error = %format!("{e:#}"), retrying = true, "embed events: writing failed");
                        waited = true;
                    }
                    tokio::time::sleep(RETRY).await;
                    continue;
                }
                Err(e) => {
                    tracing::error!(error = %format!("{e:#}"), lost = n, "embed events: writing failed");
                }
            }
            break;
        }
        shared.written.send_modify(|w| *w += n);
    }
}

/// While a follower waits on this node, looks at the store's newest `seq` every [`LOOK`], and
/// tells the followers when another node gave a newer one. With no follower it sleeps until the
/// first comes, and looks at once.
async fn look(shared: Arc<Shared>, stop: tokio_util::sync::CancellationToken) {
    let mut tick = tokio::time::interval(LOOK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        if shared.waiting.load(Ordering::SeqCst) == 0 {
            tokio::select! {
                () = stop.cancelled() => return,
                () = shared.came.notified() => {}
            }
            tick.reset_immediately();
            continue;
        }
        tokio::select! {
            () = stop.cancelled() => return,
            _ = tick.tick() => {}
        }
        if shared.waiting.load(Ordering::SeqCst) == 0 {
            continue;
        }
        match shared.db.run(|s| s.embed_events_last()).await {
            Ok(Some(last)) => shared.given(last),
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "embed events: looking at the store")
            }
        }
    }
}

/// `GET /embed/events`' query: `after` and `wait_ms`.
pub(crate) fn query(uri: &Uri) -> Result<(Option<u64>, u64), crate::api::ApiError> {
    let mut after = None;
    let mut wait_ms = None;
    for (name, value) in url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()) {
        let bad = || {
            crate::api::ApiError::invalid(format!(
                "the query takes after (an event's seq) and wait_ms (0 to {MAX_WAIT_MS}), each \
                 once: {name} is wrong"
            ))
        };
        match (name.as_ref(), value.parse::<u64>()) {
            ("after", Ok(n)) if after.is_none() => after = Some(n),
            ("wait_ms", Ok(n)) if n <= MAX_WAIT_MS && wait_ms.is_none() => wait_ms = Some(n),
            _ => return Err(bad()),
        }
    }
    Ok((after, wait_ms.unwrap_or(0)))
}

/// `{events, after, missed, sessions}`.
pub(crate) fn json(page: Page) -> Value {
    json!({
        "events": page.events,
        "after": page.after,
        "missed": page.missed,
        "sessions": page.sessions,
    })
}

/// A started node `name` of the store in `dir`, sealing with the tests' instance key: for tests.
#[cfg(test)]
pub(crate) async fn test_node(dir: &std::path::Path, name: &str) -> Events {
    let db = Db::open(
        salsa_control::store::Location::File(dir.join(salsa_control::store::DB_FILE)),
        name.into(),
        crate::config::STORE_CONNECTIONS,
    )
    .unwrap();
    assert!(db.sealer().set_key(&[7; 32]));
    let events = Events::on(db);
    events
        .start(tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use salsa_control::embed_events::KEEP;

    const A: &str = "sp-00000000000000000000000a";
    const B: &str = "sp-00000000000000000000000b";

    /// The `seq` of each of `page`'s events.
    fn seqs(page: &Page) -> Vec<u64> {
        page.events
            .iter()
            .map(|e| e["seq"].as_u64().unwrap())
            .collect()
    }

    /// `owner`'s newest event's `seq`, once this node wrote what it queued.
    async fn newest(events: &Events, owner: &str) -> u64 {
        let page = events.after(owner, None, Duration::ZERO).await.unwrap();
        *seqs(&page).last().expect("an event")
    }

    #[test]
    fn a_runs_actor_is_its_owners() {
        assert_eq!(owner_of("ru-1/for:sp-2"), "sp-2");
        assert_eq!(run_of("ru-1/for:sp-2"), Some("ru-1"));
        assert_eq!(owner_of("sp-2"), "sp-2");
        assert_eq!(run_of("sp-2"), None);
        assert_eq!(owner_of("dev"), "dev");
    }

    #[tokio::test]
    async fn an_owner_reads_its_own_events_after_a_seq() {
        let dir = tempfile::tempdir().unwrap();
        let events = test_node(dir.path(), "n1").await;
        events.publish(A, "run.state", json!({"run": "ru-1", "state": "starting"}));
        events.publish(B, "run.state", json!({"run": "ru-2", "state": "starting"}));
        events.publish(
            A,
            "session.started",
            json!({"session": "s-1", "user": null}),
        );
        // A person's are never kept.
        events.publish("u-1", "run.state", json!({}));
        let all = events.after(A, None, Duration::ZERO).await.unwrap();
        assert_eq!(all.events.len(), 2);
        let (a1, a3) = (seqs(&all)[0], seqs(&all)[1]);
        assert!(a1 < a3);
        assert_eq!(all.after, a3);
        assert!(!all.missed);
        assert_eq!(all.events[0]["type"], "run.state");
        assert_eq!(all.events[1]["user"], Value::Null, "a null member is kept");
        let next = events.after(A, Some(a1), Duration::ZERO).await.unwrap();
        assert_eq!(seqs(&next), [a3]);
        // Nothing newer: the same after, at once with no wait.
        let none = events.after(A, Some(a3), Duration::ZERO).await.unwrap();
        assert_eq!((none.events.len(), none.after, none.missed), (0, a3, false));
        // Another's are never read.
        let c = events.after("c", None, Duration::ZERO).await.unwrap();
        assert_eq!(c.events.len(), 0);
        assert!(
            events
                .after("u-1", None, Duration::ZERO)
                .await
                .unwrap()
                .events
                .is_empty()
        );
    }

    #[tokio::test]
    async fn a_follower_waits_for_its_next_event() {
        let dir = tempfile::tempdir().unwrap();
        let events = Arc::new(test_node(dir.path(), "n1").await);
        events.publish(A, "run.state", json!({}));
        let after = newest(&events, A).await;
        let follower = {
            let events = events.clone();
            tokio::spawn(async move {
                events
                    .after(A, Some(after), Duration::from_secs(10))
                    .await
                    .unwrap()
            })
        };
        // Another's event doesn't end the wait; its own does.
        tokio::time::sleep(Duration::from_millis(50)).await;
        events.publish(B, "run.state", json!({}));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!follower.is_finished());
        events.publish(A, "run.state", json!({"state": "done"}));
        let page = follower.await.unwrap();
        assert_eq!(page.after, seqs(&page)[0]);
        assert_eq!(page.events[0]["state"], "done");
    }

    #[tokio::test]
    async fn what_was_dropped_or_lost_to_a_restart_is_missed() {
        let dir = tempfile::tempdir().unwrap();
        let events = test_node(dir.path(), "n1").await;
        events.publish(A, "run.state", json!({}));
        let first = newest(&events, A).await;
        for _ in 0..KEEP {
            events.publish(A, "run.state", json!({}));
        }
        let page = events
            .after(A, Some(first - 1), Duration::ZERO)
            .await
            .unwrap();
        assert!(page.missed, "the first was dropped for room");
        assert_eq!(page.events.len(), KEEP);
        let page = events.after(A, Some(first), Duration::ZERO).await.unwrap();
        assert!(!page.missed);
        // The node restarted: what it held is lost, so an after from before is missed, with the
        // events from the restart on.
        drop(events);
        let again = test_node(dir.path(), "n1").await;
        again.publish(A, "run.state", json!({}));
        let seq = newest(&again, A).await;
        let page = again
            .after(A, Some(page.after), Duration::ZERO)
            .await
            .unwrap();
        assert!(page.missed);
        assert_eq!((seqs(&page), page.after), (vec![seq], seq));
        // A store that has no events: an after it never gave is missed, and the answer's after is
        // its newest seq.
        let empty_dir = tempfile::tempdir().unwrap();
        let empty = test_node(empty_dir.path(), "n1").await;
        let page = empty.after(A, Some(500), Duration::ZERO).await.unwrap();
        assert!(page.missed && page.events.is_empty());
        assert!(page.after > 500);
        assert_eq!(
            page.sessions,
            Some(vec![]),
            "a follower that missed gets the sessions"
        );
    }

    /// A restarted server that has given more events than the follower had read
    /// still says `missed`, and skips none of its own.
    #[tokio::test]
    async fn an_after_from_before_a_restart_misses_nothing_new() {
        let dir = tempfile::tempdir().unwrap();
        let old = test_node(dir.path(), "n1").await;
        for _ in 0..6 {
            old.publish(A, "session.started", json!({"session": "s-old"}));
        }
        let after = newest(&old, A).await;
        drop(old);
        // The restarted node gives more events than the follower had read.
        let new = test_node(dir.path(), "n1").await;
        for i in 0..10 {
            new.publish(A, "run.state", json!({"n": i}));
        }
        let all = new.after(A, None, Duration::ZERO).await.unwrap();
        let fresh: Vec<u64> = seqs(&all).into_iter().filter(|&s| s > after).collect();
        assert_eq!(fresh.len(), 10);
        let page = new.after(A, Some(after), Duration::ZERO).await.unwrap();
        assert!(page.missed, "an after from before the restart is missed");
        assert_eq!(
            seqs(&page),
            fresh,
            "every event of the new start, the first too"
        );
        assert_eq!(page.after, *fresh.last().unwrap());
        assert_eq!(
            page.sessions,
            Some(vec![]),
            "the old start's session isn't open"
        );
        // From the answer's after on, nothing is missed.
        let next = new
            .after(A, Some(page.after), Duration::ZERO)
            .await
            .unwrap();
        assert!(!next.missed && next.events.is_empty() && next.sessions.is_none());
        // An after beyond the newest is another store's; one from before the store numbered its
        // events (a server that kept them in its memory) is below its first.
        for other in [page.after + 1_000, 1] {
            let page = new.after(A, Some(other), Duration::ZERO).await.unwrap();
            assert!(page.missed, "{other}");
            assert_eq!(seqs(&page), fresh);
        }
    }

    #[tokio::test]
    async fn a_follower_that_starts_or_missed_gets_the_open_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let events = test_node(dir.path(), "n1").await;
        let started = |s: &str| json!({"session": s, "kind": "terminal", "user": "u"});
        events.publish(A, "session.started", started("s-1"));
        events.publish(A, "session.started", started("s-2"));
        let s2 = newest(&events, A).await;
        events.publish(B, "session.started", started("s-3"));
        let mut ended = started("s-1");
        ended["reason"] = "closed".into();
        events.publish(A, "session.ended", ended);
        let open = |page: &Page| -> Vec<(String, u64)> {
            page.sessions
                .as_ref()
                .expect("sessions")
                .iter()
                .map(|s| {
                    (
                        s["session"].as_str().unwrap().to_owned(),
                        s["seq"].as_u64().unwrap(),
                    )
                })
                .collect()
        };
        let page = events.after(A, None, Duration::ZERO).await.unwrap();
        assert_eq!(
            open(&page),
            [("s-2".to_owned(), s2)],
            "s-1 ended; s-3 is another's"
        );
        assert_eq!(
            page.sessions.as_ref().unwrap()[0]["type"],
            "session.started"
        );
        let zero = events.after(A, Some(0), Duration::ZERO).await.unwrap();
        assert_eq!(open(&zero).len(), 1);
        // Following on: no sessions.
        for after in [page.after, s2] {
            let next = events.after(A, Some(after), Duration::ZERO).await.unwrap();
            assert!(next.sessions.is_none());
        }
        // A follower whose events were dropped for room gets them, as of the answer's after.
        for _ in 0..KEEP {
            events.publish(A, "run.state", json!({}));
        }
        let page = events.after(A, Some(s2), Duration::ZERO).await.unwrap();
        assert!(page.missed);
        assert_eq!(open(&page), [("s-2".to_owned(), s2)]);
    }

    /// Two nodes of one store write one stream. A follower that reads from either
    /// in turn, with the `after` the last answer gave, has every event of both once, in the order
    /// the store gave them, and the sessions open on both; a node's restart ends its own alone.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_follower_that_alternates_nodes_misses_nothing_and_sees_nothing_twice() {
        let dir = tempfile::tempdir().unwrap();
        let one = test_node(dir.path(), "n1").await;
        let two = test_node(dir.path(), "n2").await;
        let start = two.after(A, None, Duration::ZERO).await.unwrap();
        assert!(start.events.is_empty() && !start.missed);
        let mut after = Some(start.after);
        let mut seen: Vec<Value> = Vec::new();
        let follow = |page: Page, after: &mut Option<u64>, seen: &mut Vec<Value>| {
            assert!(!page.missed);
            *after = Some(page.after);
            seen.extend(page.events);
        };
        one.publish(A, "session.started", json!({"session": "s-1"}));
        two.publish(A, "session.started", json!({"session": "s-2"}));
        one.publish(A, "confirmation.pending", json!({"approval": "ap-1"}));
        one.publish(B, "run.state", json!({"run": "ru-b"}));
        let page = two.after(A, after, Duration::ZERO).await.unwrap();
        follow(page, &mut after, &mut seen);
        for i in 0..20 {
            let (writer, reader) = if i % 2 == 0 {
                (&one, &two)
            } else {
                (&two, &one)
            };
            writer.publish(A, "run.state", json!({"run": "ru-1", "n": i}));
            if i == 10 {
                one.publish(A, "session.ended", json!({"session": "s-1"}));
            }
            let page = reader
                .after(A, after, Duration::from_secs(5))
                .await
                .unwrap();
            follow(page, &mut after, &mut seen);
        }
        let all: Vec<u64> = seen.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
        let mut sorted = all.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(all, sorted, "each event once, in order");
        let kinds = |kind: &str| seen.iter().filter(|e| e["type"] == kind).count();
        assert_eq!(kinds("run.state"), 20);
        assert_eq!(kinds("session.started"), 2);
        assert_eq!(kinds("session.ended"), 1);
        assert_eq!(kinds("confirmation.pending"), 1);
        assert!(seen.iter().all(|e| e["run"] != "ru-b"), "B's is B's");
        // The sessions open on both nodes, read at either: s-2 (s-1 ended).
        let open = |page: Page| -> Vec<String> {
            page.sessions
                .unwrap()
                .iter()
                .map(|s| s["session"].as_str().unwrap().to_owned())
                .collect()
        };
        one.publish(A, "session.started", json!({"session": "s-3"}));
        // Written at node 1 (a read at a node waits only for that node's own).
        one.flush(Instant::now() + Duration::from_secs(5)).await;
        let at_two = open(two.after(A, None, Duration::ZERO).await.unwrap());
        assert_eq!(at_two, ["s-2", "s-3"]);
        // Node 1 restarts: its s-3 is no longer open, and an after from before it is missed.
        drop(one);
        let one = test_node(dir.path(), "n1").await;
        let page = two.after(A, after, Duration::ZERO).await.unwrap();
        assert!(page.missed);
        assert_eq!(open(page), ["s-2"]);
        let page = one.after(A, None, Duration::ZERO).await.unwrap();
        let page = two
            .after(A, Some(page.after), Duration::ZERO)
            .await
            .unwrap();
        assert!(!page.missed);
    }

    /// A follower waiting on one node has another node's event soon after it is
    /// written: within a few of the node's looks at the store.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_follower_at_one_node_wakes_for_anothers_event() {
        let dir = tempfile::tempdir().unwrap();
        let one = test_node(dir.path(), "n1").await;
        let two = Arc::new(test_node(dir.path(), "n2").await);
        let after = two.after(A, None, Duration::ZERO).await.unwrap().after;
        let follower = {
            let two = two.clone();
            tokio::spawn(async move {
                two.after(A, Some(after), Duration::from_secs(20))
                    .await
                    .unwrap()
            })
        };
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!(!follower.is_finished());
        let at = Instant::now();
        one.publish(A, "confirmation.pending", json!({"approval": "ap-1"}));
        let page = follower.await.unwrap();
        assert_eq!(page.events[0]["approval"], "ap-1");
        assert!(at.elapsed() < Duration::from_secs(5), "{:?}", at.elapsed());
    }

    /// A held command is the agent's words: its event's body is sealed in the store, never there
    /// in the clear, and another owner's read doesn't have it.
    #[tokio::test]
    async fn an_events_body_is_sealed_in_the_store() {
        const WORDS: &str = "echo the-agents-own-words";
        let dir = tempfile::tempdir().unwrap();
        let events = test_node(dir.path(), "n1").await;
        events.publish(
            A,
            "confirmation.pending",
            json!({"approval": "ap-1", "command": WORDS}),
        );
        events.flush(Instant::now() + Duration::from_secs(5)).await;
        let page = events.after(A, None, Duration::ZERO).await.unwrap();
        assert_eq!(page.events[0]["command"], WORDS);
        assert!(
            events
                .after(B, None, Duration::ZERO)
                .await
                .unwrap()
                .events
                .is_empty()
        );
        for file in std::fs::read_dir(dir.path()).unwrap() {
            let bytes = std::fs::read(file.unwrap().path()).unwrap_or_default();
            assert!(
                !bytes.windows(WORDS.len()).any(|w| w == WORDS.as_bytes()),
                "the command is in the store's files in the clear"
            );
        }
    }
}
