//! People, as an admin manages them: `admin_user_list`,
//! `admin_user_get`, `admin_user_put`, `admin_user_delete` and `admin_role_list` under
//! `/api/v1/admin/`, after the admin check.
//!
//! - **A user's settings** are one `UserSettings` document: their roles, which are their verified
//!   email's grants, and whether they are turned off. Its tag is a hash of the document.
//! - **An edit** checks the path, the query, the body and the precondition, then in one store
//!   transaction the tag, the roles' rule (an email to grant them to) and the self rule (an admin
//!   can't turn off their own account or take away their own last admin role, also through another
//!   user with the same verified email), and writes, audited as the caller.
//! - **Turning a user off** deletes their sign-in sessions in that transaction;
//!   then, before the answer, it ends every hub they own (SWP `Closed` `revoked`), and stops their
//!   hosted clients' and connector tokens' agents as a kill does, their jobs on the targets with
//!   them, audited `agent.stopped`. Its answer's
//!   `unreached` names the targets where their jobs couldn't be stopped, as a kill's does.
//! - **Removing a user** (admin roles) deletes their account in one store transaction, under the
//!   same tag and self rule: their email's grants, their passkeys, sign-in sessions, connected
//!   apps and connector tokens. Then it ends what they have open, as turning off does, and answers
//!   `UserRemoved`: the targets it couldn't reach. The audit log and their recordings stay.
//! - **A sysadmin's edit** (admin roles) gives or takes away no role that makes a kind of admin
//!   ([`Admin::may_change`]), and so removes no user who holds one, nor turns one off or on: 403.
//! - **The roles' list** is derived from what holds a role: grants, service principals and
//!   targets (agents' sandbox targets aside). Each says the kind of admin it makes, if any.

use std::collections::BTreeMap;

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::audit::Event;
use salsa_control::kills::Outcome;
use salsa_control::people::{
    AdminKind, AdminRoles, NotPut, Person, RoleHolders, UserSettings, verified_email,
};
use salsa_ipc::keys::Precondition;
use salsa_ipc::time::rfc3339;
use salsa_proto::control::CloseReason;
use serde_json::{Value, json};

use crate::AppState;
use crate::admin_api::{Admin, admin_kinds, json_body_within, precondition, tagged};
use crate::api::{ApiError, Code, FieldError};
use crate::app_api::{
    self, body_error, no_query, paging, query_error, query_params, unknown_members,
};
use crate::kills::Stop;

#[cfg(test)]
mod tests;

/// The most bytes of `admin_user_put`'s body.
pub const MAX_BODY: usize = 4096;

/// The self rule's refusal.
const SELF_RULE: &str = "you can't turn off your own account or take away your own admin role";

/// The self rule's refusal of a removal (admin roles).
const SELF_REMOVAL: &str =
    "you can't remove your own account, or one with your email while it holds your admin role";

/// `UserSettings`, members in the schema's order.
fn document(settings: &UserSettings) -> Value {
    json!({"roles": settings.roles, "disabled": settings.disabled})
}

/// A user's tag: the first 32 hex digits of SHA-256 over their settings as answered.
pub(crate) fn etag(settings: &UserSettings) -> String {
    salsa_control::settings::etag(&document(settings))
}

/// `AdminUser`, its `unreached` empty: `admin_user_put` fills it when it turns them off.
fn admin_user(p: &Person) -> Value {
    let local = p.is_local();
    json!({
        "id": p.user.id,
        "kind": if local { "local" } else { "oidc" },
        "issuer": if local { None } else { Some(&p.user.issuer) },
        "email": p.user.email,
        "email_verified": p.user.email_verified,
        "name": p.user.name,
        "settings": document(&p.settings),
        "passkeys": p.passkeys,
        "created_at": rfc3339(p.user.created_at),
        "last_login_at": rfc3339(p.user.last_login_at),
        "disabled_at": p.disabled_at.map(rfc3339),
        "etag": etag(&p.settings),
        "unreached": [],
    })
}

/// The list's key: by `created_at`, then id.
fn key(p: &Person) -> String {
    format!("{:020}/{}", p.user.created_at.max(0), p.user.id)
}

/// The (`created_at`, id) that [`key`] made `text` from, if it did.
fn unkey(text: &str) -> Option<(i64, &str)> {
    let (at, id) = text.split_once('/')?;
    if at.len() != 20 || !at.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((at.parse().ok()?, id))
}

/// `GET /admin/users`: by `created_at` then id, `q` matching an email or a name, paged.
pub(crate) async fn list(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    let mut errors = Vec::new();
    let params = query_params(
        uri,
        "admin_user_list",
        &["q", "limit", "cursor"],
        &mut errors,
    );
    let get = |name: &str| {
        params
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    };
    let q = get("q");
    if q.is_some_and(|q| q.is_empty() || q.len() > app_api::MAX_NAME) {
        errors.push(query_error("q", "must be 1–128 bytes"));
    }
    let (limit, after) = paging(get, q, None, &mut errors);
    // A cursor holds a key `key` made: one it didn't make isn't one this server gave.
    let bound = after.as_deref().map(unkey);
    if bound.is_some_and(|b| b.is_none()) {
        errors.push(query_error("cursor", "isn't a cursor this server gave"));
    }
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    let filter = q.map(str::to_owned);
    let from = bound.flatten().map(|(at, id)| (at, id.to_owned()));
    // The store reads the page after the cursor's key and one row more, which says whether there
    // is a next.
    let all = state
        .db
        .run(move |s| {
            let from = from.as_ref().map(|(at, id)| (*at, id.as_str()));
            s.people(filter.as_deref(), from, limit + 1)
        })
        .await
        .map_err(ApiError::store_failed)?;
    let items = all.into_iter().map(|p| (key(&p), p)).collect();
    let answer = app_api::page(
        items,
        None,
        limit,
        |last| app_api::cursor(last, q, None),
        |_, p| admin_user(&p),
    );
    Ok(axum::Json(answer).into_response())
}

/// 404 for an id that isn't a user's.
fn not_found(raw: &str) -> ApiError {
    ApiError::new(
        Code::NotFound,
        format!(
            "no user {}",
            Some(raw)
                .filter(|id| id.len() <= app_api::MAX_NAME)
                .unwrap_or("of that id")
        ),
    )
}

/// `GET /admin/users/{id}`.
pub(crate) async fn get(state: &AppState, raw: &str, uri: &Uri) -> Result<Response, ApiError> {
    if !salsa_control::is_id(raw, "u-") {
        return Err(not_found(raw));
    }
    no_query(uri, "admin_user_get")?;
    let id = raw.to_owned();
    let found = state
        .db
        .run(move |s| s.person(&id))
        .await
        .map_err(ApiError::store_failed)?
        .ok_or_else(|| not_found(raw))?;
    Ok(tagged(StatusCode::OK, admin_user(&found)))
}

/// A body's `roles` member: a list of at most [`MAX_USER_ROLES`] role names, each once. Each
/// that breaks its rule is named by its pointer in `errors`.
///
/// [`MAX_USER_ROLES`]: salsa_control::people::MAX_USER_ROLES
pub(crate) fn roles_member(member: Option<&Value>, errors: &mut Vec<FieldError>) -> Vec<String> {
    let mut roles: Vec<String> = Vec::new();
    match member {
        Some(Value::Array(items)) => {
            if items.len() > salsa_control::people::MAX_USER_ROLES {
                errors.push(body_error("/roles", "may list at most 64 roles"));
            }
            for (i, item) in items.iter().enumerate() {
                let pointer = format!("/roles/{i}");
                match item {
                    Value::String(role) if !salsa_control::validate::valid_name(role) => {
                        errors.push(body_error(&pointer, "must match ^[a-z0-9][a-z0-9-]{0,62}$"))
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
    roles.sort();
    roles
}

/// `UserSettings`, checked: each member that breaks its rule named by its pointer.
fn check(doc: &Value) -> Result<UserSettings, Vec<FieldError>> {
    let Value::Object(fields) = doc else {
        return Err(vec![body_error(
            "",
            "must be an object: {\"roles\", \"disabled\"}",
        )]);
    };
    let mut errors = unknown_members(fields, &["roles", "disabled"], "UserSettings");
    let roles = roles_member(fields.get("roles"), &mut errors);
    let disabled = match fields.get("disabled") {
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            errors.push(body_error("/disabled", "must be true or false"));
            false
        }
        None => {
            errors.push(body_error("/disabled", "is required"));
            false
        }
    };
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(UserSettings { roles, disabled })
}

/// `PUT /admin/users/{id}`: 200 with the user as they are now.
pub(crate) async fn put(
    state: &AppState,
    raw: &str,
    principal: &Principal,
    admin: Admin,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    // 3. The path and the query.
    if !salsa_control::is_id(raw, "u-") {
        return Err(not_found(raw));
    }
    no_query(uri, "admin_user_put")?;
    // 4. The body.
    let doc = json_body_within(headers, body, MAX_BODY).await?;
    let wanted = check(&doc).map_err(ApiError::fields)?;
    // 5. The precondition.
    let precondition = precondition(headers, true)?;
    // 6–8. The state, the change's rules and the write, in one transaction.
    let id = raw.to_owned();
    let actor = principal.id().to_owned();
    let caller = match principal {
        Principal::User(caller) => Some(caller.clone()),
        _ => None,
    };
    let kinds = admin_kinds(state);
    let settings = wanted.clone();
    let now = salsa_control::store::now();
    let changed = state
        .db
        .run(move |s| {
            s.put_user_settings(
                &id,
                &settings,
                &actor,
                caller.as_deref(),
                now,
                |before, caller_row| {
                    let wanted = Some(&settings);
                    rules(before, caller_row, wanted, &precondition, &admin, &kinds)
                },
            )
        })
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|refused| match refused {
            NotPut::NotFound => not_found(raw),
            NotPut::Refused(e) => e,
        })?;
    let unreached = if changed.turned_off {
        end_everything_of(
            state,
            &changed.person.user.id,
            principal.id(),
            "user.disabled",
        )
        .await
    } else {
        Vec::new()
    };
    tracing::info!(
        user = %changed.person.user.id,
        roles = ?changed.person.settings.roles,
        disabled = changed.person.settings.disabled,
        "admin: user written"
    );
    let mut answer = admin_user(&changed.person);
    answer["unreached"] = json!(unreached);
    Ok(tagged(StatusCode::OK, answer))
}

/// `DELETE /admin/users/{id}` with `If-Match` (admin roles): 200 `UserRemoved`, the user removed,
/// what they had open ended, and the targets where their agents' jobs couldn't be stopped.
pub(crate) async fn delete(
    state: &AppState,
    raw: &str,
    principal: &Principal,
    admin: Admin,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    if !salsa_control::is_id(raw, "u-") {
        return Err(not_found(raw));
    }
    no_query(uri, "admin_user_delete")?;
    let precondition = precondition(headers, false)?;
    let id = raw.to_owned();
    let actor = principal.id().to_owned();
    let caller = match principal {
        Principal::User(caller) => Some(caller.clone()),
        _ => None,
    };
    let kinds = admin_kinds(state);
    let now = salsa_control::store::now();
    let removed = state
        .db
        .run(move |s| {
            s.remove_user(&id, &actor, caller.as_deref(), now, |before, caller_row| {
                rules(before, caller_row, None, &precondition, &admin, &kinds)
            })
        })
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|refused| match refused {
            NotPut::NotFound => not_found(raw),
            NotPut::Refused(e) => e,
        })?;
    let unreached =
        end_everything_of(state, &removed.user.id, principal.id(), "user.removed").await;
    tracing::info!(
        user = %removed.user.id,
        roles = ?removed.settings.roles,
        passkeys = removed.passkeys,
        "admin: user removed"
    );
    Ok(axum::Json(json!({"unreached": unreached})).into_response())
}

/// An edit's rules, against the user as the transaction read them: an edit to
/// `wanted`, or a removal (`None`), which takes every role away.
fn rules(
    before: &Person,
    caller: Option<&salsa_control::users::User>,
    wanted: Option<&UserSettings>,
    precondition: &Precondition,
    admin: &Admin,
    kinds: &AdminRoles,
) -> Result<(), ApiError> {
    // 6. The state.
    match precondition {
        Precondition::Absent => {
            return Err(ApiError::new(
                Code::Exists,
                format!(
                    "user {} exists: send If-Match with its ETag to change it (a PUT never makes a user)",
                    before.user.id
                ),
            ));
        }
        Precondition::Etag(tag) if *tag != etag(&before.settings) => {
            return Err(ApiError::new(
                Code::Stale,
                format!(
                    "user {} changed since its ETag was read: read it again",
                    before.user.id
                ),
            ));
        }
        Precondition::Etag(_) | Precondition::Exists => {}
    }
    // 7. Roles go to a verified email.
    let email = before.verified_email();
    let roles_after = wanted.map_or(&[][..], |w| &w.roles);
    if email.is_none() && !roles_after.is_empty() {
        return Err(ApiError::fields(vec![body_error(
            "/roles",
            "this user has no verified email, and roles are granted to an email",
        )]));
    }
    // Admin roles: a sysadmin gives and takes away no role that makes a kind of admin.
    let roles_before = &before.settings.roles;
    admin.may_change(
        roles_after
            .iter()
            .filter(|r| !roles_before.contains(r))
            .chain(roles_before.iter().filter(|r| !roles_after.contains(r))),
    )?;
    // Nor turns off or on a person who holds one: off, the role makes nothing.
    if let (Some(wanted), Some(kinds)) = (wanted, admin.sysadmin())
        && wanted.disabled != before.settings.disabled
        && let Some(held) = kinds.first_reserved(roles_before)
    {
        return Err(ApiError::new(
            Code::Forbidden,
            format!(
                "only an admin turns off or on a person who holds the role {}, which makes {}: \
                 you are a sysadmin",
                held.role,
                crate::admin_api::makes(held.kind)
            ),
        ));
    }
    // The self rule, when the caller is a user: the role that lets them administer
    // is theirs to keep, an admin's or a sysadmin's.
    if let Some(caller) = caller {
        let own = caller.id == before.user.id;
        let same_email = email.is_some() && verified_email(caller) == email;
        let drops_admin = kinds.admin(roles_before) && !kinds.admin(roles_after);
        let refusal = match wanted {
            Some(wanted) => {
                ((own && wanted.disabled) || (same_email && drops_admin)).then_some(SELF_RULE)
            }
            None => (own || (same_email && drops_admin)).then_some(SELF_REMOVAL),
        };
        if let Some(refusal) = refusal {
            return Err(ApiError::new(Code::Forbidden, refusal));
        }
    }
    Ok(())
}

/// Outside the store, for a user turned off or removed by `actor` (`because`, the
/// change's action: `user.disabled` or `user.removed`): every hub `user` owns ends with `revoked`,
/// the agent runs Salsa started for them stop (Agents in the app): a run with no person behind it
/// would go on asking its provider; and their hosted clients' and connector tokens' agents stop
/// as a kill stops them ([`stop_agents_of`]). It answers once they have, with the targets where
/// their jobs couldn't be stopped, sorted.
pub(crate) async fn end_everything_of(
    state: &AppState,
    user: &str,
    actor: &str,
    because: &'static str,
) -> Vec<String> {
    let hubs = crate::hub::owned_by(&state.sessions, user);
    for hub in &hubs {
        hub.send(crate::hub::Cmd::End(CloseReason::Revoked)).await;
    }
    let runs = state.runs.stop_all_of(user, "an admin");
    // In a task of its own, so a request that goes away doesn't leave it half done.
    let stopping = tokio::spawn(stop_agents_of(
        state.clone(),
        user.to_owned(),
        actor.to_owned(),
        because,
    ));
    let stopped = stopping.await.unwrap_or_default();
    tracing::info!(
        user = %user,
        sessions = hubs.len(),
        agent_sessions = stopped.sessions,
        jobs = stopped.jobs,
        unreached = %stopped.unreached.join(","),
        runs,
        "a user turned off or removed: their sessions ended"
    );
    stopped.unreached
}

/// Stops user `user`'s hosted clients' and connector tokens' agents, as a kill does but with no
/// kill left in force (the clients and tokens are refused already, or gone): their sessions on
/// this node end (`session.closed` says `revoked`), each stopping its jobs first, and the jobs
/// their records name on every other target (another node's sessions', or those of sessions
/// that ended) stop through kill sessions, within [`crate::kills::KILL_TARGET_TIMEOUT_S`]. Each
/// agent that had any is audited `agent.stopped` as `actor`, with what stopped. All of them: the
/// sessions that ended, the jobs that stopped, and the targets that didn't answer.
async fn stop_agents_of(
    state: AppState,
    user: String,
    actor: String,
    because: &'static str,
) -> Outcome {
    let mut sessions: BTreeMap<String, Vec<_>> = BTreeMap::new();
    for agent in state.agents.take_all_for_user(&user) {
        sessions
            .entry(agent.principal.clone())
            .or_default()
            .push(agent);
    }
    let who = user.clone();
    match state.db.run(move |s| s.job_owners_for(&who)).await {
        Ok(owners) => {
            for owner in owners {
                sessions.entry(owner).or_default();
            }
        }
        Err(e) => {
            tracing::error!(user = %user, error = %format!("{e:#}"), "reading the user's agents' jobs failed");
        }
    }
    let refused = ApiError::new(
        Code::SessionExpired,
        "the session was ended because an admin turned off or removed its person",
    );
    let mut stopping = tokio::task::JoinSet::new();
    for (agent, taken) in sessions {
        let (state, refused) = (state.clone(), refused.clone());
        stopping.spawn(async move {
            let outcome =
                crate::kills::stop_jobs(&state, &agent, taken, refused, Stop::PersonGone).await;
            (agent, outcome)
        });
    }
    let mut all = Outcome::default();
    while let Some(joined) = stopping.join_next().await {
        let Ok((agent, outcome)) = joined else {
            continue;
        };
        all.sessions += outcome.sessions;
        all.jobs += outcome.jobs;
        all.unreached.extend(outcome.unreached.iter().cloned());
        if outcome.sessions > 0 || outcome.jobs > 0 || !outcome.unreached.is_empty() {
            let event = Event::AgentStopped {
                because,
                sessions: outcome.sessions,
                jobs: outcome.jobs,
                unreached: outcome.unreached,
            };
            state.audit.append(&actor, &agent, event);
        }
    }
    all.unreached.sort();
    all.unreached.dedup();
    all
}

/// `Role`: `admin` is whether it makes an admin, and `kind` the kind of admin it makes (admin
/// roles: `admin`, `sysadmin` or `auditor`), null for none.
fn role(state: &AppState, r: &RoleHolders) -> Value {
    let kind = admin_kinds(state).kind(&r.role);
    json!({
        "role": r.role,
        "admin": kind == Some(AdminKind::Admin),
        "kind": kind.map(AdminKind::as_str),
        "emails": r.emails.first,
        "email_count": r.emails.count,
        "principals": r.principals.first,
        "principal_count": r.principals.count,
        "targets": r.targets.first,
        "target_count": r.targets.count,
    })
}

/// `GET /admin/roles`: every role something holds, by name, paged.
pub(crate) async fn roles(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    let mut errors = Vec::new();
    let params = query_params(uri, "admin_role_list", &["limit", "cursor"], &mut errors);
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
    let from = after.clone();
    // The store reads the page after the cursor and one role more.
    let all = state
        .db
        .run(move |s| s.role_holders(from.as_deref(), limit + 1))
        .await
        .map_err(ApiError::store_failed)?;
    let items = all.into_iter().map(|r| (r.role.clone(), r)).collect();
    let answer = app_api::page(
        items,
        None,
        limit,
        |last| app_api::cursor(last, None, None),
        |_, r| role(state, &r),
    );
    Ok(axum::Json(answer).into_response())
}
