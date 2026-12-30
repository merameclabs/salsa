//! The round trip the edge measures of a connection's link (`Conn::on_lan` decides a LAN by it):
//! a WSS connection's TLS handshake's ([`crate::accept_tls`]), and a WebTransport session's QUIC
//! path's ([`crate::quic::QuicPath::trip`]).

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::Instant;
use tokio_rustls::TlsAcceptor;

/// What a client's bytes wait at each end of the slow link, each way.
const DELAY: Duration = Duration::from_millis(40);
/// How long the client that is slow to speak waits before its `ClientHello`.
const WAIT: Duration = Duration::from_millis(400);

/// Carries `from`'s bytes to `to`, each read [`DELAY`] late.
async fn carry(mut from: tokio::net::tcp::OwnedReadHalf, mut to: tokio::net::tcp::OwnedWriteHalf) {
    let mut buf = vec![0; 16 * 1024];
    while let Ok(n) = from.read(&mut buf).await {
        if n == 0 {
            break;
        }
        tokio::time::sleep(DELAY).await;
        if to.write_all(&buf[..n]).await.is_err() {
            break;
        }
    }
}

/// A listener whose connections reach `server` over a link of [`DELAY`] each way.
async fn slow_link(server: std::net::SocketAddr) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let Ok(server) = TcpStream::connect(server).await else {
                break;
            };
            let (client_read, client_write) = client.into_split();
            let (server_read, server_write) = server.into_split();
            tokio::spawn(carry(client_read, server_write));
            tokio::spawn(carry(server_read, client_write));
        }
    });
    at
}

/// A client's TLS handshake with the server at `to`, begun `wait` after its TCP connection.
async fn client(to: std::net::SocketAddr, wait: Duration) {
    let tcp = TcpStream::connect(to).await.unwrap();
    tokio::time::sleep(wait).await;
    let config = crate::relay::link_tls().unwrap();
    let name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
    let _stream = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
        .unwrap();
}

/// The TLS handshake's time is the link's round trip: a link of 40 ms each way shows at least
/// its 80 ms, which is no LAN's; and a client that waits before it speaks adds nothing (the
/// clock starts at its `ClientHello`), so a slow client on a LAN is still on a LAN.
#[tokio::test]
async fn a_tls_handshake_shows_the_link_s_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let (certs, key) = crate::tls::load_or_create_dev_cert(dir.path()).unwrap();
    let tls = TlsAcceptor::from(crate::tls::server_config(certs, key).unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = listener.local_addr().unwrap();
    let trip = |to: std::net::SocketAddr, wait: Duration| {
        let (tls, listener) = (&tls, &listener);
        async move {
            let dialled = tokio::spawn(client(to, wait));
            let (tcp, _) = listener.accept().await.unwrap();
            let (_stream, trip) = crate::accept_tls(tls, tcp).await.unwrap();
            dialled.await.unwrap();
            trip
        }
    };

    let far = trip(slow_link(server).await, Duration::ZERO).await;
    assert!(far >= 2 * DELAY, "{far:?}");
    assert!(far > crate::hub::LAN_HANDSHAKE, "{far:?}");

    let waited = trip(server, WAIT).await;
    assert!(
        waited < WAIT,
        "the client's wait is none of the trip: {waited:?}"
    );
}

/// A WebTransport session's trip is its path's smoothed round trip as last read, and none
/// before the first reading.
#[test]
fn a_quic_path_shows_its_round_trip_once_read() {
    let path = crate::quic::QuicPath::default();
    assert_eq!(path.trip(), None);
    path.srtt_us.store(250_000, Ordering::Relaxed);
    assert_eq!(path.trip(), Some(Duration::from_millis(250)));
}

/// A QUIC path holds what is sent on it while its round trip is over its least by the queue asked
/// about, or for a second after a loss; a page late to answer leaves both as they were.
#[tokio::test(start_paused = true)]
async fn a_quic_path_holds_bytes_while_its_round_trip_or_a_loss_shows_it() {
    use web_transport_quinn::quinn::PathStats;
    let queue = Duration::from_millis(10);
    let path = crate::quic::QuicPath::default();
    let t0 = Instant::now();
    assert_eq!(path.holds(queue, t0), None, "not read yet");
    let read = |rtt_ms: u64, events: u64, at: Instant| {
        let mut stats = PathStats::default();
        stats.rtt = Duration::from_millis(rtt_ms);
        stats.min_rtt = Duration::from_millis(3);
        stats.congestion_events = events;
        path.read(&stats, at);
    };
    read(5, 0, t0);
    assert_eq!(path.holds(queue, t0), Some(false));
    read(13, 0, t0);
    assert_eq!(path.holds(queue, t0), Some(true));
    read(5, 1, t0);
    let later = |ms| t0 + Duration::from_millis(ms);
    assert_eq!(path.holds(queue, later(999)), Some(true));
    read(5, 1, later(999));
    assert_eq!(path.holds(queue, later(1000)), Some(false));
}
