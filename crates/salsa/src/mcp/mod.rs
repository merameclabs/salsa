//! `salsa mcp`: a stdio proxy to `salsa serve`'s MCP endpoint, for MCP
//! hosts that start servers as processes, such as Claude Code. It acts as its agent file's
//! principal: a service principal in login mode, `dev` under `salsa serve
//! --dev`.
//!
//! - **stdin:** one JSON-RPC message per line. Each request (a line with an `id`, or one that
//!   doesn't parse) is POSTed to `<url>/mcp` as it arrives, on a connection of its own, with the
//!   MCP headers built from it ([`headers`]). `notifications/cancelled` for a request in flight
//!   closes that request's connection, which the edge takes as cancellation; other notifications
//!   are POSTed.
//! - **stdout:** only JSON-RPC messages, one compact line each, written whole: a JSON answer as
//!   one line, an SSE answer as one line per event ([`Events`]). Failures are `-32603` errors
//!   with the request's `id`, but a refused token request, which is `-32600`.
//! - **Auth:** for every request it reads the agent file, its key and its CA again, so a restarted
//!   `salsa serve --dev` with a new key is picked up; then it opens the request's connection,
//!   fetches a token, and POSTs with a proof. It never retries a request by itself. A
//!   notification whose token is refused is dropped, with a line on stderr.
//! - **EOF on stdin:** every request in flight is dropped (its connection closes), and it exits 0.
//! - **The mode**: the first line that is a JSON-RPC request (it has `method`
//!   and `id`) picks it for the process. `initialize` starts MCP 2025-11-25's [`front`], which
//!   then takes every line; anything else keeps this proxy, unchanged. Lines before it that don't
//!   parse, and notifications, are handled as above and don't pick the mode.

mod front;

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use http_body_util::BodyExt;
use hyper::body::Bytes;
use salsa_edge::mcp::{STRUCTURED_HEADER, encode_header, header_text};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use crate::cli::{Client, ServerArgs, TokenRefused};

/// What a stream that ends without its response becomes.
const BROKEN: &str = "salsa mcp: the connection to salsa serve broke before the answer; the call may or may not have run";

#[derive(clap::Args, Debug)]
#[command(
    after_long_help = "salsa mcp acts through salsa serve's agent API as its agent file's \
principal: a service principal, or under salsa serve --dev its dev agent, dev. \
It finds the agent file as salsa exec does: the one --agent-file names, else $SALSA_AGENT_FILE, \
else dev-agent.json (which salsa serve --dev writes) in --state-dir, else $SALSA_STATE_DIR, else \
salsa serve's default state directory. For every request it reads the agent file and its key \
again, gets an access token (POST /oauth/token) and signs a DPoP proof, so it picks up a \
restarted salsa serve by itself.

Add it to Claude Code with:

  claude mcp add salsa -- /path/to/salsa mcp --agent-file /path/to/agent.json

or in a project's .mcp.json:

  {\"mcpServers\": {\"salsa\": {\"command\": \"/path/to/salsa\", \"args\": [\"mcp\", \"--agent-file\", \"/path/to/agent.json\"]}}}

Add it to VS Code in a workspace's .vscode/mcp.json:

  {\"servers\": {\"salsa\": {\"type\": \"stdio\", \"command\": \"/path/to/salsa\", \"args\": [\"mcp\", \"--agent-file\", \"/path/to/agent.json\"]}}}

and to Cursor in ~/.cursor/mcp.json:

  {\"mcpServers\": {\"salsa\": {\"command\": \"/path/to/salsa\", \"args\": [\"mcp\", \"--agent-file\", \"/path/to/agent.json\"]}}}

Against salsa serve --dev, no agent file is needed: leave --agent-file out.

It speaks MCP 2026-07-28 (stateless) on stdin and stdout, one JSON-RPC message per line, and \
writes diagnostics only to stderr (RUST_LOG sets their level). A host that opens with \
initialize (MCP 2025-11-25 or 2025-06-18, as VS Code, Cursor, the MCP TypeScript SDK and Python \
mcp 1.x clients do) gets that protocol instead: salsa mcp answers initialize itself, carries each \
request to salsa serve as MCP 2026-07-28, and asks the host to confirm a held call with \
elicitation/create. Its eleven tools are session_open, \
session_close, shell_run, shell_write, fs_read, fs_write, wait_event, observe, act, \
request_human and annotate (a host that declares MCP Apps also gets live_view_ticket and lease, for its live \
views): observe and act see and drive a desktop session on a vnc or rdp target, and \
request_human asks the user to take over for a sign-in or a second factor; annotate \
points at, boxes, circles or notes part of a desktop on the views of whoever watches it. Under salsa serve \
--dev the dev agent's sessions are in the page, where a person takes such a request; with an \
agent file (a service principal, whose sessions Salsa's page doesn't show), such a \
request can only run out: no one can take it. For coding agents with \
a shell of their own, salsa exec (see salsa agent-guide) is the recommended path."
)]
pub struct McpArgs {
    /// The agent file: JSON with exactly url (https://HOST:PORT, or http://localhost:PORT for a
    /// Salsa on this machine), principal (a service
    /// principal's name; dev in salsa serve --dev's dev-agent.json), key_file (its PKCS#8 PEM key, mode 0600) and an optional ca_file (PEM
    /// certificates to trust, else the web PKI's); relative paths are relative to the file
    /// [default: $SALSA_AGENT_FILE, else dev-agent.json in the state directory, which salsa
    /// serve --dev writes].
    #[arg(long, value_name = "FILE")]
    pub agent_file: Option<PathBuf>,
    /// salsa serve's URL; MCP is at <URL>/mcp [default: the agent file's url].
    #[arg(long, value_name = "URL")]
    pub url: Option<String>,
    /// salsa serve --dev's state directory, which holds dev-agent.json, when no agent file is
    /// named [default: $SALSA_STATE_DIR, else salsa serve's default].
    #[arg(long, value_name = "DIR")]
    pub state_dir: Option<PathBuf>,
    /// Ask for each tool result's structuredContent, the text's members as JSON, for a program that
    /// reads them. Leave it out for a model: hosts give it the JSON in place of the text, and some
    /// in place of a desktop's picture too.
    #[arg(long)]
    pub structured: bool,
}

/// Runs the proxy until stdin ends.
pub fn mcp(args: McpArgs, default_state: fn() -> Result<PathBuf>) -> ExitCode {
    let runtime = match crate::cli::runtime() {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("salsa mcp: {e:#}");
            return ExitCode::FAILURE;
        }
    };
    let server = Arc::new(ServerArgs {
        json: false,
        agent_file: args.agent_file,
        url: args.url,
        state_dir: args.state_dir,
    });
    let code = runtime.block_on(proxy(server, default_state, args.structured));
    // Nothing is left to wait for: requests in flight were dropped at EOF.
    runtime.shutdown_timeout(std::time::Duration::from_millis(100));
    code
}

/// A request's id, as a key: its JSON text, so that `1` and `"1"` differ.
fn id_key(id: &Value) -> String {
    id.to_string()
}

/// Whether a line is a JSON-RPC request: it has a `method` and an `id`.
fn is_request(message: &Value) -> bool {
    message.get("method").is_some_and(Value::is_string) && message.get("id").is_some()
}

/// The front's upstream: each message POSTed as the proxy POSTs a line.
fn upstream(
    server: Arc<ServerArgs>,
    default_state: fn() -> Result<PathBuf>,
    structured: bool,
) -> front::Upstream {
    Arc::new(move |message: Value, out: Out| {
        let server = server.clone();
        Box::pin(async move {
            let headers = asking(headers(Some(&message)), structured);
            let id = message.get("id").cloned();
            let body = Bytes::from(message.to_string());
            forward(&server, default_state, headers, body, id.as_ref(), &out).await;
        })
    })
}

async fn proxy(
    server: Arc<ServerArgs>,
    default_state: fn() -> Result<PathBuf>,
    structured: bool,
) -> ExitCode {
    let (out, mut lines) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(line) = lines.recv().await {
            let mut bytes = line.into_bytes();
            bytes.push(b'\n');
            if stdout.write_all(&bytes).await.is_err() || stdout.flush().await.is_err() {
                return;
            }
        }
    });
    let in_flight: Arc<Mutex<HashMap<String, AbortHandle>>> = Arc::default();
    let mut mode = Mode::Undecided;
    let mut stdin = BufReader::new(tokio::io::stdin());
    let mut line = Vec::new();
    loop {
        line.clear();
        match stdin.read_until(b'\n', &mut line).await {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                tracing::error!("reading stdin: {e}");
                break;
            }
        }
        while line.last().is_some_and(|b| *b == b'\n' || *b == b'\r') {
            line.pop();
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let message: Option<Value> = serde_json::from_slice(&line).ok();
        if matches!(mode, Mode::Undecided)
            && let Some(m) = message.as_ref().filter(|m| is_request(m))
        {
            mode = if m.get("method").and_then(Value::as_str) == Some("initialize") {
                Mode::Front(front::Front::new(
                    upstream(server.clone(), default_state, structured),
                    out.clone(),
                ))
            } else {
                Mode::Proxy
            };
        }
        if let Mode::Front(front) = &mut mode {
            front.handle(message).await;
            continue;
        }
        let id = message.as_ref().and_then(|m| m.get("id")).cloned();
        if id.is_none()
            && let Some(m) = &message
            && m.get("method").and_then(Value::as_str) == Some("notifications/cancelled")
            && let Some(request) = m.get("params").and_then(|p| p.get("requestId"))
            && let Some(handle) = lock(&in_flight).remove(&id_key(request))
        {
            tracing::debug!(request = %request, "cancelled: closing its connection");
            handle.abort();
            continue;
        }
        let headers = asking(headers(message.as_ref()), structured);
        let body = Bytes::from(std::mem::take(&mut line));
        let (server, out, flights) = (server.clone(), out.clone(), in_flight.clone());
        let key = id.as_ref().map(id_key);
        let task_key = key.clone();
        // Registered before it can run, so that its end finds itself in flight.
        let mut flights_now = lock(&in_flight);
        // Aborting the task (a cancellation) drops its connection, and it writes nothing more.
        let task = tokio::spawn(async move {
            forward(&server, default_state, headers, body, id.as_ref(), &out).await;
            if let Some(k) = task_key {
                lock(&flights).remove(&k);
            }
        });
        if let Some(key) = key {
            flights_now.insert(key, task.abort_handle());
        }
    }
    for (_, handle) in lock(&in_flight).drain() {
        handle.abort();
    }
    if let Mode::Front(front) = mode {
        front.abort_all();
    }
    drop(out);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), writer).await;
    ExitCode::SUCCESS
}

/// What the first request picked for the process.
enum Mode {
    Undecided,
    Proxy,
    Front(front::Front),
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The MCP headers for a request line: `MCP-Protocol-Version`, `Mcp-Method`, and for
/// `tools/call` `Mcp-Name` and `Mcp-Param-Handle`, each when the message has its value. None
/// for a line that doesn't parse.
pub(crate) fn headers(message: Option<&Value>) -> Vec<(&'static str, String)> {
    let Some(message) = message else {
        return Vec::new();
    };
    let mut h = Vec::new();
    let params = message.get("params");
    if let Some(version) = params
        .and_then(|p| p.get("_meta"))
        .and_then(|m| m.get("io.modelcontextprotocol/protocolVersion"))
        .and_then(Value::as_str)
    {
        h.push(("mcp-protocol-version", encode_header(version)));
    }
    let method = message.get("method").and_then(Value::as_str);
    if let Some(method) = method {
        h.push(("mcp-method", encode_header(method)));
    }
    if method == Some("tools/call") {
        if let Some(name) = params.and_then(|p| p.get("name")).and_then(Value::as_str) {
            h.push(("mcp-name", encode_header(name)));
        }
        if let Some(handle) = params
            .and_then(|p| p.get("arguments"))
            .and_then(|a| a.get("handle"))
            .and_then(header_text)
        {
            h.push(("mcp-param-handle", encode_header(&handle)));
        }
    }
    h
}

/// `headers`, with the one that asks for `structuredContent` when `--structured` was given.
fn asking(
    mut headers: Vec<(&'static str, String)>,
    structured: bool,
) -> Vec<(&'static str, String)> {
    if structured {
        headers.push((STRUCTURED_HEADER, "true".to_owned()));
    }
    headers
}

/// A `-32603` error line from the proxy itself.
fn failure(id: Option<&Value>, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id.cloned().unwrap_or(Value::Null),
           "error": {"code": -32603, "message": message}})
    .to_string()
}

/// The answer to a request whose token request was refused: `-32600`, with the request's `id`.
fn refused_line(id: &Value, refused: &TokenRefused) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32600,
           "message": format!("salsa mcp: the server refused the service principal: {refused}")}})
    .to_string()
}

/// Where stdout lines go, each written whole.
type Out = mpsc::UnboundedSender<String>;

/// POSTs one message and writes its answer's lines as they arrive.
async fn forward(
    server: &ServerArgs,
    default_state: fn() -> Result<PathBuf>,
    headers: Vec<(&'static str, String)>,
    body: Bytes,
    id: Option<&Value>,
    out: &Out,
) {
    let (mut client, connection) = match Client::open(server, default_state).await {
        Ok(opened) => opened,
        Err(e) => {
            if let Some(refused) = e.downcast_ref::<TokenRefused>() {
                match id {
                    Some(id) => {
                        let _ = out.send(refused_line(id, refused));
                    }
                    None => eprintln!(
                        "salsa mcp: the server refused the service principal: {refused}; the notification was dropped"
                    ),
                }
                return;
            }
            let _ = out.send(failure(id, &format!("salsa mcp: {e:#}")));
            return;
        }
    };
    // The connection lives in this future, so that dropping it (a cancellation) closes it.
    let exchange = exchange(&mut client, headers, body, id, out);
    tokio::pin!(exchange, connection);
    let mut connected = true;
    let result = loop {
        tokio::select! {
            biased;
            result = &mut exchange => break result,
            _ = &mut connection, if connected => connected = false,
        }
    };
    if let Err(e) = result {
        let _ = out.send(failure(id, &format!("salsa mcp: {e:#}")));
    }
}

async fn exchange(
    client: &mut Client,
    mut headers: Vec<(&'static str, String)>,
    body: Bytes,
    id: Option<&Value>,
    out: &Out,
) -> Result<()> {
    let path = format!("{}/mcp", client.server.base_path);
    headers.insert(
        0,
        ("accept", "application/json, text/event-stream".to_owned()),
    );
    let response = client.send(&path, headers, body).await?;
    let status = response.status().as_u16();
    let sse = response
        .headers()
        .get(hyper::header::CONTENT_TYPE)
        .is_some_and(|v| v.as_bytes().starts_with(b"text/event-stream"));
    let mut body = response.into_body();
    if !sse {
        match body.collect().await {
            Ok(collected) => {
                if let Some(line) = relay(status, &collected.to_bytes(), id) {
                    let _ = out.send(line);
                }
            }
            Err(e) => {
                tracing::debug!("the answer broke: {e}");
                let _ = out.send(failure(id, BROKEN));
            }
        }
        return Ok(());
    }
    let mut events = Events::default();
    let mut answered = false;
    let mut send = |messages: Vec<Value>| {
        for message in messages {
            answered |= answers(&message, id);
            let _ = out.send(message.to_string());
        }
    };
    loop {
        match body.frame().await {
            None => break,
            Some(Ok(frame)) => {
                if let Ok(data) = frame.into_data() {
                    send(events.push(&data));
                }
            }
            Some(Err(e)) => {
                tracing::debug!("the event stream broke: {e}");
                break;
            }
        }
    }
    send(events.finish());
    if !answered {
        let _ = out.send(failure(id, BROKEN));
    }
    Ok(())
}

/// Whether `message` is the response to the request `id`.
fn answers(message: &Value, id: Option<&Value>) -> bool {
    (message.get("result").is_some() || message.get("error").is_some())
        && id.is_none_or(|id| message.get("id") == Some(id))
}

/// A JSON answer as one stdout line: an error without an `id` gets the request's, and a body
/// that isn't JSON-RPC becomes `-32603`. A 202 with no body is no line.
pub(crate) fn relay(status: u16, body: &[u8], id: Option<&Value>) -> Option<String> {
    if body.is_empty() && status == 202 {
        return None;
    }
    let message: Option<Value> = serde_json::from_slice(body).ok();
    let Some(mut message) =
        message.filter(|m| m.is_object() && m.get("jsonrpc") == Some(&json!("2.0")))
    else {
        return Some(failure(
            id,
            &format!("salsa mcp: salsa serve's answer (HTTP {status}) isn't JSON-RPC"),
        ));
    };
    if message.get("error").is_some()
        && message.get("id").is_none()
        && let Some(id) = id
    {
        message["id"] = id.clone();
    }
    Some(message.to_string())
}

/// An SSE parser: each event's `data` lines, joined and parsed as one JSON message.
#[derive(Debug, Default)]
pub(crate) struct Events {
    buf: Vec<u8>,
    data: Vec<String>,
}

impl Events {
    /// The messages of the events that `chunk` completes.
    pub(crate) fn push(&mut self, chunk: &[u8]) -> Vec<Value> {
        // What is buffered holds no line end, so only the new bytes are searched.
        let from = self.buf.len();
        let mut buf = std::mem::take(&mut self.buf);
        buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        let mut start = 0;
        for i in from..buf.len() {
            if buf[i] == b'\n' {
                let raw = &buf[start..i];
                self.line(raw.strip_suffix(b"\r").unwrap_or(raw), &mut out);
                start = i + 1;
            }
        }
        buf.drain(..start);
        self.buf = buf;
        out
    }

    /// The last event, when the stream ended without its blank line.
    pub(crate) fn finish(&mut self) -> Vec<Value> {
        let mut out = Vec::new();
        let rest = std::mem::take(&mut self.buf);
        if !rest.is_empty() {
            self.line(&rest, &mut out);
        }
        self.dispatch(&mut out);
        out
    }

    fn line(&mut self, raw: &[u8], out: &mut Vec<Value>) {
        if raw.is_empty() {
            return self.dispatch(out);
        }
        if raw.starts_with(b":") {
            return;
        }
        let text = String::from_utf8_lossy(raw);
        let (field, value) = text.split_once(':').unwrap_or((&text, ""));
        if field == "data" {
            self.data
                .push(value.strip_prefix(' ').unwrap_or(value).to_owned());
        }
    }

    fn dispatch(&mut self, out: &mut Vec<Value>) {
        if self.data.is_empty() {
            return;
        }
        let data = std::mem::take(&mut self.data).join("\n");
        match serde_json::from_str::<Value>(&data) {
            Ok(message) => out.push(message),
            Err(_) => tracing::warn!("salsa serve sent an event that isn't JSON; dropped"),
        }
    }
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;

    use super::*;

    fn parsed(line: &str) -> Option<Value> {
        serde_json::from_str(line).ok()
    }

    #[test]
    fn mcp_proxy_builds_headers() {
        let call = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"session_close","arguments":{"handle":"sh-000000000000000000000000"},"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}"#;
        assert_eq!(
            headers(parsed(call).as_ref()),
            [
                ("mcp-protocol-version", "2026-07-28".to_owned()),
                ("mcp-method", "tools/call".to_owned()),
                ("mcp-name", "session_close".to_owned()),
                ("mcp-param-handle", "sh-000000000000000000000000".to_owned()),
            ]
        );
        // Not tools/call: no Mcp-Name, even with a name.
        let list = r#"{"jsonrpc":"2.0","id":"a","method":"tools/list","params":{"name":"x","_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}}}"#;
        assert_eq!(
            headers(parsed(list).as_ref()),
            [
                ("mcp-protocol-version", "2026-07-28".to_owned()),
                ("mcp-method", "tools/list".to_owned())
            ]
        );
        // The base64 rule: non-ASCII, padding spaces, the sentinel's shape.
        let named = |name: &str, handle: Value| {
            let m = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                           "params": {"name": name, "arguments": {"handle": handle}}});
            headers(Some(&m))
        };
        let b64 = |s: &str| format!("=?base64?{}?=", BASE64.encode(s));
        assert_eq!(named("ünknown", json!(5))[1], ("mcp-name", b64("ünknown")));
        assert_eq!(named(" pad", json!(5))[1], ("mcp-name", b64(" pad")));
        assert_eq!(named("pad\t", json!(5))[1], ("mcp-name", b64("pad\t")));
        assert_eq!(
            named("=?base64?x?=", json!(5))[1],
            ("mcp-name", b64("=?base64?x?="))
        );
        assert_eq!(
            named("=?base64?abc", json!(5))[1],
            ("mcp-name", "=?base64?abc".into())
        );
        assert_eq!(named("a b", json!(5))[1], ("mcp-name", "a b".into()));
        // A handle that is an integer or a boolean; none for other types.
        assert_eq!(named("t", json!(5))[2], ("mcp-param-handle", "5".into()));
        assert_eq!(
            named("t", json!(true))[2],
            ("mcp-param-handle", "true".into())
        );
        assert_eq!(named("t", json!(" h"))[2], ("mcp-param-handle", b64(" h")));
        for other in [json!(null), json!(1.5), json!({"a": 1}), json!([1])] {
            assert_eq!(named("t", other.clone()).len(), 2, "{other}");
        }
        // No MCP headers for a line that doesn't parse.
        assert!(headers(parsed("{not json").as_ref()).is_empty());
        // --structured asks with every request, and nothing else does.
        assert!(asking(Vec::new(), false).is_empty());
        assert_eq!(
            asking(Vec::new(), true),
            [("salsa-structured-content", "true".to_owned())]
        );

        // Every POST to /mcp also carries the run's access token and a fresh proof by the
        // principal's key, over POST, the URL and the token.
        use salsa_control::oauth::client::ClientKey;
        use salsa_control::oauth::dpop::{Bound, Proofs, Request};
        let key = ClientKey::from_pkcs8(&ClientKey::generate_pkcs8()).unwrap();
        let token = "v4.public.a-token";
        let now = salsa_control::store::now();
        let auth =
            crate::cli::auth_headers(&key, token, "https://127.0.0.1:8443", "POST", "/mcp", now);
        let names: Vec<&str> = auth.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, ["host", "authorization", "dpop"]);
        assert_eq!(auth[0].1.as_str(), "127.0.0.1:8443");
        assert_eq!(auth[1].1.as_str(), format!("DPoP {token}"));
        let proofs = Proofs::new(std::sync::Arc::new(salsa_control::oidc::SystemClock));
        let jkt = key.jwk().thumbprint();
        let request = |method, url| Request {
            method,
            url,
            token: Some(Bound { token, jkt: &jkt }),
        };
        let proof = auth[2].1.as_bytes();
        assert_eq!(
            proofs.check(&[proof], &request("GET", "https://127.0.0.1:8443/mcp")),
            Err(salsa_control::oauth::dpop::Reason::Htm)
        );
        assert!(
            proofs
                .check(&[proof], &request("POST", "https://127.0.0.1:8443/mcp"))
                .is_ok()
        );
        // A fresh proof for each request: the next one is another.
        let again =
            crate::cli::auth_headers(&key, token, "https://127.0.0.1:8443", "POST", "/mcp", now);
        assert_ne!(again[2].1, auth[2].1);
        assert!(
            proofs
                .check(
                    &[again[2].1.as_bytes()],
                    &request("POST", "https://127.0.0.1:8443/mcp")
                )
                .is_ok()
        );
    }

    #[test]
    fn mcp_proxy_relays_answers() {
        // A JSON body: one compact line.
        let body = b"{\n  \"jsonrpc\": \"2.0\", \"id\": 3,\n  \"result\": {\"a\": \"x\\ny\"}\n}";
        assert_eq!(
            relay(200, body, Some(&json!(3))).unwrap(),
            r#"{"jsonrpc":"2.0","id":3,"result":{"a":"x\ny"}}"#
        );
        // An error without an id gets the request's; with one, it keeps its own.
        let no_id = br#"{"jsonrpc":"2.0","error":{"code":-32600,"message":"no token"}}"#;
        assert_eq!(
            relay(401, no_id, Some(&json!("x1"))).unwrap(),
            r#"{"jsonrpc":"2.0","error":{"code":-32600,"message":"no token"},"id":"x1"}"#
        );
        assert_eq!(
            relay(400, no_id, None).unwrap(),
            r#"{"jsonrpc":"2.0","error":{"code":-32600,"message":"no token"}}"#
        );
        // A 401 for a token or a proof the edge refused is relayed as it is, with the request's
        // id; a refused token request is -32600 from the proxy itself.
        let refused = br#"{"jsonrpc":"2.0","error":{"code":-32600,"message":"the DPoP proof was refused (replayed)"}}"#;
        assert_eq!(
            relay(401, refused, Some(&json!(5))).unwrap(),
            r#"{"jsonrpc":"2.0","error":{"code":-32600,"message":"the DPoP proof was refused (replayed)"},"id":5}"#
        );
        let token = crate::cli::TokenRefused {
            body: json!({"error": "invalid_client", "error_description": "its key\nchanged"}),
            error: "invalid_client".into(),
            description: "its key changed".into(),
        };
        assert_eq!(
            refused_line(&json!("t1"), &token),
            r#"{"jsonrpc":"2.0","id":"t1","error":{"code":-32600,"message":"salsa mcp: the server refused the service principal: invalid_client: its key changed"}}"#
        );
        // A 202 is no line; a body that isn't JSON-RPC is -32603 with the request's id.
        assert_eq!(relay(202, b"", None), None);
        for bad in [&b"<html>"[..], b"[]", b"{\"id\":1}", b""] {
            let line: Value =
                serde_json::from_str(&relay(502, bad, Some(&json!(9))).unwrap()).unwrap();
            assert_eq!(line["error"]["code"], -32603, "{bad:?}");
            assert_eq!(line["id"], 9);
            assert!(
                line["error"]["message"]
                    .as_str()
                    .unwrap()
                    .starts_with("salsa mcp:")
            );
        }

        // An SSE body: one line per event, LF and CRLF framing, a multi-line data, and chunks
        // that split lines.
        let mut events = Events::default();
        let stream = "data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\",\"params\":{\"progress\":3000}}\n\n\
                      : a comment\r\n\
                      data: {\"jsonrpc\":\"2.0\",\r\ndata: \"id\":4,\"result\":{}}\r\n\r\n";
        let mut lines = Vec::new();
        for chunk in stream.as_bytes().chunks(7) {
            lines.extend(events.push(chunk));
        }
        lines.extend(events.finish());
        assert_eq!(
            lines.iter().map(Value::to_string).collect::<Vec<_>>(),
            [
                r#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"progress":3000}}"#,
                r#"{"jsonrpc":"2.0","id":4,"result":{}}"#,
            ]
        );
        assert!(!answers(&lines[0], Some(&json!(4))));
        assert!(answers(&lines[1], Some(&json!(4))));
        assert!(
            !answers(&lines[1], Some(&json!("4"))),
            "ids keep their type"
        );
        // A stream that ends without its response: a broken last event is dropped, and the
        // failure is -32603 with the request's id.
        let mut events = Events::default();
        let mut lines = events.push(b"data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\ndata: {\"jsonrpc\"");
        lines.extend(events.finish());
        assert_eq!(lines.len(), 1);
        assert!(!lines.iter().any(|l| answers(l, Some(&json!(4)))));
        let last: Value = serde_json::from_str(&failure(Some(&json!(4)), BROKEN)).unwrap();
        assert_eq!(
            (last["id"].clone(), last["error"]["code"].clone()),
            (json!(4), json!(-32603))
        );
        assert!(
            last["error"]["message"]
                .as_str()
                .unwrap()
                .contains("may or may not have run")
        );
    }
}
