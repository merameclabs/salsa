//! A hosted MCP client's authorization request, as the app's consent page reads and decides it:
//! `authorization_request_get` and
//! `authorization_request_decide`, `GET` and `POST /api/v1/me/authorization-requests/{id}`, with
//! the `session` scheme alone, as a person's other agents' access (`me_agents_api`). Both are
//! `oauth::server`'s [`read`] and [`decide_as`].
//!
//! - **The order:** the API's steps run in `app_api`; then here the query, the body, the caller's
//!   kind (`--dev`'s browser is no person: 403; it has no authorization server either), and the
//!   request: unknown, expired, decided or another person's is 404.
//! - **The read's answer** is one of three states: `consent` (what the page shows), `redirect`
//!   (a remembered consent's code, or an error for the client, where the page goes at once), or
//!   `refused`: the client can't be used (`invalid_client`, `invalid_redirect_uri`), which the
//!   page says. Every state but `consent` ends the request.
//! - **The decision** is `{"decision": "allow" | "deny", "targets"?: [NAME…]}`, each member that
//!   breaks its rule named by JSON Pointer; a target the consent answer didn't list is one, and
//!   leaves the request waiting. The answer is `{"location": URL}`: the client's redirect URI
//!   with a code, or with `access_denied`.
//! - **Nothing here logs** a code or `state`: a location goes to the browser alone.

use axum::body::Body;
use axum::http::{HeaderMap, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, Code};
use crate::app_api::{self, body_error, no_query, percent_decode};
use crate::auth::Authed;
use crate::oauth::server::{Decision, End, MAX_CONSENT_TARGETS, decide_as, read};

/// The most bytes of a decision's body.
pub const MAX_BODY: usize = 4096;

/// The signed-in person, or 403 for `--dev`'s browser.
fn person(session: Option<&Authed>) -> Result<&Authed, ApiError> {
    session.ok_or_else(|| {
        ApiError::new(
            Code::Forbidden,
            "an app's authorization request is for a person who signs in",
        )
    })
}

fn unknown() -> ApiError {
    ApiError::new(
        Code::NotFound,
        "no such authorization request of yours: it is unknown, expired or already decided; \
         start again from the app",
    )
}

/// An end other than a redirect, as problem details.
fn problem(end: End) -> ApiError {
    match end {
        End::Unknown => unknown(),
        End::Error(e) => e,
        End::NotYours(name) => ApiError::fields(vec![body_error(
            "/targets",
            format!("you may not use target {name}"),
        )]),
        End::TooMany(what) => ApiError::new(
            Code::Busy,
            format!("too many {what} in progress: try again in a moment"),
        ),
        End::Redirect(_) => unreachable!("a redirect is an answer"),
    }
}

/// `GET /me/authorization-requests/{id}`: the request's consent answer, `redirect` or `refused`.
pub(crate) async fn get(
    state: &AppState,
    session: Option<&Authed>,
    raw: &str,
    uri: &Uri,
) -> Result<Response, ApiError> {
    no_query(uri, "authorization_request_get")?;
    let user = &person(session)?.user_id;
    let id = percent_decode(raw).ok_or_else(unknown)?;
    let answer = match read(state, user, &id).await {
        Ok(answer) => answer,
        Err(End::Redirect(location)) => json!({"state": "redirect", "location": location}),
        Err(End::Error(e)) if matches!(e.code, Code::InvalidClient | Code::InvalidRedirectUri) => {
            json!({"state": "refused", "code": e.code.as_str(), "detail": e.message})
        }
        Err(end) => return Err(problem(end)),
    };
    Ok(axum::Json(answer).into_response())
}

/// `AuthorizationDecision`: exactly `{decision, targets?}`, `targets` (1–32 distinct names) with
/// `allow` alone. Whether the names are the person's is the request's to say.
fn decision_body(doc: Value) -> Result<Decision, ApiError> {
    let Value::Object(mut fields) = doc else {
        return Err(ApiError::fields(vec![body_error(
            "",
            "must be an object: {\"decision\", \"targets\"}",
        )]));
    };
    let mut errors =
        app_api::unknown_members(&fields, &["decision", "targets"], "AuthorizationDecision");
    let allow = match fields.remove("decision").as_ref().and_then(Value::as_str) {
        Some("allow") => Some(true),
        Some("deny") => Some(false),
        _ => {
            errors.push(body_error("/decision", "is required: allow or deny"));
            None
        }
    };
    let targets = match fields.remove("targets") {
        None => None,
        Some(_) if allow == Some(false) => {
            errors.push(body_error("/targets", "only an allow narrows the targets"));
            None
        }
        Some(v) => {
            let names = crate::api::distinct_strings(v, MAX_CONSENT_TARGETS);
            if names.is_none() {
                errors.push(body_error(
                    "/targets",
                    "must be 1 to 32 distinct names of targets you may use",
                ));
            }
            names
        }
    };
    match allow {
        Some(true) if errors.is_empty() => Ok(Decision::Allow(targets)),
        Some(false) if errors.is_empty() => Ok(Decision::Deny),
        _ => Err(ApiError::fields(errors)),
    }
}

/// `POST /me/authorization-requests/{id}`: the person's decision; the answer is the location the
/// browser goes to.
pub(crate) async fn decide(
    state: &AppState,
    session: Option<&Authed>,
    raw: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    no_query(uri, "authorization_request_decide")?;
    let doc = crate::admin_api::json_body_within(headers, body, MAX_BODY).await?;
    let decided = decision_body(doc)?;
    let user = &person(session)?.user_id;
    let id = percent_decode(raw).ok_or_else(unknown)?;
    match decide_as(state, user, &id, decided).await {
        End::Redirect(location) => Ok(axum::Json(json!({ "location": location })).into_response()),
        end => Err(problem(end)),
    }
}
