//! Embed tickets: `POST /api/v1/embed/tickets`. An
//! embedder's backend, a service principal that `[embed] principals` names, asks for a ticket for
//! each attachment its page makes: an open of a target the principal may use, a resume of a
//! slot of a session it opened by an embed ticket for the same user, or a
//! view of a desktop session the principal's agent drives: its own, or a run's it started
//! (`run_create`). A view's slot has no resume: a resume of a session the
//! principal may view is minted as a view is, and joins it again as a new live view, answered
//! by `Joined` with its new viewer id. The ticket is a launch's (single use, 60 s, bound to the browser's key), with
//! `embed: {user}`; only a connection from an origin `[embed] origins` lists takes it.
//! A view's slot is a live view's: it watches, and never
//! acts.
//!
//! - **A view with `control`** (`{"view", "control": true}`), for the session of a run the
//!   principal started, is a watcher's slot instead, as a person's in Salsa's app: it watches until
//!   the backend takes the session over for it (`agent_session_lease`'s `take_over`, with its
//!   viewer id), then has the keyboard and the pointer until the hand-back. So it takes the
//!   embedder's backend twice, and never the page alone. Its resume names `control` again, and
//!   takes its slot back, the lease with it. It is no proof that a person watches
//!   (`@require_observer`), as a live view isn't: the principal could hold one open itself.
//!
//! - **The embedder's user's role**: a request may name a `role` for its
//!   user, one of the principal's own roles: what it may grant. The ticket then reaches only a
//!   target that has that role: an open of one, a view of an agent's session on one. A resume
//!   reattaches a slot that an open made, and is checked as that open was, by its user; a view's
//!   resume is checked as a view is, by the role it names. A role
//!   the principal doesn't have is `forbidden`, and so is any role from `--dev`'s dev principal,
//!   which has none.
//! - **Refusals** are otherwise `not_found`, as if nothing were there: a server without
//!   `[embed]`, a principal it doesn't list, a target the principal (or the role) may not use, a
//!   session or slot that isn't the principal's embed session for this user, and a session that
//!   isn't a desktop the principal's agent drives (on a target of the role).
//! - **The events stream** (`GET /api/v1/embed/events`, [`crate::events`]) is an embedder's too:
//!   the principal's own events, refused as tickets are.
//! - **Limits and kills** are the agent API's (`kills::admit`, before this runs).
//! - **The log** names the principal, the attachment, the `jti` and the key's thumbprint: never
//!   the ticket, nor the user.

use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::store::rfc3339;
use salsa_control::ticket::{Attachment, Jwk, embed_user, name_in};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::agent::Agent;
use crate::api::{ApiError, Code, json_object};

/// The largest body the endpoint reads.
pub const MAX_BODY: usize = 4096;

pub(crate) mod files;
pub(crate) mod frame;
pub(crate) mod playback;
/// `GET /embed/events`' query: `after` and `wait_ms`.
fn events_query(uri: &axum::http::Uri) -> Result<(Option<u64>, u64), ApiError> {
    use crate::events::MAX_WAIT_MS;
    let mut after = None;
    let mut wait_ms = None;
    for (name, value) in url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()) {
        let bad = || {
            ApiError::invalid(format!(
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

#[cfg(test)]
mod tests;

/// A request's attachment, the embedder's user, their role if named, and the browser's key.
struct Request {
    attachment: Attachment,
    user: String,
    role: Option<String>,
    /// The view may take the session over.
    control: bool,
    jwk: Jwk,
}

/// `POST /api/v1/embed/tickets`.
pub(crate) async fn ticket(
    state: &AppState,
    p: &Principal,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    // Whether this principal may embed comes first: for any other, the route is as if it
    // weren't there, whatever the body.
    if !enabled(state, p).await? {
        return Err(ApiError::new(
            Code::NotFound,
            "embedding isn't enabled for this principal",
        ));
    }
    let fields = json_object(headers, body, MAX_BODY).await?;
    let Request {
        attachment,
        user,
        role,
        control,
        jwk,
    } = request(&fields)?;
    if let Some(role) = &role {
        grantable(state, p, role).await?;
    }
    match &attachment {
        Attachment::Open { target } => {
            let (who, name) = (p.clone(), target.clone());
            match state.db.run(move |s| s.usable_target(&who, &name)).await {
                Ok(Some(_)) => {}
                Ok(None) => return Err(ApiError::new(Code::NotFound, "no such target")),
                Err(e) => {
                    return Err(ApiError::store_or(&e, || {
                        ApiError::new(Code::Internal, format!("{e:#}"))
                    }));
                }
            }
            if !has_role(state, target, role.as_deref()).await? {
                return Err(ApiError::new(Code::NotFound, "no such target"));
            }
        }
        Attachment::Resume { session, viewer } => {
            let hub = crate::hub::lookup_owned(&state.sessions, session, p)
                .filter(|hub| hub.embed_user() == Some(user.as_str()));
            let waiting = match hub {
                Some(hub) => hub.has_slot(viewer).await,
                None => false,
            };
            // A view's resume: its slot went with
            // its connection, and the resume joins the desktop again, so it is checked as a
            // view is, whatever viewer it names.
            if !waiting {
                viewable(state, p, session, role.as_deref(), control).await?;
            }
        }
        Attachment::View { session } => {
            viewable(state, p, session, role.as_deref(), control).await?;
        }
        Attachment::Join { .. } => {
            unreachable!("an embed request is an open, a resume or a view")
        }
    }
    let Some(minted) = state
        .tickets
        .mint_embed(p, &attachment, &jwk, &user, control)
    else {
        return Err(ApiError::invalid(
            "user must be 1–128 bytes with no control character",
        ));
    };
    match &attachment {
        Attachment::Open { target } => tracing::info!(
            principal = p.id(),
            act = "open",
            %target,
            role = role.as_deref(),
            jti = %minted.jti,
            jkt = %minted.jkt,
            "embed ticket minted"
        ),
        Attachment::Resume { session, viewer } => tracing::info!(
            principal = p.id(),
            act = "resume",
            %session,
            %viewer,
            jti = %minted.jti,
            jkt = %minted.jkt,
            "embed ticket minted"
        ),
        Attachment::View { session } => tracing::info!(
            principal = p.id(),
            act = "view",
            %session,
            control,
            role = role.as_deref(),
            jti = %minted.jti,
            jkt = %minted.jkt,
            "embed ticket minted"
        ),
        Attachment::Join { .. } => {}
    }
    // The certificate QUIC serves now, for the browser to pin.
    let webtransport = state
        .webtransport
        .as_ref()
        .map(|c| json!({"certificate_hashes": [c.sha256()]}));
    let authority = crate::mcp::apps::authority(state, headers);
    let mut answer = json!({
        "ticket": *minted.ticket,
        "edge": state.tickets.edge(),
        "expires_at": rfc3339(minted.expires_at),
        "webtransport": webtransport,
    });
    // A resume or a view goes straight to its session's node, where it has a URL.
    let url = format!("{}://{authority}/swp", state.ws_scheme());
    crate::tickets::route(state, &attachment, &mut answer, true, Some(url)).await;
    Ok(Json(answer).into_response())
}

/// Whether `p` may watch desktop session `session` ([`watchable`]), on a target of `role` when
/// one is named: else `no such session`. With `control`, it is a run's that `p` started
/// ([`controls`]), else `forbidden`.
async fn viewable(
    state: &AppState,
    p: &Principal,
    session: &str,
    role: Option<&str>,
    control: bool,
) -> Result<(), ApiError> {
    let Some(agent) = watchable(state, p, session) else {
        return Err(ApiError::new(Code::NotFound, "no such session"));
    };
    if !has_role(state, &agent.target, role).await? {
        return Err(ApiError::new(Code::NotFound, "no such session"));
    }
    if control && !controls(state, p, &agent) {
        return Err(ApiError::new(
            Code::Forbidden,
            "control is of a session of a run this principal started: this one is the principal's \
             own agent's, which its view only watches",
        ));
    }
    Ok(())
}

/// Whether a view of `p`'s may take `agent`'s session over: it is a run's that `p` started. The
/// principal's own session (it is the agent itself) isn't: what its credentials see and do there
/// is the agent's, which a take-over stops.
pub(crate) fn controls(state: &AppState, p: &Principal, agent: &Agent) -> bool {
    state
        .runs
        .of(p.id())
        .iter()
        .any(|run| run.principal.id() == agent.principal)
}

/// Whether `p` may grant `role` to its user: it is one of the service principal's own roles. Else
/// `forbidden`, saying which it may grant; `--dev`'s dev principal has none.
async fn grantable(state: &AppState, p: &Principal, role: &str) -> Result<(), ApiError> {
    let Principal::Service(id) = p else {
        return Err(ApiError::new(
            Code::Forbidden,
            format!("role {role:?} can't be granted: --dev's dev principal has no roles to grant"),
        ));
    };
    let id = id.clone();
    let roles = state
        .db
        .run(move |s| s.principal_roles(&id))
        .await
        .map_err(|e| ApiError::store_or(&e, || ApiError::new(Code::Internal, format!("{e:#}"))))?;
    if roles.iter().any(|r| r == role) {
        return Ok(());
    }
    Err(ApiError::new(
        Code::Forbidden,
        format!(
            "this principal may not grant role {role:?}: it grants only its own roles ({})",
            if roles.is_empty() {
                "it has none".to_owned()
            } else {
                roles.join(", ")
            }
        ),
    ))
}

/// Whether target `name` has `role`, when a role is named: what the embedder's user may reach.
async fn has_role(state: &AppState, name: &str, role: Option<&str>) -> Result<bool, ApiError> {
    let Some(role) = role else {
        return Ok(true);
    };
    let (name, role) = (name.to_owned(), role.to_owned());
    state
        .db
        .run(move |s| s.target_has_role(&name, &role))
        .await
        .map_err(|e| ApiError::store_or(&e, || ApiError::new(Code::Internal, format!("{e:#}"))))
}

/// `GET /api/v1/embed/events?after=N&wait_ms=M`: the principal's events
/// after `after`, or a wait of up to `wait_ms` for one: `{events, after, missed}`.
pub(crate) async fn events(
    state: &AppState,
    p: &Principal,
    uri: &axum::http::Uri,
) -> Result<Response, ApiError> {
    if !enabled(state, p).await? {
        return Err(ApiError::new(
            Code::NotFound,
            "embedding isn't enabled for this principal",
        ));
    }
    let (after, wait_ms) = events_query(uri)?;
    let wait = std::time::Duration::from_millis(wait_ms);
    // A wait ends with the edge's connections (a shutdown, a hand-over), answered with what there
    // is.
    let page = tokio::select! {
        page = state.events.after(p.id(), after, wait) => page,
        () = state.finishing.cancelled() => {
            state.events.after(p.id(), after, std::time::Duration::ZERO).await
        }
    }
    .map_err(ApiError::store_failed)?;
    Ok(Json(crate::events::json(page)).into_response())
}

/// The agent desktop session `handle`, if `p`'s agent drives it: a session
/// of the principal's own, or of a run it started. An ssh session is never one: as for a live
/// view, only a desktop is watched.
pub(crate) fn watchable(state: &AppState, p: &Principal, handle: &str) -> Option<Arc<Agent>> {
    let agent = state.agents.by_handle(handle)?;
    let ours = agent.principal == p.id()
        || state
            .runs
            .of(p.id())
            .iter()
            .any(|run| run.principal.id() == agent.principal);
    (ours && agent.is_desktop()).then_some(agent)
}

/// Whether `[embed]` is there and names the principal: `dev` in `--dev`, else a service
/// principal by name.
pub(crate) async fn enabled(state: &AppState, p: &Principal) -> Result<bool, ApiError> {
    let Some(embed) = state.config.targets.embed.as_ref() else {
        return Ok(false);
    };
    let name = principal_name(state, p)
        .await
        .map_err(|e| ApiError::store_or(&e, || ApiError::new(Code::Internal, format!("{e:#}"))))?;
    Ok(name.is_some_and(|n| embed.lists_principal(&n)))
}

/// The embedder's name, as `[embed] principals` names it: `dev`, or a service principal's. None
/// for any other principal, or a service principal with no row.
async fn principal_name(state: &AppState, p: &Principal) -> anyhow::Result<Option<String>> {
    match p {
        Principal::Dev => Ok(Some("dev".to_owned())),
        Principal::Service(id) => {
            let id = id.clone();
            state.db.run(move |s| s.principal_name(&id)).await
        }
        Principal::User(_) | Principal::Client(_) | Principal::Connector(_) | Principal::Run(_) => {
            Ok(None)
        }
    }
}

/// The embedder's name for a watchers' list: its name, else its id.
pub(crate) async fn name(state: &AppState, p: &Principal) -> String {
    principal_name(state, p)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| p.id().to_owned())
}

/// The body: exactly `{target, user, jwk}`, `{resume, viewer, user, jwk}` or `{view, user, jwk}`,
/// each with a `role` or not; a resume or a view with a `control` or not.
fn request(fields: &Map<String, Value>) -> Result<Request, ApiError> {
    let shape = || {
        ApiError::invalid(
            "the body must be exactly {\"target\", \"user\", \"jwk\"}, {\"resume\", \"viewer\", \
             \"user\", \"jwk\"} or {\"view\", \"user\", \"jwk\"}, each with a \"role\" or not, and the \
             last two with a \"control\" (true or false) or not: names \
             of 1–128 bytes, a user of 1–128 bytes with no control character, a role as \
             ^[a-z0-9][a-z0-9-]{0,62}$, and a P-256 public key",
        )
    };
    let name = |member: &str| name_in(fields, member).ok_or_else(shape);
    let role = match fields.get("role") {
        None => None,
        Some(Value::String(role)) if salsa_control::validate::check_role("role", role).is_ok() => {
            Some(role.clone())
        }
        Some(_) => return Err(shape()),
    };
    let asked = match fields.get("control") {
        None => None,
        Some(Value::Bool(control)) if !fields.contains_key("target") => Some(*control),
        Some(_) => return Err(shape()),
    };
    let attachment = match fields.len() - usize::from(role.is_some()) - usize::from(asked.is_some())
    {
        3 if fields.contains_key("target") => Attachment::Open {
            target: name("target")?,
        },
        3 if fields.contains_key("view") => Attachment::View {
            session: name("view")?,
        },
        4 if fields.contains_key("resume") && fields.contains_key("viewer") => Attachment::Resume {
            session: name("resume")?,
            viewer: name("viewer")?,
        },
        _ => return Err(shape()),
    };
    let user = match fields.get("user") {
        Some(Value::String(user)) if embed_user(user) => user.clone(),
        _ => return Err(shape()),
    };
    let jwk = fields.get("jwk").and_then(Jwk::from_value).ok_or_else(|| {
        ApiError::invalid("jwk must be a P-256 public key (kty EC, crv P-256, x and y of 32 bytes)")
    })?;
    Ok(Request {
        attachment,
        user,
        role,
        control: asked.unwrap_or_default(),
        jwk,
    })
}
