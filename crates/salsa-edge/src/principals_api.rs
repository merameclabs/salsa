//! Service principals, as an admin manages them (Agents' access): `admin_principal_list`,
//! `admin_principal_get`, `admin_principal_needs`, `admin_principal_put` and `admin_principal_delete` under
//! `/api/v1/admin/principals`, after the admin check. The CLI's `salsa principal` does the
//! same from the store.
//!
//! - **A principal's settings** are one `PrincipalSettings` document: its public key (a P-256
//!   JWK, never a private one) and its roles. Its tag is a hash of the document.
//! - **A create** (`If-None-Match: *`) registers a key the caller made: the app makes it with
//!   WebCrypto in the browser, and the private key never reaches the server. A key another
//!   principal has is refused.
//! - **A replace** (`If-Match`) changes the roles alone: a principal's key never changes (remove
//!   it and add it again), so its tokens stay bound to the key it was made with.
//! - **A delete** refuses its tokens from their next request, as `salsa principal remove` does.
//! - Each change is audited as the caller: `principal.added`, `principal.changed`,
//!   `principal.removed`, subject the principal's id.

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::principals::{
    self, Put, Refusal, ServicePrincipal, principal_etag, settings_document,
};
use salsa_control::ticket::Jwk;
use salsa_ipc::time::rfc3339;
use serde_json::{Value, json};

use crate::AppState;
use crate::admin_api::{Admin, json_body_within, name_or_400, name_or_404, precondition, tagged};
use crate::api::{ApiError, Code, FieldError};
use crate::app_api::{
    self, body_error, no_query, paging, query_error, query_params, unknown_members,
};

/// The most bytes of `admin_principal_put`'s body.
pub const MAX_BODY: usize = 4096;

/// The most roles a principal holds.
pub const MAX_ROLES: usize = 64;

/// The name rule, as the errors say it.
const NAME_RULE: &str = "must match ^[a-z0-9][a-z0-9-]{0,62}$";

fn valid_name(name: &str) -> bool {
    principals::check_name(name).is_ok()
}

/// `AdminPrincipal`.
fn admin_principal(state: &AppState, p: &ServicePrincipal) -> Value {
    let killed = state
        .kills
        .in_force(&p.id)
        .map(|k| json!({"kill": k.kill, "at": rfc3339(k.at), "by": k.by, "reason": k.reason}));
    json!({
        "name": p.name,
        "id": p.id,
        "settings": settings_document(p),
        "jkt": p.jkt,
        "created_at": rfc3339(p.created_at),
        "killed": killed,
        "etag": principal_etag(p),
    })
}

/// `GET /admin/principals`: by name, paged.
pub(crate) async fn list(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    let mut errors = Vec::new();
    let params = query_params(
        uri,
        "admin_principal_list",
        &["limit", "cursor"],
        &mut errors,
    );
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
    let all = state
        .db
        .run(|s| s.list_principals())
        .await
        .map_err(ApiError::store_failed)?;
    let items = all.into_iter().map(|p| (p.name.clone(), p)).collect();
    let answer = app_api::page(
        items,
        after.as_deref(),
        limit,
        |last| app_api::cursor(last, None, None),
        |_, p| admin_principal(state, &p),
    );
    Ok(axum::Json(answer).into_response())
}

/// `GET /admin/principals/{name}`.
pub(crate) async fn get(state: &AppState, raw: &str, uri: &Uri) -> Result<Response, ApiError> {
    let name = name_or_404(raw, valid_name, "principal")?;
    no_query(uri, "admin_principal_get")?;
    let lookup = name.clone();
    let found = state
        .db
        .run(move |s| s.principal_named(&lookup))
        .await
        .map_err(ApiError::store_failed)?
        .ok_or_else(|| not_found(&name))?;
    Ok(tagged(StatusCode::OK, admin_principal(state, &found)))
}

/// `GET /admin/principals/{name}/needs?target=…[&provider=…]`: what it still needs to work on the
/// target, the lines of `salsa principal check`.
pub(crate) async fn needs(state: &AppState, raw: &str, uri: &Uri) -> Result<Response, ApiError> {
    let name = name_or_404(raw, valid_name, "principal")?;
    let mut errors = Vec::new();
    let params = query_params(
        uri,
        "admin_principal_needs",
        &["target", "provider"],
        &mut errors,
    );
    let get = |param: &str| {
        params
            .iter()
            .find(|(n, _)| *n == param)
            .map(|(_, v)| v.to_string())
    };
    let (target, provider) = (get("target"), get("provider"));
    if target.is_none() && errors.is_empty() {
        errors.push(query_error("target", "is required"));
    }
    for (param, value) in [("target", &target), ("provider", &provider)] {
        if value
            .as_deref()
            .is_some_and(|v| !salsa_control::validate::valid_name(v))
        {
            errors.push(query_error(param, NAME_RULE));
        }
    }
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    let (who, target) = (name.clone(), target.unwrap_or_default());
    let found = state
        .db
        .run(move |s| {
            if s.principal_named(&who)?.is_none() {
                return Ok(None);
            }
            salsa_control::needs::of(s, &who, &target, provider.as_deref()).map(Some)
        })
        .await
        .map_err(ApiError::store_failed)?
        .ok_or_else(|| not_found(&name))?;
    let items: Vec<Value> = found
        .iter()
        .map(|n| {
            json!({
                "what": n.what,
                "text": n.text,
                "mend": n.mend.as_ref().map(|m| json!({"do": m.name(), "with": m.subject()})),
            })
        })
        .collect();
    Ok(axum::Json(json!({
        "met": found.iter().all(|n| n.mend.is_none()),
        "needs": items,
    }))
    .into_response())
}

fn not_found(name: &str) -> ApiError {
    ApiError::new(Code::NotFound, format!("no principal {name}"))
}

/// `PrincipalSettings`, checked: each member that breaks its rule named by its pointer. Roles
/// sorted.
fn check(doc: &Value) -> Result<(Jwk, Vec<String>), Vec<FieldError>> {
    let Value::Object(fields) = doc else {
        return Err(vec![body_error(
            "",
            "must be an object: {\"jwk\", \"roles\"}",
        )]);
    };
    let mut errors = unknown_members(fields, &["jwk", "roles"], "PrincipalSettings");
    let jwk = match fields.get("jwk") {
        Some(value) => {
            let jwk = Jwk::from_value(value);
            if jwk.is_none() {
                errors.push(body_error(
                    "/jwk",
                    "must be exactly a P-256 public key: {\"kty\":\"EC\",\"crv\":\"P-256\",\"x\",\"y\"}, \
                     with no other member (never the private key's d)",
                ));
            }
            jwk
        }
        None => {
            errors.push(body_error("/jwk", "is required"));
            None
        }
    };
    let mut roles: Vec<String> = Vec::new();
    match fields.get("roles") {
        Some(Value::Array(items)) => {
            if items.len() > MAX_ROLES {
                errors.push(body_error("/roles", "may list at most 64 roles"));
            }
            for (i, item) in items.iter().enumerate() {
                let pointer = format!("/roles/{i}");
                match item {
                    Value::String(role) if !salsa_control::validate::valid_name(role) => {
                        errors.push(body_error(&pointer, NAME_RULE));
                    }
                    Value::String(role) if roles.contains(role) => {
                        errors.push(body_error(&pointer, "repeats a role: each is listed once"));
                    }
                    Value::String(role) => roles.push(role.clone()),
                    _ => errors.push(body_error(&pointer, "must be a role's name, a string")),
                }
            }
        }
        Some(_) => errors.push(body_error("/roles", "must be a list of role names")),
        None => errors.push(body_error("/roles", "is required")),
    }
    match jwk {
        Some(jwk) if errors.is_empty() => {
            roles.sort();
            Ok((jwk, roles))
        }
        _ => Err(errors),
    }
}

/// `PUT /admin/principals/{name}`: 201 with the principal made, or 200 with it replaced.
pub(crate) async fn put(
    state: &AppState,
    raw: &str,
    actor: String,
    admin: Admin,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let name = name_or_400(raw, valid_name, NAME_RULE)?;
    no_query(uri, "admin_principal_put")?;
    let doc = json_body_within(headers, body, MAX_BODY).await?;
    let (jwk, roles) = check(&doc).map_err(ApiError::fields)?;
    let precondition = precondition(headers, true)?;
    let now = salsa_control::store::now();
    let who = name.clone();
    let done = state
        .db
        .run(move |s| {
            s.put_principal(
                &who,
                &jwk,
                &roles,
                &precondition,
                admin.sysadmin(),
                &actor,
                now,
            )
        })
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|refusal| refused(refusal, &name))?;
    let (status, written) = match done {
        Put::Created(p) => (StatusCode::CREATED, p),
        Put::Replaced(p) => (StatusCode::OK, p),
    };
    tracing::info!(
        principal = %written.id,
        name = %written.name,
        roles = ?written.roles,
        created = status == StatusCode::CREATED,
        "admin: principal written"
    );
    Ok(tagged(status, admin_principal(state, &written)))
}

/// `DELETE /admin/principals/{name}`: 204.
pub(crate) async fn delete(
    state: &AppState,
    raw: &str,
    actor: String,
    admin: Admin,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    let name = name_or_404(raw, valid_name, "principal")?;
    no_query(uri, "admin_principal_delete")?;
    let precondition = precondition(headers, false)?;
    let now = salsa_control::store::now();
    let who = name.clone();
    let id = state
        .db
        .run(move |s| s.delete_principal(&who, &precondition, admin.sysadmin(), &actor, now))
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|refusal| refused(refusal, &name))?;
    tracing::info!(principal = %id, name = %name, "admin: principal removed");
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn refused(refusal: Refusal, name: &str) -> ApiError {
    match refusal {
        Refusal::NotFound => not_found(name),
        Refusal::Exists => ApiError::new(
            Code::Exists,
            format!(
                "a principal named {name} exists: send If-Match with its ETag to change its roles"
            ),
        ),
        Refusal::Stale => ApiError::new(
            Code::Stale,
            format!("principal {name} changed since its ETag was read: read it again"),
        ),
        Refusal::KeyTaken(other) => ApiError::fields(vec![body_error(
            "/jwk",
            format!("principal {other} has this key: make a new one"),
        )]),
        Refusal::Reserved(reserved) => crate::admin_api::reserved(&reserved),
        Refusal::KeyChanged => ApiError::fields(vec![body_error(
            "/jwk",
            "a principal's key never changes: remove the principal and add it again with the new key",
        )]),
    }
}
