//! Per-action policy, as an admin manages it (Agents' access): `admin_policy_get`, `admin_policy_put` and
//! `admin_policy_check` under `/api/v1/admin/policy`, after the admin check. The CLI's
//! `salsa policy` does the same from the store.
//!
//! - **The policy in force** is the newest stored version, else the built-in (version 0), with
//!   its text, its policies' ids, who set it and when, and the schema a policy is checked against.
//!   Its tag is a hash of its version and its text's hash, so each version has its own.
//! - **A new version** (`PUT`, `If-Match`) is checked as `salsa policy set` checks a file, then
//!   stored as the next version if the tag is still the one in force, in one transaction, audited
//!   as the caller (`policy.set`). The next decision uses it. A policy always exists, so
//!   `If-None-Match: *` is 412 `exists`.
//! - **A check** (`POST /admin/policy/check`) is `salsa policy check`: the problems, or the ids,
//!   and nothing stored.

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::policy::{self, Policy};
use salsa_ipc::keys::Precondition;
use salsa_ipc::time::rfc3339;
use serde_json::{Value, json};

use crate::AppState;
use crate::admin_api::{json_body_within, precondition, tagged};
use crate::api::{ApiError, Code, FieldError};
use crate::app_api::{body_error, no_query, unknown_members};

/// The most bytes of a `PolicyWrite` body: a policy at its limit, every byte escaped (`\u00XX`),
/// and the object around it.
pub const MAX_BODY: usize = policy::MAX_POLICY_BYTES * 6 + 1024;

/// Parses `text` on a stack of its own, off the async workers.
async fn parse(text: String) -> Result<Result<Policy, Vec<String>>, ApiError> {
    tokio::task::spawn_blocking(move || {
        crate::policy::on_parse_stack(|| Policy::parse(text.as_bytes()))
    })
    .await
    .map_err(|_| ApiError::new(Code::Internal, "the policy's check failed"))
}

/// `AdminPolicy`, for the stored version (`None`: the built-in), its ids, and who set it as people
/// know them (`set_by_who`: a user's email, a principal's name; else the id).
fn admin_policy(
    stored: Option<&policy::Stored>,
    ids: &[String],
    set_by_who: Option<String>,
) -> Value {
    let (version, sha256, text) = match stored {
        Some(s) => (s.version, s.sha256.as_str(), s.text.as_str()),
        None => (0, policy::built_in_sha256(), policy::BUILT_IN),
    };
    json!({
        "version": version,
        "sha256": sha256,
        "built_in": stored.is_none(),
        "text": text,
        "ids": ids,
        "set_at": stored.map(|s| rfc3339(s.set_at)),
        "set_by": stored.map(|s| s.set_by.clone()),
        "set_by_who": set_by_who,
        "schema": policy::SCHEMA,
        "etag": policy::policy_etag(version, sha256),
    })
}

/// The policy in force, as answered.
async fn in_force(state: &AppState) -> Result<Value, ApiError> {
    let stored = state
        .db
        .run(|s| s.policy())
        .await
        .map_err(ApiError::store_failed)?;
    let text = stored
        .as_ref()
        .map_or(policy::BUILT_IN, |s| s.text.as_str())
        .to_owned();
    // A stored version passed its checks when it was set; one this build can't parse (a newer
    // CLI's) is answered without its ids, as decisions then refuse every call.
    let ids = parse(text)
        .await?
        .map(|p| p.ids().to_vec())
        .unwrap_or_default();
    let who = set_by_who(state, stored.as_ref()).await?;
    Ok(admin_policy(stored.as_ref(), &ids, who))
}

/// Who set `stored`, read now, as a recording's `who`; `None` for the built-in.
async fn set_by_who(
    state: &AppState,
    stored: Option<&policy::Stored>,
) -> Result<Option<String>, ApiError> {
    let Some(by) = stored.map(|s| s.set_by.clone()) else {
        return Ok(None);
    };
    let mut names = crate::recording::names(state, vec![by.clone()]).await?;
    Ok(Some(names.remove(&by).unwrap_or(by)))
}

/// `GET /admin/policy`.
pub(crate) async fn get(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    no_query(uri, "admin_policy_get")?;
    Ok(tagged(StatusCode::OK, in_force(state).await?))
}

/// `PolicyWrite`'s text, checked: the body is `{"text": "…"}`.
async fn text_of(headers: &HeaderMap, body: Body) -> Result<String, ApiError> {
    let doc = json_body_within(headers, body, MAX_BODY).await?;
    let Value::Object(fields) = &doc else {
        return Err(ApiError::fields(vec![body_error(
            "",
            "must be an object: {\"text\"}",
        )]));
    };
    let mut errors = unknown_members(fields, &["text"], "PolicyWrite");
    let text = match fields.get("text") {
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => {
            errors.push(body_error("/text", "must be the policy's text, a string"));
            None
        }
        None => {
            errors.push(body_error("/text", "is required"));
            None
        }
    };
    match text {
        Some(text) if errors.is_empty() => Ok(text),
        _ => Err(ApiError::fields(errors)),
    }
}

/// A policy's problems, each a field error at `/text`.
fn problems(lines: Vec<String>) -> ApiError {
    ApiError::fields(
        lines
            .into_iter()
            .map(|detail| FieldError {
                place: "body",
                name: "/text".into(),
                detail,
            })
            .collect(),
    )
}

/// `PUT /admin/policy`: 200 with the policy in force, the new version.
pub(crate) async fn put(
    state: &AppState,
    actor: String,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    no_query(uri, "admin_policy_put")?;
    let text = text_of(headers, body).await?;
    let parsed = parse(text.clone()).await?.map_err(problems)?;
    let expected = match precondition(headers, true)? {
        Precondition::Absent => {
            return Err(ApiError::new(
                Code::Exists,
                "a policy is always in force: send If-Match with its ETag to set the next version",
            ));
        }
        Precondition::Exists => None,
        Precondition::Etag(tag) => Some(tag),
    };
    let now = salsa_control::store::now();
    let (stored, by) = (text.clone(), actor.clone());
    let (version, sha256) = state
        .db
        .run(move |s| s.put_policy(&stored, expected.as_deref(), &by, now))
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|()| {
            ApiError::new(
                Code::Stale,
                "the policy changed since its ETag was read: read it again",
            )
        })?;
    tracing::info!(version, sha256 = %sha256, "admin: policy set");
    // The version just written, as stored: no second read, which another admin's newer version
    // could answer.
    let set = policy::Stored {
        version,
        sha256,
        text,
        set_at: now,
        set_by: actor,
    };
    let who = set_by_who(state, Some(&set)).await?;
    Ok(tagged(
        StatusCode::OK,
        admin_policy(Some(&set), parsed.ids(), who),
    ))
}

/// `POST /admin/policy/check`: 200 with `PolicyCheck`, whatever the policy's problems.
pub(crate) async fn check(
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    no_query(uri, "admin_policy_check")?;
    let text = text_of(headers, body).await?;
    let sha256 = policy::sha256_hex(text.as_bytes());
    let answer = match parse(text).await? {
        Ok(p) => json!({"valid": true, "problems": [], "ids": p.ids(), "sha256": sha256}),
        Err(lines) => json!({"valid": false, "problems": lines, "ids": [], "sha256": sha256}),
    };
    Ok(axum::Json(answer).into_response())
}
