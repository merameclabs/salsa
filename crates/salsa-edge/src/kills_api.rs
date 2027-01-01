//! The kill switch, as an admin uses it (Agents' access): `admin_kill_list`, `admin_agent_kill` and
//! `admin_agent_lift` under `/api/v1/admin/`, after the admin check. The CLI's `salsa agent
//! kill`, `lift` and `killed` do the same from the store.
//!
//! - **Any agent:** a service principal, a hosted client, a connector token or an agent run (each
//!   for its user, an embedder's run for its service principal), or `dev`, by its agent id
//!   (`sp-…`, `mc-…/for:u-…`, `ct-…/for:u-…`, `ru-…/for:u-…`, `ru-…/for:sp-…`), percent-encoded
//!   in the path. An id that names no agent is 404: a run's, one the edge has or keeps, of that
//!   user's or principal's. A kill of one embedder run stops that run alone; a kill of its
//!   principal stops them all.
//! - **A kill** answers once it is enforced (its sessions closed, its jobs stopped: within
//!   2 s); killing a killed agent stores nothing and answers the kill in force. Audited as
//!   `agent.killed` by the admin.
//! - **A lift** lifts any kill, a person's or the CLI's too, once it is applied, a removed agent's
//!   kill in force included (as the CLI's `salsa agent lift`); an agent that isn't killed is left
//!   so. Audited as `agent.lifted`.

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::kills::{self, KillRow, agent_form};
use serde_json::{Map, Value, json};
use std::collections::HashMap;

use crate::AppState;
use crate::api::{ApiError, Code};
use crate::app_api::{self, body_error, no_query, paging, percent_decode, query_params};

/// The most bytes of `admin_agent_kill`'s body.
pub const MAX_BODY: usize = 4096;

/// `AdminKill`: the kill in force (`KillRow`'s members), its agent's id, kind and name, and who
/// killed it by `names` (`recording::names`: a user's email, a principal's name; else the id).
pub(crate) fn admin_kill(
    row: &KillRow,
    name: Option<&str>,
    names: &HashMap<String, String>,
) -> Value {
    let mut v = row.to_json();
    if let Value::Object(fields) = &mut v {
        let kind = agent_form(&row.principal).map(kills::AgentKind::as_str);
        let mut out = Map::new();
        out.insert("agent".into(), json!(row.principal));
        out.insert("kind".into(), json!(kind));
        out.insert("name".into(), json!(name));
        for (key, value) in std::mem::take(fields) {
            let by = key == "by";
            out.insert(key, value);
            if by {
                out.insert(
                    "by_who".into(),
                    json!(names.get(&row.by).unwrap_or(&row.by)),
                );
            }
        }
        return Value::Object(out);
    }
    v
}

/// `GET /admin/kills`: the kills in force, oldest first, paged.
pub(crate) async fn list(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    let mut errors = Vec::new();
    let params = query_params(uri, "admin_kill_list", &["limit", "cursor"], &mut errors);
    let get = |name: &str| {
        params
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    };
    let (limit, after) = paging(get, None, None, &mut errors);
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    let rows = state
        .db
        .run(|s| {
            s.kills_in_force()?
                .into_iter()
                .map(|row| {
                    let name = s.agent_label(&row.principal)?;
                    Ok((row, name))
                })
                .collect::<anyhow::Result<Vec<_>>>()
        })
        .await
        .map_err(ApiError::store_failed)?;
    let names =
        crate::recording::names(state, rows.iter().map(|(row, _)| row.by.clone()).collect())
            .await?;
    // Keys of one width order as the kills' numbers do.
    let items = rows
        .into_iter()
        .map(|(row, name)| (format!("{:020}", row.seq.max(0)), (row, name)))
        .collect();
    let answer = app_api::page(
        items,
        after.as_deref(),
        limit,
        |last| app_api::cursor(last, None, None),
        |_, (row, name)| admin_kill(&row, name.as_deref(), &names),
    );
    Ok(axum::Json(answer).into_response())
}

/// The agent the path names, which exists: its id, and its name; else 404. When `killed_ok`, an
/// agent with a kill in force is found even if it no longer exists (a removed principal's kill
/// stays), with no name.
async fn agent(
    state: &AppState,
    raw: &str,
    killed_ok: bool,
) -> Result<(String, Option<String>), ApiError> {
    // The id as decoded, when it is one and short enough to name.
    let decoded = percent_decode(raw);
    let missing = || {
        ApiError::new(
            Code::NotFound,
            format!(
                "no agent {}",
                decoded
                    .as_deref()
                    .filter(|id| id.len() <= app_api::MAX_NAME)
                    .unwrap_or("of that id")
            ),
        )
    };
    let id = decoded
        .clone()
        .filter(|id| agent_form(id).is_some())
        .ok_or_else(missing)?;
    if killed_ok && state.kills.in_force(&id).is_some() {
        return Ok((id, None));
    }
    // A run the edge has started is one, before its first write to the store.
    let running = state.runs.has_principal(&id);
    let lookup = id.clone();
    let found = state
        .db
        .run(move |s| {
            Ok(match s.check_agent(&lookup)? {
                Ok(_) => Some(s.agent_label(&lookup)?),
                Err(_) if running => Some(s.agent_label(&lookup)?),
                Err(_) => None,
            })
        })
        .await
        .map_err(ApiError::store_failed)?;
    match found {
        Some(name) => Ok((id, name)),
        None => Err(missing()),
    }
}

/// `KillRequest`'s reason: an empty body, or `{"reason"?}`.
pub(crate) async fn reason_of(headers: &HeaderMap, body: Body) -> Result<String, ApiError> {
    let bytes = crate::api::read_body(headers, body, MAX_BODY).await?;
    if bytes.is_empty() {
        return Ok(String::new());
    }
    let doc: Value = serde_json::from_slice(&bytes).map_err(|e| {
        ApiError::fields(vec![body_error("", format!("the body must be JSON: {e}"))])
    })?;
    let Value::Object(fields) = &doc else {
        return Err(ApiError::fields(vec![body_error(
            "",
            "must be an object: {\"reason\"}",
        )]));
    };
    let mut errors = app_api::unknown_members(fields, &["reason"], "KillRequest");
    let reason = match fields.get("reason") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(r)) => {
            if kills::check_reason(r).is_err() {
                errors.push(body_error(
                    "/reason",
                    format!(
                        "is at most {} characters, with no control characters",
                        kills::MAX_REASON_CHARS
                    ),
                ));
            }
            r.clone()
        }
        Some(_) => {
            errors.push(body_error("/reason", "must be a string"));
            String::new()
        }
    };
    if errors.is_empty() {
        Ok(reason)
    } else {
        Err(ApiError::fields(errors))
    }
}

/// `POST /admin/agents/{id}/kill`: 200 with the kill in force, once it is enforced.
pub(crate) async fn kill(
    state: &AppState,
    raw: &str,
    actor: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    no_query(uri, "admin_agent_kill")?;
    let reason = reason_of(headers, body).await?;
    let (id, name) = agent(state, raw, false).await?;
    let (row, new) = crate::kills::kill_as(state, &id, actor, &reason).await?;
    tracing::info!(agent = %id, kill = row.seq, new, "admin: agent killed");
    let names = crate::recording::names(state, vec![row.by.clone()]).await?;
    Ok(axum::Json(admin_kill(&row, name.as_deref(), &names)).into_response())
}

/// `POST /admin/agents/{id}/lift`: 204 once the agent isn't killed.
pub(crate) async fn lift(
    state: &AppState,
    raw: &str,
    actor: &str,
    uri: &Uri,
) -> Result<Response, ApiError> {
    no_query(uri, "admin_agent_lift")?;
    let (id, _) = agent(state, raw, true).await?;
    let lifted = crate::kills::lift_as(state, &id, actor, false).await?;
    tracing::info!(agent = %id, lifted = matches!(lifted, kills::Lifted::Lifted { .. }), "admin: agent lifted");
    Ok(StatusCode::NO_CONTENT.into_response())
}
