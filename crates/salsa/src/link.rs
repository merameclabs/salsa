//! A link to another node of the instance, made by a CLI from its own node's state directory:
//! `salsa recording verify` and `export` read a recording another node's
//! spool holds through it. It is the relay's link (`salsa_edge`'s `relay.rs`), spoken by the CLI
//! as its node: TLS 1.3 to the node's address in `nodes`, any certificate taken, then `POST
//! /cluster/hello` with a hello bound to the connection by the TLS exporter and signed with the
//! state directory's `keys/node.key`, whose answer must be the other node's hello back, bound the
//! same way and signed by its key in the store. Only then is anything asked.
//!
//! In login mode a node answers only its public URL's authority, which the CLI doesn't know: it
//! names the node's address first, and on a 421 the authority the answer names
//! ([`salsa_edge::http::MISDIRECTED_PREFIX`]).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::client::conn::http1::SendRequest;
use hyper_util::rt::TokioIo;
use salsa_control::store::Store;
use salsa_ipc::keys::{HELLO_BINDING_BYTES, HELLO_NONCE_BYTES, NodeHello, RELAY_EXPORTER_LABEL};
use serde_json::Value;

/// How long the connection, TLS and hellos may take.
const LINK_TIMEOUT: Duration = Duration::from_secs(5);
/// The largest hello answer read.
const MAX_ANSWER: usize = 4096;
/// The largest anchor log read from another node.
const MAX_ANCHOR_LOG: usize = 1 << 30;

/// A link to a node, proven both ways.
pub(crate) struct Link {
    send: SendRequest<Full<Bytes>>,
    host: String,
    node: String,
}

impl Link {
    /// `POST path` with the JSON `body`: the answer's status, headers and body, read up to `max`
    /// bytes.
    pub(crate) async fn post(
        &mut self,
        path: &str,
        body: &Value,
        max: usize,
    ) -> Result<(hyper::StatusCode, hyper::HeaderMap, Bytes)> {
        post(&mut self.send, &self.host, path, body, max)
            .await
            .with_context(|| format!("{} didn't answer {path}", self.node))
    }

    /// The node's anchor log as it is now, and its anchor key's public key, which checks it
    /// (`POST /cluster/recording`'s `anchors`). `asked` is the body's `recording`, when one is.
    pub(crate) async fn anchors(&mut self, asked: Option<&str>) -> Result<(Bytes, [u8; 32])> {
        use base64::Engine as _;
        let mut body = serde_json::json!({"part": "anchors"});
        if let Some(id) = asked {
            body["recording"] = id.into();
        }
        let (status, headers, log) = self
            .post("/cluster/recording", &body, MAX_ANCHOR_LOG)
            .await?;
        let public = headers
            .get(salsa_edge::ANCHOR_KEY_HEADER)
            .and_then(|v| {
                base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .decode(v.as_bytes())
                    .ok()
            })
            .and_then(|k| <[u8; 32]>::try_from(k).ok());
        let (true, Some(public)) = (status == hyper::StatusCode::OK, public) else {
            bail!(
                "{} didn't give its anchor log ({status}): {}",
                self.node,
                String::from_utf8_lossy(&log)
            );
        };
        Ok((log, public))
    }
}

async fn post(
    send: &mut SendRequest<Full<Bytes>>,
    host: &str,
    path: &str,
    body: &Value,
    max: usize,
) -> Result<(hyper::StatusCode, hyper::HeaderMap, Bytes)> {
    send.ready().await?;
    let request = hyper::Request::post(path)
        .header(hyper::header::HOST, host)
        .header(hyper::header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(body.to_string())))?;
    let answer = send.send_request(request).await?;
    let (parts, body) = answer.into_parts();
    let bytes = http_body_util::Limited::new(body, max)
        .collect()
        .await
        .map_err(|e| anyhow!("its answer: {e}"))?
        .to_bytes();
    Ok((parts.status, parts.headers, bytes))
}

/// A link to the node `node`, as the node whose state directory is `state`, whose store is
/// `store`. Refused when `node` is no node of the instance, or not up, or when either hello is.
pub(crate) async fn connect(state: &Path, store: &Store, node: &str) -> Result<Link> {
    tokio::time::timeout(LINK_TIMEOUT, connect_now(state, store, node))
        .await
        .unwrap_or_else(|_| {
            bail!(
                "no link to {node} within {} s: it is away",
                LINK_TIMEOUT.as_secs()
            )
        })
}

async fn connect_now(state: &Path, store: &Store, node: &str) -> Result<Link> {
    let me = salsa_edge::cluster::node_name(state).ok_or_else(|| {
        anyhow!(
            "{} isn't a node's state directory yet (no node file): salsa serve names it at its \
             first start",
            state.display()
        )
    })?;
    let row = store
        .node(node)?
        .ok_or_else(|| anyhow!("{node} is no node of this instance"))?;
    if row.gone {
        bail!("{node} is away (salsa node list)");
    }
    let tcp = tokio::net::TcpStream::connect(&row.address)
        .await
        .with_context(|| format!("{node} is away: connecting to {}", row.address))?;
    let _ = tcp.set_nodelay(true);
    let connector = tokio_rustls::TlsConnector::from(Arc::new(salsa_edge::link_tls()?));
    let name = rustls::pki_types::ServerName::try_from("salsa-node").expect("a DNS name");
    let tls = connector
        .connect(name, tcp)
        .await
        .with_context(|| format!("TLS with {node} at {}", row.address))?;
    let binding = {
        let mut out = [0u8; HELLO_BINDING_BYTES];
        tls.get_ref()
            .1
            .export_keying_material(&mut out, RELAY_EXPORTER_LABEL, None)
            .map_err(|e| anyhow!("the TLS exporter: {e}"))?;
        salsa_ipc::hex(&out)
    };
    let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .context("HTTP")?;
    tokio::spawn(conn);
    let nonce = {
        let mut bytes = [0u8; HELLO_NONCE_BYTES];
        getrandom::fill(&mut bytes).map_err(|e| anyhow!("getrandom: {e}"))?;
        salsa_ipc::hex(&bytes)
    };
    let ours = NodeHello {
        from: me.clone(),
        to: node.to_owned(),
        at_ms: salsa_control::store::now_ms() as i64,
        nonce,
        binding: Some(binding),
    };
    let signature = salsa_keys::node::sign_hello_with_file(state, &ours)
        .map_err(|e| anyhow!("signing this node's hello: {e}"))?;
    let body = salsa_edge::hello_json(&ours, &signature);
    let mut host = row.address.clone();
    let (mut status, _, mut bytes) =
        post(&mut send, &host, "/cluster/hello", &body, MAX_ANSWER).await?;
    // Login mode: the public URL's authority, which the node names.
    if status == hyper::StatusCode::MISDIRECTED_REQUEST
        && let Some(authority) = std::str::from_utf8(&bytes)
            .ok()
            .and_then(|t| t.trim().strip_prefix(salsa_edge::http::MISDIRECTED_PREFIX))
            .and_then(|url| url.split_once("://"))
            .map(|(_, rest)| rest.trim_end_matches('/').to_owned())
    {
        host = authority;
        (status, _, bytes) = post(&mut send, &host, "/cluster/hello", &body, MAX_ANSWER).await?;
    }
    let answer: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if status != hyper::StatusCode::OK {
        bail!(
            "{node} refused this node's hello ({status}): {}",
            answer["reason"]
                .as_str()
                .unwrap_or(&String::from_utf8_lossy(&bytes))
        );
    }
    check_answer(store, &ours, &answer)?;
    Ok(Link {
        send,
        host,
        node: node.to_owned(),
    })
}

/// Whether `answer` is `ours.to`'s hello back, on this connection: the same nonce and binding,
/// signed by its key in the store, within the hello window.
fn check_answer(store: &Store, ours: &NodeHello, answer: &Value) -> Result<()> {
    let refused = |why: &str| anyhow!("{}'s answer to this node's hello {why}", ours.to);
    let (back, signature) = salsa_edge::hello_back(ours, answer).map_err(refused)?;
    let now = salsa_control::store::now_ms() as i64;
    store
        .check_hello(&back, &signature, &ours.from, now)?
        .map_err(|r| refused(&format!("is refused ({}): {}", r.code, r.reason)))
}
