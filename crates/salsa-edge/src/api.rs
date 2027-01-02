//! The agent API under `/api/v1`, for service principals in both
//! modes.
//!
//! - **Checks, in order:** a foreign `Origin` is 403 `forbidden`; then a DPoP-bound access token
//!   and a fresh proof ([`crate::oauth::authenticate`]), else 401 `unauthenticated` with
//!   `WWW-Authenticate`; then routing, as the token's principal. A body over [`MAX_BODY`] is 413,
//!   or over [`MAX_FS_WRITE_BODY`] for `fs_write`.
//! - **Sessions belong to their principal**: it sees only its own, another
//!   principal's handle is as if it didn't exist, and it opens only targets its roles allow.
//! - **Routes:** `GET` and `POST /sessions`, `DELETE /sessions/{handle}`,
//!   `POST /sessions/{handle}/jobs` (`shell_run`), `POST /sessions/{handle}/jobs/{job}`
//!   (`shell_write`), `POST /sessions/{handle}/fs/read` and `…/fs/write`,
//!   `…/observe` and `…/act`, `…/wait` (`wait_event`'s lease form),
//!   `…/request-human` (`request_human`) and `…/annotate`; `POST /targets` and
//!   `DELETE /targets/{name}` (agents' sandbox targets); `POST /embed/tickets`, `/embed/playback`
//!   and `/embed/files` and `GET /embed/events` ([`crate::embed`]); and `GET /openapi.json`, the
//!   API's OpenAPI document ([`OPENAPI`]).
//! - **Errors:** every non-2xx response of these operations, and an unknown path's, is
//!   `{"error":{"code","message","retryable"}}`. The operations under the conventions
//!   (`me`, `target_list`, `launch_create`, the admin's, the recordings' and the rest:
//!   [`crate::app_api::Op`]) are [`crate::app_api`]'s, found first, and answer problem details.
//! - Each request is validated completely before anything happens. The adapter does the jobs and
//!   the file requests.
//! - **Logs** never hold a token or a proof, `env` values, `chars`, secrets, file content or edit
//!   strings.

use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::header::CONTENT_LENGTH;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use salsa_ipc::{
    FileContent, FileWritten, FsChange, FsEncoding, FsRead, FsRequest, FsResult, FsWrite, IfMatch,
    JobRequest, JobResult, JobSignal, JobStatus, JobView, RunJob, SudoJob, TtySize, WriteJob, hex,
    valid_env_name, valid_job_id,
};
use serde::Deserialize;
use serde_json::{Value, json};

use salsa_control::Principal;
use salsa_control::policy::Action;

use crate::AppState;
use crate::agent::{Agent, Sent};
use crate::calls::{Call, For, Head, tee};
use crate::config::MAX_PATH;
use crate::policy::Asked;

/// The largest request body, except `fs_write`'s.
pub const MAX_BODY: usize = 256 * 1024;
/// The largest `fs_write` body.
pub const MAX_FS_WRITE_BODY: usize = 5 * 1024 * 1024;

/// The API's OpenAPI 3.1 document, served as it is.
pub const OPENAPI: &str = include_str!("../../../api/openapi.json");

/// An error code of the API, with its HTTP status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Code {
    Unauthenticated,
    Forbidden,
    InvalidRequest,
    /// `invalid_request`, for a body over [`MAX_BODY`].
    TooLarge,
    NotFound,
    SessionExpired,
    PreconditionFailed,
    OutOfBounds,
    TargetUnavailable,
    HostKeyMismatch,
    AuthFailed,
    Internal,
    /// The target's account may not read or write the path.
    PermissionDenied,
    /// The dialer's destination policy refused the target's address.
    TargetDenied,
    /// A recording fails verification.
    RecordingInvalid,
    /// `recording: fail_closed` holds the session's actions while its recording is behind.
    /// Retryable.
    RecordingBehind,
    /// The history view can't show these lines: the recording is an agent's, the session has
    /// ended, or the recording lost records.
    HistoryUnavailable,
    /// The consent API: the app's `client_id` can't be used.
    InvalidClient,
    /// The consent API: the request's `redirect_uri` isn't one the app registered.
    InvalidRedirectUri,
    /// The agent policy refused the action, or it needs a confirmation no one can give here.
    PolicyDenied,
    /// MCP only: the action waits for the user's confirmation. Retryable.
    ApprovalRequired,
    /// Too many of the agent's actions wait for confirmation (MCP), or the agent is over one of
    /// its `[limits]`. Retryable.
    RateLimited,
    /// A person killed the agent: its calls are refused until the kill is lifted.
    AgentKilled,
    /// A person has taken over the session. Retryable.
    ControlRevoked,
    /// A person has paused the session, or the agent's own request for a person has:
    /// acting calls wait. Retryable.
    Paused,
    /// The policy lets the call go only while a person watches the session in a visible tab, and
    /// no one does (require_observer). Retryable.
    ObserverRequired,
    /// MCP only: the screen changed under an act's target since the lane's last observation;
    /// nothing ran. Retryable.
    StaleObservation,
    /// Problem details only: too many launches are in progress.
    /// Retryable.
    Busy,
    /// Problem details only: an edit without `If-Match` or `If-None-Match: *`.
    PreconditionRequired,
    /// Problem details only: an `If-Match` that isn't the resource's current tag.
    Stale,
    /// Problem details only: `If-None-Match: *` for a name that is taken.
    Exists,
    /// Problem details only: an admin's risky change needs a passkey used within the last
    /// [`crate::step_up::STEP_UP_S`].
    StepUpRequired,
    /// The store is away: its Postgres stopped, or can't be reached; or
    /// it was busy for longer than a call waits for it, as a SQLite file is while a commit
    /// stalls on its disk. The request needed it;
    /// nothing happened. Retryable.
    StoreAway,
}

impl Code {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Unauthenticated => "unauthenticated",
            Self::Forbidden => "forbidden",
            Self::InvalidRequest | Self::TooLarge => "invalid_request",
            Self::NotFound => "not_found",
            Self::SessionExpired => "session_expired",
            Self::PreconditionFailed => "precondition_failed",
            Self::OutOfBounds => "out_of_bounds",
            Self::TargetUnavailable => "target_unavailable",
            Self::HostKeyMismatch => "host_key_mismatch",
            Self::AuthFailed => "auth_failed",
            Self::Internal => "internal",
            Self::PermissionDenied => "permission_denied",
            Self::TargetDenied => "target_denied",
            Self::RecordingInvalid => "recording_invalid",
            Self::RecordingBehind => "recording_behind",
            Self::HistoryUnavailable => "history_unavailable",
            Self::InvalidClient => "invalid_client",
            Self::InvalidRedirectUri => "invalid_redirect_uri",
            Self::PolicyDenied => "policy_denied",
            Self::ApprovalRequired => "approval_required",
            Self::RateLimited => "rate_limited",
            Self::AgentKilled => "agent_killed",
            Self::ControlRevoked => "control_revoked",
            Self::Paused => "paused",
            Self::ObserverRequired => "observer_required",
            Self::StaleObservation => "stale_observation",
            Self::Busy => "busy",
            Self::PreconditionRequired => "precondition_required",
            Self::Stale => "stale",
            Self::Exists => "exists",
            Self::StepUpRequired => "step_up_required",
            Self::StoreAway => "store_away",
        }
    }

    pub(crate) fn status(self) -> StatusCode {
        match self {
            Self::Unauthenticated => StatusCode::UNAUTHORIZED,
            Self::Forbidden
            | Self::PermissionDenied
            | Self::TargetDenied
            | Self::PolicyDenied
            | Self::ApprovalRequired
            | Self::AgentKilled
            | Self::ControlRevoked
            | Self::Paused
            | Self::ObserverRequired
            | Self::StepUpRequired => StatusCode::FORBIDDEN,
            Self::RateLimited => StatusCode::TOO_MANY_REQUESTS,
            Self::InvalidRequest
            | Self::OutOfBounds
            | Self::InvalidClient
            | Self::InvalidRedirectUri => StatusCode::BAD_REQUEST,
            Self::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::SessionExpired => StatusCode::GONE,
            Self::PreconditionFailed
            | Self::RecordingInvalid
            | Self::HistoryUnavailable
            | Self::StaleObservation => StatusCode::CONFLICT,
            Self::TargetUnavailable | Self::RecordingBehind | Self::Busy | Self::StoreAway => {
                StatusCode::SERVICE_UNAVAILABLE
            }
            Self::HostKeyMismatch | Self::AuthFailed => StatusCode::BAD_GATEWAY,
            Self::PreconditionRequired => StatusCode::PRECONDITION_REQUIRED,
            Self::Stale | Self::Exists => StatusCode::PRECONDITION_FAILED,
            Self::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub(crate) fn retryable(self) -> bool {
        matches!(
            self,
            Self::TargetUnavailable
                | Self::RecordingBehind
                | Self::ApprovalRequired
                | Self::RateLimited
                | Self::ControlRevoked
                | Self::Paused
                | Self::ObserverRequired
                | Self::StaleObservation
                | Self::Busy
                | Self::StoreAway
        )
    }
}

/// What a person or an agent is told when the store is away, or busy for longer than a call
/// waits.
pub(crate) const STORE_AWAY: &str =
    "the server's store (its database) can't answer right now: try again in a moment";

/// An API error: its code and a message for people, never empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApiError {
    pub(crate) code: Code,
    pub(crate) message: String,
    /// A limit's `rate_limited`: REST's `Retry-After`, and MCP's
    /// `retry_after` and `limit`.
    pub(crate) limited: Option<Limited>,
    /// What was wrong with which parameter or member, for problem details' `errors`.
    /// The envelope doesn't carry them.
    pub(crate) fields: Vec<FieldError>,
    /// Whether the same request may work later though its code doesn't say so: a video
    /// `recording_video` couldn't make, which the next request tries again.
    pub(crate) again: bool,
}

/// One part of a request that broke its rule: problem details' `FieldError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FieldError {
    /// `query`, `path` or `body`.
    pub(crate) place: &'static str,
    /// The parameter's name, or a JSON Pointer into the body (`""` is the whole body).
    pub(crate) name: String,
    pub(crate) detail: String,
}

/// How an operation writes its errors: the agent API's envelope, or RFC
/// 9457 problem details for the operations under the conventions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Envelope,
    Problem,
}

/// Which of an agent's `[limits]` refused a call, and when to retry, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limited {
    pub(crate) retry_after: u64,
    /// `calls_per_minute`, `sessions`, `jobs` or `speech_per_minute`; the frame budget's
    /// `desktops`; or `approvals`, an agent's pending confirmations.
    pub(crate) limit: &'static str,
}

impl ApiError {
    pub(crate) fn new(code: Code, message: impl Into<String>) -> Self {
        let mut message = message.into();
        if message.is_empty() {
            message = code.as_str().replace('_', " ");
        }
        Self {
            code,
            message,
            limited: None,
            fields: Vec::new(),
            again: false,
        }
    }

    /// Whether the same request may work later: its code's [`Code::retryable`], or [`Self::again`].
    pub(crate) fn retryable(&self) -> bool {
        self.again || self.code.retryable()
    }

    /// An `invalid_request` naming what broke its rule.
    pub(crate) fn fields(fields: Vec<FieldError>) -> Self {
        let message = fields
            .iter()
            .map(|f| match f.name.as_str() {
                "" => format!("the body: {}", f.detail),
                name => format!("{name}: {}", f.detail),
            })
            .collect::<Vec<_>>()
            .join("; ");
        Self {
            fields,
            ..Self::new(Code::InvalidRequest, message)
        }
    }

    /// A store call that failed: logged, and 500 `internal`; or, when the store is away (its
    /// Postgres stopped or unreachable) or was busy past its timeout (another writer held a
    /// SQLite file's lock that long), 503 `store_away`, which is retryable.
    pub(crate) fn store_failed(e: anyhow::Error) -> Self {
        Self::store_or(&e, || {
            tracing::error!(error = %format!("{e:#}"), "a store call failed");
            Self::new(Code::Internal, "the store failed")
        })
    }

    /// A store call's error `e`: 503 `store_away` when the store is away or was busy (logged),
    /// else `otherwise`'s.
    pub(crate) fn store_or(e: &anyhow::Error, otherwise: impl FnOnce() -> Self) -> Self {
        if salsa_control::store::is_passing(e) {
            tracing::warn!(error = %format!("{e:#}"), "a store call failed: the store is busy or away");
            return Self::new(Code::StoreAway, STORE_AWAY);
        }
        otherwise()
    }

    /// The response in `format`.
    pub(crate) fn response_as(self, format: Format) -> Response {
        match format {
            Format::Envelope => self.into_response(),
            Format::Problem => crate::app_api::problem(self),
        }
    }

    /// `rate_limited` by one of the agent's `[limits]`.
    pub(crate) fn limited(message: String, limited: Limited) -> Self {
        Self {
            limited: Some(limited),
            ..Self::new(Code::RateLimited, message)
        }
    }

    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self::new(Code::InvalidRequest, message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = json!({"error": {
            "code": self.code.as_str(),
            "message": self.message,
            "retryable": self.retryable(),
        }});
        let mut response = (self.code.status(), Json(body)).into_response();
        if let Some(limited) = self.limited {
            response.headers_mut().insert(
                axum::http::header::RETRY_AFTER,
                axum::http::HeaderValue::from(limited.retry_after),
            );
        }
        response
    }
}

/// Every `/api/v1` request.
pub(crate) async fn handle(
    State(state): State<AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    // A preflight of a route a grant reaches: a recording a playback grant reads,
    // a session's file a file grant moves (embed-terminal-files).
    if method == Method::OPTIONS
        && let Some(answer) = crate::embed::playback::preflight(&state, &uri, &headers)
    {
        return answer;
    }
    // The operation is found first: it decides the format of every error that follows.
    // The conventions' operations take their own path.
    let op = crate::app_api::Op::find(&method, uri.path());
    // An origin `[embed]` lists reads a recording with a playback grant, and moves a session's
    // file with a file grant, and nothing else.
    let cors = crate::embed::playback::cors_origin(&state, &method, uri.path(), &headers);
    let same_origin = crate::http::same_origin(&state, &headers);
    if cors.is_none() && !same_origin {
        let format = op.as_ref().map_or(Format::Envelope, |_| Format::Problem);
        return ApiError::new(
            Code::Forbidden,
            "cross-origin requests to the API are refused",
        )
        .response_as(format);
    }
    if let Some(op) = op {
        let cross = cors.is_some() && !same_origin;
        let answer = crate::app_api::handle(&state, op, &method, &uri, &headers, body, cross).await;
        return crate::embed::playback::allow(answer, cors);
    }
    match route(&state, &method, &uri, &headers, body).await {
        Ok(response) => response,
        Err(e) => e.into_response(),
    }
}

/// An agent operation, or an unknown path: the envelope's.
async fn route(
    state: &AppState,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    // A call on a session another node holds, an open that reuses one or opens another node's
    // sandbox target, and the removal of such a target are carried there whole, before they are
    // authenticated: that node checks the token and its proof, once.
    let body = match carry(state, method, uri, headers, body).await {
        Ok(answer) => return answer,
        Err(body) => body,
    };
    let principal = match crate::oauth::authenticate(state, method, uri, headers).await {
        Ok(principal) => principal,
        Err(refusal) => return Ok(refusal.api_response()),
    };
    // A killed agent's request is refused right after authentication, then one over its calls
    // budget; one in flight when a kill lands ends with that refusal.
    crate::kills::admit(
        state,
        principal.id(),
        serve(state, &principal, method, uri, headers, body),
        Err,
    )
    .await
}

/// The most bytes of an agent's open read to find where it is carried: its fields are short.
const MAX_OPEN_PEEK: usize = 64 * 1024;

/// An agent's open (MCP's `session_open`, REST's `POST /sessions`), read before it is
/// authenticated to find where it is carried ([`crate::relay::open_elsewhere`]): its bytes, or its
/// body unread when it doesn't say it is [`MAX_OPEN_PEEK`] bytes or fewer (it is this node's).
pub(crate) async fn peek_open(
    headers: &HeaderMap,
    body: Body,
) -> Result<Result<axum::body::Bytes, Body>, ApiError> {
    let small = headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
        .is_some_and(|n| n <= MAX_OPEN_PEEK);
    if !small {
        return Ok(Err(body));
    }
    read_body(headers, body, MAX_OPEN_PEEK).await.map(Ok)
}

/// An agent operation that another node answers, carried there
/// ([`crate::relay::agent_elsewhere`], [`crate::relay::open_elsewhere`]); else its body, to serve
/// here. A relayed request, or one with no credentials, is this node's. A call on a session whose
/// node is gone is `session_expired`; one whose node doesn't answer, `busy`.
pub(crate) async fn carry(
    state: &AppState,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Result<Response, ApiError>, Body> {
    if crate::relay::relayed(headers) || !headers.contains_key(axum::http::header::AUTHORIZATION) {
        return Err(body);
    }
    let path = uri.path().strip_prefix("/api/v1/").unwrap_or("");
    let segments: Vec<&str> = path.split('/').collect();
    let (node, body, handle) = match (method, segments.as_slice()) {
        (_, ["sessions", handle, ..]) if !handle.is_empty() => {
            let Some(node) = crate::relay::agent_elsewhere(state, handle).await else {
                return Err(body);
            };
            (node, body, Some(*handle))
        }
        (&Method::DELETE, ["targets", name]) => {
            // The sandbox target's node; a desktop's placement is an open's alone.
            let Some(crate::relay::Carry::To(node)) =
                crate::relay::open_elsewhere(state, UNNAMED, None, Some(name)).await
            else {
                return Err(body);
            };
            (node, body, None)
        }
        (&Method::POST, ["sessions"]) => {
            let bytes = match peek_open(headers, body).await {
                Ok(Ok(bytes)) => bytes,
                Ok(Err(body)) => return Err(body),
                Err(e) => return Ok(Err(e)),
            };
            let fields: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            let carry = crate::relay::open_elsewhere(
                state,
                UNNAMED,
                fields["open_key"].as_str(),
                fields["target"].as_str(),
            )
            .await;
            match carry {
                Some(crate::relay::Carry::To(node)) => (node, Body::from(bytes), None),
                // A desktop this node has no room for, to the first node with
                // room that holds a place for it; none, and the open is this node's (every node
                // is full).
                Some(crate::relay::Carry::Place(nodes)) => {
                    let placed =
                        crate::relay::carry_placed(state, &nodes, method, uri, headers, &bytes)
                            .await;
                    return match placed {
                        Some((node, Ok(answer))) => {
                            tracing::info!(%node, "carried a desktop's open to a node with room");
                            Ok(Ok(answer))
                        }
                        Some((node, Err(e))) => Ok(Err(ApiError::new(
                            Code::Busy,
                            format!("{node} didn't answer ({}): try again shortly", e.why()),
                        ))),
                        None => Err(Body::from(bytes)),
                    };
                }
                None => return Err(Body::from(bytes)),
            }
        }
        _ => return Err(body),
    };
    tracing::info!(%node, path = %uri.path(), "carrying an agent operation to its node");
    Ok(
        match crate::relay::carry(state, &node, method, uri, headers, body).await {
            Ok(answer) => Ok(answer),
            Err(crate::relay::NotCarried::Gone) => Err(match handle {
                Some(handle) => crate::agent::expired(handle),
                None => ApiError::new(
                    Code::Busy,
                    "the node that held it is gone: try again shortly",
                ),
            }),
            Err(crate::relay::NotCarried::Unreachable(why)) => Err(ApiError::new(
                Code::Busy,
                format!("the node that holds it didn't answer ({why}): try again shortly"),
            )),
        },
    )
}

/// An authenticated `/api/v1` request whose agent isn't killed.
async fn serve(
    state: &AppState,
    p: &Principal,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let path = uri.path().strip_prefix("/api/v1").unwrap_or("");
    let segments: Vec<&str> = path.strip_prefix('/').unwrap_or(path).split('/').collect();
    let no_route = || ApiError::new(Code::NotFound, format!("no route {method} {}", uri.path()));
    // A call is recorded in the session its handle names, when that is an open session of the
    // caller in the unnamed run, REST's, whatever its outcome.
    // Looking that up changes no answer.
    let named = |handle: &str, tool| {
        state
            .agents
            .get(p, UNNAMED, handle)
            .map(|agent| (agent, Head::rest(method, uri, headers, tool)))
    };
    // The first success for a session after it resumed says so.
    let resumed = |answer: Result<Response, ApiError>, handle: &str| {
        answer
            .map(|response| said_resumed(response, state.agents.get(p, UNNAMED, handle).as_deref()))
    };
    match (method, segments.as_slice()) {
        (&Method::GET, ["sessions"]) => list(state, p).await,
        (&Method::POST, ["sessions"]) => {
            // Before the open: the head says when the request arrived (its span's start).
            let head = Head::rest(method, uri, headers, "session_open");
            let body = read_body(headers, body, MAX_BODY).await?;
            let (response, agent) = open(state, p, &body).await.map_err(rest_words)?;
            let response = said_resumed(response, Some(&agent));
            Ok(tee(
                response,
                For::Call(Call::start(&agent, head, Some(&body))),
                None,
            ))
        }
        (&Method::DELETE, ["sessions", handle]) => {
            let call = match named(handle, "session_close") {
                Some((agent, head)) => {
                    let body = read_body(headers, body, MAX_BODY).await.ok();
                    Some(Call::start(&agent, head, body.as_deref()))
                }
                None => None,
            };
            let closed = close(state, p, handle, call.as_ref().map(Call::number));
            if closed.is_ok() {
                Box::pin(crate::sandboxes::session_closed(state, handle)).await;
            }
            Ok(recorded(closed, call))
        }
        (&Method::POST, ["sessions", handle, "jobs"]) => {
            let (call, body) = start(named(handle, "shell_run"), headers, body, MAX_BODY).await;
            let answer = async { run(state, p, handle, &body?).await }.await;
            Ok(recorded(resumed(answer, handle), call))
        }
        (&Method::POST, ["sessions", handle, "jobs", job]) => {
            let (call, body) = start(named(handle, "shell_write"), headers, body, MAX_BODY).await;
            let answer = async { write(state, p, handle, job, &body?).await }.await;
            Ok(recorded(resumed(answer, handle), call))
        }
        (&Method::POST, ["sessions", handle, "fs", "read"]) => {
            let (call, body) = start(named(handle, "fs_read"), headers, body, MAX_BODY).await;
            let answer = async { fs_read(state, p, handle, &body?).await }.await;
            Ok(recorded(resumed(answer, handle), call))
        }
        (&Method::POST, ["sessions", handle, "fs", "write"]) => {
            let named = named(handle, "fs_write");
            let (call, body) = start(named, headers, body, MAX_FS_WRITE_BODY).await;
            let answer = async { fs_write(state, p, handle, &body?).await }.await;
            Ok(recorded(resumed(answer, handle), call))
        }
        (&Method::POST, ["sessions", handle, "observe"]) => {
            let (call, body) = start(named(handle, "observe"), headers, body, MAX_BODY).await;
            let answer = async { observe(state, p, handle, &body?).await }.await;
            Ok(recorded(resumed(answer, handle), call))
        }
        (&Method::POST, ["sessions", handle, "act"]) => {
            let (call, body) = start(named(handle, "act"), headers, body, MAX_BODY).await;
            let answer = async { act(state, p, handle, &body?).await }.await;
            Ok(recorded(resumed(answer, handle), call))
        }
        // MCP's wait_event's lease form and request_human.
        (&Method::POST, ["sessions", handle, "wait"]) => {
            let (call, body) = start(named(handle, "wait_event"), headers, body, MAX_BODY).await;
            let answer = async { wait_event(state, p, handle, &body?).await }.await;
            Ok(recorded(resumed(answer, handle), call))
        }
        (&Method::POST, ["sessions", handle, "request-human"]) => {
            let named = named(handle, "request_human");
            let (call, body) = start(named, headers, body, MAX_BODY).await;
            let answer = async { request_human(state, p, handle, &body?).await }.await;
            Ok(recorded(resumed(answer, handle), call))
        }
        // MCP's annotate.
        (&Method::POST, ["sessions", handle, "annotate"]) => {
            let (call, body) = start(named(handle, "annotate"), headers, body, MAX_BODY).await;
            let answer = async { annotate(state, p, handle, &body?).await }.await;
            Ok(recorded(resumed(answer, handle), call))
        }
        // Agents' sandbox targets. Registration's body is recorded nowhere:
        // it belongs to no session.
        (&Method::POST, ["targets"]) => {
            let body = json_object(headers, body, MAX_BODY).await?;
            Box::pin(crate::sandboxes::post(state, p, body)).await
        }
        (&Method::DELETE, ["targets", name]) => {
            Box::pin(crate::sandboxes::delete(state, p, name)).await
        }
        // Embed tickets: an embedder's backend, for its page's attachments.
        (&Method::POST, ["embed", "tickets"]) => {
            Box::pin(crate::embed::ticket(state, p, headers, body)).await
        }
        // A playback grant: a recording read from the host's page.
        (&Method::POST, ["embed", "playback"]) => {
            crate::embed::playback::mint(state, p, headers, body).await
        }
        // A file grant (embed-terminal-files): a session's files moved from the host's page.
        (&Method::POST, ["embed", "files"]) => {
            crate::embed::files::mint(state, p, headers, body).await
        }
        // The events stream: what an embedder's backend follows.
        (&Method::GET, ["embed", "events"]) => crate::embed::events(state, p, uri).await,
        (&Method::GET, ["openapi.json"]) => Ok((
            [(axum::http::header::CONTENT_TYPE, "application/json")],
            OPENAPI,
        )
            .into_response()),
        _ => Err(no_route()),
    }
}

/// The header on the first successful answer for a session after it resumed.
pub(crate) const SALSA_RESUMED: HeaderName = HeaderName::from_static("salsa-resumed");

/// `response`, with `Salsa-Resumed: true` when it is a success and `agent` resumed since an
/// answer last said so: REST and MCP share the flag ([`Agent::take_resumed`]), so whichever of
/// them answers first with a success says it. An error leaves the flag for the next success.
fn said_resumed(mut response: Response, agent: Option<&Agent>) -> Response {
    if response.status().is_success() && agent.is_some_and(Agent::take_resumed) {
        response
            .headers_mut()
            .insert(SALSA_RESUMED, HeaderValue::from_static("true"));
    }
    response
}

/// Reads a call's body and, when the call names a session, records its head and body there: the
/// call, and the body or why it couldn't be read. A body refused for its size isn't kept.
async fn start(
    named: Option<(Arc<Agent>, Head)>,
    headers: &HeaderMap,
    body: Body,
    max: usize,
) -> (Option<Call>, Result<axum::body::Bytes, ApiError>) {
    let body = read_body(headers, body, max).await;
    let call = named.map(|(agent, head)| Call::start(&agent, head, body.as_deref().ok()));
    (call, body)
}

/// The answer, its reply recorded when the call is.
fn recorded(answer: Result<Response, ApiError>, call: Option<Call>) -> Response {
    let response = answer
        .map_err(rest_words)
        .unwrap_or_else(IntoResponse::into_response);
    match call {
        Some(call) => tee(response, For::Call(call), None),
        None => response,
    }
}

/// What the lease's refusals tell the agent to call (MCP's `wait_event` with only the handle),
/// in REST's words: its `POST /sessions/{handle}/wait`.
fn rest_words(mut e: ApiError) -> ApiError {
    if matches!(e.code, Code::Paused | Code::ControlRevoked) {
        e.message = e.message.replace(
            "call wait_event with only the handle",
            "call wait_event (POST /api/v1/sessions/{handle}/wait)",
        );
    }
    e
}

/// How much more than a route's limit is read and dropped before the 413. A client still
/// sending a modestly oversized body then reads the answer, instead of a reset connection.
const DRAIN_MORE: usize = 3 * MAX_BODY;

/// The body as a JSON object, whatever its `Content-Type`: 413 beyond `max` bytes, 400 when it
/// isn't an object.
pub(crate) async fn json_object(
    headers: &HeaderMap,
    body: Body,
    max: usize,
) -> Result<serde_json::Map<String, Value>, ApiError> {
    let bytes = read_body(headers, body, max).await?;
    match serde_json::from_slice(&bytes) {
        Ok(Value::Object(fields)) => Ok(fields),
        _ => Err(ApiError::invalid("the body must be a JSON object")),
    }
}

/// A JSON array of 1–`max` distinct strings, else `None`.
pub(crate) fn distinct_strings(value: Value, max: usize) -> Option<Vec<String>> {
    let Value::Array(items) = value else {
        return None;
    };
    let mut out: Vec<String> = Vec::with_capacity(items.len());
    for item in items {
        match item {
            Value::String(s) if !out.contains(&s) => out.push(s),
            _ => return None,
        }
    }
    (1..=max).contains(&out.len()).then_some(out)
}

/// Reads the whole body, refusing one over `max` bytes.
pub(crate) async fn read_body(
    headers: &HeaderMap,
    mut body: Body,
    max: usize,
) -> Result<axum::body::Bytes, ApiError> {
    use http_body_util::BodyExt;
    let declared = headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    let mut too_large = declared.is_some_and(|n| n > max as u64);
    let mut buf = Vec::new();
    let mut seen = 0;
    while seen <= max + DRAIN_MORE {
        let Some(frame) = body.frame().await else {
            break;
        };
        let frame =
            frame.map_err(|e| ApiError::invalid(format!("reading the request body: {e}")))?;
        let Ok(data) = frame.into_data() else {
            continue;
        };
        seen += data.len();
        too_large |= seen > max;
        if !too_large {
            buf.extend_from_slice(&data);
        }
    }
    if too_large {
        return Err(ApiError::new(
            Code::TooLarge,
            format!("the request body exceeds {max} bytes"),
        ));
    }
    Ok(buf.into())
}

/// Parses a JSON body; an empty one is `{}` when `empty_ok`.
pub(crate) fn parse<T: for<'de> Deserialize<'de>>(
    body: &[u8],
    empty_ok: bool,
) -> Result<T, ApiError> {
    let body = if body.is_empty() && empty_ok {
        &b"{}"[..]
    } else {
        body
    };
    serde_json::from_slice(body).map_err(|e| ApiError::invalid(format!("the request body: {e}")))
}

pub(crate) fn range<T: PartialOrd + std::fmt::Display + Copy>(
    name: &str,
    value: Option<T>,
    min: T,
    max: T,
    default: T,
) -> Result<T, ApiError> {
    match value {
        Some(v) if v < min || v > max => Err(ApiError::invalid(format!(
            "{name} is {v}; it must be from {min} to {max}"
        ))),
        Some(v) => Ok(v),
        None => Ok(default),
    }
}

/// `yield_ms`, 10 s by default.
fn yield_ms(value: Option<u64>) -> Result<u64, ApiError> {
    range("yield_ms", value, 0, 300_000, 10_000)
}

/// `max_output_tokens`, 5000 by default.
fn max_output_tokens(value: Option<u64>) -> Result<u32, ApiError> {
    Ok(range("max_output_tokens", value, 1, 50_000, 5000)? as u32)
}

fn no_nul(name: &str, value: &str) -> Result<(), ApiError> {
    if value.contains('\0') {
        return Err(ApiError::invalid(format!(
            "{name} contains a NUL character"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Sessions

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenBody {
    target: String,
    open_key: Option<String>,
    idle_ttl_ms: Option<u64>,
    /// A desktop's image profile.
    image: Option<crate::desktop::ImageBody>,
}

/// `^[A-Za-z0-9._:-]{1,128}$`
fn valid_open_key(key: &str) -> bool {
    token(key, 128)
}

/// `^[A-Za-z0-9._:-]{1,max}$`
pub(crate) fn token(s: &str, max: usize) -> bool {
    (1..=max).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".:_-".contains(&b))
}

pub(crate) fn session_json(agent: &Agent) -> Value {
    json!({
        "handle": agent.handle,
        "target": agent.target,
        "open_key": agent.open_key,
        "idle_ttl_ms": agent.idle_ttl.as_millis() as u64,
    })
}

/// A validated session-open body, with the default applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpenRequest {
    pub(crate) target: String,
    pub(crate) open_key: Option<String>,
    pub(crate) idle_ttl: Duration,
    /// A desktop's image profile, when given.
    pub(crate) image: Option<(u16, u16)>,
}

pub(crate) fn open_request(body: &[u8]) -> Result<OpenRequest, ApiError> {
    let body: OpenBody = parse(body, false)?;
    if let Some(key) = &body.open_key
        && !valid_open_key(key)
    {
        return Err(ApiError::invalid(
            "open_key must be 1 to 128 characters of A-Z, a-z, 0-9, '.', '_', ':' and '-'",
        ));
    }
    let idle_ttl_ms = range("idle_ttl_ms", body.idle_ttl_ms, 1000, 86_400_000, 600_000)?;
    let image = body
        .image
        .map(crate::desktop::ImageBody::profile)
        .transpose()?;
    Ok(OpenRequest {
        target: body.target,
        open_key: body.open_key,
        idle_ttl: Duration::from_millis(idle_ttl_ms),
        image,
    })
}

/// Every REST call's run: the unnamed one.
pub(crate) const UNNAMED: &str = "";

/// The target named `name`, if `principal` may use it: one outside its rights (its roles,
/// narrowed by a grant's or a token's targets) is as if it didn't exist. The refusal names those it
/// may open: over MCP an agent has no other way to learn them.
pub(crate) async fn usable_target(
    state: &AppState,
    principal: &Principal,
    name: &str,
) -> Result<salsa_control::inventory::Target, ApiError> {
    let (who, wanted) = (principal.clone(), name.to_owned());
    let target = state
        .db
        .run(move |s| s.usable_target(&who, &wanted))
        .await
        .map_err(|e| {
            ApiError::store_or(&e, || {
                tracing::error!(error = %format!("{e:#}"), "reading the inventory failed");
                ApiError::new(Code::Internal, "reading the target inventory failed")
            })
        })?;
    if let Some(target) = target {
        return Ok(target);
    }
    let yours = usable_targets(state, principal).await?;
    let yours = if name.is_empty() {
        named(&yours)
    } else {
        nearest_named(name, &yours)
    };
    let hint = what_to_ask(state, principal, name)
        .await?
        .unwrap_or_default();
    Err(ApiError::new(
        Code::NotFound,
        format!("no target is named {name:?}. {yours}{hint}"),
    ))
}

/// How many targets a refusal names, at most.
const NAMED: usize = 40;

/// How many a refusal of a wrong name shows, when there are more: a model that guesses again pays
/// for each answer, so it gets those its guess was nearest to, and asks with no target for the rest.
const NEAREST: usize = 8;

/// [`named`], of the targets `principal` may use.
pub(crate) async fn targets_named(
    state: &AppState,
    principal: &Principal,
) -> Result<String, ApiError> {
    Ok(named(&usable_targets(state, principal).await?))
}

type NamedTarget = (String, salsa_control::inventory::TargetKind);

/// The targets `principal` may use, by name, each with its kind.
async fn usable_targets(
    state: &AppState,
    principal: &Principal,
) -> Result<Vec<NamedTarget>, ApiError> {
    let who = principal.clone();
    state
        .db
        .run(move |s| s.usable_targets(&who))
        .await
        .map_err(ApiError::store_failed)
}

/// [`named`] when `targets` are few; else the [`NEAREST`] to `wrong`, nearest first, of how many.
fn nearest_named(wrong: &str, targets: &[NamedTarget]) -> String {
    if targets.len() <= NEAREST + 2 {
        return named(targets);
    }
    let mut near: Vec<_> = targets.iter().collect();
    // Stable: names as near as each other stay in their order.
    near.sort_by_key(|(name, _)| std::cmp::Reverse(likeness(wrong, name)));
    format!(
        "The nearest of the {} you may open: {}",
        targets.len(),
        listed(near.into_iter().take(NEAREST))
    )
}

/// How alike two names are, 0 to 1000: the pairs of characters they share, of all they have, with
/// each name's start counted as one (Dice's coefficient).
fn likeness(a: &str, b: &str) -> usize {
    let pairs = |s: &str| -> Vec<(char, char)> {
        let s: Vec<char> = std::iter::once(' ')
            .chain(s.chars().take(128))
            .flat_map(char::to_lowercase)
            .collect();
        s.windows(2).map(|w| (w[0], w[1])).collect()
    };
    let (a, mut b) = (pairs(a), pairs(b));
    let all = a.len() + b.len();
    let shared = a
        .iter()
        .filter(|p| {
            b.iter()
                .position(|q| q == *p)
                .map(|i| b.swap_remove(i))
                .is_some()
        })
        .count();
    (2000 * shared).checked_div(all).unwrap_or(0)
}

/// `web-1 (ssh), desk (vnc)`.
fn listed<'a>(targets: impl Iterator<Item = &'a NamedTarget>) -> String {
    let names: Vec<String> = targets
        .map(|(name, kind)| format!("{name} ({})", kind.as_str()))
        .collect();
    names.join(", ")
}

/// `You may open: web-1 (ssh), desk (vnc)`: `targets` by name, and past [`NAMED`] how many more.
fn named(targets: &[NamedTarget]) -> String {
    if targets.is_empty() {
        return "You may open no target".to_owned();
    }
    let more = match targets.len().saturating_sub(NAMED) {
        0 => String::new(),
        n => format!(", and {n} more of {}", targets.len()),
    };
    format!("You may open: {}{more}", listed(targets.iter().take(NAMED)))
}

/// A wrong name's refusal is short however many targets there are, finds those past the fortieth,
/// and names all of a few.
#[test]
fn a_wrong_name_is_answered_with_the_nearest() {
    use salsa_control::inventory::TargetKind::{Ssh, Vnc};
    let mut all: Vec<_> = (1..=60).map(|i| (format!("build-{i:02}"), Ssh)).collect();
    all.push(("web-prod-1".to_owned(), Ssh));
    all.push(("web-prod-2".to_owned(), Vnc));
    let said = nearest_named("webprod1", &all);
    assert!(
        said.starts_with(
            "The nearest of the 62 you may open: web-prod-1 (ssh), web-prod-2 (vnc), build-01"
        ),
        "{said}"
    );
    assert_eq!(said.matches('(').count(), NEAREST);
    assert!(
        4 * said.len() < named(&all).len(),
        "{} of {}",
        said.len(),
        named(&all).len()
    );
    assert_eq!(nearest_named("x", &all[..10]), named(&all[..10]));
    assert_eq!(likeness("Desk", "desk"), 1000);
    assert_eq!((likeness("", ""), likeness("a", "zz")), (0, 0));
}

#[test]
fn a_refusal_names_forty_targets_and_counts_the_rest() {
    use salsa_control::inventory::TargetKind::{Ssh, Vnc};
    let of = |n: usize| -> Vec<_> { (0..n).map(|i| (format!("t{i}"), Ssh)).collect() };
    assert_eq!(named(&[]), "You may open no target");
    let two = [("desk".to_owned(), Vnc), ("web-1".to_owned(), Ssh)];
    assert_eq!(named(&two), "You may open: desk (vnc), web-1 (ssh)");
    assert!(named(&of(NAMED)).ends_with(", t39 (ssh)"));
    assert!(named(&of(43)).ends_with(", t39 (ssh), and 3 more of 43"));
}

/// What a refusal over `target` adds for a service principal: its roles, and what its admin runs
/// to see what is missing. It says only what the caller knows or gave, whether the target is there
/// or not, so an outsider learns nothing from it. `None` for anyone else, and for a target's name
/// that can't be one, which has no place in a command someone copies.
pub(crate) async fn what_to_ask(
    state: &AppState,
    principal: &Principal,
    target: &str,
) -> Result<Option<String>, ApiError> {
    let Principal::Service(id) = principal else {
        return Ok(None);
    };
    if salsa_control::principals::check_name(target).is_err() {
        return Ok(None);
    }
    let id = id.clone();
    let (name, roles) = state
        .db
        .run(move |s| Ok((s.principal_name(&id)?, s.principal_roles(&id)?)))
        .await
        .map_err(ApiError::store_failed)?;
    Ok(name.map(|name| {
        let roles = if roles.is_empty() {
            "you have no role".to_owned()
        } else {
            format!("your roles: {}", roles.join(", "))
        };
        format!(
            " ({roles}). An admin sees what is missing on the server with: salsa principal check \
             {name} --target {target}"
        )
    }))
}

/// The target an agent session opens, as [`usable_target`]: ssh, vnc or rdp.
/// `image` is for desktops, checked once the target is found.
pub(crate) async fn agent_target(
    state: &AppState,
    principal: &Principal,
    request: &OpenRequest,
) -> Result<salsa_control::inventory::Target, ApiError> {
    let target = usable_target(state, principal, &request.target).await?;
    if target.kind == salsa_control::inventory::TargetKind::Ssh && request.image.is_some() {
        return Err(ApiError::invalid("image is for vnc and rdp targets"));
    }
    // A Proxmox console's terminal is the guest's own console: nothing runs a job over it.
    if target.kind == salsa_control::inventory::TargetKind::Ssh
        && target.proxmox_console().is_some()
    {
        return Err(ApiError::invalid(format!(
            "{} is a Proxmox console's terminal, which a person opens: an agent's shell jobs \
             need a target with SSH",
            target.name
        )));
    }
    Ok(target)
}

/// A session that runs jobs and files: an ssh session's. Checked once the
/// session is found, before anything is remembered, decided or audited.
pub(crate) fn shell_session(agent: &Agent) -> Result<(), ApiError> {
    if !agent.is_desktop() {
        return Ok(());
    }
    Err(ApiError::invalid(format!(
        "{} is {} target: jobs and files need an ssh target",
        agent.target,
        if agent.kind == "rdp" {
            "an rdp"
        } else {
            "a vnc"
        }
    )))
}

/// A desktop session's state: `observe` and `act` need one.
pub(crate) fn desk_of(agent: &Agent) -> Result<Arc<crate::desktop::Desk>, ApiError> {
    agent.desk().ok_or_else(|| {
        ApiError::invalid(format!(
            "{} is an ssh target: observe and act need a vnc or rdp target",
            agent.target
        ))
    })
}

/// An open that would reuse a session of `principal` in `run` with `open_key` while a person has
/// taken it over is `control_revoked`, before the budget and the decision.
pub(crate) fn reuse_admitted(
    state: &AppState,
    principal: &Principal,
    run: &str,
    open_key: Option<&str>,
) -> Result<(), ApiError> {
    match state.agents.reusable(principal.id(), run, open_key) {
        Some(agent) => agent.lease.admit(false),
        None => Ok(()),
    }
}

/// The sessions budget of an open by `principal` in `run` with `open_key`:
/// nothing for a reuse; else a place held until the open ends, or `rate_limited`. While
/// another node is up, the place is counted with the agent's sessions on every node.
pub(crate) async fn open_place(
    state: &AppState,
    principal: &Principal,
    run: &str,
    open_key: Option<&str>,
) -> Result<Option<crate::limits::Place>, ApiError> {
    if state.agents.would_reuse(principal.id(), run, open_key) {
        return Ok(None);
    }
    state
        .limits
        .open_anywhere(&state.agents, principal.id())
        .await
        .map(Some)
}

/// Opens the session `request` asks for on `target`, for `principal` in `run`: it, whether it
/// is new, and on a desktop the first observation, which every open takes.
/// `place` ([`open_place`]'s) is held until the open ends, even if the call ends first.
pub(crate) async fn open_session(
    state: &AppState,
    principal: &Principal,
    run: &str,
    target: &salsa_control::inventory::Target,
    request: OpenRequest,
    place: Option<crate::limits::Place>,
    cap: std::time::Duration,
) -> Result<(Arc<Agent>, bool, Option<crate::desktop::Seen>), ApiError> {
    // The outage model: a fenced node launches nothing and resumes nothing. A session the open
    // would reuse isn't a launch, unless it is suspended: reusing that one resumes it.
    let key = request.open_key.as_deref();
    let resumes = state
        .agents
        .reusable(principal.id(), run, key)
        .is_some_and(|agent| agent.suspended());
    if (resumes || !state.agents.would_reuse(principal.id(), run, key))
        && let Some(fenced) = state.node.fenced()
    {
        return Err(fenced.api());
    }
    let (agent, created) = state
        .agents
        .open(
            principal,
            run,
            target,
            request.open_key,
            request.idle_ttl,
            request.image,
            place,
        )
        .await?;
    // A new desktop settles first; a reuse doesn't.
    let seen = match agent.desk() {
        Some(desk) => {
            let settled = desk.opening(cap).await?;
            let mut seen = desk
                .observe(&crate::desktop::ObserveArgs::default(), cap)
                .await?;
            seen.settle = settled;
            Some(seen)
        }
        None => None,
    };
    Ok((agent, created, seen))
}

/// A REST call's arguments hash: its body's, canonical, as MCP's.
fn args_of(tool: &'static str, body: &[u8]) -> String {
    let fields = serde_json::from_slice(body).unwrap_or_default();
    crate::mcp::once::Key::new(tool, &fields).args_hex()
}

/// What a REST call by `tool` on `agent`'s session asks, with its body's arguments hash.
fn asked(tool: &'static str, agent: &Agent, body: &[u8]) -> Asked {
    Asked::new(tool, agent, args_of(tool, body))
}

/// `POST /sessions`: the answer, and the session it opened or reused.
async fn open(
    state: &AppState,
    principal: &Principal,
    body: &[u8],
) -> Result<(Response, Arc<Agent>), ApiError> {
    let request = open_request(body)?;
    let target = agent_target(state, principal, &request).await?;
    reuse_admitted(state, principal, UNNAMED, request.open_key.as_deref())?;
    let place = open_place(state, principal, UNNAMED, request.open_key.as_deref()).await?;
    let asked = Asked::open(&request.target, args_of("session_open", body), UNNAMED);
    crate::policy::rest_gate(state, principal, &asked).await?;
    // REST's answer is the session's: the client calls observe for an image.
    let (agent, created, _) = open_session(
        state,
        principal,
        UNNAMED,
        &target,
        request,
        place,
        crate::mcp::tools::MAX_WAIT,
    )
    .await?;
    let mut json = session_json(&agent);
    json["created"] = Value::Bool(created);
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok(((status, Json(json)).into_response(), agent))
}

/// `principal`'s sessions in the unnamed run, oldest first: this node's, and those the other nodes
/// that are up hold, as the store places them.
async fn list(state: &AppState, principal: &Principal) -> Result<Response, ApiError> {
    let mut sessions: Vec<(i64, Value)> = state
        .agents
        .list(principal, UNNAMED)
        .iter()
        .map(|a| (a.created, session_json(a)))
        .collect();
    let (id, me) = (principal.id().to_owned(), state.identity.name.clone());
    let elsewhere = state
        .db
        .run(move |s| {
            let up: std::collections::HashSet<String> = s
                .nodes()?
                .into_iter()
                .filter(|n| !n.gone)
                .map(|n| n.name)
                .collect();
            Ok(s.agents_elsewhere(&id, UNNAMED, &me)?
                .into_iter()
                .filter(|(node, _)| up.contains(node))
                .map(|(_, place)| place)
                .collect::<Vec<_>>())
        })
        .await
        .map_err(ApiError::store_failed)?;
    sessions.extend(elsewhere.into_iter().map(|p| {
        let session = json!({
            "handle": p.handle,
            "target": p.target,
            "open_key": p.open_key,
            "idle_ttl_ms": p.idle_ttl_ms,
        });
        (p.created, session)
    }));
    sessions.sort_by_key(|(created, _)| *created);
    let sessions: Vec<Value> = sessions.into_iter().map(|(_, s)| s).collect();
    Ok((StatusCode::OK, Json(json!({ "sessions": sessions }))).into_response())
}

fn close(
    state: &AppState,
    principal: &Principal,
    handle: &str,
    call: Option<u64>,
) -> Result<Response, ApiError> {
    // The lease, after the session.
    agent(state, principal, UNNAMED, handle)?
        .lease
        .admit(false)?;
    if !state.agents.close(principal, UNNAMED, handle, call) {
        return Err(state.agents.gone(principal, handle));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `principal`'s session with `handle` in `run`: another principal's, or another run's, is as if
/// it didn't exist.
pub(crate) fn agent(
    state: &AppState,
    principal: &Principal,
    run: &str,
    handle: &str,
) -> Result<Arc<Agent>, ApiError> {
    state
        .agents
        .get(principal, run, handle)
        .ok_or_else(|| state.agents.gone(principal, handle))
}

/// [`agent`], connected: a suspended session resumes first, and the hold
/// keeps it from suspending until the call ends.
pub(crate) async fn live_agent(
    state: &AppState,
    principal: &Principal,
    run: &str,
    handle: &str,
) -> Result<(Arc<Agent>, crate::agent::Hold), ApiError> {
    let agent = agent(state, principal, run, handle)?;
    // The outage model: a fenced node resumes nothing, an agent's suspended session included.
    if agent.suspended()
        && let Some(fenced) = state.node.fenced()
    {
        return Err(fenced.api());
    }
    // Reconnecting may put out whoever is on the desktop: not while a person has the session.
    if agent.suspended() {
        agent.lease.admit(true)?;
    }
    let hold = agent.live().await?;
    Ok((agent, hold))
}

// ---------------------------------------------------------------------------------------------
// Jobs

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunBody {
    cmd: String,
    workdir: Option<String>,
    env: Option<serde_json::Map<String, Value>>,
    login: Option<bool>,
    shell: Option<String>,
    tty: Option<bool>,
    cols: Option<u64>,
    rows: Option<u64>,
    view: Option<String>,
    stdin: Option<bool>,
    yield_ms: Option<u64>,
    timeout_ms: Option<u64>,
    max_output_tokens: Option<u64>,
    justification: Option<String>,
    sudo: Option<bool>,
    sudo_secret_ref: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteBody {
    chars: Option<String>,
    eof: Option<bool>,
    signal: Option<String>,
    offset: Option<u64>,
    yield_ms: Option<u64>,
    max_output_tokens: Option<u64>,
    view: Option<String>,
}

/// The longest `cmd`, `chars`, `env` value and `workdir`, in bytes.
const MAX_CMD: usize = 64 * 1024;
const MAX_CHARS: usize = 64 * 1024;
const MAX_ENV_VALUE: usize = 32 * 1024;
const MAX_ENV: usize = 64;
/// The longest `justification`, in characters.
const MAX_JUSTIFICATION: usize = 1000;

/// A validated `shell_run` body, with the defaults applied.
#[derive(Debug)]
pub(crate) struct Run {
    /// A sudo job's `sudo` holds no secret until [`resolve_secret`] reads it from the vault.
    pub(crate) job: RunJob,
    /// `sudo_secret_ref`: a vault secret's name.
    pub(crate) sudo_secret_ref: Option<String>,
    pub(crate) justification: Option<String>,
}

/// A validated `shell_run` body, with the defaults applied.
pub(crate) fn run_request(body: &[u8]) -> Result<Run, ApiError> {
    let b: RunBody = parse(body, false)?;
    if b.cmd.is_empty() || b.cmd.len() > MAX_CMD {
        return Err(ApiError::invalid(format!(
            "cmd must be 1 to {MAX_CMD} bytes"
        )));
    }
    no_nul("cmd", &b.cmd)?;
    if let Some(dir) = &b.workdir {
        if dir.len() > MAX_PATH {
            return Err(ApiError::invalid(format!(
                "workdir must be at most {MAX_PATH} bytes"
            )));
        }
        no_nul("workdir", dir)?;
    }
    let mut env = Vec::new();
    if let Some(map) = b.env {
        if map.len() > MAX_ENV {
            return Err(ApiError::invalid(format!(
                "env has {} entries; at most {MAX_ENV} are allowed",
                map.len()
            )));
        }
        for (name, value) in map {
            if !valid_env_name(&name) {
                return Err(ApiError::invalid(format!(
                    "env name {name:?} must match ^[A-Za-z_][A-Za-z0-9_]{{0,127}}$"
                )));
            }
            // The value itself never goes into a message: it may be a secret.
            let Value::String(value) = value else {
                return Err(ApiError::invalid(format!("env {name} must be a string")));
            };
            if value.len() > MAX_ENV_VALUE || value.contains('\0') {
                return Err(ApiError::invalid(format!(
                    "env {name} must be at most {MAX_ENV_VALUE} bytes, with no NUL"
                )));
            }
            env.push((name, value));
        }
    }
    if let Some(shell) = &b.shell {
        if !shell.starts_with('/') || shell.len() > MAX_PATH {
            return Err(ApiError::invalid(
                "shell must be an absolute path, such as /bin/bash",
            ));
        }
        no_nul("shell", shell)?;
    }
    let tty = b.tty == Some(true);
    let view = view(b.view.as_deref())?;
    if !tty {
        for (name, given) in [
            ("cols", b.cols.is_some()),
            ("rows", b.rows.is_some()),
            ("view: \"screen\"", view == JobView::Screen),
        ] {
            if given {
                return Err(ApiError::invalid(format!("{name} needs tty: true")));
            }
        }
    }
    let tty = if tty {
        Some(TtySize {
            cols: range("cols", b.cols, 20, 500, 80)? as u16,
            rows: range("rows", b.rows, 5, 200, 24)? as u16,
        })
    } else {
        None
    };
    let yield_ms = yield_ms(b.yield_ms)?;
    let timeout_ms = b
        .timeout_ms
        .map(|t| range("timeout_ms", Some(t), 1000, 86_400_000, t))
        .transpose()?;
    let max_output_tokens = max_output_tokens(b.max_output_tokens)?;
    if let Some(j) = &b.justification
        && j.chars().count() > MAX_JUSTIFICATION
    {
        return Err(ApiError::invalid(format!(
            "justification must be at most {MAX_JUSTIFICATION} characters"
        )));
    }
    let sudo = b.sudo == Some(true);
    if let Some(name) = &b.sudo_secret_ref {
        if !sudo {
            return Err(ApiError::invalid("sudo_secret_ref needs sudo: true"));
        }
        if !salsa_ipc::control::valid_secret_name(name) {
            return Err(ApiError::invalid(
                "sudo_secret_ref must match ^[a-z0-9][a-z0-9._-]{0,62}$",
            ));
        }
    }
    if sudo && tty.is_some() {
        return Err(ApiError::invalid(
            "sudo: true can't be combined with tty: true",
        ));
    }
    if sudo && b.stdin == Some(true) {
        return Err(ApiError::invalid(
            "sudo: true can't be combined with stdin: true: a sudo job's stdin carries only its secret",
        ));
    }
    Ok(Run {
        job: RunJob {
            cmd: b.cmd,
            workdir: b.workdir,
            env,
            login: b.login.unwrap_or(true),
            shell: b.shell,
            stdin: b.stdin.unwrap_or(false),
            yield_ms,
            timeout_ms,
            max_output_tokens,
            tty,
            view,
            sudo: sudo.then_some(SudoJob { secret: None }),
        },
        sudo_secret_ref: b.sudo_secret_ref,
        justification: b.justification,
    })
}

/// `view`: `"stream"` (the default) or `"screen"`.
fn view(value: Option<&str>) -> Result<JobView, ApiError> {
    match value {
        None | Some("stream") => Ok(JobView::Stream),
        Some("screen") => Ok(JobView::Screen),
        Some(other) => Err(ApiError::invalid(format!(
            "view {other:?} must be \"stream\" or \"screen\""
        ))),
    }
}

/// A validated `shell_write` body, with the defaults applied. A `job` that isn't a job id is
/// `not_found`, after the body's checks.
pub(crate) fn write_request(job: &str, body: &[u8]) -> Result<WriteJob, ApiError> {
    let b: WriteBody = parse(body, true)?;
    let chars = b.chars.unwrap_or_default();
    if chars.len() > MAX_CHARS {
        return Err(ApiError::invalid(format!(
            "chars must be at most {MAX_CHARS} bytes"
        )));
    }
    let signal = b
        .signal
        .map(|name| {
            JobSignal::from_name(&name).ok_or_else(|| {
                let names: Vec<&str> = JobSignal::ALL.iter().map(|s| s.as_str()).collect();
                ApiError::invalid(format!(
                    "signal {name:?} must be one of {}",
                    names.join(", ")
                ))
            })
        })
        .transpose()?;
    let view = view(b.view.as_deref())?;
    if view == JobView::Screen && b.offset.is_some() {
        return Err(ApiError::invalid(
            "a screen view shows the whole screen, so it takes no offset",
        ));
    }
    let request = WriteJob {
        job: job.to_owned(),
        chars,
        eof: b.eof.unwrap_or(false),
        signal,
        offset: b.offset.unwrap_or(0),
        yield_ms: yield_ms(b.yield_ms)?,
        max_output_tokens: max_output_tokens(b.max_output_tokens)?,
        view,
        withheld: Vec::new(),
    };
    if !valid_job_id(job) {
        return Err(ApiError::new(
            Code::NotFound,
            format!("{job:?} isn't a job id (j- and 24 lowercase hex characters)"),
        ));
    }
    Ok(request)
}

pub(crate) fn result_json(r: &JobResult) -> Value {
    json!({
        "job": r.job,
        "status": r.status.as_str(),
        "exit_code": r.exit_code,
        "timed_out": r.timed_out,
        "offset": r.offset,
        "next_offset": r.next_offset,
        "head": r.head,
        "tail": r.tail,
        "omitted": r.omitted.map(|(from, to)| json!({"from": from, "to": to})),
        "screen": r.screen.as_ref().map(|s| json!({
            "cols": s.cols,
            "rows": s.rows,
            "cursor": {"row": s.cursor_row, "col": s.cursor_col, "visible": s.cursor_visible},
            "alt_screen": s.alt_screen,
            "lines": s.lines,
        })),
        "withheld": r.withheld.iter().map(|&(from, to)| json!({"from": from, "to": to})).collect::<Vec<_>>(),
    })
}

/// Reads a sudo job's secret from the vault as the job starts: the secret
/// its `sudo_secret_ref` names, if it is bound to the session's target. Otherwise 404, the same
/// whether the name is unknown or bound elsewhere; a vault that can't be read is 500.
pub(crate) async fn resolve_secret(
    state: &AppState,
    agent: &Agent,
    run: &mut Run,
) -> Result<(), ApiError> {
    let Some(name) = &run.sudo_secret_ref else {
        return Ok(());
    };
    let secrets = state.keys.secrets_with(&agent.target, &[name]).await.map_err(|reason| {
        tracing::warn!(target = %agent.target, sudo_secret_ref = %name, %reason, "sudo secret unavailable");
        ApiError::new(
            Code::Internal,
            format!("the vault can't be read for target {:?}", agent.target),
        )
    })?;
    let Some(secret) = secrets.into_iter().find(|s| s.name == *name) else {
        return Err(ApiError::new(
            Code::NotFound,
            format!(
                "no secret {name:?} may be sent to target {:?}",
                agent.target
            ),
        ));
    };
    // Replaced since the session opened, with a value too short to mask in the job's output.
    if let Some(why) = crate::keys::unmaskable(&agent.target, std::slice::from_ref(&secret)) {
        return Err(ApiError::new(Code::AuthFailed, why));
    }
    run.job.sudo = Some(SudoJob {
        secret: Some(secret),
    });
    Ok(())
}

/// Runs an action in a task of its own, so that a client that goes away doesn't stop it
/// half-way.
pub(crate) async fn detached<T: Send + 'static>(
    what: &str,
    action: impl Future<Output = Result<T, ApiError>> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::spawn(action)
        .await
        .unwrap_or_else(|e| Err(ApiError::new(Code::Internal, format!("{what}: {e}"))))
}

/// The adapter's refusal of a job it doesn't know, which a job of another owner, run or target
/// gets too, byte for byte, so a refused id says nothing about whose it is.
pub(crate) fn unknown_job(job: &str) -> ApiError {
    ApiError::new(Code::NotFound, salsa_ipc::unknown_job_message(job))
}

/// Records the job `job` that `agent`'s session is about to start or queue: its target, its owner
/// and its run, before the request reaches the adapter.
/// A job whose record fails never starts. The records of this node's checks' jobs that ended
/// go in the same transaction.
async fn record_job(state: &AppState, agent: &Agent, job: &str) -> Result<(), ApiError> {
    let owner = salsa_control::jobs::JobOwner {
        job: job.to_owned(),
        target: agent.target.clone(),
        owner: agent.principal.clone(),
        run: agent.run.clone(),
        created_at: salsa_control::store::now(),
    };
    let ended = state.runs.ended.take();
    let forget = ended.clone();
    let recorded = state.db.run(move |s| s.record_job(&owner, &forget)).await;
    if recorded.is_err() {
        state.runs.ended.give_back(ended);
    }
    recorded.map_err(|e| {
        ApiError::store_or(&e, || {
            tracing::error!(job = %job, error = %format!("{e:#}"), "job not recorded");
            ApiError::new(
                Code::Internal,
                "the job's owner couldn't be recorded, so it wasn't started",
            )
        })
    })
}

/// Deletes the record of a job the adapter refused or failed to start. A
/// record that stays reads as a job that left no spool: `not_found`.
async fn forget_job(state: &AppState, job: &str) {
    let name = job.to_owned();
    if let Err(e) = state.db.run(move |s| s.forget_jobs(&[name])).await {
        tracing::error!(job = %job, error = %format!("{e:#}"), "a refused job's record not removed");
    }
}

/// Why a call that names a job was refused, the first that applies.
fn job_refusal(row: Option<&salsa_control::jobs::JobOwner>, agent: &Agent) -> Option<&'static str> {
    let Some(row) = row else {
        return Some("unknown");
    };
    if row.owner != agent.principal {
        Some("owner")
    } else if row.run != agent.run {
        Some("run")
    } else if row.target != agent.target {
        Some("target")
    } else {
        None
    }
}

/// The check of every call that names a job, after its arguments
/// validated and its session was found, before it takes a lane, is matched against remembered
/// calls or reaches the adapter: the job's record has the session's owner, which is the caller,
/// its run and its target. Otherwise it is the adapter's `not_found`, and `job refused`.
pub(crate) async fn check_job(state: &AppState, agent: &Agent, job: &str) -> Result<(), ApiError> {
    let name = job.to_owned();
    let row = state
        .db
        .run(move |s| s.job_owner(&name))
        .await
        .map_err(|e| {
            ApiError::store_or(&e, || {
                tracing::error!(error = %format!("{e:#}"), "reading a job's owner failed");
                ApiError::new(Code::Internal, "reading the job's owner failed")
            })
        })?;
    match job_refusal(row.as_ref(), agent) {
        None => Ok(()),
        Some(reason) => {
            tracing::warn!(
                job = %job,
                handle = %agent.handle,
                principal = %agent.principal,
                run = %agent.run,
                reason,
                "job refused"
            );
            Err(unknown_job(job))
        }
    }
}

/// Starts the job `request` describes on `agent`'s session, and logs `job started`. Its id is made
/// here and its owner recorded before the request reaches the adapter, so a job is in the store
/// before its command runs, and a server killed during the job's yield leaves it reachable;
/// a job the adapter refuses or fails to start leaves no record. Callers run it
/// [`detached`], so a client that goes away skips neither. `place`, its place in the agent's jobs
/// budget, is held until the adapter's `Running` count holds the job, or the run is answered
/// ([`Agent::run`]).
pub(crate) async fn start_job(
    state: &AppState,
    agent: &Agent,
    request: RunJob,
    justification: Option<&str>,
    place: crate::limits::Place,
) -> Result<JobResult, ApiError> {
    let secret_ref = request
        .sudo
        .as_ref()
        .and_then(|s| s.secret.as_ref())
        .map(|s| s.name.clone());
    let sudo = request.sudo.is_some();
    let cmd = request.cmd.clone();
    let tty = request.tty;
    let job = salsa_ipc::new_job_id();
    record_job(state, agent, &job).await?;
    let result = match agent.run(job.clone(), request, place).await {
        Sent::Done(Ok(result)) => crate::kills::job_answer(state, &agent.principal, result).await?,
        // The adapter refused the job or failed to start it.
        Sent::Done(Err(e)) => {
            forget_job(state, &job).await;
            return Err(e);
        }
        // A session that ended under the request may have started the job: its record stays.
        ended @ Sent::Ended => return ended.answer(),
    };
    // A tty job may be watched; one with none is never taken over.
    match tty {
        Some(size) => agent.note_tty_job(&result.job, &cmd, size),
        None if !matches!(result.status, JobStatus::Exited | JobStatus::Lost) => {
            agent.note_plain_job(&result.job);
        }
        None => {}
    }
    tracing::info!(
        job = %result.job,
        target = %agent.target,
        handle = %agent.handle,
        cmd = %cmd,
        justification = justification.unwrap_or(""),
        sudo,
        sudo_secret_ref = secret_ref.as_deref().unwrap_or(""),
        "job started"
    );
    Ok(result)
}

async fn run(
    state: &AppState,
    principal: &Principal,
    handle: &str,
    body: &[u8],
) -> Result<Response, ApiError> {
    let mut request = run_request(body)?;
    let (agent, _live) = live_agent(state, principal, UNNAMED, handle).await?;
    shell_session(&agent)?;
    agent.lease.admit(true)?;
    // The jobs budget, before the decision.
    let place = state.limits.run(&state.agents, principal.id())?;
    let asked = asked("shell_run", &agent, body).run(&request);
    crate::policy::rest_gate(state, principal, &asked).await?;
    resolve_secret(state, &agent, &mut request).await?;
    let state = state.clone();
    let result = detached("starting the job", async move {
        start_job(
            &state,
            &agent,
            request.job,
            request.justification.as_deref(),
            place,
        )
        .await
    })
    .await?;
    Ok((StatusCode::CREATED, Json(result_json(&result))).into_response())
}

async fn write(
    state: &AppState,
    principal: &Principal,
    handle: &str,
    job: &str,
    body: &[u8],
) -> Result<Response, ApiError> {
    let request = write_request(job, body)?;
    let (agent, _live) = live_agent(state, principal, UNNAMED, handle).await?;
    shell_session(&agent)?;
    agent.lease.admit(request.acts())?;
    check_job(state, &agent, job).await?;
    // A poll decides nothing.
    if request.acts() {
        let asked = asked("shell_write", &agent, body).write(&request);
        crate::policy::rest_gate(state, principal, &asked).await?;
    }
    let result = agent.call(JobRequest::Write(request)).await?;
    let result = crate::kills::job_answer(state, &agent.principal, result).await?;
    Ok((StatusCode::OK, Json(result_json(&result))).into_response())
}

// ---------------------------------------------------------------------------------------------
// Files

/// `fs_read`'s default and largest `limit`. At `/mcp`, where a model reads the answer, the default
/// is [`MODEL_READ_LIMIT`].
const DEFAULT_READ_LIMIT: u64 = 256 * 1024;
/// As much as a command's output has by default: about 5,000 tokens.
pub(crate) const MODEL_READ_LIMIT: u64 = 20_000;
const MAX_READ_LIMIT: u64 = 1024 * 1024;
/// The most bytes `fs_write`'s `content` may decode to.
const MAX_CONTENT: usize = 3 * 1024 * 1024;
/// The longest `content` under `encoding: "base64"`: [`MAX_CONTENT`] bytes, encoded.
const MAX_BASE64_CONTENT: usize = MAX_CONTENT / 3 * 4;
/// The longest `old_string` and `new_string`, in bytes.
const MAX_EDIT_STRING: usize = 1024 * 1024;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FsReadBody {
    path: String,
    offset: Option<u64>,
    limit: Option<u64>,
}

/// Never shows `content` or the edit strings.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FsWriteBody {
    path: String,
    if_match: String,
    content: Option<String>,
    encoding: Option<String>,
    edit: Option<EditBody>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditBody {
    old_string: String,
    new_string: String,
    replace_all: Option<bool>,
}

/// An absolute path of at most [`MAX_PATH`] bytes, with no NUL.
fn fs_path(path: &str) -> Result<(), ApiError> {
    if !path.starts_with('/') || path.len() > MAX_PATH {
        return Err(ApiError::invalid(format!(
            "path must be an absolute path of at most {MAX_PATH} bytes"
        )));
    }
    no_nul("path", path)
}

/// A validated `fs_read` body, with the defaults applied.
pub(crate) fn fs_read_request(body: &[u8]) -> Result<FsRead, ApiError> {
    let b: FsReadBody = parse(body, false)?;
    fs_path(&b.path)?;
    let limit = range("limit", b.limit, 0, MAX_READ_LIMIT, DEFAULT_READ_LIMIT)?;
    Ok(FsRead {
        path: b.path,
        offset: b.offset.unwrap_or(0),
        limit: limit as u32,
    })
}

/// A validated `fs_write` body.
pub(crate) fn fs_write_request(body: &[u8]) -> Result<FsWrite, ApiError> {
    let b: FsWriteBody = parse(body, false)?;
    fs_path(&b.path)?;
    let if_match = if b.if_match == "absent" {
        IfMatch::Absent
    } else {
        IfMatch::Sha256(parse_sha256(&b.if_match).ok_or_else(|| {
            ApiError::invalid(
                "if_match must be a sha256 as 64 lowercase hex characters, or \"absent\"",
            )
        })?)
    };
    let change = match (b.content, b.edit) {
        (Some(_), Some(_)) | (None, None) => {
            return Err(ApiError::invalid("give exactly one of content and edit"));
        }
        (Some(content), None) => FsChange::Content(match b.encoding.as_deref() {
            None | Some("utf-8") => {
                if content.len() > MAX_CONTENT {
                    return Err(ApiError::invalid(format!(
                        "content must be at most {MAX_CONTENT} bytes"
                    )));
                }
                content.into_bytes()
            }
            Some("base64") => {
                if content.len() > MAX_BASE64_CONTENT {
                    return Err(ApiError::invalid(format!(
                        "content must be at most {MAX_CONTENT} bytes once decoded"
                    )));
                }
                BASE64.decode(content.as_bytes()).map_err(|_| {
                    ApiError::invalid(
                        "content isn't valid base64 (RFC 4648 §4: canonical padding, no whitespace)",
                    )
                })?
            }
            Some(other) => {
                return Err(ApiError::invalid(format!(
                    "encoding {other:?} must be \"utf-8\" or \"base64\""
                )));
            }
        }),
        (None, Some(edit)) => {
            if b.encoding.is_some() {
                return Err(ApiError::invalid("encoding goes only with content"));
            }
            if if_match == IfMatch::Absent {
                return Err(ApiError::invalid(
                    "an edit needs the file's sha256 in if_match, not \"absent\": create a file with content",
                ));
            }
            if edit.old_string.is_empty() || edit.old_string.len() > MAX_EDIT_STRING {
                return Err(ApiError::invalid(format!(
                    "edit.old_string must be 1 to {MAX_EDIT_STRING} bytes"
                )));
            }
            if edit.new_string.len() > MAX_EDIT_STRING {
                return Err(ApiError::invalid(format!(
                    "edit.new_string must be at most {MAX_EDIT_STRING} bytes"
                )));
            }
            if edit.old_string == edit.new_string {
                return Err(ApiError::invalid(
                    "edit.old_string and edit.new_string are equal: no changes to make",
                ));
            }
            FsChange::Edit {
                old: edit.old_string,
                new: edit.new_string,
                replace_all: edit.replace_all.unwrap_or(false),
            }
        }
    };
    Ok(FsWrite {
        path: b.path,
        if_match,
        change,
    })
}

/// 64 lowercase hex characters.
pub(crate) fn parse_sha256(s: &str) -> Option<[u8; 32]> {
    let b = s.as_bytes();
    if b.len() != 64
        || !b
            .iter()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
    {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, pair) in b.chunks(2).enumerate() {
        out[i] = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

pub(crate) fn file_content_json(path: &str, c: &FileContent) -> Value {
    let (encoding, content) = match c.encoding {
        FsEncoding::Utf8 => ("utf-8", String::from_utf8_lossy(&c.data).into_owned()),
        FsEncoding::Base64 => ("base64", BASE64.encode(&c.data)),
    };
    json!({
        "path": path,
        "size": c.size,
        "sha256": c.sha256.map(|h| hex(&h)),
        "offset": c.offset,
        "next_offset": c.next_offset,
        "truncated": c.next_offset < c.size,
        "encoding": encoding,
        "content": content,
    })
}

pub(crate) fn file_written_json(path: &str, w: &FileWritten) -> Value {
    json!({
        "path": path,
        "size": w.size,
        "sha256": hex(&w.sha256),
        "created": w.created,
        "replacements": w.replacements,
    })
}

/// Reads the window `request` asks for: `file_content_json`.
pub(crate) async fn read_file(agent: &Agent, request: FsRead) -> Result<Value, ApiError> {
    let path = request.path.clone();
    match agent.fs(FsRequest::Read(request)).await? {
        FsResult::Read(c) => Ok(file_content_json(&path, &c)),
        FsResult::Written(_) => Err(ApiError::new(
            Code::Internal,
            "the adapter answered a read with a write",
        )),
    }
}

/// Makes the write `request` asks for, and logs `file written`: `file_written_json`.
pub(crate) async fn write_file(agent: &Agent, request: FsWrite) -> Result<Value, ApiError> {
    let path = request.path.clone();
    match agent.fs(FsRequest::Write(request)).await? {
        FsResult::Written(w) => {
            tracing::info!(
                handle = %agent.handle,
                target = %agent.target,
                path = %path,
                created = w.created,
                size = w.size,
                sha256 = %hex(&w.sha256),
                "file written"
            );
            Ok(file_written_json(&path, &w))
        }
        FsResult::Read(_) => Err(ApiError::new(
            Code::Internal,
            "the adapter answered a write with a read",
        )),
    }
}

async fn fs_read(
    state: &AppState,
    principal: &Principal,
    handle: &str,
    body: &[u8],
) -> Result<Response, ApiError> {
    let request = fs_read_request(body)?;
    let (agent, _live) = live_agent(state, principal, UNNAMED, handle).await?;
    shell_session(&agent)?;
    agent.lease.admit(false)?;
    let asked = asked("fs_read", &agent, body).file(Action::FileRead, &request.path);
    crate::policy::rest_gate(state, principal, &asked).await?;
    Ok((StatusCode::OK, Json(read_file(&agent, request).await?)).into_response())
}

async fn fs_write(
    state: &AppState,
    principal: &Principal,
    handle: &str,
    body: &[u8],
) -> Result<Response, ApiError> {
    let request = fs_write_request(body)?;
    let (agent, _live) = live_agent(state, principal, UNNAMED, handle).await?;
    shell_session(&agent)?;
    agent.lease.admit(true)?;
    let asked = asked("fs_write", &agent, body).file(Action::FileWrite, &request.path);
    crate::policy::rest_gate(state, principal, &asked).await?;
    Ok((StatusCode::OK, Json(write_file(&agent, request).await?)).into_response())
}

/// `POST /sessions/{handle}/observe`: the body's shape, the session (and
/// its kind), the decision, then the observation, its image (a PNG, or a JPEG) in `image.data`.
async fn observe(
    state: &AppState,
    principal: &Principal,
    handle: &str,
    body: &[u8],
) -> Result<Response, ApiError> {
    let request = crate::desktop::observe_request(body)?;
    let (agent, _live) = live_agent(state, principal, UNNAMED, handle).await?;
    let desk = desk_of(&agent)?;
    agent.lease.admit(false)?;
    let asked = asked("observe", &agent, body).observe();
    crate::policy::rest_gate(state, principal, &asked).await?;
    agent.touch();
    let seen = desk.observe(&request, crate::mcp::tools::MAX_WAIT).await?;
    Ok((StatusCode::OK, Json(seen.json(true))).into_response())
}

/// `POST /sessions/{handle}/act`: the body's shape, the session (and its
/// kind), each action's meaning, the decision, then the act. REST has no execute-once.
async fn act(
    state: &AppState,
    principal: &Principal,
    handle: &str,
    body: &[u8],
) -> Result<Response, ApiError> {
    let request = crate::desktop::act_request(body)?;
    // A vault secret is typed only once a person confirms it, which REST can't ask for.
    if request
        .actions
        .iter()
        .any(crate::desktop::Action::types_secret)
    {
        return Err(ApiError::new(
            Code::PolicyDenied,
            "type_secret types a vault secret only once a person confirms it, which only the MCP \
             tools can ask for",
        ));
    }
    let (agent, _live) = live_agent(state, principal, UNNAMED, handle).await?;
    let desk = desk_of(&agent)?;
    agent.lease.admit(true)?;
    let plan = desk.compile(&request, crate::mcp::tools::MAX_WAIT)?;
    // REST can't ask: an act with model_safety is held, so `policy_denied`.
    let window = crate::xwindow::of_agent(state, &agent, plan.start).await;
    let asked = asked("act", &agent, body)
        .act(&plan, request.justification.as_deref())
        .window(window)
        .safety(request.model_safety.as_deref());
    crate::policy::rest_gate(state, principal, &asked).await?;
    agent.touch();
    let redecide = crate::policy::ActRest::new(state, &agent, principal, &asked, &plan)
        .map(crate::policy::ActRest::boxed);
    let acted = desk
        .act_with(plan, request.ret, None, None, None, redecide, None, || {})
        .await?;
    Ok((StatusCode::OK, Json(acted.json(true))).into_response())
}

/// `POST /sessions/{handle}/wait`: MCP's `wait_event` with only the
/// handle. The body, the session, then a wait of up to `timeout_ms` (capped
/// at [`crate::mcp::tools::MAX_WAIT`]) while the lease isn't the agent's. Once it is:
/// `lease_returned`, the latest hand-back's summary, and on a desktop the screen then; else
/// `timeout`. Never refused by the lease, decided by no policy, and read-only. REST's acts take no
/// step: the lease's epoch and the new screen are its step.
async fn wait_event(
    state: &AppState,
    principal: &Principal,
    handle: &str,
    body: &[u8],
) -> Result<Response, ApiError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct WaitBody {
        timeout_ms: Option<u64>,
    }
    let b: WaitBody = parse(body, true)?;
    let timeout_ms = range("timeout_ms", b.timeout_ms, 0, 300_000, 10_000)?;
    let (agent, _live) = live_agent(state, principal, UNNAMED, handle).await?;
    agent.touch();
    let cap = crate::mcp::tools::MAX_WAIT;
    let until = tokio::time::Instant::now() + Duration::from_millis(timeout_ms).min(cap);
    let (view, summary) = agent.lease.wait_returned(until).await;
    let returned = view.state == salsa_proto::control::LeaseState::Agent;
    let seen = match (agent.desk(), returned) {
        (Some(desk), true) => Some(desk.observe(&Default::default(), cap).await?),
        _ => None,
    };
    let answer = json!({
        "event": if returned { "lease_returned" } else { "timeout" },
        "lease": view.json(),
        "human_activity": summary,
        // The session's newest request for a person, its state now.
        "request": agent.lease.newest_request().map(|r| r.brief()),
        "observation": seen.as_ref().map(|s| s.json(true)),
        "handle": agent.handle,
    });
    Ok((StatusCode::OK, Json(answer)).into_response())
}

/// `POST /sessions/{handle}/request-human`: MCP's `request_human`,
/// on any kind of session. The body, the session, then the
/// request: a new one pauses the session; an open one is answered again. While a person holds
/// the lease it is `control_revoked`. No policy decides it.
async fn request_human(
    state: &AppState,
    principal: &Principal,
    handle: &str,
    body: &[u8],
) -> Result<Response, ApiError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct HumanBody {
        kind: String,
        reason: String,
        timeout_ms: Option<Value>,
    }
    let b: HumanBody = parse(body, false)?;
    let kind = crate::mcp::tools::request_kind(&b.kind)?;
    let (reason, timeout_ms) = crate::mcp::tools::request_reason(b.reason, b.timeout_ms)?;
    let (agent, _live) = live_agent(state, principal, UNNAMED, handle).await?;
    // A call of the agent's, as MCP's is: it restarts the idle timer.
    agent.touch();
    let asked = agent
        .lease
        .request(principal.id(), kind, &reason, timeout_ms)
        .await?;
    let answer = json!({
        "handle": agent.handle,
        "request": asked.request.json(),
        "created": asked.created,
        "lease": asked.view.json(),
    });
    Ok((StatusCode::OK, Json(answer)).into_response())
}

/// `POST /sessions/{handle}/annotate`: MCP's `annotate`. The body,
/// the session (a desktop's), the marks on its screen, the decision, then the marks, which go to
/// the session's watchers. Not an act: whoever holds the lease, it draws.
async fn annotate(
    state: &AppState,
    principal: &Principal,
    handle: &str,
    body: &[u8],
) -> Result<Response, ApiError> {
    let request = crate::marks::annotate_request(body)?;
    let (agent, _live) = live_agent(state, principal, UNNAMED, handle).await?;
    let desk = desk_of(&agent)?;
    let placed = crate::marks::placed(&desk, &request)?;
    let asked = asked("annotate", &agent, body).annotate(&placed);
    crate::policy::rest_gate(state, principal, &asked).await?;
    agent.touch();
    let answer = crate::marks::put(&agent, placed, principal.id(), None).await;
    Ok((StatusCode::OK, Json(answer)).into_response())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use axum::Router;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use salsa_ipc::{FromAdapter, ToAdapter};

    use super::*;
    use crate::EdgeConfig;
    use crate::oauth::testing::TestAgent;

    const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";
    const HOST: &str = "127.0.0.1:8443";
    const H0: &str = "sh-000000000000000000000000";
    const J0: &str = "j-000000000000000000000000";

    /// A store call that failed because the store is away (its Postgres can't be reached) is 503
    /// `store_away`, retryable, in both forms, with words that say so; any other is `internal`.
    #[tokio::test]
    async fn a_store_that_is_away_is_store_away_not_internal() {
        let gone = salsa_control::store::Location::postgres(
            "postgres://salsa@%2Fnonexistent-salsa-dir/salsa",
            None,
            None,
        )
        .unwrap();
        let away = salsa_control::store::Store::open_at(&gone).unwrap_err();
        assert!(salsa_control::store::is_away(&away), "{away:#}");
        let e = ApiError::store_failed(away);
        assert_eq!(
            (e.code, e.code.status(), e.retryable()),
            (Code::StoreAway, StatusCode::SERVICE_UNAVAILABLE, true)
        );
        assert_eq!(e.message, STORE_AWAY);
        let response = e.clone().into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body: Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(
            body,
            json!({"error": {"code": "store_away", "message": STORE_AWAY, "retryable": true}})
        );
        let problem = e.response_as(Format::Problem);
        assert_eq!(problem.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body: Value =
            serde_json::from_slice(&problem.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(
            (&body["code"], &body["retryable"]),
            (&json!("store_away"), &json!(true))
        );
        // Another failure of the store stays internal.
        let other = ApiError::store_failed(anyhow::anyhow!("the disk is full"));
        assert_eq!((other.code, other.retryable()), (Code::Internal, false));
    }

    /// A store call that failed because the store was busy (another connection held a SQLite
    /// file's write lock past the busy timeout) is 503 `store_away` too, retryable: waiting works,
    /// and `internal` says not to.
    #[tokio::test]
    async fn a_busy_store_is_store_away_not_internal() {
        let dir = tempfile::tempdir().unwrap();
        let holder = salsa_control::Store::open(dir.path()).unwrap();
        let db = crate::db::Db::open_in(dir.path().to_path_buf()).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let waited = std::time::Instant::now();
        let busy = db
            .run(|s| s.grant("a@example.com", "role", 0))
            .await
            .unwrap_err();
        assert!(waited.elapsed() >= salsa_control::store::BUSY_TIMEOUT);
        assert!(salsa_control::store::is_busy(&busy), "{busy:#}");
        let e = ApiError::store_failed(busy);
        assert_eq!(
            (e.code, e.code.status(), e.retryable()),
            (Code::StoreAway, StatusCode::SERVICE_UNAVAILABLE, true)
        );
        assert_eq!(e.message, STORE_AWAY);
        // The lock given back, the same call works.
        holder.execute_batch("ROLLBACK").unwrap();
        db.run(|s| s.grant("a@example.com", "role", 0))
            .await
            .unwrap();
    }

    /// A dev router whose adapter program records that it ran, so a test can tell that no
    /// adapter started, and the dev principal with a token.
    async fn app(dir: &Path) -> (Router, TestAgent) {
        let marker = dir.join("adapter-ran");
        let program = dir.join("adapter");
        std::fs::write(
            &program,
            format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(
            &program,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        let targets = crate::config::Config::parse(
            &format!(
                "[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = 1\n\
                 user = \"u\"\nhost_key_sha256 = \"{PIN}\"\n"
            ),
            Path::new("/"),
        )
        .unwrap();
        let config = EdgeConfig {
            dev: true,
            targets,
            web_root: Some(dir.to_path_buf()),
            state_dir: dir.join("state"),
            ..EdgeConfig::default()
        };
        let supervisor = crate::supervisor::in_process(program).await;
        let mut state = crate::test_state(config, supervisor).await;
        let agent = TestAgent::dev(&mut state);
        (crate::http::router(state), agent)
    }

    /// A request's credentials.
    #[derive(Clone, Copy)]
    enum Auth<'a> {
        None,
        /// This `Authorization` value, and no proof.
        Header(&'a str),
        /// The agent's token, and a fresh proof for the request.
        Agent(&'a TestAgent),
    }

    struct Reply {
        status: StatusCode,
        body: Value,
    }

    /// A request, with `origin` when given: its response.
    async fn request(
        app: &Router,
        method: &str,
        uri: &str,
        auth: Auth<'_>,
        origin: Option<&str>,
        body: &str,
    ) -> axum::response::Response {
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", HOST);
        match auth {
            Auth::None => {}
            Auth::Header(value) => request = request.header("authorization", value),
            Auth::Agent(agent) => {
                for (name, value) in agent.headers(method, HOST, uri) {
                    request = request.header(name, value);
                }
            }
        }
        if let Some(origin) = origin {
            request = request.header("origin", origin);
        }
        app.clone()
            .oneshot(request.body(Body::from(body.to_owned())).unwrap())
            .await
            .unwrap()
    }

    async fn send(
        app: &Router,
        method: &str,
        uri: &str,
        auth: Auth<'_>,
        body: &str,
    ) -> axum::response::Response {
        request(app, method, uri, auth, None, body).await
    }

    /// A response's status, and its body as JSON (null if empty).
    async fn reply_of(uri: &str, response: axum::response::Response) -> Reply {
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| panic!("{uri}: not JSON: {}", String::from_utf8_lossy(&bytes)))
        };
        Reply { status, body }
    }

    async fn call(
        app: &Router,
        method: &str,
        uri: &str,
        auth: Auth<'_>,
        origin: Option<&str>,
        body: &str,
    ) -> Reply {
        reply_of(uri, request(app, method, uri, auth, origin, body).await).await
    }

    /// The envelope, exactly, with this code.
    fn envelope(reply: &Reply, status: u16, code: &str, retryable: bool) {
        assert_eq!(reply.status.as_u16(), status, "{}", reply.body);
        let Value::Object(top) = &reply.body else {
            panic!("{}", reply.body)
        };
        assert_eq!(top.keys().collect::<Vec<_>>(), ["error"], "{}", reply.body);
        let error = &top["error"];
        let mut keys: Vec<_> = error.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["code", "message", "retryable"]);
        assert_eq!(error["code"], code, "{}", reply.body);
        assert_eq!(error["retryable"], retryable);
        assert!(!error["message"].as_str().unwrap().is_empty());
    }

    /// A stand-in adapter that logs every datagram it receives to `received.log`, as hex, one per
    /// line, and answers an `OpenExec` with `Opened`. Returns its path and the log's.
    fn recording_adapter(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
        let python = salsa_devkit::testenv::which("python3").expect("python3 is in the dev shell");
        let log = dir.join("received.log");
        let script = dir.join("recording-adapter");
        std::fs::write(
            &script,
            format!(
                "#!{python} -I\n\
                 import socket\n\
                 ipc = socket.socket(fileno=3)\n\
                 ipc.send(bytes([0, {version}]))\n\
                 while True:\n\
                 \x20   datagram = ipc.recv(65536)\n\
                 \x20   if not datagram:\n\
                 \x20       break\n\
                 \x20   with open({log:?}, 'a') as f:\n\
                 \x20       f.write(datagram.hex() + '\\n')\n\
                 \x20   if datagram[:2] == bytes([0, {open_exec}]):\n\
                 \x20       ipc.send(bytes([0, {opened}]))\n",
                python = python.display(),
                version = salsa_ipc::IPC_VERSION,
                open_exec = salsa_ipc::tag::<ToAdapter>("OpenExec"),
                opened = salsa_ipc::tag::<FromAdapter>("Opened"),
                log = log.display().to_string(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        (script, log)
    }

    /// The messages a recording adapter received, decoded, hellos left out.
    async fn received(log: &Path) -> Vec<ToAdapter> {
        let text = std::fs::read_to_string(log).unwrap_or_default();
        let (ours, theirs) = salsa_ipc::IpcSocket::pair().unwrap();
        let theirs = salsa_ipc::IpcSocket::from_owned(theirs).unwrap();
        let mut messages = Vec::new();
        for line in text.lines() {
            let bytes: Vec<u8> = (0..line.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&line[i..i + 2], 16).unwrap())
                .collect();
            if bytes == [0, salsa_ipc::IPC_VERSION as u8] {
                continue;
            }
            ours.send_datagram(&bytes).await.unwrap();
            messages.push(theirs.recv::<ToAdapter>().await.unwrap().unwrap());
        }
        messages
    }

    /// Waits up to 10 s for a received message that `pick` picks.
    async fn wait_for<T>(log: &Path, pick: impl Fn(ToAdapter) -> Option<T>) -> T {
        let start = std::time::Instant::now();
        loop {
            if let Some(found) = received(log).await.into_iter().rev().find_map(&pick) {
                return found;
            }
            assert!(
                start.elapsed() < std::time::Duration::from_secs(10),
                "the adapter never received it: {:?}",
                received(log).await
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    /// The file, beside an [`exec_adapter`]'s log, of when each `OpenExec` reached an adapter: a
    /// line an open, the Unix time in nanoseconds.
    const OPENS: &str = "opens.log";

    /// A stand-in exec adapter: it logs every datagram as [`recording_adapter`] does, answers
    /// `OpenExec` with `Opened` (noting when it came in [`OPENS`]), every job request with
    /// `RecordingBehind` ("held") and every file request with `PermissionDenied` ("no"): at once,
    /// or after 3.5 s for a job request that says `slow`.
    fn exec_adapter(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
        let python = salsa_devkit::testenv::which("python3").expect("python3 is in the dev shell");
        let log = dir.join("received.log");
        let script = dir.join("exec-adapter");
        std::fs::write(
            &script,
            format!(
                "#!{python} -I\n\
                 import socket, threading, time\n\
                 ipc = socket.socket(fileno=3)\n\
                 ipc.send(bytes([0, {version}]))\n\
                 def varint(b, i):\n\
                 \x20   n = shift = 0\n\
                 \x20   while True:\n\
                 \x20       x = b[i]; i += 1; n |= (x & 0x7f) << shift; shift += 7\n\
                 \x20       if x < 0x80: return n\n\
                 def enc(n):\n\
                 \x20   out = bytearray()\n\
                 \x20   while True:\n\
                 \x20       x = n & 0x7f; n >>= 7\n\
                 \x20       if n: out.append(x | 0x80)\n\
                 \x20       else: out.append(x); return bytes(out)\n\
                 def answer(variant, rid, code, text):\n\
                 \x20   ipc.send(bytes([0, variant]) + enc(rid) + bytes([1, code]) + enc(len(text)) + text)\n\
                 while True:\n\
                 \x20   datagram = ipc.recv(65536)\n\
                 \x20   if not datagram:\n\
                 \x20       break\n\
                 \x20   with open({log:?}, 'a') as f:\n\
                 \x20       f.write(datagram.hex() + '\\n')\n\
                 \x20   if datagram == bytes([0, {version}]):\n\
                 \x20       continue\n\
                 \x20   if datagram[:2] == bytes([0, {open_exec}]):\n\
                 \x20       with open({opens:?}, 'a') as f:\n\
                 \x20           f.write(str(time.time_ns()) + '\\n')\n\
                 \x20       ipc.send(bytes([0, {opened}]))\n\
                 \x20   elif datagram[:2] == bytes([0, {job}]):\n\
                 \x20       wait = 3.5 if b'slow' in datagram else 0\n\
                 \x20       threading.Timer(wait, answer, ({job_reply}, varint(datagram, 2), 6, b'held')).start()\n\
                 \x20   elif datagram[:2] == bytes([0, {fs}]):\n\
                 \x20       answer({fs_reply}, varint(datagram, 2), 5, b'no')\n",
                python = python.display(),
                version = salsa_ipc::IPC_VERSION,
                open_exec = salsa_ipc::tag::<ToAdapter>("OpenExec"),
                opened = salsa_ipc::tag::<FromAdapter>("Opened"),
                job = salsa_ipc::tag::<ToAdapter>("Job"),
                job_reply = salsa_ipc::tag::<FromAdapter>("Job"),
                fs = salsa_ipc::tag::<ToAdapter>("Fs"),
                fs_reply = salsa_ipc::tag::<FromAdapter>("Fs"),
                log = log.display().to_string(),
                opens = dir.join(OPENS).display().to_string(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        (script, log)
    }

    /// A dev router on [`exec_adapter`]s, the dev principal, and the adapters' log.
    async fn exec_app(dir: &Path) -> (Router, TestAgent, std::path::PathBuf) {
        let (state, agent, log) = exec_state(dir, "").await;
        (crate::http::router(state), agent, log)
    }

    /// [`exec_app`]'s state, its config with `more` after its target.
    async fn exec_state(dir: &Path, more: &str) -> (AppState, TestAgent, std::path::PathBuf) {
        let (program, log) = exec_adapter(dir);
        let targets = crate::config::Config::parse(
            &format!(
                "[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = 1\n\
                 user = \"u\"\nhost_key_sha256 = \"{PIN}\"\n{more}"
            ),
            Path::new("/"),
        )
        .unwrap();
        let config = EdgeConfig {
            dev: true,
            targets,
            web_root: Some(dir.to_path_buf()),
            state_dir: dir.join("state"),
            ..EdgeConfig::default()
        };
        let supervisor = crate::supervisor::in_process(program).await;
        let mut state = crate::test_state(config, supervisor).await;
        let agent = TestAgent::dev(&mut state);
        (state, agent, log)
    }

    /// An MCP `tools/call` of `tool` with `arguments`, its request id `id`, and a progress token
    /// when `progress`: the request body sent, and the response.
    async fn mcp_call(
        app: &Router,
        agent: &TestAgent,
        id: Value,
        tool: &str,
        arguments: Value,
        progress: bool,
    ) -> (String, axum::response::Response) {
        let meta = if progress {
            json!({"progressToken": "p-1"})
        } else {
            json!({})
        };
        mcp_call_with(app, agent, id, tool, arguments, meta).await
    }

    /// [`mcp_call`], with `more` in its `params._meta` beside what every request's has.
    async fn mcp_call_with(
        app: &Router,
        agent: &TestAgent,
        id: Value,
        tool: &str,
        arguments: Value,
        more: Value,
    ) -> (String, axum::response::Response) {
        let mut meta = json!({
            "io.modelcontextprotocol/protocolVersion": crate::mcp::VERSION,
            "salsa/structuredContent": true, "io.modelcontextprotocol/clientCapabilities": {},
        });
        for (key, value) in more.as_object().unwrap() {
            meta[key] = value.clone();
        }
        let body = json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": tool, "arguments": arguments, "_meta": meta}})
        .to_string();
        let mut request = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header("host", HOST)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", crate::mcp::VERSION)
            .header("mcp-method", "tools/call")
            .header("mcp-name", tool);
        if let Some(handle) = arguments.get("handle").and_then(Value::as_str) {
            request = request.header("mcp-param-handle", handle);
        }
        for (name, value) in agent.headers("POST", HOST, "/mcp") {
            request = request.header(name, value);
        }
        let response = app
            .clone()
            .oneshot(request.body(Body::from(body.clone())).unwrap())
            .await
            .unwrap();
        (body, response)
    }

    /// A recorded call, from the `Record` messages an adapter received.
    #[derive(Debug, Default)]
    struct Recorded {
        head: Value,
        request: Vec<u8>,
        reply: Vec<u8>,
        end: Value,
    }

    /// The calls in the `Record` messages, in the order of their `call` records, with where each
    /// call record came among `messages`.
    fn recorded_calls(messages: &[ToAdapter]) -> Vec<(usize, Recorded)> {
        let mut calls: Vec<(usize, Recorded)> = Vec::new();
        fn at(calls: &mut [(usize, Recorded)], n: u64) -> &mut Recorded {
            let i = calls
                .iter()
                .position(|(_, c)| c.head["call"] == n)
                .unwrap_or_else(|| panic!("records of call {n} before its call record"));
            &mut calls[i].1
        }
        for (i, m) in messages.iter().enumerate() {
            let ToAdapter::Record { kind, payload } = m else {
                continue;
            };
            match *kind {
                salsa_rec::kind::CALL => {
                    let head: Value = serde_json::from_slice(payload).unwrap();
                    calls.push((
                        i,
                        Recorded {
                            head,
                            ..Recorded::default()
                        },
                    ));
                }
                salsa_rec::kind::REQUEST | salsa_rec::kind::REPLY_DATA => {
                    let n = u64::from_be_bytes(payload[..8].try_into().unwrap());
                    let call = at(&mut calls, n);
                    let into = if *kind == salsa_rec::kind::REQUEST {
                        &mut call.request
                    } else {
                        &mut call.reply
                    };
                    into.extend_from_slice(&payload[8..]);
                }
                salsa_rec::kind::REPLY => {
                    let end: Value = serde_json::from_slice(payload).unwrap();
                    let n = end["call"].as_u64().unwrap();
                    at(&mut calls, n).end = end;
                }
                other => panic!("the edge sent a record of kind {other}"),
            }
        }
        calls
    }

    /// A client that doesn't ask for `structuredContent` gets the text alone, as JSON and as a
    /// stream, and the recording has the whole answer.
    #[tokio::test]
    async fn an_mcp_answer_has_its_structured_part_only_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let (app, agent, log) = exec_app(dir.path()).await;
        let mut sent = Vec::new();
        for (n, asks, progress) in [
            (1, true, false),
            (2, false, false),
            (3, false, true),
            (4, true, true),
        ] {
            let mut more = json!({"salsa/structuredContent": asks});
            if progress {
                more["progressToken"] = "p".into();
            }
            let open = json!({"target": "dev-ssh", "open_key": "k"});
            let (_, response) =
                mcp_call_with(&app, &agent, json!(n), "session_open", open, more).await;
            let reply = response.into_body().collect().await.unwrap().to_bytes();
            sent.push((asks, message_of(&reply)));
        }
        let start = std::time::Instant::now();
        let calls = loop {
            let calls = recorded_calls(&received(&log).await);
            if calls.len() == sent.len() && calls.iter().all(|(_, c)| !c.end.is_null()) {
                break calls;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(10));
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        for ((asks, got), (_, call)) in sent.iter().zip(&calls) {
            let mut whole = message_of(&call.reply);
            assert_eq!(call.end["bytes"], call.reply.len());
            let handle = whole["result"]["structuredContent"]["handle"].clone();
            assert!(handle.is_string(), "{whole}");
            let line = got["result"]["content"][0]["text"].as_str().unwrap();
            assert!(line.starts_with(&format!("handle={} ", handle.as_str().unwrap())));
            if !asks {
                let result = whole["result"].as_object_mut().unwrap();
                result.shift_remove("structuredContent");
            }
            assert_eq!(got, &whole);
        }
    }

    /// The JSON-RPC response in a reply: its body, or its stream's last event.
    fn message_of(reply: &[u8]) -> Value {
        let text = std::str::from_utf8(reply).unwrap();
        let last = text.trim_end().rsplit("data: ").next().unwrap();
        serde_json::from_str(last).unwrap()
    }

    #[tokio::test]
    async fn agent_calls_are_recorded_byte_exact() {
        let dir = tempfile::tempdir().unwrap();
        let (app, agent, log) = exec_app(dir.path()).await;
        let traceparent = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";
        // Each call: what the client sent and got, to compare with the recording.
        let mut sent: Vec<(&str, String, Vec<u8>, u16)> = Vec::new();
        async fn bytes_of(response: axum::response::Response) -> (u16, Vec<u8>) {
            let status = response.status().as_u16();
            (
                status,
                response
                    .into_body()
                    .collect()
                    .await
                    .unwrap()
                    .to_bytes()
                    .to_vec(),
            )
        }

        // REST: the open (call 1), a run (with a traceparent), a run that fails validation, a
        // file read; one with an unknown handle, which isn't recorded.
        let open = r#"{"target": "dev-ssh", "open_key": "k"}"#;
        let (status, reply) =
            bytes_of(send(&app, "POST", "/api/v1/sessions", Auth::Agent(&agent), open).await).await;
        assert_eq!(status, 201);
        let h = serde_json::from_slice::<Value>(&reply).unwrap()["handle"]
            .as_str()
            .unwrap()
            .to_owned();
        sent.push(("session_open", open.into(), reply, status));
        let jobs = format!("/api/v1/sessions/{h}/jobs");
        let run = r#"{"cmd": "echo hi"}"#;
        let mut request = Request::builder()
            .method("POST")
            .uri(&jobs)
            .header("host", HOST)
            .header("traceparent", traceparent);
        for (name, value) in agent.headers("POST", HOST, &jobs) {
            request = request.header(name, value);
        }
        let response = app
            .clone()
            .oneshot(request.body(Body::from(run)).unwrap())
            .await
            .unwrap();
        let (status, reply) = bytes_of(response).await;
        assert_eq!(status, 503, "{}", String::from_utf8_lossy(&reply));
        sent.push(("shell_run", run.into(), reply, status));
        let bad = r#"{"bogus": 1}"#;
        let (status, reply) =
            bytes_of(send(&app, "POST", &jobs, Auth::Agent(&agent), bad).await).await;
        assert_eq!(status, 400);
        sent.push(("shell_run", bad.into(), reply, status));
        let unknown = format!("/api/v1/sessions/{H0}/jobs");
        let (status, _) =
            bytes_of(send(&app, "POST", &unknown, Auth::Agent(&agent), run).await).await;
        assert_eq!(status, 410);
        let read = r#"{"path": "/home/u/notes.txt"}"#;
        let fs_read = format!("/api/v1/sessions/{h}/fs/read");
        let (status, reply) =
            bytes_of(send(&app, "POST", &fs_read, Auth::Agent(&agent), read).await).await;
        assert_eq!(status, 403);
        sent.push(("fs_read", read.into(), reply, status));

        // MCP: a run answered as SSE, with a progress notification first; a run whose client
        // goes away after its first progress notification; an unknown handle; then the close.
        let (body, response) = mcp_call(
            &app,
            &agent,
            json!("r-1"),
            "shell_run",
            json!({"handle": h, "cmd": "slow one", "run_id": "lane-a"}),
            true,
        )
        .await;
        let (status, reply) = bytes_of(response).await;
        let text = String::from_utf8_lossy(&reply).into_owned();
        assert!(text.contains("notifications/progress"), "{text}");
        assert!(text.contains("recording_behind"), "{text}");
        sent.push(("shell_run", body, reply, status));
        let (body, response) = mcp_call(
            &app,
            &agent,
            json!(9),
            "shell_run",
            json!({"handle": h, "cmd": "slow two", "run_id": "lane-b"}),
            true,
        )
        .await;
        let mut stream = response.into_body();
        let first = stream.frame().await.unwrap().unwrap().into_data().unwrap();
        assert!(String::from_utf8_lossy(&first).contains("notifications/progress"));
        drop(stream);
        sent.push(("shell_run", body, first.to_vec(), 0));
        let (_, response) = mcp_call(
            &app,
            &agent,
            json!(10),
            "session_close",
            json!({"handle": H0}),
            false,
        )
        .await;
        let (status, reply) = bytes_of(response).await;
        assert!(String::from_utf8_lossy(&reply).contains("session_expired"));
        assert_eq!(status, 200);
        let (body, response) = mcp_call(
            &app,
            &agent,
            json!(11),
            "session_close",
            json!({"handle": h}),
            false,
        )
        .await;
        let (status, reply) = bytes_of(response).await;
        assert_eq!(status, 200);
        sent.push(("session_close", body, reply, status));

        // The close's reply is recorded before the adapter is shut down.
        let messages = {
            let start = std::time::Instant::now();
            loop {
                let messages = received(&log).await;
                if matches!(messages.last(), Some(ToAdapter::Shutdown)) {
                    break messages;
                }
                assert!(
                    start.elapsed() < std::time::Duration::from_secs(10),
                    "no Shutdown: {messages:?}"
                );
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        };
        let calls = recorded_calls(&messages);
        assert_eq!(calls.len(), sent.len(), "{calls:#?}");
        let n = messages.len();
        assert!(
            matches!(&messages[n - 2], ToAdapter::Record { kind: salsa_rec::kind::REPLY, payload }
                if serde_json::from_slice::<Value>(payload).unwrap()["call"] == sent.len()),
            "the close's reply right before Shutdown: {:?}",
            &messages[n - 3..]
        );
        for (i, ((_, call), (tool, request, reply, status))) in calls.iter().zip(&sent).enumerate()
        {
            let number = i as u64 + 1;
            let head = &call.head;
            let keys: Vec<&String> = head.as_object().unwrap().keys().collect();
            assert_eq!(
                keys,
                [
                    "call",
                    "api",
                    "method",
                    "path",
                    "tool",
                    "rpc_id",
                    "run_id",
                    "traceparent",
                    "bytes"
                ]
            );
            assert_eq!(head["call"], number, "{head}");
            assert_eq!(head["tool"], *tool, "{head}");
            assert_eq!(head["method"], "POST", "{head}");
            assert_eq!(head["bytes"], request.len(), "{head}");
            assert_eq!(call.request, request.as_bytes(), "call {number}'s request");
            if *status == 0 {
                // The client went away: what it got is where the recording's reply begins.
                assert!(call.reply.starts_with(reply), "call {number}'s reply");
                assert_eq!(call.end["complete"], false, "{}", call.end);
                assert_eq!(call.end["bytes"], call.reply.len());
                continue;
            }
            assert_eq!(call.reply, *reply, "call {number}'s reply");
            assert_eq!(call.end["status"], *status, "{}", call.end);
            assert_eq!(call.end["bytes"], reply.len(), "{}", call.end);
            assert_eq!(call.end["complete"], true, "{}", call.end);
        }
        let head = |i: usize| &calls[i].1.head;
        assert_eq!(
            (head(0)["api"].as_str(), head(0)["path"].as_str()),
            (Some("rest"), Some("/api/v1/sessions"))
        );
        assert_eq!(head(1)["traceparent"], traceparent);
        assert_eq!(head(1)["path"], jobs);
        assert_eq!(head(1)["rpc_id"], Value::Null);
        assert_eq!(head(2)["traceparent"], Value::Null);
        assert_eq!(
            (head(4)["api"].as_str(), head(4)["path"].as_str()),
            (Some("mcp"), Some("/mcp"))
        );
        assert_eq!(
            (head(4)["rpc_id"].clone(), head(4)["run_id"].clone()),
            (json!("r-1"), json!("lane-a"))
        );
        assert_eq!(head(5)["rpc_id"], 9);
        assert_eq!(calls[4].1.end["content_type"], "text/event-stream");
        assert_eq!(calls[0].1.end["content_type"], "application/json");
        // A call's records come before its job request.
        let first_job = messages
            .iter()
            .position(|m| matches!(m, ToAdapter::Job { .. }))
            .expect("a job request reached the adapter");
        assert!(calls[1].0 < first_job);
        // No header but traceparent and Content-Type: no Authorization, DPoP or token.
        for m in &messages {
            if let ToAdapter::Record { payload, .. } = m {
                let text = String::from_utf8_lossy(payload);
                assert!(
                    !text.contains(&agent.token) && !text.contains("DPoP"),
                    "{text}"
                );
            }
        }
    }

    /// With `[telemetry]`, every recorded call is one `execute_tool` span: a child of the
    /// caller's span when it came with a sampled trace context, else a root in its run's or its
    /// session's trace; a failed one says Salsa's error code; none says what the call carried.
    #[tokio::test]
    async fn agent_calls_are_execute_tool_spans() {
        use sha2::{Digest, Sha256};
        let dir = tempfile::tempdir().unwrap();
        let telemetry = "[telemetry]\notlp = \"https://127.0.0.1:9\"\n";
        let (state, agent, _log) = exec_state(dir.path(), telemetry).await;
        // The exporter isn't started: the spans wait in its queue.
        let queue = state.telemetry.as_ref().unwrap().spans.clone();
        let app = crate::http::router(state);
        let (trace, parent) = ("0af7651916cd43dd8448eb211c80319c", "b7ad6b7169203331");
        let (meta_trace, meta_parent) = ("4bf92f3577b34da6a3ce929d0e0e4736", "00f067aa0ba902b7");
        let rest = |uri: String, body: &'static str, traceparent: Option<String>| {
            let mut request = Request::builder()
                .method("POST")
                .uri(&uri)
                .header("host", HOST);
            if let Some(traceparent) = traceparent {
                request = request.header("traceparent", traceparent);
            }
            for (name, value) in agent.headers("POST", HOST, &uri) {
                request = request.header(name, value);
            }
            let app = app.clone();
            async move {
                let response = app
                    .oneshot(request.body(Body::from(body)).unwrap())
                    .await
                    .unwrap();
                let status = response.status().as_u16();
                let bytes = response.into_body().collect().await.unwrap().to_bytes();
                (status, serde_json::from_slice::<Value>(&bytes).unwrap())
            }
        };

        // REST: the open; a run its caller traced; one its caller traced but didn't sample; one
        // whose traceparent is no trace context.
        let now = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        };
        let open = r#"{"target": "dev-ssh"}"#;
        let rest_sent = now();
        let (status, opened) = rest("/api/v1/sessions".into(), open, None).await;
        assert_eq!(status, 201, "{opened}");
        let h = opened["handle"].as_str().unwrap().to_owned();
        let jobs = format!("/api/v1/sessions/{h}/jobs");
        let run = r#"{"cmd": "echo hi"}"#;
        for traceparent in [
            format!("00-{trace}-{parent}-01"),
            format!("00-{trace}-{parent}-00"),
            "not-a-trace-context".to_owned(),
        ] {
            let (status, _) = rest(jobs.clone(), run, Some(traceparent)).await;
            assert_eq!(status, 503);
        }
        // MCP: a run traced as MCP carries it, in `params._meta`, with a `run_id` and a string
        // id; one answered as SSE whose client goes after its first progress notification.
        let (_, response) = mcp_call_with(
            &app,
            &agent,
            json!("r-1"),
            "shell_run",
            json!({"handle": h, "cmd": "echo hi", "run_id": "lane-a"}),
            json!({"traceparent": format!("00-{meta_trace}-{meta_parent}-01")}),
        )
        .await;
        let reply = response.into_body().collect().await.unwrap().to_bytes();
        assert!(String::from_utf8_lossy(&reply).contains("recording_behind"));
        let (_, response) = mcp_call(
            &app,
            &agent,
            json!(9),
            "shell_run",
            json!({"handle": h, "cmd": "slow two"}),
            true,
        )
        .await;
        let mut stream = response.into_body();
        stream.frame().await.unwrap().unwrap();
        drop(stream);
        // A named run: its open and a call on another of its lanes.
        let mcp_sent = now();
        let (_, response) = mcp_call(
            &app,
            &agent,
            json!(10),
            "session_open",
            json!({"target": "dev-ssh", "open_key": "k", "run_id": "nightly/a"}),
            false,
        )
        .await;
        let reply = response.into_body().collect().await.unwrap().to_bytes();
        let opened: Value = serde_json::from_slice(&reply).unwrap();
        let h2 = opened["result"]["structuredContent"]["handle"]
            .as_str()
            .unwrap_or_else(|| panic!("no handle in {opened}"))
            .to_owned();
        for (id, tool, arguments) in [
            (
                json!("i".repeat(128)),
                "shell_run",
                json!({"handle": h2, "cmd": "echo hi", "run_id": "nightly/b"}),
            ),
            // An id longer than a span says.
            (
                json!("i".repeat(129)),
                "session_close",
                json!({"handle": h}),
            ),
        ] {
            let (_, response) = mcp_call(&app, &agent, id, tool, arguments, false).await;
            response.into_body().collect().await.unwrap();
        }

        let (_, spans) = queue.oldest().expect("spans wait");
        // One span a call, in the order their replies ended, but the call nobody sampled: its
        // number, 3, is the recording's alone.
        let summary: Vec<(Value, Value, Value, Value, Value)> = spans
            .iter()
            .map(|s| {
                (
                    s["name"].clone(),
                    attribute(s, "salsa.call"),
                    attribute(s, "salsa.call.outcome"),
                    attribute(s, "error.type"),
                    s["status"]["code"].clone(),
                )
            })
            .collect();
        let row = |name: &str, call: &str, outcome: &str, error: Option<&str>| {
            (
                json!(name),
                json!(call),
                json!(outcome),
                error.map_or(Value::Null, Value::from),
                error.map_or(Value::Null, |_| json!(2)),
            )
        };
        assert_eq!(
            summary,
            [
                row("execute_tool session_open", "1", "complete", None),
                row(
                    "execute_tool shell_run",
                    "2",
                    "error",
                    Some("recording_behind")
                ),
                row(
                    "execute_tool shell_run",
                    "4",
                    "error",
                    Some("recording_behind")
                ),
                row(
                    "execute_tool shell_run",
                    "5",
                    "error",
                    Some("recording_behind")
                ),
                row(
                    "execute_tool shell_run",
                    "6",
                    "incomplete",
                    Some("incomplete")
                ),
                row("execute_tool session_open", "1", "complete", None),
                row(
                    "execute_tool shell_run",
                    "2",
                    "error",
                    Some("recording_behind")
                ),
                row("execute_tool session_close", "7", "complete", None),
            ],
            "{spans:#?}"
        );
        let hex16 = |of: String| salsa_ipc::hex(&Sha256::digest(of)[..16]);
        let mut ids = std::collections::HashSet::new();
        for span in &spans {
            assert_eq!(span["kind"], 2, "{span}");
            assert_eq!(attribute(span, "gen_ai.operation.name"), "execute_tool");
            assert_eq!(
                span["name"],
                format!(
                    "execute_tool {}",
                    attribute(span, "gen_ai.tool.name").as_str().unwrap()
                )
            );
            assert_eq!(attribute(span, "salsa.target"), "dev-ssh");
            let nanos = |key: &str| span[key].as_str().unwrap().parse::<u128>().unwrap();
            assert!(nanos("startTimeUnixNano") <= nanos("endTimeUnixNano"));
            let id = span["spanId"].as_str().unwrap();
            assert!(id.len() == 16 && ids.insert(id.to_owned()), "{span}");
        }
        // An open's span is the open's whole time, REST's and MCP's: it starts when the request
        // arrives, before the adapter is asked to open, not once the session is open.
        let opens = std::fs::read_to_string(dir.path().join(OPENS)).unwrap();
        let opens: Vec<u128> = opens.lines().map(|at| at.parse().unwrap()).collect();
        assert_eq!(opens.len(), 2, "an adapter a session");
        for (i, sent, asked) in [(0, rest_sent, opens[0]), (5, mcp_sent, opens[1])] {
            let start: u128 = spans[i]["startTimeUnixNano"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap();
            assert!(
                sent <= start && start <= asked,
                "sent {sent}, the adapter asked to open at {asked}: {}",
                spans[i]
            );
        }
        // The caller's trace: its span is the parent, and remote; MCP's `_meta` carries one too.
        assert_eq!(
            (&spans[1]["traceId"], &spans[1]["parentSpanId"]),
            (&json!(trace), &json!(parent))
        );
        assert_eq!(spans[1]["flags"], 0x301);
        assert_eq!(
            (&spans[3]["traceId"], &spans[3]["parentSpanId"]),
            (&json!(meta_trace), &json!(meta_parent))
        );
        // No trace context: the session's trace, its spans roots.
        let session = attribute(&spans[0], "salsa.session.id");
        let session_trace = hex16(format!("salsa session\0{}", session.as_str().unwrap()));
        for i in [0, 2, 4, 7] {
            assert_eq!(spans[i]["traceId"], session_trace, "{}", spans[i]);
            assert_eq!(spans[i]["parentSpanId"], Value::Null);
            assert_eq!(spans[i]["flags"], 0x101);
            assert_eq!(attribute(&spans[i], "salsa.session.id"), session);
            assert_eq!(attribute(&spans[i], "gen_ai.conversation.id"), Value::Null);
        }
        // A named run's calls are one trace, whatever their lanes.
        let principal = attribute(&spans[5], "salsa.principal.id");
        let run_trace = hex16(format!(
            "salsa run\0{}\0nightly",
            principal.as_str().unwrap()
        ));
        for (i, lane) in [(5, "nightly/a"), (6, "nightly/b")] {
            assert_eq!(spans[i]["traceId"], run_trace, "{}", spans[i]);
            assert_eq!(attribute(&spans[i], "gen_ai.conversation.id"), "nightly");
            assert_eq!(attribute(&spans[i], "salsa.run.id"), lane);
            assert_ne!(attribute(&spans[i], "salsa.session.id"), session);
        }
        // REST's says its HTTP status; MCP's its method and request id, a string's or a number's.
        assert_eq!(attribute(&spans[0], "salsa.api"), "rest");
        assert_eq!(attribute(&spans[0], "http.response.status_code"), "201");
        assert_eq!(attribute(&spans[1], "http.response.status_code"), "503");
        assert_eq!(attribute(&spans[0], "mcp.method.name"), Value::Null);
        assert_eq!(attribute(&spans[3], "salsa.api"), "mcp");
        assert_eq!(attribute(&spans[3], "mcp.method.name"), "tools/call");
        assert_eq!(attribute(&spans[3], "jsonrpc.request.id"), "r-1");
        assert_eq!(attribute(&spans[3], "salsa.run.id"), "lane-a");
        assert_eq!(
            attribute(&spans[3], "http.response.status_code"),
            Value::Null
        );
        assert_eq!(attribute(&spans[4], "jsonrpc.request.id"), "9");
        // A caller's id of up to 128 bytes, and none of a longer one.
        assert_eq!(attribute(&spans[6], "jsonrpc.request.id"), "i".repeat(128));
        assert_eq!(attribute(&spans[7], "jsonrpc.request.id"), Value::Null);
        // Nothing a call carried: no argument, no result or error message, no handle, no
        // credential.
        let text = Value::from(spans).to_string();
        for private in ["echo hi", "slow two", "held", &h, &h2, &agent.token, "DPoP"] {
            assert!(!text.contains(private), "{private} in {text}");
        }
    }

    /// A span's attribute `key`: its string or its integer (as OTLP's JSON says it, a string).
    fn attribute(span: &Value, key: &str) -> Value {
        span["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["key"] == key)
            .map_or(Value::Null, |a| {
                let v = &a["value"];
                if v["stringValue"].is_string() {
                    v["stringValue"].clone()
                } else {
                    v["intValue"].clone()
                }
            })
    }

    /// A call whose caller went before its reply began, REST's and MCP's (hyper drops the
    /// request's task when its client goes, as a timeout drops it here), is still its span:
    /// `incomplete`, status `ERROR`, ending when the caller went, with no HTTP status.
    #[tokio::test]
    async fn a_call_its_caller_left_before_its_reply_is_an_incomplete_span() {
        let dir = tempfile::tempdir().unwrap();
        let telemetry = "[telemetry]\notlp = \"https://127.0.0.1:9\"\n";
        let (state, agent, _log) = exec_state(dir.path(), telemetry).await;
        let queue = state.telemetry.as_ref().unwrap().spans.clone();
        let app = crate::http::router(state);
        let rest = |uri: &str, body: &'static str| {
            let mut request = Request::builder()
                .method("POST")
                .uri(uri)
                .header("host", HOST);
            for (name, value) in agent.headers("POST", HOST, uri) {
                request = request.header(name, value);
            }
            app.clone().oneshot(request.body(Body::from(body)).unwrap())
        };
        let response = rest("/api/v1/sessions", r#"{"target": "dev-ssh"}"#)
            .await
            .unwrap();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let opened: Value = serde_json::from_slice(&bytes).unwrap();
        let h = opened["handle"].as_str().unwrap().to_owned();
        // The adapter answers a slow job after 3.5 s: each caller goes after 1 s, which leaves a
        // slow machine half of it for what comes before the span starts.
        let jobs = format!("/api/v1/sessions/{h}/jobs");
        let left = Duration::from_secs(1);
        let now = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        };
        let gone = tokio::time::timeout(left, rest(&jobs, r#"{"cmd": "slow job"}"#)).await;
        assert!(gone.is_err(), "the job was answered");
        let mut went = vec![now()];
        let call = mcp_call(
            &app,
            &agent,
            json!(2),
            "shell_run",
            json!({"handle": h, "cmd": "slow job"}),
            false,
        );
        assert!(
            tokio::time::timeout(left, call).await.is_err(),
            "the call was answered"
        );
        went.push(now());

        let (_, spans) = queue.oldest().expect("spans wait");
        assert_eq!(spans.len(), 3, "{spans:#?}");
        for ((span, api), went) in spans[1..].iter().zip(["rest", "mcp"]).zip(went) {
            assert_eq!(span["name"], "execute_tool shell_run", "{span}");
            assert_eq!(attribute(span, "salsa.api"), api);
            assert_eq!(attribute(span, "salsa.call.outcome"), "incomplete");
            assert_eq!(attribute(span, "error.type"), "incomplete");
            assert_eq!(span["status"]["code"], 2, "{span}");
            assert_eq!(attribute(span, "http.response.status_code"), Value::Null);
            let nanos = |key: &str| span[key].as_str().unwrap().parse::<u128>().unwrap();
            let took = nanos("endTimeUnixNano") - nanos("startTimeUnixNano");
            assert!(
                (500_000_000..3_000_000_000).contains(&took),
                "{took} ns: {span}"
            );
            // It ends when its caller went: not later, and not long before.
            let end = nanos("endTimeUnixNano");
            assert!(
                end <= went && went - end < 500_000_000,
                "ended at {end}, its caller went at {went}: {span}"
            );
        }
    }

    /// An MCP call's trace context is its `params._meta.traceparent`, and the HTTP header's when
    /// it has none that can be recorded.
    #[test]
    fn mcp_s_meta_traceparent_is_the_calls() {
        let (header, meta) = (
            "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
        );
        let mut headers = HeaderMap::new();
        headers.insert("traceparent", header.parse().unwrap());
        let head = |meta: Option<Value>| {
            Head::mcp(
                &Method::POST,
                &"/mcp".parse().unwrap(),
                &headers,
                "act",
                &json!(1),
                None,
                meta.as_ref(),
            )
            .traceparent
        };
        assert_eq!(head(Some(json!(meta))).as_deref(), Some(meta));
        for none in [
            None,
            Some(json!(7)),
            Some(json!("")),
            Some(json!("a b")),
            Some(json!("x".repeat(129))),
        ] {
            assert_eq!(head(none.clone()).as_deref(), Some(header), "{none:?}");
        }
    }

    #[tokio::test]
    async fn recording_behind_is_retryable() {
        let dir = tempfile::tempdir().unwrap();
        let (app, agent, _log) = exec_app(dir.path()).await;
        assert!(Code::RecordingBehind.retryable() && Code::TargetUnavailable.retryable());
        let reply = call(
            &app,
            "POST",
            "/api/v1/sessions",
            Auth::Agent(&agent),
            None,
            r#"{"target": "dev-ssh"}"#,
        )
        .await;
        let h = reply.body["handle"].as_str().unwrap().to_owned();

        // REST: 503, recording_behind, retryable, the adapter's message.
        let jobs = format!("/api/v1/sessions/{h}/jobs");
        let reply = call(
            &app,
            "POST",
            &jobs,
            Auth::Agent(&agent),
            None,
            r#"{"cmd": "true"}"#,
        )
        .await;
        envelope(&reply, 503, "recording_behind", true);
        assert_eq!(reply.body["error"]["message"], "held");

        // MCP: a tool error with recording_behind, retryable; execute-once doesn't remember it,
        // so the same call again within 2 s reaches the adapter again and isn't a replay.
        let args = json!({"handle": h, "cmd": "true", "call_id": "c-1"});
        let result = |body: &[u8]| -> Value {
            serde_json::from_slice::<Value>(body).unwrap()["result"].clone()
        };
        let mut jobs_seen = Vec::new();
        for _ in 0..2 {
            let (_, response) =
                mcp_call(&app, &agent, json!(1), "shell_run", args.clone(), false).await;
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let result = result(&body);
            assert_eq!(result["isError"], true, "{result}");
            let sc = &result["structuredContent"];
            assert_eq!(
                (sc["code"].as_str(), sc["retryable"].as_bool()),
                (Some("recording_behind"), Some(true)),
                "{result}"
            );
            jobs_seen.push(
                received(&_log)
                    .await
                    .iter()
                    .filter(|m| matches!(m, ToAdapter::Job { .. }))
                    .count(),
            );
        }
        assert_eq!(
            jobs_seen[1],
            jobs_seen[0] + 1,
            "the second call was run again"
        );
    }

    #[tokio::test]
    async fn sessions_take_secrets_from_the_vault() {
        use salsa_ipc::NamedSecret;
        let dir = tempfile::tempdir().unwrap();
        let state_dir = dir.path().join("state");
        let vault = salsa_keys::FileSecretStore::open(&state_dir).unwrap();
        let set = |name: &str, targets: &[&str], value: &str, replace: bool| {
            let targets: Vec<String> = targets.iter().map(|&t| t.to_owned()).collect();
            let value = salsa_ipc::Secret::new(value.as_bytes().to_vec());
            vault
                .set(name, &targets, &value, replace, 1_793_880_000)
                .unwrap();
        };
        set("dev-password", &["dev-ssh"], "xyzzy-password-1", false);
        set("dev-sudo", &["dev-ssh", "other"], "xyzzy-sudo-1", false);
        set("other-pw", &["other"], "xyzzy-other-1", false);
        let (program, log) = recording_adapter(dir.path());
        let table = |name: &str, extra: &str| {
            format!(
                "[[target]]\nname = \"{name}\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = 1\n\
                 user = \"u\"\nhost_key_sha256 = \"{PIN}\"\n{extra}\n"
            )
        };
        let targets = crate::config::Config::parse(
            &format!(
                "{}{}{}",
                table("dev-ssh", "password_ref = \"dev-password\""),
                // Its password is in the vault, but bound to another target.
                table("elsewhere", "password_ref = \"other-pw\""),
                table("plain", "")
            ),
            Path::new("/"),
        )
        .unwrap();
        let config = EdgeConfig {
            dev: true,
            targets,
            web_root: Some(dir.path().to_path_buf()),
            state_dir: state_dir.clone(),
            ..EdgeConfig::default()
        };
        let supervisor = crate::supervisor::in_process(program).await;
        let keys = crate::keys::in_process_at(&state_dir).await;
        let mut state = crate::test_state_with(config, supervisor, keys.clone()).await;
        let agent = TestAgent::dev(&mut state);
        let target = |name: &str| state.config.targets.target(name).unwrap().clone();
        let value = |s: &NamedSecret| String::from_utf8(s.value.expose().to_vec()).unwrap();

        // A terminal session gets its password_ref's secret, and asks for nothing without one.
        let password = crate::keys::terminal_password(&keys, &target("dev-ssh"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (password.name.as_str(), value(&password).as_str()),
            ("dev-password", "xyzzy-password-1")
        );
        assert!(
            crate::keys::terminal_password(&keys, &target("plain"))
                .await
                .unwrap()
                .is_none()
        );
        // One that isn't bound to the target fails auth_failed.
        assert_eq!(
            crate::keys::terminal_password(&keys, &target("elsewhere"))
                .await
                .unwrap_err(),
            "auth_failed"
        );
        // The Open the adapter gets carries it, and the prompt timeout.
        let t = target("dev-ssh");
        let (events, _events) = tokio::sync::mpsc::unbounded_channel();
        crate::hub::open(
            crate::hub::Spawn {
                supervisor: state.supervisor.clone(),
                certs: crate::certs::CertPlan {
                    keys: keys.clone(),
                    target: t.name.clone(),
                    target_owner: t.owner().to_owned(),
                    user: t.ssh.user.clone(),
                    kind: salsa_ipc::keys::CertKind::Terminal,
                    principal: "dev".into(),
                    ttl_s: 60,
                },
                opening: crate::hub::Opening::Terminal {
                    websocket: None,
                    target: t.ssh.clone(),
                    cols: 80,
                    rows: 24,
                    appearance: salsa_ipc::Appearance {
                        theme: [0; 19],
                        cell_px: [9, 18],
                    },
                    policy: t.terminal.clone(),
                    prompt_timeout_s: 7,
                },
                password: Some(password),
                linger: std::time::Duration::from_secs(1),
                registry: state.sessions.clone(),
                owner: "dev".into(),
                opener: Principal::Dev,
                embed_user: None,
                key: "k".into(),
                egress: Default::default(),
                asked: Default::default(),
                lean: false,
                lean_for_room: false,
                epochs: crate::epochs::RdpEpochs::Off,
                recording: crate::recording::Plan {
                    spool: crate::recording::spool_dir(&state_dir),
                    policy: Default::default(),
                    embed_user: None,
                    index: None,
                },
                files: state.files_setup(),
                audit: state.audit.clone(),
                budget: None,
                ledger: None,
                video: crate::hub::ENCODERS[0],
                broker: Some(crate::hub::ENCODERS[0]),
                frame_draws: true,
                far: false,
            },
            crate::hub::Link {
                events,
                queued: Default::default(),
                transport: Default::default(),
                audio: None,
                audio_queued: Default::default(),
                name: "dev".into(),
                live: false,
                embed: None,
                unlisted: false,
                owner: false,
                video_received: false,
                exact: false,
                screen: false,
                exact_zstd: false,
                video: salsa_proto::video::VideoCodecs::ALL,
            },
        )
        .await
        .unwrap();
        let (password, timeout) = wait_for(&log, |m| match m {
            ToAdapter::Open {
                password,
                prompt_timeout_s,
                ..
            } => Some((password, prompt_timeout_s)),
            _ => None,
        })
        .await;
        let password = password.expect("the Open carries the password");
        assert_eq!(value(&password), "xyzzy-password-1");
        assert_eq!(timeout, 7);

        // An agent session's OpenExec carries every secret bound to its target, and its password.
        let app = crate::http::router(state.clone());
        let open = |target: &str| format!("{{\"target\": \"{target}\"}}");
        let reply = call(
            &app,
            "POST",
            "/api/v1/sessions",
            Auth::Agent(&agent),
            None,
            &open("dev-ssh"),
        )
        .await;
        assert!(reply.status.is_success(), "{}", reply.body);
        let handle = reply.body["handle"].as_str().unwrap().to_owned();
        let (secrets, password) = wait_for(&log, |m| match m {
            ToAdapter::OpenExec {
                secrets, password, ..
            } => Some((secrets, password)),
            _ => None,
        })
        .await;
        let named: Vec<(String, String)> =
            secrets.iter().map(|s| (s.name.clone(), value(s))).collect();
        assert_eq!(
            named,
            [
                ("dev-password".to_owned(), "xyzzy-password-1".to_owned()),
                ("dev-sudo".to_owned(), "xyzzy-sudo-1".to_owned())
            ]
        );
        assert_eq!(value(&password.unwrap()), "xyzzy-password-1");
        // A password_ref not bound to the target: 502 auth_failed, and no adapter. (Counting
        // opens: the session's recording takes the calls on it as well.)
        let count_opens = |messages: Vec<ToAdapter>| {
            messages
                .iter()
                .filter(|m| matches!(m, ToAdapter::OpenExec { .. }))
                .count()
        };
        let opens = count_opens(received(&log).await);
        let reply = call(
            &app,
            "POST",
            "/api/v1/sessions",
            Auth::Agent(&agent),
            None,
            &open("elsewhere"),
        )
        .await;
        envelope(&reply, 502, "auth_failed", false);
        // The vault unreadable: 500 internal.
        let other = vault.dir().join("other-pw.json");
        std::fs::set_permissions(&other, std::os::unix::fs::PermissionsExt::from_mode(0o644))
            .unwrap();
        let reply = call(
            &app,
            "POST",
            "/api/v1/sessions",
            Auth::Agent(&agent),
            None,
            &open("plain"),
        )
        .await;
        envelope(&reply, 500, "internal", false);
        std::fs::set_permissions(&other, std::os::unix::fs::PermissionsExt::from_mode(0o600))
            .unwrap();
        // A secret bound to the target that is too short to mask in job output: 502
        // auth_failed, naming the secret and never its value.
        set("short-pw", &["plain"], "bob12", false);
        let reply = call(
            &app,
            "POST",
            "/api/v1/sessions",
            Auth::Agent(&agent),
            None,
            &open("plain"),
        )
        .await;
        envelope(&reply, 502, "auth_failed", false);
        let message = reply.body["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("\"short-pw\"") && message.contains("shorter than 8 bytes"),
            "{message}"
        );
        assert!(!reply.body.to_string().contains("bob12"), "{}", reply.body);
        vault.remove("short-pw").unwrap();
        assert_eq!(
            count_opens(received(&log).await),
            opens,
            "no adapter heard of them"
        );

        // A sudo job carries the value as it is when the job starts: replaced since the session
        // opened.
        set("dev-sudo", &["dev-ssh", "other"], "xyzzy-sudo-2", true);
        let jobs = format!("/api/v1/sessions/{handle}/jobs");
        let body = |name: &str| {
            format!("{{\"cmd\": \"id\", \"sudo\": true, \"sudo_secret_ref\": \"{name}\"}}")
        };
        let sudo_job = body("dev-sudo");
        let started = call(&app, "POST", &jobs, Auth::Agent(&agent), None, &sudo_job);
        let secret = tokio::select! {
            reply = started => panic!("the job answered without its adapter: {}", reply.body),
            secret = wait_for(&log, |m| match m {
                ToAdapter::Job { request: salsa_ipc::JobRequest::Run { run, .. }, .. } => run.sudo,
                _ => None,
            }) => secret,
        };
        let secret = secret.secret.expect("the job carries the secret");
        assert_eq!(
            (secret.name.as_str(), value(&secret).as_str()),
            ("dev-sudo", "xyzzy-sudo-2")
        );
        // A secret bound elsewhere, or none, is 404, and never reaches the adapter. (Counting
        // jobs: the session's recording takes the calls themselves.)
        let jobs_received = |messages: Vec<ToAdapter>| {
            messages
                .iter()
                .filter(|m| matches!(m, ToAdapter::Job { .. }))
                .count()
        };
        let before = jobs_received(received(&log).await);
        for name in ["other-pw", "no-such-secret"] {
            let reply = call(&app, "POST", &jobs, Auth::Agent(&agent), None, &body(name)).await;
            envelope(&reply, 404, "not_found", false);
        }
        assert_eq!(jobs_received(received(&log).await), before);
        // Replaced since the session opened by a value too short to mask: 502 auth_failed, and
        // the adapter never hears of it.
        set("dev-sudo", &["dev-ssh", "other"], "sudo5", true);
        let reply = call(&app, "POST", &jobs, Auth::Agent(&agent), None, &sudo_job).await;
        envelope(&reply, 502, "auth_failed", false);
        assert!(!reply.body.to_string().contains("sudo5"), "{}", reply.body);
        assert_eq!(jobs_received(received(&log).await), before);
    }

    fn routes() -> Vec<(&'static str, String)> {
        vec![
            ("GET", "/api/v1/sessions".into()),
            ("POST", "/api/v1/sessions".into()),
            ("DELETE", format!("/api/v1/sessions/{H0}")),
            ("POST", format!("/api/v1/sessions/{H0}/jobs")),
            ("POST", format!("/api/v1/sessions/{H0}/jobs/{J0}")),
            ("POST", format!("/api/v1/sessions/{H0}/fs/read")),
            ("POST", format!("/api/v1/sessions/{H0}/fs/write")),
            ("GET", "/api/v1/no-such-route".into()),
            ("GET", "/api/v1".into()),
            ("GET", "/api/v1/openapi.json".into()),
            ("GET", "/api/v1/".into()),
        ]
    }

    #[tokio::test]
    async fn api_rejects_missing_or_wrong_token() {
        let dir = tempfile::tempdir().unwrap();
        let (app, agent) = app(dir.path()).await;
        let wrong = format!("DPoP v4.public.{}", "A".repeat(150));
        let bearer = format!("Bearer {}", agent.token);
        let raw = agent.token.clone();
        let no_token = r#"DPoP algs="ES256""#;
        let bad_token = r#"DPoP error="invalid_token", algs="ES256""#;
        for (method, uri) in routes() {
            // No Authorization, a Bearer token, a bare token, and a DPoP token that doesn't
            // verify: 401 with its WWW-Authenticate.
            for (auth, www) in [
                (Auth::None, no_token),
                (Auth::Header(&bearer), no_token),
                (Auth::Header(&raw), no_token),
                (Auth::Header(&wrong), bad_token),
            ] {
                let response = send(&app, method, &uri, auth, r#"{"target":"dev-ssh"}"#).await;
                assert_eq!(
                    response.headers()["www-authenticate"],
                    www,
                    "{method} {uri}"
                );
                let reply = reply_of(&uri, response).await;
                envelope(&reply, 401, "unauthenticated", false);
            }
        }
        // With the token and a proof, routing happens: an unknown path is not_found.
        let reply = call(
            &app,
            "GET",
            "/api/v1/no-such-route",
            Auth::Agent(&agent),
            None,
            "",
        )
        .await;
        envelope(&reply, 404, "not_found", false);
        let reply = call(
            &app,
            "GET",
            "/api/v1/sessions",
            Auth::Agent(&agent),
            None,
            "",
        )
        .await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(reply.body, json!({"sessions": []}));
        assert!(!dir.path().join("adapter-ran").exists());
    }

    #[tokio::test]
    async fn api_rejects_cross_origin() {
        let dir = tempfile::tempdir().unwrap();
        let (app, agent) = app(dir.path()).await;
        for (method, uri) in routes() {
            for origin in ["https://evil.example", "http://127.0.0.1:8443", "null"] {
                // Refused before the token check: with or without it.
                for auth in [Auth::None, Auth::Agent(&agent)] {
                    let reply = call(&app, method, &uri, auth, Some(origin), "{}").await;
                    envelope(&reply, 403, "forbidden", false);
                }
            }
        }
        // The server's own origin passes.
        let own = format!("https://{HOST}");
        let reply = call(
            &app,
            "GET",
            "/api/v1/sessions",
            Auth::Agent(&agent),
            Some(&own),
            "",
        )
        .await;
        assert_eq!(reply.status, StatusCode::OK);
        let reply = call(&app, "GET", "/api/v1/sessions", Auth::None, Some(&own), "").await;
        envelope(&reply, 401, "unauthenticated", false);
    }

    #[tokio::test]
    async fn api_validates_requests() {
        let dir = tempfile::tempdir().unwrap();
        let (app, agent) = app(dir.path()).await;
        let agent = &agent;
        let post = |uri: String, body: String| {
            let app = app.clone();
            async move { call(&app, "POST", &uri, Auth::Agent(agent), None, &body).await }
        };
        let long = |n: usize| "x".repeat(n);
        // sessions.
        for body in [
            "not json".to_owned(),
            "{}".to_owned(),
            r#"{"target":"dev-ssh","bogus":1}"#.to_owned(),
            r#"{"target":7}"#.to_owned(),
            r#"{"target":"dev-ssh","open_key":""}"#.to_owned(),
            r#"{"target":"dev-ssh","open_key":"has space"}"#.to_owned(),
            format!(r#"{{"target":"dev-ssh","open_key":"{}"}}"#, long(129)),
            r#"{"target":"dev-ssh","idle_ttl_ms":999}"#.to_owned(),
            r#"{"target":"dev-ssh","idle_ttl_ms":86400001}"#.to_owned(),
            r#"{"target":"dev-ssh","idle_ttl_ms":-1}"#.to_owned(),
        ] {
            let reply = post("/api/v1/sessions".into(), body.clone()).await;
            envelope(&reply, 400, "invalid_request", false);
        }
        // shell_run. One case per rule.
        let jobs = format!("/api/v1/sessions/{H0}/jobs");
        let env64: serde_json::Map<String, Value> =
            (0..65).map(|i| (format!("V{i}"), json!("x"))).collect();
        for body in [
            "nope".to_owned(),
            "{}".to_owned(),
            r#"{"cmd":""}"#.to_owned(),
            json!({"cmd": long(MAX_CMD + 1)}).to_string(),
            json!({"cmd": "a\u{0}b"}).to_string(),
            r#"{"cmd":"true","bogus":1}"#.to_owned(),
            json!({"cmd": "true", "workdir": long(MAX_PATH + 1)}).to_string(),
            json!({"cmd": "true", "workdir": "a\u{0}"}).to_string(),
            json!({"cmd": "true", "env": Value::Object(env64)}).to_string(),
            r#"{"cmd":"true","env":{"1X":"y"}}"#.to_owned(),
            r#"{"cmd":"true","env":{"A-B":"y"}}"#.to_owned(),
            r#"{"cmd":"true","env":{"X":1}}"#.to_owned(),
            json!({"cmd": "true", "env": {"X": long(MAX_ENV_VALUE + 1)}}).to_string(),
            r#"{"cmd":"true","login":"yes"}"#.to_owned(),
            r#"{"cmd":"true","shell":"bin/sh"}"#.to_owned(),
            r#"{"cmd":"true","tty":"yes"}"#.to_owned(),
            r#"{"cmd":"true","stdin":1}"#.to_owned(),
            r#"{"cmd":"true","yield_ms":300001}"#.to_owned(),
            r#"{"cmd":"true","timeout_ms":999}"#.to_owned(),
            r#"{"cmd":"true","timeout_ms":86400001}"#.to_owned(),
            r#"{"cmd":"true","max_output_tokens":0}"#.to_owned(),
            r#"{"cmd":"true","max_output_tokens":50001}"#.to_owned(),
            json!({"cmd": "true", "justification": "é".repeat(1001)}).to_string(),
        ] {
            let reply = post(jobs.clone(), body.clone()).await;
            envelope(&reply, 400, "invalid_request", false);
        }
        // The largest values are valid: those requests get as far as the handle.
        for body in [
            json!({"cmd": long(MAX_CMD), "justification": "é".repeat(1000), "timeout_ms": 1000,
                   "yield_ms": 300000, "max_output_tokens": 50000, "tty": false}),
            json!({"cmd": "true", "env": {"_a": long(MAX_ENV_VALUE)}, "shell": "/bin/bash",
                   "workdir": null, "timeout_ms": null}),
        ] {
            let reply = post(jobs.clone(), body.to_string()).await;
            envelope(&reply, 410, "session_expired", false);
        }
        // shell_write.
        let job = format!("/api/v1/sessions/{H0}/jobs/{J0}");
        for body in [
            "[]".to_owned(),
            r#"{"bogus":1}"#.to_owned(),
            json!({"chars": long(MAX_CHARS + 1)}).to_string(),
            r#"{"eof":"yes"}"#.to_owned(),
            r#"{"signal":"BOGUS"}"#.to_owned(),
            r#"{"signal":"SIGINT"}"#.to_owned(),
            r#"{"offset":-1}"#.to_owned(),
            r#"{"yield_ms":300001}"#.to_owned(),
            r#"{"max_output_tokens":0}"#.to_owned(),
        ] {
            let reply = post(job.clone(), body.clone()).await;
            envelope(&reply, 400, "invalid_request", false);
        }
        for body in ["", "{}", r#"{"signal":"INT","chars":"","offset":0}"#] {
            let reply = post(job.clone(), body.to_owned()).await;
            envelope(&reply, 410, "session_expired", false);
        }
        let reply = post(
            format!("/api/v1/sessions/{H0}/jobs/j-not-a-job"),
            "{}".into(),
        )
        .await;
        envelope(&reply, 404, "not_found", false);
        // A body over 256 KiB.
        let reply = post(jobs.clone(), json!({"cmd": long(300_000)}).to_string()).await;
        envelope(&reply, 413, "invalid_request", false);
        // An unknown target, after validation.
        let reply = post("/api/v1/sessions".into(), r#"{"target":"nope"}"#.into()).await;
        envelope(&reply, 404, "not_found", false);
        // No request started an adapter.
        assert!(!dir.path().join("adapter-ran").exists());
    }

    /// Whether `template`'s segments match `path`'s, a `{…}` segment matching any one.
    fn template_matches(template: &str, path: &str) -> bool {
        let (t, p): (Vec<&str>, Vec<&str>) =
            (template.split('/').collect(), path.split('/').collect());
        t.len() == p.len()
            && t.iter()
                .zip(&p)
                .all(|(a, b)| a == b || (a.starts_with('{') && !b.starts_with('{')))
    }

    #[tokio::test]
    async fn openapi_lists_every_route() {
        let dir = tempfile::tempdir().unwrap();
        let (app, agent) = app(dir.path()).await;
        let doc: Value = serde_json::from_str(OPENAPI).unwrap();
        let methods = ["get", "post", "put", "patch", "delete", "head", "options"];
        let unknown = |reply: &Reply| {
            reply.status == StatusCode::NOT_FOUND
                && reply.body["error"]["message"]
                    .as_str()
                    .is_some_and(|m| m.starts_with("no route"))
        };
        let paths = doc["paths"].as_object().unwrap();
        // Observe and act. The sandbox targets' two. Embed tickets.
        // Me, target_list, target_get, launch_create and ticket_redeem (three paths).
        // The admin's seven, on four paths. The preferences' two, on one.
        // A person's four passkey operations, on three; the users' three and the roles'
        // list, on three. The recordings' five, on five (their video, a sixth, on one). Live sessions and the audit log:
        // the live sessions' list and an admin's end, and the audit log's list and export, on
        // four. Its thumbnail, on one. Agents' access: the principals' four
        // on two paths, the policy's three on two, and the kill switch's three on three. A person's
        // own agents' access: their apps' two, their connector tokens' three and their kill
        // switch's two, on six. The consent page's two, on one. Agents' access for admins: the
        // hosted clients' three on two, every person's connector tokens' two on two, and the
        // settings' one on one. Agents in the app: the providers' three on two and a person's providers' one
        // on one; a person's runs' five on four, a message to a run on one, a wake of a run on one, and a run ended done by its person
        // on one. The lease of a person's agents' sessions,
        // on one. A person's agents' confirmations and live sessions,
        // five on four. A host's key or certificate fetched for a
        // pin, one on one. People before their first sign-in:
        // the invitations' three on two, and a grant to an email on one. Home's
        // recent targets, one on one. Skills, four on two. A
        // skill's draft from a demonstration, one on one. A
        // person's browsers' push subscriptions, three on two. A person's links in chats,
        // three on two. A client target's enrolment code,
        // one on one. The events stream an embedder follows,
        // one on one. A person's own terminal session's files,
        // two on one, and its files, folders, transfers and file address, twelve on
        // ten. A playback grant, one on one.
        // A file grant (embed-terminal-files), one on one.
        // The mail server and its test mail, four on two.
        // The instance's nodes, one on one, and a node's drain and undrain,
        // two on two. The folders of targets, seven on five.
        // Enrolment keys and the computers that wait, six on five. A REST
        // agent's wait for its lease and its request for a person, two
        // on two. A target's connection tested (test connection), one on one. A recording's display
        // checkpoint, one on one. A recording's trajectory and an image it
        // names, two on two. A person's own live
        // session shared to watch, one on one. What needs an admin (an
        // admin's operations page), one on one. A target's field templates,
        // three on two. Speech to text:
        // an admin's two on one, and a clip transcribed on one. An
        // agent's marks on the watcher's view, one on one. A person's
        // Ask about their own desktop's screen, two on one. A target's
        // rename, one on one. Salsa's SSH user CA, one on one.
        // The Salsa clients' updates, one on one. An LLM provider's test, one on one.
        // A skill's earlier versions, one on one.
        // What a service principal still needs for a target, one on one.
        // A run's action that nobody confirmed in time, asked for again, one on one.
        assert_eq!(paths.len(), 135, "{:?}", paths.keys());
        let mut documented = 0;
        for (template, item) in paths {
            let path = format!(
                "/api/v1{}",
                template
                    .replace("{handle}", H0)
                    .replace("{job}", J0)
                    .replace("{name}", "sbx-none")
                    .replace("{path}", "sbx-none")
                    .replace("{id}", "u-000000000000000000000000")
                    .replace("{chat}", "slack")
                    .replace("{transfer}", "t-none")
                    .replace("{file}", "0")
                    .replace("{template}", "login-otp")
            );
            for method in methods {
                let body = if method == "post" { "{}" } else { "" };
                let reply = call(
                    &app,
                    &method.to_uppercase(),
                    &path,
                    Auth::Agent(&agent),
                    None,
                    body,
                )
                .await;
                // A concrete path that another path's template also matches with this
                // method is that operation (`DELETE /me/passkeys/registrations` is
                // `passkey_delete` with the id `registrations`), as `06.openapi.live` reads it.
                let templated = paths.iter().any(|(other, other_item)| {
                    other != template
                        && other_item.get(method).is_some()
                        && template_matches(other, template)
                });
                if item.get(method).is_some() {
                    documented += 1;
                    assert!(!unknown(&reply), "{method} {path} isn't routed");
                } else if templated {
                    assert!(
                        !unknown(&reply),
                        "{method} {path} isn't routed as its template"
                    );
                } else if method != "head" {
                    envelope(&reply, 404, "not_found", false);
                    assert!(unknown(&reply), "{method} {path}: {}", reply.body);
                } else {
                    assert_eq!(reply.status, StatusCode::NOT_FOUND, "{method} {path}");
                }
            }
        }
        assert_eq!(documented, 171, "the hundred and seventy-one operations");
        // The document itself, byte for byte, as JSON.
        let response = send(&app, "GET", "/api/v1/openapi.json", Auth::Agent(&agent), "").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "application/json");
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(bytes, OPENAPI.as_bytes());
        assert!(!dir.path().join("adapter-ran").exists());
    }

    #[tokio::test]
    async fn api_validates_tty_and_view() {
        let dir = tempfile::tempdir().unwrap();
        let (app, agent) = app(dir.path()).await;
        let agent = &agent;
        let post = |uri: String, body: Value| {
            let app = app.clone();
            async move {
                call(
                    &app,
                    "POST",
                    &uri,
                    Auth::Agent(agent),
                    None,
                    &body.to_string(),
                )
                .await
            }
        };
        // One case per rule.
        let jobs = format!("/api/v1/sessions/{H0}/jobs");
        for body in [
            json!({"cmd": "x", "tty": true, "cols": 19}),
            json!({"cmd": "x", "tty": true, "cols": 501}),
            json!({"cmd": "x", "tty": true, "rows": 4}),
            json!({"cmd": "x", "tty": true, "rows": 201}),
            json!({"cmd": "x", "cols": 80}),
            json!({"cmd": "x", "tty": false, "rows": 24}),
            json!({"cmd": "x", "tty": true, "view": "text"}),
            json!({"cmd": "x", "view": "screen"}),
        ] {
            let reply = post(jobs.clone(), body.clone()).await;
            envelope(&reply, 400, "invalid_request", false);
        }
        let job = format!("/api/v1/sessions/{H0}/jobs/{J0}");
        for body in [
            json!({"view": "screen", "offset": 0}),
            json!({"view": "text"}),
        ] {
            let reply = post(job.clone(), body.clone()).await;
            envelope(&reply, 400, "invalid_request", false);
        }
        // Valid: these get as far as the handle.
        for body in [
            json!({"cmd": "x", "tty": true, "cols": 20, "rows": 5, "view": "screen"}),
            json!({"cmd": "x", "tty": true, "cols": 500, "rows": 200, "view": "stream"}),
            json!({"cmd": "x", "tty": false, "cols": null, "rows": null, "view": null}),
        ] {
            let reply = post(jobs.clone(), body.clone()).await;
            envelope(&reply, 410, "session_expired", false);
        }
        for body in [
            json!({"view": "screen"}),
            json!({"view": "screen", "offset": null}),
            json!({"view": "stream", "offset": 3}),
        ] {
            let reply = post(job.clone(), body.clone()).await;
            envelope(&reply, 410, "session_expired", false);
        }
        let run = run_request(br#"{"cmd":"x","tty":true,"cols":100,"rows":30,"view":"screen"}"#)
            .unwrap()
            .job;
        assert_eq!(
            (run.tty, run.view),
            (
                Some(TtySize {
                    cols: 100,
                    rows: 30
                }),
                JobView::Screen
            )
        );
        let run = run_request(br#"{"cmd":"x","tty":true}"#).unwrap().job;
        assert_eq!(
            (run.tty, run.view),
            (Some(TtySize { cols: 80, rows: 24 }), JobView::Stream)
        );
        assert!(!dir.path().join("adapter-ran").exists());
    }

    #[tokio::test]
    async fn api_validates_fs_requests() {
        let dir = tempfile::tempdir().unwrap();
        let (app, agent) = app(dir.path()).await;
        let agent = &agent;
        let post = |uri: String, body: String| {
            let app = app.clone();
            async move { call(&app, "POST", &uri, Auth::Agent(agent), None, &body).await }
        };
        let sha = "0123456789abcdef".repeat(4);
        let long = |n: usize| "x".repeat(n);
        // fs_read: one case per rule.
        let read = format!("/api/v1/sessions/{H0}/fs/read");
        for body in [
            "nope".to_owned(),
            "{}".to_owned(),
            json!({"path": "/x", "bogus": 1}).to_string(),
            json!({"path": 7}).to_string(),
            json!({"path": "tmp/x"}).to_string(),
            json!({"path": ""}).to_string(),
            json!({"path": format!("/{}", long(MAX_PATH))}).to_string(),
            json!({"path": "/a\u{0}b"}).to_string(),
            json!({"path": "/x", "offset": -1}).to_string(),
            json!({"path": "/x", "offset": "0"}).to_string(),
            json!({"path": "/x", "limit": -1}).to_string(),
            json!({"path": "/x", "limit": 1_048_577}).to_string(),
        ] {
            let reply = post(read.clone(), body.clone()).await;
            envelope(&reply, 400, "invalid_request", false);
        }
        for body in [
            json!({"path": "/x"}),
            json!({"path": format!("/{}", long(MAX_PATH - 1)), "offset": 0, "limit": 0}),
            json!({"path": "/x", "offset": 99_999_999_999u64, "limit": 1_048_576}),
            json!({"path": "/x", "offset": null, "limit": null}),
        ] {
            let reply = post(read.clone(), body.to_string()).await;
            envelope(&reply, 410, "session_expired", false);
        }
        // fs_write: one case per rule.
        let write = format!("/api/v1/sessions/{H0}/fs/write");
        let edit = json!({"old_string": "a", "new_string": "b"});
        for body in [
            "[]".to_owned(),
            json!({"path": "/x", "content": "x"}).to_string(),
            json!({"if_match": "absent", "content": "x"}).to_string(),
            json!({"path": "/x", "if_match": "absent", "content": "x", "bogus": 1}).to_string(),
            json!({"path": "x", "if_match": "absent", "content": "x"}).to_string(),
            json!({"path": "/a\u{0}", "if_match": "absent", "content": "x"}).to_string(),
            json!({"path": "/x", "if_match": "ABSENT", "content": "x"}).to_string(),
            json!({"path": "/x", "if_match": sha.to_uppercase(), "content": "x"}).to_string(),
            json!({"path": "/x", "if_match": &sha[1..], "content": "x"}).to_string(),
            json!({"path": "/x", "if_match": format!("{sha}0"), "content": "x"}).to_string(),
            json!({"path": "/x", "if_match": sha}).to_string(),
            json!({"path": "/x", "if_match": sha, "content": null, "edit": null}).to_string(),
            json!({"path": "/x", "if_match": sha, "content": "x", "edit": edit}).to_string(),
            json!({"path": "/x", "if_match": "absent", "edit": edit}).to_string(),
            json!({"path": "/x", "if_match": sha, "content": long(MAX_CONTENT + 1)}).to_string(),
            json!({"path": "/x", "if_match": sha, "content": "x", "encoding": "latin1"})
                .to_string(),
            json!({"path": "/x", "if_match": sha, "edit": edit, "encoding": "utf-8"}).to_string(),
            json!({"path": "/x", "if_match": sha, "encoding": "base64"}).to_string(),
            // Base64: not canonical, whitespace, bad characters, unpadded, too long.
            json!({"path": "/x", "if_match": sha, "content": "YR==", "encoding": "base64"})
                .to_string(),
            json!({"path": "/x", "if_match": sha, "content": "YQ==\n", "encoding": "base64"})
                .to_string(),
            json!({"path": "/x", "if_match": sha, "content": "YW Jj", "encoding": "base64"})
                .to_string(),
            json!({"path": "/x", "if_match": sha, "content": "YQ", "encoding": "base64"})
                .to_string(),
            json!({"path": "/x", "if_match": sha, "content": "Y-==", "encoding": "base64"})
                .to_string(),
            json!({"path": "/x", "if_match": sha, "content": "AAAA".repeat(MAX_CONTENT / 3 + 1),
                   "encoding": "base64"})
            .to_string(),
            // The edit.
            json!({"path": "/x", "if_match": sha, "edit": {"old_string": "a"}}).to_string(),
            json!({"path": "/x", "if_match": sha, "edit": {"new_string": "a"}}).to_string(),
            json!({"path": "/x", "if_match": sha,
                   "edit": {"old_string": "a", "new_string": "b", "bogus": 1}})
            .to_string(),
            json!({"path": "/x", "if_match": sha, "edit": {"old_string": "", "new_string": "b"}})
                .to_string(),
            json!({"path": "/x", "if_match": sha,
                   "edit": {"old_string": long(MAX_EDIT_STRING + 1), "new_string": "b"}})
            .to_string(),
            json!({"path": "/x", "if_match": sha,
                   "edit": {"old_string": "a", "new_string": long(MAX_EDIT_STRING + 1)}})
            .to_string(),
            json!({"path": "/x", "if_match": sha, "edit": {"old_string": "a", "new_string": "a"}})
                .to_string(),
            json!({"path": "/x", "if_match": sha,
                   "edit": {"old_string": "a", "new_string": "b", "replace_all": "yes"}})
            .to_string(),
        ] {
            let reply = post(write.clone(), body.clone()).await;
            envelope(&reply, 400, "invalid_request", false);
        }
        for body in [
            json!({"path": "/x", "if_match": "absent", "content": ""}),
            json!({"path": "/x", "if_match": sha, "content": long(MAX_CONTENT)}),
            json!({"path": "/x", "if_match": sha, "content": "a\u{0}b", "encoding": "utf-8"}),
            json!({"path": "/x", "if_match": sha, "content": "YWI=", "encoding": "base64"}),
            json!({"path": "/x", "if_match": sha, "content": "AAAA".repeat(MAX_CONTENT / 3),
                   "encoding": "base64"}),
            json!({"path": "/x", "if_match": sha, "content": null, "encoding": null,
                   "edit": {"old_string": long(MAX_EDIT_STRING), "new_string": "",
                            "replace_all": null}}),
            json!({"path": "/x", "if_match": sha,
                   "edit": {"old_string": "a", "new_string": long(MAX_EDIT_STRING),
                            "replace_all": true}}),
        ] {
            let reply = post(write.clone(), body.to_string()).await;
            envelope(&reply, 410, "session_expired", false);
        }
        // A body of exactly 5 MiB is read (its escapes decode to under 1 MiB); one byte more is
        // 413. Other routes keep 256 KiB.
        let sized = |n: usize| {
            let head = r#"{"path":"/x","if_match":"absent","content":""#;
            let tail = r#""}"#;
            let room = n - head.len() - tail.len();
            format!(
                "{head}{}{}{tail}",
                "\\u0001".repeat(room / 6),
                "a".repeat(room % 6)
            )
        };
        let body = sized(MAX_FS_WRITE_BODY);
        assert_eq!(body.len(), MAX_FS_WRITE_BODY);
        envelope(
            &post(write.clone(), body).await,
            410,
            "session_expired",
            false,
        );
        let body = sized(MAX_FS_WRITE_BODY + 1);
        envelope(
            &post(write.clone(), body).await,
            413,
            "invalid_request",
            false,
        );
        let body = json!({"path": format!("/{}", long(MAX_BODY))}).to_string();
        envelope(
            &post(read.clone(), body).await,
            413,
            "invalid_request",
            false,
        );
        // No request started an adapter.
        assert!(!dir.path().join("adapter-ran").exists());
    }

    #[tokio::test]
    async fn api_validates_sudo_fields() {
        let dir = tempfile::tempdir().unwrap();
        let (app, agent) = app(dir.path()).await;
        let agent = &agent;
        let jobs = format!("/api/v1/sessions/{H0}/jobs");
        let post = |body: Value| {
            let (app, jobs) = (app.clone(), jobs.clone());
            async move {
                call(
                    &app,
                    "POST",
                    &jobs,
                    Auth::Agent(agent),
                    None,
                    &body.to_string(),
                )
                .await
            }
        };
        for body in [
            json!({"cmd": "id", "sudo": "yes"}),
            json!({"cmd": "id", "sudo_secret_ref": "dev-sudo"}),
            json!({"cmd": "id", "sudo": false, "sudo_secret_ref": "dev-sudo"}),
            json!({"cmd": "id", "sudo": null, "sudo_secret_ref": "dev-sudo"}),
            json!({"cmd": "id", "sudo": true, "sudo_secret_ref": ""}),
            json!({"cmd": "id", "sudo": true, "sudo_secret_ref": "Dev"}),
            json!({"cmd": "id", "sudo": true, "sudo_secret_ref": ".dev"}),
            json!({"cmd": "id", "sudo": true, "sudo_secret_ref": "a b"}),
            json!({"cmd": "id", "sudo": true, "sudo_secret_ref": "x".repeat(64)}),
            json!({"cmd": "id", "sudo": true, "sudo_secret_ref": 7}),
            json!({"cmd": "id", "sudo": true, "tty": true}),
            json!({"cmd": "id", "sudo": true, "stdin": true}),
        ] {
            let reply = post(body.clone()).await;
            envelope(&reply, 400, "invalid_request", false);
        }
        for body in [
            json!({"cmd": "id", "sudo": true}),
            json!({"cmd": "id", "sudo": true, "sudo_secret_ref": "dev-sudo"}),
            json!({"cmd": "id", "sudo": true, "sudo_secret_ref": "0.a_b-c"}),
            json!({"cmd": "id", "sudo": true, "sudo_secret_ref": "x".repeat(63),
                   "tty": false, "stdin": false}),
            json!({"cmd": "id", "sudo": false, "tty": true, "stdin": true}),
            json!({"cmd": "id", "sudo": null, "sudo_secret_ref": null}),
        ] {
            let reply = post(body.clone()).await;
            envelope(&reply, 410, "session_expired", false);
        }
        // The name waits for the vault, which reads the value when the job starts.
        let run = run_request(br#"{"cmd":"id","sudo":true,"sudo_secret_ref":"dev-sudo"}"#).unwrap();
        assert_eq!(run.job.sudo, Some(SudoJob { secret: None }));
        assert_eq!(run.sudo_secret_ref.as_deref(), Some("dev-sudo"));
        let run = run_request(br#"{"cmd":"id","sudo":true}"#).unwrap();
        assert_eq!(run.job.sudo, Some(SudoJob { secret: None }));
        assert_eq!(run.sudo_secret_ref, None);
        let run = run_request(br#"{"cmd":"id","sudo":false}"#).unwrap();
        assert_eq!(run.job.sudo, None);
        assert!(!dir.path().join("adapter-ran").exists());
    }

    #[test]
    fn requests_get_their_defaults() {
        let Run {
            job: run,
            justification,
            ..
        } = run_request(br#"{"cmd":"true"}"#).unwrap();
        assert_eq!(justification, None);
        assert!(run.login && !run.stdin && run.shell.is_none() && run.workdir.is_none());
        assert_eq!(
            (run.yield_ms, run.timeout_ms, run.max_output_tokens),
            (10_000, None, 5000)
        );
        let run =
            run_request(br#"{"cmd":"x","env":{"B":"2","A":"1"},"login":false,"timeout_ms":1500}"#)
                .unwrap()
                .job;
        assert_eq!(
            run.env,
            [("B".into(), "2".into()), ("A".into(), "1".into())]
        );
        assert!(!run.login);
        assert_eq!(run.timeout_ms, Some(1500));
        let w = write_request(J0, b"").unwrap();
        assert_eq!(
            (
                w.chars.as_str(),
                w.eof,
                w.signal,
                w.offset,
                w.yield_ms,
                w.max_output_tokens
            ),
            ("", false, None, 0, 10_000, 5000)
        );
        let w = write_request(J0, br#"{"signal":"STOP","yield_ms":0}"#).unwrap();
        assert_eq!((w.signal, w.yield_ms), (Some(JobSignal::Stop), 0));
    }

    #[test]
    fn errors_hide_env_values() {
        let secret = "s3cr3t-value";
        for body in [
            json!({"cmd": "x", "env": {"1BAD": secret}}),
            json!({"cmd": "x", "env": {"A": format!("{secret}\u{0}")}}),
            json!({"cmd": "x", "env": {"A": secret.repeat(10_000)}}),
        ] {
            let e = run_request(body.to_string().as_bytes()).unwrap_err();
            assert!(!e.message.contains(secret), "{}", e.message);
        }
    }

    #[test]
    fn api_token_has_no_debug() {
        // The dev token is gone; what holds a token, a proof or a key now implements no
        // `Debug`. A compile-time assertion: if a type implemented `Debug`, `T::some_item` would
        // be ambiguous between the two impls, and this wouldn't compile.
        trait AmbiguousIfDebug<A> {
            fn some_item() {}
        }
        impl<T: ?Sized> AmbiguousIfDebug<()> for T {}
        struct IsDebug;
        impl<T: ?Sized + std::fmt::Debug> AmbiguousIfDebug<IsDebug> for T {}
        use salsa_control::oauth::{access, assertion, client, jws};
        let _ = <access::Minted as AmbiguousIfDebug<_>>::some_item;
        let _ = <access::Checked<'_> as AmbiguousIfDebug<_>>::some_item;
        let _ = <access::AccessTokens as AmbiguousIfDebug<_>>::some_item;
        let _ = <salsa_control::oauth::Oauth as AmbiguousIfDebug<_>>::some_item;
        let _ = <assertion::Input<'_> as AmbiguousIfDebug<_>>::some_item;
        let _ = <jws::Jws as AmbiguousIfDebug<_>>::some_item;
        let _ = <client::ClientKey as AmbiguousIfDebug<_>>::some_item;
        let _ = <crate::oauth::testing::TestAgent as AmbiguousIfDebug<_>>::some_item;

        // A minted token zeroizes on drop.
        fn zeroizes_on_drop<T: zeroize::ZeroizeOnDrop>(_: &T) {}
        let tokens = access::AccessTokens::new(
            std::sync::Arc::new(salsa_control::shared::Memory::default()),
            std::sync::Arc::new(salsa_control::oidc::SystemClock),
            "e-0123456789abcdef01234567",
            true,
        );
        let minted = tokens.mint("dev", "0ZcOCORZNYy-DWpqq30jZyJGHTN0d2HglBV3uiguA4I");
        zeroizes_on_drop(&minted.token);

        // A proof's Debug, where one has it, shows the thumbprint and never the token.
        let bound = salsa_control::oauth::dpop::Bound {
            token: &minted.token,
            jkt: "0ZcOCORZNYy-DWpqq30jZyJGHTN0d2HglBV3uiguA4I",
        };
        for debug in [format!("{bound:?}"), format!("{bound:#?}")] {
            assert!(debug.contains("0ZcOCORZNYy"), "{debug}");
            assert!(!debug.contains(minted.token.as_str()), "{debug}");
            assert!(!debug.contains(&minted.token[10..40]), "{debug}");
        }
    }
}
