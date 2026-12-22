//! `salsa-dev testenv wsproxy`: a stand-in for a sandbox host's HTTPS front,
//! such as E2B's. It serves TLS with a fresh self-signed certificate, reads each request's head (at
//! most 16 KiB), and without every required header with exactly its value answers `403 Forbidden`
//! and closes. Otherwise it connects to its `--to` and forwards the head and then both directions'
//! bytes untouched, so the real WebSocket server behind it (websockify, websocat) answers.
//!
//! Its log has a JSON line per request, `{"at", "path", "headers", "protocol", "status"}` (the
//! header names, lowercase and sorted; `Sec-WebSocket-Protocol` or null; 403 or the inner server's
//! status), and one per closed connection, `{"at", "bytes_up", "bytes_down"}`. Never a header's
//! value.
//!
//! [`WsProxy::drop_connections`] (the testenv's SIGUSR1) closes every connection it relays at
//! once, with no TLS close_notify and no WebSocket Close, as a sandbox paused by its provider
//! loses its traffic; it keeps listening. It logs
//! `{"at", "dropped"}` with the count, and `{"at", "dropped": true}` in place of each one's
//! closing line.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde_json::json;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The longest request head it reads.
pub const MAX_HEAD: usize = 16 * 1024;

/// What it answers a request without its headers.
pub const FORBIDDEN: &[u8] =
    b"HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\nContent-Length: 23\r\nConnection: close\r\n\r\nmissing or wrong header";

/// A running front.
pub struct WsProxy {
    pub addr: SocketAddr,
    /// The certificate's SHA-256, lowercase hex.
    pub cert_sha256: String,
    pub log_file: PathBuf,
    pub dir: tempfile::TempDir,
    /// Raised by each drop: every relay ends when it changes.
    drops: tokio::sync::watch::Sender<u64>,
    log: Log,
}

impl WsProxy {
    /// `{"port", "addr", "cert_sha256", "log_file", "pid", "dir"}`.
    pub fn info_json(&self) -> serde_json::Value {
        json!({
            "port": self.addr.port(),
            "addr": self.addr.to_string(),
            "cert_sha256": self.cert_sha256,
            "log_file": self.log_file,
            "pid": std::process::id(),
            "dir": self.dir.path(),
        })
    }

    /// Closes every connection it relays now, abruptly; new ones are relayed as before. How many
    /// it closed.
    pub fn drop_connections(&self) -> usize {
        let count = self.drops.receiver_count().saturating_sub(1);
        self.drops.send_modify(|n| *n += 1);
        self.log.line(json!({"at": at(), "dropped": count}));
        count
    }
}

/// The time now, for the log.
pub(crate) fn at() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!(
        "{}.{:03}",
        salsa_ipc::time::rfc3339(now.as_secs() as i64).trim_end_matches('Z'),
        now.subsec_millis()
    ) + "Z"
}

/// The log, one JSON line at a time.
#[derive(Clone)]
pub(crate) struct Log(pub(crate) Arc<Mutex<std::fs::File>>);

impl Log {
    pub(crate) fn line(&self, value: serde_json::Value) {
        let mut file = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let _ = crate::write_line(&mut *file, value);
    }
}

/// A stand-in's TLS: a fresh self-signed certificate named `common_name`, for localhost, 127.0.0.1
/// and `addr`'s address; and the certificate's SHA-256, lowercase hex.
pub(crate) fn tls(
    addr: &SocketAddr,
    common_name: &str,
) -> Result<(tokio_rustls::TlsAcceptor, String)> {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
    let mut names = vec!["localhost".to_owned(), "127.0.0.1".to_owned()];
    if !addr.ip().is_unspecified() && !names.contains(&addr.ip().to_string()) {
        names.push(addr.ip().to_string());
    }
    let mut params = rcgen::CertificateParams::new(names)?;
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, common_name);
    let cert = params.self_signed(&key)?;
    let digest = <sha2::Sha256 as sha2::Digest>::digest(cert.der());
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(cert.der().to_vec())],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
        )?;
    Ok((
        tokio_rustls::TlsAcceptor::from(Arc::new(config)),
        salsa_ipc::hex(&digest),
    ))
}

/// Starts a front on `listen` for the server at `to`, wanting `required` (name, value) headers.
pub async fn start(
    listen: SocketAddr,
    to: String,
    required: Vec<(String, String)>,
) -> Result<WsProxy> {
    let listener = TcpListener::bind(listen)
        .await
        .with_context(|| format!("listening on {listen}"))?;
    let addr = listener.local_addr()?;
    let (acceptor, cert_sha256) = tls(&addr, "salsa-dev testenv wsproxy")?;
    let dir = tempfile::Builder::new()
        .prefix("salsa-wsproxy-")
        .tempdir()
        .context("its directory")?;
    let log_file = dir.path().join("wsproxy.log");
    let log = Log(Arc::new(Mutex::new(std::fs::File::create(&log_file)?)));
    let required = Arc::new(required);
    // Its own receiver keeps the channel open; each relay holds another.
    let (drops, kept) = tokio::sync::watch::channel(0u64);
    let accepting = log.clone();
    tokio::spawn(async move {
        let log = accepting;
        while let Ok((tcp, _)) = listener.accept().await {
            let (acceptor, to, required, log, mut dropped) = (
                acceptor.clone(),
                to.clone(),
                required.clone(),
                log.clone(),
                kept.clone(),
            );
            dropped.mark_unchanged();
            tokio::spawn(async move {
                if let Ok(tls) = acceptor.accept(tcp).await {
                    serve(tls, &to, &required, &log, dropped).await;
                }
            });
        }
    });
    Ok(WsProxy {
        addr,
        cert_sha256,
        log_file,
        dir,
        drops,
        log,
    })
}

/// The head's lines: the request line, then (lowercase name, value) pairs.
pub(crate) fn parse_head(head: &str) -> (String, Vec<(String, String)>) {
    let mut lines = head.split("\r\n");
    let request = lines.next().unwrap_or_default().to_owned();
    let headers = lines
        .filter_map(|l| {
            let (n, v) = l.split_once(':')?;
            Some((n.trim().to_ascii_lowercase(), v.trim().to_owned()))
        })
        .collect();
    (request, headers)
}

/// One connection: the head, the check, then the relay.
async fn serve<S>(
    mut client: S,
    to: &str,
    required: &[(String, String)],
    log: &Log,
    mut dropped: tokio::sync::watch::Receiver<u64>,
) where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut buf = Vec::with_capacity(2048);
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > MAX_HEAD {
            return;
        }
        let mut chunk = [0u8; 2048];
        match client.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let (request, headers) = parse_head(&head);
    let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
    let mut names: Vec<String> = headers.iter().map(|(n, _)| n.clone()).collect();
    names.sort();
    names.dedup();
    let protocol = headers
        .iter()
        .find(|(n, _)| n == "sec-websocket-protocol")
        .map(|(_, v)| v.clone());
    let allowed = required.iter().all(|(name, value)| {
        headers
            .iter()
            .any(|(n, v)| n.eq_ignore_ascii_case(name) && v == value)
    });
    let entry = |status: u16| json!({"at": at(), "path": path, "headers": names, "protocol": protocol, "status": status});
    if !allowed {
        let _ = client.write_all(FORBIDDEN).await;
        let _ = client.shutdown().await;
        log.line(entry(403));
        return;
    }
    let Ok(mut inner) = TcpStream::connect(to).await else {
        let _ = client
            .write_all(
                b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
        log.line(entry(502));
        return;
    };
    let _ = inner.set_nodelay(true);
    if inner.write_all(&buf).await.is_err() {
        return;
    }
    // The inner server's status line, forwarded as it comes, for the log.
    let mut answer = Vec::new();
    let status = loop {
        if let Some(i) = answer.windows(2).position(|w| w == b"\r\n") {
            let line = String::from_utf8_lossy(&answer[..i]).into_owned();
            break line
                .split(' ')
                .nth(1)
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(0);
        }
        let mut chunk = [0u8; 2048];
        match inner.read(&mut chunk).await {
            Ok(0) | Err(_) => {
                log.line(entry(0));
                return;
            }
            Ok(n) => answer.extend_from_slice(&chunk[..n]),
        }
    };
    log.line(entry(status));
    let mut up = buf.len() as u64;
    let mut down = answer.len() as u64;
    if client.write_all(&answer).await.is_ok() {
        tokio::select! {
            relayed = tokio::io::copy_bidirectional(&mut client, &mut inner) => {
                if let Ok((u, d)) = relayed {
                    up += u;
                    down += d;
                }
            }
            // Dropped: both ends go with no goodbye, as a paused sandbox's do.
            _ = dropped.changed() => {
                log.line(json!({"at": at(), "dropped": true}));
                return;
            }
        }
    }
    log.line(json!({"at": at(), "bytes_up": up, "bytes_down": down}));
}
