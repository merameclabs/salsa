//! MCP 2026-07-28 at `POST /mcp`, for agents' principals in both modes:
//! stateless, over Streamable HTTP, on the agent sessions of `/api/v1`. A client of an older MCP
//! is served its tools too, with a bearer token ([`older`]).
//!
//! - **Checks, in order:** a method but POST is 405; a foreign `Origin` 403; no DPoP-bound access
//!   token and fresh proof, or in login mode no valid Bearer client token of a hosted client,
//!   401, with `WWW-Authenticate` ([`crate::oauth::authenticate_mcp`]); a body
//!   over 5 MiB 413; then JSON-RPC: one message, a notification answered 202, a request
//!   validated by [`validate`] (its metadata and the `MCP-Protocol-Version`, `Mcp-Method`,
//!   `Mcp-Name` and `Mcp-Param-Handle` headers).
//! - **Methods:** `server/discover`, `tools/list` (`api/mcp-tools.json`, as it is) and
//!   `tools/call` ([`tools`]). A request that declares the MCP Apps UI capability ([`apps`])
//!   is also served `resources/list` and `resources/read` (the live view),
//!   and its `tools/list` adds `_meta.ui` to two tools and ends with the two app-only tools of
//!   `api/mcp-app-tools.json`, which only such a request may call. Every result has
//!   `resultType` and `serverInfo`.
//! - **Responses:** JSON, or for a `tools/call` with a `progressToken`, an SSE stream of
//!   progress notifications every 3 s and then the response. A client that goes away drops the
//!   call's future, which ends the call.
//! - **Recording**: a `tools/call` whose `handle` names an open session of
//!   the caller is recorded in that session, its raw body and its reply byte-exact; a
//!   `session_open`, in the session it opened or reused. `live_view_ticket`'s isn't: its reply
//!   holds a ticket.

pub(crate) mod apps;
pub(crate) mod confirm;
pub(crate) mod hosts;
pub(crate) mod older;
pub(crate) mod once;
pub(crate) mod tools;

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::{Arc, LazyLock, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::header::{
    ALLOW, CACHE_CONTROL, CONTENT_TYPE, HeaderName, USER_AGENT, WWW_AUTHENTICATE,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Map, Value, json};
use tokio::time::{Instant, Interval, MissedTickBehavior};

use crate::api::MAX_FS_WRITE_BODY;
use crate::{AppState, agent};
pub(crate) use salsa_ledger::state;

/// The protocol version served; to clients of an older one, [`older`] is.
pub const VERSION: &str = "2026-07-28";

/// The tool definitions, served as they are.
pub const TOOLS: &str = include_str!("../../../../api/mcp-tools.json");

static TOOL_LIST: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(TOOLS).expect("api/mcp-tools.json is JSON"));

/// How long hosts may cache `server/discover`, `tools/list` and `resources/list`.
const TTL_MS: u64 = 3_600_000;

/// How often a call with a `progressToken` gets a progress notification.
const PROGRESS_EVERY: Duration = Duration::from_secs(3);

/// `server/discover`'s `instructions`: how a model uses the tools, in at most 2,000 bytes.
const INSTRUCTIONS: &str = "Salsa runs shell commands and reads and writes files on SSH targets, \
and sees and drives VNC and RDP desktops. Open a session with session_open (target: left out, the \
answer names yours; open_key: your choice) and keep its handle for the other tools; opening again with the same open_key returns \
the same session. On a desktop, session_open also returns the screen as an image; observe shows it \
again (if_changed_since=frame skips an unchanged screen, region zooms in), and act clicks, drags, \
scrolls and types in the image's coordinates (never a region's), then returns the screen once it \
settles (settle). stale_observation means the screen changed under the act and nothing ran: look at \
its screen, then act again. shell_run runs a \
command and waits up to 25 s: on status=running the job goes on there: \
continue with wait_event (job, offset = the result's next_offset) until it ends; never run the \
command again. To change a file, read it with fs_read and pass its sha256 to fs_write as if_match \
(or \"absent\" to create one). A retry of an acting call with the same arguments within 2 s, or \
with the same call_id, runs once and returns the first result (replayed=true). Acting calls on a \
session run one at a time; parallel work uses distinct run_ids, one lane each. To keep a run's \
sessions its own, pass run_id RUN/LANE on every call, RUN unguessable (a UUID): a session opened \
in a run answers only that run; subagents sharing its handle each take a RUN/LANE. Some actions \
need the user's confirmation: your client may ask them (input_required), or the result is \
approval_required: wait with wait_event (approval_id), then make the same call again; \
policy_denied means no. agent_killed means a person stopped this agent: stop, and tell the user; \
rate_limited means a limit was reached: wait retry_after seconds. If a person takes over or \
pauses a session, its calls fail with control_revoked or paused: call wait_event with only the \
handle until it says lease_returned, then use its step.";

/// The member of a request's `_meta` that asks, with `true`, for a tool result's
/// `structuredContent`: the same members as the text, for a program. Without it a result has
/// none, since hosts give their model that in place of the text, or of the picture too.
pub const STRUCTURED: &str = "salsa/structuredContent";

/// The header that asks for the same, with `true`, for a program that can't set `_meta`.
pub const STRUCTURED_HEADER: &str = "salsa-structured-content";

const MCP_PROTOCOL_VERSION: HeaderName = HeaderName::from_static("mcp-protocol-version");
const MCP_METHOD: HeaderName = HeaderName::from_static("mcp-method");
const MCP_NAME: HeaderName = HeaderName::from_static("mcp-name");
const MCP_PARAM_HANDLE: HeaderName = HeaderName::from_static("mcp-param-handle");
const X_ACCEL_BUFFERING: HeaderName = HeaderName::from_static("x-accel-buffering");

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
pub(crate) const INTERNAL_ERROR: i64 = -32603;
const HEADER_MISMATCH: i64 = -32020;
const UNSUPPORTED_VERSION: i64 = -32022;

/// A JSON-RPC error, with its HTTP status.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RpcError {
    pub(crate) status: StatusCode,
    pub(crate) code: i64,
    pub(crate) message: String,
    pub(crate) data: Option<Value>,
}

impl RpcError {
    pub(crate) fn new(status: StatusCode, code: i64, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            data: None,
        }
    }

    fn bad(code: i64, message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code, message)
    }

    fn mismatch(message: impl Into<String>) -> Self {
        Self::bad(HEADER_MISMATCH, message)
    }

    pub(crate) fn params(message: impl Into<String>) -> Self {
        Self::bad(INVALID_PARAMS, message)
    }

    /// The response: with the request's `id`, or without an `id` member when it isn't known.
    fn response(self, id: Option<&Value>) -> Response {
        let status = self.status;
        json_response(status, &self.body(id))
    }

    /// The JSON-RPC error message.
    fn body(self, id: Option<&Value>) -> Value {
        let mut error = json!({"code": self.code, "message": self.message});
        if let Some(data) = self.data {
            error["data"] = data;
        }
        let mut body = json!({"jsonrpc": "2.0"});
        if let Some(id) = id {
            body["id"] = id.clone();
        }
        body["error"] = error;
        body
    }
}

/// A JSON-RPC response with `result`.
fn rpc_result(id: Value, result: Value) -> Value {
    let mut body = json!({"jsonrpc": "2.0", "id": id});
    body["result"] = result;
    body
}

fn json_response(status: StatusCode, body: &Value) -> Response {
    (status, Json(body)).into_response()
}

/// Every request to `/mcp`.
pub(crate) async fn handle(
    State(state): State<AppState>,
    method: Method,
    uri: axum::http::Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    // What a host sends: the MCP headers' values, and only the names of
    // the others, since a token travels in one.
    tracing::debug!(
        method = %method,
        protocol_version = ?headers.get(&MCP_PROTOCOL_VERSION),
        mcp_method = ?headers.get(&MCP_METHOD),
        mcp_name = ?headers.get(&MCP_NAME),
        user_agent = ?headers.get(USER_AGENT),
        headers = %headers.keys().map(HeaderName::as_str).collect::<Vec<_>>().join(","),
        "mcp request"
    );
    if method != Method::POST {
        return (StatusCode::METHOD_NOT_ALLOWED, [(ALLOW, "POST")]).into_response();
    }
    if !crate::http::same_origin(&state, &headers) {
        return RpcError::new(
            StatusCode::FORBIDDEN,
            INVALID_REQUEST,
            "cross-origin requests to /mcp are refused",
        )
        .response(None);
    }
    // A call on a session another node holds, or an open that reuses one or opens another
    // node's sandbox target, is carried there whole, before it is authenticated: that node
    // checks the token and its proof, once.
    // An older client's is carried once its token is checked and its body read (below).
    let may_be_older = older::may_be(&headers);
    let body = if may_be_older {
        body
    } else {
        match carry(&state, &method, &uri, &headers, body).await {
            Ok(answer) => return answer,
            Err(body) => body,
        }
    };
    let principal = match crate::oauth::authenticate_mcp(&state, &method, &uri, &headers).await {
        Ok(principal) => principal,
        // The store's part: 503 `store_away` while it is away, retryable, else 500. Its `data`
        // names the API's code, as a tool error's `structuredContent` does.
        Err(refusal) if let Some(e) = refusal.store_error() => {
            let mut rpc = RpcError::new(e.code.status(), INTERNAL_ERROR, e.message.clone());
            rpc.data = Some(json!({"code": e.code.as_str(), "retryable": e.retryable()}));
            return rpc.response(None);
        }
        Err(refusal) => {
            let mut response = RpcError::new(
                StatusCode::UNAUTHORIZED,
                INVALID_REQUEST,
                refusal.message("/mcp"),
            )
            .response(None);
            let prm = state.authz.as_ref().map(|a| a.prm.as_str());
            for challenge in refusal.mcp_challenges(prm) {
                response.headers_mut().append(
                    WWW_AUTHENTICATE,
                    HeaderValue::try_from(challenge).expect("a challenge is a header value"),
                );
            }
            return response;
        }
    };
    let body = match crate::api::read_body(&headers, body, MAX_FS_WRITE_BODY).await {
        Ok(body) => body,
        Err(e) => return RpcError::new(e.code.status(), INVALID_REQUEST, e.message).response(None),
    };
    // The raw body is kept only until it is known whether the call names a session: an
    // fs_write's can be 5 MiB.
    let parsed = serde_json::from_slice(&body);
    let message: Value = match parsed {
        Ok(message) => message,
        Err(e) => {
            return RpcError::bad(PARSE_ERROR, format!("the body isn't JSON: {e}")).response(None);
        }
    };
    tracing::debug!(
        rpc_method = ?message.get("method"),
        meta_version = ?message.pointer("/params/_meta/io.modelcontextprotocol~1protocolVersion"),
        params_version = ?message.pointer("/params/protocolVersion"),
        "mcp message"
    );
    let request = match classify(message) {
        Ok(Some(request)) => request,
        Ok(None) => return StatusCode::ACCEPTED.into_response(),
        Err(e) => return e.response(None),
    };
    let id = request.id.clone();
    let older = may_be_older && !older::names_its_version(&request);
    let (request, body) = if !older {
        (request, body)
    } else if older::dpop(&headers) {
        return older::refused_dpop().response(Some(&id));
    } else {
        match older::asked(request) {
            Ok(older::Asked::Answer(result)) => {
                return json_response(StatusCode::OK, &rpc_result(id, result));
            }
            Ok(older::Asked::Tools(request)) => {
                match older::carry(&state, &method, &uri, &headers, &request, body).await {
                    Ok(answer) => return answer,
                    Err(body) => (request, body),
                }
            }
            Err(e) => return older::error(e).response(Some(&id)),
        }
    };
    match dispatch(state, principal, &headers, request, older) {
        Ok(Answer::Result(result)) => {
            let result = if older { older::result(result) } else { result };
            drop(body);
            json_response(StatusCode::OK, &rpc_result(id, result))
        }
        Ok(Answer::Call(mut call)) => {
            let head = crate::calls::Head::mcp(
                &method,
                &uri,
                &headers,
                call.tool,
                &id,
                call.arguments.get("run_id"),
                call.traceparent.as_ref(),
            );
            let recording = call.recording(head, body);
            let whole =
                (recording.is_some() && !call.structured).then(crate::calls::Whole::default);
            let response = call.respond(id, whole.clone()).await;
            match recording {
                Some(recording) => crate::calls::tee(response, recording, whole),
                None => response,
            }
        }
        Err(e) if older => older::error(e).response(Some(&id)),
        Err(e) => e.response(Some(&id)),
    }
}

/// A request that another node answers ([`crate::relay::agent_elsewhere`],
/// [`crate::relay::open_elsewhere`]), carried there; else its body, to serve here. A relayed
/// request, or one with no credentials, is this node's. When the node is gone, the call is this
/// node's to answer (a session it held is expired); when it doesn't answer, the call's answer is
/// `busy`, retryable.
pub(crate) async fn carry(
    state: &AppState,
    method: &Method,
    uri: &axum::http::Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, Body> {
    if crate::relay::relayed(headers) || !headers.contains_key(axum::http::header::AUTHORIZATION) {
        return Err(body);
    }
    let Ok(Some(tool)) = header_value(headers, &MCP_NAME) else {
        return Err(body);
    };
    let (to, bytes) = if tool == "session_open" {
        let bytes = match crate::api::peek_open(headers, body).await {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(body)) => return Err(body),
            Err(e) => {
                return Ok(
                    RpcError::new(e.code.status(), INVALID_REQUEST, e.message).response(None)
                );
            }
        };
        let message: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let arguments = &message["params"]["arguments"];
        let run = agent::run_of(arguments["run_id"].as_str());
        let to = crate::relay::open_elsewhere(
            state,
            run,
            arguments["open_key"].as_str(),
            arguments["target"].as_str(),
        )
        .await;
        match to {
            Some(to) => (to, bytes),
            None => return Err(Body::from(bytes)),
        }
    } else {
        let Ok(Some(handle)) = header_value(headers, &MCP_PARAM_HANDLE) else {
            return Err(body);
        };
        let Some(node) = crate::relay::agent_elsewhere(state, &handle).await else {
            return Err(body);
        };
        match crate::api::read_body(headers, body, MAX_FS_WRITE_BODY).await {
            Ok(bytes) => (crate::relay::Carry::To(node), bytes),
            Err(e) => {
                return Ok(
                    RpcError::new(e.code.status(), INVALID_REQUEST, e.message).response(None)
                );
            }
        }
    };
    carry_to(state, to, &tool, method, uri, headers, bytes, false)
        .await
        .map_err(Body::from)
}

/// The MCP call `bytes` of `tool` carried where `to` says: its answer, or `bytes` when it is this
/// node's after all (the other node is gone, or no node has room). `older`: its client is of an
/// older MCP ([`older`]).
#[allow(clippy::too_many_arguments)]
async fn carry_to(
    state: &AppState,
    to: crate::relay::Carry,
    tool: &str,
    method: &Method,
    uri: &axum::http::Uri,
    headers: &HeaderMap,
    bytes: Bytes,
    older: bool,
) -> Result<Response, Bytes> {
    let node = match to {
        crate::relay::Carry::To(node) => node,
        // A desktop this node has no room for, to the first node with room
        // that holds a place for it; none, and the open is this node's (every node is full).
        crate::relay::Carry::Place(nodes) => {
            let placed =
                crate::relay::carry_placed(state, &nodes, method, uri, headers, &bytes).await;
            return match placed {
                Some((node, Ok(answer))) => {
                    tracing::info!(%node, "carried a desktop's open to a node with room");
                    Ok(answer)
                }
                Some((node, Err(e))) => Ok(busy(
                    &bytes,
                    "the node with room for the desktop",
                    &format!("{node}: {}", e.why()),
                    older,
                )),
                None => Err(bytes),
            };
        }
    };
    tracing::info!(%node, tool, "carrying an MCP call to its session's node");
    let carried = crate::relay::carry(
        state,
        &node,
        method,
        uri,
        headers,
        Body::from(bytes.clone()),
    );
    match carried.await {
        Ok(answer) => Ok(answer),
        Err(crate::relay::NotCarried::Gone) => Err(bytes),
        Err(crate::relay::NotCarried::Unreachable(why)) => {
            Ok(busy(&bytes, "the node that holds the session", &why, older))
        }
    }
}

/// The answer to the MCP call `bytes` carried to a node (`which`) that didn't answer (`why`):
/// the tool error `busy`, retryable, a result as every other (`older`: as an older client's).
fn busy(bytes: &[u8], which: &str, why: &str, older: bool) -> Response {
    let id = serde_json::from_slice::<Value>(bytes)
        .ok()
        .and_then(|m| m.get("id").cloned())
        .unwrap_or(Value::Null);
    let busy = crate::api::ApiError::new(
        crate::api::Code::Busy,
        format!("{which} didn't answer ({why}): try again shortly"),
    );
    let result = complete(tools::error(&busy));
    let result = if older { older::result(result) } else { result };
    json_response(StatusCode::OK, &rpc_result(id, result))
}

/// A JSON-RPC request.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Request {
    pub(crate) id: Value,
    pub(crate) method: String,
    pub(crate) params: Value,
}

/// The message as a request, or `None` for a notification.
pub(crate) fn classify(message: Value) -> Result<Option<Request>, RpcError> {
    let invalid = || {
        RpcError::bad(
            INVALID_REQUEST,
            "the body must be one JSON-RPC 2.0 request or notification",
        )
    };
    let Value::Object(mut m) = message else {
        return Err(invalid());
    };
    if m.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(invalid());
    }
    let Some(Value::String(method)) = m.remove("method") else {
        return Err(invalid());
    };
    let params = m.remove("params").unwrap_or(Value::Null);
    match m.remove("id") {
        None => Ok(None),
        Some(id) if is_id(&id) => Ok(Some(Request { id, method, params })),
        Some(_) => Err(invalid()),
    }
}

/// Whether `value` can be a request's `id` or a `progressToken`: a string or an integer.
fn is_id(value: &Value) -> bool {
    value.is_string() || value.is_i64() || value.is_u64()
}

/// A header's value: trimmed of spaces and tabs, and decoded when it is the base64 sentinel.
/// `None` if absent; an error for a value that isn't text or a sentinel that doesn't decode.
pub(crate) fn header_value(
    headers: &HeaderMap,
    name: &HeaderName,
) -> Result<Option<String>, RpcError> {
    let Some(raw) = headers.get(name) else {
        return Ok(None);
    };
    let bad = || RpcError::mismatch(format!("the {name} header's value isn't valid"));
    let value = std::str::from_utf8(raw.as_bytes())
        .map_err(|_| bad())?
        .trim_matches([' ', '\t']);
    match value
        .strip_prefix("=?base64?")
        .and_then(|v| v.strip_suffix("?="))
    {
        Some(encoded) if value.len() >= "=?base64??=".len() => {
            let bytes = BASE64.decode(encoded).map_err(|_| bad())?;
            String::from_utf8(bytes).map(Some).map_err(|_| bad())
        }
        _ => Ok(Some(value.to_owned())),
    }
}

/// A header value by MCP's rule, the inverse of [`header_value`]: as it is, or `=?base64?…?=`
/// when it has characters outside 0x20–0x7E, a leading or trailing space or tab, or the
/// sentinel's own shape.
pub fn encode_header(value: &str) -> String {
    let plain = value.bytes().all(|b| (0x20..=0x7e).contains(&b))
        && value == value.trim_matches([' ', '\t'])
        && !(value.starts_with("=?base64?") && value.ends_with("?="));
    if plain {
        value.to_owned()
    } else {
        format!("=?base64?{}?=", BASE64.encode(value))
    }
}

/// The text a header carries for an argument: a string itself, an integer its decimal form, a
/// boolean `true` or `false`. No other value has one.
pub fn header_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) if n.is_i64() || n.is_u64() => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// A request that passed [`validate`].
#[derive(Debug)]
pub(crate) struct Valid<'a> {
    pub(crate) params: &'a Map<String, Value>,
    pub(crate) meta: &'a Map<String, Value>,
}

/// The checks of a request's metadata and headers, in order.
pub(crate) fn validate<'a>(
    headers: &HeaderMap,
    request: &'a Request,
) -> Result<Valid<'a>, RpcError> {
    if !headers.contains_key(MCP_PROTOCOL_VERSION) {
        return Err(older::unsaid());
    }
    let Value::Object(params) = &request.params else {
        return Err(RpcError::params("params must be an object, with _meta"));
    };
    let Some(Value::Object(meta)) = params.get("_meta") else {
        return Err(RpcError::params("params._meta is missing"));
    };
    let Some(Value::String(version)) = meta.get("io.modelcontextprotocol/protocolVersion") else {
        return Err(RpcError::params(
            "params._meta needs io.modelcontextprotocol/protocolVersion, a string",
        ));
    };
    if !matches!(
        meta.get("io.modelcontextprotocol/clientCapabilities"),
        Some(Value::Object(_))
    ) {
        return Err(RpcError::params(
            "params._meta needs io.modelcontextprotocol/clientCapabilities, an object",
        ));
    }
    if header_value(headers, &MCP_PROTOCOL_VERSION)?.as_deref() != Some(version) {
        return Err(RpcError::mismatch(
            "the MCP-Protocol-Version header differs from params._meta's protocolVersion",
        ));
    }
    if version != VERSION {
        let mut e = RpcError::bad(
            UNSUPPORTED_VERSION,
            format!("protocol version {version:?} isn't supported: Salsa speaks MCP {VERSION}"),
        );
        e.data = Some(json!({"supported": [VERSION], "requested": version}));
        return Err(e);
    }
    if header_value(headers, &MCP_METHOD)?.as_deref() != Some(request.method.as_str()) {
        return Err(RpcError::mismatch(
            "the Mcp-Method header is missing or differs from the method",
        ));
    }
    if request.method == "tools/call" {
        let Some(Value::String(name)) = params.get("name") else {
            return Err(RpcError::params("tools/call needs params.name, a string"));
        };
        if header_value(headers, &MCP_NAME)?.as_deref() != Some(name.as_str()) {
            return Err(RpcError::mismatch(
                "the Mcp-Name header is missing or differs from params.name",
            ));
        }
        let handle = params
            .get("arguments")
            .and_then(|a| a.get("handle"))
            .filter(|h| !h.is_null());
        // An app-only tool is no tool at all to a client that isn't a UI client:
        // its call is "Unknown tool", whatever its headers.
        let ui = apps::ui_client(meta.get("io.modelcontextprotocol/clientCapabilities"));
        let tool = tools::tool(name)
            .filter(|t| (ui || !apps::APP_NAMES.contains(t)) && !tools::RUN_NAMES.contains(t));
        if let Some(handle) = handle
            && tool.is_some_and(tools::has_handle)
        {
            let header = header_value(headers, &MCP_PARAM_HANDLE)?;
            if header.is_none() || header != header_text(handle) {
                return Err(RpcError::mismatch(
                    "the Mcp-Param-Handle header is missing or differs from the handle argument",
                ));
            }
        }
    }
    Ok(Valid { params, meta })
}

/// The tools `principal` may call, in the file's order: a connector token's,
/// every one for anyone else.
fn tool_list(principal: &salsa_control::Principal) -> Value {
    let tools = TOOL_LIST
        .as_array()
        .expect("api/mcp-tools.json is an array");
    tools
        .iter()
        .filter(|t| {
            t.get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| principal.may_call(name))
        })
        .cloned()
        .collect()
}

/// A method's answer. A call holds the app state, so it is boxed.
enum Answer {
    Result(Value),
    Call(Box<ToolCall>),
}

/// A result, with `resultType` and `serverInfo`.
fn complete(fields: Value) -> Value {
    typed("complete", fields)
}

/// A result of `result_type`, with `serverInfo`.
fn typed(result_type: &str, fields: Value) -> Value {
    let mut result = json!({ "resultType": result_type });
    if let Value::Object(fields) = fields {
        result.as_object_mut().unwrap().extend(fields);
    }
    result["_meta"] = json!({"io.modelcontextprotocol/serverInfo": {
        "name": "salsa",
        "version": env!("CARGO_PKG_VERSION"),
    }});
    result
}

/// A tool call's response message: its result, its `input_required` (never cached), or
/// the JSON-RPC error -32602 (HTTP 200, or the SSE stream's last event).
fn reply_message(id: Value, reply: tools::Reply) -> Value {
    match reply {
        tools::Reply::Complete(fields) => rpc_result(id, complete(fields)),
        tools::Reply::InputRequired(fields) => {
            rpc_result(id, typed("input_required", Value::Object(fields)))
        }
        tools::Reply::Invalid(message) => RpcError::params(message).body(Some(&id)),
    }
}

/// Takes `structuredContent` out of a call's response `message`, which `whole` keeps with it, as
/// it would have been sent (`streamed`: as an event).
fn leave_out_structured(message: &mut Value, streamed: bool, whole: Option<&crate::calls::Whole>) {
    const MEMBER: &str = "structuredContent";
    if message["result"].get(MEMBER).is_none() {
        return;
    }
    if let Some(whole) = whole {
        whole.keep(if streamed {
            event(message)
        } else {
            message.to_string().into()
        });
    }
    if let Some(result) = message["result"].as_object_mut() {
        result.shift_remove(MEMBER);
    }
}

fn dispatch(
    state: AppState,
    principal: salsa_control::Principal,
    headers: &HeaderMap,
    request: Request,
    older: bool,
) -> Result<Answer, RpcError> {
    let valid = if older {
        // As [`older::asked`] leaves it: with no header to check, and `_meta` there.
        let (Some(params), Some(meta)) = (
            request.params.as_object(),
            request.params["_meta"].as_object(),
        ) else {
            return Err(RpcError::params("params must be an object, with _meta"));
        };
        Valid { params, meta }
    } else {
        validate(headers, &request)?
    };
    let fail = |status: StatusCode, code, message: &str| Err(RpcError::new(status, code, message));
    // MCP Apps, for clients that declare them: checked per request.
    let ui = apps::ui_client(valid.meta.get("io.modelcontextprotocol/clientCapabilities"));
    match request.method.as_str() {
        "server/discover" => {
            let capabilities = if ui {
                json!({"tools": {}, "resources": {}})
            } else {
                json!({"tools": {}})
            };
            Ok(Answer::Result(complete(json!({
                "supportedVersions": [VERSION],
                "capabilities": capabilities,
                "instructions": INSTRUCTIONS,
                "ttlMs": TTL_MS,
                "cacheScope": "private",
            }))))
        }
        "resources/list" if ui => Ok(Answer::Result(complete(apps::list()))),
        "resources/read" if ui => {
            let authority = apps::authority(&state, headers);
            Ok(Answer::Result(complete(apps::read(
                &state,
                valid.params,
                &authority,
            )?)))
        }
        "tools/list" => {
            if valid.params.get("cursor").is_some_and(|c| !c.is_null()) {
                return fail(
                    StatusCode::OK,
                    INVALID_PARAMS,
                    "invalid cursor: tools/list has one page",
                );
            }
            let mut tools = tool_list(&principal);
            if ui {
                tools = apps::tools_for_ui(tools, &principal);
            }
            Ok(Answer::Result(complete(json!({
                "tools": tools,
                "ttlMs": TTL_MS,
                "cacheScope": "private",
            }))))
        }
        "tools/call" => {
            let name = valid.params["name"].as_str().unwrap_or_default();
            // An app-only tool is unknown to a client that isn't a UI client, and a runner's own
            // to every MCP client.
            let Some(tool) = tools::tool(name)
                .filter(|t| (ui || !apps::APP_NAMES.contains(t)) && !tools::RUN_NAMES.contains(t))
            else {
                return fail(
                    StatusCode::OK,
                    INVALID_PARAMS,
                    &format!("Unknown tool: {name}"),
                );
            };
            if !matches!(
                valid.params.get("arguments"),
                None | Some(Value::Null | Value::Object(_))
            ) {
                return fail(
                    StatusCode::OK,
                    INVALID_PARAMS,
                    "params.arguments must be an object",
                );
            }
            let progress = valid
                .meta
                .get("progressToken")
                .filter(|t| is_id(t))
                .cloned();
            let traceparent = valid.meta.get("traceparent").cloned();
            let client = valid
                .meta
                .get("io.modelcontextprotocol/clientInfo")
                .and_then(|i| i.get("name"))
                .and_then(Value::as_str);
            let cap = hosts::wait_cap(&state.config.targets.mcp_clients, client);
            let elicit =
                confirm::declared(valid.meta.get("io.modelcontextprotocol/clientCapabilities"));
            let structured = valid.meta.get(STRUCTURED) == Some(&Value::Bool(true))
                || headers
                    .get(STRUCTURED_HEADER)
                    .is_some_and(|v| v.as_bytes() == b"true")
                || (ui && apps::reads_result(tool));
            // Taken, not copied: an fs_write's can be 5 MiB.
            let (arguments, retry) = match request.params {
                Value::Object(mut params) => (
                    match params.remove("arguments") {
                        Some(Value::Object(a)) => a,
                        _ => Map::new(),
                    },
                    confirm::Retry {
                        state: params.remove("requestState"),
                        responses: params.remove("inputResponses"),
                    },
                ),
                _ => (Map::new(), confirm::Retry::default()),
            };
            let authority = apps::authority(&state, headers);
            Ok(Answer::Call(Box::new(ToolCall {
                ctx: tools::Ctx {
                    state,
                    principal,
                    cap,
                    tracker: Arc::new(Mutex::new(tools::Track::default())),
                    opened: None,
                    call: None,
                    elicit,
                    retry,
                    authority,
                    metered: true,
                },
                tool,
                arguments,
                progress,
                traceparent,
                older,
                structured,
            })))
        }
        other => {
            // What this request is served: a UI client's resources too.
            let served = if ui {
                "server/discover, tools/list, tools/call, resources/list and resources/read"
            } else {
                "server/discover, tools/list and tools/call"
            };
            fail(
                StatusCode::NOT_FOUND,
                METHOD_NOT_FOUND,
                &format!(
                    "method {other:?} isn't served: Salsa speaks MCP {VERSION} (stateless), and serves {served}"
                ),
            )
        }
    }
}

/// A `tools/call` to run.
struct ToolCall {
    ctx: tools::Ctx,
    tool: &'static str,
    arguments: Map<String, Value>,
    progress: Option<Value>,
    /// `params._meta.traceparent`: the caller's trace context, as MCP carries it.
    traceparent: Option<Value>,
    /// Whether the client is of an older MCP, whose result has none of the newer members.
    older: bool,
    /// Whether the result keeps its `structuredContent` ([`STRUCTURED`]).
    structured: bool,
}

impl ToolCall {
    /// What records the call: the session its `handle` names, when that is
    /// an open session of the caller in the call's run, or for
    /// `session_open`, the session it opens. `body` is the request's raw body, kept for the record
    /// or dropped.
    fn recording(&mut self, head: crate::calls::Head, body: Bytes) -> Option<crate::calls::For> {
        use crate::calls::{Call, For, Opened, Pending};
        if self.tool == "session_open" {
            let opened = Opened::default();
            self.ctx.opened = Some(opened.clone());
            return Some(For::Pending(Box::new(Pending { opened, head, body })));
        }
        // The live view's ticket is a credential, written nowhere: its call isn't recorded.
        if self.tool == "live_view_ticket" {
            return None;
        }
        let handle = self.arguments.get("handle")?.as_str()?;
        // A malformed run_id names no run, so the call is recorded nowhere.
        let run_id = match self.arguments.get("run_id") {
            None | Some(Value::Null) => None,
            Some(Value::String(r)) if agent::valid_run_id(r) => Some(r.as_str()),
            Some(_) => return None,
        };
        let run = agent::run_of(run_id);
        let agent = self
            .ctx
            .state
            .agents
            .get(&self.ctx.principal, run, handle)?;
        let call = Call::start(&agent, head, Some(&body));
        self.ctx.call = Some(call.number());
        Some(For::Call(call))
    }

    /// The call's answer. With `whole`, what the client isn't sent of it is left there for the
    /// call's record.
    async fn respond(self, id: Value, whole: Option<crate::calls::Whole>) -> Response {
        let Self {
            ctx,
            tool,
            arguments,
            progress,
            traceparent: _,
            older,
            structured,
        } = self;
        let streamed = progress.is_some();
        let arrived = Instant::now();
        let tracker = ctx.tracker.clone();
        let reply_id = id.clone();
        let call = async move {
            let _log = tools::CancelLog(ctx.tracker.clone());
            let mut message = reply_message(reply_id, tools::call(&ctx, tool, arguments).await);
            if older && let Some(result) = message.get_mut("result") {
                *result = older::result(result.take());
            }
            if !structured {
                leave_out_structured(&mut message, streamed, whole.as_ref());
            }
            message
        };
        let Some(token) = progress else {
            return json_response(StatusCode::OK, &call.await);
        };
        let mut ticks = tokio::time::interval_at(arrived + PROGRESS_EVERY, PROGRESS_EVERY);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let stream = Sse {
            call: Some(Box::pin(call)),
            ticks,
            arrived,
            token,
            tracker,
        };
        (
            StatusCode::OK,
            [
                (CONTENT_TYPE, HeaderValue::from_static("text/event-stream")),
                (CACHE_CONTROL, HeaderValue::from_static("no-cache")),
                (X_ACCEL_BUFFERING, HeaderValue::from_static("no")),
            ],
            Body::from_stream(stream),
        )
            .into_response()
    }
}

/// A call's SSE stream: a progress notification every 3 s, then the response, which ends it.
/// Dropping the stream (the client went) drops the call.
struct Sse {
    call: Option<Pin<Box<dyn Future<Output = Value> + Send>>>,
    ticks: Interval,
    arrived: Instant,
    token: Value,
    tracker: tools::Tracker,
}

/// One SSE event: `data: <one line of JSON>` and a blank line.
fn event(message: &Value) -> Bytes {
    Bytes::from(format!("data: {message}\n\n"))
}

impl futures_util::Stream for Sse {
    type Item = Result<Bytes, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let Some(call) = self.call.as_mut() else {
            return Poll::Ready(None);
        };
        if let Poll::Ready(response) = call.as_mut().poll(cx) {
            self.call = None;
            return Poll::Ready(Some(Ok(event(&response))));
        }
        if self.ticks.poll_tick(cx).is_ready() {
            let message = {
                let t = tools::track(&self.tracker);
                match (&t.waiting, &t.job) {
                    (Some(approval), _) => format!("waiting for confirmation {approval}"),
                    (None, Some((job, status))) => format!("job {job} {status}"),
                    (None, None) => "waiting".to_owned(),
                }
            };
            let note = json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {
                "progressToken": self.token,
                "progress": self.arrived.elapsed().as_millis() as u64,
                "message": message,
            }});
            return Poll::Ready(Some(Ok(event(&note))));
        }
        Poll::Pending
    }
}

#[cfg(test)]
mod apps_tests;
#[cfg(test)]
mod tests;
