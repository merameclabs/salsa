//! A person's push subscriptions through the API: `push_subscription_list`,
//! `push_subscription_create` and `push_subscription_delete` under `/api/v1/me/push-subscriptions`,
//! with the `session` scheme alone: a subscription is a browser's, which turns notifications on in
//! Preferences.
//!
//! - **The order:** the API's steps run in `app_api`; then here the query, the body (its size and
//!   shape, `If-Match`), the caller's kind (a person, or `--dev`'s browser), the endpoint, and the
//!   subscription, each answering its first failure.
//! - **Whose:** the caller's alone. Another's subscription is 404, as one that doesn't exist; an
//!   endpoint another person subscribed with moves to the caller (the browser is theirs now).
//! - **The list** answers the push key's public key too (`application_server_key`, base64url), which
//!   a browser subscribes with: the keys process makes the key at its first use.
//! - **What a subscription shows:** its id, its push service's origin, the browser's user agent and
//!   when it was made. Never its endpoint (a capability) or its keys: the browser has them.
//! - **A subscription's tag** is a hash of its id and creation time.
//! - **Not audited:** a subscription changes no one's access. Logs name the principal, the id and
//!   the push service's origin.

use axum::body::Body;
use axum::http::header::{IF_MATCH, USER_AGENT};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use salsa_control::Principal;
use salsa_control::push::{Subscription, check_keys, id_of, is_id, origin_of};
use salsa_ipc::time::rfc3339;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::AppState;
use crate::admin_api::tagged;
use crate::api::{ApiError, Code};
use crate::app_api::{body_error, no_query, paging, query_params, unknown_members};
use crate::push::Endpoint;

/// The largest `push_subscription_create` body, in bytes.
pub const MAX_BODY: usize = 4096;

/// One of the three, found by its method and the path after `/api/v1/me/push-subscriptions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PushOp {
    List,
    Create,
    /// The path's `{id}` segment, as sent.
    Delete(String),
}

impl PushOp {
    /// The operation `method` and `rest` (the path after `/api/v1/me/push-subscriptions`) name.
    pub(crate) fn find(method: &axum::http::Method, rest: &str) -> Option<Self> {
        use axum::http::Method;
        match (method, rest) {
            (&Method::GET, "") => Some(Self::List),
            (&Method::POST, "") => Some(Self::Create),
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
            Self::List => "push_subscription_list",
            Self::Create => "push_subscription_create",
            Self::Delete(_) => "push_subscription_delete",
        }
    }
}

/// The operation, for `principal`.
pub(crate) async fn serve(
    state: &AppState,
    op: &PushOp,
    principal: Principal,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    match op {
        PushOp::List => list(state, principal, uri).await,
        PushOp::Create => create(state, principal, uri, headers, body).await,
        PushOp::Delete(raw) => delete(state, principal, raw, uri, headers).await,
    }
}

/// The caller's id: a person's, or `--dev`'s browser's.
fn owner(principal: &Principal) -> Result<String, ApiError> {
    match principal {
        Principal::Dev | Principal::User(_) => Ok(principal.id().to_owned()),
        _ => Err(ApiError::new(
            Code::Forbidden,
            "push subscriptions belong to a person's browsers",
        )),
    }
}

/// A subscription's tag: `"` + 32 hex digits of SHA-256 over its id and creation + `"`.
pub(crate) fn etag(s: &Subscription) -> String {
    let digest = Sha256::digest(format!("{}\n{}", s.id, rfc3339(s.created_at)).as_bytes());
    format!("\"{}\"", &salsa_ipc::hex(&digest)[..32])
}

/// `PushSubscription`: `{id, origin, user_agent, created_at, etag}`.
fn shown(s: &Subscription) -> Value {
    json!({
        "id": s.id,
        "origin": origin_of(&s.endpoint),
        "user_agent": s.user_agent,
        "created_at": rfc3339(s.created_at),
        "etag": etag(s),
    })
}

/// `GET /me/push-subscriptions`: the caller's, newest first, and the push key's public key.
async fn list(state: &AppState, principal: Principal, uri: &Uri) -> Result<Response, ApiError> {
    let mut errors = Vec::new();
    let params = query_params(
        uri,
        "push_subscription_list",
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
    let who = owner(&principal)?;
    let key = crate::notify::public_key(state).await.map_err(|e| {
        tracing::warn!("the push key: {e}");
        ApiError::new(Code::Internal, "the push key couldn't be read")
    })?;
    let all = state
        .db
        .run(move |s| s.push_subscriptions(&who))
        .await
        .map_err(ApiError::store_failed)?;
    // Sorted by key: newest first, as `{created_at descending}{id}`.
    let mut items: Vec<(String, Subscription)> = all
        .into_iter()
        .map(|s| (format!("{:016x}{}", i64::MAX - s.created_at, s.id), s))
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    let mut answer = crate::app_api::page(
        items,
        after.as_deref(),
        limit,
        |last| crate::app_api::cursor(last, None, None),
        |_, s| shown(&s),
    );
    answer["application_server_key"] = Value::String(key);
    Ok(axum::Json(answer).into_response())
}

/// A base64url member of `keys`, decoded.
fn key_member(keys: &serde_json::Map<String, Value>, name: &str) -> Result<Vec<u8>, String> {
    match keys.get(name) {
        Some(Value::String(text)) => URL_SAFE_NO_PAD
            .decode(text.trim_end_matches('='))
            .map_err(|_| "must be base64url".to_owned()),
        Some(_) => Err("must be a string, base64url".to_owned()),
        None => Err("is required".to_owned()),
    }
}

/// `POST /me/push-subscriptions`: the browser's subscription, `{endpoint, keys: {p256dh, auth}}`
/// as `PushSubscription.toJSON()` has them. 201 when it is new to the caller, 200 when the caller
/// had it.
async fn create(
    state: &AppState,
    principal: Principal,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    no_query(uri, "push_subscription_create")?;
    let doc = crate::admin_api::json_body_within(headers, body, MAX_BODY).await?;
    let Value::Object(fields) = &doc else {
        return Err(ApiError::fields(vec![body_error(
            "",
            "the body must be a PushSubscriptionCreate object",
        )]));
    };
    let mut errors = unknown_members(fields, &["endpoint", "keys"], "PushSubscriptionCreate");
    let endpoint = match fields.get("endpoint") {
        Some(Value::String(e)) => match Endpoint::parse(e, &state.config.targets.push_services) {
            Ok(_) => Some(e.clone()),
            Err(why) => {
                errors.push(body_error("/endpoint", format!("the endpoint {why}")));
                None
            }
        },
        Some(_) => {
            errors.push(body_error("/endpoint", "must be a string, a URL"));
            None
        }
        None => {
            errors.push(body_error("/endpoint", "is required"));
            None
        }
    };
    let mut keys = None;
    match fields.get("keys") {
        Some(Value::Object(k)) => {
            errors.extend(
                unknown_members(k, &["p256dh", "auth"], "PushSubscriptionKeys")
                    .into_iter()
                    .map(|mut e| {
                        e.name = format!("/keys{}", e.name);
                        e
                    }),
            );
            let p256dh = key_member(k, "p256dh");
            let auth = key_member(k, "auth");
            match (p256dh, auth) {
                (Ok(p), Ok(a)) => match check_keys(&p, &a) {
                    Ok(()) => keys = Some((p, a)),
                    Err((member, why)) => errors.push(body_error(&format!("/keys/{member}"), why)),
                },
                (p, a) => {
                    if let Err(why) = p {
                        errors.push(body_error("/keys/p256dh", why));
                    }
                    if let Err(why) = a {
                        errors.push(body_error("/keys/auth", why));
                    }
                }
            }
        }
        Some(_) => errors.push(body_error("/keys", "must be an object: {p256dh, auth}")),
        None => errors.push(body_error("/keys", "is required")),
    }
    let (Some(endpoint), Some((p256dh, auth)), true) = (endpoint, keys, errors.is_empty()) else {
        return Err(ApiError::fields(errors));
    };
    let who = owner(&principal)?;
    let user_agent: String = headers
        .get(USER_AGENT)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(salsa_control::push::MAX_USER_AGENT)
        .collect();
    let sub = Subscription {
        id: id_of(&endpoint),
        principal: who.clone(),
        endpoint,
        p256dh,
        auth,
        user_agent,
        created_at: salsa_control::store::now(),
    };
    let kept = sub.clone();
    let new = state
        .db
        .run(move |s| s.put_push_subscription(&kept))
        .await
        .map_err(ApiError::store_failed)?;
    tracing::info!(principal = %who, subscription = %sub.id, origin = %origin_of(&sub.endpoint), new, "push subscription written");
    let status = if new {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok(tagged(status, shown(&sub)))
}

/// `DELETE /me/push-subscriptions/{id}`, by its precondition.
async fn delete(
    state: &AppState,
    principal: Principal,
    raw: &str,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    no_query(uri, "push_subscription_delete")?;
    let Some(tag) = headers
        .get(IF_MATCH)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).trim().to_owned())
    else {
        return Err(ApiError::new(
            Code::PreconditionRequired,
            "send If-Match with the subscription's ETag (or *)",
        ));
    };
    let who = owner(&principal)?;
    let id = crate::app_api::percent_decode(raw).unwrap_or_default();
    let not_found = || ApiError::new(Code::NotFound, "no such push subscription of yours");
    if !is_id(&id) {
        return Err(not_found());
    }
    let (owner_id, which) = (who.clone(), id.clone());
    let removed = state
        .db
        .run(move |s| {
            let Some(sub) = s
                .push_subscriptions(&owner_id)?
                .into_iter()
                .find(|s| s.id == which)
            else {
                return Ok(None);
            };
            if tag != "*" && tag != etag(&sub) {
                return Ok(Some(false));
            }
            Ok(Some(s.remove_push_subscription(&owner_id, &which)?))
        })
        .await
        .map_err(ApiError::store_failed)?;
    match removed {
        Some(true) => {
            tracing::info!(principal = %who, subscription = %id, "push subscription removed");
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        Some(false) => Err(ApiError::new(
            Code::Stale,
            "that isn't this subscription's ETag: read your push subscriptions again",
        )),
        None => Err(not_found()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_three_are_found_by_method_and_path() {
        use axum::http::Method;
        assert_eq!(PushOp::find(&Method::GET, ""), Some(PushOp::List));
        assert_eq!(PushOp::find(&Method::POST, ""), Some(PushOp::Create));
        assert_eq!(
            PushOp::find(&Method::DELETE, "/ps-1"),
            Some(PushOp::Delete("ps-1".into()))
        );
        for (m, rest) in [
            (Method::PUT, ""),
            (Method::DELETE, ""),
            (Method::DELETE, "/"),
            (Method::DELETE, "/a/b"),
            (Method::GET, "/ps-1"),
        ] {
            assert_eq!(PushOp::find(&m, rest), None, "{m} {rest}");
        }
    }
}
