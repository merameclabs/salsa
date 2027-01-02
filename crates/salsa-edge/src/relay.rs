//! The relay (`docs/design/reliability-and-scale.md`, "Several nodes", point 4):
//! how a node answers for a session another node holds. A live session is in one node's memory;
//! a person's second connection to it (a resume after a dropped link, a join, a watch) and a
//! request about it (its thumbnail, a file sent or fetched, an admin's end, the launch that
//! joins or resumes it) can reach any node, which carries it to the session's node, whole.
//!
//! - **The link:** the dialer dials the node by name ([`Egress::node`]: the address in its row
//!   of `nodes`), and the edge speaks TLS 1.3 to it, taking any certificate: the nodes'
//!   certificates needn't be one, and the node is proven by its key, not its certificate. Over
//!   that connection it sends its hello (`POST /cluster/hello`), bound to the connection by the
//!   TLS exporter ([`salsa_ipc::keys::RELAY_EXPORTER_LABEL`]), and checks the answer, bound the
//!   same way and signed by the node's key in the store. Only then does anything of a person's
//!   cross it.
//! - **The other end** knows each TLS connection's binding ([`Link`]); a bound hello it takes
//!   marks the connection as that node's. A request that says it is relayed ([`RELAY_HEADER`],
//!   the client's address) on a connection no node's hello marked is refused 403 before any
//!   route sees it ([`admit`]); on a marked one, it is served as the client's own, from the
//!   client's address: the session's node checks the cookie, the ticket and the rights itself,
//!   as it would for a direct request. A relayed request is never relayed again.
//! - **What is carried:** an SWP connection whose `Hello` names a session (a join, a resume, a
//!   view) that another node holds ([`swp_node`], [`carry_swp`]), message by message; and the
//!   API's operations on a session another node holds ([`carry_api`]), request and answer; and a
//!   recording's reads, to the node whose spool has it.
//!   A new session opens on the node its connection reached, as on one node.
//! - **Who is attached** to another node's sessions, for Live: the listing node asks that node
//!   over a link (`POST /cluster/live`, [`participants`]), which answers only a connection a
//!   node's hello marked.
//! - **A node gone:** a carried connection whose link breaks, to a node the store says is gone
//!   or that no longer answers, is told `Closed { node_lost }` and closed; to a node that still
//!   answers, it is closed for the page to resume through a new link.
//!
//! A single `salsa serve` holds every session it is asked about, and opens no link.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::body::Body;
use axum::extract::ws::{CloseFrame, Message as WsMessage, WebSocket};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use salsa_ipc::keys::{HELLO_BINDING_BYTES, HELLO_NONCE_BYTES, NodeHello, RELAY_EXPORTER_LABEL};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite;

use crate::AppState;
use crate::oauth::cimd::Egress;

/// A relayed request's header: the address the client's connection came from. Only a connection
/// that a node's bound hello marked may carry it ([`admit`]); it stays on the request, so that
/// what serves it knows it was relayed, and never relays it again.
pub(crate) const RELAY_HEADER: HeaderName = HeaderName::from_static("salsa-relay");

/// How long a link's dial, TLS and hellos may take.
const LINK_TIMEOUT: Duration = Duration::from_secs(5);

/// The largest hello answer read.
const MAX_ANSWER: usize = 4096;

/// The largest WebSocket message taken from the session's node: what the edge sends a page is
/// bounded by SWP's own message limit, with its frames' headers, not by the 1 MiB the edge takes
/// from a page.
const MAX_WS_MESSAGE: usize = 2 * salsa_proto::frame::MAX_MESSAGE_LEN;

/// A TLS connection's binding, and the node whose bound hello marked it, if any.
#[derive(Debug, Clone, Default)]
pub(crate) struct Link {
    /// [`HELLO_BINDING_BYTES`] of the connection's TLS exporter, in lowercase hex; `None` on
    /// plain HTTP, where no hello binds.
    binding: Option<String>,
    node: Arc<OnceLock<String>>,
}

impl Link {
    /// The link of a TLS connection the edge accepted.
    pub(crate) fn of(tls: &rustls::ServerConnection) -> Self {
        Self {
            binding: server_binding(tls),
            node: Arc::default(),
        }
    }

    /// Whether `binding` is this connection's.
    pub(crate) fn binds(&self, binding: &str) -> bool {
        self.binding.as_deref() == Some(binding)
    }

    /// Marks the connection as `node`'s: false when another node's hello marked it first.
    pub(crate) fn mark(&self, node: &str) -> bool {
        self.node.get_or_init(|| node.to_owned()) == node
    }

    /// The node whose bound hello marked the connection, if any.
    pub(crate) fn node(&self) -> Option<&str> {
        self.node.get().map(String::as_str)
    }
}

/// A server connection's exporter binding (TLS 1.3 alone: a TLS 1.2 exporter without the
/// extended master secret isn't unique to its connection).
fn server_binding(tls: &rustls::ServerConnection) -> Option<String> {
    if tls.protocol_version() != Some(rustls::ProtocolVersion::TLSv1_3) {
        return None;
    }
    let mut out = [0u8; HELLO_BINDING_BYTES];
    tls.export_keying_material(&mut out, RELAY_EXPORTER_LABEL, None)
        .ok()?;
    Some(salsa_ipc::hex(&out))
}

/// Admits a request the edge read on a connection whose link is `link`: `Ok(None)` for one that
/// isn't relayed; `Ok(Some(client))` for a relayed one on a connection a node's hello marked,
/// with the client's address; and 403 for a relayed one on any other.
pub(crate) fn admit<B>(
    link: &Link,
    request: &Request<B>,
) -> Result<Option<SocketAddr>, Box<Response>> {
    let Some(value) = request.headers().get(RELAY_HEADER) else {
        return Ok(None);
    };
    let refuse = |error: &str, reason: &str| {
        Box::new(
            (
                StatusCode::FORBIDDEN,
                axum::Json(json!({"error": error, "reason": reason})),
            )
                .into_response(),
        )
    };
    if link.node.get().is_none() {
        tracing::warn!(
            path = logged(request.uri()),
            "a relayed request on a connection no node's hello marked, refused"
        );
        return Err(refuse(
            "not_a_node",
            "a relayed request comes on a connection a node of this instance proved itself on, \
             with its bound hello (POST /cluster/hello)",
        ));
    }
    match value.to_str().ok().and_then(|v| v.parse().ok()) {
        Some(client) => Ok(Some(client)),
        None => Err(refuse(
            "malformed",
            "the relay's header names the client's address, as IP:PORT",
        )),
    }
}

/// Whether `headers` are a relayed request's: [`admit`] let only a marked connection's through.
pub(crate) fn relayed(headers: &HeaderMap) -> bool {
    headers.contains_key(RELAY_HEADER)
}

/// The relay's dialing end: the dialer's egress, and the TLS it speaks to other nodes.
pub(crate) struct Relay {
    egress: Option<Arc<dyn Egress>>,
    tls: tokio_rustls::TlsConnector,
    carried: Arc<Carried>,
}

impl Relay {
    pub(crate) fn new(egress: Option<Arc<dyn Egress>>) -> anyhow::Result<Self> {
        Ok(Self {
            egress,
            tls: tokio_rustls::TlsConnector::from(Arc::new(link_tls()?)),
            carried: Arc::default(),
        })
    }

    /// What this node has carried to the others since it started: SWP connections, and requests.
    pub(crate) fn carried(&self) -> (u64, u64) {
        (
            self.carried.connections.load(Ordering::Relaxed),
            self.carried.requests.load(Ordering::Relaxed),
        )
    }

    /// The TLS it speaks to other nodes: for tests that speak it by hand.
    #[cfg(test)]
    pub(crate) fn connector(&self) -> tokio_rustls::TlsConnector {
        self.tls.clone()
    }
}

/// The TLS a link speaks to a node: TLS 1.3 alone, whose exporter binds the hellos, taking any
/// certificate ([`AnyCertificate`]). A node's CLI that links to another node speaks it too
/// (`salsa recording verify` and `export`).
pub fn link_tls() -> anyhow::Result<rustls::ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Ok(
        rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
            .with_no_client_auth(),
    )
}

/// Takes the certificate of whichever node answers: the node is proven by its key, through the
/// bound hellos, not by its certificate. The handshake's signature is still checked against the
/// certificate's key, so the exporter is the two ends' own.
#[derive(Debug)]
struct AnyCertificate(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// Why a link wasn't made.
#[derive(Debug)]
pub(crate) enum Failed {
    /// The node couldn't be reached: the dialer refused, or the connection or TLS failed.
    Unreachable(String),
    /// The node answered, but not as a node of this instance: its hello, or its answer to ours.
    Refused(String),
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(why) => write!(f, "unreachable: {why}"),
            Self::Refused(why) => write!(f, "refused: {why}"),
        }
    }
}

/// What a node has carried to the others since it started, as telemetry's `salsa.relay.carried`
/// counts it (a session whose page goes straight to its node carries nothing).
#[derive(Debug, Default)]
struct Carried {
    /// SWP connections whose upgrade the other node took.
    connections: AtomicU64,
    /// Requests the other node answered.
    requests: AtomicU64,
}

/// A link to a node, proven both ways: an HTTP/1.1 connection to send requests on.
pub(crate) struct Carrier {
    send: hyper::client::conn::http1::SendRequest<Body>,
    node: String,
    carried: Arc<Carried>,
}

/// The `Host` a link's own requests name: login mode's public URL's authority, which every node
/// answers for, or `--dev`'s listening address.
fn host(state: &AppState) -> String {
    match &state.login {
        Some(login) => login.browser_authority().to_owned(),
        None => state.identity.address.clone(),
    }
}

/// A link to `node`, proven both ways ([the module](self)).
pub(crate) async fn connect(state: &AppState, node: &str) -> Result<Carrier, Failed> {
    tokio::time::timeout(LINK_TIMEOUT, connect_now(state, node))
        .await
        .unwrap_or_else(|_| {
            Err(Failed::Unreachable(format!(
                "no link within {} s",
                LINK_TIMEOUT.as_secs()
            )))
        })
}

async fn connect_now(state: &AppState, node: &str) -> Result<Carrier, Failed> {
    let unreachable = |e: String| Failed::Unreachable(format!("{node}: {e}"));
    let egress = state
        .relay
        .egress
        .as_ref()
        .ok_or_else(|| unreachable("this edge has no egress".into()))?;
    let tcp = egress
        .node(node)
        .await
        .map_err(|e| unreachable(format!("{}: {}", e.reason, e.detail)))?;
    let name = ServerName::try_from("salsa-node").expect("a DNS name");
    let tls = state
        .relay
        .tls
        .connect(name, tcp)
        .await
        .map_err(|e| unreachable(format!("TLS: {e}")))?;
    let binding = {
        let mut out = [0u8; HELLO_BINDING_BYTES];
        tls.get_ref()
            .1
            .export_keying_material(&mut out, RELAY_EXPORTER_LABEL, None)
            .map_err(|e| unreachable(format!("the TLS exporter: {e}")))?;
        salsa_ipc::hex(&out)
    };
    let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .map_err(|e| unreachable(format!("HTTP: {e}")))?;
    tokio::spawn(async move {
        if let Err(e) = conn.with_upgrades().await {
            tracing::debug!(error = %e, "a relay link ended");
        }
    });
    let me = state.identity.name.clone();
    let nonce = {
        let mut bytes = [0u8; HELLO_NONCE_BYTES];
        getrandom::fill(&mut bytes).map_err(|e| unreachable(format!("getrandom: {e}")))?;
        salsa_ipc::hex(&bytes)
    };
    let ours = NodeHello {
        from: me.clone(),
        to: node.to_owned(),
        at_ms: state.identity.clock_ms(),
        nonce,
        binding: Some(binding),
    };
    let signature = state
        .keys
        .sign_hello(&ours)
        .await
        .map_err(|e| Failed::Refused(format!("this node's keys didn't sign its hello: {e}")))?;
    let body = hello_json(&ours, &signature);
    let request = Request::post("/cluster/hello")
        .header(header::HOST, host(state))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("a request");
    send.ready()
        .await
        .map_err(|e| unreachable(format!("HTTP: {e}")))?;
    let answer = send
        .send_request(request)
        .await
        .map_err(|e| unreachable(format!("its hello's answer: {e}")))?;
    let status = answer.status();
    let bytes = http_body_util::BodyExt::collect(http_body_util::Limited::new(
        answer.into_body(),
        MAX_ANSWER,
    ))
    .await
    .map_err(|e| unreachable(format!("its hello's answer: {e}")))?
    .to_bytes();
    let answer: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if status != StatusCode::OK {
        return Err(Failed::Refused(format!(
            "{node} refused this node's hello ({status}): {}",
            answer["reason"].as_str().unwrap_or("no reason")
        )));
    }
    check_answer(state, &ours, &answer).await?;
    // Ready for the next request: until the connection's task has finished with the hello's
    // answer, a request sent on it is refused (hyper's "connection was not ready"), which a busy
    // machine showed as a carried request's 503.
    send.ready()
        .await
        .map_err(|e| unreachable(format!("HTTP after the hellos: {e}")))?;
    Ok(Carrier {
        send,
        node: node.to_owned(),
        carried: state.relay.carried.clone(),
    })
}

/// A hello as `POST /cluster/hello` takes it, and answers.
pub fn hello_json(hello: &NodeHello, signature: &[u8]) -> Value {
    let mut body = json!({
        "from": hello.from,
        "to": hello.to,
        "at_ms": hello.at_ms,
        "nonce": hello.nonce,
        "signature": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(signature),
    });
    if let Some(binding) = &hello.binding {
        body["binding"] = json!(binding);
    }
    body
}

/// `answer` read as `ours.to`'s hello back to this node, on this connection (the same nonce and
/// binding): that hello and its signature, for the store to check by that node's key; or why it
/// isn't one. A node's CLI that links to another node reads it so too.
pub fn hello_back(ours: &NodeHello, answer: &Value) -> Result<(NodeHello, Vec<u8>), &'static str> {
    let text = |name: &str| answer[name].as_str().map(str::to_owned);
    let back = NodeHello {
        from: text("from").unwrap_or_default(),
        to: text("to").unwrap_or_default(),
        at_ms: answer["at_ms"].as_i64().unwrap_or(-1),
        nonce: text("nonce").unwrap_or_default(),
        binding: text("binding"),
    };
    if back.from != ours.to
        || back.to != ours.from
        || back.nonce != ours.nonce
        || back.binding != ours.binding
    {
        return Err("isn't the answer to it, on this connection");
    }
    let signature = text("signature")
        .and_then(|s| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(s)
                .ok()
        })
        .ok_or("has no signature")?;
    Ok((back, signature))
}

/// Whether `answer` is `ours.to`'s hello back to this node, on this connection: the same nonce and
/// binding, signed by its key in the store, within the hello window of this node's clock.
pub(crate) async fn check_answer(
    state: &AppState,
    ours: &NodeHello,
    answer: &Value,
) -> Result<(), Failed> {
    let refused =
        |why: &str| Failed::Refused(format!("{}'s answer to this node's hello {why}", ours.to));
    let (back, signature) = hello_back(ours, answer).map_err(refused)?;
    let me = ours.from.clone();
    let now = state.identity.clock_ms();
    let checked = state
        .db
        .run(move |s| s.check_hello(&back, &signature, &me, now))
        .await
        .map_err(|e| Failed::Unreachable(format!("the store: {e:#}")))?;
    checked.map_err(|r| refused(&format!("is refused ({}): {}", r.code, r.reason)))
}

/// The node other than this one that holds the open session `session`, as the store says: `None`
/// when this node holds it (or nothing does).
pub(crate) async fn elsewhere(state: &AppState, session: &str) -> Option<String> {
    if crate::hub::lookup(&state.sessions, session).is_some()
        || state.agents.by_session_id(session).is_some()
    {
        return None;
    }
    let id = session.to_owned();
    let node = state
        .db
        .run(move |s| s.session_node(&id))
        .await
        .inspect_err(|e| tracing::warn!("reading a session's node: {e:#}"))
        .ok()
        .flatten()?;
    (node != state.identity.name).then_some(node)
}

/// The node other than this one that holds what a launch, a ticket or a session's operation names
/// ([`elsewhere`]); or an agent's session by its handle, or one of its jobs by `HANDLE/JOB` (a live
/// view, a watch, a take-over).
pub(crate) async fn session_or_agent_elsewhere(state: &AppState, session: &str) -> Option<String> {
    if let Some(node) = elsewhere(state, session).await {
        return Some(node);
    }
    let handle = session.split_once('/').map_or(session, |(h, _)| h);
    agent_elsewhere(state, handle).await
}

/// Whether the node `node` is gone, as the store says (or isn't there at all).
async fn gone(state: &AppState, node: &str) -> bool {
    let name = node.to_owned();
    match state.db.run(move |s| s.node(&name)).await {
        Ok(Some(row)) => row.gone,
        Ok(None) => true,
        Err(_) => false,
    }
}

/// Request headers that are the hop's own, which a carried request doesn't take with it.
fn hop_by_hop(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "connection"
            | "keep-alive"
            | "proxy-connection"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "sec-websocket-key"
            | "sec-websocket-version"
            | "sec-websocket-extensions"
            | "salsa-relay"
            | "salsa-place"
    )
}

/// The client's address, for the relay's header: the connection's peer of the request being
/// served, on the task that serves it (an upgrade's own task has none: [`Upgrade::of`] reads
/// it).
fn client() -> String {
    crate::Peer::current().map_or_else(|| "0.0.0.0:0".to_owned(), |a| a.to_string())
}

/// A request to carry: `method` on `uri`, with `headers`' end-to-end ones and the relay's, which
/// names `client`; when `placed`, an open this node placed there, which asks it to hold a
/// desktop's place ([`crate::placement::hold`]).
fn carried(
    method: Method,
    uri: &Uri,
    headers: &HeaderMap,
    placed: bool,
    client: &str,
) -> axum::http::request::Builder {
    let path = uri.path_and_query().map_or("/", |p| p.as_str());
    let mut builder = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        if !hop_by_hop(name) {
            builder = builder.header(name, value);
        }
    }
    if placed {
        builder = builder.header(crate::placement::PLACE_HEADER, "1");
    }
    builder.header(
        RELAY_HEADER,
        HeaderValue::from_str(client).unwrap_or(HeaderValue::from_static("0.0.0.0:0")),
    )
}

/// Where what an open names is carried, when it isn't this node's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Carry {
    /// To the node that holds what it names: its session, its `open_key`, its sandbox target.
    To(String),
    /// A desktop this node has no room for: to the first of these nodes that
    /// holds a place for it ([`crate::placement`]), in turn; none, and it is this node's.
    Place(Vec<String>),
}

/// Carries an open of a desktop this node has no room for to the first of
/// `nodes` that holds a place for it ([`crate::placement::hold`]): that node and its answer. A
/// node that has none left, or that the link can't reach, is passed over; one that took the
/// request and broke off is not, as it may have opened. `None`: no node took it, and the open is
/// this node's.
pub(crate) async fn carry_placed(
    state: &AppState,
    nodes: &[String],
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    bytes: &axum::body::Bytes,
) -> Option<(String, Result<Response, NotCarried>)> {
    for node in nodes {
        let mut carrier = match connect(state, node).await {
            Ok(carrier) => carrier,
            Err(e) => {
                tracing::warn!(%node, error = %e, path = %uri.path(), "a placed open not carried: the next node with room");
                continue;
            }
        };
        let answer = match send(
            &mut carrier,
            method,
            uri,
            headers,
            Body::from(bytes.clone()),
            true,
        )
        .await
        {
            Ok(answer) => answer,
            Err(e) => return Some((node.clone(), Err(e))),
        };
        if crate::placement::no_room(answer.headers()) {
            tracing::info!(%node, path = %uri.path(), "no room there for a placed open: the next node with room");
            continue;
        }
        return Some((node.clone(), Ok(answer)));
    }
    None
}

/// Sends a request to carry on `carrier`'s link ([`carried`]): its answer, whose body streams back
/// as the node sends it.
async fn send(
    carrier: &mut Carrier,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
    placed: bool,
) -> Result<Response, NotCarried> {
    let request = carried(method.clone(), uri, headers, placed, &client())
        .body(body)
        .map_err(|e| NotCarried::Unreachable(e.to_string()))?;
    let answer = match carrier.send.send_request(request).await {
        Ok(answer) => answer,
        Err(e) => {
            tracing::warn!(node = %carrier.node, error = %e, "a carried request's answer");
            return Err(NotCarried::Unreachable(e.to_string()));
        }
    };
    carrier.carried.requests.fetch_add(1, Ordering::Relaxed);
    let (mut parts, body) = answer.into_parts();
    for name in ["connection", "keep-alive", "transfer-encoding"] {
        parts.headers.remove(name);
    }
    Ok(Response::from_parts(parts, Body::new(body)))
}

/// A request's path for the log. A file link's has its code, which is its secret.
fn logged(uri: &Uri) -> &str {
    match uri.path() {
        path if path.starts_with("/f/") => "/f/",
        path => path,
    }
}

/// Why a request wasn't carried to a node.
#[derive(Debug)]
pub(crate) enum NotCarried {
    /// The store says the node is gone, and what it held with it.
    Gone,
    /// The node didn't answer, or its answer broke: try again shortly.
    Unreachable(String),
}

impl NotCarried {
    /// Why, in words.
    pub(crate) fn why(&self) -> String {
        match self {
            Self::Gone => "the node is gone".into(),
            Self::Unreachable(why) => why.clone(),
        }
    }
}

/// Carries a request to `node` and its answer back, whole: the answer streams back as the node
/// sends it.
pub(crate) async fn carry(
    state: &AppState,
    node: &str,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, NotCarried> {
    let mut carrier = match connect(state, node).await {
        Ok(carrier) => carrier,
        Err(e) => {
            tracing::warn!(node, error = %e, path = logged(uri), "a request not carried");
            return Err(if gone(state, node).await {
                NotCarried::Gone
            } else {
                NotCarried::Unreachable(e.to_string())
            });
        }
    };
    send(&mut carrier, method, uri, headers, body, false).await
}

/// Carries a request to `node` and its answer back: a 503 `busy` (retryable) when the node can't
/// be reached, a 404 when it is gone.
pub(crate) async fn forward(
    state: &AppState,
    node: &str,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Response {
    answered(carry(state, node, method, uri, headers, body).await)
}

/// A carried request's answer, or a 503 `busy` (retryable) when the node can't be reached, a 404
/// when it is gone ([`forward`]).
pub(crate) fn answered(carried: Result<Response, NotCarried>) -> Response {
    use crate::api::{ApiError, Code};
    match carried {
        Ok(answer) => answer,
        Err(NotCarried::Gone) => crate::app_api::problem(ApiError::new(
            Code::NotFound,
            "the node that held the session is gone, and the session with it",
        )),
        Err(NotCarried::Unreachable(e)) => crate::app_api::problem(ApiError::new(
            Code::Busy,
            format!("the node that holds the session didn't answer ({e}): try again shortly"),
        )),
    }
}

/// The node other than this one that holds the agent session `handle`, as the store says:
/// `None` when this node holds it, or no node does.
pub(crate) async fn agent_elsewhere(state: &AppState, handle: &str) -> Option<String> {
    if !handle.starts_with("sh-") || state.agents.by_handle(handle).is_some() {
        return None;
    }
    let id = handle.to_owned();
    let node = state
        .db
        .run(move |s| s.agent_node(&id))
        .await
        .inspect_err(|e| tracing::warn!("reading an agent session's node: {e:#}"))
        .ok()
        .flatten()?;
    (node != state.identity.name).then_some(node)
}

/// The node other than this one that drives the run `id`, as the store says: `None`
/// when this node holds it, it has ended (a command to it is answered from the store anywhere),
/// no node drives it, or its node is gone.
pub(crate) async fn run_elsewhere(state: &AppState, id: &str) -> Option<String> {
    if !id.starts_with("ru-") || state.runs.holds(id) {
        return None;
    }
    let wanted = id.to_owned();
    let kept = state
        .db
        .run(move |s| s.run_listed(&wanted))
        .await
        .inspect_err(|e| tracing::warn!("reading a run's node: {e:#}"))
        .ok()
        .flatten()?;
    if kept.ended() {
        return None;
    }
    let node = kept.node?;
    (node != state.identity.name && !gone(state, &node).await).then_some(node)
}

/// The node other than this one an agent's open is carried to: the one
/// that holds a session of `run` with `open_key`, which the open reuses, when this node holds
/// none; else, for the sandbox target `target`, the node its agent registered it through, which
/// holds its header values and password; else, for a desktop this node has no room for, the nodes
/// with room, in turn ([`crate::placement`]). A node that is gone is passed
/// over: the open is this node's, as on one node.
pub(crate) async fn open_elsewhere(
    state: &AppState,
    run: &str,
    open_key: Option<&str>,
    target: Option<&str>,
) -> Option<Carry> {
    let me = state.identity.name.clone();
    if let Some(key) = open_key {
        if state.agents.has_key(run, key) {
            return None;
        }
        let (run, key) = (run.to_owned(), key.to_owned());
        let nodes = state
            .db
            .run(move |s| s.agent_key_nodes(&run, &key))
            .await
            .inspect_err(|e| tracing::warn!("reading an open_key's node: {e:#}"))
            .unwrap_or_default();
        if nodes.contains(&me) {
            return None;
        }
        for node in nodes {
            if !gone(state, &node).await {
                return Some(Carry::To(node));
            }
        }
    }
    let target = target?;
    let name = target.to_owned();
    let sandbox = state
        .db
        .run(move |s| s.sandbox_node(&name))
        .await
        .inspect_err(|e| tracing::warn!("reading a sandbox target's node: {e:#}"))
        .ok()
        .flatten();
    if let Some(node) = sandbox {
        return (node != me && !gone(state, &node).await).then_some(Carry::To(node));
    }
    crate::placement::carry_open(state, target).await
}

/// The largest answer to `POST /cluster/live` read.
const MAX_LIVE_ANSWER: usize = 4 << 20;

/// Who is attached to the sessions `ids` that `node` holds, as it answers over a link (`POST
/// /cluster/live`, [`crate::live_api::cluster_live`]): each session it still holds, with its
/// participants as `LiveSession` gives them, and an agent's with what it is and how it is watched.
/// A session it doesn't name has ended there.
pub(crate) async fn participants(
    state: &AppState,
    node: &str,
    ids: &[String],
) -> Result<Attached, Failed> {
    let (status, mut answer) = post(
        state,
        node,
        "/cluster/live",
        &json!({ "sessions": ids }),
        MAX_LIVE_ANSWER,
        "who is attached",
    )
    .await?;
    if status != StatusCode::OK {
        return Err(Failed::Refused(format!(
            "{node} didn't say who is attached ({status}): {}",
            answer["reason"].as_str().unwrap_or("no reason")
        )));
    }
    let Value::Object(sessions) = answer["sessions"].take() else {
        return Err(Failed::Refused(format!(
            "{node}'s answer of who is attached has no sessions"
        )));
    };
    // An older node says nothing of its agents' sessions.
    let agents = match answer["agents"].take() {
        Value::Object(agents) => agents,
        _ => serde_json::Map::new(),
    };
    Ok(Attached { sessions, agents })
}

/// The largest answer to a node's [`ask`] read.
const MAX_ASK_ANSWER: usize = 64 << 10;

/// Asks `node`, over a new link, `POST path` with the JSON `body`: its status and its JSON answer
/// (`null` for none). A Salsa client's stream asked of the node that holds its link, and the
/// client's word back ([`crate::salsa_client::cluster_client`]).
pub(crate) async fn ask(
    state: &AppState,
    node: &str,
    path: &str,
    body: &Value,
) -> Result<(StatusCode, Value), Failed> {
    post(state, node, path, body, MAX_ASK_ANSWER, path).await
}

/// `POST path` with the JSON `body` to `node`, over a new link: its status and its JSON answer
/// (`null` for none), read up to `max` bytes. `what` names the ask in an error.
async fn post(
    state: &AppState,
    node: &str,
    path: &str,
    body: &Value,
    max: usize,
    what: &str,
) -> Result<(StatusCode, Value), Failed> {
    let mut carrier = connect(state, node).await?;
    let request = Request::post(path)
        .header(header::HOST, host(state))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("a request");
    let unreachable = |e: String| Failed::Unreachable(format!("{node}: {what}: {e}"));
    carrier
        .send
        .ready()
        .await
        .map_err(|e| unreachable(e.to_string()))?;
    let answer = carrier
        .send
        .send_request(request)
        .await
        .map_err(|e| unreachable(e.to_string()))?;
    let status = answer.status();
    let bytes =
        http_body_util::BodyExt::collect(http_body_util::Limited::new(answer.into_body(), max))
            .await
            .map_err(|e| unreachable(e.to_string()))?
            .to_bytes();
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// What a node said of the sessions it was asked about ([`participants`]).
#[derive(Debug, Default)]
pub(crate) struct Attached {
    /// Its people's sessions: by id, who is attached.
    pub(crate) sessions: serde_json::Map<String, Value>,
    /// Its agents' running sessions: by id, `{"desktop", "watch", "participants"}`.
    pub(crate) agents: serde_json::Map<String, Value>,
}

/// The session an API operation is about, when another node may hold it: a live session's
/// thumbnail, its file, an admin's end of it, the launch that joins or resumes it (a watch of an
/// agent's session or job too), and a person's take-over of an agent's session and its hand-back. `body` is
/// read for a launch alone, and given back to serve here. And a recording's reads (its
/// verification, cast, records, lines, video and checkpoints), carried to the node whose spool has it.
pub(crate) async fn carry_api(
    state: &AppState,
    op: &crate::app_api::Op,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, Body> {
    use crate::app_api::Op;
    use crate::recordings_api::RecordingOp;
    use crate::runs_api::RunOp;
    if relayed(headers) {
        return Err(body);
    }
    // A run on a desktop this node has no room for starts on the first node
    // with room that holds a place for it, which drives it and gives its desktop that place.
    // Any run that reaches a drained node starts on another that serves.
    if let Op::Run(RunOp::Create) = op
        && !crate::placement::room_here(state)
    {
        let bytes = match crate::api::read_body(headers, body, crate::runs_api::MAX_BODY).await {
            Ok(bytes) => bytes,
            Err(e) => return Ok(crate::app_api::problem(e)),
        };
        let nodes = run_desktop_elsewhere(state, &bytes).await;
        if nodes.is_empty()
            && state.trust.draining()
            && let Some(node) = crate::placement::serving_node(state).await
        {
            tracing::info!(%node, "this node is drained: a run starts on another");
            return Ok(forward(state, &node, method, uri, headers, Body::from(bytes)).await);
        }
        return match carry_placed(state, &nodes, method, uri, headers, &bytes).await {
            Some((node, answer)) => {
                match &answer {
                    Ok(_) => tracing::info!(
                        %node,
                        "carried a run's start to a node with room for its desktop"
                    ),
                    Err(_) => tracing::warn!(
                        %node,
                        "a node with room for a run's desktop took the run's start and broke off"
                    ),
                }
                Ok(answered(answer))
            }
            None => Err(Body::from(bytes)),
        };
    }
    // A command to a run going is its driver's, whose memory holds its runner, its
    // held calls and its messages.
    if let Op::Run(
        RunOp::Stop(raw)
        | RunOp::Message(raw)
        | RunOp::Decide(raw, _)
        | RunOp::Confirmation(raw, _)
        | RunOp::AskAgain(raw)
        | RunOp::Wake(raw)
        | RunOp::Done(raw),
    ) = op
    {
        let Some(id) = crate::app_api::percent_decode(raw) else {
            return Err(body);
        };
        return match run_elsewhere(state, &id).await {
            Some(node) => {
                tracing::info!(%node, run = %id, op = op.id(), "carrying a command to the run's node");
                Ok(forward(state, &node, method, uri, headers, body).await)
            }
            None => Err(body),
        };
    }
    // A recording's reads are the node's whose spool has it. One that doesn't
    // answer leaves it to this node, which says where the recording is, to a caller who may play
    // it.
    if let Op::Recording(
        RecordingOp::Get(id)
        | RecordingOp::Cast(id)
        | RecordingOp::Records(id)
        | RecordingOp::Lines(id)
        | RecordingOp::Video(id)
        | RecordingOp::Checkpoint(id)
        | RecordingOp::Trajectory(id)
        | RecordingOp::Image(id),
    ) = op
    {
        let Some(node) = crate::recording::recording_elsewhere(state, id).await else {
            return Err(body);
        };
        tracing::info!(%node, recording = %id, op = op.id(), "carrying a recording's read to its node");
        let mut carrier = match connect(state, &node).await {
            Ok(carrier) => carrier,
            Err(e) => {
                tracing::warn!(%node, recording = %id, error = %e, "a recording's read not carried: its node is away");
                return Err(body);
            }
        };
        return match send(&mut carrier, method, uri, headers, body, false).await {
            Ok(answer) => Ok(answer),
            // Every one is a `GET`, whose body is empty.
            Err(e) => {
                tracing::warn!(%node, recording = %id, error = %e.why(), "a recording's read broke off: its node is away");
                Err(Body::empty())
            }
        };
    }
    let (session, body) = match op {
        Op::LiveSessionThumbnail(raw)
        | Op::SessionFileDownload(raw)
        | Op::SessionFileUpload(raw)
        | Op::Files(crate::files::api::FilesOp { session: raw, .. })
        | Op::LiveSessionShare(raw)
        | Op::LiveSessionAskGet(raw)
        | Op::LiveSessionAsk(raw)
        | Op::Admin(crate::admin_api::AdminOp::LiveSessionEnd(raw))
        | Op::Mine(crate::me_agents_api::MeOp::SessionLease(raw)) => {
            (crate::app_api::percent_decode(raw), body)
        }
        Op::LaunchCreate => {
            let bytes = match crate::api::read_body(headers, body, crate::tickets::MAX_BODY).await {
                Ok(bytes) => bytes,
                Err(e) => return Ok(crate::app_api::problem(e)),
            };
            let session = serde_json::from_slice::<serde_json::Map<String, Value>>(&bytes)
                .ok()
                .and_then(|fields| crate::tickets::attachment(&fields))
                .and_then(|a| match a {
                    salsa_control::ticket::Attachment::Join { session }
                    | salsa_control::ticket::Attachment::Resume { session, .. } => Some(session),
                    _ => None,
                });
            (session, Body::from(bytes.to_vec()))
        }
        _ => return Err(body),
    };
    let Some(session) = session else {
        return Err(body);
    };
    match session_or_agent_elsewhere(state, &session).await {
        // The launch that resumes a session whose node is gone is this
        // node's, which tells the page the session ended with its node.
        Some(node) if matches!(op, Op::LaunchCreate) && gone(state, &node).await => Err(body),
        Some(node) => {
            tracing::info!(%node, %session, op = op.id(), "carrying an operation to the session's node");
            Ok(forward(state, &node, method, uri, headers, body).await)
        }
        None => Err(body),
    }
}

/// The nodes a run's start (`POST /runs`, its body `bytes`) is carried to, in turn:
/// when this node has no room for a desktop and one of the run's targets is
/// one, the nodes with room ([`crate::placement::desktop_nodes`]). A body that isn't a run's is
/// this node's to refuse: one with more targets than a run may have too, read before the caller
/// is checked, so that no request costs more than [`crate::runs_api::MAX_TARGETS`] reads of the
/// store.
pub(crate) async fn run_desktop_elsewhere(state: &AppState, bytes: &[u8]) -> Vec<String> {
    let Ok(fields) = serde_json::from_slice::<serde_json::Map<String, Value>>(bytes) else {
        return Vec::new();
    };
    let listed = fields.get("targets").and_then(Value::as_array);
    if listed.is_some_and(|l| l.len() > crate::runs_api::MAX_TARGETS) {
        return Vec::new();
    }
    let targets = fields
        .get("target")
        .into_iter()
        .chain(listed.into_iter().flatten())
        .filter_map(Value::as_str);
    for target in targets {
        let nodes = crate::placement::desktop_nodes(state, target).await;
        if !nodes.is_empty() {
            return nodes;
        }
    }
    Vec::new()
}

/// What an SWP upgrade request was, to carry it to another node: its path and query, its
/// headers, and its client's address. `None` for a relayed one, which is never carried again.
#[derive(Debug, Clone)]
pub(crate) struct Upgrade {
    uri: Uri,
    headers: HeaderMap,
    client: String,
}

impl Upgrade {
    /// The upgrade request `uri` with `headers`, being served on this task: `None` when it came
    /// over the relay.
    pub(crate) fn of(uri: &Uri, headers: &HeaderMap) -> Option<Self> {
        (!relayed(headers)).then(|| Self {
            uri: uri.clone(),
            headers: headers.clone(),
            client: client(),
        })
    }

    /// The request that carries it ([`carried`]); `placed`, as an open this node placed there.
    pub(crate) fn request(&self, placed: bool) -> axum::http::request::Builder {
        carried(Method::GET, &self.uri, &self.headers, placed, &self.client)
    }
}

/// The node other than this one that holds the session `first`'s `Hello` joins, resumes or
/// views: `first` is an SWP connection's first message, whose ticket is checked but not spent.
/// Or, for a `Hello` that opens a desktop this node has no room for, the nodes with room, in turn,
/// the first of which to hold a place for it opens it: with `open TARGET` for
/// the session, for the log.
pub(crate) async fn swp_node(state: &AppState, first: &WsMessage) -> Option<(Carry, String)> {
    use salsa_proto::control::ControlMessage;
    let WsMessage::Binary(data) = first else {
        return None;
    };
    let frames = salsa_proto::frame::decode_frames(data).ok()?;
    let frame = frames.first()?;
    if frame.channel != salsa_proto::channel::CONTROL || frame.more() {
        return None;
    }
    let ControlMessage::Hello(hello) = ControlMessage::decode(&frame.payload).ok()? else {
        return None;
    };
    let session = match state.tickets.attachment_of(hello.ticket.as_deref()?)? {
        salsa_control::ticket::Attachment::Open { target } => {
            let carry = crate::placement::carry_open(state, &target).await?;
            return Some((carry, format!("open {target}")));
        }
        salsa_control::ticket::Attachment::Join { session }
        | salsa_control::ticket::Attachment::Resume { session, .. }
        | salsa_control::ticket::Attachment::View { session } => session,
    };
    let node = session_or_agent_elsewhere(state, &session).await?;
    Some((Carry::To(node), session))
}

/// Carries the SWP connection `client`, whose first message is `first`, to the node `node`,
/// which holds `session`: message by message, each way, until either end closes. A link that
/// can't be made, or that breaks, ends the connection as [the module](self) says.
pub(crate) async fn carry_swp(
    state: AppState,
    mut client: WebSocket,
    first: WsMessage,
    node: String,
    session: String,
    upgrade: Upgrade,
) {
    let remote = match open_ws(&state, &node, &upgrade, false).await {
        Ok(remote) => remote,
        Err(e) => {
            tracing::warn!(%node, %session, error = %e, "an SWP connection not carried");
            let lost = gone(&state, &node).await;
            end_client(&mut client, lost).await;
            return;
        }
    };
    tracing::info!(%node, %session, "carrying an SWP connection to the session's node");
    pump_swp(state, client, remote, first, node, session).await;
}

/// The SWP upgrade `upgrade`, whose `Hello` opens a desktop this node has no room for, carried to
/// the first of `nodes` that holds a place for it ([`crate::placement::hold`]):
/// that node and the link. A node that has none left, or that the link can't reach, is passed over.
/// `None`: no node took it, and the connection is this node's.
pub(crate) async fn open_ws_placed(
    state: &AppState,
    nodes: &[String],
    upgrade: &Upgrade,
) -> Option<(String, RemoteWs)> {
    for node in nodes {
        match open_ws(state, node, upgrade, true).await {
            Ok(remote) => return Some((node.clone(), remote)),
            Err(e) => {
                tracing::info!(%node, error = %e, "a placed desktop not opened there: the next node with room");
            }
        }
    }
    None
}

/// Carries the SWP connection `client`, whose first message is `first`, over `remote`, its link
/// to the node `node` (which holds or opens `session`): message by message, each way, until
/// either end closes. A link that breaks ends the connection as [the module](self) says.
pub(crate) async fn pump_swp(
    state: AppState,
    mut client: WebSocket,
    remote: RemoteWs,
    first: WsMessage,
    node: String,
    session: String,
) {
    let (mut to_remote, mut from_remote) = remote.split();
    if to_remote.send(to_tungstenite(first)).await.is_err() {
        end_client(&mut client, gone(&state, &node).await).await;
        return;
    }
    let shutdown = state.shutdown.clone();
    loop {
        tokio::select! {
            from = client.recv() => match from {
                // Each hop answers its own pings.
                Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_))) => {}
                Some(Ok(message)) => {
                    let close = matches!(message, WsMessage::Close(_));
                    if to_remote.send(to_tungstenite(message)).await.is_err() || close {
                        let _ = to_remote.close().await;
                        return;
                    }
                }
                // The client went: the session's node sees its link go, as it would the client's.
                _ => {
                    let _ = to_remote.close().await;
                    return;
                }
            },
            from = from_remote.next() => match from {
                Some(Ok(tungstenite::Message::Close(frame))) => {
                    let frame = frame.map(|f| CloseFrame {
                        code: u16::from(f.code),
                        reason: f.reason.as_str().into(),
                    });
                    let _ = client.send(WsMessage::Close(frame)).await;
                    return;
                }
                Some(Ok(message)) => {
                    if let Some(message) = from_tungstenite(message)
                        && client.send(message).await.is_err()
                    {
                        let _ = to_remote.close().await;
                        return;
                    }
                }
                // The link broke without a close: the node's going, or the network between.
                _ => {
                    let lost = gone(&state, &node).await || !answers(&state, &node).await;
                    tracing::warn!(%node, %session, lost, "a carried SWP connection's link broke");
                    end_client(&mut client, lost).await;
                    return;
                }
            },
            _ = shutdown.cancelled() => {
                let _ = to_remote.close().await;
                let _ = client
                    .send(WsMessage::Close(Some(CloseFrame {
                        code: crate::swp::close_code::GOING_AWAY,
                        reason: "server shutting down".into(),
                    })))
                    .await;
                return;
            }
        }
    }
}

/// Carries the WebSocket `client` to `remote`, the same upgrade carried to another node
/// ([`open_ws`]), message by message, each way, until either end closes or `shutdown`: a Salsa
/// client's stream dialed back to a node other than the one that waits for it.
/// Each hop answers its own pings. `ask_move`, when this node is drained, sends the
/// client `{"move": true}`: it dials the stream again, through another node.
pub(crate) async fn carry_ws(
    mut client: WebSocket,
    remote: RemoteWs,
    shutdown: tokio_util::sync::CancellationToken,
    ask_move: Option<std::sync::Arc<tokio::sync::Notify>>,
) {
    let (mut to_remote, mut from_remote) = remote.split();
    loop {
        tokio::select! {
            // This node is drained; the client dials the stream again elsewhere.
            () = async { ask_move.as_ref().unwrap().notified().await }, if ask_move.is_some() => {
                let ask = WsMessage::Text(crate::salsa_client::MOVE.into());
                if client.send(ask).await.is_err() {
                    let _ = to_remote.close().await;
                    return;
                }
            }
            from = client.recv() => match from {
                Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_))) => {}
                Some(Ok(message)) => {
                    let close = matches!(message, WsMessage::Close(_));
                    if to_remote.send(to_tungstenite(message)).await.is_err() || close {
                        let _ = to_remote.close().await;
                        return;
                    }
                }
                _ => {
                    let _ = to_remote.close().await;
                    return;
                }
            },
            from = from_remote.next() => match from {
                Some(Ok(tungstenite::Message::Close(frame))) => {
                    let frame = frame.map(|f| CloseFrame {
                        code: u16::from(f.code),
                        reason: f.reason.as_str().into(),
                    });
                    let _ = client.send(WsMessage::Close(frame)).await;
                    return;
                }
                Some(Ok(message)) => {
                    if let Some(message) = from_tungstenite(message)
                        && client.send(message).await.is_err()
                    {
                        let _ = to_remote.close().await;
                        return;
                    }
                }
                _ => {
                    let _ = client.send(WsMessage::Close(None)).await;
                    return;
                }
            },
            () = shutdown.cancelled() => {
                let _ = to_remote.close().await;
                let _ = client.send(WsMessage::Close(None)).await;
                return;
            }
        }
    }
}

/// Whether the node `node` still answers a new link.
async fn answers(state: &AppState, node: &str) -> bool {
    connect(state, node).await.is_ok()
}

/// Ends a carried connection whose link failed: with `lost`, `Closed { node_lost }` and a normal
/// close, which ends the session on the page; else a close the page resumes after.
async fn end_client(client: &mut WebSocket, lost: bool) {
    use salsa_proto::control::{CloseReason, Closed, ControlMessage};
    if lost {
        let closed = ControlMessage::Closed(Closed {
            reason: CloseReason::NodeLost,
            exit_status: None,
            exit_signal: None,
        });
        let mut wire = Vec::new();
        salsa_proto::frame::encode_message(
            salsa_proto::channel::CONTROL,
            &closed.encode(),
            &mut wire,
        );
        let _ = client.send(WsMessage::Binary(wire.into())).await;
    }
    let (code, reason) = if lost {
        (crate::swp::close_code::NORMAL, "the session's node is gone")
    } else {
        (1011, "the link to the session's node broke")
    };
    let _ = client
        .send(WsMessage::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        })))
        .await;
}

pub(crate) type RemoteWs = tokio_tungstenite::WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>;

/// The upgrade request carried to `node` over a new link, as a WebSocket client's; `placed`, as an
/// open this node placed there ([`carried`]).
pub(crate) async fn open_ws(
    state: &AppState,
    node: &str,
    upgrade: &Upgrade,
    placed: bool,
) -> Result<RemoteWs, Failed> {
    let mut carrier = connect(state, node).await?;
    let key = {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| Failed::Unreachable(format!("getrandom: {e}")))?;
        base64::engine::general_purpose::STANDARD.encode(bytes)
    };
    let request = upgrade
        .request(placed)
        .header(header::CONNECTION, "upgrade")
        .header(header::UPGRADE, "websocket")
        .header(header::SEC_WEBSOCKET_VERSION, "13")
        .header(header::SEC_WEBSOCKET_KEY, key)
        .body(Body::empty())
        .map_err(|e| Failed::Unreachable(format!("{e}")))?;
    carrier
        .send
        .ready()
        .await
        .map_err(|e| Failed::Unreachable(format!("HTTP: {e}")))?;
    let answer = carrier
        .send
        .send_request(request)
        .await
        .map_err(|e| Failed::Unreachable(format!("the upgrade: {e}")))?;
    if answer.status() != StatusCode::SWITCHING_PROTOCOLS {
        return Err(Failed::Refused(format!(
            "{node} answered the upgrade {}",
            answer.status()
        )));
    }
    let upgraded = hyper::upgrade::on(answer)
        .await
        .map_err(|e| Failed::Unreachable(format!("the upgrade: {e}")))?;
    carrier.carried.connections.fetch_add(1, Ordering::Relaxed);
    let config = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MAX_WS_MESSAGE))
        .max_frame_size(Some(MAX_WS_MESSAGE));
    Ok(tokio_tungstenite::WebSocketStream::from_raw_socket(
        TokioIo::new(upgraded),
        tungstenite::protocol::Role::Client,
        Some(config),
    )
    .await)
}

fn to_tungstenite(message: WsMessage) -> tungstenite::Message {
    match message {
        WsMessage::Binary(data) => tungstenite::Message::Binary(data),
        WsMessage::Text(text) => tungstenite::Message::Text(text.as_str().into()),
        WsMessage::Ping(data) => tungstenite::Message::Ping(data),
        WsMessage::Pong(data) => tungstenite::Message::Pong(data),
        WsMessage::Close(frame) => {
            tungstenite::Message::Close(frame.map(|f| tungstenite::protocol::CloseFrame {
                code: f.code.into(),
                reason: f.reason.as_str().into(),
            }))
        }
    }
}

fn from_tungstenite(message: tungstenite::Message) -> Option<WsMessage> {
    Some(match message {
        tungstenite::Message::Binary(data) => WsMessage::Binary(data),
        tungstenite::Message::Text(text) => WsMessage::Text(text.as_str().into()),
        tungstenite::Message::Ping(_)
        | tungstenite::Message::Pong(_)
        | tungstenite::Message::Close(_)
        | tungstenite::Message::Frame(_) => return None,
    })
}
