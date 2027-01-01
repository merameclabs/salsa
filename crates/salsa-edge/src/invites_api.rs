//! People before their first sign-in: an admin invites a person to a local
//! account, and grants roles to an email no one has signed in with yet.
//!
//! - **The admin's operations**, under `/api/v1/admin/` after the admin check:
//!   `admin_invitation_list` (the pending invitations, expired ones too),
//!   `admin_invitation_create` (`POST`: an email, a name and roles; 201 with the invitation and its
//!   link, shown this once), `admin_invitation_withdraw` (`DELETE` with `If-Match`), and
//!   `admin_email_grant` (`POST /admin/grants`: roles granted to an email, as `salsa user grant`).
//! - **The link** is `{public URL}/app/invite#code=CODE`: the code is first run's kind, in the
//!   fragment so that no request line or proxy log holds it. The store keeps its SHA-256 alone, and
//!   no log line or audit entry holds it.
//! - **The person's routes** (public, `same-origin`), as first run's: `POST /auth/invite/start`
//!   with the code reads the invitation and starts a passkey registration for its account;
//!   `POST /auth/invite/finish` with the credential makes the account in one store transaction
//!   ([`Store::accept_invitation`]) and signs the person in. A code that is no live invitation's is
//!   404, saying whether it was used, withdrawn or has expired; so is a live one that is blocked
//!   (its email has an account now, or its author is no longer an admin), at start, before the
//!   browser makes a passkey. The list says which are blocked, and who made each.
//! - **A sign-in link** (`salsa user link`) is used by the same two routes: its passkey is added
//!   to the account it names, which is then signed in.
//!
//! [`Store::accept_invitation`]: salsa_control::Store::accept_invitation

use axum::body::Body;
use axum::extract::State;
use axum::http::header::SET_COOKIE;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::first_run::{self, Code as InviteCode};
use salsa_control::invitations::{
    Blocked, Invitation, NewInvitation, NotAccepted, NotInvited, NotWithdrawn, Pending, Standing,
    link,
};
use salsa_control::sessions::Method;
use salsa_control::{store, validate};
use salsa_ipc::keys::Precondition;
use salsa_ipc::time::rfc3339;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::AppState;
use crate::admin_api::{Admin, admin_kinds, json_body_within, precondition};
use crate::api::{ApiError, Code, FieldError, read_body};
use crate::app_api::{self, body_error, no_query, paging, query_params, unknown_members};
use crate::auth;
use crate::passkeys::finish_body;
use crate::users_api::roles_member;

#[cfg(test)]
mod tests;

/// The most bytes of an invitation's or a grant's body, and of `/auth/invite/start`'s.
pub const MAX_BODY: usize = 4096;

/// An invitation's tag: the first 32 hex digits of SHA-256 over what it is.
fn etag(i: &Invitation) -> String {
    salsa_control::settings::etag(&json!({
        "id": i.id, "email": i.email, "name": i.name, "roles": i.roles, "expires_at": i.expires_at,
    }))
}

/// `Invitation`'s `blocked`.
fn blocked_member(blocked: Option<Blocked>) -> Value {
    match blocked {
        None => Value::Null,
        Some(Blocked::Taken) => json!("taken"),
        Some(Blocked::InviterNotAdmin) => json!("inviter"),
        // A sign-in link's alone, which the list leaves out.
        Some(Blocked::AccountOff) => Value::Null,
    }
}

/// `Invitation`.
fn document(p: &Pending, now: i64) -> Value {
    let i = &p.invitation;
    json!({
        "id": i.id,
        "email": i.email,
        "name": i.name,
        "roles": i.roles,
        "blocked": blocked_member(p.blocked),
        "created_by": i.created_by,
        "created_by_name": p.created_by_name,
        "created_at": rfc3339(i.created_at),
        "expires_at": rfc3339(i.expires_at),
        "expired": i.standing(now) == Standing::Expired,
        "etag": etag(i),
    })
}

/// The list's key: by `created_at`, then id.
fn key(i: &Invitation) -> String {
    format!("{:020}/{}", i.created_at.max(0), i.id)
}

/// `GET /admin/invitations`: the pending invitations, by `created_at` then id, paged.
pub(crate) async fn list(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    let mut errors = Vec::new();
    let params = query_params(
        uri,
        "admin_invitation_list",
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
    let now = store::now();
    let admins = admin_kinds(state);
    let all = state
        .db
        .run(move |s| s.pending_invitations_listed(&admins, now))
        .await
        .map_err(ApiError::store_failed)?;
    let items = all.into_iter().map(|p| (key(&p.invitation), p)).collect();
    let answer = app_api::page(
        items,
        after.as_deref(),
        limit,
        |last| app_api::cursor(last, None, None),
        |_, p| document(&p, now),
    );
    Ok(axum::Json(answer).into_response())
}

/// A body's `email` member, checked and lowercased.
fn email_member(member: Option<&Value>, errors: &mut Vec<FieldError>) -> Option<String> {
    match member {
        Some(Value::String(email)) => match validate::check_email(email) {
            Ok(email) => Some(email),
            Err(e) => {
                errors.push(body_error("/email", e));
                None
            }
        },
        Some(_) => {
            errors.push(body_error("/email", "must be an email, a string"));
            None
        }
        None => {
            errors.push(body_error("/email", "is required"));
            None
        }
    }
}

/// `NewInvitation`, checked: each member that breaks its rule named by its pointer.
fn check_new(doc: &Value) -> Result<NewInvitation, Vec<FieldError>> {
    let Value::Object(fields) = doc else {
        return Err(vec![body_error(
            "",
            "must be an object: {\"email\", \"name\", \"roles\"}",
        )]);
    };
    let mut errors = unknown_members(fields, &["email", "name", "roles"], "NewInvitation");
    let email = email_member(fields.get("email"), &mut errors);
    let name = match fields.get("name") {
        Some(Value::String(name)) => match first_run::check_name(name) {
            Ok(()) => Some(name.clone()),
            Err(e) => {
                errors.push(body_error("/name", e));
                None
            }
        },
        Some(_) => {
            errors.push(body_error("/name", "must be a name, a string"));
            None
        }
        None => {
            errors.push(body_error("/name", "is required"));
            None
        }
    };
    let roles = roles_member(fields.get("roles"), &mut errors);
    match (email, name) {
        (Some(email), Some(name)) if errors.is_empty() => Ok(NewInvitation { email, name, roles }),
        _ => Err(errors),
    }
}

/// Invitations need the passkeys' relying party: `--dev` signs no one in.
fn login_mode(state: &AppState) -> Result<&auth::Login, ApiError> {
    state.login.as_deref().ok_or_else(|| {
        ApiError::new(
            Code::Forbidden,
            "this server runs with --dev, which signs no one in: invitations need login mode",
        )
    })
}

/// Why no invitation was made, in the admin's words, naming the person and no id.
fn not_invited(refused: &NotInvited) -> String {
    match refused {
        NotInvited::IsAUser {
            name: Some(name), ..
        } => {
            format!("{name} has an account with this email already: give them roles on their page")
        }
        NotInvited::IsAUser { name: None, .. } => {
            "someone has an account with this email already: give them roles on their page".into()
        }
        NotInvited::Invited(_) => {
            "this email has a pending invitation: withdraw it to invite again".into()
        }
    }
}

/// `POST /admin/invitations`: 201 with `{invitation, link}`, the link shown this once.
pub(crate) async fn create(
    state: &AppState,
    actor: String,
    admin: Admin,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    no_query(uri, "admin_invitation_create")?;
    let doc = json_body_within(headers, body, MAX_BODY).await?;
    let new = check_new(&doc).map_err(ApiError::fields)?;
    admin.may_change(&new.roles)?;
    let login = login_mode(state)?;
    let code = InviteCode::generate();
    let digest = code.digest();
    let now = store::now();
    let admins = admin_kinds(state);
    let made = state
        .db
        .run(move |s| {
            Ok(match s.create_invitation(&new, &digest, &actor, now)? {
                Ok(made) => Ok(s.listed(made, &admins, now)?),
                Err(refused) => Err(refused),
            })
        })
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|refused| ApiError::fields(vec![body_error("/email", not_invited(&refused))]))?;
    tracing::info!(
        invitation = %made.invitation.id,
        email = %made.invitation.email,
        roles = ?made.invitation.roles,
        "admin: invitation made"
    );
    let link = link(&login.public_url, &code);
    let answer = json!({"invitation": document(&made, now), "link": link.as_str()});
    Ok((StatusCode::CREATED, axum::Json(answer)).into_response())
}

/// 404 for an id that isn't a pending invitation's.
fn not_found(raw: &str) -> ApiError {
    ApiError::new(
        Code::NotFound,
        format!(
            "no pending invitation {}",
            Some(raw)
                .filter(|id| id.len() <= app_api::MAX_NAME)
                .unwrap_or("of that id")
        ),
    )
}

/// `DELETE /admin/invitations/{id}` with `If-Match`: 204, the invitation withdrawn.
pub(crate) async fn withdraw(
    state: &AppState,
    raw: &str,
    actor: String,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    if !salsa_control::is_id(raw, "i-") {
        return Err(not_found(raw));
    }
    no_query(uri, "admin_invitation_withdraw")?;
    let precondition = precondition(headers, false)?;
    let id = raw.to_owned();
    let now = store::now();
    let gone = state
        .db
        .run(move |s| {
            s.withdraw_invitation(&id, &actor, now, |before| match &precondition {
                Precondition::Etag(tag) if *tag != etag(before) => Err(ApiError::new(
                    Code::Stale,
                    format!(
                        "the invitation of {} changed since its ETag was read: read it again",
                        before.email
                    ),
                )),
                _ => Ok(()),
            })
        })
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|refused| match refused {
            NotWithdrawn::NotFound => not_found(raw),
            NotWithdrawn::Refused(e) => e,
        })?;
    tracing::info!(invitation = %gone.id, email = %gone.email, "admin: invitation withdrawn");
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `EmailGrant`'s request, checked: `{email, roles}`, one role at least.
fn check_grant(doc: &Value) -> Result<(String, Vec<String>), Vec<FieldError>> {
    let Value::Object(fields) = doc else {
        return Err(vec![body_error(
            "",
            "must be an object: {\"email\", \"roles\"}",
        )]);
    };
    let mut errors = unknown_members(fields, &["email", "roles"], "EmailGrant");
    let email = email_member(fields.get("email"), &mut errors);
    let roles = roles_member(fields.get("roles"), &mut errors);
    if roles.is_empty() && matches!(fields.get("roles"), Some(Value::Array(_))) {
        errors.push(body_error("/roles", "must name a role at least"));
    }
    match email {
        Some(email) if errors.is_empty() => Ok((email, roles)),
        _ => Err(errors),
    }
}

/// `POST /admin/grants`: the roles granted to the email, whether or not anyone with it has signed
/// in; 200 with `{email, roles}`, every role the email has now.
pub(crate) async fn grant(
    state: &AppState,
    actor: String,
    admin: Admin,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    no_query(uri, "admin_email_grant")?;
    let doc = json_body_within(headers, body, MAX_BODY).await?;
    let (email, roles) = check_grant(&doc).map_err(ApiError::fields)?;
    admin.may_change(&roles)?;
    let to = email.clone();
    let now = store::now();
    let after = state
        .db
        .run(move |s| s.grant_to_email(&to, &roles, &actor, now))
        .await
        .map_err(ApiError::store_failed)?;
    tracing::info!(email = %email, roles = ?after, "admin: roles granted to an email");
    Ok(axum::Json(json!({"email": email, "roles": after})).into_response())
}

// ---------------------------------------------------------------------------------------------
// The person's routes

/// Why a code is no live invitation's, in the person's words.
fn gone(standing: Option<&Standing>) -> Response {
    let message = match standing {
        Some(Standing::Used { .. }) => {
            "this invitation has been used: sign in with the passkey it made"
        }
        Some(Standing::Withdrawn { .. }) => {
            "an admin withdrew this invitation: ask them for a new one"
        }
        Some(Standing::Expired) => "this invitation has expired: ask an admin for a new one",
        Some(Standing::Live) | None => "that link isn't an invitation's: check it was copied whole",
    };
    ApiError::new(Code::NotFound, message).into_response()
}

/// Why a live invitation can't be used, in the person's words: 404, as a gone one.
fn blocked(why: Blocked) -> Response {
    let message = match why {
        Blocked::Taken => {
            "you have an account with this email already: sign in with it, and ask an admin for \
             the roles this invitation would have given"
        }
        Blocked::InviterNotAdmin => {
            "the admin who invited you is no longer an admin: ask an admin for a new invitation"
        }
        Blocked::AccountOff => "an admin turned off the account this link is for",
    };
    ApiError::new(Code::NotFound, message).into_response()
}

/// `/auth/invite/start`'s body: exactly `{"code"}`, a string.
fn start_body(bytes: &[u8]) -> Option<Zeroizing<String>> {
    let Ok(Value::Object(mut fields)) = serde_json::from_slice(bytes) else {
        return None;
    };
    match (fields.len(), fields.remove("code")) {
        (1, Some(Value::String(code))) => Some(Zeroizing::new(code)),
        _ => None,
    }
}

/// `POST /auth/invite/start`: with an invitation's code, `{ceremony, publicKey, email, name,
/// expires_at, invited_by}`: the passkey registration's options for the account it makes, and
/// the name (else the email) of the admin who made it, null if they are gone.
pub(crate) async fn start(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let bytes = match read_body(&headers, body, MAX_BODY).await {
        Ok(bytes) => bytes,
        Err(e) => return e.into_response(),
    };
    let Some(code) = start_body(&bytes) else {
        return ApiError::invalid(r#"the body must be {"code"}, a string"#).into_response();
    };
    let Some(digest) = first_run::digest_of(&code) else {
        return gone(None);
    };
    let admins = admin_kinds(&state);
    let now = store::now();
    let found = state
        .db
        .run(move |s| {
            let Some(invitation) = s.invitation_by_code(&digest)? else {
                return Ok(None);
            };
            // A sign-in link's passkey takes its account's handle.
            let handle = match invitation.link_for().map(str::to_owned) {
                Some(user) => s.passkey_handle(&user)?,
                None => None,
            };
            // Whether it is blocked, if it is live, and its author's name.
            let found = s.listed(invitation, &admins, now)?;
            Ok(Some((found, handle)))
        })
        .await;
    let (
        Pending {
            invitation,
            blocked: why,
            created_by_name,
        },
        handle,
    ) = match found {
        Ok(Some(found)) => found,
        Ok(None) => return gone(None),
        Err(e) => return auth::internal(e),
    };
    let standing = invitation.standing(now);
    if standing != Standing::Live {
        return gone(Some(&standing));
    }
    // Refused before the browser makes a passkey the server would never register.
    if let Some(why) = why {
        return blocked(why);
    }
    let login = auth::login(&state);
    match login
        .passkeys
        .start_invite(&invitation.id, &invitation.email, &invitation.name, handle)
    {
        Ok(Ok(started)) => axum::Json(json!({
            "ceremony": *started.ceremony,
            "publicKey": started.public_key,
            "email": invitation.email,
            "name": invitation.name,
            "expires_at": rfc3339(invitation.expires_at),
            "invited_by": created_by_name,
        }))
        .into_response(),
        Ok(Err(_)) => auth::too_many("sign-ins"),
        Err(e) => auth::internal(e),
    }
}

/// A finish that registered nothing: 401, and no cookie.
fn not_registered(reason: &str) -> Response {
    tracing::warn!(reason = %reason, "an invitation's passkey registration failed");
    ApiError::new(
        Code::Unauthenticated,
        "the invitation's passkey couldn't be registered",
    )
    .into_response()
}

/// `POST /auth/invite/finish`: 204 with the session cookie, signed in as the new account.
pub(crate) async fn finish(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let login = auth::login(&state);
    let (ceremony, credential) = match finish_body(&headers, body).await {
        Ok(parsed) => parsed,
        Err(e) => return e.into_response(),
    };
    let Some(invite) = login.passkeys.ceremonies.take_invite(&ceremony) else {
        return not_registered("no such invitation in progress");
    };
    let passkey = match login.passkeys.verify_invite(&invite, credential) {
        Ok(Ok(passkey)) => passkey,
        Ok(Err(reason)) => return not_registered(&reason),
        Err(e) => return auth::internal(e),
    };
    let presented = auth::Jar::of(&state)
        .get(&headers, auth::Cookie::Session)
        .map(|c| Zeroizing::new(c.to_owned()));
    let ttl_s = login.ttl_s;
    let address = crate::Peer::address();
    let invitation = invite.invitation.clone();
    let admins = admin_kinds(&state);
    let done = state
        .db
        .run(move |s| {
            let now = store::now();
            let id = match s.accept_invitation(&invitation, &passkey, &admins, &address, now)? {
                Ok(id) => id,
                Err(not) => return Ok(Err(not)),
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
        Ok(Err(NotAccepted::Gone(standing))) => return gone(standing.as_ref()),
        Ok(Err(NotAccepted::Blocked(why))) => return blocked(why),
        Ok(Err(NotAccepted::AlreadyRegistered)) => return not_registered("already registered"),
        Err(e) => return auth::internal(e),
    };
    tracing::info!(
        user = %id,
        invitation = %invite.invitation,
        email = %invite.account.email,
        method = "passkey",
        "an invitation was used: its person signed in"
    );
    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().insert(
        SET_COOKIE,
        auth::Jar::of(&state).set(auth::Cookie::Session, token.expose(), "Strict", ttl_s),
    );
    response
}
