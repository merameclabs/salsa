//! Service principals' side of the agent API, for the gates and the Rust
//! tests: an agent file, a client assertion and DPoP proofs signed here, `POST /oauth/token`, and
//! one request's `Authorization` and `DPoP` headers. A black-box client: it shares no code with
//! the edge or the CLIs, and signs its JWSs itself, on `ring` and [`PopKey`].
//!
//! - `salsa-dev agent token`: one token request, every part of it changeable ([`TokenOptions`]);
//!   prints `{"status", "headers", "body", "jkt", "assertion", "proof"}`.
//! - `salsa-dev agent headers`: one request's headers, for curl's `-H @FILE` ([`HeaderOptions`]).
//! - `salsa-dev agent bench`: token requests then a request with a proof, each on a fresh
//!   connection, timed.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rustls::ClientConfig;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::probe::{ms, percentile_ms};
use crate::ticket::PopKey;

/// The connection's bytes: a TLS stream, or plain TCP to `http://localhost`.
trait Stream: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Stream for T {}

/// The client assertion type of `private_key_jwt`.
pub const ASSERTION_TYPE: &str = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";

/// How long one exchange may take.
const STEP: Duration = Duration::from_secs(30);

/// An agent file, with its paths made absolute against its directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentFile {
    pub url: String,
    pub principal: String,
    pub key_file: PathBuf,
    pub ca_file: Option<PathBuf>,
}

impl AgentFile {
    /// Reads `path`: exactly `url`, `principal`, `key_file` and an optional `ca_file`, strings
    /// (`ca_file` may be null).
    pub fn read(path: &Path) -> Result<Self> {
        let text = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let Value::Object(fields) =
            serde_json::from_slice(&text).with_context(|| format!("reading {}", path.display()))?
        else {
            bail!("{} isn't a JSON object", path.display());
        };
        if let Some(other) = fields
            .keys()
            .find(|k| !["url", "principal", "key_file", "ca_file"].contains(&k.as_str()))
        {
            bail!("{} has an unknown member {other:?}", path.display());
        }
        let text = |name: &str| -> Result<String> {
            fields
                .get(name)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("{}: {name} must be a string", path.display()))
        };
        let dir = path.parent().unwrap_or(Path::new("."));
        let ca_file = match fields.get("ca_file") {
            None | Some(Value::Null) => None,
            Some(Value::String(ca)) => Some(dir.join(ca)),
            Some(_) => bail!("{}: ca_file must be a string or null", path.display()),
        };
        Ok(Self {
            url: text("url")?,
            principal: text("principal")?,
            key_file: dir.join(text("key_file")?),
            ca_file,
        })
    }
}

/// A PKCS#8 PEM key that must exist.
pub fn load_key(path: &Path) -> Result<PopKey> {
    if !path.exists() {
        bail!("{} doesn't exist", path.display());
    }
    PopKey::load_or_create(path)
}

/// base64url of SHA-256: a proof's `ath`.
pub fn ath(token: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(token.as_bytes()))
}

/// 16 random bytes, base64url: 22 characters.
pub fn random_jti() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the OS random number generator works");
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// A compact JWS with ES256: `key` signs `B64(header) "." B64(payload)`, r ‖ s.
pub fn jws(key: &PopKey, header: &Value, payload: &Value) -> String {
    let input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(payload.to_string())
    );
    let signature = key.sign(input.as_bytes());
    format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature))
}

/// A DPoP proof: `typ` `dpop+jwt`, `alg` ES256 and the key's JWK; `jti`, `htm`, `htu`, `iat`, and
/// `ath` when given.
pub fn proof(key: &PopKey, htm: &str, htu: &str, iat: i64, jti: &str, ath: Option<&str>) -> String {
    let mut payload = json!({"jti": jti, "htm": htm, "htu": htu, "iat": iat});
    if let Some(ath) = ath {
        payload["ath"] = ath.into();
    }
    jws(
        key,
        &json!({"typ": "dpop+jwt", "alg": "ES256", "jwk": key.jwk()}),
        &payload,
    )
}

/// A client assertion: header `{"alg":"ES256","typ":"JWT"}`; `iss` and `sub` the principal,
/// `aud`, `iat` now, `exp`, `jti`.
pub fn assertion(
    key: &PopKey,
    principal: &str,
    aud: &str,
    iat: i64,
    exp: i64,
    jti: &str,
) -> String {
    jws(
        key,
        &json!({"alg": "ES256", "typ": "JWT"}),
        &json!({"iss": principal, "sub": principal, "aud": aud, "iat": iat, "exp": exp, "jti": jti}),
    )
}

/// `URL`'s path and what follows, after `https://` and the authority; `default` when it has none.
pub fn path_of<'a>(url: &'a str, default: &'a str) -> &'a str {
    url.strip_prefix("https://")
        .and_then(|rest| rest.find('/').map(|i| &rest[i..]))
        .unwrap_or(default)
}

/// `URL` without its query and fragment.
fn without_query(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or(url)
}

// ---------------------------------------------------------------------------------------------
// HTTP

/// A response: its status, headers (names lowercased, the last value of a repeated one), every
/// `Set-Cookie` value, and its body.
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Map<String, Value>,
    pub set_cookies: Vec<String>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// The body as JSON, else as text, else null.
    pub fn body_value(&self) -> Value {
        if let Ok(v) = serde_json::from_slice::<Value>(&self.body) {
            return v;
        }
        match std::str::from_utf8(&self.body) {
            Ok(text) if !text.is_empty() => Value::String(text.to_owned()),
            _ => Value::Null,
        }
    }
}

/// An HTTP/1.1 connection over TLS, kept alive between requests: or plain, to a server whose
/// public URL is `http://localhost[:PORT]` (the quick start's, a container's).
pub struct Conn {
    stream: Box<dyn Stream>,
    /// `HOST:PORT`, the `Host` header.
    pub authority: String,
    buf: Vec<u8>,
}

/// TLS that trusts `ca_file`'s certificates, else the web PKI's roots; any certificate with
/// `insecure`.
fn tls_config(ca_file: Option<&Path>, insecure: bool) -> Result<ClientConfig> {
    let Some(ca) = ca_file.filter(|_| !insecure) else {
        return crate::client::tls_config(insecure);
    };
    let mut roots = rustls::RootCertStore::empty();
    for cert in
        CertificateDer::pem_file_iter(ca).with_context(|| format!("reading {}", ca.display()))?
    {
        roots.add(cert.with_context(|| format!("reading {}", ca.display()))?)?;
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(config)
}

/// Where a connection to one authority goes instead: `just dev-cluster --login`'s node, reached at
/// the public URL's authority (its `Host` and TLS name) on its own port. Set once, by `--node`.
/// `bench relay --direct-at`/`--via-at` change it before each client's connection
/// ([`connect_to_now`]).
static CONNECT_TO: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);

/// Connections to `authority` (`HOST:PORT`) go to `address` (`IP:PORT`), with `authority` still
/// their `Host` and TLS name. Once per process: a second call changes nothing.
pub fn connect_to(authority: String, address: String) {
    let mut to = CONNECT_TO.lock().unwrap_or_else(|e| e.into_inner());
    if to.is_none() {
        *to = Some((authority, address));
    }
}

/// From now on, connections to `authority` go to `address`, whatever was set before; `None`
/// undoes it. For a bench that reaches each node of an instance at the public URL's authority in
/// turn, its connections opened one after another (a [`Conn`] keeps its own once open).
pub fn connect_to_now(authority: &str, address: Option<String>) {
    *CONNECT_TO.lock().unwrap_or_else(|e| e.into_inner()) =
        address.map(|address| (authority.to_owned(), address));
}

impl Conn {
    /// Connects to `url`'s host and port (`https://HOST:PORT…`) and completes TLS; or, for
    /// `http://localhost:PORT…`, connects in plain to this machine.
    pub async fn open(url: &str, ca_file: Option<&Path>, insecure: bool) -> Result<Self> {
        let (plain, rest) = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
            (Some(rest), _) => (false, rest),
            (None, Some(rest)) if rest.starts_with("localhost:") => (true, rest),
            _ => bail!("{url} isn't an https:// URL, or http://localhost:PORT"),
        };
        let authority = rest
            .split(['/', '?', '#'])
            .next()
            .unwrap_or(rest)
            .to_owned();
        let (host, port) = authority
            .rsplit_once(':')
            .and_then(|(h, p)| Some((h, p.parse::<u16>().ok()?)))
            .with_context(|| format!("{url} has no port"))?;
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        let to = CONNECT_TO
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .filter(|(a, _)| *a == authority);
        let tcp = match to {
            Some((_, address)) => TcpStream::connect(address.as_str())
                .await
                .with_context(|| format!("connecting to {authority} at {address}"))?,
            None => TcpStream::connect((host.as_str(), port))
                .await
                .with_context(|| format!("connecting to {authority}"))?,
        };
        tcp.set_nodelay(true)?;
        let stream: Box<dyn Stream> = if plain {
            Box::new(tcp)
        } else {
            Box::new(
                TlsConnector::from(Arc::new(tls_config(ca_file, insecure)?))
                    .connect(ServerName::try_from(host)?, tcp)
                    .await
                    .context("TLS handshake")?,
            )
        };
        Ok(Self {
            stream,
            authority,
            buf: Vec::new(),
        })
    }

    /// Sends one request and reads its whole response.
    pub async fn request(
        &mut self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
    ) -> Result<HttpResponse> {
        use std::fmt::Write as _;
        let mut head = format!("{method} {path} HTTP/1.1\r\nHost: {}\r\n", self.authority);
        for (name, value) in headers {
            let _ = write!(head, "{name}: {value}\r\n");
        }
        if let Some(body) = body {
            let _ = write!(head, "Content-Length: {}\r\n", body.len());
        }
        head.push_str("\r\n");
        let mut bytes = head.into_bytes();
        bytes.extend_from_slice(body.unwrap_or_default());
        tokio::time::timeout(STEP, async {
            self.stream.write_all(&bytes).await?;
            self.stream.flush().await?;
            self.read_response(method == "HEAD").await
        })
        .await
        .context("no answer in 30 s")?
    }

    /// Reads more into the buffer; false at the end of the stream.
    async fn fill(&mut self) -> Result<bool> {
        let mut chunk = [0u8; 16 * 1024];
        // The server may end the TLS stream without close_notify; what arrived is enough.
        let n = self.stream.read(&mut chunk).await.unwrap_or(0);
        self.buf.extend_from_slice(&chunk[..n]);
        Ok(n > 0)
    }

    async fn read_response(&mut self, head_only: bool) -> Result<HttpResponse> {
        let end = loop {
            if let Some(i) = self.buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i;
            }
            if !self.fill().await? {
                bail!("the connection closed before a response");
            }
        };
        let head = String::from_utf8_lossy(&self.buf[..end]).into_owned();
        self.buf.drain(..end + 4);
        let mut lines = head.split("\r\n");
        let status: u16 = lines
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse().ok())
            .context("no HTTP status")?;
        let mut headers = Map::new();
        let mut set_cookies = Vec::new();
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                let name = name.trim().to_ascii_lowercase();
                if name == "set-cookie" {
                    set_cookies.push(value.trim().to_owned());
                }
                headers.insert(name, value.trim().into());
            }
        }
        let header = |name: &str| headers.get(name).and_then(Value::as_str);
        let body = if head_only || status == 204 || status == 304 || (100..200).contains(&status) {
            Vec::new()
        } else if header("transfer-encoding").is_some_and(|t| t.eq_ignore_ascii_case("chunked")) {
            self.chunked().await?
        } else if let Some(len) = header("content-length").and_then(|l| l.parse::<usize>().ok()) {
            while self.buf.len() < len {
                if !self.fill().await? {
                    bail!("the connection closed in the body");
                }
            }
            self.buf.drain(..len).collect()
        } else {
            while self.fill().await? {}
            std::mem::take(&mut self.buf)
        };
        Ok(HttpResponse {
            status,
            headers,
            set_cookies,
            body,
        })
    }

    async fn chunked(&mut self) -> Result<Vec<u8>> {
        let mut body = Vec::new();
        loop {
            let line_end = loop {
                if let Some(i) = self.buf.windows(2).position(|w| w == b"\r\n") {
                    break i;
                }
                if !self.fill().await? {
                    bail!("the connection closed in a chunk");
                }
            };
            let size = String::from_utf8_lossy(&self.buf[..line_end]);
            let size = usize::from_str_radix(size.split(';').next().unwrap_or("").trim(), 16)
                .context("a bad chunk size")?;
            self.buf.drain(..line_end + 2);
            while self.buf.len() < size + 2 {
                if !self.fill().await? {
                    bail!("the connection closed in a chunk");
                }
            }
            body.extend(self.buf.drain(..size));
            self.buf.drain(..2);
            if size == 0 {
                return Ok(body);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// agent token

/// `valid` or `none`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Part {
    Valid,
    None,
}

/// `valid`, `wrong` (the hash of another string) or `none`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Ath {
    Valid,
    Wrong,
    None,
}

/// `salsa-dev agent token`'s options; `None` takes the agent file's value or the default.
#[derive(Debug, Clone, clap::Args)]
pub struct TokenOptions {
    /// The server's URL [default: the file's url].
    #[arg(long, value_name = "URL")]
    pub url: Option<String>,
    /// The assertion's iss and sub [default: the file's principal].
    #[arg(long, value_name = "NAME")]
    pub principal: Option<String>,
    /// The key that signs the assertion, created (mode 0600) when missing [default: the
    /// file's key_file].
    #[arg(long, value_name = "FILE")]
    pub key: Option<PathBuf>,
    #[arg(long, value_name = "G", default_value = "client_credentials")]
    pub grant_type: String,
    /// Send client_id [default: not sent].
    #[arg(long, value_name = "ID", allow_hyphen_values = true)]
    pub client_id: Option<String>,
    #[arg(long, value_enum, default_value = "valid")]
    pub assertion: Part,
    /// The assertion's aud [default: URL/oauth/token].
    #[arg(long, value_name = "AUD")]
    pub aud: Option<String>,
    /// The assertion's exp: now + SECONDS, negative allowed.
    #[arg(
        long,
        value_name = "SECONDS",
        default_value_t = 60,
        allow_negative_numbers = true
    )]
    pub exp_in: i64,
    /// The assertion's jti [default: 22 random characters].
    #[arg(long, value_name = "JTI", allow_hyphen_values = true)]
    pub assertion_jti: Option<String>,
    #[arg(long, value_enum, default_value = "valid")]
    pub proof: Part,
    /// The key that signs the proof, created (mode 0600) when missing [default: the
    /// assertion's key].
    #[arg(long, value_name = "FILE")]
    pub proof_key: Option<PathBuf>,
    #[arg(long, value_name = "M", default_value = "POST")]
    pub htm: String,
    /// The proof's htu [default: URL/oauth/token].
    #[arg(long, value_name = "U")]
    pub htu: Option<String>,
    /// The proof's jti [default: 22 random characters].
    #[arg(long, value_name = "JTI", allow_hyphen_values = true)]
    pub proof_jti: Option<String>,
    /// `--insecure`, from the agent arguments.
    #[arg(skip)]
    pub insecure: bool,
}

impl Default for TokenOptions {
    fn default() -> Self {
        Self {
            url: None,
            principal: None,
            key: None,
            grant_type: "client_credentials".into(),
            client_id: None,
            assertion: Part::Valid,
            aud: None,
            exp_in: 60,
            assertion_jti: None,
            proof: Part::Valid,
            proof_key: None,
            htm: "POST".into(),
            htu: None,
            proof_jti: None,
            insecure: false,
        }
    }
}

/// What a token request sent and got.
#[derive(Debug, Clone)]
pub struct TokenRun {
    pub response: HttpResponse,
    pub jkt: String,
    pub assertion: Option<String>,
    pub proof: Option<String>,
}

impl TokenRun {
    /// `{"status", "headers", "body", "jkt", "assertion", "proof"}`.
    pub fn to_json(&self) -> Value {
        json!({
            "status": self.response.status,
            "headers": self.response.headers,
            "body": self.response.body_value(),
            "jkt": self.jkt,
            "assertion": self.assertion,
            "proof": self.proof,
        })
    }

    /// The access token: an error unless the answer is 200 with one.
    pub fn access_token(&self) -> Result<String> {
        (self.response.status == 200)
            .then(|| {
                self.response.body_value()["access_token"]
                    .as_str()
                    .map(str::to_owned)
            })
            .flatten()
            .ok_or_else(|| {
                anyhow!(
                    "the token request answered HTTP {}: {}",
                    self.response.status,
                    self.response.body_value()
                )
            })
    }
}

/// POSTs the token request `options` describe, with `agent`'s defaults, on `conn`.
pub async fn token_on(
    conn: &mut Conn,
    agent: &AgentFile,
    options: &TokenOptions,
) -> Result<TokenRun> {
    let url = options
        .url
        .as_deref()
        .unwrap_or(&agent.url)
        .trim_end_matches('/');
    let endpoint = format!("{url}/oauth/token");
    let principal = options.principal.as_deref().unwrap_or(&agent.principal);
    let key = match &options.key {
        Some(path) => PopKey::load_or_create(path)?,
        None => load_key(&agent.key_file)?,
    };
    let proof_key = match &options.proof_key {
        Some(path) => Some(PopKey::load_or_create(path)?),
        None => None,
    };
    let proof_key = proof_key.as_ref().unwrap_or(&key);
    let now = now();
    let assertion = (options.assertion == Part::Valid).then(|| {
        let jti = options.assertion_jti.clone().unwrap_or_else(random_jti);
        let aud = options.aud.as_deref().unwrap_or(&endpoint);
        self::assertion(&key, principal, aud, now, now + options.exp_in, &jti)
    });
    let proof = (options.proof == Part::Valid).then(|| {
        let jti = options.proof_jti.clone().unwrap_or_else(random_jti);
        let htu = options.htu.as_deref().unwrap_or(&endpoint);
        self::proof(proof_key, &options.htm, htu, now, &jti, None)
    });
    let form = {
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        form.append_pair("grant_type", &options.grant_type);
        if let Some(a) = &assertion {
            form.append_pair("client_assertion_type", ASSERTION_TYPE);
            form.append_pair("client_assertion", a);
        }
        if let Some(id) = &options.client_id {
            form.append_pair("client_id", id);
        }
        form.finish()
    };
    let path = path_of(&endpoint, "/oauth/token");
    let mut headers = vec![("Content-Type", "application/x-www-form-urlencoded")];
    if let Some(p) = &proof {
        headers.push(("DPoP", p));
    }
    let response = conn
        .request("POST", path, &headers, Some(form.as_bytes()))
        .await?;
    Ok(TokenRun {
        response,
        jkt: proof_key.thumbprint(),
        assertion,
        proof,
    })
}

/// `salsa-dev agent token`: one token request, on a new connection.
pub async fn token(agent_file: &Path, options: &TokenOptions) -> Result<TokenRun> {
    let agent = AgentFile::read(agent_file)?;
    let url = options.url.as_deref().unwrap_or(&agent.url);
    let mut conn = Conn::open(url, agent.ca_file.as_deref(), options.insecure).await?;
    token_on(&mut conn, &agent, options).await
}

/// A token from `agent_file`, by the default request: an error unless the answer is 200.
pub async fn fetch_token(agent_file: &Path, insecure: bool) -> Result<String> {
    let run = token(
        agent_file,
        &TokenOptions {
            insecure,
            ..TokenOptions::default()
        },
    )
    .await?;
    run.access_token()
}

// ---------------------------------------------------------------------------------------------
// agent headers

/// `salsa-dev agent headers`'s options.
#[derive(Debug, Clone, clap::Args)]
pub struct HeaderOptions {
    #[arg(long, value_name = "METHOD")]
    pub method: String,
    #[arg(long, value_name = "URL")]
    pub url: String,
    /// The access token [default: a new one].
    #[arg(long, value_name = "TOKEN", allow_hyphen_values = true)]
    pub token: Option<String>,
    #[arg(long, value_name = "NAME", default_value = "DPoP")]
    pub scheme: String,
    #[arg(long, value_enum, default_value = "valid")]
    pub proof: Part,
    /// The key that signs the proof, whose JWK goes in its header, created (mode 0600) when
    /// missing [default: the file's key_file].
    #[arg(long, value_name = "FILE")]
    pub proof_key: Option<PathBuf>,
    /// The proof's htm [default: METHOD].
    #[arg(long, value_name = "M")]
    pub htm: Option<String>,
    /// The proof's htu [default: URL without its query and fragment].
    #[arg(long, value_name = "U")]
    pub htu: Option<String>,
    /// Added to now for the proof's iat.
    #[arg(
        long,
        value_name = "SECONDS",
        default_value_t = 0,
        allow_negative_numbers = true
    )]
    pub iat_offset: i64,
    /// The proof's jti [default: 22 random characters].
    #[arg(long, value_name = "JTI", allow_hyphen_values = true)]
    pub jti: Option<String>,
    /// The proof's ath: the token's hash, another string's, or none.
    #[arg(long, value_enum, default_value = "valid")]
    pub ath: Ath,
    /// `--insecure`, from the agent arguments.
    #[arg(skip)]
    pub insecure: bool,
}

impl HeaderOptions {
    /// The defaults, for `METHOD URL`.
    pub fn new(method: &str, url: &str) -> Self {
        Self {
            method: method.to_owned(),
            url: url.to_owned(),
            token: None,
            scheme: "DPoP".into(),
            proof: Part::Valid,
            proof_key: None,
            htm: None,
            htu: None,
            iat_offset: 0,
            jti: None,
            ath: Ath::Valid,
            insecure: false,
        }
    }
}

/// One request's headers: `Authorization: SCHEME TOKEN`, and `DPoP: PROOF` unless `--proof none`.
/// Without a token, it fetches one as `agent token` does by default.
pub async fn headers(agent_file: &Path, options: &HeaderOptions) -> Result<Vec<(String, String)>> {
    let agent = AgentFile::read(agent_file)?;
    let token = match &options.token {
        Some(token) => token.clone(),
        None => fetch_token(agent_file, options.insecure).await?,
    };
    let mut out = vec![(
        "Authorization".to_owned(),
        format!("{} {token}", options.scheme),
    )];
    if options.proof == Part::Valid {
        let key = match &options.proof_key {
            Some(path) => PopKey::load_or_create(path)?,
            None => load_key(&agent.key_file)?,
        };
        let ath = match options.ath {
            Ath::Valid => Some(ath(&token)),
            Ath::Wrong => Some(ath(&format!("not {token}"))),
            Ath::None => None,
        };
        let jti = options.jti.clone().unwrap_or_else(random_jti);
        let htm = options.htm.as_deref().unwrap_or(&options.method);
        let htu = options
            .htu
            .as_deref()
            .unwrap_or(without_query(&options.url));
        out.push((
            "DPoP".to_owned(),
            proof(
                &key,
                htm,
                htu,
                now() + options.iat_offset,
                &jti,
                ath.as_deref(),
            ),
        ));
    }
    Ok(out)
}

/// The two headers of a request to `url` with `method`, with a new token from `agent_file`: for
/// the Rust tests.
pub async fn auth_headers(
    agent_file: &Path,
    method: &str,
    url: &str,
) -> Result<Vec<(String, String)>> {
    headers(
        agent_file,
        &HeaderOptions {
            insecure: true,
            ..HeaderOptions::new(method, url)
        },
    )
    .await
}

// ---------------------------------------------------------------------------------------------
// agent bench

/// `salsa-dev agent bench`: `count` samples, one after another, each on a fresh connection: the
/// token request, then `GET /api/v1/sessions` with a proof, until its 200. Prints
/// `{"count", "auth_ms": {"p50", "p95", "max"}}`, each sample from the connection's start.
pub async fn bench(agent_file: &Path, count: usize, insecure: bool) -> Result<Value> {
    if count == 0 {
        bail!("--count must be at least 1");
    }
    let agent = AgentFile::read(agent_file)?;
    let key = load_key(&agent.key_file)?;
    let base = agent.url.trim_end_matches('/').to_owned();
    let sessions = format!("{base}/api/v1/sessions");
    let path = path_of(&sessions, "/api/v1/sessions");
    let mut samples = Vec::with_capacity(count);
    for _ in 0..count {
        let start = Instant::now();
        let mut conn = Conn::open(&agent.url, agent.ca_file.as_deref(), insecure).await?;
        let run = token_on(&mut conn, &agent, &TokenOptions::default()).await?;
        let token = run.access_token()?;
        let proof = proof(
            &key,
            "GET",
            &sessions,
            now(),
            &random_jti(),
            Some(&ath(&token)),
        );
        let auth = format!("DPoP {token}");
        let response = conn
            .request(
                "GET",
                path,
                &[("Authorization", &auth), ("DPoP", &proof)],
                None,
            )
            .await?;
        if response.status != 200 {
            bail!(
                "GET /api/v1/sessions answered HTTP {}: {}",
                response.status,
                response.body_value()
            );
        }
        samples.push(start.elapsed());
    }
    let max = samples.iter().max().copied().unwrap_or_default();
    Ok(json!({
        "count": count,
        "auth_ms": {
            "p50": percentile_ms(&samples, 50.0),
            "p95": percentile_ms(&samples, 95.0),
            "max": ms(max),
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `http://localhost:PORT` is plain HTTP to this machine (a quick-start or
    /// container server); any other `http://` URL is refused.
    #[tokio::test]
    async fn opens_plain_http_to_localhost_alone() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut chunk = [0u8; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = tcp.read(&mut chunk).await.unwrap();
                assert!(n > 0, "the request ended early");
                request.extend_from_slice(&chunk[..n]);
            }
            tcp.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok")
                .await
                .unwrap();
            String::from_utf8(request).unwrap()
        });
        let url = format!("http://localhost:{port}/version");
        let mut conn = Conn::open(&url, None, false).await.unwrap();
        let response = conn.request("GET", "/version", &[], None).await.unwrap();
        assert_eq!((response.status, &response.body[..]), (200, &b"ok"[..]));
        let request = server.await.unwrap();
        assert!(
            request.starts_with(&format!(
                "GET /version HTTP/1.1\r\nHost: localhost:{port}\r\n"
            )),
            "{request}"
        );
        for refused in [
            "http://salsa.example:8443/",
            "http://127.0.0.1:8443/",
            "ftp://x:1/",
        ] {
            let err = Conn::open(refused, None, false).await.err().unwrap();
            assert!(
                err.to_string().contains("isn't an https:// URL"),
                "{refused}: {err}"
            );
        }
    }
}
