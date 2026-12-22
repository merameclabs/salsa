//! The mail server, as an admin sets it in the app:
//! `admin_mail_get`, `admin_mail_put` and `admin_mail_delete` at `/api/v1/admin/mail`, and
//! `admin_mail_test` at `/api/v1/admin/mail/test`, after the admin check.
//!
//! - **The settings** are `MailSettings`: host, port (587, 465 or 25 by its security when left
//!   out), security (`starttls`, `tls` or `none`), a user (never with `none`, whose password would
//!   cross the network in the clear) and the address mail comes from, checked as the config's
//!   `[smtp]` is. They are the store's (`mail_server`); the dialer reads the host and port there.
//! - **The password** is written with a `PUT` (`password`), into the keys process
//!   (`keys/vault/mail/`). It is never answered, logged or audited: an answer says only whether one
//!   is set, and when it was written. A user needs one, and a change of the host, port, security
//!   or user needs it again: a kept password is never sent somewhere it wasn't written for. With
//!   no user, no password is kept.
//! - **The config's `[smtp]` wins** when both are there: `in_use` says which one mail goes
//!   through, and `config` shows `[smtp]` (never its password).
//! - **The test mail** goes to the caller's own verified email now, through the mail server in
//!   use; the answer says whether the server took it, or what it said ([`crate::mail::test`]).
//! - **Audit**, as the caller: `mail.set` (whether a password was written, never the password)
//!   and `mail.removed`.

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::mail::{MailServer, Put, Refusal, Settings};
use salsa_control::store::rfc3339;
use salsa_ipc::Secret;
use serde_json::{Value, json};

use crate::AppState;
use crate::admin_api::{json_body_within, precondition, tagged};
use crate::api::{ApiError, Code, FieldError};
use crate::app_api::{body_error, no_query, unknown_members};
use crate::config::{
    MAIL_HOST_RULE, MAIL_USER_RULE, Smtp, SmtpSecurity, mail_address, mail_host, mail_user,
};

/// The most bytes of `admin_mail_put`'s body.
pub const MAX_BODY: usize = 8192;
const MEMBERS: [&str; 6] = ["host", "port", "security", "user", "from", "password"];

/// `MailSettings` of the config's `[smtp]`.
fn config_settings(smtp: &Smtp) -> Value {
    json!({
        "host": smtp.host,
        "port": smtp.port,
        "security": smtp.security.as_str(),
        "user": smtp.user,
        "from": smtp.from,
    })
}

/// `AppMailServer`: `{settings, password, updated_at, etag}`.
fn app_server(m: &MailServer) -> Value {
    json!({
        "settings": m.settings.document(),
        "password": {
            "set": m.password_updated_at > 0,
            "updated_at": (m.password_updated_at > 0).then(|| rfc3339(m.password_updated_at)),
        },
        "updated_at": rfc3339(m.updated_at),
        "etag": m.etag(),
    })
}

/// `AdminMail`: `{in_use, config, app, etag}`, `etag` the app's mail server's (null for none).
fn admin_mail(state: &AppState, app: Option<&MailServer>) -> Value {
    let config = state.config.targets.smtp.as_ref();
    let in_use = match (config, app) {
        (Some(_), _) => "config",
        (None, Some(_)) => "app",
        (None, None) => "none",
    };
    json!({
        "in_use": in_use,
        "config": config.map(config_settings),
        "app": app.map(app_server),
        "etag": app.map(MailServer::etag),
    })
}

/// `GET /admin/mail`.
pub(crate) async fn get(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    no_query(uri, "admin_mail_get")?;
    let app = state
        .db
        .run(|s| s.mail_server())
        .await
        .map_err(ApiError::store_failed)?;
    Ok(tagged(StatusCode::OK, admin_mail(state, app.as_ref())))
}

/// `MailWrite`, checked: the settings and the password, if given; or an error per member.
fn check(doc: &Value) -> Result<(Settings, Option<Secret>), Vec<FieldError>> {
    let Some(fields) = doc.as_object() else {
        return Err(vec![body_error("", "the body must be a JSON object")]);
    };
    let mut errors = unknown_members(fields, &MEMBERS, "MailWrite");
    let host = match fields.get("host") {
        Some(Value::String(h)) => match mail_host(h) {
            Some(host) => Some(host),
            None => {
                errors.push(body_error("/host", MAIL_HOST_RULE));
                None
            }
        },
        Some(_) => {
            errors.push(body_error("/host", "must be a string"));
            None
        }
        None => {
            errors.push(body_error("/host", "is required"));
            None
        }
    };
    let security = match fields.get("security") {
        Some(Value::String(s)) => match SmtpSecurity::parse(s) {
            Some(security) => Some(security),
            None => {
                errors.push(body_error("/security", "must be starttls, tls or none"));
                None
            }
        },
        Some(_) => {
            errors.push(body_error("/security", "must be starttls, tls or none"));
            None
        }
        None => {
            errors.push(body_error("/security", "is required"));
            None
        }
    };
    let port = match fields.get("port") {
        None | Some(Value::Null) => security.map(SmtpSecurity::default_port),
        Some(v) => match v.as_u64() {
            Some(n @ 1..=65_535) => Some(n as u16),
            _ => {
                errors.push(body_error("/port", "must be a port, 1 to 65535"));
                None
            }
        },
    };
    let user = match fields.get("user") {
        None | Some(Value::Null) => None,
        Some(Value::String(u)) if u.is_empty() => None,
        Some(Value::String(u)) if mail_user(u) => {
            if security == Some(SmtpSecurity::None) {
                errors.push(body_error(
                    "/user",
                    "needs security starttls or tls: with none, its password would cross the \
                     network in the clear",
                ));
            }
            Some(u.clone())
        }
        Some(_) => {
            errors.push(body_error("/user", format!("must be {MAIL_USER_RULE}")));
            None
        }
    };
    let from = match fields.get("from") {
        Some(Value::String(f)) if mail_address(f) => Some(f.clone()),
        Some(_) => {
            errors.push(body_error(
                "/from",
                "must be an email address (name@domain)",
            ));
            None
        }
        None => {
            errors.push(body_error("/from", "is required"));
            None
        }
    };
    let password = match fields.get("password") {
        None | Some(Value::Null) => None,
        Some(Value::String(p)) if p.is_empty() => None,
        Some(Value::String(p)) if salsa_ipc::control::valid_secret_value(p.as_bytes()) => {
            Some(Secret::new(p.as_bytes().to_vec()))
        }
        // The message never holds the value.
        Some(_) => {
            errors.push(body_error(
                "/password",
                format!("must be {}", salsa_ipc::control::SECRET_VALUE_RULE),
            ));
            None
        }
    };
    let no_user = match fields.get("user") {
        None | Some(Value::Null) => true,
        Some(Value::String(u)) => u.is_empty(),
        Some(_) => false,
    };
    if password.is_some() && no_user {
        errors.push(body_error(
            "/password",
            "needs user: the account it is the password of",
        ));
    }
    let (Some(host), Some(port), Some(security), Some(from)) = (host, port, security, from) else {
        return Err(errors);
    };
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok((
        Settings {
            host,
            port,
            security: security.as_str().to_owned(),
            user,
            from,
        },
        password,
    ))
}

/// `PUT /admin/mail`: 201 with the mail server set, or 200 with it replaced.
pub(crate) async fn put(
    state: &AppState,
    actor: String,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    no_query(uri, "admin_mail_put")?;
    let doc = json_body_within(headers, body, MAX_BODY).await?;
    let (settings, password) = check(&doc).map_err(ApiError::fields)?;
    let precondition = precondition(headers, true)?;
    // The precondition and the password's rule as the store holds them now, before the password
    // is written.
    let current = state
        .db
        .run(|s| s.mail_server())
        .await
        .map_err(ApiError::store_failed)?;
    let now = salsa_control::store::now();
    salsa_control::mail::admit(
        current.as_ref(),
        &settings,
        password.is_some(),
        &precondition,
        now,
    )
    .map_err(refused)?;
    let password_written = password.is_some();
    if let Some(password) = password {
        state
            .keys
            .put_mail_password(password)
            .await
            .map_err(|e| ApiError::new(Code::Internal, format!("writing the password: {e}")))?;
    }
    let no_user = settings.user.is_none();
    let done = state
        .db
        .run(move |s| s.put_mail_server(&settings, password_written, &precondition, &actor, now))
        .await
        .map_err(ApiError::store_failed)?
        .map_err(refused)?;
    let (status, written) = match done {
        Put::Created(m) => (StatusCode::CREATED, m),
        Put::Replaced(m) => (StatusCode::OK, m),
    };
    if no_user && let Err(e) = state.keys.remove_mail_password().await {
        tracing::warn!("removing the mail server's password failed: {e}");
    }
    tracing::info!(
        host = %written.settings.host,
        port = written.settings.port,
        security = %written.settings.security,
        password_written,
        "admin: mail server written"
    );
    Ok(tagged(status, admin_mail(state, Some(&written))))
}

/// `DELETE /admin/mail`: 204.
pub(crate) async fn delete(
    state: &AppState,
    actor: String,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    no_query(uri, "admin_mail_delete")?;
    let precondition = precondition(headers, false)?;
    let now = salsa_control::store::now();
    state
        .db
        .run(move |s| s.delete_mail_server(&precondition, &actor, now))
        .await
        .map_err(ApiError::store_failed)?
        .map_err(refused)?;
    if let Err(e) = state.keys.remove_mail_password().await {
        tracing::warn!("removing the mail server's password failed: {e}");
    }
    tracing::info!("admin: mail server removed");
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /admin/mail/test`: `MailTest`, whether the mail server took a mail to the caller.
pub(crate) async fn test(
    state: &AppState,
    principal: &Principal,
    uri: &Uri,
) -> Result<Response, ApiError> {
    no_query(uri, "admin_mail_test")?;
    let tested = crate::mail::test(state, principal).await;
    Ok(axum::Json(json!({
        "sent": tested.sent,
        "to": tested.to,
        "message": tested.message,
    }))
    .into_response())
}

fn refused(refusal: Refusal) -> ApiError {
    match refusal {
        Refusal::NotFound => ApiError::new(Code::NotFound, "no mail server is set in the app"),
        Refusal::Exists => ApiError::new(
            Code::Exists,
            "a mail server is set in the app: send If-Match with its ETag to change it",
        ),
        Refusal::Stale => ApiError::new(
            Code::Stale,
            "the mail server changed since its ETag was read: read it again",
        ),
        Refusal::PasswordRequired => ApiError::fields(vec![body_error(
            "/password",
            "is required with a user, and again for a new host, port, security or user: a kept \
             password is never sent anywhere it wasn't written for",
        )]),
    }
}
