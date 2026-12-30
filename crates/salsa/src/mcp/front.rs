//! `salsa mcp`'s MCP 2025-11-25 front, for local hosts that
//! open with `initialize`: VS Code, Cursor, the MCP TypeScript SDK's clients and Python `mcp` 1.x
//! clients. The edge stays MCP 2026-07-28 and stateless: the front holds the client's
//! `initialize` for the process's life, since a stdio process serves one client, and carries
//! each request upstream as a stateless 2026-07-28 request.
//!
//! - **`initialize`** is answered from an upstream `server/discover`. Its `protocolVersion` is
//!   the client's when that is [`VERSIONS`]' one, else `2025-11-25`. A failure leaves the front
//!   uninitialized, so the client may send it again; after a success, another is `-32600`.
//! - **Upstream `_meta`:** the request's own, plus three keys that replace any the client sent:
//!   the protocol version `2026-07-28`, `initialize`'s `clientInfo` as given, and
//!   `clientCapabilities` holding only the client's `elicitation` and its MCP Apps extension
//!   (`extensions`' `io.modelcontextprotocol/ui`, as given) ([`Init::meta`]). Roots, sampling,
//!   tasks, experimental and other extensions are dropped.
//! - **MCP Apps** (the live view): the edge decides who is a UI client, from that
//!   extension, and its `server/discover` then has `resources`. So does `initialize`'s answer,
//!   and the front serves `resources/list` and `resources/read` upstream, and
//!   `resources/templates/list` (none) itself. `tools/list` and `tools/call` carry the extension,
//!   so the edge adds `_meta.ui` and the app-only tools, as it does for a 2026-07-28 client.
//! - **Methods:** `ping` is answered here, `tools/list` and `tools/call` go upstream, and so do
//!   the resources above for a client the edge offers them; every other request is `-32601`.
//!   Notifications are swallowed, but `notifications/cancelled` for a
//!   request in flight, which ends it ([`Front::handle`]).
//! - **Results** lose the 2026-only members (`resultType`, `ttlMs` and `cacheScope`).
//! - **The MRTR loop** ([`call`]): while the upstream result is `input_required`, each input
//!   request whose key this call hasn't asked yet becomes the client's `elicitation/create`, and
//!   the call goes upstream again with `requestState` and the new `inputResponses` (or the state
//!   alone, while an approval is pending). It stops at a result that isn't `input_required`, at
//!   the client's cancellation, or after [`MAX_ROUNDS`] upstream answers. Each client request is
//!   answered exactly once, unless it was cancelled, and then never.
//! - **Responses from the client** go only to an elicitation of the front's that waits for that
//!   id (`salsa-front-N`); any other is dropped, with a line on stderr.
//! - **Logs** never hold a token, a proof or a `requestState`: the front logs the handshake, and
//!   ids and methods.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;

use super::{BROKEN, Out, answers, id_key, lock};

/// The client versions the front speaks; the first is the answer to any other.
pub(crate) const VERSIONS: [&str; 2] = ["2025-11-25", "2025-06-18"];

/// The upstream protocol.
const UPSTREAM: &str = "2026-07-28";

/// The most upstream answers one `tools/call` gets: `confirm_ttl_s`' maximum (3,600 s) over the
/// edge's 25 s wait cap, so an approval that is still pending has expired by then.
pub(crate) const MAX_ROUNDS: usize = 150;

/// The `-32601` for every request the front doesn't serve.
const UNSERVED: &str = "salsa mcp serves initialize, ping, tools/list and tools/call to MCP \
     2025-11-25 clients, and resources/list and resources/read to those that declare MCP Apps";

/// The MCP Apps extension, which the front carries upstream.
const UI_EXTENSION: &str = "io.modelcontextprotocol/ui";

/// One upstream exchange: POST the message, and send each line of its answer (progress, then
/// the response, or a failure line with the message's id) to the sender, which it drops when
/// done.
pub(crate) type Upstream =
    Arc<dyn Fn(Value, Out) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// What `initialize` fixed for the rest of the process.
#[derive(Debug, Clone)]
pub(crate) struct Init {
    /// The protocol version answered: one of [`VERSIONS`].
    pub(crate) version: &'static str,
    client_info: Value,
    /// The client's `capabilities.elicitation`, as given, if it declared one.
    elicitation: Option<Value>,
    /// The client's `capabilities.extensions["io.modelcontextprotocol/ui"]`, as given.
    ui: Option<Value>,
    /// Whether the edge serves this client resources (its `server/discover` said so): the live
    /// view, for a client that declares MCP Apps.
    resources: bool,
}

impl Init {
    /// A request's upstream `_meta`: its own, with the three keys the front sets.
    fn meta(&self, own: Option<&Value>) -> Value {
        let mut meta = object(own);
        let mut capabilities = Map::new();
        if let Some(e) = &self.elicitation {
            capabilities.insert("elicitation".into(), e.clone());
        }
        if let Some(ui) = &self.ui {
            capabilities.insert("extensions".into(), json!({ UI_EXTENSION: ui }));
        }
        meta.insert(
            "io.modelcontextprotocol/protocolVersion".into(),
            json!(UPSTREAM),
        );
        meta.insert(
            "io.modelcontextprotocol/clientInfo".into(),
            self.client_info.clone(),
        );
        meta.insert(
            "io.modelcontextprotocol/clientCapabilities".into(),
            Value::Object(capabilities),
        );
        Value::Object(meta)
    }
}

/// What the front's tasks share.
struct Shared {
    upstream: Upstream,
    out: Out,
    /// The last `salsa-front-N` sent.
    next: AtomicU64,
    /// The elicitations that wait for the client's response, by id.
    waiting: Mutex<HashMap<String, oneshot::Sender<Value>>>,
}

/// The requests in flight: by their number, each with its [`id_key`] and its task. A client
/// that reuses an id still in flight (which JSON-RPC forbids) still gets each request answered.
type Flights = HashMap<u64, (String, AbortHandle)>;

/// The front: fed the client's messages, one at a time, in order.
pub(crate) struct Front {
    shared: Arc<Shared>,
    init: Option<Arc<Init>>,
    in_flight: Arc<Mutex<Flights>>,
    /// The last request number.
    seq: u64,
}

impl Front {
    pub(crate) fn new(upstream: Upstream, out: Out) -> Self {
        Self {
            shared: Arc::new(Shared {
                upstream,
                out,
                next: AtomicU64::new(0),
                waiting: Mutex::default(),
            }),
            init: None,
            in_flight: Arc::default(),
            seq: 0,
        }
    }

    /// What `initialize` fixed, once it succeeded.
    #[cfg(test)]
    pub(crate) fn init(&self) -> Option<&Init> {
        self.init.as_deref()
    }

    fn send(&self, line: Value) {
        let _ = self.shared.out.send(line.to_string());
    }

    /// Handles one client line: `None` for one that doesn't parse. `initialize` is awaited here,
    /// so nothing else is read until it is answered; calls run as tasks of their own.
    pub(crate) async fn handle(&mut self, message: Option<Value>) {
        let Some(message) = message else {
            return self.send(error(
                &Value::Null,
                -32700,
                "salsa mcp: the line isn't JSON",
            ));
        };
        let id = message.get("id").cloned();
        let method = message.get("method").and_then(Value::as_str);
        match (method, id) {
            (Some(_), Some(id)) => self.request(id, message).await,
            (Some(method), None) => {
                if method == "notifications/cancelled"
                    && let Some(request) = message.get("params").and_then(|p| p.get("requestId"))
                {
                    let key = id_key(request);
                    let mut ended = false;
                    lock(&self.in_flight).retain(|_, (k, handle)| {
                        let end = *k == key;
                        if end {
                            handle.abort();
                            ended = true;
                        }
                        !end
                    });
                    if ended {
                        tracing::debug!(request = %request, "cancelled: ending its call");
                    }
                }
            }
            (None, Some(id)) if answers(&message, None) => {
                let waiter = id
                    .as_str()
                    .and_then(|i| lock(&self.shared.waiting).remove(i));
                match waiter {
                    Some(waiter) => {
                        let _ = waiter.send(message);
                    }
                    None => tracing::warn!(
                        id = %id,
                        "salsa mcp: a response for no request of the front's; dropped"
                    ),
                }
            }
            (None, id) => {
                let id = id.unwrap_or(Value::Null);
                self.send(error(
                    &id,
                    -32600,
                    "salsa mcp: not a JSON-RPC request, notification or response",
                ));
            }
        }
    }

    async fn request(&mut self, id: Value, mut message: Value) {
        let params = message.get_mut("params").map(Value::take);
        match message["method"].as_str().unwrap_or_default() {
            "initialize" if self.init.is_some() => {
                self.send(error(&id, -32600, "salsa mcp: already initialized"));
            }
            "initialize" => self.initialize(id, params.as_ref()).await,
            "ping" => self.send(json!({"jsonrpc": "2.0", "id": id, "result": {}})),
            method @ ("tools/list"
            | "tools/call"
            | "resources/list"
            | "resources/read"
            | "resources/templates/list") => {
                let Some(init) = self.init.clone() else {
                    return self.send(error(&id, -32600, "salsa mcp: send initialize first"));
                };
                if method.starts_with("resources/") && !init.resources {
                    return self.send(error(&id, -32601, UNSERVED));
                }
                if method == "resources/templates/list" {
                    return self.send(
                        json!({"jsonrpc": "2.0", "id": id, "result": {"resourceTemplates": []}}),
                    );
                }
                let params = match params {
                    Some(Value::Object(p)) => p,
                    _ => Map::new(),
                };
                self.spawn(init, id, method, params);
            }
            _ => self.send(error(&id, -32601, UNSERVED)),
        }
    }

    async fn initialize(&mut self, id: Value, params: Option<&Value>) {
        let mut init = match parse_initialize(params) {
            Ok(init) => init,
            Err(member) => {
                return self.send(error(
                    &id,
                    -32602,
                    &format!("salsa mcp: initialize needs {member}"),
                ));
            }
        };
        let own = params.and_then(|p| p.get("_meta"));
        let discover = outgoing(&id, "server/discover", json!({"_meta": init.meta(own)}));
        let answer = post(&self.shared, discover, |_| {}).await;
        let Some(result) = answer.get("result") else {
            // A refused token (-32600) or a failure (-32603), as the proxy relays them.
            return self.send(answer);
        };
        let version = result
            .get("_meta")
            .and_then(|m| m.get("io.modelcontextprotocol/serverInfo"))
            .and_then(|s| s.get("version"))
            .and_then(Value::as_str);
        let instructions = result.get("instructions").and_then(Value::as_str);
        let (Some(version), Some(instructions)) = (version, instructions) else {
            return self.send(error(
                &id,
                -32603,
                "salsa mcp: salsa serve's server/discover result has no serverInfo version or instructions",
            ));
        };
        // The edge offers resources only to a client that declares MCP Apps.
        init.resources = result
            .get("capabilities")
            .and_then(|c| c.get("resources"))
            .is_some();
        let mut capabilities = json!({"tools": {"listChanged": false}});
        if init.resources {
            capabilities["resources"] = json!({"listChanged": false});
        }
        let name = init.client_info["name"].as_str().unwrap_or_default();
        let client_version = init.client_info["version"].as_str().unwrap_or_default();
        tracing::info!(
            "salsa mcp: initialize from {name:?} {client_version}, protocol {} (MCP {UPSTREAM} to salsa serve)",
            init.version
        );
        self.send(json!({"jsonrpc": "2.0", "id": id, "result": {
            "protocolVersion": init.version,
            "capabilities": capabilities,
            "serverInfo": {"name": "salsa", "version": version},
            "instructions": instructions,
        }}));
        self.init = Some(Arc::new(init));
    }

    /// Runs a request that goes upstream (`tools/call` through [`call`], any other through
    /// [`forward`]) as a task, registered in flight before it can run.
    fn spawn(&mut self, init: Arc<Init>, id: Value, method: &str, params: Map<String, Value>) {
        self.seq += 1;
        let seq = self.seq;
        let key = id_key(&id);
        let (shared, flights) = (self.shared.clone(), self.in_flight.clone());
        let method = method.to_owned();
        let mut flights_now = lock(&self.in_flight);
        let task = tokio::spawn(async move {
            let answer = if method == "tools/call" {
                call(&shared, &init, &id, params).await
            } else {
                forward(&shared, &init, &id, &method, params).await
            };
            // Not in flight any more: a cancellation now finds nothing, and this is its answer.
            let ours = lock(&flights).remove(&seq).is_some();
            if ours {
                let _ = shared.out.send(answer.to_string());
            }
        });
        flights_now.insert(seq, (key, task.abort_handle()));
    }

    /// Ends every request in flight (EOF on stdin).
    pub(crate) fn abort_all(&self) {
        for (_, (_, handle)) in lock(&self.in_flight).drain() {
            handle.abort();
        }
    }
}

/// `initialize`'s params, or the first member it lacks.
fn parse_initialize(params: Option<&Value>) -> Result<Init, &'static str> {
    let params = params.ok_or("protocolVersion")?;
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .ok_or("protocolVersion")?;
    let capabilities = params
        .get("capabilities")
        .filter(|c| c.is_object())
        .ok_or("capabilities")?;
    let client_info = params
        .get("clientInfo")
        .filter(|c| c.is_object())
        .ok_or("clientInfo")?;
    if !client_info.get("name").is_some_and(Value::is_string) {
        return Err("clientInfo.name");
    }
    if !client_info.get("version").is_some_and(Value::is_string) {
        return Err("clientInfo.version");
    }
    let version = VERSIONS
        .iter()
        .find(|v| **v == requested)
        .copied()
        .unwrap_or(VERSIONS[0]);
    Ok(Init {
        version,
        client_info: client_info.clone(),
        elicitation: capabilities.get("elicitation").cloned(),
        ui: capabilities
            .get("extensions")
            .and_then(|e| e.get(UI_EXTENSION))
            .cloned(),
        resources: false,
    })
}

/// A map's members: `value`'s, if it is an object, else none.
fn object(value: Option<&Value>) -> Map<String, Value> {
    match value {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    }
}

/// A JSON-RPC request from the front, its params moved in rather than copied.
fn outgoing(id: &Value, method: &str, params: Value) -> Value {
    let mut m = Map::new();
    m.insert("jsonrpc".into(), json!("2.0"));
    m.insert("id".into(), id.clone());
    m.insert("method".into(), json!(method));
    m.insert("params".into(), params);
    Value::Object(m)
}

/// A JSON-RPC error from the front itself.
fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// One upstream exchange: its response (or the failure line for one that never came), with each
/// progress notification given to `progress` as it arrives.
async fn post(shared: &Shared, message: Value, mut progress: impl FnMut(Value)) -> Value {
    let id = message.get("id").cloned().unwrap_or(Value::Null);
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let exchange = (shared.upstream)(message, tx);
    let mut answer = None;
    // The exchange owns the sender, so the lines end when it does.
    let lines = async {
        while let Some(line) = rx.recv().await {
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if answers(&message, Some(&id)) {
                answer.get_or_insert(message);
            } else if message.get("method").and_then(Value::as_str)
                == Some("notifications/progress")
            {
                progress(message);
            }
        }
    };
    tokio::join!(exchange, lines);
    answer.unwrap_or_else(|| error(&id, -32603, BROKEN))
}

/// `tools/list`, `resources/list` or `resources/read` upstream, its result without the 2026-only
/// members.
async fn forward(
    shared: &Shared,
    init: &Init,
    id: &Value,
    method: &str,
    mut params: Map<String, Value>,
) -> Value {
    let own = params.remove("_meta");
    params.insert("_meta".into(), init.meta(own.as_ref()));
    let message = outgoing(id, method, Value::Object(params));
    let mut answer = post(shared, message, |_| {}).await;
    if let Some(Value::Object(result)) = answer.get_mut("result") {
        for member in ["resultType", "ttlMs", "cacheScope"] {
            result.remove(member);
        }
    }
    answer
}

/// `tools/call` through the MRTR loop: its one answer to the client.
async fn call(shared: &Shared, init: &Init, id: &Value, mut params: Map<String, Value>) -> Value {
    let own = params.remove("_meta");
    let mut base = Map::new();
    for member in ["name", "arguments"] {
        if let Some(v) = params.remove(member) {
            base.insert(member.into(), v);
        }
    }
    base.insert("_meta".into(), init.meta(own.as_ref()));
    let mut asked: HashSet<String> = HashSet::new();
    let mut retry: Option<(Value, Map<String, Value>)> = None;
    // Progress stays monotonic over the rounds: each round's counts on from the last one sent.
    let (mut offset, mut last) = (0.0_f64, 0.0_f64);
    for _ in 0..MAX_ROUNDS {
        let mut upstream_params = base.clone();
        if let Some((state, responses)) = retry.take() {
            upstream_params.insert("requestState".into(), state);
            if !responses.is_empty() {
                upstream_params.insert("inputResponses".into(), Value::Object(responses));
            }
        }
        let message = outgoing(id, "tools/call", Value::Object(upstream_params));
        let mut answer = post(shared, message, |mut note| {
            if let Some(p) = note.pointer_mut("/params/progress")
                && let Some(n) = p.as_f64()
            {
                last = offset + n;
                if offset > 0.0 {
                    // Integral counts stay integers, as the edge sends them.
                    *p = if last.fract() == 0.0 && last.abs() < 9e15 {
                        json!(last as i64)
                    } else {
                        json!(last)
                    };
                }
            }
            let _ = shared.out.send(note.to_string());
        })
        .await;
        offset = last;
        let Some(Value::Object(result)) = answer.get_mut("result") else {
            return answer;
        };
        if result.get("resultType").and_then(Value::as_str) != Some("input_required") {
            result.remove("resultType");
            return answer;
        }
        let state = result.remove("requestState").unwrap_or(Value::Null);
        let requests = match result.remove("inputRequests") {
            Some(Value::Object(r)) => r,
            _ => Map::new(),
        };
        let mut responses = Map::new();
        for (key, request) in requests {
            if !asked.insert(key.clone()) {
                continue;
            }
            let response = ask(shared, init, &request).await;
            responses.insert(key, response);
        }
        retry = Some((state, responses));
    }
    let still_pending = format!(
        "salsa mcp: the confirmation is still pending after {MAX_ROUNDS} rounds; make the call again"
    );
    json!({"jsonrpc": "2.0", "id": id, "result": {
        "content": [{"type": "text", "text": still_pending}], "isError": true}})
}

/// An elicitation that waits for the client: dropped unanswered (its call cancelled), it is
/// still in the waiting map, from which it is taken, and cancelled at the client. An answer
/// has already taken it out ([`Front::handle`]).
struct Waiting<'a> {
    shared: &'a Shared,
    id: String,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if lock(&self.shared.waiting).remove(&self.id).is_some() {
            let cancel = json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                                "params": {"requestId": self.id,
                                           "reason": "salsa mcp: the call was cancelled"}});
            let _ = self.shared.out.send(cancel.to_string());
        }
    }
}

/// A link declined sooner than this was declined by a program, not by a person who read it. The
/// server has the same rule for every client, but sees the way there and back as well, and one from
/// before the rule has none: so it is decided here, by the client's own time, and passed on.
const LEAST_READ: Duration = Duration::from_millis(500);

/// Asks the client one input request: its `result`, or `{"action": "cancel"}` for an error.
///
/// `codex exec`, with nobody to ask, declines a link within a millisecond, which would deny the held
/// call in the name of a person who never saw it. Such an answer is a `cancel`: the call stays held, for its
/// person to decide in Salsa's page.
async fn ask(shared: &Shared, init: &Init, request: &Value) -> Value {
    let cancel = json!({"action": "cancel"});
    if request.get("method").and_then(Value::as_str) != Some("elicitation/create") {
        tracing::warn!("salsa mcp: an input request that isn't elicitation/create; cancelled");
        return cancel;
    }
    let mut params = object(request.get("params"));
    let link = params.get("mode").and_then(Value::as_str) == Some("url");
    if link {
        // Only for a client that declared it, whatever version it speaks: Codex does at 2025-06-18.
        params.insert("elicitationId".into(), json!(uuid_v4()));
    } else if init.version == "2025-06-18" {
        params.remove("mode");
    }
    let n = shared.next.fetch_add(1, Ordering::Relaxed) + 1;
    let id = format!("salsa-front-{n}");
    let (tx, rx) = oneshot::channel();
    lock(&shared.waiting).insert(id.clone(), tx);
    let _waiting = Waiting {
        shared,
        id: id.clone(),
    };
    let line = outgoing(&json!(id), "elicitation/create", Value::Object(params));
    let _ = shared.out.send(line.to_string());
    let asked = Instant::now();
    match rx.await {
        Ok(response) => match response.get("result") {
            Some(r) if link && r["action"] == "decline" && asked.elapsed() < LEAST_READ => {
                tracing::info!("salsa mcp: the client declined a link at once, as nobody read it");
                cancel
            }
            Some(r) => r.clone(),
            None => cancel,
        },
        Err(_) => cancel,
    }
}

/// A random (version 4) UUID, for a URL elicitation's `elicitationId`.
fn uuid_v4() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("the system's random source works");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex = salsa_ipc::hex(&b);
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

#[cfg(test)]
#[path = "front_tests.rs"]
mod tests;
