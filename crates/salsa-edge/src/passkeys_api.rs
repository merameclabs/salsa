//! A person's own passkeys through the API:
//! `passkey_list`, `passkey_registration_start`, `passkey_create` and `passkey_delete` under
//! `/api/v1/me/passkeys`, with the `session` scheme alone: WebAuthn needs a person at a browser.
//!
//! - **The order**: the API's steps run in `app_api`; then here the query, the
//!   request (the body's size and shape, `If-Match`), the caller's kind (`--dev`'s browser is
//!   403), the registration window, the ceremony and the credential, and the passkey, each
//!   answering its first failure.
//! - **Whose:** the caller's alone. Another's passkey is 404, as one that doesn't exist.
//! - **A local account keeps one:** its last passkey is refused (403), since it has no other way to
//!   sign in. The check and the delete are one store transaction.
//! - **A passkey's tag** is a hash of its id and creation time: a passkey never changes.
//! - **Audited**: a passkey added as `passkey.added`, and one removed
//!   as `passkey.removed`, by the person, the passkey's id the subject, with the address. Logs
//!   name the user and the passkey id only.

use axum::body::Body;
use axum::http::header::IF_MATCH;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::passkey::store::Removal;
use salsa_control::passkey::{PasskeyInfo, RegisterFailure};
use salsa_ipc::time::rfc3339;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::AppState;
use crate::admin_api::tagged;
use crate::api::{ApiError, Code};
use crate::app_api::{body_error, no_query, paging, query_params, unknown_members};
use crate::auth::{self, Authed};
use crate::passkeys::{self, in_window};

#[cfg(test)]
mod tests;

/// The largest `passkey_create` body, in bytes.
pub const MAX_BODY: usize = crate::passkeys::MAX_BODY;

/// One of the four, found by its method and the path after `/api/v1/me/passkeys`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PasskeyOp {
    List,
    RegistrationStart,
    Create,
    /// The path's `{id}` segment, as sent.
    Delete(String),
}

impl PasskeyOp {
    /// The operation `method` and `rest` (the path after `/api/v1/me/passkeys`) name.
    pub(crate) fn find(method: &axum::http::Method, rest: &str) -> Option<Self> {
        use axum::http::Method;
        match (method, rest) {
            (&Method::GET, "") => Some(Self::List),
            (&Method::POST, "") => Some(Self::Create),
            (&Method::POST, "/registrations") => Some(Self::RegistrationStart),
            (&Method::DELETE, _) => match rest.strip_prefix('/') {
                Some(id) if !id.is_empty() && !id.contains('/') => {
                    Some(Self::Delete(id.to_owned()))
                }
                _ => None,
            },
            _ => None,
        }
    }

    pub(crate) fn id(&self) -> &'static str {
        match self {
            Self::List => "passkey_list",
            Self::RegistrationStart => "passkey_registration_start",
            Self::Create => "passkey_create",
            Self::Delete(_) => "passkey_delete",
        }
    }
}

/// A passkey's tag: `"` + the first 32 hex digits of SHA-256 over its id, LF, and its
/// `created_at` as answered + `"`.
pub(crate) fn etag(p: &PasskeyInfo) -> String {
    let digest = Sha256::digest(format!("{}\n{}", p.id, rfc3339(p.created_at)).as_bytes());
    format!("\"{}\"", &salsa_ipc::hex(&digest)[..32])
}

/// `Passkey`: `{id, created_at, last_used_at, etag}`.
fn passkey(p: &PasskeyInfo) -> Value {
    json!({
        "id": p.id,
        "created_at": rfc3339(p.created_at),
        "last_used_at": p.last_used_at.map(rfc3339),
        "etag": etag(p),
    })
}

/// The list's key: by `created_at`, then id.
fn key(p: &PasskeyInfo) -> String {
    format!("{:020}/{}", p.created_at.max(0), p.id)
}

/// Step 4: the signed-in user, or 403 for `--dev`'s browser.
fn person(session: Option<&Authed>) -> Result<&Authed, ApiError> {
    session.ok_or_else(|| ApiError::new(Code::Forbidden, "passkeys belong to people who sign in"))
}

/// One of the four, after the API's steps; `session` is the caller's sign-in, `None` for `--dev`'s
/// browser.
pub(crate) async fn serve(
    state: &AppState,
    op: &PasskeyOp,
    session: Option<&Authed>,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    match op {
        PasskeyOp::List => list(state, session, uri).await,
        PasskeyOp::RegistrationStart => registration_start(state, session, uri).await,
        PasskeyOp::Create => create(state, session, uri, headers, body).await,
        PasskeyOp::Delete(id) => delete(state, session, id, uri, headers).await,
    }
}

/// `GET /me/passkeys`: the caller's, by `created_at` then id, paged.
async fn list(state: &AppState, session: Option<&Authed>, uri: &Uri) -> Result<Response, ApiError> {
    let mut errors = Vec::new();
    let params = query_params(uri, "passkey_list", &["limit", "cursor"], &mut errors);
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
    let user = person(session)?.user_id.clone();
    let all = state
        .db
        .run(move |s| s.passkeys(&user))
        .await
        .map_err(ApiError::store_failed)?;
    let items = all.into_iter().map(|p| (key(&p), p)).collect();
    let answer = crate::app_api::page(
        items,
        after.as_deref(),
        limit,
        |last| crate::app_api::cursor(last, None, None),
        |_, p| passkey(&p),
    );
    Ok(axum::Json(answer).into_response())
}

/// `POST /me/passkeys/registrations`: registration options for a discoverable credential.
async fn registration_start(
    state: &AppState,
    session: Option<&Authed>,
    uri: &Uri,
) -> Result<Response, ApiError> {
    no_query(uri, "passkey_registration_start")?;
    let authed = person(session)?;
    in_window(authed)?;
    let passkeys = auth::login(state).passkeys.clone();
    let user = authed.user_id.clone();
    let started = state
        .db
        .run(move |s| passkeys.start_registration(s, &user))
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|_| ApiError::new(Code::Busy, "too many passkey ceremonies are in progress"))?;
    Ok(axum::Json(json!({
        "ceremony": started.ceremony.as_str(),
        "publicKey": started.public_key,
    }))
    .into_response())
}

/// `passkey_create`'s body: exactly `{"ceremony": STRING, "credential": OBJECT}`, each member that
/// breaks it named.
fn create_body(doc: Value) -> Result<(Zeroizing<String>, Value), ApiError> {
    let Value::Object(mut fields) = doc else {
        return Err(ApiError::fields(vec![body_error(
            "",
            "must be an object: {\"ceremony\", \"credential\"}",
        )]));
    };
    let mut errors = unknown_members(&fields, &["ceremony", "credential"], "PasskeyRegistration");
    let ceremony = match fields.remove("ceremony") {
        Some(Value::String(c)) => Some(Zeroizing::new(c)),
        _ => {
            errors.push(body_error(
                "/ceremony",
                "must be a string: the ceremony's id",
            ));
            None
        }
    };
    let credential = match fields.remove("credential") {
        Some(c @ Value::Object(_)) => Some(c),
        _ => {
            errors.push(body_error(
                "/credential",
                "must be an object: the credential's toJSON()",
            ));
            None
        }
    };
    match (ceremony, credential) {
        (Some(ceremony), Some(credential)) if errors.is_empty() => Ok((ceremony, credential)),
        _ => Err(ApiError::fields(errors)),
    }
}

/// `POST /me/passkeys`: the credential of the caller's registration, stored. 201.
async fn create(
    state: &AppState,
    session: Option<&Authed>,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    no_query(uri, "passkey_create")?;
    let doc = crate::admin_api::json_body_within(headers, body, MAX_BODY).await?;
    let (ceremony, credential) = create_body(doc)?;
    let authed = person(session)?;
    in_window(authed)?;
    let passkeys = auth::login(state).passkeys.clone();
    let Some(ceremony) = passkeys
        .ceremonies
        .take_registration(&ceremony, &authed.user_id)
    else {
        return Err(ApiError::fields(vec![body_error(
            "/ceremony",
            "isn't a passkey registration of yours in progress: start one again",
        )]));
    };
    let user = authed.user_id.clone();
    let finished = state
        .db
        .run(move |s| {
            passkeys.finish_registration(
                s,
                &user,
                ceremony,
                credential,
                salsa_control::store::now(),
            )
        })
        .await
        .map_err(ApiError::store_failed)?;
    match finished {
        Ok(p) => {
            tracing::info!(user = %authed.user_id, passkey = %p.id, "passkey registered");
            let address = crate::Peer::address();
            let event = salsa_control::audit::Event::PasskeyAdded { address };
            state.audit.append(&authed.user_id, &p.id, event);
            Ok(tagged(StatusCode::CREATED, passkey(&p)))
        }
        Err(failure) => {
            let (reason, detail) = match failure {
                RegisterFailure::Unverified(reason) => (reason, "couldn't be verified"),
                RegisterFailure::AlreadyRegistered => {
                    ("already registered".to_owned(), "is registered already")
                }
            };
            tracing::warn!(user = %authed.user_id, reason = %reason, "passkey registration failed");
            Err(ApiError::fields(vec![body_error("/credential", detail)]))
        }
    }
}

/// `DELETE /me/passkeys/{id}`: one of the caller's, by its tag. 204.
async fn delete(
    state: &AppState,
    session: Option<&Authed>,
    raw: &str,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    no_query(uri, "passkey_delete")?;
    let Some(tag) = headers
        .get(IF_MATCH)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).trim().to_owned())
    else {
        return Err(ApiError::new(
            Code::PreconditionRequired,
            "send If-Match with the passkey's ETag (or *)",
        ));
    };
    let user = person(session)?.user_id.clone();
    let id = crate::app_api::percent_decode(raw).unwrap_or_default();
    let who = user.clone();
    let which = id.clone();
    let removal = state
        .db
        .run(move |s| s.remove_own_passkey(&who, &which, |p| tag == "*" || tag == etag(p)))
        .await
        .map_err(ApiError::store_failed)?;
    match removal {
        Removal::Removed => {
            tracing::info!(user = %user, passkey = %id, "passkey removed");
            let address = crate::Peer::address();
            let event = salsa_control::audit::Event::PasskeyRemoved { address };
            state.audit.append(&user, &id, event);
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        Removal::NotFound => Err(ApiError::new(Code::NotFound, "no such passkey of yours")),
        Removal::Stale => Err(ApiError::new(
            Code::Stale,
            "that isn't this passkey's ETag: read your passkeys again",
        )),
        Removal::LastOfLocal => Err(ApiError::new(Code::Forbidden, passkeys::LAST_OF_LOCAL)),
    }
}
