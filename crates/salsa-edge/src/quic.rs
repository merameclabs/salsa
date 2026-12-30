//! The edge's QUIC front door: WebTransport sessions at `/swp`, over HTTP/3, on the UDP
//! socket of the listener's port number.
//!
//! - **It serves one thing:** an extended CONNECT with `:protocol webtransport` to `/swp`. No
//!   page, no API and no other path. A request that passes [`check`] is answered 200 and runs SWP
//!   ([`crate::swp::run_webtransport`]); it reads no cookie, as `/swp` over TCP reads none.
//! - **Its certificate is its own** ([`Certificates`]): self-signed, ECDSA P-256, made in memory,
//!   valid 13 days and an hour, replaced once it is 7 days old. Browsers pin it by its SHA-256,
//!   which `POST /api/ticket` offers. QUIC never serves `[tls]`'s certificate or `<state>/tls/`'s,
//!   and the key is never written or logged.
//! - **What a client can make the edge hold** is bounded by [`transport`]'s windows: the edge
//!   reads a session's main stream and nothing else.
//! - **Its stateless-reset and token keys are the node's** ([`QuicKeys`]), derived from a secret
//!   in `<state>/tls/`: an edge started in a dead one's place resets the dead one's connections
//!   at their clients' next packet, so a page resumes at once rather than at the idle timeout.

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result};
use axum::http::header::{HOST, ORIGIN};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use salsa_control::oidc::Clock;
use salsa_control::store::rfc3339;
use sha2::{Digest, Sha256};
use tokio::time::Instant;
use web_transport_quinn::proto::ConnectRequest;
use web_transport_quinn::quinn;
use web_transport_quinn::quinn::crypto::{HandshakeTokenKey, HmacKey};
use zeroize::Zeroizing;

use crate::AppState;
use crate::pre_auth::{self, QuicAdmit, Slot};
use crate::tls::{CERT_BACKDATE_S, set_validity};

/// Whether the edge serves WebTransport (`salsa serve --webtransport`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WebTransport {
    /// No UDP socket, and no hash in a ticket response.
    #[default]
    Off,
    /// QUIC on the UDP socket.
    On,
    /// `--dev` only: the socket is bound and a hash offered, and the edge never reads it.
    Blackhole,
}

/// The one name in the certificate. Browsers check its hash and nothing else.
pub const CERT_NAME: &str = "webtransport.salsa.invalid";
/// `notAfter` is this long after it is made: with the hour before, under the 14 days browsers
/// allow a certificate pinned by its hash.
const CERT_LIFETIME_S: i64 = 13 * 86_400;
/// A certificate this old is replaced.
const CERT_ROTATE_S: i64 = 7 * 86_400;
/// How often the edge looks at the certificate's age.
const CERT_LOOK_EVERY: Duration = Duration::from_secs(600);
/// How long a refused client may take to close its connection, before the edge does.
const REFUSAL_LINGER: Duration = Duration::from_millis(500);

/// The congestion window a connection starts with, in bytes: what the edge may send in a
/// session's first round trip, paced. quinn's own start is 12,000 (ten packets), which a
/// desktop's first picture doesn't fit in: an opener on a 120 ms link then waited one more round
/// trip for a video stream's first access unit (about 29 kB), and two or three for a relayed RDP
/// desktop (about 120 kB). Measured through a shaped link at 12, 24, 32, 40 and 64 thousand:
/// from 24 up, a first picture over 120 ms came 100 ms sooner (video) and 100 to 200 ms sooner
/// (RDP), and nothing changed where the round trip is short. It has a price where the link is
/// slow and its queue short (1 Mbit/s, 250 ms, a queue of 100 ms): the larger start overruns the
/// queue once, and a video desktop's first picture came about 85 ms later there, at every value
/// above quinn's. At 64 thousand a 5 Mbit/s lossy link's RDP desktop was later too.
pub(crate) const INITIAL_WINDOW: u64 = 32_000;

/// The round trip a connection is taken to have until it has measured one. The handshake's
/// retransmission timer is three times it, and nothing but that timer sends the edge's first
/// flight (its ServerHello and certificate) again when the link loses it: a browser that sends
/// its Initial again gets an acknowledgement, not the flight. quinn's own 333 ms made that a
/// second: through a link of 40 ms that loses 2 % of its packets each way, 2 of 150 WebTransport
/// handshakes stood 1.2 s where the others took 0.08 to 0.2, and WSS had long won their races.
/// At 100 ms (Chromium's own start) the flight goes again after 300 ms. On a path slower than
/// that, one flight is sent twice.
pub(crate) const INITIAL_RTT: Duration = Duration::from_millis(100);

/// The QUIC transport's settings. What isn't set here is quinn's default.
const MAX_IDLE: Duration = Duration::from_secs(10);
const SEND_WINDOW: u64 = 262_144;
const RECEIVE_WINDOW: u32 = 4_194_304;
const DATAGRAM_BUFFER: usize = 65_536;

/// Each connection's send window follows its rate, every
/// [`SEND_WINDOW_EVERY`], within these bounds. It starts at [`SEND_WINDOW`].
pub(crate) const SEND_WINDOW_MIN: u64 = 65_536;
pub(crate) const SEND_WINDOW_MAX: u64 = 16_777_216;
const SEND_WINDOW_EVERY: Duration = Duration::from_millis(250);
/// How often a connection that carries nothing but its heartbeat is looked at
/// ([`size_send_window`]): its window has nothing to follow, and its round trip, which an open
/// reads ([`QuicPath::trip`]), moves slowly.
const SEND_WINDOW_IDLE_EVERY: Duration = Duration::from_secs(2);
/// What a connection sends in [`SEND_WINDOW_EVERY`] while it is idle, at most: a heartbeat's
/// packets are a few hundred bytes a second.
const IDLE_BYTES: u64 = 2_048;

/// The send window for a congestion window `cwnd` (bytes) and a smoothed RTT `srtt`: rate x
/// (SRTT + 10 ms) with rate = cwnd / SRTT, that is cwnd x (SRTT + 10 ms) / SRTT (`transport.md`
/// §2), clamped to [`SEND_WINDOW_MIN`]..=[`SEND_WINDOW_MAX`]. The window counts in-flight and
/// unsent bytes, so the 10 ms is what may wait unsent at the link's rate.
pub(crate) fn send_window(cwnd: u64, srtt: Duration) -> u64 {
    let srtt_us = srtt.as_micros().max(1);
    let window = u128::from(cwnd) * (srtt_us + 10_000) / srtt_us;
    u64::try_from(window)
        .unwrap_or(u64::MAX)
        .clamp(SEND_WINDOW_MIN, SEND_WINDOW_MAX)
}

/// What the edge reads of a WebTransport connection's QUIC path, every [`SEND_WINDOW_EVERY`]
/// ([`size_send_window`]): its send window, for the dev stats, and quinn's smoothed
/// RTT, congestion window and count of congestion events, which the V rate control reads beside
/// the page's arrival times
/// ([`crate::hub::rate::QuicPath`]). Zero before the first reading.
#[derive(Debug)]
pub(crate) struct QuicPath {
    pub(crate) send_window: AtomicU64,
    pub(crate) srtt_us: AtomicU64,
    /// quinn's least round trip of the path.
    min_rtt_us: AtomicU64,
    pub(crate) cwnd: AtomicU64,
    pub(crate) congestion_events: AtomicU64,
    /// When a reading last found more of them.
    congested_at: Mutex<Option<Instant>>,
    /// The connection was handed something to send beside its main stream ([`Self::sending`]).
    sending: tokio::sync::Notify,
}

impl QuicPath {
    /// The connection is handed a bulk stream's or a frame stream's bytes: its send window is
    /// sized again from now, if it had been left alone ([`size_send_window`]).
    pub(crate) fn sending(&self) {
        self.sending.notify_one();
    }

    /// Whether the path holds what the connection sends at `now`: its smoothed RTT is over its
    /// least by `queue` or more, or it had a congestion event within
    /// [`crate::hub::rate::PATH_EVENT`]. `None` before it was first read.
    pub(crate) fn holds(&self, queue: Duration, now: Instant) -> Option<bool> {
        let least = Duration::from_micros(self.min_rtt_us.load(Ordering::Relaxed));
        let grown = self.trip()?.saturating_sub(least) >= queue;
        let congested = *self.congested_at.lock().unwrap_or_else(|e| e.into_inner());
        Some(grown || congested.is_some_and(|at| now < at + crate::hub::rate::PATH_EVENT))
    }

    /// Notes what quinn says of the path at `now`.
    pub(crate) fn read(&self, path: &quinn::PathStats, now: Instant) {
        self.srtt_us
            .store(path.rtt.as_micros() as u64, Ordering::Relaxed);
        self.min_rtt_us
            .store(path.min_rtt.as_micros() as u64, Ordering::Relaxed);
        self.cwnd.store(path.cwnd, Ordering::Relaxed);
        if self
            .congestion_events
            .swap(path.congestion_events, Ordering::Relaxed)
            < path.congestion_events
        {
            *self.congested_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
        }
    }

    /// The path's round trip as quinn last smoothed it; none before it was first read.
    pub(crate) fn trip(&self) -> Option<Duration> {
        let srtt_us = self.srtt_us.load(Ordering::Relaxed);
        (srtt_us > 0).then(|| Duration::from_micros(srtt_us))
    }
}

impl Default for QuicPath {
    fn default() -> Self {
        Self {
            send_window: AtomicU64::new(SEND_WINDOW),
            srtt_us: AtomicU64::new(0),
            min_rtt_us: AtomicU64::new(0),
            cwnd: AtomicU64::new(0),
            congestion_events: AtomicU64::new(0),
            congested_at: Mutex::new(None),
            sending: tokio::sync::Notify::new(),
        }
    }
}

/// Sizes `conn`'s send window to its rate every [`SEND_WINDOW_EVERY`] ([`send_window`]), and
/// keeps it and the path's RTT and congestion in `path`. Never returns: it idles once the
/// connection has closed.
///
/// A connection that sent no more than its heartbeat in two looks running is left alone: its
/// window has no rate to follow, and four wake-ups a second for each idle session were a tenth
/// of what an idle server did. It is looked at again when it is handed bytes to send
/// ([`QuicPath::sending`]), and every [`SEND_WINDOW_IDLE_EVERY`] for its round trip.
async fn size_send_window(conn: quinn::Connection, path: Arc<QuicPath>) {
    let mut every = tokio::time::interval(SEND_WINDOW_EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut pace = Pace::default();
    loop {
        tokio::select! {
            _ = conn.closed() => break,
            _ = every.tick() => {}
        }
        let stats = conn.stats();
        path.read(&stats.path, Instant::now());
        let window = send_window(stats.path.cwnd, stats.path.rtt);
        // Setting it wakes the connection's driver: only when it changes, so an idle connection
        // stays idle. It starts at the connection's own [`SEND_WINDOW`].
        if window != path.send_window.load(Ordering::Relaxed) {
            conn.set_send_window(window);
            path.send_window.store(window, Ordering::Relaxed);
        }
        if pace.idle(stats.udp_tx.bytes) {
            tokio::select! {
                _ = conn.closed() => break,
                () = path.sending.notified() => {}
                () = tokio::time::sleep(SEND_WINDOW_IDLE_EVERY) => {}
            }
            // The next look is a period from now, as the looks of a busy connection are apart:
            // a connection handed bytes at every wake is still looked at four times a second.
            every.reset();
        }
    }
    std::future::pending::<()>().await;
}

/// Whether a connection is idle, from what QUIC had sent at each look ([`size_send_window`]).
#[derive(Debug, Default)]
pub(crate) struct Pace {
    /// The bytes QUIC had sent at the last look.
    sent: u64,
    /// The last look found it had sent no more than a heartbeat's since the one before.
    quiet: bool,
}

impl Pace {
    /// A look, at which QUIC has sent `sent` bytes in all: whether the connection is idle, that
    /// is whether this look and the one before each found at most [`IDLE_BYTES`] more. One
    /// quiet look alone isn't idleness: a connection between two bursts has one.
    pub(crate) fn idle(&mut self, sent: u64) -> bool {
        let quiet = sent.saturating_sub(self.sent) <= IDLE_BYTES;
        let idle = quiet && self.quiet;
        self.sent = sent;
        self.quiet = quiet;
        idle
    }
}

/// quinn's transport settings for every connection.
/// - Cubic, which quinn paces, from [`INITIAL_WINDOW`].
/// - A first round trip taken to be [`INITIAL_RTT`].
/// - SWP's heartbeat decides liveness: the idle timeout is the net under it, and no keep-alive.
/// - The send window bounds what queues behind a slow link before the hub hears of it.
/// - The receive window is the most a client can make the edge buffer for one connection: the
///   streams it never reads included.
/// - Datagrams: the client's pointer motion, and the server's audio. Their
///   buffers are 64 KiB each way; the receive buffer drops the oldest beyond that.
fn transport() -> Arc<quinn::TransportConfig> {
    let mut transport = quinn::TransportConfig::default();
    let mut cubic = quinn::congestion::CubicConfig::default();
    cubic.initial_window(INITIAL_WINDOW);
    transport
        .congestion_controller_factory(Arc::new(cubic))
        .initial_rtt(INITIAL_RTT)
        .max_idle_timeout(Some(
            MAX_IDLE
                .try_into()
                .expect("ten seconds fit an idle timeout"),
        ))
        .keep_alive_interval(None)
        .send_window(SEND_WINDOW)
        .receive_window(RECEIVE_WINDOW.into())
        .datagram_receive_buffer_size(Some(DATAGRAM_BUFFER))
        .datagram_send_buffer_size(DATAGRAM_BUFFER);
    Arc::new(transport)
}

/// The node's QUIC secret, beneath the state directory: 32 random bytes, 0600, in `tls/` (0700),
/// which the edge's sandbox keeps it out of once it has read it.
pub(crate) const SECRET_FILE: &str = "tls/quic-secret";
const SECRET_LEN: usize = 32;

/// The QUIC keys every edge of a state directory shares, derived from its secret
/// ([`SECRET_FILE`]) with HKDF-SHA256:
/// - **the stateless-reset key**, whose HMAC of a connection ID is the token a client is given
///   with it. An edge started in a dead one's place answers the dead one's connections' packets
///   with a stateless reset the client takes, so it closes at once and the page resumes on a new
///   one, rather than at the idle timeout;
/// - **the connection IDs' key**, which signs the IDs the edge gives its connections: an edge
///   that doesn't know an ID for one of its own drops the packet unanswered, so the edge after
///   must know the edge before's (quinn's `HashedConnectionIdGenerator`, a filter and not a
///   secret: the reset token is what a client checks);
/// - **the address-validation token key**, which seals Retry and `NEW_TOKEN` tokens: a client
///   validated by the edge before (pre-auth hardening's Retry) stays validated by the one after.
///
/// They are the node's own and not the instance's: another node never resets this one's
/// connections, and a node behind the same address as another (a UDP load balancer) can't end
/// that one's.
#[derive(Clone)]
pub(crate) struct QuicKeys {
    reset: Arc<dyn HmacKey>,
    cid: u64,
    token: Arc<dyn HandshakeTokenKey>,
}

impl QuicKeys {
    /// The keys of `state_dir`'s secret, made first if there is none. Call it before the sandbox.
    pub(crate) fn load_or_create(state_dir: &Path) -> Result<Self> {
        let path = state_dir.join(SECRET_FILE);
        let secret = match std::fs::read(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Self::create(&path)?;
                std::fs::read(&path)
            }
            read => read,
        }
        .map(Zeroizing::new)
        .with_context(|| format!("reading {}", path.display()))?;
        anyhow::ensure!(
            secret.len() == SECRET_LEN,
            "{} isn't a QUIC secret ({SECRET_LEN} bytes): delete it, and the edge makes another \
             (the QUIC clients connected then wait for their idle timeout, once)",
            path.display()
        );
        Ok(Self::derive(&secret))
    }

    /// Writes a new secret at `path`, whole or not at all. One another edge wrote there meanwhile
    /// stays.
    fn create(path: &Path) -> Result<()> {
        let dir = path.parent().expect("the secret's path has a parent");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .with_context(|| format!("creating {}", dir.display()))?;
        let mut secret = Zeroizing::new([0u8; SECRET_LEN]);
        getrandom::fill(secret.as_mut_slice()).map_err(|e| anyhow::anyhow!("getrandom: {e}"))?;
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .and_then(|mut file| {
                file.write_all(secret.as_slice())?;
                file.sync_all()
            })
            // A link fails where the name is taken, where a rename would replace what it names.
            .and_then(|()| match std::fs::hard_link(&tmp, path) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
                linked => linked,
            })
            .and_then(|()| std::fs::File::open(dir)?.sync_all());
        let _ = std::fs::remove_file(&tmp);
        written.with_context(|| format!("writing {}", path.display()))?;
        tracing::info!(path = %path.display(), "made the node's QUIC secret");
        Ok(())
    }

    /// The keys of `secret`: one HKDF extract, and an expand for each, by its own label.
    fn derive(secret: &[u8]) -> Self {
        use ring::{hkdf, hmac};
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, b"salsa quic").extract(secret);
        let reset: hmac::Key = prk
            .expand(&[b"stateless reset"], hmac::HMAC_SHA256)
            .expect("one hash's length is an expand's")
            .into();
        let mut cid = [0u8; 8];
        prk.expand(&[b"connection id"], Len(cid.len()))
            .and_then(|okm| okm.fill(&mut cid))
            .expect("8 bytes is an expand's length");
        let token: hkdf::Prk = prk
            .expand(&[b"address validation token"], hkdf::HKDF_SHA256)
            .expect("one hash's length is an expand's")
            .into();
        Self {
            reset: Arc::new(reset),
            cid: u64::from_le_bytes(cid),
            token: Arc::new(token),
        }
    }

    /// quinn's endpoint settings with these keys: the stateless-reset key, and connection IDs
    /// signed with the node's key.
    fn endpoint_config(&self) -> quinn::EndpointConfig {
        let mut config = quinn::EndpointConfig::new(self.reset.clone());
        let cid = self.cid;
        config.cid_generator(move || {
            Box::new(quinn_proto::HashedConnectionIdGenerator::from_key(cid))
        });
        config
    }
}

/// An HKDF expand's output length, in bytes.
struct Len(usize);

impl ring::hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

/// One certificate: when it was made, what browsers pin, and what quinn serves it with.
struct Current {
    made_at: i64,
    sha256: String,
    config: quinn::ServerConfig,
    /// The certificate itself, for the tests that read it.
    #[cfg(test)]
    der: Vec<u8>,
}

impl Current {
    /// A new key and a certificate for it, valid from an hour before `now` until 13 days after.
    /// The key goes into the rustls config and nowhere else.
    fn make(now: i64, keys: &QuicKeys) -> Result<Self> {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
        let mut params = rcgen::CertificateParams::new(vec![CERT_NAME.to_owned()])?;
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "Salsa WebTransport");
        let not_after = now + CERT_LIFETIME_S;
        set_validity(&mut params, now - CERT_BACKDATE_S, not_after);
        let cert = CertificateDer::from(params.self_signed(&key)?.der().to_vec());
        let sha256 = salsa_ipc::hex(&Sha256::digest(cert.as_ref()));
        #[cfg(test)]
        let der = cert.to_vec();
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)?;
        tls.alpn_protocols = vec![web_transport_quinn::ALPN.as_bytes().to_vec()];
        let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls)
            .context("the QUIC certificate's TLS settings")?;
        let mut config = quinn::ServerConfig::new(Arc::new(crypto), keys.token.clone());
        config.transport_config(transport());
        tracing::info!(%sha256, not_after = %rfc3339(not_after), "webtransport certificate");
        Ok(Self {
            made_at: now,
            sha256,
            config,
            #[cfg(test)]
            der,
        })
    }
}

/// The certificate QUIC serves now, and its rotation. It lives in memory only: a
/// restart makes a new one.
pub(crate) struct Certificates {
    /// The clock the edge's tickets use.
    clock: Arc<dyn Clock>,
    /// The node's keys, which every certificate's config and the endpoint serve with.
    keys: QuicKeys,
    current: Mutex<Current>,
    /// The endpoint that serves it, once there is one: none with `blackhole`.
    endpoint: OnceLock<quinn::Endpoint>,
}

impl Certificates {
    /// Makes the first certificate, to serve with the node's `keys`.
    pub(crate) fn new(clock: Arc<dyn Clock>, keys: QuicKeys) -> Result<Arc<Self>> {
        let current =
            Current::make(clock.now(), &keys).context("making the WebTransport certificate")?;
        Ok(Arc::new(Self {
            clock,
            keys,
            current: Mutex::new(current),
            endpoint: OnceLock::new(),
        }))
    }

    /// The SHA-256 of the certificate's DER, in lowercase hex: what a ticket response offers.
    pub(crate) fn sha256(&self) -> String {
        self.current.lock().expect("not poisoned").sha256.clone()
    }

    /// The certificate's DER.
    #[cfg(test)]
    pub(crate) fn der(&self) -> Vec<u8> {
        self.current.lock().expect("not poisoned").der.clone()
    }

    /// Replaces a certificate that is 7 days old: new connections get the new one from here on,
    /// and so do ticket responses. Connections made before keep running. Returns whether it did.
    pub(crate) fn rotate_if_due(&self) -> bool {
        let now = self.clock.now();
        let mut current = self.current.lock().expect("not poisoned");
        if now - current.made_at < CERT_ROTATE_S {
            return false;
        }
        match Current::make(now, &self.keys) {
            Ok(made) => {
                if let Some(endpoint) = self.endpoint.get() {
                    endpoint.set_server_config(Some(made.config.clone()));
                }
                *current = made;
                true
            }
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), "replacing the WebTransport certificate failed");
                false
            }
        }
    }

    /// A QUIC endpoint on `socket` that serves the certificate. Call it inside the runtime.
    fn endpoint(&self, socket: std::net::UdpSocket) -> Result<quinn::Endpoint> {
        let config = self.current.lock().expect("not poisoned").config.clone();
        let endpoint = quinn::Endpoint::new(
            self.keys.endpoint_config(),
            Some(config),
            socket,
            Arc::new(quinn::TokioRuntime),
        )
        .context("serving QUIC on the UDP socket")?;
        let _ = self.endpoint.set(endpoint.clone());
        Ok(endpoint)
    }
}

/// What the edge does with its UDP socket.
pub(crate) enum Front {
    /// Serves WebTransport sessions.
    Endpoint(quinn::Endpoint),
    /// `blackhole`: holds the socket, and never reads it.
    Blackhole(#[allow(dead_code)] std::net::UdpSocket),
}

impl Front {
    /// The edge's QUIC side on `socket`, in `mode`: an endpoint, or with `blackhole` the socket
    /// held and left alone. Call it inside the runtime.
    pub(crate) fn new(
        mode: WebTransport,
        certificates: Option<&Certificates>,
        socket: Option<std::net::UdpSocket>,
    ) -> Result<Option<Self>> {
        match (mode, certificates, socket) {
            (WebTransport::Off, ..) => Ok(None),
            (WebTransport::On, Some(certificates), Some(socket)) => {
                Ok(Some(Self::Endpoint(certificates.endpoint(socket)?)))
            }
            (WebTransport::Blackhole, Some(_), Some(socket)) => {
                tracing::warn!("webtransport blackhole: the UDP socket is bound and never read");
                Ok(Some(Self::Blackhole(socket)))
            }
            _ => anyhow::bail!("WebTransport needs its UDP socket and its certificate"),
        }
    }

    /// The address QUIC is served on, if it is.
    pub(crate) fn local_addr(&self) -> Option<std::net::SocketAddr> {
        match self {
            Self::Endpoint(endpoint) => endpoint.local_addr().ok(),
            Self::Blackhole(socket) => socket.local_addr().ok(),
        }
    }

    /// Accepts connections until the edge shuts down, each in a task of its own that the edge's
    /// tracker counts, and looks at the certificate's age meanwhile. With `blackhole`, only holds
    /// the socket until then.
    pub(crate) async fn serve(self, state: AppState) {
        let endpoint = match self {
            Self::Endpoint(endpoint) => endpoint,
            Self::Blackhole(_socket) => {
                state.shutdown.cancelled().await;
                return;
            }
        };
        let mut look = tokio::time::interval(CERT_LOOK_EVERY);
        loop {
            tokio::select! {
                _ = state.shutdown.cancelled() => break,
                _ = look.tick() => {
                    if let Some(certificates) = &state.webtransport {
                        certificates.rotate_if_due();
                    }
                }
                incoming = endpoint.accept() => {
                    let Some(incoming) = incoming else { break };
                    // Handing over to another edge (planned maintenance): no answer, so the
                    // client sends its Initial again, which the other edge reads once it serves.
                    if state.supervisor.hand_over().is_cancelled() {
                        incoming.ignore();
                        continue;
                    }
                    // Pre-auth hardening: a Retry, a refusal, or the connection's slot.
                    let ip = incoming.remote_address().ip();
                    match state.pre_auth.admit_quic(ip, incoming.remote_address_validated()) {
                        QuicAdmit::Slot(slot) => {
                            state.tracker.spawn(connection(incoming, state.clone(), slot));
                        }
                        QuicAdmit::Retry => {
                            // Only an Initial that carried no token: this one is validated
                            // once its client answers.
                            let _ = incoming.retry();
                        }
                        QuicAdmit::Refuse => incoming.refuse(),
                    }
                }
            }
        }
        // Sessions close themselves with 1001; what is still in its handshake gets no answer.
        endpoint.set_server_config(None);
    }
}

/// One QUIC connection: its handshake and its one session request, within
/// [`pre_auth::QUIC_REQUEST`]; then the request's checks, and SWP on the session, which holds
/// `slot` (its place among its address's unproven connections) until `Welcome`. The edge takes a
/// connection's first request and reads no other.
async fn connection(incoming: quinn::Incoming, state: AppState, slot: Slot) {
    let peer = incoming.remote_address();
    let request = async {
        // The server's HTTP/3 SETTINGS go with its handshake flight (0.5-RTT), not a round trip
        // later once the client's Finished has come: a browser sends its session request only
        // after it has read them. Nothing the client sends is read any sooner (the edge takes
        // no 0-RTT data), and the SETTINGS say nothing that needs the client proven.
        //
        // They are written once the ClientHello is whole, and not before: a browser's is two
        // datagrams (its post-quantum key share is 1.2 kB), and a connection taken at the first
        // of them knows no stream limit of its client's yet. A stream asked for then waits, and
        // quinn wakes it only when the handshake is over, a round trip after the flight the
        // SETTINGS should have gone with. That was every connection whose two datagrams the
        // edge read apart: half of them through a link with 4 ms of jitter (3 round trips to a
        // session, not 2).
        let mut connecting = incoming.accept().map_err(|e| e.to_string())?;
        connecting
            .handshake_data()
            .await
            .map_err(|e| e.to_string())?;
        let conn = match connecting.into_0rtt() {
            Ok((conn, _handshake)) => conn,
            Err(connecting) => connecting.await.map_err(|e| e.to_string())?,
        };
        web_transport_quinn::Request::accept(conn)
            .await
            .map_err(|e| e.to_string())
    };
    let request = tokio::select! {
        _ = state.shutdown.cancelled() => return,
        request = tokio::time::timeout(pre_auth::QUIC_REQUEST, request) => match request {
            Ok(Ok(request)) => request,
            Ok(Err(error)) => {
                tracing::debug!(%peer, %error, "QUIC handshake or session request failed");
                return;
            }
            Err(_) => {
                tracing::debug!(%peer, "QUIC handshake or session request timed out");
                slot.expired();
                return;
            }
        },
    };
    let conn = request.conn().clone();
    let early = crate::swp::early_challenge(request.url.query());
    match check(&state, &request) {
        Ok((latency, endpoint)) => match request.ok().await {
            // The first-frame deadline runs from here: the session request is answered.
            Ok(session) => {
                let path = Arc::new(QuicPath::default());
                let sizing = size_send_window(conn, path.clone());
                let run = crate::swp::run_webtransport(
                    session,
                    state,
                    Instant::now(),
                    (latency, early),
                    path,
                    endpoint,
                    slot,
                );
                tokio::select! {
                    biased;
                    () = run => {}
                    () = sizing => {}
                }
            }
            Err(error) => tracing::debug!(%peer, %error, "answering a session request failed"),
        },
        Err(Refusal { status, reason }) => {
            tracing::info!(
                status = status.as_u16(),
                reason,
                "webtransport session refused"
            );
            if request.reject(status).await.is_ok() {
                // Closing now would drop the answer: the client closes once it has read it.
                let _ = tokio::time::timeout(REFUSAL_LINGER, conn.closed()).await;
            }
            conn.close(0u32.into(), b"");
        }
    }
}

/// Why a session request is refused: the status it is answered, and the reason the log names.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub(crate) status: StatusCode,
    pub(crate) reason: &'static str,
}

/// The checks, in the table's order; a request that passes gets the connection's injected
/// latency (`--dev`'s `dev_latency_ms`) and its endpoint: a listed embed origin's session takes
/// only embed tickets. No cookie is read: the ticket in `Hello` is the
/// credential.
///
/// | Check | Status | `reason` |
/// |---|---|---|
/// | Login mode: `:authority` is the public URL's host and port, or this node's own URL's (`[node] url`) | 421 | `authority` |
/// | `:path` is `/swp`, or `/swp/embed` (the iframe page's, the `Embed` endpoint) with `[embed]`; with or without a query | 404 | `path` |
/// | `Origin`: one `[embed] origins` lists; else in `--dev`, absent, or `https://` and the `:authority`, or any at this node's own URL; in login mode, the public origin | 403 | `origin` |
/// | `--dev`: `dev_latency_ms`, by [`crate::swp::dev_latency`]'s rule | 400 | `dev_latency_ms` |
pub(crate) fn check(
    state: &AppState,
    request: &ConnectRequest,
) -> Result<(Duration, crate::swp::Endpoint), Refusal> {
    let refuse = |status, reason| Err(Refusal { status, reason });
    // What `Host` and `Origin` are to a request over TCP, for the rules `/swp` has there.
    let mut headers = HeaderMap::new();
    if let Ok(authority) = HeaderValue::from_str(request.url.authority()) {
        headers.insert(HOST, authority);
    }
    if let Some(origin) = request.headers.get(ORIGIN) {
        headers.insert(ORIGIN, origin.clone());
    }
    // Or this node's own URL, where a page connects straight to a session here.
    let own = crate::http::at_own_url(state, &headers);
    if let Some(login) = &state.login
        && !login.host_ok(&headers)
        && !own
    {
        return refuse(StatusCode::MISDIRECTED_REQUEST, "authority");
    }
    // `/swp/embed` is the iframe page's: from Salsa's own origin
    // too, and only embed tickets; without `[embed]`, nothing.
    let frame = match request.url.path() {
        "/swp" => false,
        "/swp/embed" if state.config.targets.embed.is_some() => true,
        _ => return refuse(StatusCode::NOT_FOUND, "path"),
    };
    // An origin `[embed] origins` lists, in both modes.
    let embed = crate::http::embed_origin(state, &headers);
    let origin_ok = embed
        || match &state.login {
            Some(login) => login.origin_ok(&headers),
            None => own || crate::http::same_origin(state, &headers),
        };
    if !origin_ok {
        return refuse(StatusCode::FORBIDDEN, "origin");
    }
    let endpoint = if embed || frame {
        crate::swp::Endpoint::Embed
    } else {
        crate::swp::Endpoint::Swp
    };
    crate::swp::dev_latency(request.url.query(), state.config.dev)
        .map(|latency| (latency, endpoint))
        .or_else(|()| refuse(StatusCode::BAD_REQUEST, "dev_latency_ms"))
}

#[cfg(test)]
mod tests;
