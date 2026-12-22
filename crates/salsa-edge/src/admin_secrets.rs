//! The admin API's secrets: `admin_secret_list`,
//! `admin_secret_put` and `admin_secret_delete`, after [`crate::admin_api::serve`]'s admin check.
//!
//! - **The keys process writes the vault**, at the edge's request: it checks the precondition
//!   against the file as it reads it then, and writes or removes it, in one request. The edge
//!   holds nothing beneath `keys/`.
//! - **A value** goes from the request's body into a [`Secret`], over the keys channel, to the
//!   file. No answer, log line, audit entry, error message or `Debug` holds it.
//! - **Every write carries its value:** no request binds an existing value to another target.
//! - **Audit:** `secret.set {targets, replaced}` after a successful write, and `secret.removed`,
//!   as the caller.

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::audit::Event;
use salsa_ipc::Secret;
use salsa_ipc::control::{
    MASKED_SECRET_MIN, MAX_SECRET_TARGETS, SECRET_VALUE_RULE, valid_secret_name,
    valid_secret_value, valid_target_name,
};
use salsa_ipc::keys::{SecretInfo, SecretRefusal};
use serde_json::{Value, json};

use crate::AppState;
use crate::admin_api::{json_body, name_or_400, name_or_404, precondition, tagged};
use crate::api::{ApiError, Code};
use crate::app_api::{self, body_error, cursor, no_query, paging, query_error, query_params};

/// `Secret`: `{name, targets, updated_at, etag}`. Never a value.
fn shown(info: &SecretInfo) -> Value {
    json!({
        "name": info.name,
        "targets": info.targets,
        "updated_at": info.updated_at,
        "etag": info.etag(),
    })
}

fn unreadable(reason: String) -> ApiError {
    tracing::warn!(%reason, "admin: the vault can't be read");
    ApiError::new(Code::Internal, "the vault can't be read")
}

/// `GET /admin/secrets`: every secret, by name, `target` keeping those bound to it, paged.
pub(crate) async fn list(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    let mut errors = Vec::new();
    let params = query_params(
        uri,
        "admin_secret_list",
        &["target", "limit", "cursor"],
        &mut errors,
    );
    let get = |name: &str| {
        params
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    };
    let target = get("target");
    if target.is_some_and(|t| !valid_target_name(t)) {
        errors.push(query_error(
            "target",
            "must be a target's name, ^[a-z0-9][a-z0-9-]{0,62}$",
        ));
    }
    let (limit, after) = paging(get, target, None, &mut errors);
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    let all = state.keys.list_secrets().await.map_err(unreadable)?;
    let mut matching: Vec<(String, SecretInfo)> = all
        .into_iter()
        .filter(|s| target.is_none_or(|t| s.targets.iter().any(|b| b == t)))
        .map(|s| (s.name.clone(), s))
        .collect();
    matching.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let answer = app_api::page(
        matching,
        after.as_deref(),
        limit,
        |last| cursor(last, target, None),
        |_, s| shown(&s),
    );
    Ok(axum::Json(answer).into_response())
}

/// `SecretWrite`, checked: its targets, and its value as a [`Secret`]. Messages never hold the
/// value.
fn secret_write(doc: Value) -> Result<(Vec<String>, Secret), ApiError> {
    let fail = |pointer: &str, detail: String| ApiError::fields(vec![body_error(pointer, detail)]);
    let Value::Object(mut fields) = doc else {
        return Err(fail(
            "",
            "the body must be a JSON object (SecretWrite)".into(),
        ));
    };
    if let Some(extra) = fields
        .keys()
        .find(|k| !["value", "targets"].contains(&k.as_str()))
    {
        return Err(fail(
            &format!("/{extra}"),
            format!("/{extra} isn't a member of SecretWrite"),
        ));
    }
    let value = match fields.remove("value") {
        None => {
            return Err(fail(
                "/value",
                "/value is required: every write carries the secret's value".into(),
            ));
        }
        Some(Value::String(v)) => Secret::new(v.into_bytes()),
        Some(_) => return Err(fail("/value", "/value must be a string".into())),
    };
    if !valid_secret_value(value.expose()) {
        return Err(fail("/value", value_refusal()));
    }
    let Some(Value::Array(items)) = fields.remove("targets") else {
        return Err(fail(
            "/targets",
            format!("/targets is required: an array of 1 to {MAX_SECRET_TARGETS} target names"),
        ));
    };
    if items.is_empty() || items.len() > MAX_SECRET_TARGETS {
        return Err(fail(
            "/targets",
            format!("/targets must name 1 to {MAX_SECRET_TARGETS} targets"),
        ));
    }
    let mut targets: Vec<String> = Vec::with_capacity(items.len());
    for (i, item) in items.into_iter().enumerate() {
        let at = format!("/targets/{i}");
        match item {
            Value::String(t) if !valid_target_name(&t) => {
                return Err(fail(
                    &at,
                    format!("{at} {t:?} must match ^[a-z0-9][a-z0-9-]{{0,62}}$"),
                ));
            }
            Value::String(t) if targets.contains(&t) => {
                return Err(fail("/targets", format!("/targets names {t} twice")));
            }
            Value::String(t) => targets.push(t),
            _ => return Err(fail(&at, format!("{at} must be a string"))),
        }
    }
    Ok((targets, value))
}

/// A value's refusal at `/value`: [`SECRET_VALUE_RULE`].
fn value_refusal() -> String {
    format!("/value must be {SECRET_VALUE_RULE}")
}

/// A secret's refusal, as problem details.
fn refused(name: &str, why: SecretRefusal) -> ApiError {
    match why {
        SecretRefusal::Exists => ApiError::new(
            Code::Exists,
            format!("a secret named {name} exists: send If-Match with its ETag to replace it"),
        ),
        SecretRefusal::NotFound => ApiError::new(Code::NotFound, format!("no secret {name}")),
        SecretRefusal::Stale => ApiError::new(
            Code::Stale,
            format!("{name} changed since its ETag was read: read it again"),
        ),
        SecretRefusal::Invalid(reason) => {
            tracing::warn!(secret = %name, %reason, "admin: the vault refused a write");
            ApiError::new(Code::Internal, format!("the vault refused it: {reason}"))
        }
    }
}

/// Appends the secret's audit entry as `actor`.
async fn audit(
    state: &AppState,
    actor: String,
    name: String,
    event: Event,
) -> Result<(), ApiError> {
    let now = salsa_control::store::now();
    state
        .db
        .run(move |s| s.audit_append(&actor, &name, &event, now).map(|_| ()))
        .await
        .map_err(ApiError::store_failed)
}

/// `PUT /admin/secrets/{name}`: writes (201) or replaces (200) the secret, by its precondition,
/// with its value.
pub(crate) async fn put(
    state: &AppState,
    raw: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
    actor: String,
) -> Result<Response, ApiError> {
    let name = name_or_400(
        raw,
        valid_secret_name,
        "must match ^[a-z0-9][a-z0-9._-]{0,62}$",
    )?;
    no_query(uri, "admin_secret_put")?;
    let (targets, value) = secret_write(json_body(headers, body).await?)?;
    // A short value only for desktops alone (a Mac account's password can be short).
    if value.expose().len() < MASKED_SECRET_MIN {
        let bound = targets.clone();
        let desktops = state
            .db
            .run(move |s| s.only_desktops(&bound))
            .await
            .map_err(ApiError::store_failed)?;
        if !desktops {
            return Err(ApiError::fields(vec![body_error(
                "/value",
                value_refusal(),
            )]));
        }
    }
    let precondition = precondition(headers, true)?;
    let (info, created) = state
        .keys
        .put_secret(name.clone(), targets, value, precondition)
        .await
        .map_err(unreadable)?
        .map_err(|why| refused(&name, why))?;
    let event = Event::SecretSet {
        targets: info.targets.clone(),
        replaced: !created,
    };
    audit(state, actor, name.clone(), event).await?;
    tracing::info!(secret = %name, created, "admin: secret written");
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok(tagged(status, shown(&info)))
}

/// `DELETE /admin/secrets/{name}`: 204.
pub(crate) async fn delete(
    state: &AppState,
    raw: &str,
    uri: &Uri,
    headers: &HeaderMap,
    actor: String,
) -> Result<Response, ApiError> {
    let name = name_or_404(raw, valid_secret_name, "secret")?;
    no_query(uri, "admin_secret_delete")?;
    let precondition = precondition(headers, false)?;
    state
        .keys
        .remove_secret(name.clone(), precondition)
        .await
        .map_err(unreadable)?
        .map_err(|why| refused(&name, why))?;
    audit(state, actor, name.clone(), Event::SecretRemoved).await?;
    tracing::info!(secret = %name, "admin: secret removed");
    Ok(StatusCode::NO_CONTENT.into_response())
}
