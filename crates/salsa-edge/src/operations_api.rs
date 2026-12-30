//! An admin's operations page: `admin_operations_get`, `GET /api/v1/admin/operations`, after the
//! admin check (an admin or a sysadmin). What needs an admin, from the node that answered:
//!
//! - **`confirmations`:** the approvers with agents' calls held for them now, each one's count and
//!   oldest, from the store, so every node answers alike.
//! - **`certificate`:** the HTTPS certificate this node serves ([`crate::tls::Served`]), self-signed
//!   or `[tls]`'s, with `due` when it needs the admin: a self-signed one in its last 30 days (the
//!   server renews it), a `[tls]` one in its last 14 (the operator replaces it). With `--acme`, the
//!   ACME server's ([`crate::acme::Acme::serving`]), due when its renewal is an hour late, or the
//!   self-signed one served until the first comes, due. `null` on plain HTTP.
//! - **`outage`:** this node's outage model ([`crate::node`]): fenced or not, how old its last good
//!   reading of the kill log is, and `[outage]`'s settings. `null` before the edge starts it.
//! - **`disk`:** the room left on the disk that holds this node's state directory, its recordings
//!   above all, when it is full at its pace, and whether that needs an admin ([`crate::disk`]). `null` when the system doesn't say.

use axum::http::Uri;
use axum::response::{IntoResponse, Response};
use salsa_control::store::{now, now_ms, rfc3339};
use serde_json::{Value, json};

use crate::AppState;
use crate::api::ApiError;
use crate::app_api::no_query;

/// `AdminOperations`.
pub(crate) async fn get(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    no_query(uri, "admin_operations_get")?;
    let at = i64::try_from(now_ms()).unwrap_or(i64::MAX);
    let waiting = state
        .db
        .run(move |s| s.approvals_waiting(at))
        .await
        .map_err(ApiError::store_failed)?;
    let names =
        crate::recording::names(state, waiting.iter().map(|(id, ..)| id.clone()).collect()).await?;
    let confirmations: Vec<Value> = waiting
        .into_iter()
        .map(|(approver, pending, oldest_ms)| {
            // Those held for an approver (approver role) are any approver's: `approvers:`.
            let name = if approver == salsa_control::approvals::FOR_APPROVERS {
                "any approver"
            } else {
                names.get(&approver).unwrap_or(&approver)
            };
            json!({
                "approver": approver,
                "name": name,
                "pending": pending,
                "oldest_at": rfc3339(oldest_ms / 1000),
            })
        })
        .collect();
    let now = now();
    let certificate = match (state.acme.get(), state.serving_cert.get()) {
        (Some(acme), _) => Some(acme.serving(now)),
        (None, Some(served)) => {
            let info = served.info();
            let due = crate::tls::due(served.kind(), &info, now);
            Some((served.kind().as_str(), info, due))
        }
        (None, None) => None,
    };
    let certificate = certificate.map(|(kind, info, due)| {
        json!({
            "kind": kind,
            "sha256": info.sha256,
            "not_before": rfc3339(info.not_before),
            "not_after": rfc3339(info.not_after),
            "days_left": crate::tls::days_left(&info, now),
            "due": due,
        })
    });
    let answer = json!({
        "node": state.db.node(),
        "confirmations": confirmations,
        "certificate": certificate,
        "outage": state.node.json(),
        "disk": crate::disk::Room::of(&state.config.state_dir)
            .map(|room| room.json(state.disk.hours())),
    });
    Ok(axum::Json(answer).into_response())
}
