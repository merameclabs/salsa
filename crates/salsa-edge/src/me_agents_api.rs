//! A person's own agents' access through the API: their connected apps
//! (`app_list`, `app_revoke`), their connector tokens (`connector_token_list`,
//! `connector_token_create`, `connector_token_revoke`) and their own agents' kill switch
//! (`agent_kill`, `agent_lift`), under `/api/v1/me/`, with the `session` scheme alone: what acts
//! for a person is the person's to manage, not an agent's: the old page's routes that did the same
//! are gone. One of them takes DPoP as well:
//! `agent_session_lease`, by which an embedder's backend pauses and hands back its runs' sessions.
//!
//! - **The order:** the API's steps run in `app_api`; then here the path and the query, the body,
//!   the caller's kind (`--dev`'s browser has no apps or tokens: 403), and the state, each
//!   answering its first failure.
//! - **Whose:** the caller's alone. Another's grant, token or agent is 404, as one that doesn't
//!   exist.
//! - **Revokes are edits by tag** (the API's convention): `If-Match` with the item's `etag` or `*`,
//!   else 428; another tag is 412. A token's tag is a hash of its id and creation; an app's also of
//!   its targets, which a new consent may narrow or widen. The check and the revoke are one store
//!   call.
//! - **Each item** carries its agent's id, its open sessions and running jobs, and the kill in
//!   force, `liftable` when the caller made it: an admin's kill is lifted by an admin only (403).
//! - **Audit**, as the caller: `consent.revoked`, `connector_token.created` and `.revoked`,
//!   `agent.killed` and `.lifted`, by the store's own writes. A token appears only in the
//!   create's answer: no log line or audit entry holds it.

use axum::body::Body;
use axum::http::header::IF_MATCH;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::kills::Lifted;
use salsa_control::oauth::clients::{Grant, Revocation};
use salsa_control::oauth::connector::{
    CONNECTOR_TOKEN_MAX_TTL_S, CONNECTOR_TOKEN_MIN_TTL_S, ConnectorToken, MAX_TARGETS, Mint,
    MintRefused, NAME_CHARS, TOOLS,
};
use salsa_control::store::{self, rfc3339};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

use crate::AppState;
use crate::api::{ApiError, Code, FieldError};
use crate::app_api::{self, body_error, no_query, paging, percent_decode, query_params};
use crate::auth::Authed;

/// The most bytes of `connector_token_create`'s body.
pub const MAX_BODY: usize = 4096;

/// One of the seven, or the consent page's two, found by its method and the path after
/// `/api/v1/me/`. An id is its path segment, as sent (percent-encoded).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MeOp {
    AppList,
    AppRevoke(String),
    TokenList,
    TokenCreate,
    TokenRevoke(String),
    AgentKill(String),
    AgentLift(String),
    /// An app's authorization request, read and decided on the app's consent page
    /// (`consent_api`).
    RequestGet(String),
    RequestDecide(String),
    /// The input lease of one of the person's agents' sessions: the handle,
    /// as sent.
    SessionLease(String),
    /// A person's agents' confirmations and live sessions
    /// (`me_approvals_api`): an approval's id, as sent.
    ApprovalList,
    ApprovalGet(String),
    ApprovalDecide(String),
    ApprovalScreen(String),
    SessionList,
    /// What waits for the person, in one read that may wait for a change
    /// (`me_approvals_api::waiting`).
    Waiting,
}

impl MeOp {
    /// The operation `method` and `rest` (the path after `/api/v1/me/`) name.
    pub(crate) fn find(method: &Method, rest: &str) -> Option<Self> {
        match (method, rest) {
            (&Method::GET, "apps") => return Some(Self::AppList),
            (&Method::GET, "connector-tokens") => return Some(Self::TokenList),
            (&Method::POST, "connector-tokens") => return Some(Self::TokenCreate),
            (&Method::GET, "approvals") => return Some(Self::ApprovalList),
            (&Method::GET, "agent-sessions") => return Some(Self::SessionList),
            (&Method::GET, "waiting") => return Some(Self::Waiting),
            _ => {}
        }
        let one = |prefix: &str| {
            rest.strip_prefix(prefix)
                .filter(|id| !id.is_empty() && !id.contains('/'))
                .map(str::to_owned)
        };
        if let Some(id) = rest
            .strip_prefix("approvals/")
            .and_then(|r| r.strip_suffix("/screen"))
            .filter(|id| !id.is_empty() && !id.contains('/'))
        {
            return (method == Method::GET).then(|| Self::ApprovalScreen(id.to_owned()));
        }
        if let Some(id) = one("approvals/") {
            return match *method {
                Method::GET => Some(Self::ApprovalGet(id)),
                Method::POST => Some(Self::ApprovalDecide(id)),
                _ => None,
            };
        }
        if let Some(id) = one("authorization-requests/") {
            return match *method {
                Method::GET => Some(Self::RequestGet(id)),
                Method::POST => Some(Self::RequestDecide(id)),
                _ => None,
            };
        }
        if let Some(handle) = rest
            .strip_prefix("agent-sessions/")
            .and_then(|r| r.strip_suffix("/lease"))
            .filter(|h| !h.is_empty() && !h.contains('/'))
        {
            return (method == Method::POST).then(|| Self::SessionLease(handle.to_owned()));
        }
        if method == Method::DELETE {
            if let Some(id) = one("apps/") {
                return Some(Self::AppRevoke(id));
            }
            return one("connector-tokens/").map(Self::TokenRevoke);
        }
        let (id, action) = rest.strip_prefix("agents/")?.rsplit_once('/')?;
        if method != Method::POST || id.is_empty() || id.contains('/') {
            return None;
        }
        match action {
            "kill" => Some(Self::AgentKill(id.to_owned())),
            "lift" => Some(Self::AgentLift(id.to_owned())),
            _ => None,
        }
    }

    pub(crate) fn id(&self) -> &'static str {
        match self {
            Self::AppList => "app_list",
            Self::AppRevoke(_) => "app_revoke",
            Self::TokenList => "connector_token_list",
            Self::TokenCreate => "connector_token_create",
            Self::TokenRevoke(_) => "connector_token_revoke",
            Self::AgentKill(_) => "agent_kill",
            Self::AgentLift(_) => "agent_lift",
            Self::RequestGet(_) => "authorization_request_get",
            Self::RequestDecide(_) => "authorization_request_decide",
            Self::SessionLease(_) => "agent_session_lease",
            Self::ApprovalList => "approval_list",
            Self::ApprovalGet(_) => "approval_get",
            Self::ApprovalDecide(_) => "approval_decide",
            Self::ApprovalScreen(_) => "approval_screen",
            Self::SessionList => "agent_session_list",
            Self::Waiting => "waiting_get",
        }
    }
}

/// One of them, after the API's steps. `principal` is the caller (a user, or `--dev`'s dev
/// user; for `agent_session_lease` by DPoP, a service principal); `session` its sign-in, `None`
/// for `--dev`'s browser and for DPoP.
pub(crate) async fn serve(
    state: &AppState,
    op: &MeOp,
    principal: Principal,
    session: Option<&Authed>,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    match op {
        MeOp::AppList => app_list(state, &principal, session, uri).await,
        MeOp::AppRevoke(raw) => app_revoke(state, session, raw, uri, headers).await,
        MeOp::TokenList => token_list(state, &principal, session, uri).await,
        MeOp::TokenCreate => token_create(state, session, uri, headers, body).await,
        MeOp::TokenRevoke(raw) => token_revoke(state, session, raw, uri, headers).await,
        MeOp::AgentKill(raw) => agent_kill(state, &principal, raw, uri, headers, body).await,
        MeOp::AgentLift(raw) => agent_lift(state, &principal, raw, uri).await,
        MeOp::RequestGet(raw) => crate::consent_api::get(state, session, raw, uri).await,
        MeOp::RequestDecide(raw) => {
            crate::consent_api::decide(state, session, raw, uri, headers, body).await
        }
        MeOp::SessionLease(raw) => session_lease(state, &principal, raw, uri, headers, body).await,
        MeOp::ApprovalList => crate::me_approvals_api::list(state, &principal, uri).await,
        MeOp::ApprovalGet(raw) => crate::me_approvals_api::get(state, &principal, raw, uri).await,
        MeOp::ApprovalDecide(raw) => {
            crate::me_approvals_api::decide(state, &principal, raw, uri, headers, body).await
        }
        MeOp::ApprovalScreen(raw) => {
            crate::me_approvals_api::screen(state, &principal, raw, uri).await
        }
        MeOp::SessionList => crate::me_approvals_api::sessions(state, &principal, uri).await,
        MeOp::Waiting => crate::me_approvals_api::waiting(state, &principal, uri).await,
    }
}

/// The signed-in user, or 403 for `--dev`'s browser.
fn person(session: Option<&Authed>) -> Result<&Authed, ApiError> {
    session.ok_or_else(|| {
        ApiError::new(
            Code::Forbidden,
            "connected apps and connector tokens belong to people who sign in",
        )
    })
}

/// A list's `limit` and `cursor`, its query having nothing else.
pub(crate) fn list_paging(uri: &Uri, op: &str) -> Result<(usize, Option<String>), ApiError> {
    let mut errors = Vec::new();
    let params = query_params(uri, op, &["limit", "cursor"], &mut errors);
    let get = |name: &str| {
        params
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    };
    let paged = paging(get, None, None, &mut errors);
    if errors.is_empty() {
        Ok(paged)
    } else {
        Err(ApiError::fields(errors))
    }
}

/// An agent's load and kill, as each item carries them: `sessions`, `jobs` and `killed`
/// (`AgentKillState`, or null), `by_who` from `names`. A kill is `liftable` by `caller` when they
/// made it, or by anyone for `None` (an admin, who lifts any kill).
pub(crate) fn agent_state(
    state: &AppState,
    caller: Option<&str>,
    agent: &str,
    names: &HashMap<String, String>,
) -> Map<String, Value> {
    let killed = state.kills.in_force(agent).map(|k| {
        json!({
            "kill": k.kill,
            "at": rfc3339(k.at),
            "by": k.by,
            "by_who": names.get(&k.by).unwrap_or(&k.by),
            "reason": k.reason,
            "liftable": caller.is_none_or(|c| k.by == c),
        })
    });
    let mut out = Map::new();
    out.insert("agent".into(), json!(agent));
    out.insert(
        "sessions".into(),
        json!(state.limits.sessions(&state.agents, agent)),
    );
    out.insert(
        "jobs".into(),
        json!(state.limits.jobs(&state.agents, agent)),
    );
    out.insert("killed".into(), killed.unwrap_or(Value::Null));
    out
}

/// Who killed each of `agents` that is killed, by name (`recording::names`).
async fn killers(
    state: &AppState,
    agents: impl Iterator<Item = String>,
) -> Result<HashMap<String, String>, ApiError> {
    let by = agents
        .filter_map(|a| state.kills.in_force(&a).map(|k| k.by))
        .collect();
    crate::recording::names(state, by).await
}

/// A tag: `"` + the first 32 hex digits of SHA-256 over `parts`, each ended by LF, + `"`.
fn tag(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part.as_bytes());
        hash.update(b"\n");
    }
    format!("\"{}\"", &salsa_ipc::hex(&hash.finalize())[..32])
}

/// An app's tag: its grant's id, creation and targets.
fn app_tag(g: &Grant) -> String {
    let targets = serde_json::to_string(&g.targets).unwrap_or_default();
    tag(&[&g.id, &rfc3339(g.created_at), &targets])
}

/// A token's tag: its id and creation (a token never changes).
pub(crate) fn token_tag(t: &ConnectorToken) -> String {
    tag(&[&t.id, &rfc3339(t.created_at)])
}

/// A revoke's `If-Match`, else 428.
fn if_match(headers: &HeaderMap, what: &str) -> Result<String, ApiError> {
    headers
        .get(IF_MATCH)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).trim().to_owned())
        .ok_or_else(|| {
            ApiError::new(
                Code::PreconditionRequired,
                format!("send If-Match with the {what}'s ETag (or *)"),
            )
        })
}

/// What a revoke found: the row revoked, none of the caller's, or another tag.
enum Revoked<T> {
    Done(T),
    NotFound,
    Stale,
}

/// A newest-first list's keys, in their byte order: each item's creation (`of`'s seconds),
/// inverted and zero-padded, then its id. A key is the item's own, not its position, so a cursor
/// stays put when an item is made or revoked between pages.
pub(crate) fn keyed<T>(items: Vec<T>, of: impl Fn(&T) -> (i64, String)) -> Vec<(String, T)> {
    let mut keyed: Vec<(String, T)> = items
        .into_iter()
        .map(|item| {
            let (at, id) = of(&item);
            (format!("{:020}/{id}", i64::MAX - at.max(0)), item)
        })
        .collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    keyed
}

// ---------------------------------------------------------------------------------------------
// Connected apps

/// `ConnectedApp`: a grant, with its agent.
fn app(
    state: &AppState,
    principal: &Principal,
    g: &Grant,
    names: &HashMap<String, String>,
) -> Value {
    let mut out = Map::new();
    out.insert("id".into(), json!(g.id));
    out.insert("client_id".into(), json!(g.client_id));
    out.insert("name".into(), json!(g.name));
    out.insert("kind".into(), json!(g.kind.as_str()));
    out.insert("assurance".into(), json!(g.assurance.as_str()));
    out.insert("created_at".into(), json!(rfc3339(g.created_at)));
    out.insert("last_used_at".into(), json!(g.last_used_at.map(rfc3339)));
    out.insert("targets".into(), json!(g.targets));
    out.extend(agent_state(
        state,
        Some(principal.id()),
        &g.principal(),
        names,
    ));
    out.insert("etag".into(), json!(app_tag(g)));
    Value::Object(out)
}

/// `GET /me/apps`: the caller's grants, newest first, paged.
async fn app_list(
    state: &AppState,
    principal: &Principal,
    session: Option<&Authed>,
    uri: &Uri,
) -> Result<Response, ApiError> {
    let (limit, after) = list_paging(uri, "app_list")?;
    let user = person(session)?.user_id.clone();
    let grants = state
        .db
        .run(move |s| s.user_grants(&user))
        .await
        .map_err(ApiError::store_failed)?;
    let names = killers(state, grants.iter().map(Grant::principal)).await?;
    let answer = app_api::page(
        keyed(grants, |g| (g.created_at, g.id.clone())),
        after.as_deref(),
        limit,
        |last| app_api::cursor(last, None, None),
        |_, g| app(state, principal, &g, &names),
    );
    Ok(axum::Json(answer).into_response())
}

/// `DELETE /me/apps/{id}`: one of the caller's grants revoked, its tokens and open sessions
/// ended. 204.
async fn app_revoke(
    state: &AppState,
    session: Option<&Authed>,
    raw: &str,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    no_query(uri, "app_revoke")?;
    let wanted = if_match(headers, "app")?;
    let user = person(session)?.user_id.clone();
    let id = percent_decode(raw).unwrap_or_default();
    let revoked = state
        .db
        .run(move |s| {
            let Some(g) = s.user_grants(&user)?.into_iter().find(|g| g.id == id) else {
                return Ok(Revoked::NotFound);
            };
            if wanted != "*" && wanted != app_tag(&g) {
                return Ok(Revoked::Stale);
            }
            Ok(
                match s.revoke_grant(&id, Some(&user), Revocation::User, store::now())? {
                    Some(grant) => Revoked::Done(grant),
                    None => Revoked::NotFound,
                },
            )
        })
        .await
        .map_err(ApiError::store_failed)?;
    let grant = match revoked {
        Revoked::Done(grant) => grant,
        Revoked::NotFound => return Err(ApiError::new(Code::NotFound, "no such app of yours")),
        Revoked::Stale => {
            return Err(ApiError::new(
                Code::Stale,
                "that isn't this app's ETag: read your apps again",
            ));
        }
    };
    crate::oauth::server::revoked_grant(state, &grant, Revocation::User);
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ---------------------------------------------------------------------------------------------
// Connector tokens

/// `ConnectorToken`: a token's row (never the token), with its agent.
fn token(
    state: &AppState,
    principal: &Principal,
    t: &ConnectorToken,
    names: &HashMap<String, String>,
) -> Value {
    let mut out = Map::new();
    out.insert("id".into(), json!(t.id));
    out.insert("name".into(), json!(t.name));
    out.insert("tools".into(), json!(t.tools));
    out.insert("targets".into(), json!(t.targets));
    out.insert("created_at".into(), json!(rfc3339(t.created_at)));
    out.insert("expires_at".into(), json!(rfc3339(t.expires_at)));
    out.insert("last_used_at".into(), json!(t.last_used_at.map(rfc3339)));
    out.extend(agent_state(
        state,
        Some(principal.id()),
        &t.principal(),
        names,
    ));
    out.insert("etag".into(), json!(token_tag(t)));
    Value::Object(out)
}

/// `GET /me/connector-tokens`: the caller's unexpired tokens, newest first, paged.
async fn token_list(
    state: &AppState,
    principal: &Principal,
    session: Option<&Authed>,
    uri: &Uri,
) -> Result<Response, ApiError> {
    let (limit, after) = list_paging(uri, "connector_token_list")?;
    let user = person(session)?.user_id.clone();
    let tokens = state
        .db
        .run(move |s| s.connector_tokens(&user, store::now()))
        .await
        .map_err(ApiError::store_failed)?;
    let names = killers(state, tokens.iter().map(ConnectorToken::principal)).await?;
    let answer = app_api::page(
        keyed(tokens, |t| (t.created_at, t.id.clone())),
        after.as_deref(),
        limit,
        |last| app_api::cursor(last, None, None),
        |_, t| token(state, principal, &t, &names),
    );
    Ok(axum::Json(answer).into_response())
}

/// `ConnectorTokenRequest`: exactly `{name, tools, targets, ttl_s}`, each member that breaks its
/// rule named. Whether the targets are the caller's, and the cap, are the store's.
fn mint_body(doc: Value) -> Result<Mint, ApiError> {
    let Value::Object(mut fields) = doc else {
        return Err(ApiError::fields(vec![body_error(
            "",
            "must be an object: {\"name\", \"tools\", \"targets\", \"ttl_s\"}",
        )]));
    };
    let mut errors: Vec<FieldError> = app_api::unknown_members(
        &fields,
        &["name", "tools", "targets", "ttl_s"],
        "ConnectorTokenRequest",
    );
    let name = match fields.remove("name") {
        Some(Value::String(name))
            if NAME_CHARS.contains(&name.chars().count())
                && !name.chars().any(char::is_control) =>
        {
            Some(name)
        }
        _ => {
            errors.push(body_error(
                "/name",
                "is required: 1 to 64 characters, with no control characters",
            ));
            None
        }
    };
    let tools = fields
        .remove("tools")
        .and_then(|v| crate::api::distinct_strings(v, TOOLS.len()))
        .filter(|tools| tools.iter().all(|t| TOOLS.contains(&t.as_str())));
    if tools.is_none() {
        errors.push(body_error(
            "/tools",
            "is required: 1 to 5 distinct names of shell_run, shell_write, fs_read, fs_write and \
             wait_event",
        ));
    }
    let targets = fields
        .remove("targets")
        .and_then(|v| crate::api::distinct_strings(v, MAX_TARGETS));
    if targets.is_none() {
        errors.push(body_error(
            "/targets",
            "is required: 1 to 32 distinct names of targets you may use",
        ));
    }
    let ttl_s = fields
        .remove("ttl_s")
        .and_then(|v| v.as_i64())
        .filter(|t| (CONNECTOR_TOKEN_MIN_TTL_S..=CONNECTOR_TOKEN_MAX_TTL_S).contains(t));
    if ttl_s.is_none() {
        errors.push(body_error(
            "/ttl_s",
            format!(
                "is required: an integer from {CONNECTOR_TOKEN_MIN_TTL_S} to \
                 {CONNECTOR_TOKEN_MAX_TTL_S} (seconds)"
            ),
        ));
    }
    match (name, tools, targets, ttl_s) {
        (Some(name), Some(tools), Some(targets), Some(ttl_s)) if errors.is_empty() => Ok(Mint {
            name,
            tools,
            targets,
            ttl_s,
        }),
        _ => Err(ApiError::fields(errors)),
    }
}

/// `POST /me/connector-tokens`: a token minted for the caller. 201 with the token, the one time
/// it is shown.
async fn token_create(
    state: &AppState,
    session: Option<&Authed>,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    no_query(uri, "connector_token_create")?;
    let doc = crate::admin_api::json_body_within(headers, body, MAX_BODY).await?;
    let request = mint_body(doc)?;
    let user = person(session)?.user_id.clone();
    let tokens = crate::oauth::server::server(state).connector_tokens.clone();
    let minted = state
        .db
        .run(move |s| tokens.mint(s, &user, &request))
        .await
        .map_err(ApiError::store_failed)?;
    let minted = match minted {
        Ok(minted) => minted,
        Err(refused @ MintRefused::Target(_)) => {
            return Err(ApiError::fields(vec![body_error(
                "/targets",
                refused.message(),
            )]));
        }
        Err(refused @ MintRefused::Cap) => {
            return Err(ApiError::fields(vec![body_error("", refused.message())]));
        }
    };
    let row = &minted.row;
    tracing::info!(
        user = %row.user_id,
        connector = %row.id,
        name = %row.name,
        tools = %row.tools.join(","),
        targets = %row.targets.join(","),
        expires_at = %rfc3339(row.expires_at),
        "connector token created"
    );
    let answer = json!({
        "id": row.id,
        "agent": row.principal(),
        "token": minted.token.as_str(),
        "name": row.name,
        "tools": row.tools,
        "targets": row.targets,
        "created_at": rfc3339(row.created_at),
        "expires_at": rfc3339(row.expires_at),
    });
    Ok((StatusCode::CREATED, axum::Json(answer)).into_response())
}

/// `DELETE /me/connector-tokens/{id}`: one of the caller's tokens revoked, its open sessions
/// closed (their jobs keep running), and audited. 204.
async fn token_revoke(
    state: &AppState,
    session: Option<&Authed>,
    raw: &str,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    no_query(uri, "connector_token_revoke")?;
    let wanted = if_match(headers, "connector token")?;
    let user = person(session)?.user_id.clone();
    let id = percent_decode(raw).unwrap_or_default();
    let revoked = state
        .db
        .run(move |s| {
            let Some(t) = s
                .connector_tokens(&user, store::now())?
                .into_iter()
                .find(|t| t.id == id)
            else {
                return Ok(Revoked::NotFound);
            };
            if wanted != "*" && wanted != token_tag(&t) {
                return Ok(Revoked::Stale);
            }
            Ok(match s.revoke_connector_token(&id, Some(&user))? {
                Some(row) => Revoked::Done(row),
                None => Revoked::NotFound,
            })
        })
        .await
        .map_err(ApiError::store_failed)?;
    let row = match revoked {
        Revoked::Done(row) => row,
        Revoked::NotFound => {
            return Err(ApiError::new(
                Code::NotFound,
                "no such connector token of yours",
            ));
        }
        Revoked::Stale => {
            return Err(ApiError::new(
                Code::Stale,
                "that isn't this token's ETag: read your connector tokens again",
            ));
        }
    };
    crate::oauth::connectors::revoked(state, &row, &row.user_id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ---------------------------------------------------------------------------------------------
// The kill switch

/// The caller's agent the path names (its id percent-encoded), else 404.
async fn mine(
    state: &AppState,
    principal: &Principal,
    raw: &str,
) -> Result<crate::agents_api::Mine, ApiError> {
    // The id as decoded, when it is one and short enough to name.
    let id = percent_decode(raw);
    let missing = || {
        ApiError::new(
            Code::NotFound,
            format!(
                "no agent {} acts for you",
                id.as_deref()
                    .filter(|id| id.len() <= app_api::MAX_NAME)
                    .unwrap_or("of that id")
            ),
        )
    };
    let id = id.clone().ok_or_else(missing)?;
    crate::agents_api::mine(state, principal)
        .await?
        .into_iter()
        .find(|m| m.id == id)
        .ok_or_else(missing)
}

/// `POST /me/agents/{id}/kill`: 200 with the kill in force (`AdminKill`'s members), once it is
/// enforced.
async fn agent_kill(
    state: &AppState,
    principal: &Principal,
    raw: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    no_query(uri, "agent_kill")?;
    let reason = crate::kills_api::reason_of(headers, body).await?;
    let agent = mine(state, principal, raw).await?;
    let (row, new) = crate::kills::kill_as(state, &agent.id, principal.id(), &reason).await?;
    tracing::info!(agent = %agent.id, kill = row.seq, new, "agent killed by its person");
    let names = crate::recording::names(state, vec![row.by.clone()]).await?;
    Ok(axum::Json(crate::kills_api::admin_kill(
        &row,
        Some(&agent.name),
        &names,
    ))
    .into_response())
}

/// `POST /me/agents/{id}/lift`: 204 once the agent isn't killed. A kill the caller didn't make
/// (an admin's) is 403.
async fn agent_lift(
    state: &AppState,
    principal: &Principal,
    raw: &str,
    uri: &Uri,
) -> Result<Response, ApiError> {
    no_query(uri, "agent_lift")?;
    let agent = mine(state, principal, raw).await?;
    match crate::kills::lift_as(state, &agent.id, principal.id(), true).await? {
        Lifted::Lifted { .. } | Lifted::NotKilled => Ok(StatusCode::NO_CONTENT.into_response()),
        Lifted::NotTheirs(_) => Err(ApiError::new(
            Code::Forbidden,
            "an admin killed this agent: only an admin can lift it",
        )),
    }
}

/// `agent_session_lease`'s body: exactly `{"op": "pause" | "hand_back"}` or
/// `{"op": "take_over", "viewer": "…"}`, else 400 naming the member.
fn lease_op(doc: &Value) -> Result<(crate::lease::Op, Option<String>), ApiError> {
    use crate::lease::Op;
    let Some(fields) = doc.as_object() else {
        return Err(ApiError::fields(vec![body_error(
            "",
            "the body must be a LeaseChange object",
        )]));
    };
    let mut errors = app_api::unknown_members(fields, &["op", "viewer"], "LeaseChange");
    let op = match fields.get("op").and_then(Value::as_str) {
        Some("pause") => Some(Op::Pause),
        Some("hand_back") => Some(Op::HandBack),
        Some("take_over") => Some(Op::TakeOver),
        _ => {
            errors.push(body_error(
                "/op",
                "must be \"pause\", \"take_over\" or \"hand_back\"",
            ));
            None
        }
    };
    let viewer = match (op, fields.get("viewer")) {
        (Some(Op::TakeOver), Some(Value::String(v)))
            if (1..=crate::agents_api::MAX_VIEWER).contains(&v.len()) =>
        {
            Some(v.clone())
        }
        (Some(Op::TakeOver), _) => {
            errors.push(body_error(
                "/viewer",
                "take_over names the watcher slot that takes control: a string of 1–128 bytes, \
                 the `viewer` of a session that watches it",
            ));
            None
        }
        (_, Some(_)) => {
            errors.push(body_error("/viewer", "only take_over takes a viewer"));
            None
        }
        (_, None) => None,
    };
    match op {
        Some(op) if errors.is_empty() => Ok((op, viewer)),
        _ => Err(ApiError::fields(errors)),
    }
}

/// The session `handle` of one of the runs `principal` started that is going: what a service
/// principal's lease reaches. Its runs are its agents, as a person's are hers
/// (`agents_api::mine`), and it has no others: it acts by DPoP itself, and a lease of its own calls
/// would be its own to stop.
fn runs_session(
    state: &AppState,
    principal: &Principal,
    handle: &str,
) -> Option<std::sync::Arc<crate::agent::Agent>> {
    let agent = state.agents.by_handle(handle)?;
    let ours = state
        .runs
        .of(principal.id())
        .iter()
        .any(|run| !run.state().ended() && run.principal.id() == agent.principal);
    ours.then_some(agent)
}

/// `POST /me/agent-sessions/{handle}/lease`: `AgentSessionLease` once the change is in force (an
/// act in progress stopped and released what it held). The caller is a person (her sign-in), or
/// an embedder's backend by DPoP (a service principal: its runs' sessions). An admin's sign-in
/// reaches any agent's session (watching in depth). A session of an agent that doesn't act for
/// the caller, to one who isn't an admin, is 404, as one that doesn't exist; a `take_over` for a slot
/// that doesn't watch the session (or is a live view) is 409.
async fn session_lease(
    state: &AppState,
    principal: &Principal,
    raw: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    use crate::lease::Op;
    no_query(uri, "agent_session_lease")?;
    let doc = crate::admin_api::json_body_within(headers, body, MAX_BODY).await?;
    let (op, viewer) = lease_op(&doc)?;
    let handle = percent_decode(raw).unwrap_or_default();
    let missing = || {
        ApiError::new(
            Code::NotFound,
            format!(
                "no session {} of your agents",
                if handle.len() <= app_api::MAX_NAME {
                    handle.as_str()
                } else {
                    "of that handle"
                }
            ),
        )
    };
    let found = match principal {
        // An embedder's backend, by DPoP: the sessions of the runs it has going.
        Principal::Service(_) => runs_session(state, principal, &handle),
        // A person's agent's, or any agent's for an admin (watching in depth).
        _ => crate::agents_api::watchable(state, principal, &handle)
            .await?
            .map(|w| w.agent),
    };
    let Some(agent) = found else {
        return Err(missing());
    };
    let view = match (op, viewer) {
        (Op::TakeOver, Some(viewer)) => agent.lease.take_over(principal.id(), &viewer).await?,
        (op, _) => agent.lease.op(op, principal.id()).await,
    };
    tracing::info!(handle = %agent.handle, op = op.as_str(), state = view.state.as_str(), by = %principal.id(), "lease changed");
    agent.carded().await;
    Ok(axum::Json(json!({
        "handle": agent.handle,
        "lease": view.json(),
        "request": agent.lease.open_request().map(|r| r.json()),
    }))
    .into_response())
}
