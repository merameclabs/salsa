//! Login mode's passkey routes.
//!
//! - **Signing in:** `POST /auth/passkey/start` and `/auth/passkey/finish` (public). A finish that
//!   verifies makes a login session (`method = 'passkey'`) through `Store::sign_in`, with the
//!   session cookie, and sets the user's last sign-in; any failure after the body parses is
//!   401, with no cookie, but a user an admin turned off, whose verified assertion is 403. The IdP
//!   isn't asked. Each sign-in and each failure is audited (`login.signed_in`, `login.failed`).
//! - **Registering, listing and removing** are the contract's `passkey_*` operations
//!   (`passkeys_api`), which share [`in_window`]: registering needs a login session at most
//!   [`REGISTER_WINDOW_S`] old.
//! - **Bodies** are JSON whatever the `Content-Type`, at most [`MAX_BODY`] bytes. A finish takes
//!   its ceremony out as soon as its body parses, before anything else is checked.
//! - **Logs** name the user and the passkey id only: never a ceremony id, a challenge, a
//!   credential, a public key or a user handle.

use axum::body::Body;
use axum::extract::State;
use axum::http::header::SET_COOKIE;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use salsa_control::passkey::{REGISTER_WINDOW_S, Started, TooManyCeremonies};
use salsa_control::sessions::Method;
use salsa_control::store;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::AppState;
use crate::api::{ApiError, Code, json_object};
use crate::auth::{self, Authed};

/// The largest body a passkey route or operation reads.
pub const MAX_BODY: usize = 64 * 1024;

/// A started ceremony's answer: `{"ceremony","publicKey"}`, or 503 when too many are live.
pub(crate) fn started(started: Result<Started, TooManyCeremonies>) -> Response {
    match started {
        Ok(s) => {
            axum::Json(json!({"ceremony": *s.ceremony, "publicKey": s.public_key})).into_response()
        }
        Err(TooManyCeremonies) => auth::too_many("sign-ins"),
    }
}

/// A finish's body: a string `ceremony` and an object `credential`.
pub(crate) async fn finish_body(
    headers: &HeaderMap,
    body: Body,
) -> Result<(Zeroizing<String>, Value), ApiError> {
    let mut fields = json_object(headers, body, MAX_BODY).await?;
    match (fields.remove("ceremony"), fields.remove("credential")) {
        (Some(Value::String(ceremony)), Some(credential @ Value::Object(_))) => {
            Ok((Zeroizing::new(ceremony), credential))
        }
        _ => Err(ApiError::invalid(
            "the body needs ceremony, a string, and credential, an object",
        )),
    }
}

/// The refusal to remove a local account's last passkey.
pub(crate) const LAST_OF_LOCAL: &str =
    "this is your only way to sign in: add another passkey first";

/// 403 when the session is older than the registration window.
pub(crate) fn in_window(authed: &Authed) -> Result<(), ApiError> {
    if store::now() - authed.created_at > REGISTER_WINDOW_S {
        return Err(ApiError::new(
            Code::Forbidden,
            "sign in again to add a passkey",
        ));
    }
    Ok(())
}

/// `POST /auth/passkey/start`: a discoverable sign-in's options. The body is ignored.
pub(crate) async fn sign_in_start(State(state): State<AppState>) -> Response {
    match auth::login(&state).passkeys.start_sign_in() {
        Ok(s) => started(s),
        Err(e) => auth::internal(e),
    }
}

/// Why a passkey sign-in failed.
enum Failed {
    /// 401: why, for the log.
    Unverified(String),
    /// 403: the user, whom an admin turned off.
    Disabled(String),
}

/// The answer to a passkey sign-in that failed: 401, and no cookie; logged, and audited.
fn sign_in_failed(state: &AppState, reason: &str) -> Response {
    tracing::warn!(method = "passkey", reason = %reason, "sign-in failed");
    auth::refused(state, "passkey", None, reason);
    ApiError::new(Code::Unauthenticated, "the passkey sign-in failed").into_response()
}

/// `POST /auth/passkey/finish`: `{"ceremony","credential"}`. 204 with the session cookie.
pub(crate) async fn sign_in_finish(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let login = auth::login(&state);
    let (ceremony, credential) = match finish_body(&headers, body).await {
        Ok(parsed) => parsed,
        Err(e) => return e.into_response(),
    };
    let Some(ceremony) = login.passkeys.ceremonies.take_sign_in(&ceremony) else {
        return sign_in_failed(&state, "no such sign-in in progress");
    };
    let passkeys = login.passkeys.clone();
    let presented = auth::Jar::of(&state)
        .get(&headers, auth::Cookie::Session)
        .map(|c| Zeroizing::new(c.to_owned()));
    let ttl_s = login.ttl_s;
    let address = crate::Peer::address();
    let finished = state
        .db
        .run(move |s| {
            let now = store::now();
            let signed_in = match passkeys.finish_sign_in(s, ceremony, credential, now)? {
                Ok(signed_in) => signed_in,
                Err(reason) => return Ok(Err(Failed::Unverified(reason))),
            };
            // A user turned off is refused once the assertion verifies.
            if s.is_disabled(&signed_in.user_id)? {
                return Ok(Err(Failed::Disabled(signed_in.user_id)));
            }
            s.signed_in_now(&signed_in.user_id, now)?;
            let email = s.user(&signed_in.user_id)?.and_then(|u| u.email);
            let token = s.sign_in(
                presented.as_deref().map(|p| p.as_str()),
                &signed_in.user_id,
                Method::Passkey,
                ttl_s,
                now,
                &address,
            )?;
            Ok(Ok((signed_in, email, token)))
        })
        .await;
    let (signed_in, email, token) = match finished {
        Ok(Ok(done)) => done,
        Ok(Err(Failed::Unverified(reason))) => return sign_in_failed(&state, &reason),
        Ok(Err(Failed::Disabled(user))) => {
            tracing::warn!(method = "passkey", user = %user, "sign-in failed: an admin turned off this account");
            auth::refused(&state, "passkey", Some(&user), auth::DISABLED);
            return ApiError::new(Code::Forbidden, "an admin has turned off this account")
                .into_response();
        }
        Err(e) => return auth::internal(e),
    };
    tracing::info!(
        user = %signed_in.user_id,
        email = %email.unwrap_or_default(),
        passkey = %signed_in.passkey_id,
        method = "passkey",
        "signed in"
    );
    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().insert(
        SET_COOKIE,
        auth::Jar::of(&state).set(auth::Cookie::Session, token.expose(), "Strict", ttl_s),
    );
    response
}
