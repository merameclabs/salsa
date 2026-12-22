//! The OIDC client: authorization code with PKCE (S256), against one
//! provider, with RS256 ID tokens.
//!
//! - **Discovery** is fetched at first use and cached for an hour; a failure isn't cached. The
//!   edge never contacts the IdP at startup.
//! - **The JWKS** comes with discovery, and is fetched again when a token names an unknown `kid`,
//!   at most once per [`JWKS_REFETCH_S`].
//! - **A flow** (the state, the nonce and the PKCE verifier) is held for [`FLOW_TTL_S`] in the
//!   instance's [`crate::shared::Shared`] (the store, sealed: the callback may reach any node),
//!   and is used once: [`Provider::finish`] takes it before anything else.
//! - **Tokens aren't kept:** the callback keeps the ID token's claims, and drops the rest.

use std::path::Path;
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use rustls::pki_types::CertificateDer;
use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;
use zeroize::Zeroizing;

use crate::pending::Pending;
use crate::users::Identity;

pub mod http;
pub mod jwt;

use http::{Form, Http, Request};

/// How long a flow lives, in seconds.
pub const FLOW_TTL_S: i64 = 600;
/// The most flows live at once.
pub const MAX_FLOWS: usize = 10_000;
/// How long discovery (and the JWKS fetched with it) is cached, in seconds.
pub const DISCOVERY_TTL_S: i64 = 3600;
/// The least time between two JWKS fetches for unknown `kid`s, in seconds.
pub const JWKS_REFETCH_S: i64 = 60;

/// The scopes asked for when `[oidc]` doesn't list any.
pub const DEFAULT_SCOPES: [&str; 3] = ["openid", "email", "profile"];

/// The size range of the client secret, in bytes.
pub const SECRET_LEN: std::ops::RangeInclusive<usize> = 1..=1024;

/// The time, in Unix seconds: the system's, or a test's.
pub trait Clock: Send + Sync {
    fn now(&self) -> i64;
}

/// The system clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> i64 {
        crate::store::now()
    }
}

/// The client secret: the first line of `client_secret_file`. No `Debug`, and zeroized on drop.
pub struct ClientSecret(Zeroizing<Vec<u8>>);

impl ClientSecret {
    pub fn new(secret: Vec<u8>) -> Self {
        Self(Zeroizing::new(secret))
    }

    pub fn expose(&self) -> &[u8] {
        &self.0
    }
}

impl zeroize::ZeroizeOnDrop for ClientSecret {}

/// `[oidc]`, checked.
pub struct Settings {
    /// Compared exactly with discovery's `issuer` and the ID token's `iss`.
    pub issuer: String,
    pub client_id: String,
    pub client_secret: ClientSecret,
    pub scopes: Vec<String>,
    /// `ca_file`'s certificates, trusted for the IdP besides webpki-roots.
    pub extra_roots: Vec<CertificateDer<'static>>,
}

/// Everything but the secret.
impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings")
            .field("issuer", &self.issuer)
            .field("client_id", &self.client_id)
            .field("scopes", &self.scopes)
            .field("extra_roots", &self.extra_roots.len())
            .finish_non_exhaustive()
    }
}

/// `issuer`: an `https` URL.
pub fn check_issuer(issuer: &str) -> Result<(), String> {
    match Url::parse(issuer) {
        Ok(url) if url.scheme() == "https" && url.host().is_some() => Ok(()),
        _ => Err(format!("[oidc] issuer {issuer:?} must be an https URL")),
    }
}

/// `client_id`: 1–255 visible ASCII characters.
pub fn check_client_id(id: &str) -> Result<(), String> {
    if (1..=255).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic()) {
        return Ok(());
    }
    Err(format!(
        "[oidc] client_id {id:?} must be 1 to 255 visible ASCII characters"
    ))
}

/// `scopes`: each 1–255 visible ASCII characters, `"openid"` among them.
pub fn check_scopes(scopes: &[String]) -> Result<(), String> {
    for s in scopes {
        if s.is_empty()
            || s.len() > 255
            || !s
                .bytes()
                .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
        {
            return Err(format!("[oidc] scopes entry {s:?} isn't a scope"));
        }
    }
    if !scopes.iter().any(|s| s == "openid") {
        return Err("[oidc] scopes must include \"openid\"".into());
    }
    Ok(())
}

/// Reads `client_secret_file`: no group or other permission bits, and its first line (1 to 1024
/// bytes, no NUL) is the secret. No message holds the secret.
pub fn read_client_secret(path: &Path) -> Result<ClientSecret, String> {
    use std::os::unix::fs::PermissionsExt;
    let shown = path.display();
    let mode = std::fs::metadata(path)
        .map_err(|e| format!("[oidc] client_secret_file {shown}: {e}"))?
        .permissions()
        .mode();
    if mode & 0o077 != 0 {
        return Err(format!(
            "[oidc] client_secret_file {shown} is readable or writable by others (mode {:o}); \
             run chmod 600 on it",
            mode & 0o7777
        ));
    }
    let bytes = Zeroizing::new(
        std::fs::read(path).map_err(|e| format!("[oidc] client_secret_file {shown}: {e}"))?,
    );
    let line = bytes.split(|&b| b == b'\n').next().unwrap_or_default();
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if !SECRET_LEN.contains(&line.len()) || line.contains(&0) {
        return Err(format!(
            "[oidc] client_secret_file {shown}: its first line must be the secret, {} to {} \
             bytes with no NUL",
            SECRET_LEN.start(),
            SECRET_LEN.end()
        ));
    }
    Ok(ClientSecret(Zeroizing::new(line.to_vec())))
}

/// Reads `ca_file`: one or more PEM certificates.
pub fn read_ca_file(path: &Path) -> Result<Vec<CertificateDer<'static>>, String> {
    read_roots(path, "[oidc] ca_file")
}

/// Reads a PEM file of CA certificates that `what` (`[oidc] ca_file`) names, checking each is one
/// a root store takes. Errors start with `what` and the path.
pub fn read_roots(path: &Path, what: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    use rustls::pki_types::pem::PemObject;
    let shown = path.display();
    let certs = CertificateDer::pem_file_iter(path)
        .map_err(|e| format!("{what} {shown}: {e}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("{what} {shown}: {e}"))?;
    if certs.is_empty() {
        return Err(format!("{what} {shown} holds no PEM certificate"));
    }
    let mut roots = rustls::RootCertStore::empty();
    for cert in &certs {
        roots
            .add(cert.clone())
            .map_err(|e| format!("{what} {shown}: {e}"))?;
    }
    Ok(certs)
}

/// The PKCE challenge of a verifier: base64url of its SHA-256 (RFC 7636, S256).
pub fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// 32 random bytes in base64url, unpadded: 43 characters.
pub(crate) fn random_b64() -> Zeroizing<String> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    getrandom::fill(bytes.as_mut()).expect("the OS random number generator works");
    Zeroizing::new(URL_SAFE_NO_PAD.encode(bytes.as_ref()))
}

/// A sign-in in progress. Its values are zeroized when it ends.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Flow {
    state: Zeroizing<String>,
    nonce: Zeroizing<String>,
    verifier: Zeroizing<String>,
}

/// The live flows, by the SHA-256 of their id (the login cookie's value).
pub type Flows = Pending<Flow>;

/// More than [`MAX_FLOWS`] sign-ins are in progress.
pub use crate::pending::TooMany as TooManyFlows;

impl Flows {
    /// A new flow: its id, and the flow's values the authorization request carries.
    fn start(&self) -> Result<(Zeroizing<String>, FlowParams), TooManyFlows> {
        let flow = Flow {
            state: random_b64(),
            nonce: random_b64(),
            verifier: random_b64(),
        };
        let params = FlowParams {
            state: flow.state.clone(),
            nonce: flow.nonce.clone(),
            challenge: pkce_challenge(&flow.verifier),
        };
        Ok((self.insert(flow)?, params))
    }
}

/// A flow's values for the authorization request.
struct FlowParams {
    state: Zeroizing<String>,
    nonce: Zeroizing<String>,
    challenge: String,
}

/// The discovery document's endpoints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovery {
    pub authorization_endpoint: Url,
    pub token_endpoint: Url,
    pub jwks_uri: Url,
}

/// Checks a discovery document for `issuer`.
pub fn check_discovery(body: &[u8], issuer: &str) -> Result<Discovery, String> {
    let Ok(Value::Object(doc)) = serde_json::from_slice::<Value>(body) else {
        return Err("discovery isn't a JSON object".into());
    };
    let got = doc.get("issuer").and_then(Value::as_str);
    if got != Some(issuer) {
        return Err(format!(
            "discovery's issuer is {got:?}, not the configured {issuer:?}"
        ));
    }
    let endpoint = |name: &str| -> Result<Url, String> {
        match doc.get(name).and_then(Value::as_str).map(Url::parse) {
            Some(Ok(url)) if url.scheme() == "https" && url.host().is_some() => Ok(url),
            _ => Err(format!("discovery's {name} isn't an https URL")),
        }
    };
    let contains = |name: &str, want: &str| {
        doc.get(name)
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(want)))
    };
    let discovery = Discovery {
        authorization_endpoint: endpoint("authorization_endpoint")?,
        token_endpoint: endpoint("token_endpoint")?,
        jwks_uri: endpoint("jwks_uri")?,
    };
    if !contains("response_types_supported", "code") {
        return Err("discovery's response_types_supported lacks code".into());
    }
    if !contains("id_token_signing_alg_values_supported", "RS256") {
        return Err("discovery's id_token_signing_alg_values_supported lacks RS256".into());
    }
    if doc.contains_key("code_challenge_methods_supported")
        && !contains("code_challenge_methods_supported", "S256")
    {
        return Err("discovery's code_challenge_methods_supported lacks S256".into());
    }
    Ok(discovery)
}

/// Why a sign-in failed: the code the browser sees (`/?login_error=CODE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginError {
    /// No flow, an expired one, or a `state` that differs.
    Expired,
    /// The IdP sent `error`.
    Denied,
    /// Anything else.
    Failed,
}

impl LoginError {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Expired => "login_expired",
            Self::Denied => "login_denied",
            Self::Failed => "login_failed",
        }
    }
}

/// A failed sign-in: the code, and the reason for the log. Neither holds a secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub code: LoginError,
    pub reason: String,
}

fn failed(reason: impl Into<String>) -> Failure {
    Failure {
        code: LoginError::Failed,
        reason: reason.into(),
    }
}

/// At most 64 visible ASCII characters of an IdP's `error`, for the log.
fn printable(error: &str) -> String {
    error
        .chars()
        .filter(char::is_ascii_graphic)
        .take(64)
        .collect()
}

/// Why a start failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BeginError {
    /// [`MAX_FLOWS`] are live: HTTP 503.
    TooMany,
    /// Discovery failed: a redirect to `/?login_error=login_failed`.
    Discovery(String),
}

/// A started sign-in: the flow id (the login cookie's value), and the authorization request.
pub struct Begin {
    pub flow_id: Zeroizing<String>,
    pub location: String,
}

/// The callback's query parameters. No `Debug`: the code is a secret.
#[derive(Default)]
pub struct Callback {
    pub state: Option<String>,
    pub code: Option<Zeroizing<String>>,
    pub error: Option<String>,
    pub iss: Option<String>,
}

/// What the provider has fetched.
#[derive(Default)]
struct Cache {
    /// Discovery and when it was fetched.
    discovery: Option<(i64, Arc<Discovery>)>,
    keys: Arc<Vec<jwt::Key>>,
    /// The last fetch of the JWKS for an unknown `kid`.
    last_refetch: Option<i64>,
}

/// The OIDC provider, as the edge uses it.
pub struct Provider {
    settings: Arc<Settings>,
    redirect_uri: String,
    http: Box<dyn Http>,
    clock: Arc<dyn Clock>,
    cache: Mutex<Cache>,
    flows: Flows,
}

impl Provider {
    /// `redirect_uri` is `PUBLIC_URL/auth/oidc/callback`.
    pub fn new(
        settings: Arc<Settings>,
        redirect_uri: String,
        http: Box<dyn Http>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            settings,
            redirect_uri,
            http,
            flows: Pending::new(clock.clone(), FLOW_TTL_S, MAX_FLOWS),
            clock,
            cache: Mutex::default(),
        }
    }

    /// Its flows held in `shared`, so that a sign-in one node began, another finishes.
    pub fn shared(mut self, shared: Arc<dyn crate::shared::Shared>) -> Self {
        self.flows = Pending::on(shared, "oidc", self.clock.clone(), FLOW_TTL_S, MAX_FLOWS);
        self
    }

    pub fn flows(&self) -> &Flows {
        &self.flows
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn get(&self, url: Url, what: &str) -> Result<Zeroizing<Vec<u8>>, String> {
        let response = self
            .http
            .send(Request { post: None, url })
            .await
            .map_err(|e| format!("fetching {what}: {e}"))?;
        if response.status != 200 {
            return Err(format!("fetching {what}: HTTP {}", response.status));
        }
        Ok(response.body)
    }

    /// Discovery, cached for [`DISCOVERY_TTL_S`]; a fetch brings the JWKS too.
    async fn discovery(&self) -> Result<Arc<Discovery>, String> {
        let now = self.clock.now();
        if let Some((at, d)) = &self.cache().discovery
            && now - at < DISCOVERY_TTL_S
        {
            return Ok(d.clone());
        }
        let base = self
            .settings
            .issuer
            .strip_suffix('/')
            .unwrap_or(&self.settings.issuer);
        let url = Url::parse(&format!("{base}/.well-known/openid-configuration"))
            .map_err(|e| format!("the discovery URL: {e}"))?;
        let body = self.get(url, "discovery").await?;
        let discovery = Arc::new(check_discovery(&body, &self.settings.issuer)?);
        let jwks = self.get(discovery.jwks_uri.clone(), "the JWKS").await?;
        let keys = jwt::usable_keys(&jwks)?;
        let mut cache = self.cache();
        cache.discovery = Some((now, discovery.clone()));
        cache.keys = Arc::new(keys);
        Ok(discovery)
    }

    /// `GET /auth/oidc/start`: a new flow, and the authorization request's URL.
    pub async fn begin(&self) -> Result<Begin, BeginError> {
        let discovery = self.discovery().await.map_err(BeginError::Discovery)?;
        let (flow_id, params) = self
            .flows
            .start()
            .map_err(|TooManyFlows| BeginError::TooMany)?;
        let mut url = discovery.authorization_endpoint.clone();
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.settings.client_id)
            .append_pair("redirect_uri", &self.redirect_uri)
            .append_pair("scope", &self.settings.scopes.join(" "))
            .append_pair("state", &params.state)
            .append_pair("nonce", &params.nonce)
            .append_pair("code_challenge", &params.challenge)
            .append_pair("code_challenge_method", "S256");
        Ok(Begin {
            flow_id,
            location: url.into(),
        })
    }

    /// `GET /auth/oidc/callback`, in order: the flow the login cookie names
    /// (`flow_id`) is taken first, and the ID token's claims are read only after its signature
    /// is checked. The identity it proves.
    pub async fn finish(
        &self,
        flow_id: Option<&str>,
        callback: Callback,
    ) -> Result<Identity, Failure> {
        let flow = flow_id.and_then(|id| self.flows.take(id));
        let expired = |reason: &str| Failure {
            code: LoginError::Expired,
            reason: reason.into(),
        };
        let Some(flow) = flow else {
            return Err(expired("no live sign-in for this browser"));
        };
        if callback.state.as_deref() != Some(flow.state.as_str()) {
            return Err(expired("the state differs"));
        }
        if let Some(error) = &callback.error {
            return Err(Failure {
                code: LoginError::Denied,
                reason: format!("the IdP answered error={}", printable(error)),
            });
        }
        if let Some(iss) = &callback.iss
            && *iss != self.settings.issuer
        {
            return Err(failed("the callback's iss isn't the issuer"));
        }
        let Some(code) = &callback.code else {
            return Err(failed("the callback has no code"));
        };
        let discovery = self.discovery().await.map_err(failed)?;
        let id_token = self.redeem(&discovery, code, &flow.verifier).await?;
        let parsed = jwt::parse(&id_token).map_err(token_failed)?;
        let key = self
            .key(parsed.kid.as_deref())
            .await
            .map_err(token_failed)?;
        let claims = parsed
            .verify(
                &key,
                &jwt::Expect {
                    issuer: &self.settings.issuer,
                    client_id: &self.settings.client_id,
                    nonce: &flow.nonce,
                    now: self.clock.now(),
                },
            )
            .map_err(token_failed)?;
        Ok(Identity {
            issuer: self.settings.issuer.clone(),
            subject: claims.sub,
            email: claims.email,
            email_verified: claims.email_verified,
            name: claims.name,
        })
    }

    /// The token request: the ID token. The access token and any refresh token are dropped.
    async fn redeem(
        &self,
        discovery: &Discovery,
        code: &str,
        verifier: &str,
    ) -> Result<Zeroizing<String>, Failure> {
        let enc = |b: &[u8]| -> String { url::form_urlencoded::byte_serialize(b).collect() };
        let mut credentials = Zeroizing::new(enc(self.settings.client_id.as_bytes()));
        credentials.push(':');
        credentials.push_str(&enc(self.settings.client_secret.expose()));
        let authorization =
            Zeroizing::new(format!("Basic {}", STANDARD.encode(credentials.as_bytes())));
        let body = Zeroizing::new(
            url::form_urlencoded::Serializer::new(String::new())
                .append_pair("grant_type", "authorization_code")
                .append_pair("code", code)
                .append_pair("redirect_uri", &self.redirect_uri)
                .append_pair("code_verifier", verifier)
                .finish(),
        );
        let response = self
            .http
            .send(Request {
                post: Some(Form {
                    body,
                    authorization,
                }),
                url: discovery.token_endpoint.clone(),
            })
            .await
            .map_err(|e| failed(format!("the token request: {e}")))?;
        let json: Option<Value> = serde_json::from_slice(&response.body).ok();
        if response.status != 200 {
            let error = printable(
                json.as_ref()
                    .and_then(|j| j.get("error"))
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            );
            return Err(failed(format!(
                "the token endpoint answered HTTP {} {error}",
                response.status
            )));
        }
        let mut json = json.ok_or_else(|| failed("the token response isn't JSON"))?;
        let token = match json.get_mut("id_token").map(Value::take) {
            Some(Value::String(t)) => Zeroizing::new(t),
            _ => return Err(failed("the token response has no id_token")),
        };
        zeroize_json(&mut json);
        Ok(token)
    }

    /// The key a token names: from the cache, or after one more JWKS fetch for an unknown `kid`,
    /// at most once per [`JWKS_REFETCH_S`].
    async fn key(&self, kid: Option<&str>) -> Result<jwt::Key, jwt::Check> {
        let keys = self.cache().keys.clone();
        if let Ok(key) = jwt::select(&keys, kid) {
            return Ok(key.clone());
        }
        let Some(kid) = kid else {
            return Err(jwt::Check::Key);
        };
        let jwks_uri = {
            let now = self.clock.now();
            let mut cache = self.cache();
            if cache
                .last_refetch
                .is_some_and(|at| now - at < JWKS_REFETCH_S)
            {
                return Err(jwt::Check::Key);
            }
            cache.last_refetch = Some(now);
            match &cache.discovery {
                Some((_, d)) => d.jwks_uri.clone(),
                None => return Err(jwt::Check::Key),
            }
        };
        tracing::info!(
            kid,
            "the ID token names an unknown key: fetching the JWKS again"
        );
        let keys = match self
            .get(jwks_uri, "the JWKS")
            .await
            .and_then(|b| jwt::usable_keys(&b))
        {
            Ok(keys) => Arc::new(keys),
            Err(e) => {
                tracing::warn!(error = %e, "fetching the JWKS again failed");
                return Err(jwt::Check::Key);
            }
        };
        self.cache().keys = keys.clone();
        jwt::select(&keys, Some(kid)).cloned()
    }
}

fn token_failed(check: jwt::Check) -> Failure {
    failed(format!("the ID token failed its {} check", check.as_str()))
}

/// Overwrites every string in a JSON value: the token response's access and refresh tokens.
fn zeroize_json(value: &mut Value) {
    use zeroize::Zeroize;
    match value {
        Value::String(s) => s.zeroize(),
        Value::Array(a) => a.iter_mut().for_each(zeroize_json),
        Value::Object(o) => o.values_mut().for_each(zeroize_json),
        _ => {}
    }
}

#[cfg(test)]
mod tests;
