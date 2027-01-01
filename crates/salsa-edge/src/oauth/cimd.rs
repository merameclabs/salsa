//! Fetching Client ID Metadata Documents, only through the dialer's
//! egress: the edge's fd 6 carries one `Dial` at a time, and the dialer answers with a socket it
//! connected to an address it checked. Nothing else in the edge connects to a CIMD host.
//!
//! A fetch is HTTP/1.1 over TLS (the web PKI's roots and `[oauth] ca_file`'s), one `GET` of the
//! client ID's path with `Connection: close`, within [`CIMD_FETCH_TIMEOUT`] in all. It follows no
//! redirect, refuses any status but 200, any type but JSON and any encoding, and reads at most
//! [`CIMD_MAX_BYTES`] + 1 bytes of the body. There is no cache.

use std::future::Future;
use std::os::fd::OwnedFd;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Empty};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use rustls::pki_types::{CertificateDer, ServerName};
use salsa_control::oauth::cimd::{CIMD_MAX_BYTES, Document, check_document, redirect_host};
use salsa_control::oidc::http::tls_connector;
use salsa_ipc::egress::{EgressReply, EgressRequest};
use salsa_ipc::{Channel, IpcSocket};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use url::Url;

/// How long a whole fetch may take: the dial, TLS and the answer.
pub const CIMD_FETCH_TIMEOUT: Duration = Duration::from_secs(5);

/// Why a client's document couldn't be used: the `client refused` reason, and what went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refused {
    pub(crate) reason: &'static str,
    pub(crate) detail: String,
}

fn refused(reason: &'static str, detail: impl Into<String>) -> Refused {
    Refused {
        reason,
        detail: detail.into(),
    }
}

/// A refusal, for tests' egresses.
#[cfg(test)]
pub(crate) fn refused_for_tests(detail: &str) -> Refused {
    refused("unreachable", detail)
}

/// A future of a dial.
pub(crate) type Dialing<'a> = Pin<Box<dyn Future<Output = Result<TcpStream, Refused>> + Send + 'a>>;

/// Connections to CIMD hosts: the dialer's egress, or a test's.
pub(crate) trait Egress: Send + Sync {
    /// A connection to `host` (a name, or an IP literal without brackets) on `port`.
    fn dial<'a>(&'a self, host: &'a str, port: u16) -> Dialing<'a>;

    /// A connection to the model provider `name` (Agents in the app), whose address the dialer reads from
    /// the inventory. An egress that dials no providers refuses.
    fn provider<'a>(&'a self, name: &'a str) -> Dialing<'a> {
        let _ = name;
        Box::pin(async { Err(refused("denied", "this egress dials no providers")) })
    }

    /// A connection to a push subscription's endpoint, `host` on `port`: the dialer
    /// checks a push service the config lists as it checks a provider, and any other host as a
    /// CIMD host. An egress that dials no push services refuses.
    fn push<'a>(&'a self, host: &'a str, port: u16) -> Dialing<'a> {
        let _ = (host, port);
        Box::pin(async { Err(refused("denied", "this egress dials no push services")) })
    }

    /// A connection to a chat platform's host, `host` on `port`: the dialer
    /// checks the stand-in `[teams] bot_framework` names as it checks a provider, and any other
    /// host as a CIMD host. An egress that dials no chats refuses.
    fn chat<'a>(&'a self, host: &'a str, port: u16) -> Dialing<'a> {
        let _ = (host, port);
        Box::pin(async { Err(refused("denied", "this egress dials no chat hosts")) })
    }

    /// A connection to the mail server `[smtp]` names, whose address the
    /// dialer reads from its config. An egress that dials no mail server refuses.
    fn mail(&self) -> Dialing<'_> {
        Box::pin(async { Err(refused("denied", "this egress dials no mail server")) })
    }

    /// A connection to the node `name` of this instance, whose address the dialer
    /// reads from the store's `nodes`. An egress that dials no nodes refuses.
    fn node<'a>(&'a self, name: &'a str) -> Dialing<'a> {
        let _ = name;
        Box::pin(async { Err(refused("unreachable", "this egress dials no nodes")) })
    }
}

/// The edge's end of the egress channel (its fd 6). The hello is exchanged at the first dial:
/// the dialer gets its end only once it is ready, after the edge.
pub(crate) struct EgressChannel {
    link: Arc<tokio::sync::Mutex<Link>>,
}

struct Link {
    socket: IpcSocket,
    hello: bool,
}

impl EgressChannel {
    pub(crate) fn new(socket: IpcSocket) -> Self {
        Self {
            link: Arc::new(tokio::sync::Mutex::new(Link {
                socket,
                hello: false,
            })),
        }
    }
}

/// One exchange on the channel: a request for a connection (`Dial`, `Provider`, `Push`, `Chat`,
/// `Mail` or `Node`), then its reply.
async fn exchange(link: &mut Link, request: EgressRequest) -> Result<OwnedFd, Refused> {
    let broken = |e: salsa_ipc::IpcError| refused("unreachable", format!("the egress: {e}"));
    if !link.hello {
        link.socket.hello(Channel::Egress).await.map_err(broken)?;
        link.hello = true;
    }
    link.socket.send(&request).await.map_err(broken)?;
    match link
        .socket
        .recv_fds::<EgressReply>()
        .await
        .map_err(broken)?
    {
        Some((EgressReply::Dialed { .. }, mut fds)) if fds.len() == 1 => Ok(fds.remove(0)),
        Some((EgressReply::Refused { code, message }, _)) => Err(refused(code.as_str(), message)),
        Some(_) => Err(refused("unreachable", "the egress sent no socket")),
        None => Err(refused("unreachable", "the egress closed")),
    }
}

impl EgressChannel {
    /// Sends the dialer its end of the client streams' channel, and waits for
    /// it to take it.
    pub(crate) async fn give_clients(&self, channel: OwnedFd) -> anyhow::Result<()> {
        use std::os::fd::AsFd;
        let mut link = self.link.lock().await;
        if !link.hello {
            link.socket.hello(Channel::Egress).await?;
            link.hello = true;
        }
        link.socket
            .send_fds(&EgressRequest::Clients, &[channel.as_fd()])
            .await?;
        match link.socket.recv_fds::<EgressReply>().await? {
            Some((EgressReply::Clients, _)) => Ok(()),
            other => anyhow::bail!("the dialer answered {other:?}"),
        }
    }

    fn ask(&self, request: EgressRequest) -> Dialing<'static> {
        let link = self.link.clone();
        Box::pin(async move {
            // The exchange runs in a task of its own: a fetch that times out mid-exchange doesn't
            // leave its reply on the channel for the next dial.
            let exchanged = tokio::spawn(async move {
                let mut link = link.lock().await;
                exchange(&mut link, request).await
            })
            .await
            .unwrap_or_else(|e| Err(refused("unreachable", format!("the egress: {e}"))));
            let tcp = std::net::TcpStream::from(exchanged?);
            TcpStream::from_std(tcp)
                .map_err(|e| refused("unreachable", format!("the egress's socket: {e}")))
        })
    }
}

impl Egress for EgressChannel {
    fn dial<'a>(&'a self, host: &'a str, port: u16) -> Dialing<'a> {
        self.ask(EgressRequest::Dial {
            host: host.to_owned(),
            port,
        })
    }

    fn provider<'a>(&'a self, name: &'a str) -> Dialing<'a> {
        self.ask(EgressRequest::Provider {
            name: name.to_owned(),
        })
    }

    fn push<'a>(&'a self, host: &'a str, port: u16) -> Dialing<'a> {
        self.ask(EgressRequest::Push {
            host: host.to_owned(),
            port,
        })
    }

    fn chat<'a>(&'a self, host: &'a str, port: u16) -> Dialing<'a> {
        self.ask(EgressRequest::Chat {
            host: host.to_owned(),
            port,
        })
    }

    fn mail(&self) -> Dialing<'_> {
        self.ask(EgressRequest::Mail)
    }

    fn node<'a>(&'a self, name: &'a str) -> Dialing<'a> {
        self.ask(EgressRequest::Node {
            name: name.to_owned(),
        })
    }
}

/// Fetches CIMD documents through an egress, trusting the web PKI's roots and `extra_roots`.
pub(crate) struct Fetcher {
    egress: Arc<dyn Egress>,
    tls: TlsConnector,
    user_agent: String,
}

impl Fetcher {
    pub(crate) fn new(
        egress: Arc<dyn Egress>,
        extra_roots: &[CertificateDer<'static>],
        version: &str,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            egress,
            tls: tls_connector(extra_roots)?,
            user_agent: format!("salsa/{version}"),
        })
    }

    /// The document of the CIMD client ID `url` (already checked), fetched now and checked.
    pub(crate) async fn document(&self, url: &Url) -> Result<Document, Refused> {
        let body = match tokio::time::timeout(CIMD_FETCH_TIMEOUT, self.fetch(url)).await {
            Ok(fetched) => fetched?,
            Err(_) => {
                return Err(refused(
                    "timeout",
                    format!("no whole answer within {} s", CIMD_FETCH_TIMEOUT.as_secs()),
                ));
            }
        };
        check_document(url.as_str(), &body).map_err(|e| refused("invalid_document", e))
    }

    /// The body of a 200 JSON answer to `GET url`, at most [`CIMD_MAX_BYTES`].
    async fn fetch(&self, url: &Url) -> Result<Vec<u8>, Refused> {
        let (host, server_name) = match url.host() {
            Some(url::Host::Domain(d)) => (
                d.to_owned(),
                ServerName::try_from(d.to_owned())
                    .map_err(|e| refused("invalid_host", e.to_string()))?,
            ),
            Some(url::Host::Ipv4(ip)) => {
                (ip.to_string(), ServerName::from(std::net::IpAddr::V4(ip)))
            }
            Some(url::Host::Ipv6(ip)) => {
                (ip.to_string(), ServerName::from(std::net::IpAddr::V6(ip)))
            }
            None => return Err(refused("invalid_host", "the client ID has no host")),
        };
        let port = url.port_or_known_default().unwrap_or(443);
        let tcp = self.egress.dial(&host, port).await?;
        let tls = self
            .tls
            .connect(server_name, tcp)
            .await
            .map_err(|e| refused("tls", format!("TLS with {host}:{port}: {e}")))?;
        let broken =
            |e: hyper::Error| refused("status", format!("no HTTP answer from {host}:{port}: {e}"));
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .map_err(broken)?;
        let conn = tokio::spawn(async move {
            let _ = conn.await;
        });
        let request = hyper::Request::get(url.path())
            .header(hyper::header::HOST, redirect_host(url))
            .header(hyper::header::ACCEPT, "application/json")
            .header(hyper::header::USER_AGENT, &self.user_agent)
            .header(hyper::header::CONNECTION, "close")
            .body(Empty::<Bytes>::new())
            .map_err(|e| refused("invalid_host", e.to_string()))?;
        let response = sender.send_request(request).await.map_err(broken)?;
        let checked = answer(&response);
        let body = match checked {
            Ok(()) => read_capped(response.into_body()).await,
            Err(e) => Err(e),
        };
        // The connection goes with the task: nothing more is read.
        conn.abort();
        body
    }
}

/// The answer's status and headers: 200, a JSON type, no encoding, and a length that fits.
fn answer<B>(response: &hyper::Response<B>) -> Result<(), Refused> {
    let status = response.status();
    if status.is_redirection() {
        return Err(refused(
            "redirect",
            format!("the answer is {status}, and redirects aren't followed"),
        ));
    }
    if status != hyper::StatusCode::OK {
        return Err(refused(
            "status",
            format!("the answer is {status}, not 200"),
        ));
    }
    let headers = response.headers();
    let json = headers
        .get(hyper::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(json_type);
    if !json {
        return Err(refused(
            "content_type",
            "the answer's Content-Type isn't application/json",
        ));
    }
    if headers
        .get_all(hyper::header::CONTENT_ENCODING)
        .iter()
        .any(|v| !v.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        return Err(refused("content_type", "the answer has a Content-Encoding"));
    }
    let declared = headers
        .get(hyper::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > CIMD_MAX_BYTES as u64) {
        return Err(too_large());
    }
    Ok(())
}

/// `application/json` or `application/*+json`, in any case, its parameters ignored.
fn json_type(value: &str) -> bool {
    let essence = value
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    essence == "application/json"
        || essence.strip_prefix("application/").is_some_and(|sub| {
            sub.len() > "+json".len() && sub.ends_with("+json") && !sub.contains('/')
        })
}

fn too_large() -> Refused {
    refused(
        "too_large",
        format!("the document is larger than {CIMD_MAX_BYTES} bytes"),
    )
}

/// The body, read until its end or until it passes [`CIMD_MAX_BYTES`].
async fn read_capped(mut body: hyper::body::Incoming) -> Result<Vec<u8>, Refused> {
    let mut read = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|e| refused("status", format!("reading the answer: {e}")))?;
        let Ok(data) = frame.into_data() else {
            continue;
        };
        let room = CIMD_MAX_BYTES + 1 - read.len();
        read.extend_from_slice(&data[..data.len().min(room)]);
        if read.len() > CIMD_MAX_BYTES {
            return Err(too_large());
        }
    }
    Ok(read)
}
