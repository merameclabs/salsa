//! MCP Apps: the live view, offered only to clients that declare the
//! extension.
//!
//! - **A UI client** is a request whose `_meta` client capabilities' `extensions` hold
//!   `io.modelcontextprotocol/ui` with `text/html;profile=mcp-app` among its `mimeTypes`. Salsa
//!   is stateless, so the test is made on every request.
//! - **For a UI client:** `server/discover` adds `resources`; `tools/list` links `session_open`
//!   and `request_human` to the live view and ends with the app-only tools
//!   (`api/mcp-app-tools.json`); `resources/list` and `resources/read` serve the live view.
//!   Anyone else sees none of it: the app-only tools are unknown tools, and `resources/*`
//!   unknown methods.
//! - **AUTHORITY** is where the view's browser reaches the edge: login mode's public URL's host
//!   (with its port unless it is 443); in `--dev` the request's `Host` when it is a valid
//!   `host[:port]`, else the address the edge listens on. The resource's CSP, the ticket's `url`
//!   and `watch_url` all name it.

use std::sync::LazyLock;

use axum::http::header::HOST;
use axum::http::{HeaderMap, StatusCode};
use serde_json::{Map, Value, json};

use super::RpcError;
use crate::AppState;

/// The extension's id.
pub(crate) const EXTENSION: &str = "io.modelcontextprotocol/ui";
/// The live view's MIME type.
pub(crate) const MIME_TYPE: &str = "text/html;profile=mcp-app";
/// The live view's URI.
pub(crate) const URI: &str = "ui://salsa/live-view";
/// Where the built web client keeps it.
pub(crate) const FILE: &str = "mcp-app/live-view.html";

/// The app-only tools' definitions, served as they are.
pub const APP_TOOLS: &str = include_str!("../../../../api/mcp-app-tools.json");

static APP_TOOL_LIST: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(APP_TOOLS).expect("api/mcp-app-tools.json is JSON"));

/// The app-only tools, in the file's order.
pub(crate) const APP_NAMES: [&str; 2] = ["live_view_ticket", "lease"];

/// The model-visible tools a UI client sees linked to the live view.
const LINKED: [&str; 2] = ["session_open", "request_human"];

/// Whether the live view reads `tool`'s result, which then keeps its `structuredContent` for a UI
/// client.
pub(crate) fn reads_result(tool: &str) -> bool {
    LINKED.contains(&tool) || APP_NAMES.contains(&tool)
}

/// JSON-RPC's code for an unknown resource.
const RESOURCE_NOT_FOUND: i64 = -32002;

/// Whether a request's client capabilities declare MCP Apps with the live view's MIME type.
pub(crate) fn ui_client(capabilities: Option<&Value>) -> bool {
    capabilities
        .and_then(|c| c.get("extensions"))
        .and_then(|e| e.get(EXTENSION))
        .and_then(|u| u.get("mimeTypes"))
        .and_then(Value::as_array)
        .is_some_and(|types| types.iter().any(|t| t.as_str() == Some(MIME_TYPE)))
}

/// `tools/list`'s tools for a UI client: `model`'s, with `_meta.ui` added to the linked ones
/// (after `annotations`), then the app-only tools `principal` may call, as the file has them.
pub(crate) fn tools_for_ui(model: Value, principal: &salsa_control::Principal) -> Value {
    let Value::Array(tools) = model else {
        return model;
    };
    let mut out: Vec<Value> = tools
        .into_iter()
        .map(|mut t| {
            let linked = t
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|n| LINKED.contains(&n));
            if linked && let Value::Object(fields) = &mut t {
                fields.insert("_meta".into(), json!({"ui": {"resourceUri": URI}}));
            }
            t
        })
        .collect();
    let apps = APP_TOOL_LIST
        .as_array()
        .expect("api/mcp-app-tools.json is an array");
    out.extend(
        apps.iter()
            .filter(|t| {
                t.get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| principal.may_call(name))
            })
            .cloned(),
    );
    Value::Array(out)
}

/// `resources/list`'s fields.
pub(crate) fn list() -> Value {
    json!({
        "resources": [{
            "uri": URI,
            "name": "live-view",
            "title": "Salsa live view",
            "description": "A live view of an agent's desktop session, with Pause and Take over.",
            "mimeType": MIME_TYPE,
        }],
        "ttlMs": super::TTL_MS,
        "cacheScope": "private",
    })
}

/// `resources/read`'s fields: the live view's HTML, byte for byte, and its CSP's one connect
/// domain, `wss://AUTHORITY` (`ws://` on plain HTTP).
pub(crate) fn read(
    state: &AppState,
    params: &Map<String, Value>,
    authority: &str,
) -> Result<Value, RpcError> {
    let uri = match params.get("uri") {
        Some(Value::String(uri)) => uri,
        _ => {
            return Err(RpcError::params(
                "resources/read needs params.uri, a string",
            ));
        }
    };
    if uri != URI {
        return Err(RpcError::new(
            StatusCode::OK,
            RESOURCE_NOT_FOUND,
            format!("unknown resource: {uri}"),
        ));
    }
    let Some(html) = &state.live_view else {
        return Err(RpcError::new(
            StatusCode::OK,
            super::INTERNAL_ERROR,
            "this salsa has no live view built in",
        ));
    };
    Ok(json!({"contents": [{
        "uri": URI,
        "mimeType": MIME_TYPE,
        "text": &**html,
        "_meta": {"ui": {
            "csp": {"connectDomains": [format!("{}://{authority}", state.ws_scheme())]},
            "prefersBorder": true,
        }},
    }]}))
}

/// The live view's HTML when the edge starts: `--web-root`'s file, or the built-in web
/// client's; `None` in a build without it.
pub(crate) fn load(config: &crate::EdgeConfig) -> Option<std::sync::Arc<str>> {
    let text = match &config.web_root {
        Some(root) => std::fs::read_to_string(root.join(FILE)).ok()?,
        None => String::from_utf8(config.web_files.get(FILE)?.to_vec()).ok()?,
    };
    Some(text.into())
}

/// Where a live view's browser reaches the edge, for a request with `headers`.
pub(crate) fn authority(state: &AppState, headers: &HeaderMap) -> String {
    if let Some(login) = &state.login {
        return login.browser_authority().to_owned();
    }
    if let Some(host) = headers
        .get(HOST)
        .and_then(|h| h.to_str().ok())
        .filter(|h| valid_authority(h))
    {
        return host.to_owned();
    }
    let public = state.public_url();
    match public.strip_prefix("https://") {
        Some(listening) if valid_authority(listening) => listening.to_owned(),
        _ => state.config.listen.to_string(),
    }
}

/// `host[:port]`: a name, an IPv4 address or a bracketed IPv6 one, and a port of 1–65535; no
/// user, path or anything else.
pub(crate) fn valid_authority(s: &str) -> bool {
    if s.is_empty() || s.len() > 255 || s.contains('@') {
        return false;
    }
    let Ok(authority) = s.parse::<axum::http::uri::Authority>() else {
        return false;
    };
    if authority.as_str() != s {
        return false;
    }
    let host = authority.host();
    let host_ok = if let Some(inner) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        inner.parse::<std::net::Ipv6Addr>().is_ok()
    } else {
        !host.is_empty()
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    };
    // What follows the host, if anything, is `:PORT`, 1–65535.
    let rest = &s[host.len()..];
    let port_ok = match rest.strip_prefix(':') {
        Some(port) => port.parse::<u16>().is_ok_and(|n| n > 0),
        None => rest.is_empty(),
    };
    host_ok && port_ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorities_are_host_and_port_only() {
        for good in [
            "127.0.0.1:8443",
            "localhost",
            "salsa.example.com:443",
            "[::1]:8443",
            "[::1]",
        ] {
            assert!(valid_authority(good), "{good}");
        }
        for bad in [
            "",
            "user@host",
            "host:0",
            "host:99999",
            "host/path",
            "host:",
            "ho st",
            "host:80:80",
            "[::1",
            "evil.example\"><script>",
        ] {
            assert!(!valid_authority(bad), "{bad}");
        }
    }
}
