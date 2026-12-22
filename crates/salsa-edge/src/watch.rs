//! Watch ids: what the page joins to watch an agent's session,
//! as it joins a person's session.
//!
//! - **An agent's desktop** is watched by its handle (`sh-…`): its watchers attach to the
//!   session's own hub.
//! - **A tty job** of an agent's ssh session is watched by `HANDLE/JOB`, through a watch session
//!   ([`crate::hub::open_watch`]): a person's terminal session on the job's target that follows
//!   the job's output and writes the holder's keys into its stdin. The first `Join` opens it,
//!   concurrent joins make one, and the others share it.
//! - **Who:** a principal one of whose agents owns the session (`agents_api::mine`), and for a
//!   tty job, one who may use its target, or any such principal when the target is the session's
//!   own sandbox target (its owner is the agent, which no person is). An admin watches
//!   any agent's session, and any tty job of one (watching in depth): an admin sets who may use
//!   each target. Anyone else gets what a missing session gets.
//! - **An admin's watch** of an agent that isn't theirs is audited as a person's session's is
//!   (`session.watched`, its owner the agent's principal), at each join.

use std::sync::Arc;

use salsa_control::Principal;
use salsa_control::inventory::TargetKind;

use crate::AppState;
use crate::agent::{Agent, TtyJob};
use crate::hub::{self, Hub};

/// What a watch id names.
pub(crate) enum Watch {
    /// An agent's desktop session.
    Desktop(Arc<Agent>),
    /// One of an agent ssh session's tty jobs, and its target.
    Job(Arc<Agent>, TtyJob, Box<salsa_control::inventory::Target>),
}

/// What `id` names, if `principal` may watch it: an agent desktop session's handle,
/// or `HANDLE/JOB` for one of an agent ssh session's tty jobs, still running, on a target
/// `principal` may use or on the session's own sandbox target.
pub(crate) async fn find(state: &AppState, principal: &Principal, id: &str) -> Option<Watch> {
    find_as(state, principal, id).await.map(|(watch, _)| watch)
}

/// [`find`], and whether `principal` watches it as an admin only (the agent isn't theirs).
async fn find_as(state: &AppState, principal: &Principal, id: &str) -> Option<(Watch, bool)> {
    let (handle, job) = match id.split_once('/') {
        Some((handle, job)) => (handle, Some(job)),
        None => (id, None),
    };
    let crate::agents_api::Watchable { agent, admin } =
        crate::agents_api::watchable(state, principal, handle)
            .await
            .ok()
            .flatten()?;
    let watch = match (job, agent.is_desktop()) {
        (None, true) => Some(Watch::Desktop(agent)),
        (Some(job), false) => {
            // One whose shell has ended has nothing to watch or take over.
            let tty = agent
                .tty_jobs()
                .into_iter()
                .find(|j| j.job == job && !j.ended)?;
            // The person must be able to use the target, as for an `Open`; or it is the
            // session's own sandbox target, whose owner is the agent the
            // person watches for: a hosted app's sandbox, which no person may
            // use, is watched and taken over by the app's user as on any target.
            // An admin, who sets who may use each target, watches a job on any (watching in
            // depth).
            let target = match crate::api::usable_target(state, principal, &agent.target).await {
                Ok(target) => target,
                Err(_) if admin => named_target(state, &agent.target).await?,
                Err(_) => own_sandbox(state, &agent).await?,
            };
            let target = Some(target).filter(|t| t.kind == TargetKind::Ssh)?;
            Some(Watch::Job(agent, tty, Box::new(target)))
        }
        _ => None,
    };
    watch.map(|w| (w, admin))
}

/// Whether `principal` watches `id` as an admin: a person's session that isn't theirs, or an
/// agent's session or tty job of an agent that isn't theirs. Never their own; and whoever joins
/// a session shared with them without being an admin doesn't watch it as one. Such a watch may
/// be unlisted where the server allows it (invisible monitoring: `[admin] unlisted_watch`, which
/// [`crate::tickets::may_watch_unlisted`] checks), an admin's of a shared session too: a share
/// lets nobody watch unseen. A person's join of it steps up ([`join_steps_up`]).
pub(crate) async fn watches_as_admin(state: &AppState, principal: &Principal, id: &str) -> bool {
    match crate::live_api::watches(state, principal, id).await {
        // `watches` admits the owner, and an admin for anyone else's.
        Some(hub) => hub.owner() != principal.id(),
        None => find_as(state, principal, id)
            .await
            .is_some_and(|(_, admin)| admin),
    }
}

/// Whether a person's join of `id` steps up (step-up for recordings and live monitoring): they
/// watch it as an admin ([`watches_as_admin`]), and its owner didn't let them in. A session
/// shared with them ([`crate::live_api::shared_watch`]: they may use its target) joins unasked,
/// as it does for anyone it is shared with; an `unlisted` join of it is an admin's alone, and
/// asks.
pub(crate) async fn join_steps_up(
    state: &AppState,
    principal: &Principal,
    id: &str,
    unlisted: bool,
) -> bool {
    watches_as_admin(state, principal, id).await
        && (unlisted
            || crate::live_api::shared_watch(state, principal, id)
                .await
                .is_none())
}

/// The recording of the session a join of `id` watches, when its id isn't `id`: an agent's
/// session's (its current connection's), which is joined by its handle or `HANDLE/JOB`. A
/// person's session's recording has the session's id.
pub(crate) fn recording_of(state: &AppState, id: &str) -> Option<String> {
    let handle = id.split_once('/').map_or(id, |(handle, _)| handle);
    state.agents.by_handle(handle).map(|a| a.session_id())
}

/// A running tty job's watch session, found by its id.
pub(crate) struct WatchSession {
    /// The `HANDLE/JOB` its watchers join.
    pub(crate) name: String,
    pub(crate) hub: Hub,
}

/// The running tty job's watch session whose id, its recording's, is `id` (its `Joined` names
/// it): one of this node's agents', whose watchers its hub serves.
pub(crate) fn by_recording(state: &AppState, id: &str) -> Option<WatchSession> {
    state.agents.all().into_iter().find_map(|agent| {
        let (job, hub) = agent.watch_recording(id)?;
        let name = format!("{}/{job}", agent.handle);
        Some(WatchSession { name, hub })
    })
}

/// Whether `principal` watches the tty job whose running watch session is recording `id`
/// (skipped lines a watcher reads: `recording_lines`): the job's `HANDLE/JOB`, and whether
/// they watch it as an admin only (the agent isn't theirs). `None` for any other recording, or
/// a job they may not watch.
pub(crate) async fn watcher_of(
    state: &AppState,
    principal: &Principal,
    id: &str,
) -> Option<(String, bool)> {
    let WatchSession { name, .. } = by_recording(state, id)?;
    let (_, admin) = find_as(state, principal, &name).await?;
    Some((name, admin))
}

/// The target named `name` in the inventory, if there is one.
async fn named_target(state: &AppState, name: &str) -> Option<salsa_control::inventory::Target> {
    let name = name.to_owned();
    state.db.run(move |s| s.target(&name)).await.ok()?
}

/// `agent`'s target if it is a sandbox target `agent`'s principal owns: never another's of that
/// name. The dialer still refuses it once it has expired.
async fn own_sandbox(state: &AppState, agent: &Agent) -> Option<salsa_control::inventory::Target> {
    let name = agent.target.clone();
    let target = state.db.run(move |s| s.target(&name)).await.ok()??;
    target
        .sandbox
        .as_ref()
        .is_some_and(|s| s.owner == agent.principal)
        .then_some(target)
}

/// [`join_hub_as`]'s hub alone.
#[cfg(test)]
pub(crate) async fn join_hub(
    state: &AppState,
    principal: &Principal,
    id: &str,
) -> Result<Hub, String> {
    join_hub_as(state, principal, id).await.map(|(hub, _)| hub)
}

/// An admin's watch of an agent that isn't theirs (watching in depth): the agent whose session
/// its `session.watched` entry names, once the join has attached ([`Self::audit`]).
pub(crate) struct AdminWatch(Arc<Agent>);

impl AdminWatch {
    /// `session.watched` by `principal`, its subject the agent session's id (its recording's);
    /// an unlisted watch's is `session.watched_unlisted`, and the agent's recording marks it
    /// (invisible monitoring).
    pub(crate) fn audit(&self, state: &AppState, principal: &Principal, unlisted: bool) {
        let agent = &self.0;
        let session = agent.session_id();
        let event =
            crate::live_api::watched(agent.principal.clone(), agent.target.clone(), unlisted);
        state.audit.append(principal.id(), &session, event);
        if unlisted {
            agent.record(crate::calls::Rec {
                kind: salsa_rec::kind::EVENT,
                payload: crate::live_api::watched_mark(principal),
                reply_of: None,
            });
        }
        tracing::info!(%session, watcher = principal.id(), unlisted, "an admin watches an agent's session");
    }
}

/// The hub a `Join` of `id` attaches to: an agent desktop's own; a tty job's watch session,
/// opened by the first join, with `principal` its owner. The error code otherwise:
/// `unknown_session` for what `principal` may not watch, or the watch session's open's.
/// With it, an admin's watch to audit once the join has attached.
pub(crate) async fn join_hub_as(
    state: &AppState,
    principal: &Principal,
    id: &str,
) -> Result<(Hub, Option<AdminWatch>), String> {
    let Some((watch, admin)) = find_as(state, principal, id).await else {
        return Err("unknown_session".into());
    };
    let audited = |agent: &Arc<Agent>| admin.then(|| AdminWatch(agent.clone()));
    match watch {
        Watch::Desktop(agent) => {
            // A suspended desktop resumes first.
            let _live = resumed(&agent).await?;
            let hub = agent
                .desk()
                .map(|d| d.hub().clone())
                .ok_or_else(|| "unknown_session".to_owned())?;
            Ok((hub, audited(&agent)))
        }
        Watch::Job(agent, job, target) => {
            // As does a suspended ssh session, for its tty job's watch.
            let _live = resumed(&agent).await?;
            let hub = watch_session(state, principal, &agent, &job, &target).await?;
            Ok((hub, audited(&agent)))
        }
    }
}

/// `agent`, connected: a person's `Join` resumes a suspended session. One
/// that fails is `unknown_session`, logged `resume failed`.
async fn resumed(agent: &Agent) -> Result<crate::agent::Hold, String> {
    agent.live().await.map_err(|e| {
        tracing::info!(handle = %agent.handle, error = %e.message, "resume failed");
        "unknown_session".to_owned()
    })
}

/// The hub a `Resume` of `id` attaches to: an agent desktop's own, or a tty job's watch session
/// while it runs. `None` otherwise.
pub(crate) async fn resume_hub(state: &AppState, principal: &Principal, id: &str) -> Option<Hub> {
    match find(state, principal, id).await? {
        Watch::Desktop(agent) => agent.desk().map(|d| d.hub().clone()),
        Watch::Job(agent, job, _) => {
            let slot = agent.watch_slot(&job.job);
            let hub = slot.lock().await.clone();
            hub.filter(|h| !h.is_closed())
        }
    }
}

/// A tty job's watch session: the running one, or one opened now. Concurrent
/// callers share one open.
async fn watch_session(
    state: &AppState,
    principal: &Principal,
    agent: &Agent,
    job: &TtyJob,
    target: &salsa_control::inventory::Target,
) -> Result<Hub, String> {
    let slot = agent.watch_slot(&job.job);
    let mut running = slot.lock().await;
    if let Some(hub) = running.as_ref().filter(|h| !h.is_closed()) {
        return Ok(hub.clone());
    }
    // Its shell ended since it was found: the end reaches a watch session that opens from here on
    // (`Agent::job_ended`), not one that would open now.
    if agent.tty_job_ended(&job.job) {
        return Err("unknown_session".into());
    }
    // Logged in as a person's session is: the person's certificate, the target's vaulted
    // password if it names one.
    let password = crate::keys::terminal_password(&state.keys, target)
        .await
        .map_err(str::to_owned)?;
    let websocket = state
        .keys
        .websocket(target)
        .await
        .map_err(|refused| refused.code.to_owned())?;
    let opening = hub::Opening::Terminal {
        target: target.ssh.clone(),
        cols: job.cols,
        rows: job.rows,
        appearance: crate::swp::appearance(None, None),
        policy: target.terminal.clone(),
        prompt_timeout_s: state.config.targets.prompt_timeout_s,
        websocket,
    };
    let certs = crate::certs::CertPlan {
        keys: state.keys.clone(),
        target: target.name.clone(),
        target_owner: target.owner().to_owned(),
        user: target.ssh.user.clone(),
        kind: salsa_ipc::keys::CertKind::Terminal,
        principal: principal.id().to_owned(),
        ttl_s: state.config.targets.cert_ttl_s,
    };
    tracing::info!(handle = %agent.handle, job = %job.job, "opening a watch session");
    let hub = hub::open_watch(hub::WatchSpawn {
        supervisor: state.supervisor.clone(),
        certs,
        opening,
        password,
        linger: state.config.session_linger,
        owner: principal.id().to_owned(),
        recording: crate::recording::Plan {
            spool: crate::recording::spool_dir(&state.config.state_dir),
            policy: state.config.targets.recording.clone(),
            embed_user: None,
            index: Some(crate::recording::Index::of(state)),
        },
        audit: state.audit.clone(),
        lease: agent.lease.clone(),
        handle: agent.handle.clone(),
        job: job.job.clone(),
    })
    .await?;
    agent.lease.add_hub(hub.clone());
    *running = Some(hub.clone());
    Ok(hub)
}
