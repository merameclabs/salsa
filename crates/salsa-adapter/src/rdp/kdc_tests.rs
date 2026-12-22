//! The KDC client tests: only the target's KDC, each exchange bounded, tcp's
//! framing, and the KDC proxy's request behind its pin.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ironrdp_connector::sspi::generator::NetworkRequest;
use ironrdp_connector::sspi::network_client::NetworkProtocol;
use salsa_ipc::FailCode;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::sync::mpsc;

use super::*;

/// A dialer whose every dial is one end of a fresh pipe; the other end goes to the test.
pub(crate) struct Pipes {
    dials: Arc<AtomicUsize>,
    servers: mpsc::UnboundedSender<DuplexStream>,
}

impl DialKdc for Pipes {
    type Stream = DuplexStream;
    async fn dial_kdc(&mut self) -> Result<DuplexStream, Failure> {
        self.dials.fetch_add(1, Ordering::SeqCst);
        let (client, server) = tokio::io::duplex(1 << 20);
        let _ = self.servers.send(server);
        Ok(client)
    }
}

pub(crate) fn pipes() -> (
    Pipes,
    Arc<AtomicUsize>,
    mpsc::UnboundedReceiver<DuplexStream>,
) {
    let dials = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = mpsc::unbounded_channel();
    (
        Pipes {
            dials: dials.clone(),
            servers: tx,
        },
        dials,
        rx,
    )
}

fn request(url: &str, protocol: NetworkProtocol, data: &[u8]) -> NetworkRequest {
    NetworkRequest {
        protocol,
        url: url::Url::parse(url).unwrap(),
        data: data.to_vec(),
    }
}

/// A KDC message as sspi frames it for TCP: its 4-byte length first.
fn framed(body: &[u8]) -> Vec<u8> {
    let mut out = (body.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(body);
    out
}

/// A tcp KDC that reads one framed message and answers `reply` (already framed), then closes.
fn answer(mut server: DuplexStream, reply: Vec<u8>) -> tokio::task::JoinHandle<Vec<u8>> {
    tokio::spawn(async move {
        let mut prefix = [0u8; 4];
        server.read_exact(&mut prefix).await.unwrap();
        let mut body = vec![0u8; u32::from_be_bytes(prefix) as usize];
        server.read_exact(&mut body).await.unwrap();
        server.write_all(&reply).await.unwrap();
        let mut got = prefix.to_vec();
        got.extend_from_slice(&body);
        got
    })
}

const TCP_KDC: &str = "tcp://kdc.corp.example:88";

#[tokio::test(start_paused = true)]
async fn kdc_client_sends_only_to_the_targets_kdc_and_bounds_each_exchange() {
    // Another KDC (a referral's), and udp, are refused without a dial.
    let (dialer, dials, _servers) = pipes();
    let mut client = KdcClient::new(Kdc::new(TCP_KDC, None).unwrap(), dialer);
    for (url, protocol) in [
        ("tcp://kdc.other.example:88", NetworkProtocol::Tcp),
        ("udp://kdc.corp.example:88", NetworkProtocol::Udp),
        ("tcp://kdc.corp.example:89", NetworkProtocol::Tcp),
        ("https://kdc.corp.example/KdcProxy", NetworkProtocol::Https),
    ] {
        let (code, message) = client
            .send(&request(url, protocol, &framed(b"as-req")))
            .await
            .unwrap_err();
        assert_eq!(code, FailCode::TargetDenied, "{url}");
        assert!(
            message.contains(url) && message.contains(TCP_KDC),
            "{message}"
        );
    }
    assert_eq!(dials.load(Ordering::SeqCst), 0, "nothing was dialed");
    assert_eq!(client.requests(), 0);
    // The first refusal is what the login reports.
    assert!(
        client
            .take_failure()
            .unwrap()
            .1
            .contains("kdc.other.example")
    );

    // tcp: the prefix goes in as sspi framed it, and the prefix and the reply come back.
    let (dialer, dials, mut servers) = pipes();
    let mut client = KdcClient::new(Kdc::new(TCP_KDC, None).unwrap(), dialer);
    let sent = framed(b"as-req-bytes");
    let tcp_req = request(TCP_KDC, NetworkProtocol::Tcp, &sent);
    let reply = framed(&[7u8; 300]);
    let (got, server) = tokio::join!(client.send(&tcp_req), async {
        answer(servers.recv().await.unwrap(), reply.clone())
            .await
            .unwrap()
    });
    assert_eq!(got.unwrap(), reply);
    assert_eq!(server, sent, "the KDC got sspi's bytes, as they were");
    assert_eq!(dials.load(Ordering::SeqCst), 1);
    assert_eq!(client.requests(), 1);

    // A reply over 262,144 bytes is refused; one of exactly that is taken.
    let big = framed(&vec![1u8; MAX_KDC_REPLY]);
    let (got, _) = tokio::join!(client.send(&tcp_req), async {
        answer(servers.recv().await.unwrap(), big.clone())
            .await
            .unwrap()
    });
    assert_eq!(got.unwrap().len(), 4 + MAX_KDC_REPLY);
    let mut over = ((MAX_KDC_REPLY + 1) as u32).to_be_bytes().to_vec();
    over.extend_from_slice(&[0u8; 16]);
    let (got, _) = tokio::join!(client.send(&tcp_req), async {
        answer(servers.recv().await.unwrap(), over).await.unwrap()
    });
    let (code, message) = got.unwrap_err();
    assert_eq!(code, FailCode::TargetProtocol);
    assert!(message.contains("262144"), "{message}");

    // Each request is a fresh socket: three so far. Up to 8 requests, then refused, undialed.
    assert_eq!(dials.load(Ordering::SeqCst), 3);
    for _ in 3..MAX_KDC_REQUESTS {
        let (got, _) = tokio::join!(client.send(&tcp_req), async {
            answer(servers.recv().await.unwrap(), framed(b"tgs-rep"))
                .await
                .unwrap()
        });
        got.unwrap();
    }
    assert_eq!(client.requests(), MAX_KDC_REQUESTS);
    let (code, message) = client
        .send(&request(TCP_KDC, NetworkProtocol::Tcp, &sent))
        .await
        .unwrap_err();
    assert_eq!(code, FailCode::TargetProtocol);
    assert!(message.contains("more than 8"), "{message}");
    assert_eq!(
        dials.load(Ordering::SeqCst),
        8,
        "the ninth was never dialed"
    );

    // A KDC that never answers: the exchange ends at 10 s, on the paused clock.
    let (dialer, _dials, mut servers) = pipes();
    let mut client = KdcClient::new(Kdc::new(TCP_KDC, None).unwrap(), dialer);
    let started = tokio::time::Instant::now();
    let (got, _held) = tokio::join!(client.send(&tcp_req), servers.recv());
    let (code, message) = got.unwrap_err();
    assert_eq!(code, FailCode::TargetUnreachable);
    assert!(message.contains("within 10 s"), "{message}");
    assert_eq!(started.elapsed(), KDC_EXCHANGE_TIMEOUT);

    // A closed connection before the answer is unreachable, naming the KDC.
    let (dialer, _dials, mut servers) = pipes();
    let mut client = KdcClient::new(Kdc::new(TCP_KDC, None).unwrap(), dialer);
    let (got, _) = tokio::join!(client.send(&tcp_req), async {
        drop(servers.recv().await.unwrap())
    });
    let (code, message) = got.unwrap_err();
    assert_eq!(code, FailCode::TargetUnreachable);
    assert!(message.contains(TCP_KDC), "{message}");
}

/// A TLS KDC proxy over `server`, with a fresh certificate: its pin, and what it read of the
/// request (head and body) once it answered `status` with `body`.
/// A KDC proxy's server end: what it read, or why its handshake failed.
pub(crate) type Served = tokio::task::JoinHandle<Result<Vec<u8>, String>>;

pub(crate) fn proxy_server(
    status: u16,
    body: Vec<u8>,
) -> ([u8; 32], impl FnOnce(DuplexStream) -> Served) {
    let ca = salsa_devkit::cert::TestCa::new("KDC proxy test CA", None).unwrap();
    let (cert, key) = ca
        .server_cert(&["kdc.corp.example".into()], &[], None)
        .unwrap();
    let der = rustls::pki_types::CertificateDer::from(cert.der().to_vec());
    let pin: [u8; 32] = Sha256::digest(der.as_ref()).into();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
    let acceptor = salsa_devkit::kdc::acceptor(der, key).unwrap();
    let serve = move |server: DuplexStream| {
        tokio::spawn(async move {
            let mut tls = acceptor.accept(server).await.map_err(|e| e.to_string())?;
            let mut got = Vec::new();
            let mut chunk = [0u8; 4096];
            // The head, then Content-Length bytes.
            loop {
                let n = tls.read(&mut chunk).await.map_err(|e| e.to_string())?;
                got.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&got).into_owned();
                if let Some(end) = text.find("\r\n\r\n") {
                    let length: usize = text
                        .lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .unwrap()
                        .trim()
                        .parse()
                        .unwrap();
                    if got.len() >= end + 4 + length {
                        break;
                    }
                }
                if n == 0 {
                    return Err("closed early".into());
                }
            }
            let head = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/kerberos\r\nContent-Length: \
                 {}\r\n\r\n",
                body.len()
            );
            tls.write_all(head.as_bytes()).await.unwrap();
            tls.write_all(&body).await.unwrap();
            tls.shutdown().await.unwrap();
            Ok(got)
        })
    };
    (pin, serve)
}

const PROXY: &str = "https://kdc.corp.example/KdcProxy";

#[tokio::test]
async fn kdc_client_posts_kdc_proxy_messages_to_a_pinned_proxy() {
    // The request: POST /KdcProxy with Host, Content-Type, Content-Length and close; sspi's
    // KDC-PROXY-MESSAGE as the body; the answer's body back.
    let message = b"\x30\x0dkdc-proxy-msg".to_vec();
    let proxy_req = request(PROXY, NetworkProtocol::Https, &message);
    let (pin, serve) = proxy_server(200, b"\x30\x05reply".to_vec());
    let (dialer, dials, mut servers) = pipes();
    let mut client = KdcClient::new(Kdc::new(PROXY, Some(pin)).unwrap(), dialer);
    let (got, server) = tokio::join!(client.send(&proxy_req), async {
        serve(servers.recv().await.unwrap()).await.unwrap()
    });
    assert_eq!(got.unwrap(), b"\x30\x05reply");
    let server = server.unwrap();
    let text = String::from_utf8_lossy(&server).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let lines: Vec<&str> = head.split("\r\n").collect();
    assert_eq!(lines[0], "POST /KdcProxy HTTP/1.1");
    for want in [
        "Host: kdc.corp.example",
        "Content-Type: application/kerberos",
        &format!("Content-Length: {}", message.len()),
        "Connection: close",
    ] {
        assert!(lines.contains(&want), "{want:?} in {lines:?}");
    }
    assert_eq!(body.as_bytes(), &message[..]);
    assert_eq!(dials.load(Ordering::SeqCst), 1);

    // A port other than 443 is in Host.
    let url = "https://kdc.corp.example:8443/kdc/proxy";
    let url_req = request(url, NetworkProtocol::Https, &message);
    let (pin, serve) = proxy_server(200, b"ok".to_vec());
    let (dialer, _, mut servers) = pipes();
    let mut client = KdcClient::new(Kdc::new(url, Some(pin)).unwrap(), dialer);
    let (got, server) = tokio::join!(client.send(&url_req), async {
        serve(servers.recv().await.unwrap()).await.unwrap()
    });
    got.unwrap();
    let text = String::from_utf8_lossy(&server.unwrap()).into_owned();
    assert!(text.starts_with("POST /kdc/proxy HTTP/1.1\r\n"), "{text}");
    assert!(
        text.contains("\r\nHost: kdc.corp.example:8443\r\n"),
        "{text}"
    );

    // Another status fails, naming it: unreachable.
    let (pin, serve) = proxy_server(503, b"down".to_vec());
    let (dialer, _, mut servers) = pipes();
    let mut client = KdcClient::new(Kdc::new(PROXY, Some(pin)).unwrap(), dialer);
    let (got, _) = tokio::join!(client.send(&proxy_req), async {
        serve(servers.recv().await.unwrap()).await.unwrap()
    });
    let (code, text) = got.unwrap_err();
    assert_eq!(code, FailCode::TargetUnreachable);
    assert!(text.contains("503") && text.contains(PROXY), "{text}");

    // A certificate that isn't the pin fails before any byte of the request: the server sees
    // a failed handshake, and certificate_mismatch names the KDC proxy and what it presented.
    let (real, serve) = proxy_server(200, b"never".to_vec());
    let mut wrong = real;
    wrong[0] ^= 1;
    let (dialer, _, mut servers) = pipes();
    let mut client = KdcClient::new(Kdc::new(PROXY, Some(wrong)).unwrap(), dialer);
    let (got, server) = tokio::join!(client.send(&proxy_req), async {
        serve(servers.recv().await.unwrap()).await.unwrap()
    });
    let (code, text) = got.unwrap_err();
    assert_eq!(code, FailCode::CertificateMismatch);
    assert!(
        text.contains("KDC proxy") && text.contains(&salsa_ipc::hex(&real)),
        "{text}"
    );
    // Not the target's own certificate: nothing the page would offer to pin as its cert_sha256.
    assert_eq!(salsa_ipc::presented_certificate(&text), None, "{text}");
    assert!(server.is_err(), "the handshake failed: no request was read");

    // An https KDC needs its pin; other schemes aren't KDCs.
    assert_eq!(Kdc::new(PROXY, None), None);
    assert_eq!(Kdc::new("udp://kdc.corp.example", None), None);
    assert_eq!(
        Kdc::new("http://kdc.corp.example/KdcProxy", Some(real)),
        None
    );
}
