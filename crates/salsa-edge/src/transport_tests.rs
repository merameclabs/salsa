//! The transports' own buffers sized to the link.

use std::time::Duration;

use crate::quic::{Pace, SEND_WINDOW_MAX, SEND_WINDOW_MIN, send_window};

/// quinn's send window is cwnd x (SRTT + 10 ms) / SRTT, clamped to 64 KiB..=16 MiB.
#[test]
fn quic_send_window_follows_the_rate() {
    let ms = Duration::from_millis;
    // 1 MB of window over a 100 ms round trip is 10 MB/s: 110 ms of it.
    assert_eq!(send_window(1_000_000, ms(100)), 1_100_000);
    // 500 kB over 20 ms: 25 MB/s, 30 ms of it.
    assert_eq!(send_window(500_000, ms(20)), 750_000);
    // A 10 ms round trip doubles the window.
    assert_eq!(send_window(2_000_000, ms(10)), 4_000_000);
    // Fractions of a millisecond count.
    assert_eq!(
        send_window(120_000, Duration::from_micros(2_500)),
        120_000 * 12_500 / 2_500
    );
    // The floor: a small window, or a long round trip.
    assert_eq!(send_window(12_000, ms(100)), SEND_WINDOW_MIN);
    assert_eq!(send_window(0, ms(50)), SEND_WINDOW_MIN);
    assert_eq!(send_window(60_000, ms(1000)), SEND_WINDOW_MIN);
    // The ceiling: a fast loopback, an RTT of zero, the largest window.
    assert_eq!(send_window(14_000_000, ms(1)), SEND_WINDOW_MAX);
    assert_eq!(send_window(100_000, Duration::ZERO), SEND_WINDOW_MAX);
    assert_eq!(send_window(u64::MAX, ms(1)), SEND_WINDOW_MAX);
    // Just inside each bound.
    assert_eq!(send_window(32_768, ms(10)), 65_536);
    assert_eq!(send_window(8_388_608, ms(10)), 16_777_216);
    assert_eq!((SEND_WINDOW_MIN, SEND_WINDOW_MAX), (65_536, 16_777_216));
}

/// A TCP connection the accept loop takes holds at most an unknown link's unsent bytes
/// (`TCP_NOTSENT_LOWAT` reads back 10,000: 16 Mbit/s × 5 ms), with `TCP_NODELAY` still set, and
/// comes with a handle to its own socket, through which its WSS connection sets the option again.
#[tokio::test]
async fn wss_sockets_keep_little_unsent() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let client = tokio::spawn(tokio::net::TcpStream::connect(addr));
    let (tcp, peer, handle) = crate::accept(&listener).await.unwrap();
    let client = client.await.unwrap().unwrap();
    assert_eq!(peer, client.local_addr().unwrap());
    let sock = socket2::SockRef::from(&tcp);
    assert_eq!(sock.tcp_notsent_lowat().unwrap(), 10_000);
    assert_eq!(crate::wss::notsent_lowat(0), 10_000);
    assert!(tcp.nodelay().unwrap());
    // The handle is the same socket's.
    let handle = handle.expect("a handle to the socket");
    handle.0.set_tcp_notsent_lowat(4096).unwrap();
    assert_eq!(sock.tcp_notsent_lowat().unwrap(), 4096);
    // The client's own socket is the kernel's default: only the edge's accepted ones are set.
    let default = socket2::SockRef::from(&client).tcp_notsent_lowat().unwrap();
    assert!(default != 10_000 && default != 4096, "{default}");
}

/// A connection is left alone once two looks running found it had sent a heartbeat's at most,
/// and not before.
#[test]
fn a_quic_connection_is_idle_after_two_quiet_looks() {
    let mut pace = Pace::default();
    // The handshake's bytes, then the open's.
    assert!(!pace.idle(6_000));
    assert!(!pace.idle(140_000));
    // One quiet look between bursts isn't idleness.
    assert!(!pace.idle(140_300));
    assert!(!pace.idle(190_000));
    // Two are: a heartbeat's packets and no more.
    assert!(!pace.idle(190_200));
    assert!(pace.idle(190_400));
    assert!(pace.idle(190_600));
    // What it sends again ends it, and typing's trickle doesn't.
    assert!(!pace.idle(250_000));
    assert!(!pace.idle(250_900));
    assert!(pace.idle(251_800));
}
