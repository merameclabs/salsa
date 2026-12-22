//! The live sessions (Live sessions and the audit log): `live_session_list` under `/api/v1/live-sessions`, read by an
//! admin and by a user holding `[recording] auditor_role`, and `admin_live_session_end` under
//! `/api/v1/admin/live-sessions/{id}/end`, an admin's alone.
//!
//! - **What is live:** every running session the edge holds: a person's terminal or desktop (a
//!   hub in the registry, from its adapter's `Opened` until it ends) and an agent's (the agents'
//!   registry, but a suspended one, whose adapter has gone). Each is named by its adapter's
//!   session id, which is its recording's.
//! - **Who reads them:** whoever reads every recording ([`crate::recording::plays`] is `Every`):
//!   `--dev`'s principals, an admin, an auditor. Anyone else is 403, whatever the query.
//! - **Ending one** ([`end`]): a person's session ends with `Closed{ended_by_admin}` to everyone
//!   attached, an agent's as its target going would end it; both are audited as `session.ended`
//!   by the admin, then `session.closed` with `ended_by_admin`.
//! - **Watching one** is a launch's `{"join": WATCH}` ([`watches`]): an admin joins another's
//!   person session as a viewer, named in its participant list, and the join is audited as
//!   `session.watched`. An agent's is watched the same way (watching in depth): its desktop by
//!   its handle, its shell session by its newest running tty job's `HANDLE/JOB` (`watch`), and
//!   the watch view's lease bar takes it over and hands it back ([`crate::watch`]).
//! - **Watching one unlisted** (invisible monitoring): where the server allows it (`[admin]
//!   unlisted_watch`, off by default), an admin's launch of `{"join": WATCH, "unlisted": true}`
//!   joins as above, left out of the session's participant list (and so of its toasts) and of
//!   this list's `participants`; it is audited as `session.watched_unlisted`, and the session's
//!   recording marks it. The list says `unlisted_watch` to a reader who may.
//! - **Sharing one**: a person's `live_session_share`
//!   (`POST /api/v1/live-sessions/{id}/share`, [`share`]) of their own running session, audited
//!   as `session.shared`. Its join link then lets another signed-in user who may use its target
//!   join it as a viewer ([`shared_watch`]), audited as `session.watched` as an admin's is;
//!   anyone else's join is refused as if it didn't exist. The grant is the hub's, and ends with
//!   the session: its node answers every join of it, the relay carrying the launch and the
//!   connection there.

use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::audit::Event;
use salsa_control::nodes::SEEDED_NODE;
use salsa_control::store::rfc3339;
use salsa_proto::control::{CloseReason, Role};
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, Code};
use crate::app_api::{self, no_query, query_params};
use crate::hub::Hub;

/// The reason an admin's end gives (`Closed.reason`, and `session.closed`'s detail).
pub(crate) const ENDED_BY_ADMIN: &str = "ended_by_admin";

/// Whether `principal` reads the live sessions and the audit log: it reads every recording.
pub(crate) async fn reads_all(state: &AppState, principal: &Principal) -> Result<bool, ApiError> {
    let plays = crate::recording::plays(state, principal)
        .await
        .map_err(ApiError::store_failed)?;
    Ok(matches!(plays, crate::recording::Plays::Every))
}

/// 403 unless `principal` reads the live sessions and the audit log.
pub(crate) async fn must_read_all(state: &AppState, principal: &Principal) -> Result<(), ApiError> {
    if reads_all(state, principal).await? {
        Ok(())
    } else {
        Err(ApiError::new(
            Code::Forbidden,
            "only an admin or an auditor reads the live sessions and the audit log",
        ))
    }
}

/// One live session, before it is shown.
struct Live {
    id: String,
    desktop: bool,
    target: String,
    principal: String,
    /// An embed session's user: `who` is `NAME for USER`.
    embed_user: Option<String>,
    /// An agent's session's handle.
    handle: Option<String>,
    /// What a launch's `join` names to watch it: a person's session's id, an agent desktop's
    /// handle, an agent shell session's newest running tty job's `HANDLE/JOB`; `None` for a shell
    /// session with no such job.
    watch: Option<String>,
    started: i64,
    /// Who is attached now, as `LiveSession`'s `participants`: `None` when another node holds it
    /// and didn't say.
    participants: Option<Vec<Value>>,
    /// The node that holds it: this one's name, another's, or [`SEEDED_NODE`].
    node: String,
}

/// `LiveSession`'s `participants`, from a hub's.
fn attached(participants: Vec<(Role, String)>) -> Option<Vec<Value>> {
    Some(
        participants
            .iter()
            .map(|(role, name)| json!({"name": name, "role": role.as_str()}))
            .collect(),
    )
}

/// Every running session, in no order.
fn running(state: &AppState) -> Vec<Live> {
    let hubs: Vec<(String, Hub)> = state
        .sessions
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(_, h)| !h.is_closed())
        .map(|(id, h)| (id.clone(), h.clone()))
        .collect();
    let mut live: Vec<Live> = hubs
        .into_iter()
        .map(|(id, hub)| Live {
            watch: Some(id.clone()),
            id,
            desktop: hub.info.desktop,
            target: hub.info.target.clone(),
            principal: hub.owner().to_owned(),
            embed_user: hub.embed_user().map(str::to_owned),
            handle: None,
            started: hub.info.started,
            participants: attached(hub.info.participants()),
            node: state.identity.name.clone(),
        })
        .collect();
    live.extend(
        state
            .agents
            .all()
            .iter()
            .filter(|a| !a.suspended())
            .map(|a| Live {
                node: state.identity.name.clone(),
                ..agent_live(a)
            }),
    );
    live
}

/// An agent's running session as Live lists it.
fn agent_live(agent: &crate::agent::Agent) -> Live {
    // Its desktop's watchers, or those of its tty jobs' watch sessions (watching in depth).
    let participants = agent
        .lease
        .hubs()
        .iter()
        .flat_map(|h| h.info.participants())
        .collect();
    let watch = if agent.is_desktop() {
        Some(agent.handle.clone())
    } else {
        // Newest first.
        agent
            .tty_jobs()
            .into_iter()
            .find(|j| !j.ended)
            .map(|j| format!("{}/{}", agent.handle, j.job))
    };
    Live {
        watch,
        id: agent.session_id(),
        desktop: agent.is_desktop(),
        target: agent.target.clone(),
        principal: agent.principal.clone(),
        embed_user: None,
        handle: Some(agent.handle.clone()),
        started: agent.created,
        participants: attached(participants),
        node: String::new(),
    }
}

/// The longest a list waits for another node to say who is attached to its sessions.
const PARTICIPANTS_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Who is attached to the sessions of `page` that other nodes hold,
/// and an agent's whether it is a desktop and how it is watched, as each
/// node says over a link ([`crate::relay::participants`]): a page's alone, never
/// the whole list's. A session its node no longer holds is left out; one whose node didn't answer
/// within [`PARTICIPANTS_WAIT`] is listed with its participants unknown (an agent's, a desktop when
/// its target is one, and no watch). This node's and the seeded ones ([`SEEDED_NODE`]) are as
/// they are.
async fn attach(state: &AppState, page: Vec<(String, Live)>) -> Vec<(String, Live)> {
    let me = state.identity.name.as_str();
    let mut by_node: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for (_, l) in &page {
        if l.participants.is_none() && l.node != me && l.node != SEEDED_NODE {
            by_node
                .entry(l.node.clone())
                .or_default()
                .push(l.id.clone());
        }
    }
    let asked = by_node.into_iter().map(|(node, ids)| async move {
        let said = tokio::time::timeout(
            PARTICIPANTS_WAIT,
            crate::relay::participants(state, &node, &ids),
        )
        .await
        .unwrap_or_else(|_| {
            Err(crate::relay::Failed::Unreachable(format!(
                "{node}: no answer within {} s",
                PARTICIPANTS_WAIT.as_secs()
            )))
        });
        match said {
            Ok(held) => (node, Some(held)),
            Err(e) => {
                tracing::warn!(%node, error = %e, "who is attached to another node's sessions is unknown");
                (node, None)
            }
        }
    });
    let mut said: std::collections::HashMap<String, Option<crate::relay::Attached>> =
        futures_util::future::join_all(asked)
            .await
            .into_iter()
            .collect();
    page.into_iter()
        .filter_map(|(key, mut l)| {
            // This node's, a seeded one, or one whose node didn't answer: listed as it is (who
            // is attached unknown, for the last).
            let Some(Some(held)) = said.get_mut(&l.node) else {
                return Some((key, l));
            };
            if l.handle.is_some() {
                let mut agent = held.agents.remove(&l.id)?;
                l.desktop = agent["desktop"].as_bool().unwrap_or(l.desktop);
                l.watch = agent["watch"].as_str().map(str::to_owned);
                if let Value::Array(people) = agent["participants"].take() {
                    l.participants = Some(people);
                }
                return Some((key, l));
            }
            let Value::Array(people) = held.sessions.remove(&l.id)? else {
                return None;
            };
            l.participants = Some(people);
            Some((key, l))
        })
        .collect()
}

/// The sessions the other nodes hold that are up, as the store says, each with its node, and its
/// participants unknown: an agent's a desktop when its target is one. The seeded ones
/// ([`SEEDED_NODE`], `salsa-dev seed`) with no one attached and nothing to watch.
async fn placed_elsewhere(state: &AppState) -> Result<Vec<Live>, ApiError> {
    let me = state.identity.name.clone();
    let (placed, nodes, desktops) = state
        .db
        .run(move |s| {
            let placed = s.sessions_elsewhere(&me)?;
            let mut desktops = std::collections::HashSet::new();
            for p in placed.iter().filter(|p| p.kind == "agent") {
                if !desktops.contains(&p.target)
                    && s.target(&p.target)?
                        .is_some_and(|t| t.kind != salsa_control::inventory::TargetKind::Ssh)
                {
                    desktops.insert(p.target.clone());
                }
            }
            Ok((placed, s.nodes()?, desktops))
        })
        .await
        .map_err(ApiError::store_failed)?;
    let up: std::collections::HashSet<String> = nodes
        .into_iter()
        .filter(|n| !n.gone)
        .map(|n| n.name)
        .chain([SEEDED_NODE.to_owned()])
        .collect();
    Ok(placed
        .into_iter()
        .filter(|p| {
            up.contains(&p.node)
                && match p.kind.as_str() {
                    "terminal" | "desktop" => true,
                    "agent" => p.handle.is_some(),
                    _ => false,
                }
        })
        .map(|p| {
            let agent = p.kind == "agent";
            let seeded = p.node == SEEDED_NODE;
            Live {
                watch: (!agent && !seeded).then(|| p.session.clone()),
                desktop: p.kind == "desktop" || (agent && desktops.contains(&p.target)),
                id: p.session,
                target: p.target,
                principal: p.actor,
                embed_user: p.user,
                handle: p.handle.filter(|_| agent),
                started: p.started,
                participants: seeded.then(Vec::new),
                node: p.node,
            }
        })
        .collect())
}

/// A live session's place in the list: newest first, then by id. Keys of one width order as
/// (newest, id) does.
fn key(l: &Live) -> String {
    format!("{:020}/{}", i64::MAX - l.started.max(0), l.id)
}

/// Who `l` is, as `LiveSession`'s `who`: its principal's name, and an embed session's user.
fn who(l: &Live, names: &std::collections::HashMap<String, String>) -> String {
    let name = names.get(&l.principal).unwrap_or(&l.principal);
    match &l.embed_user {
        Some(user) => format!("{name} for {user}"),
        None => name.clone(),
    }
}

/// `LiveSession`.
fn item(l: &Live, names: &std::collections::HashMap<String, String>) -> Value {
    json!({
        "id": l.id,
        "kind": if l.desktop { "desktop" } else { "terminal" },
        "target": l.target,
        "principal": l.principal,
        "who": who(l, names),
        "handle": l.handle,
        "watch": l.watch,
        "started_at": rfc3339(l.started),
        "participants": l.participants,
    })
}

/// The longest `q` a list takes, in bytes.
const MAX_Q: usize = 128;

/// What a list of the live sessions is filtered by: each one given narrows it.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Filter {
    /// Text found in who, whose (the principal's id), the target, the node or an embed session's
    /// user, without regard to case.
    q: Option<String>,
    /// A desktop's (true) or a terminal's (false).
    desktop: Option<bool>,
    /// An agent's session (true) or a person's (false).
    agent: Option<bool>,
    /// An agent's session that needs a person: a call held for its confirmation, or a request
    /// for a person open.
    needs_person: Option<bool>,
    /// The principal's id.
    person: Option<String>,
    target: Option<String>,
    node: Option<String>,
    /// The one session.
    id: Option<String>,
}

impl Filter {
    /// The filter a list's query gives, its errors put in `errors`.
    fn of<'a>(
        get: impl Fn(&str) -> Option<&'a str>,
        errors: &mut Vec<crate::api::FieldError>,
    ) -> Filter {
        let truth = |name: &str, errors: &mut Vec<crate::api::FieldError>| match get(name) {
            None => None,
            Some("true") => Some(true),
            Some("false") => Some(false),
            Some(_) => {
                errors.push(app_api::query_error(name, "must be true or false"));
                None
            }
        };
        let text = |name: &str, errors: &mut Vec<crate::api::FieldError>| match get(name) {
            None => None,
            Some(v) if v.is_empty() || v.len() > MAX_Q => {
                errors.push(app_api::query_error(
                    name,
                    format!("must be 1–{MAX_Q} bytes"),
                ));
                None
            }
            Some(v) => Some(v.to_owned()),
        };
        let desktop = match get("kind") {
            None => None,
            Some("desktop") => Some(true),
            Some("terminal") => Some(false),
            Some(_) => {
                errors.push(app_api::query_error("kind", "must be terminal or desktop"));
                None
            }
        };
        Filter {
            q: text("q", errors).map(|q| q.to_lowercase()),
            desktop,
            agent: truth("agent", errors),
            needs_person: truth("needs_person", errors),
            person: text("person", errors),
            target: text("target", errors),
            node: text("node", errors),
            id: text("id", errors),
        }
    }

    /// Whether `l` is one this filter lists, but for `q` and `needs_person`.
    fn admits(&self, l: &Live) -> bool {
        let is = |want: &Option<String>, have: &str| want.as_deref().is_none_or(|w| w == have);
        self.desktop.is_none_or(|d| d == l.desktop)
            && self.agent.is_none_or(|a| a == l.handle.is_some())
            && is(&self.person, &l.principal)
            && is(&self.target, &l.target)
            && is(&self.node, &l.node)
            && is(&self.id, &l.id)
    }

    /// Whether `l`, named `who`, has `q` in it; or, for a session's code
    /// ([`salsa_ipc::session_code_prefix`]), whether its id starts with it.
    fn found(q: &str, l: &Live, who: &str) -> bool {
        salsa_ipc::session_code_prefix(q).is_some_and(|code| l.id.starts_with(&code))
            || [who, &l.principal, &l.target, &l.node]
                .into_iter()
                .chain(l.embed_user.as_deref())
                .any(|field| field.to_lowercase().contains(q))
    }
}

/// The handles of the agents' sessions that need a person: a call held for its confirmation (the
/// store's, on any node), or a request for a person open (this node's agents').
async fn needing(state: &AppState) -> std::collections::HashSet<String> {
    let mut handles: std::collections::HashSet<String> =
        state.approvals.pending_handles().into_iter().collect();
    handles.extend(
        state
            .agents
            .all()
            .iter()
            .filter(|a| !a.suspended() && a.lease.open_request().is_some())
            .map(|a| a.handle.clone()),
    );
    handles
}

/// `GET /live-sessions`: the running sessions a filter admits, newest first, a page of them and
/// how many there are. Every session is placed from memory and the store;
/// what is shown of a session (its principal's name, who is attached on another node) is read
/// for the page's alone, but with `q`, which looks in the names of every principal listed.
pub(crate) async fn list(
    state: &AppState,
    principal: &Principal,
    uri: &Uri,
) -> Result<Response, ApiError> {
    must_read_all(state, principal).await?;
    let mut errors = Vec::new();
    let params = query_params(
        uri,
        "live_session_list",
        &[
            "limit",
            "cursor",
            "q",
            "kind",
            "agent",
            "needs_person",
            "person",
            "target",
            "node",
            "id",
        ],
        &mut errors,
    );
    let get = |name: &str| {
        params
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    };
    let filter = Filter::of(get, &mut errors);
    let filters = json!(filter);
    let (limit, after) =
        app_api::paging_for(get, &filters, "isn't a cursor of this list", &mut errors);
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    let mut live: Vec<Live> = running(state)
        .into_iter()
        .chain(placed_elsewhere(state).await?)
        .filter(|l| filter.admits(l))
        .collect();
    if let Some(want) = filter.needs_person {
        let needing = needing(state).await;
        live.retain(|l| want == l.handle.as_ref().is_some_and(|h| needing.contains(h)));
    }
    let mut names = std::collections::HashMap::new();
    if let Some(q) = &filter.q {
        names = names_of(state, live.iter()).await?;
        live.retain(|l| Filter::found(q, l, &who(l, &names)));
    }
    let total = live.len();
    let mut live: Vec<(String, Live)> = live.into_iter().map(|l| (key(&l), l)).collect();
    live.sort_by(|a, b| a.0.cmp(&b.0));
    let (shown, next_cursor) = app_api::page_of(live, after.as_deref(), limit, |last| {
        app_api::cursor_for(last, &filters)
    });
    let shown = attach(state, shown).await;
    if filter.q.is_none() {
        names = names_of(state, shown.iter().map(|(_, l)| l)).await?;
    }
    let items: Vec<Value> = shown.iter().map(|(_, l)| item(l, &names)).collect();
    // Invisible monitoring: whether the reader may watch unlisted, which the page offers then.
    let unlisted_watch =
        state.config.targets.unlisted_watch && crate::admin_api::is_admin(state, principal).await?;
    Ok(axum::Json(json!({
        "items": items,
        "next_cursor": next_cursor,
        "total": total,
        "unlisted_watch": unlisted_watch,
    }))
    .into_response())
}

/// The names of the principals of `live`, each read once.
async fn names_of<'a>(
    state: &AppState,
    live: impl Iterator<Item = &'a Live>,
) -> Result<std::collections::HashMap<String, String>, ApiError> {
    let mut principals: Vec<String> = live.map(|l| l.principal.clone()).collect();
    principals.sort();
    principals.dedup();
    crate::recording::names(state, principals).await
}

/// `POST /admin/live-sessions/{id}/end`, after the admin check: ends the running session `raw`
/// names (204), or 404 for none.
pub(crate) async fn end(
    state: &AppState,
    raw: &str,
    actor: &str,
    uri: &Uri,
) -> Result<Response, ApiError> {
    no_query(uri, "admin_live_session_end")?;
    let missing = || ApiError::new(Code::NotFound, "no live session has that id");
    let id = app_api::percent_decode(raw).ok_or_else(missing)?;
    if let Some(hub) = crate::hub::lookup(&state.sessions, &id).filter(|h| !h.is_closed()) {
        let ended = Event::SessionEnded {
            owner: hub.owner().to_owned(),
            target: hub.info.target.clone(),
        };
        state.audit.append(actor, &id, ended);
        hub.send(crate::hub::Cmd::End(CloseReason::EndedByAdmin))
            .await;
        tracing::info!(session = %id, %actor, "an admin ended a session");
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    if let Some(agent) = state.agents.by_session_id(&id) {
        let ended = Event::SessionEnded {
            owner: agent.principal.clone(),
            target: agent.target.clone(),
        };
        state.audit.append(actor, &id, ended);
        if state.agents.end_session(&id, ENDED_BY_ADMIN).is_some() {
            tracing::info!(session = %id, handle = %agent.handle, %actor, "an admin ended an agent's session");
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
    }
    Err(missing())
}

/// Whether `principal` watches the running person's session `id` as an admin (Live sessions and the audit log): it isn't
/// theirs, and they are an admin. `lookup_owned` admits its owner first.
pub(crate) async fn watches(state: &AppState, principal: &Principal, id: &str) -> Option<Hub> {
    let hub = crate::hub::lookup(&state.sessions, id)?;
    if hub.owner() == principal.id() {
        return Some(hub);
    }
    match crate::admin_api::is_admin(state, principal).await {
        Ok(true) => Some(hub),
        _ => None,
    }
}

/// Whether `principal` may watch the running person's session `id` by its link:
/// its owner shared it, and `principal` is another signed-in user who may
/// use its target. An admin's or the owner's join is [`watches`]'s.
pub(crate) async fn shared_watch(state: &AppState, principal: &Principal, id: &str) -> Option<Hub> {
    let hub = crate::hub::lookup(&state.sessions, id)?;
    if !hub.shared() || hub.owner() == principal.id() || !matches!(principal, Principal::User(_)) {
        return None;
    }
    let (who, target) = (principal.clone(), hub.info.target.clone());
    match state.db.run(move |s| s.usable_target(&who, &target)).await {
        Ok(Some(_)) => Some(hub),
        Ok(None) => None,
        Err(e) => {
            tracing::warn!(session = %id, error = %format!("{e:#}"), "reading who may use a shared session's target failed");
            None
        }
    }
}

/// Whether `principal` joins the running person's session `id`: as its owner, as an admin
/// ([`watches`]), as a user it was shared with ([`shared_watch`]), or as a Guacamole JSON sign-in
/// whose `join` names its connection's `id` ([`crate::guacamole_json::joins`]), which watches
/// it as a shared session's watcher does. The hub, and whether it is the last.
pub(crate) async fn joins(
    state: &AppState,
    principal: &Principal,
    id: &str,
) -> Option<(Hub, bool)> {
    if let Some(hub) = watches(state, principal, id).await {
        return Some((hub, false));
    }
    if let Some(hub) = shared_watch(state, principal, id).await {
        return Some((hub, true));
    }
    let hub = crate::hub::lookup(&state.sessions, id)?;
    crate::guacamole_json::joins(state, principal, &hub)
        .await
        .then_some((hub, true))
}

/// `POST /live-sessions/{id}/share`: the caller shares their own running
/// session, so that another user who may use its target may watch it by its join link, until it
/// ends. Audited as `session.shared` the first time; again is 204 with nothing more. 404 for no
/// running session of the caller's (another's, an embed session's, an agent's).
pub(crate) async fn share(
    state: &AppState,
    principal: &Principal,
    raw: &str,
    uri: &Uri,
) -> Result<Response, ApiError> {
    no_query(uri, "live_session_share")?;
    let missing = || ApiError::new(Code::NotFound, "no running session of yours has that id");
    let id = app_api::percent_decode(raw).ok_or_else(missing)?;
    let hub = crate::hub::lookup_owned(&state.sessions, &id, principal)
        .filter(|h| !h.is_closed() && h.embed_user().is_none())
        .ok_or_else(missing)?;
    if hub.share() {
        let event = Event::SessionShared {
            owner: hub.owner().to_owned(),
            target: hub.info.target.clone(),
        };
        state.audit.append(principal.id(), &id, event);
        tracing::info!(session = %id, owner = principal.id(), "a person shared their session");
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `session.watched`, when an admin's viewer joins another's session (Live sessions and the audit
/// log), or a user's it was shared with; an unlisted one's is `session.watched_unlisted`, and the session's recording marks it
/// (invisible monitoring).
pub(crate) async fn audit_watch(
    state: &AppState,
    principal: &Principal,
    id: &str,
    hub: &Hub,
    unlisted: bool,
) {
    if hub.owner() == principal.id() {
        return;
    }
    let event = watched(hub.owner().to_owned(), hub.info.target.clone(), unlisted);
    state.audit.append(principal.id(), id, event);
    if unlisted {
        hub.send(crate::hub::Cmd::Record {
            kind: salsa_rec::kind::EVENT,
            payload: watched_mark(principal),
        })
        .await;
    }
    tracing::info!(session = %id, watcher = principal.id(), unlisted, "someone watches another's session");
}

/// An admin's watch's entry: `session.watched`, or an unlisted one's `session.watched_unlisted`.
pub(crate) fn watched(owner: String, target: String, unlisted: bool) -> Event {
    if unlisted {
        Event::SessionWatchedUnlisted { owner, target }
    } else {
        Event::SessionWatched { owner, target }
    }
}

/// The recording's mark of an admin's unlisted watch (invisible monitoring): an `event` record,
/// `{"event": "watched", "by": ID, "unlisted": true}`, which the player shows as a marker.
pub(crate) fn watched_mark(principal: &Principal) -> Vec<u8> {
    json!({"event": "watched", "by": principal.id(), "unlisted": true})
        .to_string()
        .into_bytes()
}

/// The thumbnail's age header: how old it is, in whole milliseconds.
pub(crate) const AGE_HEADER: &str = "salsa-age-ms";
/// The longest a thumbnail's read waits for the session's answer.
const THUMB_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// `GET /live-sessions/{id}/thumbnail`, read as the list is: a
/// desktop's newest still (`image/jpeg`), or a terminal's screen as text (`text/plain`), with
/// its age in [`AGE_HEADER`]. A read isn't audited, as the list's isn't. 404 for no running
/// session, an agent's shell session (it has no screen), or a desktop with no picture yet; 403
/// `step_up_required` for a person without a recent passkey, of a session that isn't theirs.
pub(crate) async fn thumbnail(
    state: &AppState,
    principal: &Principal,
    raw: &str,
    uri: &Uri,
    headers: &axum::http::HeaderMap,
) -> Result<Response, ApiError> {
    must_read_all(state, principal).await?;
    no_query(uri, "live_session_thumbnail")?;
    let missing = || ApiError::new(Code::NotFound, "no live session has that id");
    let id = app_api::percent_decode(raw).ok_or_else(missing)?;
    // A person's hub says whether it is a desktop; an agent's desk hub doesn't (its `Info` is the
    // default), and only an agent's desktop has one.
    let (desktop, hub) = match crate::hub::lookup(&state.sessions, &id).filter(|h| !h.is_closed()) {
        Some(hub) => {
            seen(state, principal, hub.owner(), headers).await?;
            (hub.info.desktop, hub)
        }
        None => {
            let agent = state
                .agents
                .by_session_id(&id)
                .filter(|a| !a.suspended())
                .ok_or_else(missing)?;
            seen(state, principal, &agent.principal, headers).await?;
            let desk = agent.desk().ok_or_else(|| {
                ApiError::new(
                    Code::NotFound,
                    "an agent's shell session has no screen, so no thumbnail",
                )
            })?;
            (true, desk.hub().clone())
        }
    };
    let none_yet = || ApiError::new(Code::NotFound, "the session has no picture yet");
    if desktop {
        let thumb = tokio::time::timeout(THUMB_WAIT, hub.thumbnail())
            .await
            .ok()
            .flatten()
            .ok_or_else(none_yet)?;
        return Ok(answer("image/jpeg", thumb.age, thumb.jpeg.as_ref().clone()));
    }
    let snapshot = tokio::time::timeout(THUMB_WAIT, hub.query(salsa_ipc::Query::Snapshot))
        .await
        .ok()
        .flatten()
        .ok_or_else(none_yet)?;
    let text = screen_text(&snapshot).ok_or_else(none_yet)?;
    Ok(answer(
        "text/plain; charset=utf-8",
        std::time::Duration::ZERO,
        text.into_bytes(),
    ))
}

/// The step-up of a thumbnail of `owner`'s session, for anyone else (step-up for recordings and
/// live monitoring): a person's recent passkey, which opens every thumbnail to their sign-in for
/// a while ([`crate::step_up::check_seen`]).
async fn seen(
    state: &AppState,
    principal: &Principal,
    owner: &str,
    headers: &axum::http::HeaderMap,
) -> Result<(), ApiError> {
    if crate::recording::own(principal, owner) {
        return Ok(());
    }
    crate::step_up::check_seen(state, crate::step_up::Seen::Thumbnails, principal, headers).await
}

/// A terminal's screen as text, from the engine's snapshot (`{"lines": [...], …}`): its rows, each
/// without its trailing blanks, each ending with a newline. `None` for an answer without lines.
pub(crate) fn screen_text(snapshot: &str) -> Option<String> {
    let value: Value = serde_json::from_str(snapshot).ok()?;
    let lines = value.get("lines")?.as_array()?;
    let mut text = String::new();
    for line in lines {
        text.push_str(line.as_str()?.trim_end());
        text.push('\n');
    }
    Some(text)
}

/// A thumbnail's 200: its body, media type and age, never cached.
fn answer(media: &'static str, age: std::time::Duration, body: Vec<u8>) -> Response {
    use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
    let age = u64::try_from(age.as_millis()).unwrap_or(u64::MAX);
    (
        StatusCode::OK,
        [
            (CONTENT_TYPE, media.to_owned()),
            (CACHE_CONTROL, "no-store".to_owned()),
            (
                axum::http::HeaderName::from_static(AGE_HEADER),
                age.to_string(),
            ),
        ],
        body,
    )
        .into_response()
}

/// The largest body `POST /cluster/live` reads: a list's sessions' ids.
const MAX_CLUSTER_LIVE_BODY: usize = 1 << 20;

/// `POST /cluster/live`: another node, listing the live sessions, asks who is
/// attached to the people's sessions this node holds. Asked only over a link a node's bound hello
/// marked ([`crate::relay`]): that node already reads the store, which places every session, so
/// it is trusted with this too, and the person it lists for was checked there. The body is
/// `{"sessions": [ID…]}`; the answer `{"sessions": {ID: [Participant…]}, "agents": {ID: {"desktop",
/// "watch", "participants"}}}`, for each person's and each agent's running session this node still
/// holds, so one it leaves out has ended here. A body that isn't one is 400 (first, as
/// `POST /cluster/hello`'s is), and one on any other connection 403 `not_a_node`.
pub(crate) async fn cluster_live(
    axum::extract::State(state): axum::extract::State<AppState>,
    link: Option<axum::Extension<crate::relay::Link>>,
    body: axum::body::Bytes,
) -> Response {
    let refuse = |status: StatusCode, error: &str, reason: &str| {
        (
            status,
            axum::Json(json!({"error": error, "reason": reason})),
        )
            .into_response()
    };
    if body.len() > MAX_CLUSTER_LIVE_BODY {
        return refuse(
            StatusCode::PAYLOAD_TOO_LARGE,
            "malformed",
            "the sessions' ids are at most 1 MiB",
        );
    }
    #[derive(serde::Deserialize)]
    struct Asked {
        sessions: Vec<String>,
    }
    let Ok(asked) = serde_json::from_slice::<Asked>(&body) else {
        return refuse(
            StatusCode::BAD_REQUEST,
            "malformed",
            "the body is {\"sessions\": [ID…]}",
        );
    };
    if !link.as_ref().is_some_and(|l| l.node().is_some()) {
        tracing::warn!("who is attached asked on a connection no node's hello marked, refused");
        return refuse(
            StatusCode::FORBIDDEN,
            "not_a_node",
            "who is attached is asked over a connection a node of this instance proved itself \
             on, with its bound hello (POST /cluster/hello)",
        );
    }
    let mut agents = serde_json::Map::new();
    let held: serde_json::Map<String, Value> = asked
        .sessions
        .into_iter()
        .filter_map(|id| {
            let Some(hub) = crate::hub::lookup(&state.sessions, &id).filter(|h| !h.is_closed())
            else {
                // An agent's running session.
                if let Some(agent) = state.agents.by_session_id(&id).filter(|a| !a.suspended()) {
                    let live = agent_live(&agent);
                    agents.insert(
                        id,
                        json!({
                            "desktop": live.desktop,
                            "watch": live.watch,
                            "participants": live.participants,
                        }),
                    );
                }
                return None;
            };
            let people = attached(hub.info.participants())?;
            Some((id, Value::Array(people)))
        })
        .collect();
    axum::Json(json!({ "sessions": held, "agents": agents })).into_response()
}
