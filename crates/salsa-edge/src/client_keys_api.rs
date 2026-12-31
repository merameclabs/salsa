//! Enrolment keys and the computers that wait, as an admin manages them in the API:
//! what `salsa target key add|list|revoke` and `salsa target
//! waiting|admit|refuse` do from the store ([`salsa_control::client_keys`]).
//!
//! - `admin_client_key_list` (`GET /admin/client-keys`): every key, the newest first, paged, each
//!   with who made it, its folder, what its computers offer, its cap, rate and end, how many it has
//!   enrolled and whether it still enrols (`state`).
//! - `admin_client_key_make` (`POST /admin/client-keys`): a key, shown in its answer this once,
//!   with what each computer needs to run `salsa-client enrol URL --key KEY`: the server's URL, its
//!   certificate's pin and the client builds it offers, as `admin_target_client_code`'s answer.
//! - `admin_client_key_revoke` (`POST /admin/client-keys/{id}/revoke`): no computer enrols with it
//!   from then on; those it enrolled stay. A key revoked already is answered as it is.
//! - `admin_client_waiting_list` (`GET /admin/waiting-computers`): the computers a key enrolled
//!   that wait for an admin, by name, paged.
//! - `admin_client_admit` and `admin_client_refuse` (`POST /admin/targets/{name}/client/admit`,
//!   `…/refuse`): a waiting computer put in its key's folder (the target as it is then), or
//!   removed, its client told so and stopped.
//!
//! Each change is audited as the caller, by the store: `client_key.made`, `client_key.revoked`,
//! `client.admitted`, `client.refused`.

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::client_keys::{
    ClientKey, KeyInput, MAX_CAP, MAX_PER_MINUTE, MAX_TTL_S, Offers, Waiting,
};
use salsa_control::store::{self, rfc3339};
use serde_json::{Value, json};
use std::collections::HashMap;

use crate::AppState;
use crate::admin_api::{admin_target_name, json_body_within, name_or_404};
use crate::api::{ApiError, Code};
use crate::app_api::{self, body_error, no_query, percent_decode, unknown_members};
use crate::me_agents_api::{keyed, list_paging};

/// Whether a key enrols a computer now, as `AdminClientKey`'s `state` says it: `live`, or why not.
fn standing(k: &ClientKey, now: i64) -> &'static str {
    if k.revoked_at.is_some() {
        "revoked"
    } else if k.expires_at <= now {
        "ended"
    } else if k.enrolled >= k.cap {
        "full"
    } else {
        "live"
    }
}

/// `AdminClientKey`: a key's row (never the key), with its maker's name from `names`.
fn admin_key(k: &ClientKey, names: &HashMap<String, String>, now: i64) -> Value {
    json!({
        "id": k.id,
        "folder": k.folder,
        "offers": k.offers.as_str(),
        "shell_user": (!k.shell_user.is_empty()).then_some(&k.shell_user),
        "admit": k.admit,
        "cap": k.cap,
        "per_minute": k.per_minute,
        "enrolled": k.enrolled,
        "made_by": k.made_by,
        "who": names.get(&k.made_by).unwrap_or(&k.made_by),
        "made_at": rfc3339(k.made_at),
        "expires_at": rfc3339(k.expires_at),
        "revoked_at": k.revoked_at.map(rfc3339),
        "state": standing(k, now),
    })
}

/// The names of the keys' makers: a person's email (else their name), else the actor's id (a
/// `cli:UID`, `dev`).
async fn maker_names(
    state: &AppState,
    keys: &[ClientKey],
) -> Result<HashMap<String, String>, ApiError> {
    crate::recording::names(state, keys.iter().map(|k| k.made_by.clone()).collect()).await
}

/// `GET /admin/client-keys`: every key, the newest first, paged.
pub(crate) async fn list(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    let (limit, after) = list_paging(uri, "admin_client_key_list")?;
    let keys = state
        .db
        .run(|s| s.client_keys())
        .await
        .map_err(ApiError::store_failed)?;
    let names = maker_names(state, &keys).await?;
    let now = store::now();
    let answer = app_api::page(
        keyed(keys, |k| (k.made_at, k.id.clone())),
        after.as_deref(),
        limit,
        |last| app_api::cursor(last, None, None),
        |_, k| admin_key(&k, &names, now),
    );
    Ok(axum::Json(answer).into_response())
}

/// `ClientKeyInput`, checked: each member that breaks its rule named by its pointer, then the
/// store's own rules (the folder's path, the shell's user) at the member they are about.
fn input_of(doc: Value, now: i64) -> Result<KeyInput, ApiError> {
    let Value::Object(mut fields) = doc else {
        return Err(ApiError::fields(vec![body_error(
            "",
            "must be an object: {\"folder\", \"offers\", \"shell_user\", \"admit\", \"cap\", \
             \"per_minute\", \"ttl_s\"}",
        )]));
    };
    let mut errors = unknown_members(
        &fields,
        &[
            "folder",
            "offers",
            "shell_user",
            "admit",
            "cap",
            "per_minute",
            "ttl_s",
        ],
        "ClientKeyInput",
    );
    let folder = match fields.remove("folder") {
        Some(Value::String(f)) => match salsa_control::groups::check_path("the folder", &f) {
            Ok(()) => Some(f),
            Err(why) => {
                errors.push(body_error("/folder", why));
                None
            }
        },
        _ => {
            errors.push(body_error(
                "/folder",
                "is required: the folder its computers go in, names joined by /",
            ));
            None
        }
    };
    let offers = fields
        .remove("offers")
        .and_then(|v| v.as_str().and_then(Offers::parse));
    if offers.is_none() {
        errors.push(body_error(
            "/offers",
            "is required: desktop, shell or both, what each computer offers",
        ));
    }
    let shell_user = match fields.remove("shell_user") {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(u)) => Some(Some(u)),
        Some(_) => None,
    };
    if shell_user.is_none() {
        errors.push(body_error(
            "/shell_user",
            "must be the user Salsa logs in as to each computer's sshd, or null",
        ));
    }
    let admit = fields.remove("admit").and_then(|v| v.as_bool());
    if admit.is_none() {
        errors.push(body_error(
            "/admit",
            "is required: true when each computer waits for an admin",
        ));
    }
    let mut int = |name: &str, max: i64, what: &str| {
        let n = fields
            .remove(name)
            .and_then(|v| v.as_i64())
            .filter(|n| (1..=max).contains(n));
        if n.is_none() {
            errors.push(body_error(
                &format!("/{name}"),
                format!("is required: an integer from 1 to {max}, {what}"),
            ));
        }
        n
    };
    let cap = int("cap", MAX_CAP, "the most computers it enrols");
    let per_minute = int(
        "per_minute",
        MAX_PER_MINUTE,
        "the most it enrols in a minute",
    );
    let ttl_s = int("ttl_s", MAX_TTL_S, "how long it lasts, in seconds");
    let (
        Some(folder),
        Some(offers),
        Some(shell_user),
        Some(admit),
        Some(cap),
        Some(per_minute),
        Some(ttl_s),
    ) = (folder, offers, shell_user, admit, cap, per_minute, ttl_s)
    else {
        return Err(ApiError::fields(errors));
    };
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    let input = KeyInput {
        folder,
        offers,
        shell_user,
        admit,
        cap,
        per_minute,
        expires_at: now.saturating_add(ttl_s),
    };
    // The store's rules: what is left is the shell's user, needed with a shell and refused without.
    input
        .check(now)
        .map_err(|why| ApiError::fields(vec![body_error("/shell_user", why)]))?;
    Ok(input)
}

/// `POST /admin/client-keys`: a key made, 201 with the key this once.
pub(crate) async fn make(
    state: &AppState,
    actor: String,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    no_query(uri, "admin_client_key_make")?;
    let doc = json_body_within(headers, body, crate::admin_api::MAX_BODY).await?;
    let now = store::now();
    let input = input_of(doc, now)?;
    let (made, key) = state
        .db
        .run(move |s| {
            let made = match s.client_key_make(&input, &actor, now)? {
                Ok(made) => made,
                Err(why) => return Ok(Err(why)),
            };
            let key = s.client_key(&made.id)?;
            Ok(Ok((made, key)))
        })
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|why| ApiError::fields(vec![body_error("", why)]))?;
    let key = key.ok_or_else(|| {
        ApiError::store_failed(anyhow::anyhow!(
            "the key {} wasn't there once made",
            made.id
        ))
    })?;
    tracing::info!(key = %key.id, folder = %key.folder, "admin: an enrolment key made");
    let names = maker_names(state, std::slice::from_ref(&key)).await?;
    let answer = json!({
        "key": made.key.as_str(),
        "client_key": admin_key(&key, &names, now),
        "url": state.public_url(),
        "pin": state.serving_cert.get().map(|served| served.info().sha256),
        "downloads": crate::salsa_client::downloads(&state.config.targets),
    });
    Ok((StatusCode::CREATED, axum::Json(answer)).into_response())
}

/// `POST /admin/client-keys/{id}/revoke`: 200 with the key as it is now, revoked.
pub(crate) async fn revoke(
    state: &AppState,
    raw: &str,
    actor: String,
    uri: &Uri,
) -> Result<Response, ApiError> {
    let id = percent_decode(raw).unwrap_or_default();
    no_query(uri, "admin_client_key_revoke")?;
    let now = store::now();
    let wanted = id.clone();
    let (key, revoked) = state
        .db
        .run(move |s| {
            Ok(match s.client_key_revoke(&wanted, &actor, now)? {
                None => None,
                Some(revoked) => s.client_key(&wanted)?.map(|key| (key, revoked)),
            })
        })
        .await
        .map_err(ApiError::store_failed)?
        .ok_or_else(|| {
            ApiError::new(
                Code::NotFound,
                format!(
                    "no enrolment key {}",
                    Some(id.as_str())
                        .filter(|id| id.len() <= app_api::MAX_NAME)
                        .unwrap_or("of that id")
                ),
            )
        })?;
    if revoked {
        tracing::info!(key = %key.id, "admin: an enrolment key revoked");
    }
    let names = maker_names(state, std::slice::from_ref(&key)).await?;
    Ok(axum::Json(admin_key(&key, &names, now)).into_response())
}

/// `WaitingComputer`.
fn waiting(w: &Waiting) -> Value {
    json!({
        "name": w.target,
        "shell": w.shell,
        "hostname": w.hostname,
        "key": w.key,
        "folder": w.folder,
        "enrolled_at": rfc3339(w.enrolled_at),
    })
}

/// `GET /admin/waiting-computers`: by name, paged.
pub(crate) async fn waiting_list(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    let (limit, after) = list_paging(uri, "admin_client_waiting_list")?;
    let all = state
        .db
        .run(|s| s.waiting_clients())
        .await
        .map_err(ApiError::store_failed)?;
    let answer = app_api::page(
        all.into_iter().map(|w| (w.target.clone(), w)).collect(),
        after.as_deref(),
        limit,
        |last| app_api::cursor(last, None, None),
        |_, w| waiting(&w),
    );
    Ok(axum::Json(answer).into_response())
}

/// No computer named `name` waits.
fn not_waiting(name: &str) -> ApiError {
    ApiError::new(
        Code::NotFound,
        format!("no computer named {name} waits for an admin: it was admitted, refused or removed"),
    )
}

/// `POST /admin/targets/{name}/client/admit`: 200 with the computer's target, in its key's folder.
pub(crate) async fn admit(
    state: &AppState,
    raw: &str,
    actor: String,
    uri: &Uri,
) -> Result<Response, ApiError> {
    let name = name_or_404(raw, admin_target_name, "computer")?;
    no_query(uri, "admin_client_admit")?;
    let now = store::now();
    let lookup = name.clone();
    let found = state
        .db
        .run(move |s| {
            if !s.client_admit(&lookup, &actor, now)? {
                return Ok(None);
            }
            let Some(a) = s.admin_target(&lookup)? else {
                return Ok(None);
            };
            let client = s.client_state(&lookup, now)?;
            Ok(Some((a, client)))
        })
        .await
        .map_err(ApiError::store_failed)?
        .ok_or_else(|| not_waiting(&name))?;
    tracing::info!(target = %name, folder = ?found.0.entry.group, "admin: a computer admitted");
    Ok(crate::admin_api::tagged(
        StatusCode::OK,
        crate::admin_api::admin_target(state, &found.0, found.1.as_ref()),
    ))
}

/// `POST /admin/targets/{name}/client/refuse`: 204, its targets removed and its client stopped.
pub(crate) async fn refuse(
    state: &AppState,
    raw: &str,
    actor: String,
    uri: &Uri,
) -> Result<Response, ApiError> {
    let name = name_or_404(raw, admin_target_name, "computer")?;
    no_query(uri, "admin_client_refuse")?;
    let now = store::now();
    let lookup = name.clone();
    let refused = state
        .db
        .run(move |s| s.client_refuse(&lookup, &actor, now))
        .await
        .map_err(ApiError::store_failed)?;
    if !refused {
        return Err(not_waiting(&name));
    }
    tracing::info!(target = %name, "admin: a computer refused");
    // Its client's link ends here now, not at the event's next read; other nodes' at that read.
    state.salsa_clients.revoke(&name);
    Ok(StatusCode::NO_CONTENT.into_response())
}
