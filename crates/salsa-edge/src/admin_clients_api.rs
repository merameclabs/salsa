//! Hosted MCP clients and every person's connector tokens, as an admin manages them:
//! `admin_client_list`, `admin_client_put` and `admin_client_delete`
//! under `/api/v1/admin/clients`, and `admin_connector_token_list` and
//! `admin_connector_token_revoke` under `/api/v1/admin/connector-tokens`, after the admin
//! check. The CLI's `salsa client add`, `remove` and `list` do the first three from the store.
//!
//! - **A client** is named by its `client_id` (a name, or a CIMD client's URL, percent-encoded in
//!   the path). Each lists its grants, one per person who consented, each with its agent
//!   (`mc-…/for:u-…`), that agent's load and its kill in force, so an admin kills one from here
//!   with `admin_agent_kill`.
//! - **A pre-registration** (`PUT`, `If-None-Match: *`) is `salsa client add`'s: a registered
//!   client's `client_id` is a name, its settings a display name and 1–10 redirect URIs. `If-Match`
//!   replaces a registered client's settings, its grants kept; a CIMD client's are its document's
//!   (400).
//! - **A removal** (`DELETE`, `If-Match`) is `salsa client remove`'s: the client goes with its
//!   grants and their refresh tokens, its tokens are refused from their next call, and here its
//!   open sessions close too.
//! - **A connector token** is listed with its person, never with the token; a revoke (`DELETE`,
//!   `If-Match`) refuses it from its next call and closes its sessions, as its person's does.
//! - **Audit**, as the caller: `client.added`, `client.changed`, `client.removed`,
//!   `connector_token.revoked`.

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::oauth::cimd;
use salsa_control::oauth::clients::{
    self, Client, ClientPut, ClientRefusal, Grant, MAX_REDIRECT_URIS, client_etag, client_settings,
};
use salsa_control::oauth::connector::ConnectorToken;
use salsa_control::store::{self, rfc3339};
use salsa_ipc::keys::Precondition;
use serde_json::{Map, Value, json};
use std::collections::HashMap;

use crate::AppState;
use crate::admin_api::{json_body_within, precondition, segment_or_400, tagged};
use crate::api::{ApiError, Code, FieldError};
use crate::app_api::{self, body_error, no_query, percent_decode, unknown_members};
use crate::me_agents_api::{agent_state, keyed, list_paging, token_tag};

/// The most bytes of `admin_client_put`'s body.
pub const MAX_BODY: usize = 8192;

/// A registered client's `client_id` rule, as the errors say it.
const NAME_RULE: &str = "must match ^[a-z0-9][a-z0-9-]{0,62}$: a registered client's client_id \
                         is a name (a CIMD client's URL comes with its first consent)";

/// The `client_id` the path names (a name or a CIMD URL), else 404.
fn client_id_or_404(raw: &str) -> Result<String, ApiError> {
    percent_decode(raw)
        .filter(|id| !id.is_empty() && id.len() <= cimd::MAX_CLIENT_ID)
        .ok_or_else(|| {
            not_found(
                Some(raw)
                    .filter(|id| id.len() <= app_api::MAX_NAME)
                    .unwrap_or("of that id"),
            )
        })
}

fn not_found(client_id: &str) -> ApiError {
    ApiError::new(Code::NotFound, format!("no client {client_id}"))
}

/// The names an admin's list needs of `people`, each a person's id and their agent: each
/// person's (their email, else the id) and each kill in force's maker's.
async fn names(
    state: &AppState,
    people: impl Iterator<Item = (String, String)>,
) -> Result<HashMap<String, String>, ApiError> {
    let mut ids = Vec::new();
    for (user, agent) in people {
        ids.extend(state.kills.in_force(&agent).map(|k| k.by));
        ids.push(user);
    }
    crate::recording::names(state, ids).await
}

/// [`names`] of `grants`.
async fn grant_names(
    state: &AppState,
    grants: &[Grant],
) -> Result<HashMap<String, String>, ApiError> {
    names(
        state,
        grants.iter().map(|g| (g.user_id.clone(), g.principal())),
    )
    .await
}

// ---------------------------------------------------------------------------------------------
// Hosted clients

/// `AdminClientGrant`: a person's consent to the client, with its agent.
fn admin_grant(state: &AppState, g: &Grant, names: &HashMap<String, String>) -> Value {
    let mut out = Map::new();
    out.insert("id".into(), json!(g.id));
    out.insert("user".into(), json!(g.user_id));
    out.insert(
        "who".into(),
        json!(names.get(&g.user_id).unwrap_or(&g.user_id)),
    );
    out.insert("assurance".into(), json!(g.assurance.as_str()));
    out.insert("created_at".into(), json!(rfc3339(g.created_at)));
    out.insert("last_used_at".into(), json!(g.last_used_at.map(rfc3339)));
    out.insert("targets".into(), json!(g.targets));
    out.extend(agent_state(state, None, &g.principal(), names));
    Value::Object(out)
}

/// `AdminClient`.
fn admin_client(
    state: &AppState,
    c: &Client,
    grants: &[Grant],
    names: &HashMap<String, String>,
) -> Value {
    let grants: Vec<Value> = grants
        .iter()
        .map(|g| admin_grant(state, g, names))
        .collect();
    json!({
        "client_id": c.client_id,
        "id": c.id,
        "kind": c.kind.as_str(),
        "settings": client_settings(c),
        "refresh": c.refresh,
        "created_at": rfc3339(c.created_at),
        "updated_at": rfc3339(c.updated_at),
        "grants": grants,
        "etag": client_etag(c),
    })
}

/// `GET /admin/clients`: by `client_id`, paged.
pub(crate) async fn list(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    let (limit, after) = list_paging(uri, "admin_client_list")?;
    let (all, grants) = state
        .db
        .run(|s| Ok((s.list_clients()?, s.all_grants()?)))
        .await
        .map_err(ApiError::store_failed)?;
    let names = grant_names(state, &grants).await?;
    let mut by_client: HashMap<String, Vec<Grant>> = HashMap::new();
    for g in grants {
        by_client.entry(g.client.clone()).or_default().push(g);
    }
    let items = all
        .into_iter()
        .map(|(c, _)| (c.client_id.clone(), c))
        .collect();
    let answer = app_api::page(
        items,
        after.as_deref(),
        limit,
        |last| app_api::cursor(last, None, None),
        |_, c| {
            let none = Vec::new();
            admin_client(state, &c, by_client.get(&c.id).unwrap_or(&none), &names)
        },
    );
    Ok(axum::Json(answer).into_response())
}

/// `ClientSettings`, checked: each member that breaks its rule named by its pointer.
fn check(doc: &Value) -> Result<(String, Vec<String>), Vec<FieldError>> {
    let Value::Object(fields) = doc else {
        return Err(vec![body_error(
            "",
            "must be an object: {\"name\", \"redirect_uris\"}",
        )]);
    };
    let mut errors = unknown_members(fields, &["name", "redirect_uris"], "ClientSettings");
    let name = match fields.get("name") {
        Some(Value::String(name)) if clients::check_display_name(name).is_ok() => {
            Some(name.clone())
        }
        _ => {
            errors.push(body_error(
                "/name",
                "is required: the name the consent page shows, 1 to 100 characters, with no \
                 control characters",
            ));
            None
        }
    };
    let mut uris: Vec<String> = Vec::new();
    match fields.get("redirect_uris") {
        Some(Value::Array(items)) if (1..=MAX_REDIRECT_URIS).contains(&items.len()) => {
            for (i, item) in items.iter().enumerate() {
                let pointer = format!("/redirect_uris/{i}");
                match item {
                    Value::String(uri) if uris.contains(uri) => {
                        errors.push(body_error(&pointer, "repeats a redirect URI"));
                    }
                    Value::String(uri) => {
                        match cimd::check_redirect_uri(uri, cimd::MAX_REDIRECT_URI) {
                            Ok(_) => uris.push(uri.clone()),
                            Err(why) => errors.push(body_error(
                                &pointer,
                                format!(
                                    "{why}: it must be https, or http on localhost, 127.0.0.1 or \
                                 [::1], with no fragment or userinfo"
                                ),
                            )),
                        }
                    }
                    _ => errors.push(body_error(&pointer, "must be a URL, a string")),
                }
            }
        }
        _ => errors.push(body_error(
            "/redirect_uris",
            "is required: a list of 1 to 10 redirect URIs, where the app receives its code",
        )),
    }
    match name {
        Some(name) if errors.is_empty() => Ok((name, uris)),
        _ => Err(errors),
    }
}

/// `PUT /admin/clients/{id}`: 201 with the client pre-registered, or 200 with it replaced.
pub(crate) async fn put(
    state: &AppState,
    raw: &str,
    actor: String,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let client_id = segment_or_400(raw, "id", salsa_control::validate::valid_name, NAME_RULE)?;
    no_query(uri, "admin_client_put")?;
    let doc = json_body_within(headers, body, MAX_BODY).await?;
    let (name, uris) = check(&doc).map_err(ApiError::fields)?;
    let precondition = precondition(headers, true)?;
    let now = store::now();
    let id = client_id.clone();
    let done = state
        .db
        .run(move |s| {
            let done = s.put_client(&id, &name, &uris, &precondition, &actor, now)?;
            let grants = match &done {
                Ok(ClientPut::Replaced(c)) => s.client_grants(&c.id)?,
                _ => Vec::new(),
            };
            Ok(done.map(|d| (d, grants)))
        })
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|refusal| refused(refusal, &client_id))?;
    let (status, written, grants) = match done {
        (ClientPut::Created(c), grants) => (StatusCode::CREATED, c, grants),
        (ClientPut::Replaced(c), grants) => (StatusCode::OK, c, grants),
    };
    tracing::info!(
        client = %written.id,
        client_id = %written.client_id,
        created = status == StatusCode::CREATED,
        "admin: client written"
    );
    let names = grant_names(state, &grants).await?;
    Ok(tagged(
        status,
        admin_client(state, &written, &grants, &names),
    ))
}

/// `DELETE /admin/clients/{id}`: 204, the client's grants revoked and their sessions closed.
pub(crate) async fn delete(
    state: &AppState,
    raw: &str,
    actor: String,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    let client_id = client_id_or_404(raw)?;
    no_query(uri, "admin_client_delete")?;
    let precondition = precondition(headers, false)?;
    let now = store::now();
    let id = client_id.clone();
    let (client, grants) = state
        .db
        .run(move |s| s.delete_client(&id, &precondition, &actor, now))
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|refusal| refused(refusal, &client_id))?;
    let closed: usize = grants
        .iter()
        .map(|g| state.agents.close_all(&g.principal()))
        .sum();
    tracing::info!(
        client = %client.id,
        client_id = %client.client_id,
        grants = grants.len(),
        sessions = closed,
        "admin: client removed"
    );
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn refused(refusal: ClientRefusal, client_id: &str) -> ApiError {
    match refusal {
        ClientRefusal::NotFound => not_found(client_id),
        ClientRefusal::Exists => ApiError::new(
            Code::Exists,
            format!(
                "a client {client_id} exists: send If-Match with its ETag to change its settings"
            ),
        ),
        ClientRefusal::Stale => ApiError::new(
            Code::Stale,
            format!("client {client_id} changed since its ETag was read: read it again"),
        ),
        ClientRefusal::Cimd => ApiError::fields(vec![FieldError {
            place: "path",
            name: "id".into(),
            detail: format!(
                "{client_id} is a CIMD client: its name and redirect URIs are its document's"
            ),
        }]),
    }
}

// ---------------------------------------------------------------------------------------------
// Every person's connector tokens

/// `AdminConnectorToken`: a token's row (never the token), its person and its agent.
fn admin_token(state: &AppState, t: &ConnectorToken, names: &HashMap<String, String>) -> Value {
    let mut out = Map::new();
    out.insert("id".into(), json!(t.id));
    out.insert("user".into(), json!(t.user_id));
    out.insert(
        "who".into(),
        json!(names.get(&t.user_id).unwrap_or(&t.user_id)),
    );
    out.insert("name".into(), json!(t.name));
    out.insert("tools".into(), json!(t.tools));
    out.insert("targets".into(), json!(t.targets));
    out.insert("created_at".into(), json!(rfc3339(t.created_at)));
    out.insert("expires_at".into(), json!(rfc3339(t.expires_at)));
    out.insert("last_used_at".into(), json!(t.last_used_at.map(rfc3339)));
    out.extend(agent_state(state, None, &t.principal(), names));
    out.insert("etag".into(), json!(token_tag(t)));
    Value::Object(out)
}

/// `GET /admin/connector-tokens`: every person's unexpired tokens, newest first, paged.
pub(crate) async fn token_list(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    let (limit, after) = list_paging(uri, "admin_connector_token_list")?;
    let tokens = state
        .db
        .run(|s| s.all_connector_tokens(store::now()))
        .await
        .map_err(ApiError::store_failed)?;
    let names = names(
        state,
        tokens.iter().map(|t| (t.user_id.clone(), t.principal())),
    )
    .await?;
    let answer = app_api::page(
        keyed(tokens, |t| (t.created_at, t.id.clone())),
        after.as_deref(),
        limit,
        |last| app_api::cursor(last, None, None),
        |_, t| admin_token(state, &t, &names),
    );
    Ok(axum::Json(answer).into_response())
}

/// What a revoke found.
enum Revoked {
    Done(ConnectorToken),
    NotFound,
    Stale,
}

/// `DELETE /admin/connector-tokens/{id}`: any person's token revoked, its open sessions closed
/// (their jobs keep running), audited as the admin. 204.
pub(crate) async fn token_revoke(
    state: &AppState,
    raw: &str,
    actor: String,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    let id = percent_decode(raw).unwrap_or_default();
    no_query(uri, "admin_connector_token_revoke")?;
    let precondition = precondition(headers, false)?;
    let wanted = id.clone();
    let revoked = state
        .db
        .run(move |s| {
            let Some(t) = s
                .connector_token(&wanted)?
                .filter(|t| t.expires_at > store::now())
            else {
                return Ok(Revoked::NotFound);
            };
            if let Precondition::Etag(tag) = &precondition
                && *tag != token_tag(&t)
            {
                return Ok(Revoked::Stale);
            }
            Ok(match s.revoke_connector_token(&wanted, None)? {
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
                format!(
                    "no connector token {}",
                    Some(id.as_str())
                        .filter(|id| id.len() <= app_api::MAX_NAME)
                        .unwrap_or("of that id")
                ),
            ));
        }
        Revoked::Stale => {
            return Err(ApiError::new(
                Code::Stale,
                "that isn't this token's ETag: read the connector tokens again",
            ));
        }
    };
    crate::oauth::connectors::revoked(state, &row, &actor).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
