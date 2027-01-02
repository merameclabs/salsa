//! File grants: `<salsa-terminal>` or `<salsa-desktop>` on a host's page moves files to and from its
//! embed session's target with Salsa's own file operations, not through the host's backend. A
//! playback grant's twin ([`super::playback`]).
//!
//! - **The grant** (`POST /api/v1/embed/files` `{session, user}`, `embed_files`): an embedder's
//!   backend, a service principal `[embed] principals` names (`dev` in `--dev`), asks for one for
//!   an open session it opened by an embed ticket for that user. Anything else (another
//!   principal's session, another user's, an ended one) is `not_found`, as tickets'
//!   refusals are. It is a bearer secret of 43 base64url characters for that one session, for
//!   [`super::playback::GRANT_TTL_S`], held by its SHA-256 in the store's `held`, as playback
//!   grants are: any node reads it, and a restart keeps it. The host asks again near its end.
//! - **Its use:** `session_file_download`, `session_file_upload` and the operations of
//!   [`crate::files::api`] take `Authorization: Files GRANT` for the grant's session (any other is `forbidden`), as the grant's principal: the
//!   transfer is checked as the app's are (`crate::files`: the target's `files` setting, the
//!   limits), kill and `[limits]` again at each call, and audited as `file.transferred` by the
//!   principal with the embed session's user. It reaches no other operation. A download it starts has
//!   an address with a key of its own, which the browser opens with no header.
//! - **CORS** on those routes for the origins `[embed] origins` lists, as a playback grant's
//!   routes have it (`GET` and `POST`, with `Authorization` and `Content-Type`).
//! - **Logs** name the principal and the session, never the grant or the user.

use axum::Json;
use axum::body::Body;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::pending::TooMany;
use salsa_control::store::rfc3339;
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, Code, json_object};

/// The largest body `embed_files` reads.
pub const MAX_BODY: usize = 1024;
/// The `Authorization` scheme a file grant is sent with.
pub const SCHEME: &str = "Files";

/// What a file grant moves: one embed session's files, as its principal, for its user.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FileGrant {
    pub(crate) principal: Principal,
    pub(crate) session: String,
}

/// The methods a file grant may use on `path`, when that is a live session's file
/// (`session_file_download`, `session_file_upload`), or one of its files' and transfers' routes
/// ([`crate::files::api::FilesOp`]).
pub(crate) fn file_route(path: &str) -> Option<&'static str> {
    let (id, rest) = path
        .strip_prefix("/api/v1/live-sessions/")?
        .split_once('/')?;
    if id.is_empty() {
        return None;
    }
    if rest == "file" {
        return Some("GET, POST");
    }
    crate::files::api::methods(rest)
}

/// `POST /api/v1/embed/files` `{session, user}`: a grant to move that session's files, `{grant,
/// session, url, expires_at}`, where `url` is the session's file under the API.
pub(crate) async fn mint(
    state: &AppState,
    p: &Principal,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    if !super::enabled(state, p).await? {
        return Err(ApiError::new(
            Code::NotFound,
            "embedding isn't enabled for this principal",
        ));
    }
    let fields = json_object(headers, body, MAX_BODY).await?;
    let (session, user) = match (fields.len(), fields.get("session"), fields.get("user")) {
        (2, Some(Value::String(session)), Some(Value::String(user)))
            if (1..=128).contains(&session.len()) && (1..=128).contains(&user.len()) =>
        {
            (session.clone(), user.clone())
        }
        _ => {
            return Err(ApiError::invalid(
                "the body must be exactly {\"session\": ID, \"user\": USER}, each of 1–128 bytes",
            ));
        }
    };
    // The principal's own open embed session, for this user: anything else is as if it weren't
    // there.
    let moves = crate::hub::lookup_owned(&state.sessions, &session, p).is_some_and(|hub| {
        !hub.is_closed() && hub.files.is_some() && hub.embed_user() == Some(user.as_str())
    });
    if !moves {
        return Err(ApiError::new(
            Code::NotFound,
            "no open embed session of this principal's for that user has that id",
        ));
    }
    let (grant, expires_at) = state
        .file_grants
        .issue(FileGrant {
            principal: p.clone(),
            session: session.clone(),
        })
        .map_err(|TooMany| {
            ApiError::new(
                Code::RateLimited,
                "too many file grants are live: ask again in a minute",
            )
        })?;
    tracing::info!(principal = p.id(), %session, "file grant minted");
    let authority = crate::mcp::apps::authority(state, headers);
    Ok(Json(json!({
        "grant": *grant,
        "session": session,
        "url": format!("{}://{authority}/api/v1/live-sessions/{session}/file", state.http_scheme()),
        "expires_at": rfc3339(expires_at),
    }))
    .into_response())
}

/// The grant an `Authorization: Files GRANT` header sends, if it is one.
pub(crate) fn sent(headers: &HeaderMap) -> Option<&str> {
    super::playback::sent_as(headers, SCHEME)
}

/// The principal grant `secret` moves session `session`'s files as; else the refusal.
pub(crate) async fn authenticate(
    state: &AppState,
    secret: &str,
    session: &str,
) -> Result<Principal, ApiError> {
    let unknown = || {
        ApiError::new(
            Code::Unauthenticated,
            "the file grant is unknown or expired: the embedder's backend asks for another",
        )
    };
    let grant = state.file_grants.find(secret).ok_or_else(unknown)?;
    // Its principal is still an embedder: removed, or no longer listed, its grants move nothing.
    if !super::enabled(state, &grant.principal).await? {
        return Err(unknown());
    }
    if grant.session != session {
        tracing::warn!(
            principal = grant.principal.id(),
            granted = %grant.session,
            %session,
            "file grant refused for another session"
        );
        return Err(ApiError::new(
            Code::Forbidden,
            "this file grant is for another session",
        ));
    }
    Ok(grant.principal)
}
