//! A person's preferences: `preferences_get` and
//! `preferences_put` at `/api/v1/me/preferences`, under the API's conventions, with the `dpop`
//! and `session` schemes, as `me` has.
//!
//! - **Whose:** the caller's principal's, keyed by its id alone: `dev` (`--dev`'s browser and its
//!   dev principal share it), a user's `u-…`, a service principal's `sp-…`. A hosted client, a
//!   connector token or a run is 403.
//! - **The order**: the API's steps (the operation, `Origin`, the scheme with a
//!   write's `Sec-Fetch-Site: same-origin`, kills and `[limits]`) run in `app_api`; then here the
//!   principal's kind, the query, the body, the precondition and the tag, each answering its first
//!   failure. The check and the write are one store transaction.
//! - **The precondition:** `If-Match` counts when it comes; without it `If-None-Match: *` is 412
//!   `exists`, since the preferences always exist; with neither, 428. A missing `If-Match` is
//!   never read as `*`.
//! - **Not audited:** preferences change no one's access. A write logs one `debug` line with the
//!   principal's id and no values.

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use salsa_control::Principal;
use salsa_control::preferences::{self, Refusal, Stored};
use salsa_ipc::time::rfc3339;
use serde_json::{Value, json};

use crate::AppState;
use crate::admin_api::{precondition, tagged};
use crate::api::{ApiError, Code, FieldError};
use crate::app_api::{body_error, no_query};

#[cfg(test)]
mod tests;

/// The principal's id, or 403 for a principal that has no preferences.
fn owner(principal: &Principal) -> Result<String, ApiError> {
    match principal {
        Principal::Dev | Principal::User(_) | Principal::Service(_) => {
            Ok(principal.id().to_owned())
        }
        Principal::Client(_) | Principal::Connector(_) | Principal::Run(_) => Err(ApiError::new(
            Code::Forbidden,
            "preferences belong to a person or a service principal",
        )),
    }
}

/// `UserPreferences`: `{preferences, updated_at, etag}`.
fn representation(stored: &Stored) -> Value {
    json!({
        "preferences": preferences::document(&stored.preferences),
        "updated_at": stored.updated_at.map(rfc3339),
        "etag": preferences::etag(&stored.preferences),
    })
}

/// `GET /me/preferences`: the caller's, or the defaults until a write. `If-None-Match` is
/// ignored: never 304.
pub(crate) async fn get(
    state: &AppState,
    principal: Principal,
    uri: &Uri,
) -> Result<Response, ApiError> {
    let id = owner(&principal)?;
    no_query(uri, "preferences_get")?;
    let stored = state
        .db
        .run(move |s| s.preferences(&id))
        .await
        .map_err(ApiError::store_failed)?;
    Ok(tagged(StatusCode::OK, representation(&stored)))
}

/// `PUT /me/preferences`: replaces the caller's preferences, by its precondition.
pub(crate) async fn put(
    state: &AppState,
    principal: Principal,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let id = owner(&principal)?;
    no_query(uri, "preferences_put")?;
    let doc = crate::admin_api::json_body_within(headers, body, preferences::MAX_BODY).await?;
    let wanted = preferences::check(&doc).map_err(|problems| {
        ApiError::fields(
            problems
                .into_iter()
                .map(|p| body_error(&p.pointer, p.message))
                .collect::<Vec<FieldError>>(),
        )
    })?;
    // `If-Match`, else `If-None-Match: *` (Absent, refused as `exists` in the transaction), else
    // 428.
    let precondition = precondition(headers, true).map_err(|_| {
        ApiError::new(
            Code::PreconditionRequired,
            "send If-Match with the ETag you read (or *): your preferences always exist",
        )
    })?;
    let now = salsa_control::store::now();
    let who = id.clone();
    let written = state
        .db
        .run(move |s| Ok(s.put_preferences_if(&who, &wanted, &precondition, now)))
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|r| match r {
            Refusal::Exists => ApiError::new(
                Code::Exists,
                "your preferences always exist: send If-Match with the ETag you read (or *)",
            ),
            Refusal::Stale => ApiError::new(
                Code::Stale,
                "your preferences changed since their ETag was read: read them again",
            ),
            Refusal::Store(e) => ApiError::store_failed(e),
        })?;
    tracing::debug!(principal = %id, "preferences written");
    Ok(tagged(StatusCode::OK, representation(&written)))
}
