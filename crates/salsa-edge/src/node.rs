//! The node's outage model at work (`docs/design/reliability-and-scale.md` §2): it keeps the
//! node's view of the store's kill log ([`crate::outage`]), which the kill lane refreshes with
//! each reading that succeeds ([`Node::read`]) and stands for while it waits on the store's
//! writes ([`Node::stand`]), and acts on how old it is.
//!
//! - **Launches, resumes and joins** ask it first ([`Node::fenced`]): past T the node is fenced,
//!   and refuses them, with the reason.
//! - **`locking: fail_closed`:** at T every session's input freezes (`ToAdapter::Lock`, which
//!   the session's page hears as a `locking` notice) and agents' calls are refused
//!   ([`Node::frozen`]); at 2T every session ends, `store_lost`. When the store answers again
//!   before that, input resumes. A session that opens during the freeze (its launch passed the
//!   fence just before T) is frozen as it appears. The lock itself is the adapter's, which can
//!   outlive this edge: the edge that adopts its session lets go at its start ([`start`]),
//!   when it has just read the kill log.
//! - **The lease:** every session ends, `store_lost`, once the view is as old as the lease,
//!   whatever the locking.
//!
//! These duties are the edge's, and no process of their own: the edge is what reads the store
//! and authorizes, so a process beside it could vouch for nothing the edge can't forge, and it
//! would cost the idle server memory it hasn't got (a process of this binary costs about 2.3 MB
//! before it does anything).
//!
//! An edge that wasn't started ([`start`]: a test's state alone) keeps no view: nothing is ever
//! stale ([`Node::default`]).
//!
//! **A pause of the machine** counts: the clock is `CLOCK_BOOTTIME`, and a node that slept
//! through T is fenced. But it decides on a tick that came on time: one that comes late (the
//! process didn't run) decides nothing, so that the kill lane's next reading is taken before
//! anything is frozen or ended for its absence.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

use salsa_ipc::ToAdapter;
use salsa_ipc::pause::boottime;
use salsa_proto::control::CloseReason;

use crate::AppState;
use crate::api::{ApiError, Code};
use crate::outage::{End, Settings, Status, View};

/// How often the node looks at what the view's age means, once the view is within
/// [`TICK_QUIET`] of meaning something new, and for as long as it does.
const TICK: Duration = Duration::from_millis(250);
/// The longest it goes between looks while the view is fresh and nothing is fenced, frozen or
/// ending: the view can't reach T in less than T less its age, so a look that far off (two
/// ticks short) misses nothing. The dev fault, which ages the view at once, rings for a look.
const TICK_QUIET: Duration = Duration::from_secs(5);
/// A tick this late means the process didn't run: it decides nothing.
const TICK_LATE: Duration = Duration::from_secs(1);
/// The SWP error code of a refused launch, resume or join.
pub(crate) const GATEWAY_FENCED: &str = "gateway_fenced";

/// Why a launch, a resume or a join is refused: the node is fenced, its view this old.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Fenced(pub(crate) Duration);

impl Fenced {
    /// What the person or the agent is told.
    pub(crate) fn message(self) -> String {
        format!(
            "this server hasn't been able to read its revocations (the store's kill log) for {} \
             s: it opens, resumes and joins no session until it can",
            self.0.as_secs()
        )
    }

    /// The agent API's refusal: `target_unavailable`, which is retryable, with the reason.
    pub(crate) fn api(self) -> ApiError {
        ApiError::new(Code::TargetUnavailable, self.message())
    }
}

/// The node's view, shared with the paths that ask it.
#[derive(Debug, Default)]
pub(crate) struct Node {
    /// `None` until the edge starts it: nothing is ever stale.
    view: Mutex<Option<View>>,
    /// Rung when the view changes other than by a reading (the dev fault): the node looks at
    /// once.
    changed: tokio::sync::Notify,
}

impl Node {
    fn view(&self) -> std::sync::MutexGuard<'_, Option<View>> {
        self.view.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts keeping the view: the kill log was just read to `applied`.
    fn attach(&self, settings: Settings, applied: i64) {
        *self.view() = Some(View::new(settings, boottime(), applied));
    }

    /// The kill lane read the log to its end, `applied`, just now.
    pub(crate) fn read(&self, applied: i64) {
        if let Some(view) = self.view().as_mut() {
            view.read(boottime(), applied);
        }
    }

    /// The kill lane just found nothing committed to the store since its last reading, and
    /// stands for that for `standing` more (while it waits on the store's writes), or only for
    /// now ([`View::stand`]).
    pub(crate) fn stand(&self, standing: Option<Duration>) {
        if let Some(view) = self.view().as_mut() {
            let now = boottime();
            view.stand(now, standing.map(|more| now + more));
        }
    }

    /// How long until the view, left unread from now, first changes what the node may do.
    fn quiet_for(&self) -> Option<Duration> {
        self.view().as_ref().map(|v| v.quiet_for(boottime()))
    }

    /// What the node may do now; `None` before the edge starts it.
    pub(crate) fn status(&self) -> Option<Status> {
        self.view().as_ref().map(|v| v.status(boottime()))
    }

    /// Why a launch, a resume or a join is refused now, if the node is fenced.
    pub(crate) fn fenced(&self) -> Option<Fenced> {
        self.status().filter(|s| s.fenced).map(|s| Fenced(s.stale))
    }

    /// Whether `locking: fail_closed` holds every action now: an agent's calls are refused with
    /// this, as a person's input is frozen.
    pub(crate) fn frozen(&self) -> Option<Fenced> {
        self.status().filter(|s| s.frozen).map(|s| Fenced(s.stale))
    }

    /// The dev fault (`POST /api/dev/outage`): the view is `age` old and no reading refreshes
    /// it, as with a store that can't be reached; or with `None` readings count again. False
    /// before the edge starts it.
    pub(crate) fn cut(&self, age: Option<Duration>) -> bool {
        match self.view().as_mut() {
            Some(view) => {
                view.cut(boottime(), age);
                self.changed.notify_one();
                true
            }
            None => false,
        }
    }

    /// `GET /api/dev/outage`: the outage model's state, `null` before the edge starts it.
    pub(crate) fn json(&self) -> serde_json::Value {
        let view = self.view();
        let Some(view) = view.as_ref() else {
            return serde_json::Value::Null;
        };
        let (settings, status) = (view.settings(), view.status(boottime()));
        serde_json::json!({
            "locking": settings.locking.as_str(),
            "stale_after_s": settings.stale_after.as_secs(),
            "lease_s": settings.lease.as_secs(),
            "stale_ms": status.stale.as_millis() as u64,
            "fenced": status.fenced,
            "frozen": status.frozen,
            "ending": status.end.is_some(),
            "applied": status.applied,
        })
    }
}

/// Starts the node's outage model: its view is the kill lane's readings, the first of which the
/// edge's start just made.
pub(crate) async fn start(state: &AppState) {
    let settings = state.config.targets.outage.settings();
    state.node.attach(settings, state.kills.applied().await);
    // A session adopted from the edge before this one may still hold that edge's lock: its
    // adapter keeps it, and nothing here would end it. The kill log was just read: let go.
    lock(hubs(state).into_values(), false);
    tokio::spawn(run(state.clone()));
}

/// What the node last acted on.
#[derive(Default)]
struct Acted {
    fenced: bool,
    frozen: bool,
    /// The sessions this freeze has locked, so that each is told once.
    locked: HashSet<String>,
    ending: bool,
}

/// Acts on the view's age, until shutdown: a look every [`TICK`] while the view is near T or
/// past it (or anything is fenced, frozen or ending), and while it is fresh, when no look
/// could find anything, as far apart as the view is from T, [`TICK_QUIET`] at most.
async fn run(state: AppState) {
    let mut last_tick = boottime();
    let mut acted = Acted::default();
    loop {
        // Nothing acted on and the view `left` from meaning anything new: the next look can be
        // that far off, two ticks short, and [`TICK_QUIET`] at most.
        let wait = match state.node.quiet_for() {
            Some(left) if !(acted.fenced || acted.frozen || acted.ending) => {
                left.saturating_sub(TICK * 2).clamp(TICK, TICK_QUIET)
            }
            _ => TICK,
        };
        tokio::select! {
            () = state.shutdown.cancelled() => return,
            () = tokio::time::sleep(wait) => {}
            () = state.node.changed.notified() => {}
        }
        let now = boottime();
        let late = now.saturating_sub(last_tick) >= wait + TICK_LATE;
        last_tick = now;
        // A tick that came late decides nothing: the kill lane reads first.
        if late {
            continue;
        }
        let Some(status) = state.node.status() else {
            return;
        };
        act(&state, &status, &mut acted);
    }
}

/// Acts on a change of what the view's age means.
fn act(state: &AppState, status: &Status, acted: &mut Acted) {
    let stale_s = status.stale.as_secs();
    if status.fenced != acted.fenced {
        acted.fenced = status.fenced;
        if status.fenced {
            tracing::warn!(
                stale_s,
                applied = status.applied,
                "the node is fenced: its view of the kill log is stale; launches, resumes and \
                 joins are refused"
            );
        } else {
            tracing::info!("the fence lifted: the kill log is read again");
        }
    }
    if status.frozen {
        // Each tick while it holds: a session that was opening when the fence came reaches the
        // registry after it, and is frozen too.
        let mut hubs = hubs(state);
        acted.locked.retain(|id| hubs.contains_key(id));
        hubs.retain(|id, _| acted.locked.insert(id.clone()));
        let sessions = lock(hubs.into_values(), true);
        if !acted.frozen || sessions > 0 {
            tracing::warn!(sessions, stale_s, "locking: fail_closed: input frozen");
        }
    } else if acted.frozen {
        acted.locked.clear();
        let sessions = lock(hubs(state).into_values(), false);
        tracing::info!(sessions, "locking: fail_closed: input resumed");
    }
    acted.frozen = status.frozen;
    match status.end {
        Some(end) => {
            // Each tick while it holds: a session that was opening when the fence came ends too.
            let (people, agents) = end_all(state);
            if !acted.ending || people + agents > 0 {
                let why = match end {
                    End::Locked => "locking: fail_closed, twice the staleness allowed",
                    End::Lease => "the authorization lease ran out",
                };
                tracing::error!(
                    people,
                    agents,
                    stale_s,
                    why,
                    "sessions ended: the store is lost"
                );
            }
            acted.ending = true;
        }
        None => acted.ending = false,
    }
}

/// Every running hub of a person's session, by the session's id: the registry's.
fn people(state: &AppState) -> HashMap<String, crate::hub::Hub> {
    let sessions = state.sessions.lock().unwrap_or_else(|e| e.into_inner());
    sessions
        .iter()
        .filter(|(_, hub)| !hub.is_closed())
        .map(|(id, hub)| (id.clone(), hub.clone()))
        .collect()
}

/// Every running hub a person may type into: people's sessions ([`people`]), and those that
/// have an agent's session's watchers, which are in no registry: its desktop's, by the
/// session's handle, and its tty jobs' watch sessions', each by its own id.
fn hubs(state: &AppState) -> HashMap<String, crate::hub::Hub> {
    let mut hubs = people(state);
    for agent in state.agents.all() {
        for hub in agent.lease.hubs() {
            let id = hub.recording().unwrap_or(&agent.handle).to_owned();
            hubs.insert(id, hub);
        }
    }
    hubs
}

/// Freezes or resumes the input of these hubs' sessions: how many.
fn lock(hubs: impl Iterator<Item = crate::hub::Hub>, locked: bool) -> usize {
    let mut n = 0;
    for hub in hubs {
        n += 1;
        // In a task: a hub with a full queue doesn't hold the others' up.
        tokio::spawn(async move { hub.input(ToAdapter::Lock { locked }).await });
    }
    n
}

/// Ends every session, people's and agents', with `store_lost`: how many of each.
fn end_all(state: &AppState) -> (usize, usize) {
    let agents = state.agents.end_all(CloseReason::StoreLost.as_str());
    let hubs = people(state);
    let people = hubs.len();
    for hub in hubs.into_values() {
        tokio::spawn(async move { hub.send(crate::hub::Cmd::End(CloseReason::StoreLost)).await });
    }
    (people, agents)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outage::Locking;

    fn settings(locking: Locking) -> Settings {
        Settings {
            stale_after: Duration::from_secs(60),
            locking,
            lease: Duration::from_secs(3600),
        }
    }

    /// A node refuses launches, resumes and joins once its view is T old, with how long; under
    /// `fail_closed` it freezes too; and a reading lifts both. Before the edge starts it,
    /// nothing is ever stale.
    #[test]
    fn a_fenced_node_refuses_with_the_reason_until_the_log_is_read_again() {
        let node = Node::default();
        assert_eq!((node.fenced(), node.frozen()), (None, None));
        assert!(!node.cut(Some(Duration::ZERO)));
        assert!(node.json().is_null());
        node.read(3);
        assert!(node.status().is_none());

        node.attach(settings(Locking::Lease), 7);
        assert_eq!((node.fenced(), node.frozen()), (None, None));
        let json = node.json();
        assert_eq!(
            (&json["locking"], &json["stale_after_s"], &json["lease_s"]),
            (&"lease".into(), &60.into(), &3600.into())
        );
        assert_eq!(
            (&json["fenced"], &json["applied"]),
            (&false.into(), &7.into())
        );
        // The readings stop for 59 s: nothing yet.
        assert!(node.cut(Some(Duration::from_secs(59))));
        assert_eq!(node.fenced(), None);
        // For T: fenced, with how long; `lease` freezes nothing.
        node.cut(Some(Duration::from_secs(61)));
        let fenced = node.fenced().expect("fenced past T");
        assert_eq!(fenced.0.as_secs(), 61);
        assert_eq!(node.frozen(), None);
        let message = fenced.message();
        assert!(
            message.contains("revocations (the store's kill log) for 61 s"),
            "{message}"
        );
        let refusal = fenced.api();
        assert_eq!(refusal.code, Code::TargetUnavailable);
        assert!(refusal.code.retryable());
        assert_eq!(node.json()["fenced"], true);
        // A reading during the dev fault changes nothing; after it, the fence lifts.
        node.read(8);
        assert!(node.fenced().is_some());
        node.cut(None);
        node.read(8);
        assert_eq!(node.fenced(), None);
        assert_eq!(node.json()["applied"], 8);

        // Under `fail_closed` the fence freezes too.
        let strict = Node::default();
        strict.attach(settings(Locking::FailClosed), 0);
        assert_eq!(strict.frozen(), None);
        strict.cut(Some(Duration::from_secs(60)));
        assert!(strict.frozen().is_some());
        assert_eq!(strict.json()["locking"], "fail_closed");
        assert_eq!(strict.json()["frozen"], true);
        // And at 2T it is ending.
        strict.cut(Some(Duration::from_secs(120)));
        assert_eq!(strict.json()["ending"], true);
    }

    /// The next thing `hub` was sent: a `Lock`, and whether it locks.
    async fn lock_sent(hub: &mut tokio::sync::mpsc::Receiver<crate::hub::Cmd>) -> bool {
        let cmd = tokio::time::timeout(Duration::from_secs(5), hub.recv()).await;
        match cmd.expect("nothing was sent within 5 s") {
            Some(crate::hub::Cmd::Input(message)) => match *message {
                ToAdapter::Lock { locked } => locked,
                other => panic!("not a Lock: {other:?}"),
            },
            _ => panic!("not an input"),
        }
    }

    fn status(frozen: bool) -> Status {
        Status {
            stale: Duration::from_secs(if frozen { 60 } else { 0 }),
            fenced: frozen,
            frozen,
            end: None,
            applied: 0,
        }
    }

    /// `locking: fail_closed` freezes a session that opens during the freeze too: one whose
    /// launch passed the fence just before T reaches the registry only once its target has
    /// answered, which can be after the tick that froze the others. Each session is told once,
    /// and all of them when input resumes.
    #[tokio::test]
    async fn a_session_that_opens_during_the_freeze_is_frozen_too() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::lease::tests::dev_state(dir.path()).await;
        let mut acted = Acted::default();
        let mut first = crate::hub::Hub::register_detached(&state.sessions, "s-first", "dev");
        act(&state, &status(true), &mut acted);
        assert!(lock_sent(&mut first).await);
        // A session that was opening when the fence came is in the registry now.
        let mut late = crate::hub::Hub::register_detached(&state.sessions, "s-late", "dev");
        act(&state, &status(true), &mut acted);
        assert!(lock_sent(&mut late).await);
        // Neither is told again while it lasts: the next thing each hears is the end of it.
        act(&state, &status(true), &mut acted);
        act(&state, &status(false), &mut acted);
        assert!(!lock_sent(&mut first).await);
        assert!(!lock_sent(&mut late).await);
        // And the next freeze starts over.
        act(&state, &status(true), &mut acted);
        assert!(lock_sent(&mut first).await);
        assert!(lock_sent(&mut late).await);
    }

    /// `locking: fail_closed` freezes an agent's desktop too, which isn't in the registry: a
    /// person who has taken it over types no more than on a session of their own.
    #[tokio::test]
    async fn the_freeze_reaches_an_agents_desktop() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::lease::tests::dev_state(dir.path()).await;
        let (_agent, mut played) = state.agents.insert_watched_desk("dev", "desk");
        let mut acted = Acted::default();
        /// The `Lock`s the desktop's adapter was sent since the last look.
        async fn locks(played: &mut crate::hub::testing::PlayedHub) -> Vec<bool> {
            tokio::task::yield_now().await;
            crate::hub::testing::settle(&played.hub).await;
            let mut locks = Vec::new();
            while let Ok(m) = played.adapter.try_recv() {
                if let ToAdapter::Lock { locked } = m {
                    locks.push(locked);
                }
            }
            locks
        }
        act(&state, &status(true), &mut acted);
        assert_eq!(locks(&mut played).await, [true]);
        // Told once while it lasts, and let go when the log is read again.
        act(&state, &status(true), &mut acted);
        act(&state, &status(false), &mut acted);
        assert_eq!(locks(&mut played).await, [false]);
    }

    /// A session adopted from an edge that died while it held the session's input (the lock is
    /// its adapter's, which outlived that edge) is let go at the start: the kill log was just
    /// read, so nothing is frozen.
    #[tokio::test]
    async fn a_start_lets_go_of_the_lock_an_adopted_session_holds() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::lease::tests::dev_state(dir.path()).await;
        let mut adopted = crate::hub::Hub::register_detached(&state.sessions, "s-kept", "dev");
        start(&state).await;
        assert!(!lock_sent(&mut adopted).await);
        assert_eq!(state.node.frozen(), None);
        state.shutdown.cancel();
    }
}
