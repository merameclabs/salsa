//! The IdP client: HTTPS only (but for a webhook's receiver on a loopback host,
//! [`HyperClient::post_signed`]), through hyper's http1 client over
//! tokio-rustls with ring, trusting webpki-roots plus `[oidc] ca_file`. Each request has 10 s,
//! a response body may be at most 1 MiB, and redirects aren't followed.
//!
//! The edge's webhook witnesses use the same transport to POST anchors as JSON
//! ([`HyperClient::post_json`]), with their own `ca_file`.
//!
//! The edge's ACME client gets its certificate with it too (`HyperClient::jose`), trusting its own
//! `--acme-ca-file`.
//!
//! These connections aren't target connections: they don't go through the dialer.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use rustls::ClientConfig;
use rustls::pki_types::{CertificateDer, ServerName};
use tokio_rustls::TlsConnector;
use url::Url;
use zeroize::Zeroizing;

/// How long one request may take, connecting included.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// The largest response body the client reads.
pub const MAX_BODY: usize = 1024 * 1024;

/// A request to the IdP.
pub struct Request {
    /// `GET` without a body, or `POST` with a form.
    pub post: Option<Form>,
    pub url: Url,
}

/// A form body, and its `Authorization` header. Both are zeroized on drop.
pub struct Form {
    pub body: Zeroizing<String>,
    pub authorization: Zeroizing<String>,
}

/// The IdP's answer. The body is zeroized on drop: a token response holds tokens.
pub struct Response {
    pub status: u16,
    pub body: Zeroizing<Vec<u8>>,
}

/// An answer with its headers, which ACME reads (`Replay-Nonce`, `Location`, `Retry-After`).
pub struct Answer {
    pub status: u16,
    pub headers: hyper::HeaderMap,
    pub body: Vec<u8>,
}

/// What a request sends.
enum Payload<'a> {
    /// A `GET`.
    None,
    /// A `POST` of a form.
    Form(&'a Form),
    /// A `POST` of JSON.
    Json(&'a [u8]),
    /// A `POST` of JSON with headers of its own (a webhook's signature).
    Signed(&'a [u8], &'a [(&'static str, String)]),
    /// A `POST` of a JWS (ACME, RFC 8555).
    Jose(&'a [u8]),
}

/// Sends requests to the IdP: [`HyperClient`], or a test's fake.
pub trait Http: Send + Sync {
    fn send(
        &self,
        request: Request,
    ) -> Pin<Box<dyn Future<Output = Result<Response, String>> + Send + '_>>;
}

/// TLS for HTTP/1.1 (ALPN `http/1.1`) that trusts webpki-roots and `extra_roots`.
pub fn tls_connector(extra_roots: &[CertificateDer<'static>]) -> anyhow::Result<TlsConnector> {
    let mut config = tls_client_config(extra_roots)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsConnector::from(Arc::new(config)))
}

/// TLS that trusts webpki-roots and `extra_roots`, with no ALPN: for a protocol that has none, as
/// SMTP.
pub fn tls_client_config(extra_roots: &[CertificateDer<'static>]) -> anyhow::Result<ClientConfig> {
    let mut roots =
        rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    for cert in extra_roots {
        roots.add(cert.clone())?;
    }
    Ok(
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}

/// The real client.
pub struct HyperClient {
    tls: TlsConnector,
    user_agent: String,
}

impl HyperClient {
    /// A client that trusts webpki-roots and `extra_roots`, and says `salsa/VERSION`.
    pub fn new(extra_roots: &[CertificateDer<'static>], version: &str) -> anyhow::Result<Self> {
        Ok(Self {
            tls: tls_connector(extra_roots)?,
            user_agent: format!("salsa/{version}"),
        })
    }

    /// POSTs `body` to `url` as `application/json`, within `timeout`, connecting included: the
    /// status and body of the answer, whatever its status.
    pub async fn post_json(
        &self,
        url: &Url,
        body: &[u8],
        timeout: Duration,
    ) -> Result<Response, String> {
        match tokio::time::timeout(timeout, self.exchange(url, Payload::Json(body))).await {
            Ok(result) => result.map(Response::from),
            Err(_) => Err(format!("no answer within {} s", timeout.as_secs())),
        }
    }

    /// As [`Self::post_json`], with `headers` too, to an `http:` URL of a loopback host as well: a
    /// webhook's receiver.
    pub async fn post_signed(
        &self,
        url: &Url,
        body: &[u8],
        headers: &[(&'static str, String)],
        timeout: Duration,
    ) -> Result<u16, String> {
        let sent = self.exchange(url, Payload::Signed(body, headers));
        match tokio::time::timeout(timeout, sent).await {
            Ok(result) => result.map(|answer| answer.status),
            Err(_) => Err(format!("no answer within {} s", timeout.as_secs())),
        }
    }

    /// POSTs the JWS `body` to `url` as `application/jose+json`, or GETs `url` without one
    /// (ACME's directory and nonces), within `timeout`, connecting included: the answer whatever
    /// its status, with its headers.
    pub async fn jose(
        &self,
        url: &Url,
        body: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<Answer, String> {
        let payload = body.map_or(Payload::None, Payload::Jose);
        match tokio::time::timeout(timeout, self.exchange(url, payload)).await {
            Ok(result) => result,
            Err(_) => Err(format!(
                "{url} didn't answer within {} s",
                timeout.as_secs()
            )),
        }
    }

    async fn request(&self, request: Request) -> Result<Response, String> {
        let payload = match &request.post {
            None => Payload::None,
            Some(form) => Payload::Form(form),
        };
        self.exchange(&request.url, payload)
            .await
            .map(Response::from)
    }

    async fn exchange(&self, url: &Url, payload: Payload<'_>) -> Result<Answer, String> {
        let clear = url.scheme() == "http"
            && matches!(payload, Payload::Signed(..))
            && match url.host() {
                Some(url::Host::Domain(d)) => d == "localhost",
                Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                None => false,
            };
        if url.scheme() != "https" && !clear {
            return Err(format!("{url} isn't an https URL"));
        }
        let (host, server_name) = match url.host() {
            Some(url::Host::Domain(d)) => (
                d.to_owned(),
                ServerName::try_from(d.to_owned()).map_err(|e| e.to_string())?,
            ),
            Some(url::Host::Ipv4(ip)) => {
                (ip.to_string(), ServerName::from(std::net::IpAddr::V4(ip)))
            }
            Some(url::Host::Ipv6(ip)) => {
                (ip.to_string(), ServerName::from(std::net::IpAddr::V6(ip)))
            }
            None => return Err(format!("{url} has no host")),
        };
        let port = url.port_or_known_default().unwrap_or(443);
        let tcp = tokio::net::TcpStream::connect((host.as_str(), port))
            .await
            .map_err(|e| format!("connecting to {host}:{port}: {e}"))?;
        let _ = tcp.set_nodelay(true);
        let http = |e: hyper::Error| format!("HTTP with {host}:{port}: {e}");
        let (mut sender, conn) = if clear {
            let (sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp))
                .await
                .map_err(http)?;
            (sender, tokio::spawn(async move { drop(conn.await) }))
        } else {
            let tls = self
                .tls
                .connect(server_name, tcp)
                .await
                .map_err(|e| format!("TLS with {host}:{port}: {e}"))?;
            let (sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
                .await
                .map_err(http)?;
            (sender, tokio::spawn(async move { drop(conn.await) }))
        };
        let authority = match url.port() {
            Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
            None => url.host_str().unwrap_or_default().to_owned(),
        };
        let path = match url.query() {
            Some(q) => format!("{}?{q}", url.path()),
            None => url.path().to_owned(),
        };
        // ACME's certificate is a PEM chain, and its errors problem documents.
        let accept = match payload {
            Payload::Jose(_) => "application/pem-certificate-chain, application/json, */*",
            _ => "application/json",
        };
        let builder = hyper::Request::builder()
            .uri(path)
            .header(hyper::header::HOST, authority)
            .header(hyper::header::USER_AGENT, &self.user_agent)
            .header(hyper::header::ACCEPT, accept);
        let req = match payload {
            Payload::None => builder
                .method(hyper::Method::GET)
                .body(Full::new(Bytes::new())),
            Payload::Form(form) => builder
                .method(hyper::Method::POST)
                .header(
                    hyper::header::CONTENT_TYPE,
                    "application/x-www-form-urlencoded",
                )
                .header(hyper::header::AUTHORIZATION, form.authorization.as_str())
                .body(Full::new(Bytes::copy_from_slice(form.body.as_bytes()))),
            Payload::Json(body) => builder
                .method(hyper::Method::POST)
                .header(hyper::header::CONTENT_TYPE, "application/json")
                .body(Full::new(Bytes::copy_from_slice(body))),
            Payload::Signed(body, headers) => headers
                .iter()
                .fold(builder, |b, (name, value)| b.header(*name, value))
                .method(hyper::Method::POST)
                .header(hyper::header::CONTENT_TYPE, "application/json")
                .body(Full::new(Bytes::copy_from_slice(body))),
            Payload::Jose(body) => builder
                .method(hyper::Method::POST)
                .header(hyper::header::CONTENT_TYPE, "application/jose+json")
                .body(Full::new(Bytes::copy_from_slice(body))),
        }
        .map_err(|e| e.to_string())?;
        let response = sender
            .send_request(req)
            .await
            .map_err(|e| format!("HTTP with {host}:{port}: {e}"))?;
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = Limited::new(response.into_body(), MAX_BODY)
            .collect()
            .await
            .map_err(|e| format!("reading the response from {host}:{port}: {e}"))?
            .to_bytes();
        conn.abort();
        Ok(Answer {
            status,
            headers,
            body: body.to_vec(),
        })
    }
}

impl From<Answer> for Response {
    fn from(answer: Answer) -> Self {
        Self {
            status: answer.status,
            body: Zeroizing::new(answer.body),
        }
    }
}

impl Http for HyperClient {
    fn send(
        &self,
        request: Request,
    ) -> Pin<Box<dyn Future<Output = Result<Response, String>> + Send + '_>> {
        Box::pin(async move {
            match tokio::time::timeout(REQUEST_TIMEOUT, self.request(request)).await {
                Ok(result) => result,
                Err(_) => Err(format!(
                    "the IdP didn't answer within {} s",
                    REQUEST_TIMEOUT.as_secs()
                )),
            }
        })
    }
}
