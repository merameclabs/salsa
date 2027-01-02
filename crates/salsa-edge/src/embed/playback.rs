//! Playback grants: `<salsa-player>` on a host's page reads a
//! recording from Salsa itself, not through the host's backend.
//!
//! - **The grant** (`POST /api/v1/embed/playback`, `embed_playback`): an embedder's backend, a
//!   service principal `[embed] principals` names (`dev` in `--dev`), asks for one for a recording
//!   it may play (`recording::access`, as `recording_get` decides it). It is a bearer secret of 43
//!   base64url characters for that one recording, for [`GRANT_TTL_S`], held by its SHA-256 in
//!   the store's `held` (as launch codes are, sealed): any node of the instance reads it, and a
//!   restart keeps it. The host asks again near its end.
//! - **Its use:** `recording_records`, `recording_checkpoint` and `recording_cast` take
//!   `Authorization: Playback GRANT` for the grant's recording (any other is `forbidden`), as the
//!   grant's principal, whose rights, kill and `[limits]` are checked again at each read; it
//!   reaches no other operation. A grant that is unknown or expired, or whose principal `[embed]`
//!   no longer lists, is `unauthenticated`.
//! - **CORS**, on those three routes alone, for the origins `[embed] origins` lists, exactly: a
//!   preflight (`OPTIONS`) from one is 204 and allows `GET` with `Authorization`; its request
//!   answers with `Access-Control-Allow-Origin` naming it, errors too, so the page reads why. From
//!   such an origin only a grant is taken (never a cookie or DPoP). Any other origin's preflight
//!   or request is 403 with no CORS header, as every cross-origin request to the API is.
//! - **Logs** name the principal and the recording, never the grant.

use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
    ACCESS_CONTROL_EXPOSE_HEADERS, ACCESS_CONTROL_MAX_AGE, ACCESS_CONTROL_REQUEST_METHOD,
    AUTHORIZATION, ORIGIN, VARY,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::oidc::Clock;
use salsa_control::pending::{Pending, TooMany};
use salsa_control::store::rfc3339;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::AppState;
use crate::api::{ApiError, Code, Format, json_object};
use crate::recordings_api::RecordingOp;

/// How long a grant reads its recording, in seconds: a playback's seeks and a terminal's cast
/// within it; a longer one asks again (`@salsa/client`'s `playbackSource` does).
pub const GRANT_TTL_S: i64 = 300;
/// The most grants held at once.
pub const MAX_GRANTS: usize = 65_536;
/// The largest body `embed_playback` reads.
pub const MAX_BODY: usize = 1024;
/// The `Authorization` scheme a grant is sent with.
pub const SCHEME: &str = "Playback";
/// How long a browser may keep a preflight's answer, in seconds.
const PREFLIGHT_MAX_AGE_S: u32 = 600;

/// What a grant reads: one recording, as its principal.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Grant {
    pub(crate) principal: Principal,
    pub(crate) recording: String,
}

/// The grants held: by the SHA-256 of each, for [`GRANT_TTL_S`]. A playback grant's [`Grant`],
/// or what another kind of grant reads (a file grant's, [`super::files::FileGrant`]). Held in the
/// store, so that a grant one node made reads through any.
pub(crate) struct Grants<G = Grant> {
    pending: Pending<G>,
    clock: Arc<dyn Clock>,
}

impl<G: serde::Serialize + serde::de::DeserializeOwned> Grants<G> {
    /// Held in `shared` as `kind`.
    pub(crate) fn on(
        shared: Arc<dyn salsa_control::shared::Shared>,
        kind: &'static str,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            pending: Pending::on(shared, kind, clock.clone(), GRANT_TTL_S, MAX_GRANTS),
            clock,
        }
    }

    /// A grant for `grant`, and when it expires (Unix seconds).
    pub(crate) fn issue(&self, grant: G) -> Result<(Zeroizing<String>, i64), TooMany> {
        let expires_at = self.clock.now() + GRANT_TTL_S;
        Ok((self.pending.insert(grant)?, expires_at))
    }

    /// What `secret` grants, while it is live.
    pub(crate) fn find(&self, secret: &str) -> Option<G> {
        self.pending.get(secret)
    }
}

/// `POST /api/v1/embed/playback` `{recording}`: a grant to read it, `{grant, recording, url,
/// expires_at}`, where `url` is the recording's under the API (its `/records`, `/checkpoint` and
/// `/cast`).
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
    let recording = match (fields.len(), fields.get("recording")) {
        (1, Some(Value::String(id))) if (1..=128).contains(&id.len()) => id.clone(),
        _ => {
            return Err(ApiError::invalid(
                "the body must be exactly {\"recording\": ID}, an id of 1–128 bytes",
            ));
        }
    };
    // The principal may play it now: refused as `recording_get` refuses it. Another node's
    // recording is decided by its row in the index, and read through the node that has it.
    crate::recording::may_play(state, p, &recording).await?;
    let (grant, expires_at) = state
        .grants
        .issue(Grant {
            principal: p.clone(),
            recording: recording.clone(),
        })
        .map_err(|TooMany| {
            ApiError::new(
                Code::RateLimited,
                "too many playback grants are live: ask again in a minute",
            )
        })?;
    tracing::info!(principal = p.id(), %recording, "playback grant minted");
    let authority = crate::mcp::apps::authority(state, headers);
    Ok(Json(json!({
        "grant": *grant,
        "recording": recording,
        "url": format!("{}://{authority}/api/v1/recordings/{recording}", state.http_scheme()),
        "expires_at": rfc3339(expires_at),
    }))
    .into_response())
}

/// The grant an `Authorization: Playback GRANT` header sends, if it is one.
pub(crate) fn sent(headers: &HeaderMap) -> Option<&str> {
    sent_as(headers, SCHEME)
}

/// The secret an `Authorization: SCHEME SECRET` header sends, if it is the one header and names
/// `scheme`.
pub(crate) fn sent_as<'h>(headers: &'h HeaderMap, scheme: &str) -> Option<&'h str> {
    let mut values = headers.get_all(AUTHORIZATION).iter();
    let value = values.next()?.to_str().ok()?;
    if values.next().is_some() {
        return None;
    }
    let (sent, secret) = value.split_once(' ')?;
    sent.eq_ignore_ascii_case(scheme).then(|| secret.trim())
}

/// The recording a grant may read by `op`: `recording_records`', `recording_checkpoint`'s and
/// `recording_cast`'s.
pub(crate) fn readable(op: &RecordingOp) -> Option<&str> {
    match op {
        RecordingOp::Records(id) | RecordingOp::Checkpoint(id) | RecordingOp::Cast(id) => Some(id),
        _ => None,
    }
}

/// The principal grant `secret` reads recording `id` as; else the refusal.
pub(crate) async fn authenticate(
    state: &AppState,
    secret: &str,
    id: &str,
) -> Result<Principal, ApiError> {
    let unknown = || {
        ApiError::new(
            Code::Unauthenticated,
            "the playback grant is unknown or expired: the embedder's backend asks for another",
        )
    };
    let grant = state.grants.find(secret).ok_or_else(unknown)?;
    // Its principal is still an embedder: removed, or no longer listed, its grants read nothing.
    if !super::enabled(state, &grant.principal).await? {
        return Err(unknown());
    }
    if grant.recording != id {
        tracing::warn!(
            principal = grant.principal.id(),
            granted = %grant.recording,
            recording = %id,
            "playback grant refused for another recording"
        );
        return Err(ApiError::new(
            Code::Forbidden,
            "this playback grant is for another recording",
        ));
    }
    Ok(grant.principal)
}

/// What a grant may send to `path` (under `/api/v1`): the methods and the request headers a
/// preflight allows. A playback grant `GET`s a recording's records, checkpoint or cast with
/// `Authorization`;
/// a file grant (embed-terminal-files, [`super::files`]) uses a live session's file, folders and
/// transfers. `None` for any other route.
fn grant_route(path: &str) -> Option<(&'static str, &'static str)> {
    let readable = path
        .strip_prefix("/api/v1/recordings")
        .and_then(|rest| RecordingOp::find(&Method::GET, rest))
        .as_ref()
        .and_then(readable)
        .is_some();
    if readable {
        return Some(("GET", "authorization"));
    }
    super::files::file_route(path)
        .map(|methods| (methods, "authorization, content-type, range, if-range"))
}

/// The request's `Origin`, when it is one `[embed] origins` lists, exactly, and the request is to
/// one of the routes a grant reaches (`path` under `/api/v1`) by one of the methods it may use
/// there: the value its answer's `Access-Control-Allow-Origin` names.
pub(crate) fn cors_origin(
    state: &AppState,
    method: &Method,
    path: &str,
    headers: &HeaderMap,
) -> Option<HeaderValue> {
    let (methods, _) = grant_route(path)?;
    if !methods.split(", ").any(|m| m == method.as_str()) {
        return None;
    }
    listed_origin(state, headers)
}

/// The request's `Origin`, when `[embed] origins` lists it, exactly.
fn listed_origin(state: &AppState, headers: &HeaderMap) -> Option<HeaderValue> {
    let origin = headers.get(ORIGIN)?;
    let embed = state.config.targets.embed.as_ref()?;
    let text = origin.to_str().ok()?;
    embed
        .origins
        .iter()
        .any(|o| o == text)
        .then(|| origin.clone())
}

/// A preflight (an `OPTIONS` request with `Origin` and `Access-Control-Request-Method`) of one of
/// the routes a grant reaches: its answer, 204 for an origin `[embed]` lists (with what it may
/// send), else 403 with no CORS header. `None` for any other path.
pub(crate) fn preflight(state: &AppState, uri: &Uri, headers: &HeaderMap) -> Option<Response> {
    // A preflight names its origin and the method it asks for; any other `OPTIONS` isn't one.
    if !headers.contains_key(ORIGIN) || !headers.contains_key(ACCESS_CONTROL_REQUEST_METHOD) {
        return None;
    }
    let (methods, allowed) = grant_route(uri.path())?;
    let Some(origin) = listed_origin(state, headers) else {
        return Some(
            ApiError::new(
                Code::Forbidden,
                "cross-origin requests to the API are refused: only an origin [embed] lists reads \
                 a recording, or moves a session's file, with a grant",
            )
            .response_as(Format::Problem),
        );
    };
    let mut response = StatusCode::NO_CONTENT.into_response();
    let h = response.headers_mut();
    h.insert(ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    h.insert(
        ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static(methods),
    );
    h.insert(
        ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(allowed),
    );
    h.insert(
        ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from(PREFLIGHT_MAX_AGE_S),
    );
    h.insert(VARY, HeaderValue::from_static("Origin"));
    Some(response)
}

/// `response`, with `Access-Control-Allow-Origin` naming `origin` when there is one.
pub(crate) fn allow(mut response: Response, origin: Option<HeaderValue>) -> Response {
    if let Some(origin) = origin {
        let h = response.headers_mut();
        h.insert(ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        // What a download's reader goes by, and isn't a page's to read otherwise.
        h.insert(
            ACCESS_CONTROL_EXPOSE_HEADERS,
            HeaderValue::from_static("content-disposition, content-range, etag"),
        );
        // A carried answer has it already: the node that served it allowed the origin too.
        if !h.get_all(VARY).iter().any(|v| v == "Origin") {
            h.append(VARY, HeaderValue::from_static("Origin"));
        }
    }
    response
}
