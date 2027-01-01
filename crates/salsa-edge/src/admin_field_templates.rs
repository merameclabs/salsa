//! The admin API's field templates:
//! `admin_field_template_list`, `admin_field_template_put` and `admin_field_template_delete`,
//! after [`crate::admin_api::serve`]'s admin check.
//!
//! - **A template is made from a confirmation:** the body names an approval of a `type_secret` on
//!   the target that a person confirmed (`{"approval": "ap-…"}`), and the template is its field,
//!   its screen's size and its bound tiles ([`crate::field_templates`]). Only the server reads the
//!   approval, sealed in the store: no hash is sent or answered.
//! - **A risky change:** a put or a delete lets an agent type a secret without a person, or stops
//!   it, so it steps up as a secret's write does, and is audited (`field_template.set`,
//!   `field_template.removed`, the target the subject).

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::audit::Event;
use salsa_control::field_templates::MAX_TEMPLATES;
use salsa_ipc::control::valid_secret_name;
use serde_json::{Value, json};

use crate::AppState;
use crate::admin_api::{
    admin_target_name, json_body, name_or_404, precondition, segment_or_400, tagged,
};
use crate::api::{ApiError, Code};
use crate::app_api::{body_error, no_query};
use crate::field_templates::{self, FieldTemplate, NotPut};

/// A template's name: as a secret's.
const NAME_RULE: &str = "must match ^[a-z0-9][a-z0-9._-]{0,62}$";

/// 404 unless the target `name` is in the store.
async fn target_exists(state: &AppState, name: &str) -> Result<(), ApiError> {
    let lookup = name.to_owned();
    let found = state
        .db
        .run(move |s| s.target(&lookup).map(|t| t.is_some()))
        .await
        .map_err(ApiError::store_failed)?;
    if found {
        Ok(())
    } else {
        Err(ApiError::new(Code::NotFound, format!("no target {name}")))
    }
}

/// Appends a template's audit entry as `actor`, the target its subject.
async fn audit(
    state: &AppState,
    actor: String,
    target: String,
    event: Event,
) -> Result<(), ApiError> {
    let now = salsa_control::store::now();
    state
        .db
        .run(move |s| s.audit_append(&actor, &target, &event, now).map(|_| ()))
        .await
        .map_err(ApiError::store_failed)
}

/// `GET /admin/targets/{name}/templates`: the target's templates, by name (at most
/// [`MAX_TEMPLATES`], so never paged).
pub(crate) async fn list(state: &AppState, raw: &str, uri: &Uri) -> Result<Response, ApiError> {
    let target = name_or_404(raw, admin_target_name, "target")?;
    no_query(uri, "admin_field_template_list")?;
    target_exists(state, &target).await?;
    let items: Vec<Value> = field_templates::of_target(state, &target)
        .await
        .iter()
        .map(FieldTemplate::json)
        .collect();
    Ok(axum::Json(json!({"items": items})).into_response())
}

/// `FieldTemplateWrite`, checked: the approval's id.
fn template_write(doc: Value) -> Result<String, ApiError> {
    let fail = |pointer: &str, detail: String| ApiError::fields(vec![body_error(pointer, detail)]);
    let Value::Object(fields) = doc else {
        return Err(fail(
            "",
            "the body must be a JSON object (FieldTemplateWrite)".into(),
        ));
    };
    if let Some(extra) = fields.keys().find(|k| k.as_str() != "approval") {
        return Err(fail(
            &format!("/{extra}"),
            format!("/{extra} isn't a member of FieldTemplateWrite"),
        ));
    }
    match fields.get("approval") {
        Some(Value::String(id)) if crate::mcp::tools::valid_approval_id(id) => Ok(id.clone()),
        Some(_) => Err(fail(
            "/approval",
            "/approval must be an approval's id, ap- and 24 lowercase hex digits".into(),
        )),
        None => Err(fail(
            "/approval",
            "/approval is required: the confirmed type_secret whose field the template is".into(),
        )),
    }
}

/// [`NotPut`] as problem details.
fn refused(target: &str, name: &str, why: NotPut) -> ApiError {
    match why {
        NotPut::Full => ApiError::new(
            Code::InvalidRequest,
            format!("{target} has {MAX_TEMPLATES} field templates: remove one first"),
        ),
        NotPut::Exists => ApiError::new(
            Code::Exists,
            format!(
                "a field template named {name} exists on {target}: send If-Match with its ETag to \
                 replace it"
            ),
        ),
        NotPut::NotFound => ApiError::new(
            Code::NotFound,
            format!("no field template {name} on {target}"),
        ),
        NotPut::Stale => ApiError::new(
            Code::Stale,
            format!("{name} changed since its ETag was read: read it again"),
        ),
        NotPut::Store(e) => ApiError::store_failed(e),
    }
}

/// `PUT /admin/targets/{name}/templates/{template}`: registers (201) or replaces (200) the
/// template, by its precondition, made from the confirmed `type_secret` approval the body names.
pub(crate) async fn put(
    state: &AppState,
    raw: &str,
    raw_template: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
    actor: String,
) -> Result<Response, ApiError> {
    let target = name_or_404(raw, admin_target_name, "target")?;
    let name = segment_or_400(raw_template, "template", valid_secret_name, NAME_RULE)?;
    no_query(uri, "admin_field_template_put")?;
    let approval = template_write(json_body(headers, body).await?)?;
    let precondition = precondition(headers, true)?;
    target_exists(state, &target).await?;
    let now = salsa_control::store::now();
    let template = state
        .approvals
        .get(&approval)
        .ok_or_else(|| {
            ApiError::fields(vec![body_error(
                "/approval",
                format!("/approval names no approval the server keeps: {approval}"),
            )])
        })
        .and_then(|a| {
            FieldTemplate::of_approval(&name, &target, &a, now).map_err(|why| {
                ApiError::fields(vec![body_error("/approval", format!("/approval {why}"))])
            })
        })?;
    let (template, replaced) = field_templates::put(state, &target, template, precondition)
        .await
        .map_err(|why| refused(&target, &name, why))?;
    let event = Event::FieldTemplateSet {
        name: name.clone(),
        approval,
        replaced,
    };
    audit(state, actor, target.clone(), event).await?;
    tracing::info!(target = %target, template = %name, replaced, "admin: field template written");
    let status = if replaced {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok(tagged(status, template.json()))
}

/// `DELETE /admin/targets/{name}/templates/{template}`: 204, by its precondition.
pub(crate) async fn delete(
    state: &AppState,
    raw: &str,
    raw_template: &str,
    uri: &Uri,
    headers: &HeaderMap,
    actor: String,
) -> Result<Response, ApiError> {
    let target = name_or_404(raw, admin_target_name, "target")?;
    let name = name_or_404(raw_template, valid_secret_name, "field template")?;
    no_query(uri, "admin_field_template_delete")?;
    let precondition = precondition(headers, false)?;
    let removed = field_templates::remove(state, &target, &name, precondition)
        .await
        .map_err(|why| refused(&target, &name, why))?;
    if !removed {
        return Err(refused(&target, &name, NotPut::NotFound));
    }
    audit(
        state,
        actor,
        target.clone(),
        Event::FieldTemplateRemoved { name: name.clone() },
    )
    .await?;
    tracing::info!(target = %target, template = %name, "admin: field template removed");
    Ok(StatusCode::NO_CONTENT.into_response())
}
