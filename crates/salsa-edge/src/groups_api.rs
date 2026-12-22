//! Targets in folders in the API: the admin's five operations on the folders
//! (`admin_target_group_list`, `_get`, `_put`, `_move` and `_delete`), and a person's
//! (`target_group_list`), what they browse; and a target's own folder, which isn't one of its
//! settings: `AdminTarget`'s `group`, set by `admin_target_group_set`. `GET /targets?group=…` (and
//! the admin's) lists a folder's targets ([`crate::app_api::list_query`]).
//!
//! A folder is named in a path by its whole path, percent-encoded as one segment
//! (`/admin/target-groups/floor-3%2Feast`). Its roles are granted on every target in it and in its
//! subfolders; what a person may use is decided in the store ([`salsa_control::groups`]), and the
//! access sweep ends the sessions of whoever lost a target by a folder's change, as it does a
//! removed role's ([`crate::access`]).

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::groups::{self, AdminGroup, GroupRefusal};
use salsa_control::inventory::AdminRefusal;
use serde_json::{Value, json};

use crate::AppState;
use crate::admin_api::{json_body_within, name_or_404, precondition, tagged};
use crate::api::{ApiError, Code, FieldError};
use crate::app_api::{self, body_error, no_query, query_error, query_params, unknown_members};

/// The most bytes of a folder's `PUT` or move body.
const MAX_BODY: usize = 16_384;

/// The most roles a folder has.
pub(crate) const MAX_ROLES: usize = 64;

/// The rule a folder's path keeps, for a refusal.
const PATH_RULE: &str = "must be folder names joined by /, each matching ^[a-z0-9][a-z0-9-]{0,62}$, \
     at most 8 deep";

fn valid_path(path: &str) -> bool {
    groups::check_path("path", path).is_ok()
}

/// `AdminTargetGroup`: `{path, name, parent, roles, targets, groups, etag}`.
fn admin_group(group: &AdminGroup) -> Value {
    let parent = groups::parent(&group.path);
    json!({
        "path": group.path,
        "name": group.name(),
        "parent": (!parent.is_empty()).then_some(parent),
        "roles": group.roles,
        "targets": group.targets,
        "groups": group.groups,
        "etag": group.etag(),
    })
}

/// A list's `parent`, `limit` and `cursor`: the parent's path (`""` for the top), the limit and
/// the cursor's key.
fn list_params(uri: &Uri, op: &str) -> Result<(String, usize, Option<String>), ApiError> {
    let mut errors = Vec::new();
    let params = query_params(uri, op, &["parent", "limit", "cursor"], &mut errors);
    let get = |name: &str| {
        params
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    };
    let parent = get("parent").unwrap_or_default().to_owned();
    if !parent.is_empty() && !valid_path(&parent) {
        errors.push(query_error("parent", PATH_RULE));
    }
    let (limit, after) = app_api::paging_for(
        get,
        &json!(["target_groups", parent]),
        "belongs to another query: use it with the same parent it came with",
        &mut errors,
    );
    if errors.is_empty() {
        Ok((parent, limit, after))
    } else {
        Err(ApiError::fields(errors))
    }
}

/// The page of `items` the store read (the page after the cursor and one row more), with a
/// cursor of `parent`'s.
fn page_of<T>(
    items: Vec<(String, T)>,
    parent: &str,
    limit: usize,
    show: impl Fn(String, T) -> Value,
) -> Value {
    app_api::page(
        items,
        None,
        limit,
        |last| app_api::cursor_for(last, &json!(["target_groups", parent])),
        show,
    )
}

/// `GET /target-groups`: the folders under `parent` that hold a target the caller may use, in
/// them or below, by path in byte order, a page at a time.
pub(crate) async fn usable_list(
    state: &AppState,
    principal: Principal,
    uri: &Uri,
) -> Result<Value, ApiError> {
    let (parent, limit, after) = list_params(uri, "target_group_list")?;
    let under = parent.clone();
    let rows = state
        .db
        .run(move |s| {
            s.usable_groups_page(
                &principal,
                &under,
                after.as_deref(),
                limit.saturating_add(1),
            )
        })
        .await
        .map_err(ApiError::store_failed)?;
    Ok(page_of(
        rows.into_iter().map(|p| (p.clone(), p)).collect(),
        &parent,
        limit,
        |_, path| json!({"path": path, "name": groups::name(&path)}),
    ))
}

/// `GET /admin/target-groups`: the folders under `parent`, a page at a time.
pub(crate) async fn list(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    let (parent, limit, after) = list_params(uri, "admin_target_group_list")?;
    let under = parent.clone();
    let rows = state
        .db
        .run(move |s| s.admin_groups_page(&under, after.as_deref(), limit.saturating_add(1)))
        .await
        .map_err(ApiError::store_failed)?;
    let answer = page_of(
        rows.into_iter().map(|g| (g.path.clone(), g)).collect(),
        &parent,
        limit,
        |_, g| admin_group(&g),
    );
    Ok(axum::Json(answer).into_response())
}

fn not_found(path: &str) -> ApiError {
    ApiError::new(Code::NotFound, format!("no folder {path}"))
}

/// `GET /admin/target-groups/{path}`.
pub(crate) async fn get(state: &AppState, raw: &str, uri: &Uri) -> Result<Response, ApiError> {
    let path = name_or_404(raw, valid_path, "folder")?;
    no_query(uri, "admin_target_group_get")?;
    let lookup = path.clone();
    let found = state
        .db
        .run(move |s| s.admin_group(&lookup))
        .await
        .map_err(ApiError::store_failed)?
        .ok_or_else(|| not_found(&path))?;
    Ok(tagged(StatusCode::OK, admin_group(&found)))
}

/// A refusal of the store's, as problem details.
fn refused(path: &str, refusal: GroupRefusal) -> ApiError {
    match refusal {
        GroupRefusal::Exists => ApiError::new(
            Code::Exists,
            format!("a folder {path} exists: send If-Match with its ETag to change its roles"),
        ),
        GroupRefusal::NotFound => not_found(path),
        GroupRefusal::Stale => ApiError::new(
            Code::Stale,
            format!("folder {path} changed since its ETag was read: read it again"),
        ),
        GroupRefusal::IntoItself => ApiError::fields(vec![body_error(
            "/to",
            format!("is {path} or a folder in it: a folder can't be moved into itself"),
        )]),
        GroupRefusal::TooDeep(depth) => ApiError::fields(vec![body_error(
            "/to",
            format!(
                "would make a folder {depth} deep: a folder is at most {} deep",
                groups::MAX_DEPTH
            ),
        )]),
        GroupRefusal::NotEmpty(holds) => ApiError::new(
            Code::PreconditionFailed,
            format!(
                "folder {path} holds {holds}: remove it with contents=true to remove its folders \
                 too and put its targets in {}",
                match groups::parent(path) {
                    "" => "no folder".to_owned(),
                    parent => parent.to_owned(),
                }
            ),
        ),
        GroupRefusal::Store(e) => ApiError::store_failed(e),
    }
}

/// `TargetGroupSettings`: `{"roles": [ROLE, …]}`, each a role's name once, at most
/// [`MAX_ROLES`].
fn check_roles(doc: &Value) -> Result<Vec<String>, Vec<FieldError>> {
    let Value::Object(fields) = doc else {
        return Err(vec![body_error("", "must be an object: {\"roles\"}")]);
    };
    let mut errors = unknown_members(fields, &["roles"], "TargetGroupSettings");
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
                        errors.push(body_error(&pointer, "must match ^[a-z0-9][a-z0-9-]{0,62}$"));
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
    if errors.is_empty() {
        Ok(roles)
    } else {
        Err(errors)
    }
}

/// `PUT /admin/target-groups/{path}`: makes the folder (201, its parents too) or sets its roles
/// (200), by its precondition.
pub(crate) async fn put(
    state: &AppState,
    raw: &str,
    actor: String,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let path = app_api::percent_decode(raw)
        .filter(|p| valid_path(p))
        .ok_or_else(|| {
            ApiError::fields(vec![FieldError {
                place: "path",
                name: "path".into(),
                detail: PATH_RULE.to_owned(),
            }])
        })?;
    no_query(uri, "admin_target_group_put")?;
    let doc = json_body_within(headers, body, MAX_BODY).await?;
    let roles = check_roles(&doc).map_err(ApiError::fields)?;
    let precondition = precondition(headers, true)?;
    let now = salsa_control::store::now();
    let at = path.clone();
    let (added, written) = state
        .db
        .run(move |s| Ok(s.put_group_if(&at, &roles, &precondition, &actor, now)))
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|r| refused(&path, r))?;
    tracing::info!(group = %path, roles = ?written.roles, ?added, "admin: folder written");
    let status = match added {
        salsa_control::inventory::Added::Added => StatusCode::CREATED,
        salsa_control::inventory::Added::Replaced => StatusCode::OK,
    };
    Ok(tagged(status, admin_group(&written)))
}

/// `POST /admin/target-groups/{path}/move`: `{"to": PATH}`, a rename or a move under another
/// parent (made if it isn't there), with everything the folder holds. 200, the folder as it is
/// now.
pub(crate) async fn move_to(
    state: &AppState,
    raw: &str,
    actor: String,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let path = name_or_404(raw, valid_path, "folder")?;
    no_query(uri, "admin_target_group_move")?;
    let doc = json_body_within(headers, body, MAX_BODY).await?;
    let Value::Object(fields) = &doc else {
        return Err(ApiError::fields(vec![body_error(
            "",
            "must be an object: {\"to\"}",
        )]));
    };
    let mut errors = unknown_members(fields, &["to"], "TargetGroupMove");
    let to = match fields.get("to") {
        Some(Value::String(to)) if valid_path(to) => Some(to.clone()),
        Some(_) => {
            errors.push(body_error("/to", PATH_RULE));
            None
        }
        None => {
            errors.push(body_error("/to", "is required"));
            None
        }
    };
    let Some(to) = to.filter(|_| errors.is_empty()) else {
        return Err(ApiError::fields(errors));
    };
    let now = salsa_control::store::now();
    let (from, dest) = (path.clone(), to.clone());
    let moved = state
        .db
        .run(move |s| Ok(s.move_group(&from, &dest, &actor, now)))
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|r| match r {
            GroupRefusal::Exists => ApiError::new(
                Code::Exists,
                format!("a folder {to} exists: move this one to another path"),
            ),
            r => refused(&path, r),
        })?;
    tracing::info!(group = %path, to = %moved.path, "admin: folder moved");
    Ok(tagged(StatusCode::OK, admin_group(&moved)))
}

/// `DELETE /admin/target-groups/{path}`: 204. One that holds targets or folders is refused with
/// what it holds, unless `contents=true`.
pub(crate) async fn delete(
    state: &AppState,
    raw: &str,
    actor: String,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    let path = name_or_404(raw, valid_path, "folder")?;
    let mut errors = Vec::new();
    let params = query_params(uri, "admin_target_group_delete", &["contents"], &mut errors);
    let contents = match params.first().map(|(_, v)| v.as_str()) {
        None | Some("false") => false,
        Some("true") => true,
        Some(_) => {
            errors.push(query_error("contents", "must be true or false"));
            false
        }
    };
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    let precondition = precondition(headers, false)?;
    let now = salsa_control::store::now();
    let at = path.clone();
    let held = state
        .db
        .run(move |s| Ok(s.delete_group_if(&at, &precondition, contents, &actor, now)))
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|r| refused(&path, r))?;
    tracing::info!(group = %path, targets = held.targets, groups = held.groups, "admin: folder removed");
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /admin/targets/{name}/group`: `{"group": PATH | null}`, the target put in that folder (made
/// with its parents) or in none. 200, the target. Whoever loses it by its folder's roles has
/// their sessions on it ended at the access sweep's next pass.
pub(crate) async fn target_set(
    state: &AppState,
    raw: &str,
    actor: String,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let name = crate::admin_api::name_or_400(
        raw,
        crate::admin_api::admin_target_name,
        "must match ^[a-z0-9][a-z0-9-]{0,62}$ and not start sbx-, which agents' sandbox targets take",
    )?;
    no_query(uri, "admin_target_group_set")?;
    let doc = json_body_within(headers, body, MAX_BODY).await?;
    let Value::Object(fields) = &doc else {
        return Err(ApiError::fields(vec![body_error(
            "",
            "must be an object: {\"group\"}",
        )]));
    };
    let mut errors = unknown_members(fields, &["group"], "TargetGroupChoice");
    let group = match fields.get("group") {
        Some(Value::Null) => None,
        Some(Value::String(path)) if valid_path(path) => Some(path.clone()),
        Some(_) => {
            errors.push(body_error("/group", format!("{PATH_RULE}, or null")));
            None
        }
        None => {
            errors.push(body_error("/group", "is required"));
            None
        }
    };
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    let now = salsa_control::store::now();
    let (lookup, put) = (name.clone(), group.clone());
    let (written, client) = state
        .db
        .run(move |s| {
            Ok(
                match s.set_target_group(&lookup, put.as_deref(), &actor, now) {
                    Ok(written) => {
                        let client = if written.entry.target.enrolled_client() {
                            s.client_state(&lookup, now)?
                        } else {
                            None
                        };
                        Ok((written, client))
                    }
                    Err(r) => Err(r),
                },
            )
        })
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|r| match r {
            AdminRefusal::NotFound => ApiError::new(Code::NotFound, format!("no target {name}")),
            AdminRefusal::Config => ApiError::new(
                Code::Forbidden,
                format!("{name} comes from --dev's config file: change it there"),
            ),
            AdminRefusal::Store(e) => ApiError::store_failed(e),
            other => ApiError::store_failed(anyhow::anyhow!("{other:?}")),
        })?;
    tracing::info!(target = %name, group = ?group, "admin: target put in a folder");
    Ok((
        StatusCode::OK,
        axum::Json(crate::admin_api::admin_target(
            state,
            &written,
            client.as_ref(),
        )),
    )
        .into_response())
}

#[cfg(test)]
mod tests;
