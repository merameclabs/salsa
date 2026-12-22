//! Login mode's sign-in methods and first run.
//!
//! - **`GET /auth/methods`** (public): `{"oidc", "first_run"}`, whether the identity provider is
//!   configured and first run is open, for the app's sign-in view.
//! - **`POST /auth/setup/start`** (public, `same-origin`): with the server's first-run code, an
//!   email and a name, a passkey registration's options for the account first run will make.
//! - **`POST /auth/setup/finish`** (public, `same-origin`): with the credential, the local admin,
//!   made in one store transaction ([`Store::complete_first_run`]), signed in.
//! - **The code** is made as the edge starts and kept in [`auth::Login`]. While first run is open
//!   at start, the edge makes it the instance's ([`Store::first_run_code_claim`]: the store keeps
//!   its SHA-256, so that any node takes it) and writes its one line on stderr
//!   ([`announce`]), not through tracing, before it tells the supervisor it is ready. No log line
//!   or audit entry holds it. When another node that is up printed the instance's code, this
//!   node prints none, and logs which node did.
//!
//! [`Store::first_run_code_claim`]: salsa_control::Store::first_run_code_claim
//!
//! [`Store::complete_first_run`]: salsa_control::Store::complete_first_run

use axum::body::Body;
use axum::extract::State;
use axum::http::header::SET_COOKIE;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use salsa_control::first_run::{self, FirstAdmin, NotDone};
use salsa_control::sessions::Method;
use salsa_control::{store, validate};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::AppState;
use crate::api::{ApiError, Code, read_body};
use crate::auth;
use crate::passkeys;

/// The largest body `/auth/setup/start` reads.
pub const MAX_START_BODY: usize = 4096;

/// `/auth/setup/*`'s answer once first run isn't open.
const SET_UP: &str = "this server is set up: sign in";
/// A finish that didn't register a passkey.
const NOT_REGISTERED: &str = "the first-run passkey couldn't be registered";

/// Whether first run is open now: login mode, an admin role to give, and the store's rule.
pub(crate) async fn is_open(state: &AppState) -> anyhow::Result<bool> {
    if state.login.is_none() || state.config.targets.admin_roles.is_empty() {
        return Ok(false);
    }
    let roles = state.config.targets.admin_roles.clone();
    state.db.run(move |s| s.first_run_open(&roles)).await
}

/// While first run is open as the edge becomes ready, its one line on stderr, and a log line
/// without the code.
pub(crate) async fn announce(state: &AppState) -> anyhow::Result<()> {
    let Some(login) = &state.login else {
        return Ok(());
    };
    if is_open(state).await? {
        let (digest, node) = (login.first_run.digest(), state.identity.name.clone());
        let now = store::now();
        let other = state
            .db
            .run(move |s| s.first_run_code_claim(&digest, &node, now))
            .await?;
        if let Some(other) = other {
            tracing::info!(
                node = %other,
                "first run is open: the first-run link is on node {other}'s stderr"
            );
            return Ok(());
        }
        let line = first_run::line(&login.public_url, &login.first_run);
        {
            use std::io::Write;
            let mut stderr = std::io::stderr().lock();
            let _ = writeln!(stderr, "{}", line.as_str());
            let _ = stderr.flush();
        }
        tracing::info!("first run is open: the first-run link is on stderr");
    }
    Ok(())
}

/// `GET /auth/methods`: `{"oidc": BOOLEAN, "first_run": BOOLEAN}`.
pub(crate) async fn methods(State(state): State<AppState>) -> Response {
    let oidc = auth::login(&state).provider.is_some();
    match is_open(&state).await {
        Ok(open) => axum::Json(json!({"oidc": oidc, "first_run": open})).into_response(),
        Err(e) => auth::internal(e),
    }
}

/// `/auth/setup/start`'s body: exactly `{"code", "email", "name"}`, each a string.
fn start_body(bytes: &[u8]) -> Option<(Zeroizing<String>, String, String)> {
    let Ok(Value::Object(mut fields)) = serde_json::from_slice(bytes) else {
        return None;
    };
    if fields.len() != 3 {
        return None;
    }
    match (
        fields.remove("code"),
        fields.remove("email"),
        fields.remove("name"),
    ) {
        (Some(Value::String(code)), Some(Value::String(email)), Some(Value::String(name))) => {
            Some((Zeroizing::new(code), email, name))
        }
        _ => None,
    }
}

/// `POST /auth/setup/start`, each step answering the first failure.
pub(crate) async fn start(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    // 1. The size.
    let bytes = match read_body(&headers, body, MAX_START_BODY).await {
        Ok(bytes) => bytes,
        Err(e) => return e.into_response(),
    };
    // 2. The shape.
    let Some((code, email, name)) = start_body(&bytes) else {
        return ApiError::invalid(r#"the body must be {"code", "email", "name"}, each a string"#)
            .into_response();
    };
    // 3. Open.
    match is_open(&state).await {
        Ok(true) => {}
        Ok(false) => return ApiError::new(Code::NotFound, SET_UP).into_response(),
        Err(e) => return auth::internal(e),
    }
    // 4. The code.
    let login = auth::login(&state);
    let typed = code.clone();
    match state.db.run(move |s| s.first_run_code_is(&typed)).await {
        Ok(true) => {}
        Ok(false) => {
            return ApiError::new(Code::Forbidden, "that isn't this server's first-run code")
                .into_response();
        }
        Err(e) => return auth::internal(e),
    }
    // 5. The email and the name.
    let email = match validate::check_email(&email) {
        Ok(email) => email,
        Err(e) => return ApiError::invalid(format!("email: {e}")).into_response(),
    };
    if let Err(e) = first_run::check_name(&name) {
        return ApiError::invalid(format!("name: {e}")).into_response();
    }
    // 6 and 7. The ceremony.
    match login.passkeys.start_setup(&email, &name) {
        Ok(started) => passkeys::started(started),
        Err(e) => auth::internal(e),
    }
}

/// A finish that registered nothing: 401, and no cookie.
fn not_registered(reason: &str) -> Response {
    tracing::warn!(reason = %reason, "first run's passkey registration failed");
    ApiError::new(Code::Unauthenticated, NOT_REGISTERED).into_response()
}

/// `POST /auth/setup/finish`: 204 with the session cookie, signed in as the new
/// admin.
pub(crate) async fn finish(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let login = auth::login(&state);
    // 1. The size and the shape.
    let (ceremony, credential) = match crate::passkeys::finish_body(&headers, body).await {
        Ok(parsed) => parsed,
        Err(e) => return e.into_response(),
    };
    // 2. The ceremony, taken whatever follows, and the credential.
    let Some(setup) = login.passkeys.ceremonies.take_setup(&ceremony) else {
        return not_registered("no such first run in progress");
    };
    let (credential_id, passkey) = match login.passkeys.verify_setup(&setup, credential) {
        Ok(Ok(verified)) => verified,
        Ok(Err(reason)) => return not_registered(&reason),
        Err(e) => return auth::internal(e),
    };
    let admin_roles = state.config.targets.admin_roles.clone();
    let Some(role) = admin_roles.first().cloned() else {
        return ApiError::new(Code::NotFound, SET_UP).into_response();
    };
    let admin = FirstAdmin {
        email: setup.account.email.clone(),
        name: setup.account.name.clone(),
        handle: setup.account.handle,
        credential_id,
        passkey,
        role,
    };
    let presented = auth::Jar::of(&state)
        .get(&headers, auth::Cookie::Session)
        .map(|c| Zeroizing::new(c.to_owned()));
    let ttl_s = login.ttl_s;
    let address = crate::Peer::address();
    // 3 and 4. One transaction, then the sign-in.
    let done = state
        .db
        .run(move |s| {
            let now = store::now();
            let id = match s.complete_first_run(&admin, &admin_roles, now)? {
                Ok(id) => id,
                Err(not_done) => return Ok(Err(not_done)),
            };
            let token = s.sign_in(
                presented.as_deref().map(|p| p.as_str()),
                &id,
                Method::Passkey,
                ttl_s,
                now,
                &address,
            )?;
            Ok(Ok((id, token)))
        })
        .await;
    let (id, token) = match done {
        Ok(Ok(done)) => done,
        Ok(Err(NotDone::Closed)) => return ApiError::new(Code::NotFound, SET_UP).into_response(),
        Ok(Err(NotDone::AlreadyRegistered)) => return not_registered("already registered"),
        Err(e) => return auth::internal(e),
    };
    tracing::info!(
        user = %id,
        email = %setup.account.email,
        method = "passkey",
        "first run completed: the first admin signed in"
    );
    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().insert(
        SET_COOKIE,
        auth::Jar::of(&state).set(auth::Cookie::Session, token.expose(), "Strict", ttl_s),
    );
    response
}

#[cfg(test)]
#[path = "first_run_tests.rs"]
pub(crate) mod tests;
