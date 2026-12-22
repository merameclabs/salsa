//! The adapter's KDC client: it answers sspi's `NetworkRequest`s during a
//! Kerberos CredSSP, over sockets the dialer connects to the target's KDC (`DialRequest::Kdc`).
//!
//! - **Only the target's KDC.** A request whose URL isn't the target's `kdc` (sspi asks another
//!   realm's KDC for a referral) is refused without a dial, as is any scheme but `tcp` and
//!   `https`. The adapter never names an address: the dialer reads the KDC from the inventory.
//! - **Bounded:** at most [`MAX_KDC_REQUESTS`] a login, each one exchange on a fresh socket within
//!   [`KDC_EXCHANGE_TIMEOUT`] (the dial included), and a reply of at most [`MAX_KDC_REPLY`] bytes.
//! - **tcp:** sspi's bytes as they are (it has already prefixed their length); the reply's 4-byte
//!   big-endian length and that many bytes come back, prefix included.
//! - **https (MS-KKDCP):** TLS 1.2 or 1.3 accepting only the certificate whose DER hashes to the
//!   KDC proxy's pin, before any byte of the request; then one `POST` with `Content-Length`, and
//!   a `200` answer whose `Content-Length` body goes back to sspi.
//! - It sends nothing but sspi's bytes, and logs only sizes, the URL and times.

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ironrdp_connector::sspi::generator::NetworkRequest;
use salsa_ipc::FailCode;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::connect::{PinVerifier, tls_config};
use crate::{Failure, fail};

/// The most KDC requests one login makes (sspi makes 3: AS-REQ, AS-REQ with pre-authentication,
/// TGS-REQ).
pub const MAX_KDC_REQUESTS: u32 = 8;
/// How long one exchange may take, its dial included, a pause of the whole VM not counted.
pub const KDC_EXCHANGE_TIMEOUT: Duration = Duration::from_secs(10);
/// The largest reply taken, in bytes.
pub const MAX_KDC_REPLY: usize = 262_144;
/// The longest HTTP response head a KDC proxy may send before its body.
const MAX_HTTP_HEAD: usize = 16 * 1024;

/// Connects to the target's KDC: the dialer's `Kdc`, or a test's.
pub trait DialKdc {
    type Stream: AsyncRead + AsyncWrite + Unpin + Send;
    fn dial_kdc(&mut self) -> impl Future<Output = Result<Self::Stream, Failure>> + Send;
}

/// The target's KDC, from its `kdc`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kdc {
    /// As the inventory stores it, which is how sspi's requests name it.
    pub url: String,
    /// A KDC proxy (MS-KKDCP) with the pin of its certificate; `None` for a KDC over TCP.
    pub proxy: Option<Proxy>,
}

/// A KDC proxy's address, path and pin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proxy {
    pub host: String,
    pub port: u16,
    pub path: String,
    pub pin: [u8; 32],
}

impl Kdc {
    /// The KDC `url` names, with `pin` for an https one: `None` if `url` isn't `tcp://HOST[:PORT]`
    /// or `https://HOST[:PORT]/PATH`, or an https one has no pin.
    pub fn new(url: &str, pin: Option<[u8; 32]>) -> Option<Self> {
        let parsed = url::Url::parse(url).ok()?;
        let proxy = match parsed.scheme() {
            "tcp" => None,
            "https" => Some(Proxy {
                host: parsed.host_str()?.to_owned(),
                port: parsed.port().unwrap_or(443),
                path: parsed.path().to_owned(),
                pin: pin?,
            }),
            _ => return None,
        };
        Some(Self {
            url: url.to_owned(),
            proxy,
        })
    }
}

/// sspi's network client for one login.
pub struct KdcClient<D> {
    kdc: Kdc,
    dialer: D,
    /// The requests sent, for the login's report.
    requests: u32,
    /// The first failure, which the login reports in place of sspi's account of it.
    failure: Option<Failure>,
}

impl<D: DialKdc> KdcClient<D> {
    pub fn new(kdc: Kdc, dialer: D) -> Self {
        Self {
            kdc,
            dialer,
            requests: 0,
            failure: None,
        }
    }

    /// The requests sent, for the login's report.
    pub fn requests(&self) -> u32 {
        self.requests
    }

    /// The first request that failed here, with its code: why the login failed, when it did.
    pub fn take_failure(&mut self) -> Option<Failure> {
        self.failure.take()
    }

    /// One request's answer. A failure is kept for [`KdcClient::take_failure`], and sspi hears
    /// it as an error.
    pub async fn send(&mut self, request: &NetworkRequest) -> Result<Vec<u8>, Failure> {
        let result = self.exchange(request).await;
        if let Err(failure) = &result
            && self.failure.is_none()
        {
            self.failure = Some(failure.clone());
        }
        result
    }

    async fn exchange(&mut self, request: &NetworkRequest) -> Result<Vec<u8>, Failure> {
        let url = request.url.as_str();
        if url != self.kdc.url {
            return Err(fail(
                FailCode::TargetDenied,
                format!(
                    "Kerberos asked for the KDC {url}, which isn't the target's ({}): a target logs \
                     in through its own realm's KDC alone",
                    self.kdc.url
                ),
            ));
        }
        if self.requests >= MAX_KDC_REQUESTS {
            return Err(fail(
                FailCode::TargetProtocol,
                format!(
                    "Kerberos made more than {MAX_KDC_REQUESTS} requests of the KDC {url} for one \
                     login"
                ),
            ));
        }
        self.requests += 1;
        let started = Instant::now();
        let exchange = async {
            let stream = self.dialer.dial_kdc().await?;
            match &self.kdc.proxy {
                None => tcp_exchange(stream, &request.data, url).await,
                Some(proxy) => proxy_exchange(stream, proxy, &request.data, url).await,
            }
        };
        let reply = match crate::pause::timeout(KDC_EXCHANGE_TIMEOUT, exchange).await {
            Ok(reply) => reply?,
            Err(_) => {
                return Err(fail(
                    FailCode::TargetUnreachable,
                    format!(
                        "the KDC {url} didn't answer within {} s",
                        KDC_EXCHANGE_TIMEOUT.as_secs()
                    ),
                ));
            }
        };
        tracing::debug!(
            kdc = %url,
            sent = request.data.len(),
            received = reply.len(),
            ms = started.elapsed().as_millis() as u64,
            "kdc exchange"
        );
        Ok(reply)
    }
}

fn unreachable(url: &str, what: impl std::fmt::Display) -> Failure {
    fail(
        FailCode::TargetUnreachable,
        format!("the KDC {url}: {what}"),
    )
}

fn too_large(url: &str, n: usize) -> Failure {
    fail(
        FailCode::TargetProtocol,
        format!("the KDC {url} answered {n} bytes, more than {MAX_KDC_REPLY}"),
    )
}

/// A KDC over TCP (RFC 4120 §7.2.2): `data` as sspi framed it; the reply with its prefix.
async fn tcp_exchange<S>(mut stream: S, data: &[u8], url: &str) -> Result<Vec<u8>, Failure>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    stream
        .write_all(data)
        .await
        .map_err(|e| unreachable(url, e))?;
    stream.flush().await.map_err(|e| unreachable(url, e))?;
    let mut prefix = [0u8; 4];
    stream
        .read_exact(&mut prefix)
        .await
        .map_err(|e| unreachable(url, format!("reading its answer: {e}")))?;
    let n = u32::from_be_bytes(prefix) as usize;
    if n > MAX_KDC_REPLY {
        return Err(too_large(url, n));
    }
    let mut reply = Vec::with_capacity(4 + n);
    reply.extend_from_slice(&prefix);
    reply.resize(4 + n, 0);
    stream
        .read_exact(&mut reply[4..])
        .await
        .map_err(|e| unreachable(url, format!("reading its answer: {e}")))?;
    Ok(reply)
}

/// A KDC proxy (MS-KKDCP): TLS with the pin, then one POST of sspi's `KDC-PROXY-MESSAGE`.
async fn proxy_exchange<S>(
    stream: S,
    proxy: &Proxy,
    data: &[u8],
    url: &str,
) -> Result<Vec<u8>, Failure>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let verifier = PinVerifier::new(proxy.pin);
    let config = tls_config(verifier.clone())?;
    // SNI is the host when it is a DNS name; an address has none.
    let name = rustls::pki_types::ServerName::try_from(proxy.host.clone())
        .map_err(|e| fail(FailCode::Internal, format!("the KDC proxy's host: {e}")))?;
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let mut tls = match connector.connect(name, stream).await {
        Ok(tls) => tls,
        Err(e) => {
            return Err(match verifier.presented() {
                Some(presented) if presented != proxy.pin => {
                    tracing::warn!(
                        kdc = %url,
                        presented = %salsa_ipc::hex(&presented),
                        "the KDC proxy's certificate isn't its pin"
                    );
                    fail(
                        FailCode::CertificateMismatch,
                        format!(
                            "the KDC proxy {url}'s certificate isn't the target's pin: its \
                             SHA-256 is {}",
                            salsa_ipc::hex(&presented)
                        ),
                    )
                }
                _ => unreachable(url, format!("the TLS handshake: {e}")),
            });
        }
    };
    let host = if proxy.port == 443 {
        bracketed(&proxy.host)
    } else {
        format!("{}:{}", bracketed(&proxy.host), proxy.port)
    };
    let head = format!(
        "POST {} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/kerberos\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        proxy.path,
        data.len()
    );
    let mut request = Vec::with_capacity(head.len() + data.len());
    request.extend_from_slice(head.as_bytes());
    request.extend_from_slice(data);
    tls.write_all(&request)
        .await
        .map_err(|e| unreachable(url, e))?;
    tls.flush().await.map_err(|e| unreachable(url, e))?;
    read_http_response(&mut tls, url).await
}

fn bracketed(host: &str) -> String {
    if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    }
}

/// A `200` response's `Content-Length` body, at most [`MAX_KDC_REPLY`] bytes.
async fn read_http_response<S>(stream: &mut S, url: &str) -> Result<Vec<u8>, Failure>
where
    S: AsyncRead + Unpin,
{
    let mut buf = Vec::with_capacity(1024);
    let head_end = loop {
        if let Some(i) = memchr::memmem::find(&buf, b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > MAX_HTTP_HEAD {
            return Err(fail(
                FailCode::TargetProtocol,
                format!("the KDC proxy {url}'s answer has no end to its head"),
            ));
        }
        let mut chunk = [0u8; 4096];
        let n = stream
            .read(&mut chunk)
            .await
            .map_err(|e| unreachable(url, format!("reading its answer: {e}")))?;
        if n == 0 {
            return Err(unreachable(
                url,
                "it closed the connection without an answer",
            ));
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let status = status_line
        .strip_prefix("HTTP/1.1 ")
        .or_else(|| status_line.strip_prefix("HTTP/1.0 "))
        .and_then(|rest| rest.get(..3))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| {
            fail(
                FailCode::TargetProtocol,
                format!("the KDC proxy {url}'s answer isn't HTTP"),
            )
        })?;
    if status != 200 {
        return Err(unreachable(url, format!("the KDC proxy answered {status}")));
    }
    let mut length = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim();
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse::<usize>().ok();
            } else if name.eq_ignore_ascii_case("transfer-encoding") {
                return Err(fail(
                    FailCode::TargetProtocol,
                    format!("the KDC proxy {url} sent a body without a Content-Length"),
                ));
            }
        }
    }
    let Some(length) = length else {
        return Err(fail(
            FailCode::TargetProtocol,
            format!("the KDC proxy {url}'s answer has no Content-Length"),
        ));
    };
    if length > MAX_KDC_REPLY {
        return Err(too_large(url, length));
    }
    let mut body = buf.split_off(head_end);
    body.truncate(length);
    let have = body.len();
    body.resize(length, 0);
    stream
        .read_exact(&mut body[have..])
        .await
        .map_err(|e| unreachable(url, format!("reading its answer: {e}")))?;
    Ok(body)
}

#[cfg(test)]
#[path = "kdc_tests.rs"]
pub(crate) mod tests;
