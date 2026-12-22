//! A run's requests to its LLM provider (Agents in the app), only through the dialer's egress: the edge
//! names the provider, and the dialer connects to the address the inventory gives it, by the
//! targets' destination policy. TLS (the web PKI's roots, and the provider's own CA certificates
//! beside them) and HTTP/1.1 run here, one request per connection, with `Connection: close`.
//!
//! - **The key** is read from the keys process for each request, put in its header marked
//!   sensitive, and dropped with the request: no answer, log line, event or recording holds it,
//!   and the runner never sees it.
//! - **The answer:** its status, its `retry-after` and its body, read until its end or
//!   [`MAX_ANSWER`] bytes, within [`PROVIDER_TIMEOUT`] in all; or the [`Trouble`] that kept it
//!   from coming, which says whether asking again may help (a connection that failed, a timeout)
//!   or can't (the dialer's policy, a TLS certificate, an answer too large).

use std::time::Duration;

use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::header::{AUTHORIZATION, CONNECTION, CONTENT_TYPE, HOST, HeaderValue, USER_AGENT};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use salsa_control::providers::{Provider, parse_base_url};
use salsa_ipc::Secret;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::oauth::cimd::Egress;

/// How long a whole request may take: the dial, TLS, and the model's whole answer.
pub(crate) const PROVIDER_TIMEOUT: Duration = Duration::from_secs(300);
/// The largest answer read.
pub(crate) const MAX_ANSWER: usize = 8 * 1024 * 1024;
/// The Messages API's version header.
pub(crate) const ANTHROPIC_VERSION: &str = "2023-06-01";
/// The Interactions API's revision header (`gemini`): the schema of steps the runner speaks.
pub(crate) const GEMINI_REVISION: &str = "2026-05-20";

/// A request for the provider: the path after its base URL, its beta features, the body and its
/// media type (JSON's but for a clip to transcribe, [`crate::speech_api`]).
pub(crate) struct Request {
    pub(crate) path: String,
    pub(crate) betas: Vec<String>,
    pub(crate) body: Vec<u8>,
    pub(crate) content_type: String,
}

/// JSON's media type, a request's but a clip's.
pub(crate) const JSON: &str = "application/json";

/// A provider's answer: its status, how long it asks the client to wait before asking again (its
/// `retry-after`, in seconds), and its body.
#[derive(Debug)]
pub(crate) struct Answer {
    pub(crate) status: u16,
    pub(crate) retry_after: Option<Duration>,
    pub(crate) body: Vec<u8>,
}

/// Why no answer came: in words that never hold the key, and whether asking again may help.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Trouble {
    pub(crate) why: String,
    pub(crate) again: bool,
}

impl Trouble {
    /// Trouble that asking again may end: a connection that failed or broke, a timeout.
    fn passing(why: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            again: true,
        }
    }

    /// Trouble that asking again can't end.
    fn lasting(why: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            again: false,
        }
    }
}

/// Whether a provider's status is passing trouble, which asking again may end: a timeout (408), a
/// rate limit (429), a server's error (5xx, Anthropic's 529 `overloaded_error` among them). Any
/// other (400, 401, 403, 404…) asking again can't help.
pub(crate) fn passing(status: u16) -> bool {
    status == 408 || status == 429 || (500..=599).contains(&status)
}

/// A `retry-after` in seconds (`1`, `2.5`), the form the providers send; an HTTP date, or anything
/// else, is none. At most a day.
pub(crate) fn retry_after(value: &str) -> Option<Duration> {
    let seconds: f64 = value.trim().parse().ok()?;
    (seconds.is_finite() && seconds >= 0.0).then(|| Duration::from_secs_f64(seconds.min(86_400.0)))
}

/// Whether a runner's request names the path a provider of `kind` has, the one its runner uses:
/// for `anthropic`, `/v1/messages`, with an optional `?beta=true`; for `openai`, `/responses`
/// (its base URL ends `/v1`, as OpenAI's own tools take it); for `gemini`,
/// `/v1beta/interactions` (its base URL has no version, as Google's take it). No other path of
/// the provider's API (its files, its batches, its admin's) is a run's to ask for with the key.
pub(crate) fn valid_path(kind: &str, path: &str) -> bool {
    match kind {
        "openai" => path == "/responses",
        "gemini" => path == "/v1beta/interactions",
        _ => matches!(path, "/v1/messages" | "/v1/messages?beta=true"),
    }
}

/// Whether a beta feature's name is one: 1–64 of `a–z`, `0–9` and `-`.
pub(crate) fn valid_beta(beta: &str) -> bool {
    (1..=64).contains(&beta.len())
        && beta
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Sends `request` to `provider` with `key`: its answer, or why none came (a message that never
/// holds the key).
pub(crate) async fn send(
    egress: &dyn Egress,
    provider: &Provider,
    key: &Secret,
    request: Request,
    user_agent: &str,
) -> Result<Answer, Trouble> {
    match tokio::time::timeout(
        PROVIDER_TIMEOUT,
        exchange(egress, provider, key, request, user_agent),
    )
    .await
    {
        Ok(answered) => answered,
        Err(_) => Err(Trouble::passing(format!(
            "the provider gave no whole answer within {} s",
            PROVIDER_TIMEOUT.as_secs()
        ))),
    }
}

async fn exchange(
    egress: &dyn Egress,
    provider: &Provider,
    key: &Secret,
    request: Request,
    user_agent: &str,
) -> Result<Answer, Trouble> {
    let url = parse_base_url(&provider.settings.base_url).map_err(Trouble::lasting)?;
    let tcp = egress.provider(&provider.name).await.map_err(|r| {
        let why = format!(
            "the dialer refused the provider ({}): {}",
            r.reason, r.detail
        );
        // A dial that found no one, or no name, may find them later; the policy's no stands.
        if matches!(r.reason, "unreachable" | "unresolvable" | "rate_limited") {
            Trouble::passing(why)
        } else {
            Trouble::lasting(why)
        }
    })?;
    let kind = provider.settings.kind.as_str();
    // OpenAI's key is a bearer token; Anthropic's and Google's their own headers.
    let value = if kind == "openai" {
        Secret::new([b"Bearer ", key.expose()].concat())
    } else {
        Secret::new(key.expose().to_vec())
    };
    let mut key_header = HeaderValue::from_bytes(value.expose())
        .map_err(|_| Trouble::lasting("the provider's key isn't a header's value"))?;
    drop(value);
    key_header.set_sensitive(true);
    let mut builder = hyper::Request::post(format!("{}{}", url.path, request.path))
        .header(HOST, &url.authority)
        .header(CONTENT_TYPE, request.content_type.as_str())
        .header(USER_AGENT, user_agent)
        .header(CONNECTION, "close");
    builder = match kind {
        "openai" => builder.header(AUTHORIZATION, key_header),
        "gemini" => builder
            .header("x-goog-api-key", key_header)
            .header("api-revision", GEMINI_REVISION),
        _ => builder
            .header("x-api-key", key_header)
            .header("anthropic-version", ANTHROPIC_VERSION),
    };
    if !request.betas.is_empty() {
        builder = builder.header("anthropic-beta", request.betas.join(","));
    }
    let http = builder
        .body(Full::new(Bytes::from(request.body)))
        .map_err(|e| Trouble::lasting(format!("the request: {e}")))?;
    if url.tls {
        let roots = provider
            .settings
            .extra_roots()
            .map_err(|e| Trouble::lasting(format!("the provider's settings: {e}")))?;
        let tls = salsa_control::oidc::http::tls_connector(&roots)
            .map_err(|e| Trouble::lasting(format!("TLS: {e}")))?;
        let name = ServerName::try_from(url.host.clone())
            .map_err(|e| Trouble::lasting(format!("the provider's host: {e}")))?;
        let stream = tls.connect(name, tcp).await.map_err(|e| {
            let mut why = format!("TLS with {}:{}: {e}", url.host, url.port);
            if unknown_issuer(&e) {
                why.push_str(if roots.is_empty() {
                    ". If a private CA signed its certificate (a company's gateway), give the \
                     provider that CA's certificate: its CA certificates, under Agents, LLM \
                     providers (or salsa provider set --ca-file)"
                } else {
                    ". Its CA certificates don't hold the CA that signed it: give that CA's \
                     certificate in the provider's CA certificates"
                });
            }
            // rustls says a certificate's or a protocol's no as invalid data; a connection that
            // broke during the handshake is any other.
            if e.kind() == std::io::ErrorKind::InvalidData {
                Trouble::lasting(why)
            } else {
                Trouble::passing(why)
            }
        })?;
        over(stream, http).await
    } else {
        over(tcp, http).await
    }
}

/// Whether a TLS handshake's error is rustls's: no root that the peer's certificate chains to.
fn unknown_issuer(e: &std::io::Error) -> bool {
    e.get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
        .is_some_and(|r| {
            matches!(
                r,
                rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer)
            )
        })
}

async fn over<S>(stream: S, request: hyper::Request<Full<Bytes>>) -> Result<Answer, Trouble>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let broken =
        |e: hyper::Error| Trouble::passing(format!("no HTTP answer from the provider: {e}"));
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(broken)?;
    let conn = tokio::spawn(async move {
        let _ = conn.await;
    });
    let response = sender.send_request(request).await.map_err(broken)?;
    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get(hyper::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(retry_after);
    let mut body = response.into_body();
    let mut read = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame =
            frame.map_err(|e| Trouble::passing(format!("reading the provider's answer: {e}")))?;
        if let Some(data) = frame.data_ref() {
            read.extend_from_slice(data);
            if read.len() > MAX_ANSWER {
                conn.abort();
                return Err(Trouble::lasting(format!(
                    "the provider's answer is larger than {MAX_ANSWER} bytes"
                )));
            }
        }
    }
    conn.abort();
    Ok(Answer {
        status,
        retry_after,
        body: read,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::oauth::cimd::{Dialing, refused_for_tests};

    /// An egress that dials every provider at a loopback port.
    struct At(u16);

    impl Egress for At {
        fn dial<'a>(&'a self, _host: &'a str, _port: u16) -> Dialing<'a> {
            Box::pin(async { Err(refused_for_tests("not here")) })
        }

        fn provider<'a>(&'a self, _name: &'a str) -> Dialing<'a> {
            let port = self.0;
            Box::pin(async move {
                tokio::net::TcpStream::connect(("127.0.0.1", port))
                    .await
                    .map_err(|e| refused_for_tests(&e.to_string()))
            })
        }
    }

    /// A CA of the test's own, and a server certificate for localhost it signed: the CA's PEM,
    /// and the server's certificate and key.
    fn private_ca(name: &str) -> (String, rcgen::Certificate, rcgen::KeyPair) {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca.distinguished_name.push(rcgen::DnType::CommonName, name);
        let ca_cert = ca.self_signed(&ca_key).unwrap();
        let issuer = rcgen::Issuer::new(ca, ca_key);
        let key = rcgen::KeyPair::generate().unwrap();
        let leaf = rcgen::CertificateParams::new(vec!["localhost".to_owned()])
            .unwrap()
            .signed_by(&key, &issuer)
            .unwrap();
        (ca_cert.pem(), leaf, key)
    }

    /// A TLS server on loopback with `cert` that answers each request 200 `{"ok":true}`: its port.
    async fn gateway(cert: rcgen::Certificate, key: rcgen::KeyPair) -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into()),
        )
        .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let mut read = Vec::new();
                    let mut buf = [0u8; 4096];
                    // The head, then the body its Content-Length says.
                    loop {
                        let n = tls.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        read.extend_from_slice(&buf[..n]);
                        let text = String::from_utf8_lossy(&read).to_ascii_lowercase();
                        if let Some(end) = text.find("\r\n\r\n") {
                            let length = text
                                .lines()
                                .find_map(|l| l.strip_prefix("content-length:"))
                                .and_then(|v| v.trim().parse::<usize>().ok())
                                .unwrap_or(0);
                            if read.len() >= end + 4 + length {
                                break;
                            }
                        }
                    }
                    let body = br#"{"ok":true}"#;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = tls.write_all(head.as_bytes()).await;
                    let _ = tls.write_all(body).await;
                    let _ = tls.shutdown().await;
                });
            }
        });
        port
    }

    fn provider_at(port: u16, ca_certificates: String) -> Provider {
        Provider {
            name: "gateway".into(),
            settings: salsa_control::providers::Settings {
                kind: "anthropic".into(),
                model: "claude-sonnet-5-5".into(),
                base_url: format!("https://localhost:{port}/anthropic-api"),
                roles: Vec::new(),
                run_tokens: 1000,
                ca_certificates,
            },
            key_updated_at: 1,
            updated_at: 1,
        }
    }

    fn request() -> Request {
        Request {
            path: "/v1/messages".into(),
            betas: Vec::new(),
            body: br#"{"model":"claude-sonnet-5-5"}"#.to_vec(),
            content_type: JSON.into(),
        }
    }

    #[tokio::test]
    async fn a_provider_s_own_ca_is_trusted_for_it() {
        let (ca, cert, key) = private_ca("Gateway test CA");
        let port = gateway(cert, key).await;
        let egress = At(port);
        let key = Secret::new(b"sk-test-key".to_vec());
        // Without its CA, refused for good, the message naming the setting.
        let refused = send(
            &egress,
            &provider_at(port, String::new()),
            &key,
            request(),
            "t",
        )
        .await
        .unwrap_err();
        assert!(!refused.again, "{refused:?}");
        assert!(refused.why.contains("UnknownIssuer"), "{}", refused.why);
        assert!(
            refused.why.contains("its CA certificates"),
            "{}",
            refused.why
        );
        assert!(!refused.why.contains("sk-test-key"));
        // A CA that isn't the one that signed it: said so.
        let (other, _, _) = private_ca("Another test CA");
        let wrong = send(&egress, &provider_at(port, other), &key, request(), "t")
            .await
            .unwrap_err();
        assert!(
            wrong.why.contains("don't hold the CA that signed it"),
            "{}",
            wrong.why
        );
        // With it, served.
        let answer = send(&egress, &provider_at(port, ca), &key, request(), "t")
            .await
            .unwrap();
        assert_eq!(
            (answer.status, answer.body.as_slice()),
            (200, &br#"{"ok":true}"#[..])
        );
    }

    #[test]
    fn only_the_api_s_paths_and_betas_pass() {
        assert!(valid_path("anthropic", "/v1/messages"));
        assert!(valid_path("anthropic", "/v1/messages?beta=true"));
        // OpenAI's base URL ends /v1: its runner asks for the Responses API alone.
        assert!(valid_path("openai", "/responses"));
        // Gemini's base URL has no version: its runner asks for the Interactions API alone.
        assert!(valid_path("gemini", "/v1beta/interactions"));
        for bad in [
            "/v1/interactions",
            "/v1beta/interactions/int_1",
            "/v1beta/interactions?alt=sse",
            "/v1beta/models",
            "/v1/messages",
            "/responses",
        ] {
            assert!(!valid_path("gemini", bad), "{bad}");
        }
        for bad in [
            "/v1/responses",
            "/responses/x",
            "/responses?x=1",
            "/v1/messages",
            "/files",
        ] {
            assert!(!valid_path("openai", bad), "{bad}");
        }
        for bad in [
            "/v2/messages",
            "/v1/../admin",
            "/v1//x",
            "/v1/messages?x=1",
            "http://evil/v1/messages",
            "/v1/messages#f",
            // The Messages API's other paths, and the API's others: the runner uses none.
            "/v1/messages/batches",
            "/v1/messages/count_tokens",
            "/v1/files",
            "/v1/models?beta=true",
            "/v1/organizations/api_keys",
        ] {
            assert!(!valid_path("anthropic", bad), "{bad}");
        }
        assert!(valid_beta("context-management-2025-06-27"));
        assert!(!valid_beta("Bad Beta"));
        assert!(!valid_beta(""));
    }

    #[test]
    fn which_trouble_a_provider_is_asked_again_after() {
        for status in [408, 429, 500, 502, 503, 504, 529] {
            assert!(passing(status), "{status}");
        }
        for status in [200, 400, 401, 403, 404, 413, 422] {
            assert!(!passing(status), "{status}");
        }
        assert_eq!(retry_after("1"), Some(Duration::from_secs(1)));
        assert_eq!(retry_after(" 2.5 "), Some(Duration::from_millis(2500)));
        assert_eq!(retry_after("0"), Some(Duration::ZERO));
        assert_eq!(retry_after("999999"), Some(Duration::from_secs(86_400)));
        for none in [
            "",
            "-1",
            "soon",
            "Wed, 21 Oct 2026 07:28:00 GMT",
            "NaN",
            "inf",
        ] {
            assert_eq!(retry_after(none), None, "{none}");
        }
    }
}
