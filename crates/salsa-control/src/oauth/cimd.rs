//! The authorization server's rules on what clients send: CIMD
//! client IDs, Client ID Metadata Documents, redirect URIs and their matching, and the resource.
//! Each refusal is a message that names the rule.

use serde_json::Value;
use url::Url;

use super::clients::{MAX_REDIRECT_URIS, check_display_name};

/// The longest CIMD client ID, and the longest redirect URI a client registers, in bytes.
pub const MAX_CLIENT_ID: usize = 512;
pub const MAX_REDIRECT_URI: usize = 512;
/// The longest `redirect_uri` an authorization request may send, in bytes.
pub const MAX_REQUEST_REDIRECT_URI: usize = 1024;
/// The largest document accepted, in bytes.
pub const CIMD_MAX_BYTES: usize = 5120;

/// The hosts of a loopback redirect URI (with the scheme `http`).
const LOOPBACK_HOSTS: [&str; 3] = ["localhost", "127.0.0.1", "[::1]"];

/// A CIMD client ID: at most 512 bytes; a URL whose serialization is itself, byte
/// for byte (so a lowercase scheme and host, and no `:443`); `https`, with a host and no userinfo,
/// query or fragment; a path other than `/` with no `.` or `..` segment, in any spelling.
pub fn check_client_id(client_id: &str) -> Result<Url, String> {
    let not = |why: &str| Err(format!("the client_id {client_id:?} {why}"));
    if client_id.len() > MAX_CLIENT_ID {
        return not("is longer than 512 bytes");
    }
    let Ok(url) = Url::parse(client_id) else {
        return not("isn't a URL");
    };
    if url.as_str() != client_id {
        return not("isn't in its normal form (a lowercase scheme and host, no default port)");
    }
    if url.scheme() != "https" || url.host_str().is_none() {
        return not("isn't an https URL with a host");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return not("has userinfo");
    }
    if url.query().is_some() || url.fragment().is_some() {
        return not("has a query or a fragment");
    }
    if url.path() == "/" {
        return not("has no path");
    }
    let dots = url.path().split('/').any(|segment| {
        let segment = segment.to_ascii_lowercase().replace("%2e", ".");
        segment == "." || segment == ".."
    });
    if dots {
        return not("has a . or .. segment");
    }
    Ok(url)
}

/// A redirect URI's shape: at most `max` bytes, an absolute URL with no fragment and
/// no userinfo, either `https` or `http` on a loopback host. The parsed URL.
pub fn check_redirect_uri(uri: &str, max: usize) -> Result<Url, String> {
    let not = |why: &str| Err(format!("the redirect URI {uri:?} {why}"));
    if uri.len() > max {
        return not(&format!("is longer than {max} bytes"));
    }
    let Ok(url) = Url::parse(uri) else {
        return not("isn't an absolute URL");
    };
    if url.fragment().is_some() {
        return not("has a fragment");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return not("has userinfo");
    }
    match url.scheme() {
        "https" if url.host_str().is_some() => Ok(url),
        "http" if is_loopback(&url) => Ok(url),
        _ => not("must be https, or http on localhost, 127.0.0.1 or [::1]"),
    }
}

/// Whether `url` is a loopback redirect URI: `http`, with the host `localhost`, `127.0.0.1` or
/// `[::1]`.
pub fn is_loopback(url: &Url) -> bool {
    url.scheme() == "http" && url.host_str().is_some_and(|h| LOOPBACK_HOSTS.contains(&h))
}

/// Whether a request's `redirect_uri` matches a registered one: byte for byte, or,
/// for a loopback one, the same scheme, host, path and query with any port in the request
/// (RFC 8252 §7.3).
pub fn redirect_matches(registered: &str, requested: &str) -> bool {
    if registered == requested {
        return true;
    }
    let (Ok(r), Ok(q)) = (Url::parse(registered), Url::parse(requested)) else {
        return false;
    };
    is_loopback(&r)
        && is_loopback(&q)
        && r.host_str() == q.host_str()
        && r.path() == q.path()
        && r.query() == q.query()
        && q.fragment().is_none()
        && q.username().is_empty()
        && q.password().is_none()
}

/// A redirect URI's host, with its port when it has one: what the consent page shows.
pub fn redirect_host(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// Whether a request's `resource` names the cell's MCP server `res`: equal once both are parsed,
/// so an uppercase scheme or host matches, but another path doesn't.
pub fn same_resource(resource: &str, res: &str) -> bool {
    matches!((Url::parse(resource), Url::parse(res)), (Ok(a), Ok(b)) if a == b)
}

/// What a valid document says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    pub client_name: String,
    pub redirect_uris: Vec<String>,
    /// Whether `grant_types` has `refresh_token`.
    pub refresh: bool,
}

/// A Client ID Metadata Document's rules, for the client ID `client_id`. Members
/// other than these are ignored, and nothing they name is fetched.
pub fn check_document(client_id: &str, body: &[u8]) -> Result<Document, String> {
    let Ok(Value::Object(doc)) = serde_json::from_slice::<Value>(body) else {
        return Err("the document isn't one JSON object".into());
    };
    if doc.get("client_id").and_then(Value::as_str) != Some(client_id) {
        return Err("its client_id isn't the URL it was fetched from".into());
    }
    let client_name = doc
        .get("client_name")
        .and_then(Value::as_str)
        .ok_or("it has no client_name string")?;
    check_display_name(client_name).map_err(|_| {
        "its client_name must be 1–100 characters, with no control character".to_owned()
    })?;
    let uris = doc
        .get("redirect_uris")
        .and_then(Value::as_array)
        .filter(|a| (1..=MAX_REDIRECT_URIS).contains(&a.len()))
        .ok_or("its redirect_uris must be an array of 1–10 strings")?;
    let mut redirect_uris = Vec::with_capacity(uris.len());
    for uri in uris {
        let uri = uri
            .as_str()
            .ok_or("its redirect_uris must be an array of 1–10 strings")?;
        check_redirect_uri(uri, MAX_REDIRECT_URI)
            .map_err(|e| format!("in its redirect_uris, {e}"))?;
        redirect_uris.push(uri.to_owned());
    }
    match doc.get("token_endpoint_auth_method") {
        None => {}
        Some(Value::String(m)) if m == "none" => {}
        Some(_) => {
            return Err(
                "its token_endpoint_auth_method must be none: only public clients are accepted"
                    .into(),
            );
        }
    }
    if doc.contains_key("client_secret") || doc.contains_key("client_secret_expires_at") {
        return Err("it has a client_secret: only public clients are accepted".into());
    }
    let strings = |name: &str| -> Result<Option<Vec<&str>>, String> {
        let Some(v) = doc.get(name) else {
            return Ok(None);
        };
        v.as_array()
            .and_then(|a| a.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
            .map(Some)
            .ok_or_else(|| format!("its {name} must be an array of strings"))
    };
    let grant_types = strings("grant_types")?;
    if grant_types
        .as_ref()
        .is_some_and(|g| !g.contains(&"authorization_code"))
    {
        return Err("its grant_types don't include authorization_code".into());
    }
    if strings("response_types")?.is_some_and(|r| !r.contains(&"code")) {
        return Err("its response_types don't include code".into());
    }
    Ok(Document {
        client_name: client_name.to_owned(),
        redirect_uris,
        refresh: grant_types.is_some_and(|g| g.contains(&"refresh_token")),
    })
}
