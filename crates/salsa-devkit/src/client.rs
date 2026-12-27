//! A minimal SWP client over WSS or WebTransport, for probes and tests. Every connection is
//! authorized by a ticket: [`Client::attach`] launches, redeems, connects and proves
//! possession.
//!
//! Over WebTransport (`salsa-proto`'s README §3a) it follows the mapping as
//! the page does: channels below 16 on the main stream, each channel from 16 up on a
//! unidirectional stream of the server's, whose frames it keeps until the attachment's `Opened`,
//! `Joined` or `Resumed` and drops after `Closed`; the close code is the session's. It doesn't
//! race the transports: [`set_transport`] or [`Client::attach_over`] picks one.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use futures_util::{SinkExt, StreamExt};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use salsa_proto::audio::{AudioMessage, MAX_AUDIO_MESSAGE};
use salsa_proto::channel::{
    AUDIO, CLIPBOARD, CONTROL, CURSOR, DISPLAY, FEEDBACK, INPUT, TERMINAL, VIDEO,
};
use salsa_proto::clipboard::{ClipboardMessage, MAX_TEXT};
use salsa_proto::control::{ClientMode, ControlMessage, Hello, Proof, Welcome};
use salsa_proto::cursor::CursorMessage;
use salsa_proto::display::DisplayMessage;
use salsa_proto::feedback::FeedbackMessage;
use salsa_proto::frame::{
    FLAG_MORE, Frame, MAX_FRAME_PAYLOAD, Reassembler, StreamDecoder, decode_datagram,
    decode_frames, encode_datagram, encode_message,
};
use salsa_proto::input::InputMessage;
use salsa_proto::terminal::TerminalMessage;
use salsa_proto::video::VideoMessage;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue, Uri};
use web_transport_quinn as wt;
use web_transport_quinn::quinn;

use crate::ticket::{self, Launch, PopKey, Refused, process_key};

/// What the client received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Message(ControlMessage),
    /// A message on the terminal channel (3).
    Terminal(TerminalMessage),
    /// A desktop session's input-channel (1) message: a `Notice`.
    Input(InputMessage),
    /// A desktop session's cursor-channel (4) message.
    Cursor(CursorMessage),
    /// A desktop session's clipboard-channel (6) message: text copied on the target.
    Clipboard(ClipboardMessage),
    /// A desktop session's display-channel (16) message, and its encoded size.
    Display(DisplayMessage, usize),
    /// A desktop session's video-channel (17) message, and its encoded size.
    Video(VideoMessage, usize),
    /// A desktop session's audio-channel (7) message: `datagram` when it came as one,
    /// and `bytes`, the datagram's whole size, or the message's payload on the stream.
    Audio {
        message: AudioMessage,
        datagram: bool,
        bytes: usize,
    },
    /// The server closed the WebSocket, with this close code (if any) and reason.
    Closed(Option<u16>, String),
}

/// Headers every WebSocket upgrade of this process carries, such as a session cookie and an
/// `Origin` for a login-mode server (`probe term --header`). Set once, before connecting.
static UPGRADE_HEADERS: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();

/// Sets the headers every WebSocket upgrade carries; `NAME: VALUE` each.
pub fn set_upgrade_headers(headers: &[String]) -> Result<()> {
    let mut parsed = Vec::with_capacity(headers.len());
    for h in headers {
        let (name, value) = h
            .split_once(':')
            .with_context(|| format!("--header {h:?} isn't NAME: VALUE"))?;
        parsed.push((name.trim().to_owned(), value.trim().to_owned()));
    }
    UPGRADE_HEADERS
        .set(parsed)
        .map_err(|_| anyhow::anyhow!("the upgrade headers are already set"))
}

/// An `Origin` header only WebSocket upgrades of this process carry (`probe watch --origin`):
/// not its launches or redeems. Set once, before connecting.
static UPGRADE_ORIGIN: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Sets the `Origin` every WebSocket upgrade carries, and nothing else does.
pub fn set_upgrade_origin(origin: &str) -> Result<()> {
    HeaderValue::from_str(origin).with_context(|| format!("--origin {origin:?}"))?;
    UPGRADE_ORIGIN
        .set(origin.to_owned())
        .map_err(|_| anyhow::anyhow!("the upgrade origin is already set"))
}

/// The process's [`set_upgrade_headers`], which its launches and redeems carry too.
pub fn process_headers() -> Vec<(&'static str, &'static str)> {
    UPGRADE_HEADERS
        .get()
        .into_iter()
        .flatten()
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect()
}

/// Where this process connects for one `HOST:PORT` (`probe term --resolve`, as curl's): the
/// address. TLS (SNI) and the `Host` header keep the URL's host.
/// `bench relay --direct-at`/`--via-at` change it before each leg's connection ([`resolve_now`]).
static RESOLVE: std::sync::Mutex<Option<(String, u16, std::net::IpAddr)>> =
    std::sync::Mutex::new(None);

/// Sets `HOST:PORT:ADDR`: connections to HOST:PORT go to ADDR:PORT. ADDR is an IP address,
/// bracketed or not for IPv6.
pub fn set_resolve(spec: &str) -> Result<()> {
    let bad =
        || anyhow::anyhow!("--resolve {spec:?} isn't HOST:PORT:ADDR, with ADDR an IP address");
    let (host, rest) = spec.split_once(':').ok_or_else(bad)?;
    let (port, addr) = rest.split_once(':').ok_or_else(bad)?;
    let port: u16 = port.parse().map_err(|_| bad())?;
    let addr = addr
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse()
        .map_err(|_| bad())?;
    if host.is_empty() {
        return Err(bad());
    }
    let mut resolve = RESOLVE.lock().unwrap_or_else(|e| e.into_inner());
    if resolve.is_some() {
        anyhow::bail!("--resolve is already set");
    }
    *resolve = Some((host.to_ascii_lowercase(), port, addr));
    Ok(())
}

/// From now on, connections to `url`'s host and port go to `addr` (on that port), whatever was
/// set before; `None` undoes it. For a bench that reaches each node of an instance at the public
/// URL's name in turn (`bench relay --direct-at`), its connections made one after another.
pub fn resolve_now(url: &str, addr: Option<std::net::IpAddr>) -> Result<()> {
    let uri: Uri = url.parse().with_context(|| format!("{url} isn't a URL"))?;
    let host = uri.host().context("the URL has no host")?;
    let port = uri.port_u16().unwrap_or(443);
    let host = host.trim_start_matches('[').trim_end_matches(']');
    *RESOLVE.lock().unwrap_or_else(|e| e.into_inner()) =
        addr.map(|addr| (host.to_ascii_lowercase(), port, addr));
    Ok(())
}

/// Where to connect for `host` and `port`: [`set_resolve`]'s address when it names them.
fn connect_addr(host: &str, port: u16) -> Option<std::net::SocketAddr> {
    let resolve = RESOLVE.lock().unwrap_or_else(|e| e.into_inner());
    let (h, p, addr) = resolve.as_ref()?;
    (h.eq_ignore_ascii_case(host) && *p == port).then_some(std::net::SocketAddr::new(*addr, port))
}

/// What carries a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum Transport {
    #[default]
    Wss,
    Webtransport,
}

impl Transport {
    /// Its name in the PoP input, the server's log and the commands' JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Wss => "wss",
            Self::Webtransport => "webtransport",
        }
    }

    /// The other one (`ticket connect --proof other-transport`).
    pub fn other(self) -> Self {
        match self {
            Self::Wss => Self::Webtransport,
            Self::Webtransport => Self::Wss,
        }
    }
}

/// The transport this process's [`Client::attach`] and [`Client::connect`] use (`--transport`).
static TRANSPORT: std::sync::OnceLock<Transport> = std::sync::OnceLock::new();

/// Sets the transport every connection of this process uses unless it names one. Set once.
pub fn set_transport(transport: Transport) -> Result<()> {
    TRANSPORT
        .set(transport)
        .map_err(|_| anyhow::anyhow!("the transport is already set"))
}

/// `SO_RECVBUF` for every WSS connection's TCP socket of this process, set before it connects,
/// and every WebTransport connection's QUIC receive window (`probe watch --rcvbuf`): a
/// small one makes a reader that stalls back up the server's queue at once, where loopback would
/// autotune it to megabytes.
static RCVBUF: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

/// Sets [`RCVBUF`]. Set once.
pub fn set_rcvbuf(bytes: u32) -> Result<()> {
    RCVBUF
        .set(bytes)
        .map_err(|_| anyhow::anyhow!("the receive buffer is already set"))
}

/// Every connection of this process says in its `Hello` that it answers each `VideoFrame` with a
/// `VideoReceived` (`probe desktop --video-received`, `probe watch --video-received`), as a page
/// does.
static VIDEO_RECEIVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the clients made from now on say `Hello.packed_many`: they unpack a `Packed` of
/// several display messages. For the process, as [`VIDEO_RECEIVED`] is.
static PACKED_MANY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Sets [`PACKED_MANY`].
pub fn packed_many() {
    PACKED_MANY.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Sets [`VIDEO_RECEIVED`].
pub fn set_video_received() {
    VIDEO_RECEIVED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The process's [`set_transport`], or WSS.
pub fn process_transport() -> Transport {
    TRANSPORT.get().copied().unwrap_or_default()
}

/// A WebTransport session request the server refused, with its status. The QUIC handshake had
/// finished, so the certificate the server presented is known all the same.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the server refused the WebTransport session request with status {status}")]
pub struct Rejected {
    pub status: u16,
    /// The SHA-256 of the certificate the server presented, in lowercase hex.
    pub certificate_sha256: Option<String>,
}

pub struct Client {
    link: Link,
    control: Reassembler,
    terminal: Reassembler,
    input: Reassembler,
    cursor: Reassembler,
    clipboard: Reassembler,
    display: Reassembler,
    video: Reassembler,
    audio: Reassembler,
    pending: VecDeque<Event>,
    /// Payload bytes of display and video frames read since [`Client::take_picture_read`].
    picture_read: u64,
    /// The frame of the last `VideoFrame` handed out, if the last video message was one: what a
    /// frame stream's droppable access unit must follow (README §3a).
    last_video: Option<u64>,
    /// Frame streams' access units dropped because they didn't come right after the frame they
    /// follow.
    late_frames: u64,
}

/// The connection itself.
enum Link {
    Ws(Box<WebSocketStream<TlsStream<TcpStream>>>),
    Wt(Box<WebTransportLink>),
}

/// A WebTransport session's streams, from the client's side.
pub struct WebTransportLink {
    session: wt::Session,
    /// The main stream's send side; `None` once finished.
    main: Option<wt::SendStream>,
    /// What the reader tasks read, in the order they read it.
    wire: tokio::sync::mpsc::Receiver<Wire>,
    main_decoder: StreamDecoder,
    /// Each unidirectional stream of the server's, by the order it arrived in.
    bulk: BTreeMap<usize, BulkStream>,
    /// The attachment's `Opened`, `Joined` or `Resumed` has come on the main stream, and its
    /// `Closed` hasn't.
    attached: bool,
    /// `Closed` came: bulk frames read from here on are dropped.
    over: bool,
    /// Bulk events that came before the attachment.
    held: Vec<Event>,
    /// Whether the readers of the server's unidirectional streams read.
    reading_bulk: tokio::sync::watch::Sender<bool>,
    /// The SHA-256 of the certificate the server presented, in lowercase hex.
    certificate_sha256: Option<String>,
    /// Every this many channel-7 datagrams received, one is discarded before anything else, as
    /// a lossy link would (`--drop-audio-every`); 0 discards none.
    drop_audio_every: u64,
    /// Channel-7 datagrams received, the discarded ones included.
    audio_datagrams: u64,
    /// The edge's `Challenge` ahead of `Hello` came, on its stream: there is at most one.
    early_challenge: bool,
    /// Keeps the endpoint's socket for the connection's life.
    _endpoint: quinn::Endpoint,
}

/// One of the server's unidirectional streams.
#[derive(Default)]
struct BulkStream {
    decoder: StreamDecoder,
    /// The channel its frames are of, once one came.
    channel: Option<u64>,
    finished: bool,
    /// It ended without finishing: the server reset it (README §3a's frame streams).
    reset: bool,
    /// A channel-17 stream's frames of the message they begin, until its last frame; a reset
    /// stream's are dropped (README §3a).
    held: Vec<Frame>,
    held_bytes: usize,
}

/// What a reader task read.
enum Wire {
    Main(Vec<u8>),
    Bulk(usize, Vec<u8>),
    /// A unidirectional stream ended: cleanly, or not.
    BulkEnd(usize, bool),
    /// A datagram.
    Datagram(Vec<u8>),
    /// The session ended, after everything the main stream carried.
    Closed(Option<u16>, String),
}

/// What a WebTransport connection needs beyond its URL.
#[derive(Debug, Clone, Default)]
pub struct WebTransportOptions {
    /// The SHA-256 hashes (hex) of the certificates to accept. With none, `insecure` accepts any
    /// certificate.
    pub pins: Vec<String>,
    /// The connection's receive window for each stream, when it shouldn't be quinn's: a test
    /// that stops reading a stream makes it small, so that the stream backs up soon.
    pub stream_receive_window: Option<u32>,
    /// Open no main stream: a test's, for a session that never starts SWP. Nothing can be sent
    /// on such a connection; it only hears the session's close.
    pub no_main_stream: bool,
    /// The address to send from, when it shouldn't be the system's choice: a test's, to come
    /// from another loopback address than the server's.
    pub local: Option<std::net::IpAddr>,
}

/// The largest cursor or display message a client reassembles.
pub const DESKTOP_MESSAGE_LIMIT: usize = 1024 * 1024;
/// The largest video-channel message a client reassembles: an access unit of up to 3 MiB
/// and its fields.
pub const VIDEO_MESSAGE_LIMIT: usize = 4 * 1024 * 1024;

impl Client {
    /// Connects to `wss://HOST:PORT/PATH`. With `insecure`, any server certificate is accepted
    /// (the dev server's is self-signed).
    pub async fn connect(url: &str, insecure: bool) -> Result<Self> {
        Self::connect_with(url, insecure, &process_headers()).await
    }

    /// Gets a ticket for `what` (launch, then redeem with the process's key), connects with the
    /// process's headers, and completes the ticketed handshake. A refusal is a
    /// [`Refused`](crate::ticket::Refused).
    pub async fn attach(url: &str, insecure: bool, what: &Launch) -> Result<Self> {
        let (client, _) =
            Self::attach_with(url, insecure, what, &process_headers(), process_key()).await?;
        Ok(client)
    }

    /// [`Client::attach`], with these headers on the launch, the redeem and the upgrade, and this
    /// key. Returns the server's `Welcome` too.
    pub async fn attach_with(
        url: &str,
        insecure: bool,
        what: &Launch,
        headers: &[(&str, &str)],
        key: &PopKey,
    ) -> Result<(Self, Welcome)> {
        Self::attach_over(process_transport(), url, insecure, what, headers, key).await
    }

    /// [`Client::attach_with`], over `transport`. Over WebTransport the connection pins the
    /// certificate hashes that redeeming answered, whatever `insecure` says: `insecure` is for
    /// the HTTPS requests. If the redeem offered none, it fails.
    pub async fn attach_over(
        transport: Transport,
        url: &str,
        insecure: bool,
        what: &Launch,
        headers: &[(&str, &str)],
        key: &PopKey,
    ) -> Result<(Self, Welcome)> {
        let options = WebTransportOptions::default();
        Self::attach_with_options(transport, url, insecure, what, headers, key, &options).await
    }

    /// [`Client::attach_over`], with `options` for a WebTransport connection; its pins are the
    /// redeem's.
    pub async fn attach_with_options(
        transport: Transport,
        url: &str,
        insecure: bool,
        what: &Launch,
        headers: &[(&str, &str)],
        key: &PopKey,
        options: &WebTransportOptions,
    ) -> Result<(Self, Welcome)> {
        let issued = ticket::issue(url, what, key, headers, insecure).await?;
        let mut client = match transport {
            Transport::Wss => Self::connect_with(url, insecure, headers).await?,
            Transport::Webtransport => {
                if issued.certificate_hashes.is_empty() {
                    bail!("the server offers no WebTransport");
                }
                let options = WebTransportOptions {
                    pins: issued.certificate_hashes.clone(),
                    ..options.clone()
                };
                Self::connect_webtransport(url, false, headers, &options).await?
            }
        };
        let welcome = client
            .handshake_with_ticket(
                salsa_proto::SUPPORTED_VERSIONS,
                &issued.ticket,
                &issued.edge,
                key,
            )
            .await?;
        Ok((client, welcome))
    }

    /// [`Client::connect`], with these headers on the upgrade request (and not the process's
    /// [`set_upgrade_headers`]).
    pub async fn connect_with(url: &str, insecure: bool, headers: &[(&str, &str)]) -> Result<Self> {
        let uri: Uri = url.parse().with_context(|| format!("parsing {url}"))?;
        if uri.scheme_str() != Some("wss") {
            bail!("{url} isn't a wss:// URL");
        }
        let (tls, _) = tls_connect(&uri, insecure).await?;
        let mut request = url.into_client_request()?;
        for (name, value) in headers {
            request.headers_mut().append(
                HeaderName::from_bytes(name.as_bytes())?,
                HeaderValue::from_str(value)?,
            );
        }
        if let Some(origin) = UPGRADE_ORIGIN.get() {
            request
                .headers_mut()
                .insert("origin", HeaderValue::from_str(origin)?);
        }
        let (ws, _) = tokio_tungstenite::client_async(request, tls)
            .await
            .context("WebSocket handshake")?;
        Ok(Self::over(Link::Ws(Box::new(ws))))
    }

    fn over(link: Link) -> Self {
        Self {
            link,
            control: Reassembler::default(),
            terminal: Reassembler::default(),
            input: Reassembler::new(64 * 1024),
            cursor: Reassembler::new(DESKTOP_MESSAGE_LIMIT),
            clipboard: Reassembler::new(MAX_TEXT + 32),
            display: Reassembler::new(DESKTOP_MESSAGE_LIMIT),
            video: Reassembler::new(VIDEO_MESSAGE_LIMIT),
            audio: Reassembler::new(MAX_AUDIO_MESSAGE),
            pending: VecDeque::new(),
            picture_read: 0,
            last_video: None,
            late_frames: 0,
        }
    }

    /// Opens a WebTransport session at `https://HOST:PORT` of `url` (a `wss://` or `https://`
    /// URL), with the URL's path and query, or `/swp` when it has no path; then its main stream.
    /// `headers` go on the session request, and [`set_resolve`] applies.
    ///
    /// The server's certificate must be one of `options.pins`; with none, `insecure` accepts any,
    /// and without it nothing is accepted. A certificate that isn't pinned fails here, before any
    /// `Hello`, with an error that names it. A request the server refuses is a [`Rejected`],
    /// with the certificate's hash.
    pub async fn connect_webtransport(
        url: &str,
        insecure: bool,
        headers: &[(&str, &str)],
        options: &WebTransportOptions,
    ) -> Result<Self> {
        let request = webtransport_url(url)?;
        let host = request
            .host_str()
            .context("the URL has no host")?
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        let port = request.port().unwrap_or(443);
        let addr = match connect_addr(&host, port) {
            Some(addr) => addr,
            // One address, and no second try as TCP has: an IPv4 one where the name has one,
            // because `localhost` may come as `::1` first where nothing listens on it.
            None => {
                let mut addrs: Vec<_> = tokio::net::lookup_host((host.as_str(), port))
                    .await
                    .with_context(|| format!("resolving {host}"))?
                    .collect();
                addrs.sort_by_key(|a| !a.is_ipv4());
                *addrs
                    .first()
                    .with_context(|| format!("{host} has no address"))?
            }
        };
        if options.pins.is_empty() && !insecure {
            bail!(
                "a WebTransport connection needs --cert-sha256, or --insecure to accept any certificate"
            );
        }
        let mut pins = Vec::with_capacity(options.pins.len());
        for pin in &options.pins {
            pins.push(unhex32(pin).with_context(|| format!("{pin:?} isn't a SHA-256 in hex"))?);
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = Arc::new(PinnedServerCert::new(provider.clone(), pins));
        let mut tls = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(verifier.clone())
            .with_no_client_auth();
        tls.alpn_protocols = vec![wt::ALPN.as_bytes().to_vec()];
        let mut config = quinn::ClientConfig::new(Arc::new(
            quinn::crypto::rustls::QuicClientConfig::try_from(tls)?,
        ));
        if options.stream_receive_window.is_some() || RCVBUF.get().is_some() {
            let mut transport = quinn::TransportConfig::default();
            if let Some(&window) = options.stream_receive_window.as_ref().or(RCVBUF.get()) {
                transport.stream_receive_window(window.into());
            }
            // `--rcvbuf` over WebTransport: the whole connection's window, so that a reader that
            // stalls backs up every stream of the server's at once, frame streams too.
            if let Some(&bytes) = RCVBUF.get() {
                transport.receive_window(bytes.into());
            }
            config.transport_config(Arc::new(transport));
        }
        let local: std::net::SocketAddr = match options.local {
            Some(ip) => (ip, 0).into(),
            None if addr.is_ipv4() => (std::net::Ipv4Addr::UNSPECIFIED, 0).into(),
            None => (std::net::Ipv6Addr::UNSPECIFIED, 0).into(),
        };
        let endpoint = quinn::Endpoint::client(local).context("binding a UDP socket")?;
        let connecting = endpoint
            .connect_with(config, addr, &host)
            .context("starting a QUIC connection")?;
        let conn = match connecting.await {
            Ok(conn) => conn,
            Err(e) => {
                // A certificate the verifier refused is why, whatever QUIC calls it.
                let presented = verifier.presented.lock().expect("not poisoned").clone();
                return Err(match presented {
                    Some((sha256, false)) => anyhow::anyhow!(
                        "the server's certificate (sha256 {sha256}) isn't one of the pinned ones"
                    ),
                    _ => anyhow::Error::new(e).context(format!("the QUIC handshake with {addr}")),
                });
            }
        };
        let certificate_sha256 = verifier
            .presented
            .lock()
            .expect("not poisoned")
            .clone()
            .map(|(sha256, _)| sha256);
        let mut connect = wt::proto::ConnectRequest::new(request);
        for (name, value) in headers {
            connect = connect.with_header(
                wt::http::HeaderName::from_bytes(name.as_bytes())?,
                wt::http::HeaderValue::from_str(value)?,
            );
        }
        let session = match wt::Session::connect(conn, connect).await {
            Ok(session) => session,
            // A status that isn't 200: the library reads it either way.
            Err(wt::ClientError::HttpError(
                wt::ConnectError::ErrorStatus(status)
                | wt::ConnectError::ProtoError(
                    wt::proto::ConnectError::WrongStatus(Some(status))
                    | wt::proto::ConnectError::ErrorStatus(status),
                ),
            )) => {
                return Err(Rejected {
                    status: status.as_u16(),
                    certificate_sha256,
                }
                .into());
            }
            Err(e) => return Err(e).context("the WebTransport session request"),
        };
        // The main stream: the first bidirectional stream, right after the session is ready.
        let (main, recv) = if options.no_main_stream {
            (None, None)
        } else {
            let (main, recv) = session.open_bi().await.context("opening the main stream")?;
            (Some(main), Some(recv))
        };
        let (wire_tx, wire) = tokio::sync::mpsc::channel(WIRE_QUEUE);
        let (reading_bulk, reading) = tokio::sync::watch::channel(true);
        tokio::spawn(read_main(session.clone(), recv, wire_tx.clone()));
        tokio::spawn(read_datagrams(session.clone(), wire_tx.clone()));
        tokio::spawn(accept_bulk(session.clone(), wire_tx, reading));
        Ok(Self::over(Link::Wt(Box::new(WebTransportLink {
            session,
            main,
            wire,
            main_decoder: StreamDecoder::default(),
            bulk: BTreeMap::new(),
            attached: false,
            over: false,
            held: Vec::new(),
            reading_bulk,
            certificate_sha256,
            drop_audio_every: 0,
            audio_datagrams: 0,
            early_challenge: false,
            _endpoint: endpoint,
        }))))
    }

    /// The transport this connection is on.
    pub fn transport(&self) -> Transport {
        match self.link {
            Link::Ws(_) => Transport::Wss,
            Link::Wt(_) => Transport::Webtransport,
        }
    }

    /// The WebTransport session's side of this connection, if it is on one.
    pub fn webtransport(&mut self) -> Option<&mut WebTransportLink> {
        match &mut self.link {
            Link::Ws(_) => None,
            Link::Wt(link) => Some(link),
        }
    }

    /// The channels that arrived on unidirectional streams, sorted: none over WSS.
    pub fn bulk_streams(&self) -> Vec<u64> {
        match &self.link {
            Link::Ws(_) => Vec::new(),
            Link::Wt(link) => {
                let mut channels: Vec<u64> = link
                    .bulk
                    .values()
                    .filter_map(|b| b.channel)
                    .filter(|&c| c != salsa_proto::channel::CONTROL)
                    .collect();
                channels.sort_unstable();
                channels
            }
        }
    }

    /// Sends one control message.
    pub async fn send(&mut self, message: &ControlMessage) -> Result<()> {
        let mut wire = Vec::new();
        encode_message(CONTROL, &message.encode(), &mut wire);
        self.send_binary(wire).await
    }

    /// Sends one terminal-channel message.
    pub async fn send_terminal(&mut self, message: &TerminalMessage) -> Result<()> {
        let mut wire = Vec::new();
        encode_message(TERMINAL, &message.encode(), &mut wire);
        self.send_binary(wire).await
    }

    /// Sends one input-channel message: a desktop's `Pointer` or `KeySym`.
    pub async fn send_input(&mut self, message: &InputMessage) -> Result<()> {
        let mut wire = Vec::new();
        encode_message(INPUT, &message.encode(), &mut wire);
        self.send_binary(wire).await
    }

    /// Sends one feedback-channel message: a passthrough client's `Presented`.
    pub async fn send_feedback(&mut self, message: &FeedbackMessage) -> Result<()> {
        let mut wire = Vec::new();
        encode_message(FEEDBACK, &message.encode(), &mut wire);
        self.send_binary(wire).await
    }

    /// Sends one clipboard-channel message: a desktop controller's `Text`.
    /// A frame never spans WebSocket messages, but a message's frames may: each frame goes as its
    /// own message, as the browser sends a large one, since the server takes at most 1 MiB in one.
    pub async fn send_clipboard(&mut self, message: &ClipboardMessage) -> Result<()> {
        let payload = message.encode();
        let mut chunks = payload.chunks(MAX_FRAME_PAYLOAD).peekable();
        while let Some(chunk) = chunks.next() {
            let mut wire = Vec::new();
            Frame {
                channel: CLIPBOARD,
                flags: if chunks.peek().is_some() {
                    FLAG_MORE
                } else {
                    0
                },
                payload: chunk.to_vec(),
            }
            .encode(&mut wire);
            self.send_binary(wire).await?;
        }
        Ok(())
    }

    /// Sends whatever bytes the caller chose: one binary WebSocket message, or the main stream's
    /// next bytes.
    pub async fn send_binary(&mut self, bytes: Vec<u8>) -> Result<()> {
        match &mut self.link {
            Link::Ws(ws) => ws.send(WsMessage::Binary(bytes.into())).await?,
            Link::Wt(link) => {
                link.main
                    .as_mut()
                    .context("the main stream is finished")?
                    .write_all(&bytes)
                    .await?
            }
        }
        Ok(())
    }

    /// Sends one input-channel message as a datagram: over WebTransport only. The
    /// caller chooses what it holds; the server takes a numbered motion `Pointer` alone.
    pub fn send_input_datagram(&mut self, message: &InputMessage) -> Result<()> {
        self.send_datagram(encode_datagram(INPUT, &message.encode()))
    }

    /// Sends `bytes` as one datagram, whatever they hold: over WebTransport only.
    pub fn send_datagram(&mut self, bytes: Vec<u8>) -> Result<()> {
        match &self.link {
            Link::Ws(_) => bail!("a WebSocket has no datagrams"),
            Link::Wt(link) => link
                .session
                .send_datagram(bytes.into())
                .context("sending a datagram"),
        }
    }

    /// Sends a text WebSocket message (a protocol error in SWP).
    pub async fn send_text(&mut self, text: &str) -> Result<()> {
        match &mut self.link {
            Link::Ws(ws) => ws.send(WsMessage::Text(text.into())).await?,
            Link::Wt(_) => bail!("a WebTransport stream has no text messages"),
        }
        Ok(())
    }

    /// The next control or terminal message, or the close.
    pub async fn recv(&mut self) -> Result<Event> {
        loop {
            if let Some(event) = self.pending.pop_front() {
                if self.out_of_place(&event) {
                    continue;
                }
                return Ok(event);
            }
            let ws = match &mut self.link {
                Link::Ws(ws) => ws,
                Link::Wt(_) => {
                    self.recv_webtransport().await?;
                    continue;
                }
            };
            let Some(message) = ws.next().await else {
                return Ok(Event::Closed(None, String::new()));
            };
            match message {
                Ok(WsMessage::Binary(data)) => {
                    for frame in decode_frames(&data)? {
                        if let Some(event) = self.frame(frame)? {
                            self.pending.push_back(event);
                        }
                    }
                }
                Ok(WsMessage::Close(frame)) => {
                    return Ok(match frame {
                        Some(f) => Event::Closed(Some(f.code.into()), f.reason.to_string()),
                        None => Event::Closed(None, String::new()),
                    });
                }
                Ok(WsMessage::Text(_)) => bail!("the server sent a text message"),
                Ok(_) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// The payload bytes of display and video frames read since the last call, whole messages or
    /// not: what a link has carried of the picture (`probe desktop --link-kbps`), over WSS where
    /// the server sends a large message in chunks (`crates/salsa-edge/src/wss.rs`).
    pub fn take_picture_read(&mut self) -> u64 {
        std::mem::take(&mut self.picture_read)
    }

    /// The message `frame` completes on its channel, if it completes one.
    fn frame(&mut self, frame: Frame) -> Result<Option<Event>> {
        if matches!(frame.channel, DISPLAY | VIDEO) {
            self.picture_read += frame.payload.len() as u64;
        }
        Ok(match frame.channel {
            CONTROL => self
                .control
                .push(frame)?
                .map(|p| ControlMessage::decode(&p).map(Event::Message))
                .transpose()?,
            TERMINAL => self
                .terminal
                .push(frame)?
                .map(|p| TerminalMessage::decode(&p).map(Event::Terminal))
                .transpose()?,
            INPUT => self
                .input
                .push(frame)?
                .map(|p| InputMessage::decode(&p).map(Event::Input))
                .transpose()?,
            CURSOR => self
                .cursor
                .push(frame)?
                .map(|p| CursorMessage::decode(&p).map(Event::Cursor))
                .transpose()?,
            CLIPBOARD => self
                .clipboard
                .push(frame)?
                .map(|p| ClipboardMessage::decode(&p).map(Event::Clipboard))
                .transpose()?,
            DISPLAY => self
                .display
                .push(frame)?
                .map(|p| DisplayMessage::decode(&p).map(|m| Event::Display(m, p.len())))
                .transpose()?,
            VIDEO => self
                .video
                .push(frame)?
                .map(|p| VideoMessage::decode(&p).map(|m| Event::Video(m, p.len())))
                .transpose()?,
            AUDIO => match self.audio.push(frame)? {
                Some(p) => match AudioMessage::decode(&p) {
                    Ok(message) => Some(Event::Audio {
                        message,
                        datagram: false,
                        bytes: p.len(),
                    }),
                    Err(salsa_proto::DecodeError::UnknownMessageType) => None,
                    Err(e) => return Err(e.into()),
                },
                None => None,
            },
            other => bail!("the server sent a frame on channel {other}"),
        })
    }

    /// Whether `event` is a frame stream's droppable access unit that doesn't come right after
    /// the frame it follows (README §3a): late, or early. Such a one is dropped, and counted.
    fn out_of_place(&mut self, event: &Event) -> bool {
        match event {
            Event::Video(VideoMessage::VideoFrame(f), _) => {
                if f.after.is_some() && f.after != self.last_video {
                    self.late_frames += 1;
                    return true;
                }
                self.last_video = Some(f.frame);
                false
            }
            Event::Video(..) => {
                self.last_video = None;
                false
            }
            _ => false,
        }
    }

    /// The frame streams' access units dropped as late or early so far (README §3a).
    pub fn late_frames(&self) -> u64 {
        self.late_frames
    }

    /// Takes what a reader task read next, and queues the events it completes (README §3a).
    async fn recv_webtransport(&mut self) -> Result<()> {
        let Link::Wt(link) = &mut self.link else {
            unreachable!("called for a WebTransport connection");
        };
        let Some(wire) = link.wire.recv().await else {
            self.pending
                .push_back(Event::Closed(None, "the session's readers ended".into()));
            return Ok(());
        };
        let mut frames = Vec::new();
        let bulk = match wire {
            Wire::Main(bytes) => {
                link.main_decoder.push(&bytes);
                while let Some(frame) = link.main_decoder.next_frame()? {
                    if frame.channel >= salsa_proto::channel::FIRST_DYNAMIC {
                        bail!("a frame of channel {} on the main stream", frame.channel);
                    }
                    frames.push(frame);
                }
                false
            }
            Wire::Bulk(index, bytes) => {
                let taken = link
                    .bulk
                    .values()
                    .filter_map(|b| b.channel)
                    .collect::<Vec<_>>();
                let stream = link.bulk.entry(index).or_default();
                stream.decoder.push(&bytes);
                while let Some(frame) = stream.decoder.next_frame()? {
                    match stream.channel {
                        // The edge's `Challenge` ahead of `Hello` (`?challenge=early`): one
                        // whole frame of channel 0 on a stream of its own, the first of them.
                        None if frame.channel == salsa_proto::channel::CONTROL
                            && frame.flags & FLAG_MORE == 0
                            && !link.early_challenge =>
                        {
                            link.early_challenge = true;
                            stream.channel = Some(frame.channel);
                        }
                        None if frame.channel < salsa_proto::channel::FIRST_DYNAMIC => {
                            bail!(
                                "a frame of channel {} on a unidirectional stream",
                                frame.channel
                            )
                        }
                        // Channel 17's frame streams are the one exception.
                        None if taken.contains(&frame.channel) && frame.channel != VIDEO => {
                            bail!(
                                "a second unidirectional stream for channel {}",
                                frame.channel
                            )
                        }
                        None => stream.channel = Some(frame.channel),
                        Some(channel) if channel != frame.channel => {
                            bail!(
                                "frames of channels {channel} and {} on one stream",
                                frame.channel
                            )
                        }
                        Some(_) => {}
                    }
                    if frame.channel != VIDEO {
                        frames.push(frame);
                        continue;
                    }
                    // A channel-17 stream's message goes on whole, so that two of the
                    // channel's streams never interleave in its reassembly.
                    let last = frame.flags & FLAG_MORE == 0;
                    stream.held_bytes += frame.payload.len();
                    if stream.held_bytes > VIDEO_MESSAGE_LIMIT {
                        bail!("a channel-17 message over its limit");
                    }
                    stream.held.push(frame);
                    if last {
                        frames.append(&mut stream.held);
                        stream.held_bytes = 0;
                    }
                }
                // The early `Challenge` is the main stream's first message, by its own stream.
                stream.channel != Some(salsa_proto::channel::CONTROL)
            }
            Wire::BulkEnd(index, clean) => {
                let stream = link.bulk.entry(index).or_default();
                if clean && (!stream.decoder.is_empty() || !stream.held.is_empty()) {
                    bail!("a unidirectional stream ended inside a frame");
                }
                stream.finished = clean;
                stream.reset = !clean;
                return Ok(());
            }
            Wire::Datagram(bytes) => {
                // One whole frame holding channel 7's OpusFrame (or, AAC
                // passthrough, AacFrame) alone.
                let frame = decode_datagram(&bytes).context("bad datagram")?;
                if frame.channel != AUDIO {
                    bail!("bad datagram: channel {}", frame.channel);
                }
                let message = AudioMessage::decode(&frame.payload).context("bad datagram")?;
                link.audio_datagrams += 1;
                let dropped = link.drop_audio_every > 0
                    && link.audio_datagrams.is_multiple_of(link.drop_audio_every);
                // A datagram for a channel that isn't open is dropped: it keeps no order with
                // the main stream.
                if link.attached && !dropped {
                    self.pending.push_back(Event::Audio {
                        message,
                        datagram: true,
                        bytes: bytes.len(),
                    });
                }
                return Ok(());
            }
            Wire::Closed(code, reason) => {
                if !link.main_decoder.is_empty() {
                    bail!("the main stream ended inside a frame");
                }
                self.pending.push_back(Event::Closed(code, reason));
                return Ok(());
            }
        };
        for frame in frames {
            let Some(event) = self.frame(frame)? else {
                continue;
            };
            let Link::Wt(link) = &mut self.link else {
                unreachable!("called for a WebTransport connection");
            };
            if bulk {
                // Order between streams doesn't hold: a bulk frame may come before the
                // attachment's answer, and after its Closed.
                if link.attached {
                    self.pending.push_back(event);
                } else if !link.over {
                    link.held.push(event);
                }
                continue;
            }
            let (attaches, ends) = match &event {
                Event::Message(
                    ControlMessage::Opened { .. }
                    | ControlMessage::Joined { .. }
                    | ControlMessage::Resumed { .. },
                ) => (true, false),
                Event::Message(ControlMessage::Closed(_)) => (false, true),
                _ => (false, false),
            };
            self.pending.push_back(event);
            if attaches {
                link.attached = true;
                link.over = false;
                self.pending.extend(link.held.drain(..));
            }
            if ends {
                link.attached = false;
                link.over = true;
                link.held.clear();
            }
        }
        Ok(())
    }

    /// Sends `Hello{versions, client_mode: desktop, ticket}`.
    pub async fn hello(&mut self, versions: &[u64], ticket: Option<&str>) -> Result<()> {
        self.hello_as(versions, ticket, ClientMode::Desktop).await
    }

    /// Sends `Hello{versions, client_mode, ticket}`, with [`set_video_received`]'s.
    pub async fn hello_as(
        &mut self,
        versions: &[u64],
        ticket: Option<&str>,
        client_mode: ClientMode,
    ) -> Result<()> {
        self.send(&ControlMessage::Hello(Hello {
            versions: versions.to_vec(),
            client_mode,
            user_agent: Some(concat!("salsa-dev/", env!("CARGO_PKG_VERSION")).into()),
            ticket: ticket.map(str::to_owned),
            video_received: VIDEO_RECEIVED.load(std::sync::atomic::Ordering::Relaxed),
            // `SALSA_DEV_EXACT` set: the tool takes `Exact` parts (`probe desktop` counts them,
            // and keeps them in the directory it names).
            exact: std::env::var_os("SALSA_DEV_EXACT").is_some(),
            screen: false,
            // (It decodes a part's PNG alone.)
            exact_zstd: false,
            packed_many: PACKED_MANY.load(std::sync::atomic::Ordering::Relaxed),
        }))
        .await
    }

    /// Sends `Hello` with `ticket`, answers `Challenge` with a `Proof` by `key` over the PoP input
    /// for `edge`, and waits for `Welcome`. An `Error{code}` before it is a
    /// [`Refused`](crate::ticket::Refused).
    pub async fn handshake_with_ticket(
        &mut self,
        versions: &[u64],
        ticket: &str,
        edge: &str,
        key: &PopKey,
    ) -> Result<Welcome> {
        self.handshake_as(versions, ticket, edge, key, ClientMode::Desktop)
            .await
    }

    /// [`Client::handshake_with_ticket`], with `client_mode` in its `Hello`.
    pub async fn handshake_as(
        &mut self,
        versions: &[u64],
        ticket: &str,
        edge: &str,
        key: &PopKey,
        client_mode: ClientMode,
    ) -> Result<Welcome> {
        self.hello_as(versions, Some(ticket), client_mode).await?;
        loop {
            match self.recv().await? {
                Event::Message(ControlMessage::Challenge(challenge)) => {
                    let transport = self.transport().as_str();
                    let input = ticket::pop_input(&challenge.nonce, ticket, edge, transport);
                    let signature = key.sign(input.as_bytes());
                    self.send(&ControlMessage::Proof(Proof { signature }))
                        .await?;
                }
                Event::Message(ControlMessage::Welcome(welcome)) => return Ok(welcome),
                Event::Message(ControlMessage::Error { code, .. }) => {
                    return Err(Refused(code).into());
                }
                other => bail!("expected Challenge or Welcome, got {other:?}"),
            }
        }
    }

    /// Starts the closing handshake with code 1000: a WebSocket's, or the session's close.
    pub async fn close(self) -> Result<()> {
        match self.link {
            Link::Ws(mut ws) => WebSocketStream::close(&mut ws, None).await?,
            Link::Wt(link) => link.close(1000, "").await,
        }
        Ok(())
    }

    /// Closes with `code` and `reason`: a WebSocket's close frame, or the session's close.
    pub async fn close_with(self, code: u16, reason: &str) -> Result<()> {
        match self.link {
            Link::Ws(mut ws) => {
                let frame = tokio_tungstenite::tungstenite::protocol::CloseFrame {
                    code: code.into(),
                    reason: reason.into(),
                };
                WebSocketStream::close(&mut ws, Some(frame)).await?;
            }
            Link::Wt(link) => link.close(u32::from(code), reason).await,
        }
        Ok(())
    }

    /// Drops the connection with no close: the TCP connection, with no WebSocket close and no
    /// TLS close_notify; or the QUIC connection, with no session close.
    pub fn drop_connection(self) {
        if let Link::Wt(link) = &self.link {
            // The connection's own close, which carries no session close.
            let conn: &quinn::Connection = &link.session;
            conn.close(0u32.into(), b"");
        }
        drop(self);
    }
}

/// How many chunks the reader tasks may have read ahead of [`Client::recv`]: a client that
/// stops receiving stops reading, as over TCP.
const WIRE_QUEUE: usize = 64;

impl WebTransportLink {
    /// The SHA-256 of the certificate the server presented, in lowercase hex.
    pub fn certificate_sha256(&self) -> Option<&str> {
        self.certificate_sha256.as_deref()
    }

    /// The session, for what the client itself never does: another stream, a datagram.
    pub fn session(&self) -> &wt::Session {
        &self.session
    }

    /// Discards every `n`-th channel-7 datagram received, before anything else, as a lossy link
    /// would; 0 discards none.
    pub fn drop_audio_every(&mut self, n: u64) {
        self.drop_audio_every = n;
    }

    /// Finishes the main stream's send side.
    pub fn finish_main(&mut self) {
        if let Some(mut main) = self.main.take() {
            let _ = main.finish();
        }
    }

    /// Whether the server's unidirectional streams are read (they are, until told otherwise).
    /// Unread, they back up to the server.
    pub fn read_bulk(&mut self, read: bool) {
        let _ = self.reading_bulk.send(read);
    }

    /// The server's unidirectional streams so far: each one's channel, and whether it was
    /// finished.
    pub fn bulk(&self) -> Vec<(Option<u64>, bool)> {
        self.bulk
            .values()
            .map(|b| (b.channel, b.finished))
            .collect()
    }

    /// How many of the server's unidirectional streams it reset (README §3a's frame streams).
    pub fn reset(&self) -> usize {
        self.bulk.values().filter(|b| b.reset).count()
    }

    /// Closes the session with `code` and `reason`, and waits for the close to be delivered.
    pub async fn close(self, code: u32, reason: &str) {
        self.session.close(code, reason.as_bytes());
        let _ =
            tokio::time::timeout(std::time::Duration::from_secs(2), self.session.closed()).await;
    }
}

/// `https://HOST:PORT/PATH?QUERY` for a `wss://` or `https://` URL: its path and query, or
/// `/swp` when it has no path.
fn webtransport_url(url: &str) -> Result<url::Url> {
    let mut parsed = url::Url::parse(url).with_context(|| format!("parsing {url}"))?;
    match parsed.scheme() {
        "https" => {}
        "wss" => parsed
            .set_scheme("https")
            .map_err(|()| anyhow::anyhow!("{url} can't be an https:// URL"))?,
        _ => bail!("{url} isn't a wss:// or https:// URL"),
    }
    if parsed.path().is_empty() || parsed.path() == "/" {
        parsed.set_path("/swp");
    }
    Ok(parsed)
}

fn unhex32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// Reads the main stream to its end, then waits for the session's: so everything the server
/// wrote before a close is handed over before the close.
async fn read_main(
    session: wt::Session,
    recv: Option<wt::RecvStream>,
    wire: tokio::sync::mpsc::Sender<Wire>,
) {
    if let Some(mut recv) = recv {
        while let Ok(Some(chunk)) = recv.read_chunk(64 * 1024, true).await {
            if wire.send(Wire::Main(chunk.bytes.to_vec())).await.is_err() {
                return;
            }
        }
    }
    let closed = match session.closed().await {
        wt::SessionError::WebTransportError(wt::WebTransportError::Closed(code, reason)) => {
            Wire::Closed(u16::try_from(code).ok(), reason)
        }
        other => Wire::Closed(None, other.to_string()),
    };
    let _ = wire.send(closed).await;
}

/// Reads the session's datagrams for its life.
async fn read_datagrams(session: wt::Session, wire: tokio::sync::mpsc::Sender<Wire>) {
    while let Ok(datagram) = session.read_datagram().await {
        if wire.send(Wire::Datagram(datagram.to_vec())).await.is_err() {
            return;
        }
    }
}

/// Accepts the server's unidirectional streams, and reads each in a task of its own while
/// `reading` says so.
async fn accept_bulk(
    session: wt::Session,
    wire: tokio::sync::mpsc::Sender<Wire>,
    reading: tokio::sync::watch::Receiver<bool>,
) {
    let mut index = 0;
    while let Ok(mut recv) = session.accept_uni().await {
        let (wire, mut reading) = (wire.clone(), reading.clone());
        tokio::spawn(async move {
            let clean = loop {
                if reading.wait_for(|read| *read).await.is_err() {
                    break false;
                }
                match recv.read_chunk(64 * 1024, true).await {
                    Ok(Some(chunk)) => {
                        if wire
                            .send(Wire::Bulk(index, chunk.bytes.to_vec()))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                    Ok(None) => break true,
                    Err(_) => break false,
                }
            };
            let _ = wire.send(Wire::BulkEnd(index, clean)).await;
        });
        index += 1;
    }
}

/// Accepts the certificates whose SHA-256 is pinned, or any when nothing is pinned, and
/// remembers what the server presented. The handshake's signatures are still checked.
#[derive(Debug)]
struct PinnedServerCert {
    provider: Arc<CryptoProvider>,
    pins: Vec<[u8; 32]>,
    /// The presented certificate's SHA-256 in hex, and whether it was accepted.
    presented: Mutex<Option<(String, bool)>>,
}

impl PinnedServerCert {
    fn new(provider: Arc<CryptoProvider>, pins: Vec<[u8; 32]>) -> Self {
        Self {
            provider,
            pins,
            presented: Mutex::new(None),
        }
    }
}

impl ServerCertVerifier for PinnedServerCert {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        use sha2::Digest;
        let sha256: [u8; 32] = sha2::Sha256::digest(end_entity.as_ref()).into();
        let accepted = self.pins.is_empty() || self.pins.contains(&sha256);
        *self.presented.lock().expect("not poisoned") = Some((salsa_ipc::hex(&sha256), accepted));
        if accepted {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// `GET path` over HTTPS from `base` (`https://HOST:PORT/…`), with `Connection: close`.
/// Returns the status and the body. For dev endpoints; handles neither chunking nor redirects.
pub async fn http_get(base: &str, path: &str, insecure: bool) -> Result<(u16, Vec<u8>)> {
    http_request(base, "GET", path, &[], None, insecure).await
}

/// `METHOD path` over HTTPS from `base`, as [`http_get`], with extra `headers` and an optional
/// body (sent with its `Content-Length`).
pub async fn http_request(
    base: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    insecure: bool,
) -> Result<(u16, Vec<u8>)> {
    use std::fmt::Write as _;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let uri: Uri = base.parse().with_context(|| format!("parsing {base}"))?;
    let (mut tls, authority) = tls_connect(&uri, insecure).await?;
    let mut request =
        format!("{method} {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n");
    for (name, value) in headers {
        let _ = write!(request, "{name}: {value}\r\n");
    }
    if let Some(body) = body {
        let _ = write!(request, "Content-Length: {}\r\n", body.len());
    }
    request.push_str("\r\n");
    let mut bytes = request.into_bytes();
    bytes.extend_from_slice(body.unwrap_or_default());
    tls.write_all(&bytes).await?;
    // What rustls still holds goes out now: a write the socket put off would wait for a next one.
    tls.flush().await?;
    let mut response = Vec::new();
    // The server may end the TLS stream without close_notify; what arrived is enough.
    let _ = tls.read_to_end(&mut response).await;
    let head_end = response
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .context("no HTTP header")?;
    let head = String::from_utf8_lossy(&response[..head_end]);
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .context("no HTTP status")?;
    Ok((status, response[head_end + 4..].to_vec()))
}

/// A streamed `GET`'s answer ([`http_get_timed`]).
pub struct Timed {
    pub status: u16,
    /// The body, de-chunked.
    pub body: Vec<u8>,
    /// From the request sent to the body's first byte.
    pub first_byte: std::time::Duration,
    /// From the request sent to the response's end.
    pub total: std::time::Duration,
}

/// `GET path` over HTTPS from `base`, as [`http_get`], timing the body's first byte and its end,
/// and undoing `Transfer-Encoding: chunked`. A body that breaks off is an error.
pub async fn http_get_timed(base: &str, path: &str, insecure: bool) -> Result<Timed> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let uri: Uri = base.parse().with_context(|| format!("parsing {base}"))?;
    let (mut tls, authority) = tls_connect(&uri, insecure).await?;
    let request = format!("GET {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n");
    let sent = std::time::Instant::now();
    tls.write_all(request.as_bytes()).await?;
    tls.flush().await?;
    let mut response = Vec::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut head_end = None;
    let mut first_byte = None;
    loop {
        let n = match tls.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => n,
            // The server may end the TLS stream without close_notify; what arrived is enough.
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        };
        response.extend_from_slice(&buf[..n]);
        if head_end.is_none() {
            head_end = response
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .map(|p| p + 4);
        }
        if first_byte.is_none() && head_end.is_some_and(|h| response.len() > h) {
            first_byte = Some(sent.elapsed());
        }
    }
    let total = sent.elapsed();
    let head_end = head_end.context("no HTTP header")?;
    let head = String::from_utf8_lossy(&response[..head_end]).to_ascii_lowercase();
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .context("no HTTP status")?;
    let raw = &response[head_end..];
    let body = if head.contains("transfer-encoding: chunked") {
        dechunk(raw)?
    } else {
        raw.to_vec()
    };
    Ok(Timed {
        status,
        body,
        first_byte: first_byte.unwrap_or(total),
        total,
    })
}

/// A chunked body's data: an error unless its last chunk came.
fn dechunk(mut raw: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(raw.len());
    loop {
        let line = raw
            .windows(2)
            .position(|w| w == b"\r\n")
            .context("the chunked body broke off")?;
        let size = std::str::from_utf8(&raw[..line])?
            .split(';')
            .next()
            .unwrap_or_default();
        let size = usize::from_str_radix(size.trim(), 16).context("a chunk size")?;
        raw = &raw[line + 2..];
        if size == 0 {
            return Ok(out);
        }
        if raw.len() < size + 2 {
            bail!("the chunked body broke off");
        }
        out.extend_from_slice(&raw[..size]);
        raw = &raw[size + 2..];
    }
}

/// `GET path` from `base` (as [`http_get`]) and the body parsed as JSON; an error unless the status
/// is 200.
pub async fn get_json(base: &str, path: &str, insecure: bool) -> Result<serde_json::Value> {
    let (status, body) = http_get(base, path, insecure).await?;
    if status != 200 {
        bail!("{path}: HTTP {status}: {}", String::from_utf8_lossy(&body));
    }
    Ok(serde_json::from_slice(&body)?)
}

/// Opens a TCP connection to `uri`'s host and port (443 by default), or to [`set_resolve`]'s
/// address for them, and completes a TLS handshake for the host. Returns the stream and the `HOST:PORT` it reached.
async fn tls_connect(uri: &Uri, insecure: bool) -> Result<(TlsStream<TcpStream>, String)> {
    let host = uri.host().context("the URL has no host")?;
    let port = uri.port_u16().unwrap_or(443);
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    let tcp = match (connect_addr(&host, port), RCVBUF.get()) {
        (addr, Some(&bytes)) => {
            let addr = match addr {
                Some(addr) => addr,
                None => tokio::net::lookup_host((host.as_str(), port))
                    .await?
                    .next()
                    .with_context(|| format!("{host} has no address"))?,
            };
            let socket = if addr.is_ipv4() {
                tokio::net::TcpSocket::new_v4()?
            } else {
                tokio::net::TcpSocket::new_v6()?
            };
            socket.set_recv_buffer_size(bytes)?;
            socket.connect(addr).await
        }
        (Some(addr), None) => TcpStream::connect(addr).await,
        (None, None) => TcpStream::connect((host.as_str(), port)).await,
    }
    .with_context(|| format!("connecting to {host}:{port}"))?;
    tcp.set_nodelay(true)?;
    let authority = format!("{host}:{port}");
    let tls = TlsConnector::from(Arc::new(tls_config(insecure)?))
        .connect(ServerName::try_from(host)?, tcp)
        .await
        .context("TLS handshake")?;
    Ok((tls, authority))
}

/// The client's TLS settings: with `insecure`, any server certificate (the handshake's signatures
/// are still checked); without, the web PKI's roots.
pub fn tls_config(insecure: bool) -> Result<ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?;
    let mut config = if insecure {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinnedServerCert::new(provider, Vec::new())))
            .with_no_client_auth()
    } else {
        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        builder.with_root_certificates(roots).with_no_client_auth()
    };
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(config)
}

#[cfg(test)]
mod resolve_tests {
    use super::*;

    /// `resolve_now` aims one host and port at an address, then at another, then nowhere, and
    /// `set_resolve` refuses to set it a second time (the process's one `--resolve`).
    #[test]
    fn resolve_now_aims_each_connection_and_set_resolve_stays_once() {
        let a: std::net::IpAddr = "10.0.0.1".parse().unwrap();
        let b: std::net::IpAddr = "10.0.0.2".parse().unwrap();
        resolve_now("wss://salsa.example.test:8443/swp", Some(a)).unwrap();
        assert_eq!(
            connect_addr("Salsa.example.test", 8443),
            Some(std::net::SocketAddr::new(a, 8443))
        );
        assert_eq!(connect_addr("salsa.example.test", 443), None);
        resolve_now("https://salsa.example.test:8443", Some(b)).unwrap();
        assert_eq!(
            connect_addr("salsa.example.test", 8443),
            Some(std::net::SocketAddr::new(b, 8443))
        );
        resolve_now("https://salsa.example.test:8443", None).unwrap();
        assert_eq!(connect_addr("salsa.example.test", 8443), None);
        set_resolve("salsa.example.test:8443:10.0.0.3").unwrap();
        assert!(set_resolve("salsa.example.test:8443:10.0.0.4").is_err());
    }
}
