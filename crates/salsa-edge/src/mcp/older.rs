//! Clients of an older MCP (2025-11-25 and 2025-06-18: VS Code, the MCP SDKs' clients before
//! 2026-07-28) at `POST /mcp`: a handshake first, and none of the headers and `_meta` that
//! [`super::validate`] checks.
//!
//! - **Stateless, as the rest:** `initialize` is answered and nothing is kept, with no
//!   `Mcp-Session-Id`, so any node answers any call.
//! - **What it says of itself grants nothing.** Its capabilities and its name are dropped: it is
//!   offered tools alone, and a held call answers `approval_required` for `wait_event`.
//! - **A bearer token only.** Without the headers, the node a call belongs to is in its body, which
//!   is read once the token is checked, and the other node checks the token again. A DPoP proof is
//!   good for one check, so such a client uses `salsa mcp`.

use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::Response;
use serde_json::{Map, Value, json};

use super::{
    Bytes, INSTRUCTIONS, INVALID_PARAMS, INVALID_REQUEST, MCP_PROTOCOL_VERSION, METHOD_NOT_FOUND,
    Request, RpcError, VERSION, header_value,
};
use crate::AppState;

/// The older versions served; the first answers a client that asks for any other.
pub(crate) const VERSIONS: [&str; 2] = ["2025-11-25", "2025-06-18"];

/// The members of a result that only 2026-07-28 has.
const NEWER_MEMBERS: [&str; 3] = ["resultType", "ttlMs", "cacheScope"];

/// Whether the headers may be an older client's: `MCP-Protocol-Version` is one of [`VERSIONS`], or
/// isn't there, as in an `initialize` and in every request of a client that never sends it (VS Code
/// 1.142.0). The body then says ([`names_its_version`]).
pub(crate) fn may_be(headers: &HeaderMap) -> bool {
    match header_value(headers, &MCP_PROTOCOL_VERSION) {
        Ok(version) => version.is_none_or(|v| VERSIONS.contains(&v.as_str())),
        Err(_) => false,
    }
}

/// Whether the request's credentials are a DPoP-bound token.
pub(crate) fn dpop(headers: &HeaderMap) -> bool {
    headers.get(AUTHORIZATION).is_some_and(|v| {
        let scheme = v
            .as_bytes()
            .split(|&b| b == b' ')
            .next()
            .unwrap_or_default();
        scheme.eq_ignore_ascii_case(b"DPoP")
    })
}

/// The refusal of an older client's DPoP-bound token.
pub(crate) fn refused_dpop() -> RpcError {
    RpcError::new(
        StatusCode::BAD_REQUEST,
        INVALID_REQUEST,
        format!(
            "an agent file's token isn't taken here from a client of an older MCP ({}): run `salsa \
             mcp --agent-file FILE` as its MCP server, or use MCP {VERSION}",
            VERSIONS.join(" or ")
        ),
    )
}

/// Whether the request's `_meta` names its protocol version, as each of 2026-07-28 does and an
/// older client's never does: it is then [`super::validate`]'s, whatever its headers say.
pub(crate) fn names_its_version(request: &Request) -> bool {
    !request.params["_meta"]["io.modelcontextprotocol/protocolVersion"].is_null()
}

/// The refusal of a 2026-07-28 request with no `MCP-Protocol-Version`.
pub(crate) fn unsaid() -> RpcError {
    RpcError::mismatch(
        "the MCP-Protocol-Version header is missing: send it with every request, with the version \
         that params._meta names",
    )
}

/// What a request of an older client comes to.
pub(crate) enum Asked {
    /// Answered here.
    Answer(Value),
    /// `tools/list` or `tools/call`, for [`super::dispatch`].
    Tools(Request),
}

/// `initialize` and `ping`, answered; and a tools request as it is dispatched: with `params` and
/// `_meta`, and without what the client says of itself or a 2026-07-28 retry's members.
pub(crate) fn asked(mut request: Request) -> Result<Asked, RpcError> {
    match request.method.as_str() {
        "initialize" => {
            let wanted = request.params["protocolVersion"].as_str();
            let version = VERSIONS
                .iter()
                .find(|v| Some(**v) == wanted)
                .unwrap_or(&VERSIONS[0]);
            Ok(Asked::Answer(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "salsa", "version": env!("CARGO_PKG_VERSION")},
                "instructions": INSTRUCTIONS,
            })))
        }
        "ping" => Ok(Asked::Answer(json!({}))),
        "tools/list" | "tools/call" => {
            if request.params.is_null() {
                request.params = json!({});
            }
            let Value::Object(params) = &mut request.params else {
                return Err(RpcError::params("params must be an object"));
            };
            params.remove("requestState");
            params.remove("inputResponses");
            let meta = params.entry("_meta").or_insert_with(|| json!({}));
            let Value::Object(meta) = meta else {
                return Err(RpcError::params("params._meta must be an object"));
            };
            meta.retain(|key, _| !key.starts_with("io.modelcontextprotocol/"));
            if request.method == "tools/call" && !request.params["name"].is_string() {
                return Err(RpcError::params("tools/call needs params.name, a string"));
            }
            Ok(Asked::Tools(request))
        }
        // 200, as every error past the token: an older client takes a 404 for the end of a session.
        other => Err(RpcError::new(
            StatusCode::OK,
            METHOD_NOT_FOUND,
            format!(
                "method {other:?} isn't served: a client of MCP {} or {} is served initialize, \
                 ping, tools/list and tools/call",
                VERSIONS[1], VERSIONS[0]
            ),
        )),
    }
}

/// A result without the members an older client doesn't know.
pub(crate) fn result(mut result: Value) -> Value {
    if let Value::Object(fields) = &mut result {
        for member in NEWER_MEMBERS {
            fields.remove(member);
        }
    }
    result
}

/// An older client's `tools/call` that another node answers, carried there, else its body: as
/// [`super::carry`], by the tool and the handle of the body, once its token is checked.
pub(crate) async fn carry(
    state: &AppState,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    request: &Request,
    bytes: Bytes,
) -> Result<Response, Bytes> {
    if crate::relay::relayed(headers) || request.method != "tools/call" {
        return Err(bytes);
    }
    let empty = Map::new();
    let arguments = request.params["arguments"].as_object().unwrap_or(&empty);
    let text = |name: &str| arguments.get(name).and_then(Value::as_str);
    let tool = request.params["name"].as_str().unwrap_or_default();
    let to = if tool == "session_open" {
        let run = crate::agent::run_of(text("run_id"));
        crate::relay::open_elsewhere(state, run, text("open_key"), text("target")).await
    } else {
        match text("handle") {
            Some(handle) => crate::relay::agent_elsewhere(state, handle)
                .await
                .map(crate::relay::Carry::To),
            None => None,
        }
    };
    match to {
        Some(to) => super::carry_to(state, to, tool, method, uri, headers, bytes, true).await,
        None => Err(bytes),
    }
}

/// An error past the token, with the status an older client reads its message under.
pub(crate) fn error(mut e: RpcError) -> RpcError {
    if e.code == INVALID_PARAMS || e.code == METHOD_NOT_FOUND {
        e.status = StatusCode::OK;
    }
    e
}
