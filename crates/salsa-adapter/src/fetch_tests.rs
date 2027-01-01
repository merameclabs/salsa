//! The fetch of an SSH host's key (from the test sshd) and of an RDP host's
//! certificate (from an in-test X.224 and TLS server), and that each ends before anything is
//! authenticated.

use std::sync::Arc;

use ironrdp_core::{decode, encode_vec};
use ironrdp_pdu::nego;
use ironrdp_pdu::x224::X224;
use salsa_ipc::{FailCode, HostIdentity};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

/// The fetched key is the test sshd's, with the fingerprint a pinned target names, and the same
/// one a pinned session checks.
#[tokio::test]
async fn fetch_reads_an_ssh_hosts_key() {
    let sshd = salsa_devkit::testenv::Sshd::start().expect("the test sshd");
    let info = sshd.info().clone();
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", info.port))
        .await
        .unwrap();
    let fetched = ssh_key(tcp, "127.0.0.1", info.port).await.unwrap();
    let HostIdentity::SshKey {
        algorithm,
        fingerprint,
    } = fetched
    else {
        panic!("not an SSH key: {fetched:?}");
    };
    assert_eq!(fingerprint, info.host_key_sha256);
    assert!(
        algorithm.starts_with("ssh-") || algorithm.starts_with("ecdsa-"),
        "{algorithm}"
    );
}

/// A host that isn't an SSH server fails the fetch with its handshake's error.
#[tokio::test]
async fn fetch_fails_on_a_host_that_speaks_no_ssh() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        tcp.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n")
            .await
            .unwrap();
    });
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let (code, message) = ssh_key(tcp, "127.0.0.1", port).await.unwrap_err();
    assert_eq!(code, FailCode::TargetUnreachable);
    assert!(message.contains("SSH handshake"), "{message}");
    server.await.unwrap();
}

/// A host that answers, but not as an RDP server, fails the fetch as one that broke the protocol:
/// it was reached.
#[tokio::test]
async fn fetch_fails_on_a_host_that_speaks_no_rdp() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        tcp.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n")
            .await
            .unwrap();
    });
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let client = tcp.local_addr().unwrap();
    let (code, message) = crate::rdp::connect::fetch_certificate(tcp, client, "127.0.0.1", port)
        .await
        .unwrap_err();
    assert_eq!(code, FailCode::TargetProtocol, "{message}");
    assert!(message.contains("X.224"), "{message}");
    server.await.unwrap();
}

/// An RDP server: one connection's X.224 request answered with `protocol`'s confirm (HYBRID), then
/// a TLS handshake with a fresh certificate for `rdp.test`. Its port, the certificate's DER, and
/// what it saw after the X.224 exchange: the handshake's error, and the bytes read after it.
async fn rdp_server() -> (u16, Vec<u8>, tokio::task::JoinHandle<(String, Vec<u8>)>) {
    let ca = salsa_devkit::cert::TestCa::new("RDP test CA", None).unwrap();
    let (cert, key) = ca.server_cert(&["rdp.test".into()], &[], None).unwrap();
    let der = cert.der().to_vec();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![der.clone().into()], key)
    .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        // The request: a TPKT header's length, then the rest.
        let mut head = [0u8; 4];
        tcp.read_exact(&mut head).await.unwrap();
        let length = usize::from(u16::from_be_bytes([head[2], head[3]]));
        let mut request = head.to_vec();
        request.resize(length, 0);
        tcp.read_exact(&mut request[4..]).await.unwrap();
        let request = decode::<X224<nego::ConnectionRequest>>(&request).unwrap().0;
        assert!(request.protocol.contains(nego::SecurityProtocol::HYBRID));
        let confirm = encode_vec(&X224(nego::ConnectionConfirm::Response {
            flags: nego::ResponseFlags::EXTENDED_CLIENT_DATA_SUPPORTED,
            protocol: nego::SecurityProtocol::HYBRID,
        }))
        .unwrap();
        tcp.write_all(&confirm).await.unwrap();
        let error = match acceptor.accept(&mut tcp).await {
            Ok(_) => "the handshake completed".to_owned(),
            Err(e) => e.to_string(),
        };
        let mut rest = Vec::new();
        let _ = tcp.read_to_end(&mut rest).await;
        (error, rest)
    });
    (port, der, server)
}

/// The fetch answers the certificate's SHA-256 (the pin a target's `cert_sha256` takes), subject,
/// issuer and validity, and refuses it: the handshake fails, and nothing follows it.
#[tokio::test]
async fn fetch_reads_an_rdp_hosts_certificate() {
    let (port, der, server) = rdp_server().await;
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let client = tcp.local_addr().unwrap();
    let presented = crate::rdp::connect::fetch_certificate(tcp, client, "127.0.0.1", port)
        .await
        .unwrap();
    assert_eq!(presented, der);
    let fetched = certificate(&presented).unwrap();
    let HostIdentity::RdpCertificate {
        sha256,
        subject,
        issuer,
        not_before,
        not_after,
    } = fetched
    else {
        panic!("not a certificate: {fetched:?}");
    };
    assert_eq!(sha256, salsa_ipc::hex(&Sha256::digest(&der)));
    assert_eq!(sha256.len(), 64);
    assert!(issuer.contains("CN=RDP test CA"), "{issuer}");
    assert!(!subject.is_empty() && subject != issuer, "{subject}");
    let before = salsa_ipc::time::parse_rfc3339(&not_before).expect("an RFC 3339 time");
    let after = salsa_ipc::time::parse_rfc3339(&not_after).expect("an RFC 3339 time");
    assert!(before < after, "{not_before} .. {not_after}");
    let (error, rest) = server.await.unwrap();
    assert_ne!(error, "the handshake completed");
    assert!(
        rest.is_empty(),
        "the server got {} bytes after the refusal",
        rest.len()
    );
}

/// A certificate that doesn't parse is named by its SHA-256.
#[test]
fn certificate_that_does_not_parse() {
    let (code, message) = certificate(b"not DER").unwrap_err();
    assert_eq!(code, FailCode::TargetProtocol);
    assert!(
        message.contains(&salsa_ipc::hex(&Sha256::digest(b"not DER"))),
        "{message}"
    );
}
