//! The token endpoint's grants for hosted MCP clients, in login mode:
//! `authorization_code` with PKCE, and `refresh_token` with rotation. Both are public clients:
//! client authentication of any kind is refused, and a `DPoP` header is ignored. A code is taken
//! before it is checked, and a spent code or a used refresh token revokes its grant.
//!
//! The answer is a client token for the cell's MCP server, and a new refresh token when the
//! client gets them. `token issued` names the client principal, the grant type, the grant and the
//! assurance; never a code, a verifier or a token.

use std::collections::HashMap;

use axum::Json;
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use salsa_control::oauth::client_token::{CLIENT_TOKEN_TTL_S, SCOPE, Subject};
use salsa_control::oauth::clients::{Revocation, composite};
use salsa_control::oauth::code::{self, Redemption};
use salsa_control::oauth::{cimd, refresh};
use salsa_control::store;
use serde_json::json;
use zeroize::Zeroizing;

use super::{bad_request, oauth_error, store_failed};
use crate::AppState;

/// `token refused`, and the OAuth error answer (400).
fn refused(error: &str, check: &str, reason: &str, description: &str) -> Response {
    tracing::warn!(check, reason, error, "token refused");
    oauth_error(StatusCode::BAD_REQUEST, error, description)
}

/// Check 1: `client_id` is sent, and no client authentication. The client's `client_id`, or the
/// refusal to answer.
fn public_client<'a>(
    params: &'a HashMap<String, String>,
    headers: &HeaderMap,
) -> Result<&'a str, Box<Response>> {
    if params.contains_key("client_secret")
        || params.contains_key("client_assertion")
        || headers.contains_key(AUTHORIZATION)
    {
        return Err(Box::new(bad_request(
            StatusCode::UNAUTHORIZED,
            "invalid_client",
            "this server's clients are public: send no client authentication",
        )));
    }
    params.get("client_id").map(String::as_str).ok_or_else(|| {
        Box::new(bad_request(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "client_id is missing",
        ))
    })
}

fn server(state: &AppState) -> &super::server::Server {
    state
        .authz
        .as_deref()
        .expect("the token endpoint's grants exist in login mode only")
}

/// `grant_type=authorization_code`: its checks, in order.
pub(crate) async fn authorization_code(
    state: &AppState,
    headers: &HeaderMap,
    params: &HashMap<String, String>,
) -> Response {
    let s = server(state);
    // 1. A public client.
    let client_id = match public_client(params, headers) {
        Ok(client_id) => client_id,
        Err(response) => return *response,
    };
    let param = |name: &str| params.get(name).map(String::as_str);
    let Some(code) = param("code").map(|c| Zeroizing::new(c.to_owned())) else {
        return bad_request(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "code is missing",
        );
    };
    // 2–6. The code: taken now, whatever follows.
    let sent = Redemption {
        client_id,
        redirect_uri: param("redirect_uri").unwrap_or_default(),
        verifier: param("code_verifier").unwrap_or_default(),
        resource: param("resource"),
    };
    let binding = match s.codes.redeem(&code, &sent) {
        Ok(binding) => binding,
        Err(e) => {
            if let code::Refused::Replayed { grant } = &e {
                let grant = grant.clone();
                let revoked = state
                    .db
                    .run(move |st| st.revoke_grant(&grant, None, Revocation::Replay, store::now()))
                    .await;
                match revoked {
                    Ok(Some(grant)) => {
                        super::server::revoked_grant(state, &grant, Revocation::Replay);
                    }
                    Ok(None) => {}
                    Err(e) => return store_failed(e),
                }
            }
            let (error, description) = match e {
                code::Refused::Resource => ("invalid_target", "the resource isn't the code's"),
                code::Refused::Unknown => ("invalid_grant", "the code is unknown or expired"),
                code::Refused::Replayed { .. } => (
                    "invalid_grant",
                    "the code was used before: its grant is revoked",
                ),
                code::Refused::Client => ("invalid_grant", "the code was issued to another client"),
                code::Refused::RedirectUri => (
                    "invalid_grant",
                    "redirect_uri isn't the authorization request's",
                ),
                code::Refused::Pkce => (
                    "invalid_grant",
                    "the code_verifier doesn't match the code_challenge",
                ),
            };
            return refused(error, "code", e.reason(), description);
        }
    };
    // 7. The grant and the user still exist.
    let subject = binding.subject;
    let (grant, user, client) = (
        subject.grant.clone(),
        subject.user.clone(),
        subject.client.clone(),
    );
    let (assurance, refresh) = (subject.assurance, binding.refresh);
    // And with a refresh token, a new one on the grant.
    let live = state
        .db
        .run(move |st| {
            if st.live_grant(&grant, &user, &client)?.is_none() {
                return Ok(None);
            }
            let now = store::now();
            st.touch_grant(&grant, assurance, now)?;
            let token = if refresh {
                Some(st.issue_refresh_token(&grant, assurance, now)?)
            } else {
                None
            };
            Ok(Some(token))
        })
        .await;
    let token = match live {
        Ok(Some(token)) => token,
        Ok(None) => {
            return refused(
                "invalid_grant",
                "code",
                "grant",
                "the code's grant was revoked",
            );
        }
        Err(e) => return store_failed(e),
    };
    answer(state, &subject, token, "authorization_code")
}

/// `grant_type=refresh_token`: the token by its hash (unknown, used before, expired), its
/// client, the resource; then it rotates.
pub(crate) async fn refresh_token(
    state: &AppState,
    headers: &HeaderMap,
    params: &HashMap<String, String>,
) -> Response {
    let s = server(state);
    let client_id = match public_client(params, headers) {
        Ok(client_id) => client_id.to_owned(),
        Err(response) => return *response,
    };
    let Some(token) = params
        .get("refresh_token")
        .map(|t| Zeroizing::new(t.clone()))
    else {
        return bad_request(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "refresh_token is missing",
        );
    };
    let resource_ok = params
        .get("resource")
        .is_none_or(|r| cimd::same_resource(r, &s.resource));
    let rotated = state
        .db
        .run(move |st| st.rotate_refresh_token(&token, &client_id, resource_ok, store::now()))
        .await;
    let rotated = match rotated {
        Ok(Ok(rotated)) => rotated,
        Ok(Err(refusal)) => {
            if let refresh::Refused::Replayed(grant) = &refusal {
                super::server::revoked_grant(state, grant, Revocation::Replay);
            }
            let (error, description) = match &refusal {
                refresh::Refused::Resource => (
                    "invalid_target",
                    "the resource isn't this server's MCP endpoint",
                ),
                refresh::Refused::Unknown => ("invalid_grant", "the refresh token is unknown"),
                refresh::Refused::Replayed(_) => (
                    "invalid_grant",
                    "the refresh token was used before: its grant is revoked",
                ),
                refresh::Refused::Expired => ("invalid_grant", "the refresh token has expired"),
                refresh::Refused::Client => (
                    "invalid_grant",
                    "the refresh token was issued to another client",
                ),
            };
            return refused(error, "refresh", refusal.reason(), description);
        }
        Err(e) => return store_failed(e),
    };
    let subject = rotated.grant.subject(rotated.assurance);
    answer(state, &subject, Some(rotated.token), "refresh_token")
}

/// The token answer: its members, in order.
fn answer(
    state: &AppState,
    subject: &Subject,
    refresh: Option<Zeroizing<String>>,
    grant_type: &str,
) -> Response {
    let minted = server(state).client_tokens.mint(subject);
    tracing::info!(
        principal = %composite(&subject.client, &subject.user),
        grant_type,
        grant = %subject.grant,
        assurance = subject.assurance.as_str(),
        "token issued"
    );
    let mut body = json!({
        "access_token": minted.token.as_str(),
        "token_type": "Bearer",
        "expires_in": CLIENT_TOKEN_TTL_S,
        "scope": SCOPE,
    });
    if let Some(refresh) = refresh {
        body["refresh_token"] = json!(refresh.as_str());
    }
    (StatusCode::OK, Json(body)).into_response()
}
