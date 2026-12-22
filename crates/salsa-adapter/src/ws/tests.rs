//! The WebSocket transport, against in-test servers.

use std::io::{Read as _, Write as _};
use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use salsa_ipc::{FailCode, Secret, WebSocketTransport, WsHeader};
use sha2::Digest;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::tungstenite::{Bytes, Message};

use super::*;

fn url(s: &str) -> WsUrl {
    salsa_ipc::ws::parse_wss(s).unwrap()
}

fn header(name: &str, value: &str) -> WsHeader {
    WsHeader {
        name: name.into(),
        value: Secret::new(value.as_bytes().to_vec()),
    }
}

/// Reads a request's head from `server`, up to its blank line.
async fn read_head(server: &mut DuplexStream) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0u8; 1];
        if server.read(&mut b).await.unwrap() == 0 {
            break;
        }
        head.push(b[0]);
    }
    String::from_utf8(head).unwrap()
}

/// The value of the request's `Sec-WebSocket-Key`.
fn key_of(head: &str) -> String {
    head.lines()
        .find_map(|l| l.strip_prefix("Sec-WebSocket-Key: "))
        .unwrap()
        .to_owned()
}

/// A server that reads the upgrade and answers `answer(key)`: the request it read.
fn answering(
    mut server: DuplexStream,
    answer: impl FnOnce(&str) -> String + Send + 'static,
) -> tokio::task::JoinHandle<(String, DuplexStream)> {
    tokio::spawn(async move {
        let head = read_head(&mut server).await;
        let reply = answer(&key_of(&head));
        server.write_all(reply.as_bytes()).await.unwrap();
        (head, server)
    })
}

fn switching(key: &str, protocol: Option<&str>) -> String {
    let protocol = protocol.map_or(String::new(), |p| {
        format!("Sec-WebSocket-Protocol: {p}\r\n")
    });
    format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Accept: {}\r\n{protocol}\r\n",
        derive_accept_key(key.as_bytes())
    )
}

/// The upgrade's request line, `Host` with and without a port, the
/// subprotocol, `User-Agent`, the target's headers, and no `Origin` or cookie.
#[tokio::test]
async fn websocket_upgrade_sends_the_targets_headers() {
    for (u, host) in [
        (
            "wss://sbx.example.com:8443/websockify?token=q",
            "sbx.example.com:8443",
        ),
        ("wss://8081-abc.e2b.app", "8081-abc.e2b.app"),
        ("wss://[2001:db8::1]:443/x", "[2001:db8::1]"),
    ] {
        let (client, server) = tokio::io::duplex(1 << 16);
        let served = answering(server, |key| switching(key, Some("binary")));
        let headers = [
            header("e2b-traffic-access-token", "tok-secret"),
            header("X-Two", "a b"),
        ];
        let target = url(u);
        let (_ws, status) = upgrade(client, &target, &headers).await.unwrap();
        assert_eq!(status, 101);
        let (head, _) = served.await.unwrap();
        let lines: Vec<&str> = head.trim_end().split("\r\n").collect();
        assert_eq!(
            lines[0],
            format!("GET {} HTTP/1.1", target.request_target())
        );
        let key = key_of(&head);
        assert_eq!(
            data_encoding_len(&key),
            16,
            "a fresh 16-byte key, in base64: {key}"
        );
        assert_eq!(
            lines[1..],
            [
                format!("Host: {host}"),
                "Upgrade: websocket".into(),
                "Connection: Upgrade".into(),
                format!("Sec-WebSocket-Key: {key}"),
                "Sec-WebSocket-Version: 13".into(),
                "Sec-WebSocket-Protocol: binary".into(),
                format!("User-Agent: salsa/{}", env!("CARGO_PKG_VERSION")),
                "e2b-traffic-access-token: tok-secret".into(),
                "X-Two: a b".into(),
            ]
        );
        let lower = head.to_ascii_lowercase();
        assert!(
            !lower.contains("origin:") && !lower.contains("cookie:"),
            "{head}"
        );
    }
    // Each upgrade has a key of its own.
    let mut keys = Vec::new();
    for _ in 0..2 {
        let (client, server) = tokio::io::duplex(1 << 16);
        let served = answering(server, |key| switching(key, None));
        upgrade(client, &url("wss://h/"), &[]).await.unwrap();
        keys.push(key_of(&served.await.unwrap().0));
    }
    assert_ne!(keys[0], keys[1]);
    // A value that isn't printable ASCII is refused before anything is sent.
    let (client, mut server) = tokio::io::duplex(1 << 16);
    let refused = upgrade(client, &url("wss://h/"), &[header("x", "a\nb")])
        .await
        .unwrap_err();
    assert_eq!(refused.failure.0, FailCode::AuthFailed);
    let mut b = [0u8; 1];
    assert_eq!(server.read(&mut b).await.unwrap(), 0, "nothing was sent");
}

/// The number of bytes a base64 string decodes to.
fn data_encoding_len(b64: &str) -> usize {
    let pad = b64.chars().rev().take_while(|&c| c == '=').count();
    b64.len() / 4 * 3 - pad
}

/// A client WebSocket with the adapter's settings and a server one, over memory.
async fn ws_pair() -> (WebSocketStream<DuplexStream>, WebSocketStream<DuplexStream>) {
    let (c, s) = tokio::io::duplex(1 << 20);
    let client = WebSocketStream::from_raw_socket(c, Role::Client, Some(config())).await;
    let server = WebSocketStream::from_raw_socket(s, Role::Server, None).await;
    (client, server)
}

/// A socketpair: the relay's end and the client's, both tokio's.
fn local_pair() -> (tokio::net::UnixStream, tokio::net::UnixStream) {
    let (a, b) = tokio::net::UnixStream::pair().unwrap();
    (a, b)
}

/// The server's next message that isn't a Ping or a Pong the relay sent on its own.
async fn next_data(server: &mut WebSocketStream<DuplexStream>) -> Message {
    loop {
        match server.next().await.unwrap().unwrap() {
            Message::Ping(_) | Message::Pong(_) => continue,
            m => return m,
        }
    }
}

/// Binary messages both ways, the adapter's writes cut at 64 KiB, a Ping
/// answered, a Ping after 30 s without a message (on a paused clock), and a Close as the end.
#[tokio::test(start_paused = true)]
async fn websocket_stream_carries_bytes_both_ways() {
    let (client, mut server) = ws_pair().await;
    let (relay_end, mut local) = local_pair();
    let relayed = tokio::spawn(relay(client, relay_end));

    // Server → client.
    server
        .send(Message::Binary(Bytes::from_static(b"RFB 003.008\n")))
        .await
        .unwrap();
    let mut got = [0u8; 12];
    local.read_exact(&mut got).await.unwrap();
    assert_eq!(&got, b"RFB 003.008\n");

    // Client → server: 150,000 bytes as messages of at most 64 KiB.
    let sent: Vec<u8> = (0..150_000u32).map(|i| (i % 251) as u8).collect();
    let writer = {
        let sent = sent.clone();
        let (_, mut w) = local.into_split();
        tokio::spawn(async move {
            w.write_all(&sent).await.unwrap();
            w
        })
    };
    let mut received = Vec::new();
    while received.len() < sent.len() {
        match next_data(&mut server).await {
            Message::Binary(b) => {
                assert!(b.len() <= MAX_WRITE, "a message of {} bytes", b.len());
                received.extend_from_slice(&b);
            }
            other => panic!("expected binary, got {other:?}"),
        }
    }
    assert_eq!(received, sent);
    let _write_half = writer.await.unwrap();

    // A Ping is answered with its payload.
    server
        .send(Message::Ping(Bytes::from_static(b"are-you-there")))
        .await
        .unwrap();
    loop {
        match server.next().await.unwrap().unwrap() {
            Message::Pong(p) => {
                assert_eq!(&p[..], b"are-you-there");
                break;
            }
            Message::Ping(_) => continue,
            other => panic!("expected a pong, got {other:?}"),
        }
    }

    // Quiet for 30 s: the adapter pings.
    let quiet = tokio::time::Instant::now();
    match server.next().await.unwrap().unwrap() {
        Message::Ping(_) => {}
        other => panic!("expected a ping, got {other:?}"),
    }
    assert!(
        quiet.elapsed() >= IDLE_PING,
        "pinged after {:?}",
        quiet.elapsed()
    );

    // A Close ends the stream.
    server.send(Message::Close(None)).await.unwrap();
    assert_eq!(relayed.await.unwrap(), Ok(()));
}

/// The table of answers: 401 and 403 `AuthFailed`; 404, 502, a bad accept, another
/// subprotocol and the 10 s passing `TargetUnreachable`; a text message and a message of 16 MiB
/// and a byte `TargetProtocol`. No subprotocol (websocat) and `binary` (websockify) both open.
#[tokio::test]
async fn websocket_answers_map_to_fail_codes() {
    let target = url("wss://h/ws");
    let answer = |reply: fn(&str) -> String| async move {
        let (client, server) = tokio::io::duplex(1 << 16);
        let _served = answering(server, reply);
        upgrade(client, &target_clone(), &[]).await.map(|_| ())
    };
    fn target_clone() -> WsUrl {
        url("wss://h/ws")
    }
    let _ = &target;
    for (reply, code, status) in [
        (
            (|_: &str| "HTTP/1.1 401 Unauthorized\r\n\r\n".to_owned()) as fn(&str) -> String,
            FailCode::AuthFailed,
            Some(401),
        ),
        (
            |_: &str| "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n".to_owned(),
            FailCode::AuthFailed,
            Some(403),
        ),
        (
            |_: &str| "HTTP/1.1 404 Not Found\r\n\r\n".to_owned(),
            FailCode::TargetUnreachable,
            Some(404),
        ),
        (
            |_: &str| "HTTP/1.1 502 Bad Gateway\r\n\r\n".to_owned(),
            FailCode::TargetUnreachable,
            Some(502),
        ),
        (
            |_: &str| {
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                 Sec-WebSocket-Accept: bm90IHRoZSByaWdodCBrZXk=\r\n\r\n"
                    .to_owned()
            },
            FailCode::TargetUnreachable,
            Some(101),
        ),
        (
            |key: &str| switching(key, Some("chat")),
            FailCode::TargetUnreachable,
            Some(101),
        ),
        (
            |_: &str| "SSH-2.0-OpenSSH_9.6\r\n\r\n".to_owned(),
            FailCode::TargetUnreachable,
            None,
        ),
    ] {
        let refused = answer(reply).await.unwrap_err();
        assert_eq!(
            (refused.failure.0, refused.status),
            (code, status),
            "{}",
            refused.failure.1
        );
    }
    assert!(answer(|key| switching(key, None)).await.is_ok(), "websocat");
    assert!(
        answer(|key| switching(key, Some("binary"))).await.is_ok(),
        "websockify"
    );

    // A text message, and one over 16 MiB.
    let (client, mut server) = ws_pair().await;
    let (relay_end, _local) = local_pair();
    let relayed = tokio::spawn(relay(client, relay_end));
    server.send(Message::Text("hello".into())).await.unwrap();
    let failure = relayed.await.unwrap().unwrap_err();
    assert_eq!(failure.0, FailCode::TargetProtocol, "{}", failure.1);
    // A text message whose bytes aren't UTF-8 (a raw frame: FIN, text, two bytes) is a text
    // message too, not the target closing.
    let (c, mut raw) = tokio::io::duplex(1 << 16);
    let client = WebSocketStream::from_raw_socket(c, Role::Client, Some(config())).await;
    let (relay_end, _local) = local_pair();
    let relayed = tokio::spawn(relay(client, relay_end));
    raw.write_all(&[0x81, 0x02, 0xff, 0xfe]).await.unwrap();
    let failure = relayed.await.unwrap().unwrap_err();
    assert_eq!(
        failure,
        (
            FailCode::TargetProtocol,
            "the WebSocket server sent a text message".into()
        )
    );
    let (client, mut server) = ws_pair().await;
    let (relay_end, _local) = local_pair();
    let relayed = tokio::spawn(relay(client, relay_end));
    tokio::spawn(async move {
        let _ = server
            .send(Message::Binary(Bytes::from(vec![7u8; MAX_MESSAGE + 1])))
            .await;
        server
    });
    let failure = relayed.await.unwrap().unwrap_err();
    assert_eq!(failure.0, FailCode::TargetProtocol, "{}", failure.1);
    // Exactly 16 MiB is carried.
    let (client, mut server) = ws_pair().await;
    let (relay_end, mut local) = local_pair();
    let relayed = tokio::spawn(relay(client, relay_end));
    let big = tokio::spawn(async move {
        server
            .send(Message::Binary(Bytes::from(vec![9u8; MAX_MESSAGE])))
            .await
            .unwrap();
        server.send(Message::Close(None)).await.unwrap();
        server
    });
    let mut all = Vec::new();
    local.read_to_end(&mut all).await.unwrap();
    assert_eq!(all.len(), MAX_MESSAGE);
    assert_eq!(relayed.await.unwrap(), Ok(()));
    drop(big);
}

/// The 10 s of TLS and the upgrade, on a paused clock: a server that never answers.
#[tokio::test(start_paused = true)]
async fn websocket_open_times_out_unreachable() {
    let (client, _server) = tokio::io::duplex(1 << 16);
    let transport = WebSocketTransport {
        url: "wss://h/".into(),
        headers: Vec::new(),
        cert_sha256: Some([1; 32]),
    };
    let started = tokio::time::Instant::now();
    let failure = open(client, &transport).await.unwrap_err();
    assert_eq!(failure.0, FailCode::TargetUnreachable, "{}", failure.1);
    assert!(failure.1.contains("took more than 10s"), "{}", failure.1);
    assert_eq!(started.elapsed(), OPEN_TIMEOUT);
}

/// A certificate for `names`, signed by `issuer` (or itself): its DER, its key and its SHA-256.
fn certificate(
    names: &[&str],
    issuer: Option<(&rcgen::CertificateParams, &rcgen::KeyPair)>,
    ca: bool,
) -> (
    CertificateDer<'static>,
    rcgen::KeyPair,
    rcgen::CertificateParams,
) {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let mut params =
        rcgen::CertificateParams::new(names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>())
            .unwrap();
    if ca {
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    }
    let cert = match issuer {
        None => params.self_signed(&key).unwrap(),
        Some((issuer, issuer_key)) => {
            let issuer = rcgen::Issuer::from_params(issuer, issuer_key);
            params.signed_by(&key, &issuer).unwrap()
        }
    };
    (cert.der().clone(), key, params)
}

fn pin_of(der: &CertificateDer<'_>) -> [u8; 32] {
    sha2::Sha256::digest(der.as_ref()).into()
}

/// A TLS server over memory with `chain` and `key`: the client's end.
fn tls_server(chain: Vec<CertificateDer<'static>>, key: &rcgen::KeyPair) -> DuplexStream {
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let (client, server) = tokio::io::duplex(1 << 16);
    tokio::spawn(async move {
        if let Ok(mut tls) = acceptor.accept(server).await {
            let mut b = [0u8; 1];
            let _ = tls.read(&mut b).await;
        }
    });
    client
}

/// A pinned self-signed certificate is accepted; the same unpinned is
/// refused (no root signs it); a wrong pin is refused; a web-PKI chain with the wrong name is
/// refused, and with the right one accepted. Each refusal is `CertificateMismatch`.
#[tokio::test]
async fn websocket_trust_is_the_pin_or_the_web_pki() {
    let (der, key, _) = certificate(&["localhost"], None, false);
    let pin = pin_of(&der);
    let at = url("wss://localhost:9443/");
    let handshake_with = |pin: Option<[u8; 32]>, roots: rustls::RootCertStore, at: WsUrl| {
        let stream = tls_server(vec![der.clone()], &key);
        async move { handshake(stream, &at, pin, roots).await }
    };
    assert!(
        handshake_with(Some(pin), builtin_roots(), at.clone())
            .await
            .is_ok()
    );
    let refused = handshake_with(None, builtin_roots(), at.clone())
        .await
        .unwrap_err();
    assert_eq!(refused.failure.0, FailCode::CertificateMismatch);
    let refused = handshake_with(Some([0; 32]), builtin_roots(), at.clone())
        .await
        .unwrap_err();
    assert_eq!(refused.failure.0, FailCode::CertificateMismatch);
    assert!(
        refused
            .failure
            .1
            .contains(&format!("it presented {}", salsa_ipc::hex(&pin))),
        "{}",
        refused.failure.1
    );
    // A CA of the test's own, as a web-PKI root, and a leaf for other.test.
    let (ca_der, ca_key, ca) = certificate(&["Salsa test CA"], None, true);
    let (leaf, leaf_key, _) = certificate(&["other.test"], Some((&ca, &ca_key)), false);
    let mut roots = rustls::RootCertStore::empty();
    roots.add(ca_der).unwrap();
    let chain_at = |at: WsUrl, roots: rustls::RootCertStore| {
        let stream = tls_server(vec![leaf.clone()], &leaf_key);
        async move { handshake(stream, &at, None, roots).await }
    };
    let refused = chain_at(url("wss://localhost/"), roots.clone())
        .await
        .unwrap_err();
    assert_eq!(
        refused.failure.0,
        FailCode::CertificateMismatch,
        "{}",
        refused.failure.1
    );
    assert!(chain_at(url("wss://other.test/"), roots).await.is_ok());
    // The built-in roots don't know the test's CA.
    let refused = chain_at(url("wss://other.test/"), builtin_roots())
        .await
        .unwrap_err();
    assert_eq!(refused.failure.0, FailCode::CertificateMismatch);
}

/// The front's answer: the `binary` subprotocol, as websockify chooses it.
#[allow(clippy::result_large_err)]
fn binary(
    _: &tokio_tungstenite::tungstenite::handshake::server::Request,
    mut r: tokio_tungstenite::tungstenite::handshake::server::Response,
) -> Result<
    tokio_tungstenite::tungstenite::handshake::server::Response,
    tokio_tungstenite::tungstenite::handshake::server::ErrorResponse,
> {
    r.headers_mut()
        .insert("Sec-WebSocket-Protocol", "binary".parse().unwrap());
    Ok(r)
}

/// A WebSocket front for a TCP server on `port`, as websockify and websocat are: TLS with a fresh
/// certificate for localhost, the `binary` subprotocol, binary messages relayed both ways. Its
/// port and its certificate's pin.
async fn front(port: u16) -> (u16, [u8; 32]) {
    let (der, key, _) = certificate(&["localhost"], None, false);
    let pin = pin_of(&der);
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![der], key)
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let front_port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let tls = acceptor.accept(tcp).await.unwrap();
                let ws = tokio_tungstenite::accept_hdr_async(tls, binary)
                    .await
                    .unwrap();
                let target = tokio::net::TcpStream::connect(("127.0.0.1", port))
                    .await
                    .unwrap();
                let (mut sink, mut stream) = ws.split();
                let (mut tr, mut tw) = target.into_split();
                let up = async move {
                    while let Some(Ok(m)) = stream.next().await {
                        if let Message::Binary(b) = m
                            && tw.write_all(&b).await.is_err()
                        {
                            break;
                        }
                    }
                };
                let down = async move {
                    let mut buf = vec![0u8; 8192];
                    loop {
                        match tr.read(&mut buf).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if sink
                                    .send(Message::Binary(Bytes::copy_from_slice(&buf[..n])))
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        }
                    }
                    let _ = sink.send(Message::Close(None)).await;
                };
                tokio::join!(up, down);
            });
        }
    });
    (front_port, pin)
}

/// The client's end of a relay to the front at `port`.
async fn through_front(port: u16, pin: [u8; 32]) -> Link {
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let transport = WebSocketTransport {
        url: format!("wss://localhost:{port}/websockify"),
        headers: vec![header("e2b-traffic-access-token", "t")],
        cert_sha256: Some(pin),
    };
    let ws = open(tcp, &transport).await.unwrap();
    spawn_relay(ws).unwrap()
}

/// The SSH client logs in to a real OpenSSH and runs a command, and the RFB
/// client handshakes and reads a frame, each through a WebSocket front and the relay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ssh_and_vnc_sessions_run_over_a_websocket() {
    use russh::keys::PrivateKey;
    use russh::keys::ssh_key::private::{Ed25519Keypair, KeypairData};
    use salsa_ipc::keys::{CertKind, UserCertRequest};
    use salsa_keys::template::{openssh, public_line, sign_user};

    // SSH: a certificate login and a command, over the relay's end as a tokio stream.
    let sshd = salsa_devkit::testenv::Sshd::start().expect("the test sshd");
    let info = sshd.info().clone();
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = salsa_keys::FileKeyStore::open(dir.path()).unwrap();
    info.trust_user_ca(&store.public_line()).unwrap();
    info.allow("ws-ssh").unwrap();
    let key = Arc::new(
        PrivateKey::new(
            KeypairData::Ed25519(Ed25519Keypair::from_seed(&[47; 32])),
            "",
        )
        .unwrap(),
    );
    let request = UserCertRequest {
        public_key: public_line(key.public_key()),
        target: "ws-ssh".into(),
        user: info.user.clone(),
        kind: CertKind::Agent,
        key_id: "agent:dev/s:s-0123456789abcdef01234567".into(),
        valid_for_s: 600,
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let cert = sign_user(&store, &request, now).unwrap();
    let cert = russh::keys::Certificate::from_openssh(&openssh(&cert).unwrap()).unwrap();
    let (port, pin) = front(info.port).await;
    let link = through_front(port, pin).await;
    link.local.set_nonblocking(true).unwrap();
    let local = tokio::net::UnixStream::from_std(link.local).unwrap();
    let client = crate::Client::new(
        crate::hostkey::Trust::Pin(info.host_key_sha256.clone()),
        "localhost",
        port,
    );
    let mut handle =
        russh::client::connect_stream(Arc::new(russh::client::Config::default()), local, client)
            .await
            .unwrap();
    let auth = handle
        .authenticate_openssh_cert(info.user.clone(), key, cert)
        .await
        .unwrap();
    assert!(
        auth.success(),
        "the sshd refused the certificate over WebSocket"
    );
    let mut channel = handle.channel_open_session().await.unwrap();
    channel.exec(true, "printf over-websocket").await.unwrap();
    let mut out = Vec::new();
    while let Some(msg) = channel.wait().await {
        match msg {
            russh::ChannelMsg::Data { data } => out.extend_from_slice(&data),
            russh::ChannelMsg::Eof | russh::ChannelMsg::Close => break,
            _ => {}
        }
    }
    assert_eq!(out, b"over-websocket");

    // RFB: a server with security type None and one 2 × 2 raw rectangle, read by the RFB client
    // over the relay's end as a blocking socket.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let rfb_port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        s.write_all(b"RFB 003.008\n").unwrap();
        let mut version = [0u8; 12];
        s.read_exact(&mut version).unwrap();
        s.write_all(&[1, 1]).unwrap();
        let mut chosen = [0u8; 1];
        s.read_exact(&mut chosen).unwrap();
        s.write_all(&0u32.to_be_bytes()).unwrap();
        let mut shared = [0u8; 1];
        s.read_exact(&mut shared).unwrap();
        let mut init = Vec::new();
        init.extend_from_slice(&64u16.to_be_bytes());
        init.extend_from_slice(&48u16.to_be_bytes());
        init.extend_from_slice(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
        init.extend_from_slice(&4u32.to_be_bytes());
        init.extend_from_slice(b"desk");
        s.write_all(&init).unwrap();
        // One update: a 2 × 2 raw rectangle at (1, 1).
        let mut update = vec![0u8, 0, 0, 1];
        for v in [1u16, 1, 2, 2] {
            update.extend_from_slice(&v.to_be_bytes());
        }
        update.extend_from_slice(&0i32.to_be_bytes());
        update.extend_from_slice(&[0xab; 16]);
        s.write_all(&update).unwrap();
        // Whatever the client sends, until it closes.
        let mut sink = [0u8; 4096];
        while matches!(s.read(&mut sink), Ok(n) if n > 0) {}
    });
    let (port, pin) = front(rfb_port).await;
    let link = through_front(port, pin).await;
    let read = tokio::task::spawn_blocking(move || {
        let mut socket = crate::vnc::Socket::Unix(link.local);
        let connected = crate::vnc::rfb::handshake(
            &mut socket,
            crate::vnc::rfb::Credentials::default(),
            crate::vnc::rfb::HANDSHAKE_TIMEOUT,
            true,
        )
        .unwrap();
        let mut reader = crate::vnc::rfb::Reader::new(socket);
        assert_eq!(reader.message_type().unwrap(), 0, "a FramebufferUpdate");
        let mut head = [0u8; 3 + 12];
        reader.exact(&mut head).unwrap();
        assert_eq!(&head[1..3], &1u16.to_be_bytes(), "one rectangle");
        let mut pixels = [0u8; 16];
        reader.exact(&mut pixels).unwrap();
        (connected, pixels)
    })
    .await
    .unwrap();
    assert_eq!(
        (read.0.width, read.0.height, read.0.security),
        (64, 48, "none")
    );
    assert_eq!(read.1, [0xab; 16]);
}
