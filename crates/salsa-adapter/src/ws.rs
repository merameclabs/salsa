//! RFB and SSH over WebSocket: a target at a `wss://` URL, as websockify and
//! websocat serve one (E2B's sandboxes among them).
//!
//! - **The connection:** the dialer dials HOST and PORT as for any target; the adapter runs TLS over
//!   that socket (rustls with ring, TLS 1.2 and 1.3, ALPN `http/1.1`, SNI HOST when it is a name,
//!   no resumption), trusting the target's pin, or else the web PKI's roots compiled in
//!   (`webpki-roots`: the sandbox reads no file) and HOST's name.
//! - **The upgrade** (RFC 6455), written here rather than by tungstenite's client so that it sends
//!   exactly this: `GET PATH[?QUERY]`, `Host`, `Upgrade`, `Connection`, a fresh `Sec-WebSocket-Key`,
//!   `Sec-WebSocket-Version: 13`, `Sec-WebSocket-Protocol: binary`, `User-Agent`, then the target's
//!   headers. No `Origin` and no cookie. The answer must be `101` with the right accept, and no
//!   subprotocol or `binary` (websocat answers none, websockify `binary`).
//! - **The stream:** binary messages carry the SSH or RFB bytes. The adapter's code above it is
//!   unchanged: [`relay`] copies between the WebSocket and one end of a `socketpair`, whose other
//!   end the SSH client (as a tokio stream) or the RFB client (as a blocking socket) uses.
//! - **Failures** map to the adapter's [`FailCode`]s: a certificate that doesn't verify is
//!   `CertificateMismatch`; HTTP 401 or 403 `AuthFailed`; any other answer, TLS or TCP failing, or
//!   the 10 s passing `TargetUnreachable`; a text message, or one over 16 MiB, `TargetProtocol`.
//! - **Logs:** `websocket open` (`host`, `path`, `status`, `ms`) or `websocket refused` (`host`,
//!   `path`, `status` or `error`): never a header's value, and never the query.

use std::os::unix::net::UnixStream as StdUnix;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::ServerName;
use salsa_ipc::ws::WsUrl;
use salsa_ipc::{FailCode, WebSocketTransport, WsHeader};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::client::generate_key;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Bytes, Message};

use crate::rdp::connect::PinVerifier;
use crate::{Failure, fail};

/// TLS and the upgrade together, a pause of the adapter not counted (`pause`).
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// The most bytes one of the adapter's binary messages carries.
pub const MAX_WRITE: usize = 64 * 1024;
/// The largest message the adapter takes from the server.
pub const MAX_MESSAGE: usize = 16 << 20;
/// After this long without a message from the server, the adapter sends a Ping.
pub const IDLE_PING: Duration = Duration::from_secs(30);
/// The longest upgrade answer's head.
const MAX_HEAD: usize = 16 * 1024;

/// The `User-Agent` of the upgrade.
pub fn user_agent() -> String {
    format!("salsa/{}", env!("CARGO_PKG_VERSION"))
}

/// The WebSocket's settings: messages and frames up to [`MAX_MESSAGE`].
fn config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE))
}

/// The transport's TLS: TLS 1.3 and 1.2 on ring, ALPN `http/1.1`, no resumption; trusting the pin,
/// or the web PKI's roots and the server's name.
fn tls_config(verifier: Arc<dyn ServerCertVerifier>) -> Result<rustls::ClientConfig, Failure> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|e| fail(FailCode::Internal, format!("the TLS config: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    config.resumption = rustls::client::Resumption::disabled();
    Ok(config)
}

/// The web PKI's verifier: the roots compiled in, the chain, the dates and the name.
pub(crate) fn web_pki(
    roots: rustls::RootCertStore,
) -> Result<Arc<dyn ServerCertVerifier>, Failure> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider)
        .build()
        .map_err(|e| fail(FailCode::Internal, format!("the web PKI's verifier: {e}")))?;
    Ok(verifier)
}

/// The roots compiled into the adapter.
pub(crate) fn builtin_roots() -> rustls::RootCertStore {
    rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    }
}

/// A byte stream the SSH client runs on: the dialed socket, or the relay's end.
pub trait Duplex: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> Duplex for T {}

/// An open WebSocket over TLS over the dialed socket.
pub type Ws<S> = WebSocketStream<tokio_rustls::client::TlsStream<S>>;

/// TLS over `tcp`, then the upgrade, within [`OPEN_TIMEOUT`]: the WebSocket, its binary messages
/// the target's stream. Logs `websocket open` or `websocket refused`.
pub async fn open<S>(tcp: S, transport: &WebSocketTransport) -> Result<Ws<S>, Failure>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    let roots = builtin_roots();
    open_with(tcp, transport, roots).await
}

/// [`open`], with the web PKI's roots given (a test's own CA).
pub async fn open_with<S>(
    tcp: S,
    transport: &WebSocketTransport,
    roots: rustls::RootCertStore,
) -> Result<Ws<S>, Failure>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    let url = salsa_ipc::ws::parse_wss(&transport.url)
        .map_err(|e| fail(FailCode::Internal, format!("the target's url: {e}")))?;
    let started = Instant::now();
    let opened = crate::pause::timeout(OPEN_TIMEOUT, async {
        let tls = handshake(tcp, &url, transport.cert_sha256, roots).await?;
        upgrade(tls, &url, &transport.headers).await
    })
    .await;
    let host = url.host.as_str();
    let path = url.path.as_str();
    match opened {
        Ok(Ok((ws, status))) => {
            tracing::info!(
                host,
                path,
                status,
                ms = started.elapsed().as_millis() as u64,
                "websocket open"
            );
            Ok(ws)
        }
        Ok(Err(Refused { status, failure })) => {
            match status {
                Some(status) => tracing::info!(host, path, status, "websocket refused"),
                None => tracing::info!(host, path, error = %failure.1, "websocket refused"),
            }
            Err(failure)
        }
        Err(_) => {
            let failure = fail(
                FailCode::TargetUnreachable,
                format!(
                    "{}: TLS and the WebSocket upgrade took more than {}s",
                    url.without_query(),
                    OPEN_TIMEOUT.as_secs()
                ),
            );
            tracing::info!(host, path, error = %failure.1, "websocket refused");
            Err(failure)
        }
    }
}

/// Why an open failed: the failure, and the answer's status when there was one.
#[derive(Debug)]
pub struct Refused {
    pub status: Option<u16>,
    pub failure: Failure,
}

impl From<Failure> for Refused {
    fn from(failure: Failure) -> Self {
        Self {
            status: None,
            failure,
        }
    }
}

/// The TLS handshake: the pin, or the web PKI and the name.
pub(crate) async fn handshake<S>(
    tcp: S,
    url: &WsUrl,
    pin: Option<[u8; 32]>,
    roots: rustls::RootCertStore,
) -> Result<tokio_rustls::client::TlsStream<S>, Refused>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let pinned = pin.map(PinVerifier::new);
    let verifier: Arc<dyn ServerCertVerifier> = match &pinned {
        Some(pinned) => pinned.clone(),
        None => web_pki(roots)?,
    };
    let config = tls_config(verifier)?;
    // SNI is HOST when it is a name; an address sends none.
    let name = ServerName::try_from(url.host.clone()).map_err(|e| {
        fail(
            FailCode::Internal,
            format!("the host {:?} as a TLS name: {e}", url.host),
        )
    })?;
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let at = url.without_query();
    connector.connect(name, tcp).await.map_err(|e| {
        let rustls_error = e
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<rustls::Error>());
        let failure = match rustls_error {
            Some(rustls::Error::InvalidCertificate(why)) => {
                let detail = match (pin, pinned.as_ref().and_then(|p| p.presented())) {
                    (Some(_), Some(presented)) => format!(
                        "isn't the target's pin: it {}",
                        salsa_ipc::presented(&presented)
                    ),
                    _ => format!("doesn't verify: {why:?}"),
                };
                tracing::warn!(url = %at, "the WebSocket server's certificate {detail}");
                fail(
                    FailCode::CertificateMismatch,
                    format!("{at}: the server's certificate {detail}"),
                )
            }
            _ => fail(
                FailCode::TargetUnreachable,
                format!("{at}: the TLS handshake: {e}"),
            ),
        };
        Refused::from(failure)
    })
}

/// The upgrade request's bytes, with `key` as its `Sec-WebSocket-Key`. Header values are secret:
/// the request is never logged.
pub fn request(url: &WsUrl, key: &str, headers: &[WsHeader]) -> Vec<u8> {
    let mut out = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Protocol: binary\r\nUser-Agent: {}\r\n",
        url.request_target(),
        url.host_header(),
        user_agent()
    )
    .into_bytes();
    for header in headers {
        out.extend_from_slice(header.name.as_bytes());
        out.extend_from_slice(b": ");
        out.extend_from_slice(header.value.expose());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"\r\n");
    out
}

/// Refuses headers with a value that can't go in a request: one that isn't 1 to 1,024 bytes of
/// 0x20 to 0x7E.
pub(crate) fn check_values(headers: &[WsHeader]) -> Result<(), Failure> {
    match headers
        .iter()
        .find(|h| !salsa_ipc::ws::valid_header_value(h.value.expose()))
    {
        Some(bad) => Err(fail(
            FailCode::AuthFailed,
            format!(
                "the target's header {} has a value that isn't 1 to 1024 bytes of printable \
                 ASCII",
                bad.name
            ),
        )),
        None => Ok(()),
    }
}

/// The upgrade on `stream` (RFC 6455): the WebSocket and the answer's status (101).
pub async fn upgrade<S>(
    mut stream: S,
    url: &WsUrl,
    headers: &[WsHeader],
) -> Result<(WebSocketStream<S>, u16), Refused>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let at = url.without_query();
    let unreachable = |why: String| fail(FailCode::TargetUnreachable, format!("{at}: {why}"));
    check_values(headers)?;
    let key = generate_key();
    let mut request = request(url, &key, headers);
    let written = stream.write_all(&request).await;
    zeroize::Zeroize::zeroize(&mut request);
    written.map_err(|e| unreachable(format!("sending the WebSocket upgrade: {e}")))?;
    stream
        .flush()
        .await
        .map_err(|e| unreachable(format!("sending the WebSocket upgrade: {e}")))?;
    // The answer's head, up to its blank line; what follows is the stream's.
    let mut buf = Vec::with_capacity(1024);
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > MAX_HEAD {
            return Err(unreachable(format!(
                "the WebSocket upgrade's answer is longer than {MAX_HEAD} bytes"
            ))
            .into());
        }
        let mut chunk = [0u8; 2048];
        let n = stream
            .read(&mut chunk)
            .await
            .map_err(|e| unreachable(format!("reading the WebSocket upgrade's answer: {e}")))?;
        if n == 0 {
            return Err(
                unreachable("the server closed before answering the upgrade".into()).into(),
            );
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let rest = buf[end..].to_vec();
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let status = status_line
        .strip_prefix("HTTP/1.1 ")
        .or_else(|| status_line.strip_prefix("HTTP/1.0 "))
        .and_then(|s| s.get(..3))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| unreachable("the server's answer to the upgrade isn't HTTP".into()))?;
    let refused = |failure: Failure| Refused {
        status: Some(status),
        failure,
    };
    match status {
        101 => {}
        401 | 403 => {
            return Err(refused(fail(
                FailCode::AuthFailed,
                format!("{at}: the server refused the WebSocket upgrade: HTTP {status}"),
            )));
        }
        _ => {
            return Err(refused(unreachable(format!(
                "the server answered the WebSocket upgrade with HTTP {status}, not 101"
            ))));
        }
    }
    let field = |name: &str| {
        head.split("\r\n").skip(1).find_map(|line| {
            let (n, v) = line.split_once(':')?;
            n.trim()
                .eq_ignore_ascii_case(name)
                .then(|| v.trim().to_owned())
        })
    };
    let has_token = |name: &str, token: &str| {
        field(name).is_some_and(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case(token)))
    };
    if !has_token("upgrade", "websocket") || !has_token("connection", "upgrade") {
        return Err(refused(unreachable(
            "the server's 101 isn't a WebSocket upgrade".into(),
        )));
    }
    if field("sec-websocket-accept").as_deref() != Some(derive_accept_key(key.as_bytes()).as_str())
    {
        return Err(refused(unreachable(
            "the server's Sec-WebSocket-Accept is wrong".into(),
        )));
    }
    match field("sec-websocket-protocol") {
        None => {}
        Some(p) if p == "binary" => {}
        Some(p) => {
            return Err(refused(unreachable(format!(
                "the server chose the subprotocol {p:?}, not binary"
            ))));
        }
    }
    let ws = WebSocketStream::from_partially_read(stream, rest, Role::Client, Some(config())).await;
    Ok((ws, status))
}

/// Copies between the WebSocket and `local` (one end of a `socketpair`) until either ends: each
/// binary message's payload to `local`, and what `local` gives as binary messages of at most
/// [`MAX_WRITE`]. Pings are answered; after [`IDLE_PING`] without a message from the server, it
/// sends one. A Close or the connection's end ends it (`Ok`); a text message, a message over
/// [`MAX_MESSAGE`], or another protocol error is `TargetProtocol`. `local` is shut down at the end,
/// so the client on its other end sees the target close.
pub async fn relay<S>(ws: WebSocketStream<S>, local: tokio::net::UnixStream) -> Result<(), Failure>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (sink, mut stream) = ws.split();
    let sink = Arc::new(tokio::sync::Mutex::new(sink));
    let (mut local_read, mut local_write) = local.into_split();
    // Local → server: binary messages of at most MAX_WRITE.
    let up = {
        let sink = sink.clone();
        async move {
            let mut buf = vec![0u8; MAX_WRITE];
            loop {
                let n = match local_read.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                let sent = sink
                    .lock()
                    .await
                    .send(Message::Binary(Bytes::copy_from_slice(&buf[..n])))
                    .await;
                if sent.is_err() {
                    break;
                }
            }
            let _ = sink.lock().await.send(Message::Close(None)).await;
        }
    };
    // Server → local, with the Ping when the server is quiet.
    let down = async move {
        loop {
            let next = tokio::time::timeout(IDLE_PING, stream.next()).await;
            let message = match next {
                Err(_) => {
                    let mut sink = sink.lock().await;
                    if sink.send(Message::Ping(Bytes::new())).await.is_err() {
                        return Ok(());
                    }
                    continue;
                }
                Ok(None) => return Ok(()),
                Ok(Some(Err(e))) => {
                    use tokio_tungstenite::tungstenite::Error;
                    return match e {
                        Error::Capacity(why) => Err(fail(
                            FailCode::TargetProtocol,
                            format!("the WebSocket server sent a message over 16 MiB: {why}"),
                        )),
                        Error::Protocol(why) => Err(fail(
                            FailCode::TargetProtocol,
                            format!("the WebSocket server broke the protocol: {why}"),
                        )),
                        // A text message whose bytes aren't UTF-8 is still a text message,
                        // not the connection's end.
                        Error::Utf8(_) => Err(fail(
                            FailCode::TargetProtocol,
                            "the WebSocket server sent a text message",
                        )),
                        // The connection's end.
                        _ => Ok(()),
                    };
                }
                Ok(Some(Ok(message))) => message,
            };
            match message {
                Message::Binary(bytes) => {
                    if local_write.write_all(&bytes).await.is_err() {
                        return Ok(());
                    }
                }
                Message::Text(_) => {
                    return Err(fail(
                        FailCode::TargetProtocol,
                        "the WebSocket server sent a text message",
                    ));
                }
                // tungstenite queues the Pong; flush it now.
                Message::Ping(_) => {
                    let _ = sink.lock().await.flush().await;
                }
                Message::Pong(_) | Message::Frame(_) => {}
                Message::Close(_) => return Ok(()),
            }
        }
    };
    tokio::select! {
        result = down => result,
        () = up => Ok(()),
    }
}

/// A transport's link: the client's end of the `socketpair`, and where the relay leaves its
/// failure, which the session reports in place of the target closing.
pub struct Link {
    pub local: StdUnix,
    pub failure: Arc<Mutex<Option<Failure>>>,
}

/// The relay's failure in `slot`, if it ended with one, else `failure`: a relay's protocol
/// failure says more than the end it caused.
pub fn relayed(slot: Option<&Arc<Mutex<Option<Failure>>>>, failure: Failure) -> Failure {
    slot.and_then(|slot| crate::recorder::lock(slot).clone())
        .unwrap_or(failure)
}

/// Starts the relay on the current runtime: the client's end, as a blocking socket.
pub fn spawn_relay<S>(ws: WebSocketStream<S>) -> Result<Link, Failure>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let pair_failed = |e: std::io::Error| {
        fail(
            FailCode::Internal,
            format!("the WebSocket's socketpair: {e}"),
        )
    };
    let (ours, theirs) = StdUnix::pair().map_err(pair_failed)?;
    // A second descriptor of the relay's end keeps the client from seeing the end before the
    // relay's failure is in its slot.
    let held = theirs.try_clone().map_err(pair_failed)?;
    theirs.set_nonblocking(true).map_err(pair_failed)?;
    let theirs = tokio::net::UnixStream::from_std(theirs).map_err(pair_failed)?;
    let failure: Arc<Mutex<Option<Failure>>> = Arc::default();
    let slot = failure.clone();
    tokio::spawn(async move {
        if let Err(failure) = relay(ws, theirs).await {
            tracing::warn!(
                code = failure.0.as_str(),
                "the WebSocket relay: {}",
                failure.1
            );
            *crate::recorder::lock(&slot) = Some(failure);
        }
        drop(held);
    });
    Ok(Link {
        local: ours,
        failure,
    })
}

#[cfg(test)]
mod tests;
