//! The ticket hand-off: the contract's `launch_create` (`POST
//! /api/v1/launches`, in `app_api`) answers a one-time code for an attachment the principal may
//! make, and `POST /api/ticket` redeems the code, with the client's public key, for a ticket bound
//! to that key.
//!
//! - **Bodies** are JSON whatever the `Content-Type`, at most [`MAX_BODY`] bytes.
//! - **A redeem** takes its code out as soon as its body parses, before anything else is
//!   checked, and reads no cookie: the code is the credential.
//! - **In `--dev`,** both refuse a foreign `Origin`, as `/swp` does (the launch in `api::handle`).
//! - **Logs** name the principal, the attachment, the `jti` and the key's thumbprint: never a
//!   code or a ticket.

use axum::body::Body;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::store::rfc3339;
use salsa_control::ticket::{Attachment, Jwk, Launch, name_in};
use serde_json::{Map, Value, json};

use crate::api::{ApiError, Code, json_object};
use crate::{AppState, auth};

#[cfg(test)]
mod tests;

/// The largest body either route reads.
pub const MAX_BODY: usize = 4096;

/// A launch body's attachment: exactly one of its three forms, each value 1–128 bytes. A join's
/// `unlisted` (invisible monitoring) isn't part of it: [`may_watch_unlisted`] decides it. Nor is
/// the page's `jwk`, which says who redeems the launch: a body with either names the same session,
/// and the relay reads it here to find that session's node.
pub(crate) fn attachment(fields: &Map<String, Value>) -> Option<Attachment> {
    let name = |member: &str| name_in(fields, member);
    let beside = ["unlisted", "jwk"];
    match fields
        .keys()
        .filter(|k| !beside.contains(&k.as_str()))
        .count()
    {
        1 if fields.contains_key("target") => Some(Attachment::Open {
            target: name("target")?,
        }),
        1 if fields.contains_key("join") => Some(Attachment::Join {
            session: name("join")?,
        }),
        2 => Some(Attachment::Resume {
            session: name("resume")?,
            viewer: name("viewer")?,
        }),
        _ => None,
    }
}

/// Whether `principal` may make `attachment` by a launch (`launch_create`
/// too): what it may not use is 404 `not_found`, as if it didn't exist, and a view is never
/// launched.
pub(crate) async fn may_attach(
    state: &AppState,
    principal: &Principal,
    attachment: &Attachment,
) -> Result<(), ApiError> {
    match attachment {
        Attachment::Open { target } => {
            let (who, name) = (principal.clone(), target.clone());
            match state.db.run(move |s| s.usable_target(&who, &name)).await {
                // A Guacamole JSON sign-in's singleUse connection opens once.
                Ok(Some(_)) if salsa_control::guacamole::json::is_sign_in(principal.id()) => {
                    crate::guacamole_json::opens(state, target).await
                }
                Ok(Some(_)) => Ok(()),
                Ok(None) => Err(ApiError::new(Code::NotFound, "no such target")),
                Err(e) => Err(ApiError::store_failed(e)),
            }
        }
        // Only `live_view_ticket` mints a view ticket; a launch body never
        // names one.
        Attachment::View { .. } => Err(ApiError::invalid("a launch can't make a view ticket")),
        // A person's session, or an agent's session or tty job the principal may watch.
        // Live sessions and the audit log: an admin may join another's person session, to watch
        // it; so may a user it was shared with who may use its target.
        Attachment::Join { session } | Attachment::Resume { session, .. } => {
            if crate::live_api::joins(state, principal, session)
                .await
                .is_none()
                && crate::watch::find(state, principal, session)
                    .await
                    .is_none()
                && !(matches!(attachment, Attachment::Resume { .. })
                    && crate::swp::lost_to(state, principal, session).await)
            {
                return Err(ApiError::new(Code::NotFound, "no such session"));
            }
            Ok(())
        }
    }
}

/// Invisible monitoring: 403 unless `principal` may watch `attachment` (a join) unlisted, as
/// [`crate::watch::watches_as_admin`] says: the server allows it, and they watch another's
/// session as an admin.
pub(crate) async fn may_watch_unlisted(
    state: &AppState,
    principal: &Principal,
    attachment: &Attachment,
) -> Result<(), ApiError> {
    if !state.config.targets.unlisted_watch {
        return Err(ApiError::new(
            Code::Forbidden,
            "this server doesn't allow an unlisted watch: [admin] unlisted_watch is off",
        ));
    }
    let Attachment::Join { session } = attachment else {
        return Err(ApiError::invalid("only a join is unlisted"));
    };
    if !crate::watch::watches_as_admin(state, principal, session).await {
        return Err(ApiError::new(
            Code::Forbidden,
            "only an admin watches unlisted, and only another's session",
        ));
    }
    Ok(())
}

/// The launch's log line: the principal and the attachment, never the code.
pub(crate) fn logged(principal: &Principal, attachment: &Attachment) {
    match attachment {
        Attachment::Open { target } => {
            tracing::info!(principal = principal.id(), act = "open", %target, "launch");
        }
        Attachment::Join { session } => {
            tracing::info!(principal = principal.id(), act = "join", %session, "launch");
        }
        Attachment::Resume { session, viewer } => {
            tracing::info!(principal = principal.id(), act = "resume", %session, %viewer, "launch");
        }
        Attachment::View { .. } => {}
    }
}

/// Mints the ticket a redeemed launch names, bound to `jwk`, and logs it (the principal, the
/// act, the `jti` and the key's thumbprint): `{"ticket","edge","expires_at"}`, with
/// `"webtransport"` where the edge serves it, else none (`/api/ticket`) or null (`null_wt`).
pub(crate) fn mint(state: &AppState, launch: &Launch, jwk: &Jwk, null_wt: bool) -> Value {
    let minted = state.tickets.mint_launched(launch, jwk);
    tracing::info!(
        principal = launch.principal.id(),
        act = launch.attachment.act(),
        jti = %minted.jti,
        jkt = %minted.jkt,
        "ticket issued"
    );
    let mut answer = json!({
        "ticket": *minted.ticket,
        "edge": state.tickets.edge(),
        "expires_at": rfc3339(minted.expires_at),
    });
    // The certificate QUIC serves now, for the client to pin.
    match &state.webtransport {
        Some(certificates) => {
            answer["webtransport"] = json!({"certificate_hashes": [certificates.sha256()]});
        }
        None if null_wt => answer["webtransport"] = Value::Null,
        None => {}
    }
    answer
}

/// Where a ticket's connection goes, set in `answer` (`url`, `webtransport` and `fallback_url`)
/// for `attachment`; `url` is the instance's `wss://AUTHORITY/swp`, which the answer names unless
/// the connection goes elsewhere, with a null `fallback_url` (`None` for `/api/ticket`'s answer,
/// which names neither).
///
/// - **Direct:** a join, resume or view of a session on a node with its own URL (`[node]
///   url`: this node's, or another's in the store) goes straight there: `url` is that node's, its
///   `webtransport` the certificate that node's QUIC serves (null when it serves none), and
///   `fallback_url` the instance's, for a page that can't reach the node's, which the relay
///   carries.
/// - **Relayed:** otherwise, a ticket to a session another node holds is offered no
///   WebTransport, whose certificate is this node's and whose connection the relay doesn't carry:
///   the page connects over WSS, which it does (`null_wt`: `"webtransport": null`, else none). An
///   agent's session by its handle too, or one of its jobs (`HANDLE/JOB`): a person's watch of a
///   run's desktop from another node. And an open of a desktop this node has no
///   room for, which a node with room opens.
pub(crate) async fn route(
    state: &AppState,
    attachment: &Attachment,
    answer: &mut Value,
    null_wt: bool,
    url: Option<String>,
) {
    let elsewhere = match attachment {
        Attachment::Join { session }
        | Attachment::Resume { session, .. }
        | Attachment::View { session } => {
            let node = crate::relay::session_or_agent_elsewhere(state, session).await;
            if let Some(direct) = direct(state, node.as_deref()).await
                && let Some(fallback) = &url
            {
                answer["url"] =
                    Value::String(format!("{}/swp", direct.url.replacen("https", "wss", 1)));
                answer["fallback_url"] = Value::String(fallback.clone());
                answer["webtransport"] = match direct.webtransport {
                    Some(hash) => json!({"certificate_hashes": [hash]}),
                    None => Value::Null,
                };
                return;
            }
            node.is_some()
        }
        Attachment::Open { target } => crate::placement::carry_open(state, target).await.is_some(),
    };
    if let Some(url) = url {
        answer["url"] = Value::String(url);
        answer["fallback_url"] = Value::Null;
    }
    if !elsewhere || state.webtransport.is_none() {
        return;
    }
    if let Some(answer) = answer.as_object_mut() {
        if null_wt {
            answer.insert("webtransport".into(), Value::Null);
        } else {
            answer.remove("webtransport");
        }
    }
}

/// The own URL of the node that holds a session: `node`'s from the store, or with
/// `None` (the session is this node's) this node's own, with the certificate its QUIC serves now.
/// `None` when that node has none.
async fn direct(state: &AppState, node: Option<&str>) -> Option<salsa_control::nodes::NodeUrl> {
    let Some(node) = node else {
        return Some(salsa_control::nodes::NodeUrl {
            url: state.config.targets.node.url.clone()?,
            webtransport: state.webtransport.as_ref().map(|c| c.sha256()),
        });
    };
    let node = node.to_owned();
    match state.db.run(move |s| s.node_url(&node)).await {
        Ok(url) => url,
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "reading a node's own URL: the ticket names the instance's");
            None
        }
    }
}

/// `POST /api/ticket`: `{"code","jwk"}` → `{"ticket","edge","expires_at"}`, and where the edge
/// serves WebTransport, `"webtransport": {"certificate_hashes": [HEX]}`.
pub(crate) async fn ticket(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if state.login.is_none() && !crate::http::same_origin(&state, &headers) {
        return auth::forbidden();
    }
    let fields = match json_object(&headers, body, MAX_BODY).await {
        Ok(fields) => fields,
        Err(e) => return e.into_response(),
    };
    let (Some(Value::String(code)), Some(jwk @ Value::Object(_)), 2) =
        (fields.get("code"), fields.get("jwk"), fields.len())
    else {
        return ApiError::invalid("the body must be exactly {\"code\": STRING, \"jwk\": OBJECT}")
            .into_response();
    };
    // The code is spent first, whatever follows.
    let Some(launch) = state.launches.redeem(code) else {
        return ApiError::new(Code::Unauthenticated, "no such launch").into_response();
    };
    let Some(jwk) = Jwk::from_value(jwk) else {
        return ApiError::invalid(
            "jwk must be a P-256 public key (kty EC, crv P-256, x and y of 32 bytes)",
        )
        .into_response();
    };
    // The URL isn't here: a client derives it from where it reached this.
    let mut answer = mint(&state, &launch, &jwk, false);
    route(&state, &launch.attachment, &mut answer, false, None).await;
    axum::Json(answer).into_response()
}
