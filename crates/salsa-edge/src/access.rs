//! The access sweep: a running session lasts only as long as its opener may use its target.
//!
//! A session's open checks that its opener may use its target (`usable_target`: a role the target
//! has, or the dev user, or its sandbox's owner). Every [`SWEEP_MS`] while sessions run, the sweep
//! checks each one's opener again against the store as it is now, and ends the sessions whose
//! opener no longer may: an admin took a role from the person or from the target, removed the
//! target, or narrowed a token. A role is checked wherever it changed, in the app, a CLI or
//! another node, since the sweep reads the store, not the requests.
//!
//! - **A person's or an embedder's session** (a hub with an [`Hub::opener`]) ends with
//!   `Closed{access_revoked}`, or `Closed{target_removed}` when its target is gone, which its page
//!   shows (with no Reopen: one can only fail), and its `session.closed` says so. A removal made
//!   through this node's API ends its sessions here at once ([`end_removed`]).
//! - **An agent's session** ends the same way ([`crate::agent::Agents::end_revoked`]): its
//!   `session.closed` says `access_revoked` or `target_removed`, and its next call's
//!   `session_expired` says why.
//! - Turning a person's account off ends their sessions at once with `revoked`, and isn't
//!   this sweep's (`users_api::end_everything_of`).
//! - A store that can't be read ends nothing: the outage model's `store_lost` is for that.
//!
//! Logs `access sweep: sessions ended` (`sessions`, `agent_sessions`).
//!
//! **The login sweep**, in the same pass: an SWP
//! connection a person's browser launched carries its sign-in's id (`ls-…`) from the launch,
//! through the ticket's `login`, to its grant, which holds it in [`Logins`] while it is open.
//! Each pass reads which of those sign-ins the store still has, unexpired
//! (`Store::live_logins`), and closes the connections of every other one with **4004** (signed
//! out): a sign-out, an expiry (`expires_at` passed, whether or not a sweep deleted its row yet),
//! a new sign-in that replaced it, its person turned off; made here, on another node or by
//! `salsa`. A closed connection detaches, as one whose tab closed: its session lingers for a
//! resume by the same person, signed in again (a new sign-in's ticket, the same key), and the
//! page's resume finds itself signed out (`launch_create` 401). Other sign-ins of the same
//! person, in other browsers, go on. Logs `login sweep: connections detached` (`logins`,
//! `connections`).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use salsa_control::Principal;
use salsa_proto::control::CloseReason;

use crate::AppState;
use crate::hub::Hub;

/// How often the sweep checks the running sessions' openers.
pub(crate) const SWEEP_MS: u64 = 1000;

/// Checks the running sessions every [`SWEEP_MS`] until shutdown ([`sweep_once`]).
pub(crate) async fn sweep(state: AppState) {
    let mut tick = tokio::time::interval(Duration::from_millis(SWEEP_MS));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            () = state.shutdown.cancelled() => return,
        }
        sweep_once(&state).await;
        sweep_logins(&state).await;
    }
}

/// The open SWP connections a person's sign-in launched, by its id: what [`sweep_logins`]
/// detaches when the sign-in is gone.
#[derive(Default)]
pub(crate) struct Logins {
    held: Mutex<HashMap<String, HashMap<u64, CancellationToken>>>,
    next: AtomicU64,
}

/// One connection's place in [`Logins`], until it drops: `ended` is cancelled when its sign-in
/// is gone.
pub(crate) struct Held {
    logins: Arc<Logins>,
    login: String,
    n: u64,
    pub(crate) ended: CancellationToken,
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut held = self.logins.held.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(conns) = held.get_mut(&self.login) {
            conns.remove(&self.n);
            if conns.is_empty() {
                held.remove(&self.login);
            }
        }
    }
}

impl Logins {
    /// Holds a connection that `login` launched.
    pub(crate) fn hold(self: &Arc<Self>, login: &str) -> Held {
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        let ended = CancellationToken::new();
        self.held
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(login.to_owned())
            .or_default()
            .insert(n, ended.clone());
        Held {
            logins: self.clone(),
            login: login.to_owned(),
            n,
            ended,
        }
    }

    /// The sign-ins that hold a connection now.
    fn ids(&self) -> HashSet<String> {
        self.held
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect()
    }

    /// Ends the connections `login` launched: how many.
    fn end(&self, login: &str) -> usize {
        let conns = self
            .held
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(login)
            .unwrap_or_default();
        for ended in conns.values() {
            ended.cancel();
        }
        conns.len()
    }
}

/// The login sweep's pass: detaches every connection whose sign-in the store no longer has,
/// unexpired, now. The sign-ins it ended, sorted. A store that can't be read ends nothing.
pub(crate) async fn sweep_logins(state: &AppState) -> Vec<String> {
    let ids = state.logins.ids();
    if ids.is_empty() {
        return Vec::new();
    }
    let asked = ids.clone();
    let live = state
        .db
        .run(move |s| {
            let now = salsa_control::store::now();
            let mut live = s.live_logins(&asked, now)?;
            // A JSON sign-in's id is its own.
            live.extend(s.guacamole_json_live(&asked, now)?);
            Ok(live)
        })
        .await;
    let live = match live {
        Ok(live) => live,
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "login sweep: reading the sign-ins failed");
            return Vec::new();
        }
    };
    let mut gone: Vec<String> = ids.difference(&live).cloned().collect();
    gone.sort();
    let mut connections = 0;
    for login in &gone {
        connections += state.logins.end(login);
    }
    if !gone.is_empty() {
        tracing::info!(
            logins = gone.len(),
            connections,
            "login sweep: connections detached"
        );
    }
    gone
}

/// What the access sweep has read: the store's count of
/// changes to who may use what (`access_changes`) as it last read it, and each opener and target
/// pair whose access it read since. A pass reads the pairs again only when that count moved; a new
/// pair, once. Each running session's access is read again within a [`SWEEP_MS`] of a change,
/// made anywhere, and not otherwise: the count is one row a second.
#[derive(Default)]
pub(crate) struct Swept {
    changes: Option<i64>,
    read: HashSet<(String, String)>,
    /// The count as this node last read it, by the sweep or a run's rights, and when that read
    /// began ([`seen`]).
    seen: Option<(i64, tokio::time::Instant)>,
}

/// The store's count of changes to who may use what as this node last read it, and when that read
/// began: what was read at that count, or later, still holds if the count is the same, as of then.
/// The sweep reads it each second while sessions run.
pub(crate) fn seen(state: &AppState) -> Option<(i64, tokio::time::Instant)> {
    state.swept.lock().unwrap_or_else(|e| e.into_inner()).seen
}

/// Forgets the count this node read ([`seen`]): for a test of what a stale one reads.
#[cfg(test)]
pub(crate) fn forget_seen(state: &AppState) {
    state.swept.lock().unwrap_or_else(|e| e.into_inner()).seen = None;
}

/// The count read as `changes` by a read that began `at` ([`seen`]).
pub(crate) fn saw(state: &AppState, changes: i64, at: tokio::time::Instant) {
    let mut swept = state.swept.lock().unwrap_or_else(|e| e.into_inner());
    if swept.seen.is_none_or(|(_, then)| then <= at) {
        swept.seen = Some((changes, at));
    }
}

/// What one sweep ended: the person's sessions by id and the agent sessions by handle.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Ended {
    pub(crate) sessions: Vec<String>,
    pub(crate) agent_sessions: Vec<String>,
}

/// One pass of [`sweep`]: ends every running session whose opener may no longer use its target.
pub(crate) async fn sweep_once(state: &AppState) -> Ended {
    let hubs: Vec<(String, Hub, Arc<Principal>)> = state
        .sessions
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(_, hub)| !hub.is_closed())
        .filter_map(|(id, hub)| Some((id.clone(), hub.clone(), hub.opener.clone()?)))
        .collect();
    let agents = state.agents.all();
    if hubs.is_empty() && agents.is_empty() {
        return Ended::default();
    }
    // Each opener and target once, however many sessions share them.
    let mut checks: HashMap<(String, String), Principal> = HashMap::new();
    for (_, hub, opener) in &hubs {
        checks
            .entry((opener.id().to_owned(), hub.info.target.clone()))
            .or_insert_with(|| (**opener).clone());
    }
    for agent in &agents {
        if let Some(opener) = agent.opener.get() {
            checks
                .entry((opener.id().to_owned(), agent.target.clone()))
                .or_insert_with(|| opener.clone());
        }
    }
    // Each refused opener and target, with why: the target is gone, or the opener may no longer
    // use it. Every pair when who may use what changed since the last read, else the new ones.
    let (known, mut new): (Option<i64>, Vec<_>) = {
        let swept = state.swept.lock().unwrap_or_else(|e| e.into_inner());
        let new = checks
            .keys()
            .filter(|key| !swept.read.contains(*key))
            .cloned()
            .collect();
        (swept.changes, new)
    };
    new.sort();
    let pairs: Vec<(String, String)> = checks.keys().cloned().collect();
    let at = tokio::time::Instant::now();
    let read = state
        .db
        .run(move |s| {
            if new.is_empty() && known.is_some() {
                let changes = s.access_changes()?;
                if Some(changes) == known {
                    return Ok((changes, None));
                }
            }
            // One read transaction, however many sessions run:
            // on Postgres each read alone would be one of its own.
            s.in_one_read(|s| {
                let changes = s.access_changes()?;
                let all = Some(changes) != known;
                let mut refused = HashMap::new();
                for (key, opener) in checks {
                    if !all && new.binary_search(&key).is_err() {
                        continue;
                    }
                    if s.usable_target(&opener, &key.1)?.is_none() {
                        let why = if s.target(&key.1)?.is_none() {
                            CloseReason::TargetRemoved
                        } else {
                            CloseReason::AccessRevoked
                        };
                        refused.insert(key, why);
                    }
                }
                Ok((changes, Some(refused)))
            })
        })
        .await;
    let refused = match read {
        Ok((changes, read)) => {
            saw(state, changes, at);
            let mut swept = state.swept.lock().unwrap_or_else(|e| e.into_inner());
            // The pairs open now: each read now or before.
            swept.read = pairs.into_iter().collect();
            let Some(refused) = read else {
                return Ended::default();
            };
            swept.changes = Some(changes);
            refused
        }
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "access sweep: reading the targets failed");
            return Ended::default();
        }
    };
    if refused.is_empty() {
        return Ended::default();
    }
    let why = |opener: &Principal, target: &str| {
        refused
            .get(&(opener.id().to_owned(), target.to_owned()))
            .copied()
    };
    let mut ended = Ended::default();
    for (id, hub, opener) in hubs {
        let Some(reason) = why(&opener, &hub.info.target) else {
            continue;
        };
        tracing::info!(session = %id, owner = %hub.owner(), target = %hub.info.target, reason = reason.as_str(), "access sweep: its opener may no longer use its target");
        // A busy hub's queue doesn't hold the others' ends up.
        tokio::spawn(async move { hub.send(crate::hub::Cmd::End(reason)).await });
        ended.sessions.push(id);
    }
    let handles: Vec<(String, CloseReason)> = agents
        .iter()
        .filter_map(|a| Some((a.handle.clone(), why(a.opener.get()?, &a.target)?)))
        .collect();
    state.agents.end_revoked(&handles);
    ended.agent_sessions = handles.into_iter().map(|(h, _)| h).collect();
    tracing::info!(
        sessions = ended.sessions.len(),
        agent_sessions = ended.agent_sessions.len(),
        "access sweep: sessions ended"
    );
    ended
}

/// Ends the sessions on `target` that this node holds, a person's and an agent's, with
/// `target_removed`: an admin removed it here, and the sweep's next pass would say so a second
/// later (and a client target's link, which ends now, `target_closed` first). How many.
pub(crate) async fn end_removed(state: &AppState, target: &str) -> usize {
    let hubs: Vec<Hub> = state
        .sessions
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .filter(|hub| !hub.is_closed() && hub.info.target == target)
        .cloned()
        .collect();
    let n = hubs.len();
    for hub in hubs {
        hub.send(crate::hub::Cmd::End(CloseReason::TargetRemoved))
            .await;
    }
    let handles: Vec<(String, CloseReason)> = state
        .agents
        .all()
        .iter()
        .filter(|a| a.target == target)
        .map(|a| (a.handle.clone(), CloseReason::TargetRemoved))
        .collect();
    state.agents.end_revoked(&handles);
    n + handles.len()
}

/// The opener of a session kept across a restart of the edge, from its record's owner: the dev
/// user, an embedder's service principal (with an embed user), or a person; `None` for any other.
pub(crate) fn opener_of(owner: &str, embed: bool) -> Option<Principal> {
    if owner == "dev" {
        Some(Principal::Dev)
    } else if embed {
        Some(Principal::Service(owner.to_owned()))
    } else if owner.starts_with("u-") {
        Some(Principal::User(owner.to_owned()))
    } else {
        None
    }
}

#[cfg(test)]
#[path = "access_tests.rs"]
mod tests;
