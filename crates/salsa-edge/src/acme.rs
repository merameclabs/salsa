//! The edge's certificate from an ACME server (RFC 8555): Let's Encrypt's, or another directory's
//! (`salsa serve --acme`), for the public URL's name, got and renewed while the edge serves.
//!
//! - **The challenge is TLS-ALPN-01** (RFC 8737), answered on the edge's own listener: the ACME
//!   server connects to the name's port 443 and asks for `acme-tls/1`, and [`Certs`] answers with
//!   the challenge's certificate. Nothing else listens, and port 80 needn't reach Salsa.
//! - **The files** are in `<state>/acme/` (0700), which the edge's sandbox lets it write:
//!   `account.pem`, the account's P-256 key, and `key.pem` and `cert.pem`, the certificate's key
//!   and its chain, and `directory`, the URL they came from (a certificate from another directory
//!   is ordered again). Each key is 0600, written whole or not at all, and never logged. The
//!   account is looked up by its key at each order (`newAccount` answers with the one it has).
//! - **Renewal:** once a third of the certificate's life is left, an order is made for a new key
//!   and certificate, which [`Certs`] serves to each new connection from then on. Connections
//!   already open keep theirs: nothing restarts.
//! - **A failure** is logged with why and what to change ([`Failure`]), then tried again after
//!   [`RETRY_FIRST`], doubling up to [`RETRY_MAX`] (or the server's `Retry-After`, if later). The
//!   certificate the edge has meanwhile goes on being served, until it ends; before the first,
//!   it serves its self-signed one (`tls`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use salsa_control::oidc::http::{Answer, HyperClient};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use url::Url;
use zeroize::Zeroizing;

use crate::tls::{CertInfo, write_atomically};

/// Let's Encrypt's directory: `--acme letsencrypt`.
pub const LETS_ENCRYPT: &str = "https://acme-v02.api.letsencrypt.org/directory";
/// Let's Encrypt's staging directory, whose certificates no browser trusts: `--acme
/// letsencrypt-staging`, for trying things without its rate limits.
pub const LETS_ENCRYPT_STAGING: &str = "https://acme-staging-v02.api.letsencrypt.org/directory";
/// The ALPN protocol of TLS-ALPN-01 (RFC 8737).
pub const ACME_TLS_ALPN: &[u8] = b"acme-tls/1";

/// The first wait after a failure, doubled at each one after it up to [`RETRY_MAX`]. Let's
/// Encrypt allows 5 failed validations of a name an hour: this makes at most 5 in the first.
pub const RETRY_FIRST: Duration = Duration::from_secs(120);
pub const RETRY_MAX: Duration = Duration::from_secs(3600);
/// How long one request to the ACME server may take, connecting included.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// How long an authorization or an order may stay pending or processing.
const PROCESSING_TIMEOUT: Duration = Duration::from_secs(120);
/// A renewal this late (seconds) needs the admin: its orders have failed, each logged, for an
/// hour, past the backoff's first waits.
pub const OVERDUE_S: i64 = 3600;

/// `--acme`, `--acme-email` and `--acme-ca-file`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub directory: Url,
    /// The account's contact, if the operator gave one: the ACME server's mail about the account.
    pub email: Option<String>,
    /// The certificates to trust for the ACME server's own TLS, beside the web PKI's: a private
    /// ACME server's (step-ca's, Pebble's).
    pub ca_file: Option<PathBuf>,
}

/// `--acme`'s value: `letsencrypt`, `letsencrypt-staging`, or a directory's https URL.
pub fn directory(value: &str) -> Result<Url, String> {
    let url = match value {
        "letsencrypt" => LETS_ENCRYPT,
        "letsencrypt-staging" => LETS_ENCRYPT_STAGING,
        other => other,
    };
    match Url::parse(url) {
        Ok(url) if url.scheme() == "https" && url.host().is_some() => Ok(url),
        _ => Err(format!(
            "{value:?} isn't letsencrypt, letsencrypt-staging or an ACME directory's https URL"
        )),
    }
}

/// `--acme-email`: an address, which the account's contact names as `mailto:`.
pub fn email(value: &str) -> Result<String, String> {
    let ok = value.split_once('@').is_some_and(|(local, domain)| {
        !local.is_empty() && domain.contains('.') && !domain.contains('@')
    }) && !value
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, ',' | '?' | '%'));
    if ok {
        Ok(value.to_owned())
    } else {
        Err(format!("{value:?} isn't an email address"))
    }
}

/// The files in `<state>/acme/`.
#[derive(Debug, Clone)]
pub struct Paths {
    pub dir: PathBuf,
    pub account: PathBuf,
    pub key: PathBuf,
    pub cert: PathBuf,
    /// The URL of the directory the certificate came from: one from another (Let's Encrypt
    /// staging's, before `--acme letsencrypt`) is ordered again.
    pub directory: PathBuf,
}

impl Paths {
    pub fn new(state_dir: &Path) -> Self {
        let dir = state_dir.join("acme");
        Self {
            account: dir.join("account.pem"),
            key: dir.join("key.pem"),
            cert: dir.join("cert.pem"),
            directory: dir.join("directory"),
            dir,
        }
    }
}

/// What the listener serves: the certificate of the moment to every connection, and a
/// challenge's certificate to the ACME server's (ALPN `acme-tls/1`) for the name it asks.
#[derive(Debug)]
pub(crate) struct Certs {
    current: RwLock<Arc<CertifiedKey>>,
    challenges: Mutex<HashMap<String, Arc<CertifiedKey>>>,
}

impl Certs {
    fn new(current: Arc<CertifiedKey>) -> Self {
        Self {
            current: RwLock::new(current),
            challenges: Mutex::default(),
        }
    }

    fn set(&self, certified: Arc<CertifiedKey>) {
        *self.current.write().unwrap_or_else(|e| e.into_inner()) = certified;
    }

    fn challenge(&self, name: &str, certified: Option<Arc<CertifiedKey>>) {
        let mut challenges = self.challenges.lock().unwrap_or_else(|e| e.into_inner());
        match certified {
            Some(c) => challenges.insert(name.to_owned(), c),
            None => challenges.remove(name),
        };
    }
}

impl ResolvesServerCert for Certs {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let acme = hello
            .alpn()
            .is_some_and(|mut protocols| protocols.any(|p| p == ACME_TLS_ALPN));
        if acme {
            let name = hello.server_name()?.to_ascii_lowercase();
            let challenges = self.challenges.lock().unwrap_or_else(|e| e.into_inner());
            return challenges.get(&name).cloned();
        }
        Some(
            self.current
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        )
    }
}

/// Why an order failed, and what the operator should change: what the log says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    pub(crate) why: String,
    pub(crate) change: String,
    /// The ACME server's `Retry-After`, if it gave one.
    pub(crate) retry_after: Option<Duration>,
}

impl Failure {
    fn new(why: impl Into<String>, change: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            change: change.into(),
            retry_after: None,
        }
    }
}

/// An RFC 7807 problem document, as ACME's errors are.
#[derive(Debug, Default, serde::Deserialize)]
struct Problem {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    detail: String,
}

impl Problem {
    /// The type without ACME's `urn:ietf:params:acme:error:`.
    fn short(&self) -> &str {
        self.kind
            .strip_prefix("urn:ietf:params:acme:error:")
            .unwrap_or(&self.kind)
    }
}

/// The edge's ACME client and the certificate it gets.
pub(crate) struct Acme {
    settings: Settings,
    /// The public URL's host.
    name: String,
    paths: Paths,
    certs: Arc<Certs>,
    http: HyperClient,
    account: ring::signature::EcdsaKeyPair,
    /// What [`Certs`] serves of ACME's: `None` before the first.
    current: Mutex<Option<CertInfo>>,
    /// What [`Certs`] served at the start: `acme/`'s, or the self-signed one until the first comes.
    first: CertInfo,
}

/// The ACME server's directory: the URLs of RFC 8555, section 7.1.1, that Salsa uses.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Directory {
    new_nonce: Url,
    new_account: Url,
    new_order: Url,
}

impl Acme {
    /// Before the sandbox: makes `<state>/acme/` and the account's key if they are missing, and
    /// reads the certificate there if it is one for `name` that hasn't ended; else the edge serves
    /// its self-signed one until the first comes. Returns the client and what the listener serves.
    pub(crate) fn prepare(
        state_dir: &Path,
        settings: Settings,
        name: &str,
        version: &str,
    ) -> Result<(Self, Arc<Certs>)> {
        use std::os::unix::fs::DirBuilderExt;
        let paths = Paths::new(state_dir);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&paths.dir)
            .with_context(|| format!("creating {}", paths.dir.display()))?;
        let account = account_key(&paths.account)?;
        let mut roots = Vec::new();
        if let Some(ca_file) = &settings.ca_file {
            roots = CertificateDer::pem_file_iter(ca_file)
                .and_then(|it| it.collect::<Result<Vec<_>, _>>())
                .map_err(|e| anyhow!("--acme-ca-file {}: {e}", ca_file.display()))?;
            anyhow::ensure!(
                !roots.is_empty(),
                "--acme-ca-file {} holds no certificate",
                ca_file.display()
            );
        }
        let http = HyperClient::new(&roots, version)?;
        let now = salsa_control::store::now();
        let (served, first, current) = match stored(&paths, name, &settings.directory, now) {
            Ok(Some((certified, info))) => {
                tracing::info!(
                    %name,
                    sha256 = %info.sha256,
                    not_after = %salsa_control::store::rfc3339(info.not_after),
                    "ACME: serving the certificate in acme/"
                );
                (Arc::new(certified), info.clone(), Some(info))
            }
            stored => {
                if let Err(e) = stored {
                    tracing::warn!(error = %format!("{e:#}"), "ACME: the certificate in acme/ isn't usable");
                }
                tracing::info!(
                    %name,
                    "ACME: no certificate yet: serving the self-signed one until it comes"
                );
                let (certs, key) = crate::tls::load_or_create_dev_cert(state_dir)?;
                let first =
                    crate::tls::leaf_info(certs.first().context("no self-signed certificate")?)?;
                (Arc::new(certified_key(certs, &key)?), first, None)
            }
        };
        let certs = Arc::new(Certs::new(served));
        let acme = Self {
            settings,
            name: name.to_ascii_lowercase(),
            paths,
            certs: certs.clone(),
            http,
            account,
            current: Mutex::new(current),
            first,
        };
        Ok((acme, certs))
    }

    /// When the certificate of the moment should be renewed (Unix seconds): once a third of its
    /// life is left; now when there is none.
    pub(crate) fn renew_at(&self) -> i64 {
        self.current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map_or(0, renew_at)
    }

    /// What the edge serves at `now`, as the admin's Operations page says it: the ACME server's
    /// certificate (`acme`), which needs the admin once its renewal is [`OVERDUE_S`] late; or,
    /// before the first comes, the self-signed one in its place (`acme_waiting`), which does.
    pub(crate) fn serving(&self, now: i64) -> (&'static str, CertInfo, bool) {
        match &*self.current.lock().unwrap_or_else(|e| e.into_inner()) {
            Some(info) => ("acme", info.clone(), overdue(info, now)),
            None => ("acme_waiting", self.first.clone(), true),
        }
    }

    /// Gets and renews the certificate until `stop`: each order when [`Acme::renew_at`] comes, and
    /// after a failure, again after a wait that doubles.
    pub(crate) async fn run(self: Arc<Self>, stop: CancellationToken) {
        tracing::info!(
            name = %self.name,
            directory = %self.settings.directory,
            "ACME: the certificate comes from the ACME server, by the tls-alpn-01 challenge on \
             this listener (the server checks the name on its port 443)"
        );
        let mut failures = 0u32;
        loop {
            let wait = self.renew_at() - salsa_control::store::now();
            if wait > 0 {
                tokio::select! {
                    _ = stop.cancelled() => return,
                    _ = tokio::time::sleep(Duration::from_secs(wait.unsigned_abs())) => {}
                }
            }
            let failure = tokio::select! {
                _ = stop.cancelled() => return,
                got = self.obtain() => match got.and_then(|()| self.not_due()) {
                    Ok(()) => {
                        failures = 0;
                        continue;
                    }
                    Err(failure) => failure,
                },
            };
            failures += 1;
            let backoff = RETRY_FIRST
                .saturating_mul(1 << (failures - 1).min(10))
                .min(RETRY_MAX);
            let retry = failure.retry_after.map_or(backoff, |r| r.max(backoff));
            let serving = match &*self.current.lock().unwrap_or_else(|e| e.into_inner()) {
                Some(info) if info.not_after > salsa_control::store::now() => format!(
                    "the certificate it has, until it ends at {}",
                    salsa_control::store::rfc3339(info.not_after)
                ),
                Some(_) => "the certificate it had, which has ended".to_owned(),
                None => "the self-signed certificate".to_owned(),
            };
            tracing::error!(
                name = %self.name,
                directory = %self.settings.directory,
                why = %failure.why,
                change = %failure.change,
                retry_in_s = retry.as_secs(),
                serving = %serving,
                "ACME: the order failed"
            );
            tokio::select! {
                _ = stop.cancelled() => return,
                _ = tokio::time::sleep(retry) => {}
            }
        }
    }

    /// After an order: a failure if the new certificate is due for renewal already, which this
    /// host's clock says when it is ahead. Without it the loop would order again at once, each
    /// time, until the ACME server's limit on certificates for the name stops it (Let's Encrypt's
    /// is 5 a week).
    fn not_due(&self) -> Result<(), Failure> {
        let current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        match current.as_ref() {
            Some(info) => due_already(info, &self.name, salsa_control::store::now()),
            None => Ok(()),
        }
    }

    /// One order: a new key and certificate for the name, written to `acme/` and served.
    pub(crate) async fn obtain(&self) -> Result<(), Failure> {
        tracing::info!(name = %self.name, directory = %self.settings.directory, "ACME: ordering a certificate");
        let mut session = self.session().await?;
        let (order_url, mut order) = session
            .post(
                &session.directory.new_order.clone(),
                Some(&json!({"identifiers": [{"type": "dns", "value": self.name}]})),
            )
            .await
            .and_then(|answer| {
                let location = location(&answer)?;
                Ok((location, json_of(&answer)?))
            })?;
        for authz in urls(&order, "authorizations")? {
            self.authorize(&mut session, &authz).await?;
        }
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
            .map_err(|e| Failure::new(format!("making the key: {e}"), "this is Salsa's bug"))?;
        let csr = rcgen::CertificateParams::new(vec![self.name.clone()])
            .and_then(|params| params.serialize_request(&key))
            .map_err(|e| Failure::new(format!("making the request: {e}"), "this is Salsa's bug"))?;
        let finalize = url_of(&order, "finalize")?;
        session
            .post(
                &finalize,
                Some(&json!({"csr": URL_SAFE_NO_PAD.encode(csr.der())})),
            )
            .await?;
        let deadline = tokio::time::Instant::now() + PROCESSING_TIMEOUT;
        loop {
            match order["status"].as_str() {
                Some("valid") => break,
                Some("pending" | "ready" | "processing") => {}
                status => {
                    return Err(Failure::new(
                        format!(
                            "the order for {} is {}: {}",
                            self.name,
                            status.unwrap_or("without a status"),
                            order.get("error").unwrap_or(&Value::Null)
                        ),
                        "see the ACME server's error; Salsa orders again",
                    ));
                }
            }
            if tokio::time::Instant::now() > deadline {
                return Err(Failure::new(
                    format!(
                        "the ACME server didn't issue the certificate for {} within {} s",
                        self.name,
                        PROCESSING_TIMEOUT.as_secs()
                    ),
                    "nothing, if it is busy: Salsa orders again",
                ));
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            order = json_of(&session.post(&order_url, None).await?)?;
        }
        let chain = session.post(&url_of(&order, "certificate")?, None).await?;
        self.install(&chain.body, &key)
    }

    /// Answers the authorization at `url`, if it isn't valid already: the tls-alpn-01
    /// challenge's certificate served for the name while the ACME server checks it.
    async fn authorize(&self, session: &mut Session<'_>, url: &Url) -> Result<(), Failure> {
        let authz = json_of(&session.post(url, None).await?)?;
        if authz["status"] == "valid" {
            return Ok(());
        }
        let challenge = authz["challenges"]
            .as_array()
            .and_then(|all| all.iter().find(|c| c["type"] == "tls-alpn-01"))
            .ok_or_else(|| {
                Failure::new(
                    format!(
                        "the ACME server offers no tls-alpn-01 challenge for {}",
                        self.name
                    ),
                    "use an ACME server that offers tls-alpn-01 (Let's Encrypt does)",
                )
            })?;
        let token = challenge["token"].as_str().unwrap_or_default();
        let digest = Sha256::digest(format!("{token}.{}", self.thumbprint()));
        self.certs
            .challenge(&self.name, Some(Arc::new(self.challenge_cert(&digest)?)));
        let answered = self
            .validate(session, url, &url_of(challenge, "url")?)
            .await;
        self.certs.challenge(&self.name, None);
        answered
    }

    /// Tells the ACME server the challenge at `challenge` is ready, then waits for the
    /// authorization at `authz` to end pending.
    async fn validate(
        &self,
        session: &mut Session<'_>,
        authz: &Url,
        challenge: &Url,
    ) -> Result<(), Failure> {
        session.post(challenge, Some(&json!({}))).await?;
        let deadline = tokio::time::Instant::now() + PROCESSING_TIMEOUT;
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let now = json_of(&session.post(authz, None).await?)?;
            match now["status"].as_str() {
                Some("valid") => return Ok(()),
                Some("pending") if tokio::time::Instant::now() < deadline => {}
                Some("pending") => {
                    return Err(Failure::new(
                        format!(
                            "the ACME server didn't check {} within {} s",
                            self.name,
                            PROCESSING_TIMEOUT.as_secs()
                        ),
                        "nothing, if it is busy: Salsa orders again",
                    ));
                }
                _ => {
                    let error = now["challenges"]
                        .as_array()
                        .and_then(|all| all.iter().find(|c| c["type"] == "tls-alpn-01"))
                        .map(|c| c["error"].clone())
                        .unwrap_or_default();
                    let problem: Problem = serde_json::from_value(error).unwrap_or_default();
                    return Err(Failure::new(
                        format!(
                            "{} doesn't reach this Salsa: the ACME server's check failed ({}: {})",
                            self.name,
                            problem.short(),
                            problem.detail
                        ),
                        format!(
                            "point {}'s DNS at this host, and let its port 443 reach Salsa's \
                             listener (in a container, publish it as 443: -p 443:8443); the \
                             ACME server connects there with ALPN acme-tls/1, so a proxy in \
                             front must pass TLS through whole",
                            self.name
                        ),
                    ));
                }
            }
        }
    }

    /// The challenge's certificate for the key authorization's digest (RFC 8737, section 3).
    fn challenge_cert(&self, digest: &[u8]) -> Result<CertifiedKey, Failure> {
        let bug = |e: rcgen::Error| {
            Failure::new(
                format!("the challenge's certificate: {e}"),
                "this is Salsa's bug",
            )
        };
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).map_err(bug)?;
        let mut params = rcgen::CertificateParams::new(vec![self.name.clone()]).map_err(bug)?;
        params.custom_extensions = vec![rcgen::CustomExtension::new_acme_identifier(digest)];
        let cert = params.self_signed(&key).map_err(bug)?;
        let der = PrivateKeyDer::try_from(key.serialize_der()).map_err(|e| {
            Failure::new(format!("the challenge's key: {e}"), "this is Salsa's bug")
        })?;
        // Not `certified_key`: its check of the pair parses the certificate, and refuses the
        // critical acmeIdentifier extension.
        let signing = rustls::crypto::ring::sign::any_supported_type(&der).map_err(|e| {
            Failure::new(format!("the challenge's key: {e}"), "this is Salsa's bug")
        })?;
        Ok(CertifiedKey::new(vec![cert.der().clone()], signing))
    }

    /// Writes the new key and chain to `acme/`, then serves them.
    fn install(&self, chain: &[u8], key: &rcgen::KeyPair) -> Result<(), Failure> {
        let bad = |e: String| {
            Failure::new(
                format!("the ACME server's certificate for {}: {e}", self.name),
                "see the ACME server's answer; Salsa orders again",
            )
        };
        let certs = CertificateDer::pem_slice_iter(chain)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| bad(e.to_string()))?;
        let key_pem = Zeroizing::new(key.serialize_pem());
        let key_der =
            PrivateKeyDer::from_pem_slice(key_pem.as_bytes()).map_err(|e| bad(e.to_string()))?;
        let certified = certified_key(certs, &key_der).map_err(|e| bad(format!("{e:#}")))?;
        let info = check_leaf(&certified, &self.name).map_err(|e| bad(format!("{e:#}")))?;
        let write = |e: anyhow::Error| {
            Failure::new(
                format!(
                    "writing the certificate to {}: {e:#}",
                    self.paths.dir.display()
                ),
                "make the state directory writable by Salsa's user",
            )
        };
        write_atomically(&self.paths.key, key_pem.as_bytes(), 0o600).map_err(write)?;
        write_atomically(&self.paths.cert, chain, 0o644).map_err(write)?;
        let directory = self.settings.directory.as_str().as_bytes();
        write_atomically(&self.paths.directory, directory, 0o644).map_err(write)?;
        self.certs.set(Arc::new(certified));
        let renew = salsa_control::store::rfc3339(renew_at(&info));
        tracing::info!(
            name = %self.name,
            sha256 = %info.sha256,
            not_after = %salsa_control::store::rfc3339(info.not_after),
            renew_at = %renew,
            "ACME: serving a new certificate"
        );
        *self.current.lock().unwrap_or_else(|e| e.into_inner()) = Some(info);
        Ok(())
    }

    /// The account key's JWK, with its members in the order RFC 7638's thumbprint takes them.
    fn jwk(&self) -> String {
        use ring::signature::KeyPair as _;
        let point = self.account.public_key().as_ref();
        // An uncompressed P-256 point: 0x04, then x and y of 32 bytes each.
        let (x, y) = point[1..].split_at(32);
        format!(
            r#"{{"crv":"P-256","kty":"EC","x":"{}","y":"{}"}}"#,
            URL_SAFE_NO_PAD.encode(x),
            URL_SAFE_NO_PAD.encode(y)
        )
    }

    fn thumbprint(&self) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(self.jwk()))
    }

    /// The directory, a nonce and the account (made, or found by its key).
    async fn session(&self) -> Result<Session<'_>, Failure> {
        let unreachable = |e: String| {
            Failure::new(
                format!("the ACME directory {}: {e}", self.settings.directory),
                "check --acme's URL (SALSA_ACME), and that this host reaches it: its DNS, a \
                 firewall, a proxy",
            )
        };
        let answer = self
            .http
            .jose(&self.settings.directory, None, REQUEST_TIMEOUT)
            .await
            .map_err(unreachable)?;
        if answer.status != 200 {
            return Err(problem_failure(&answer, &self.name));
        }
        let directory: Directory = serde_json::from_slice(&answer.body)
            .map_err(|e| unreachable(format!("isn't an ACME directory: {e}")))?;
        let mut session = Session {
            acme: self,
            directory,
            nonce: None,
            kid: None,
        };
        let mut account = json!({"termsOfServiceAgreed": true});
        if let Some(email) = &self.settings.email {
            account["contact"] = json!([format!("mailto:{email}")]);
        }
        let new_account = session.directory.new_account.clone();
        let answer = session.post(&new_account, Some(&account)).await?;
        session.kid = Some(location(&answer)?.to_string());
        Ok(session)
    }
}

/// An order's requests, signed with the account's key.
struct Session<'a> {
    acme: &'a Acme,
    directory: Directory,
    nonce: Option<String>,
    /// The account's URL, once it is known.
    kid: Option<String>,
}

impl Session<'_> {
    /// POSTs `payload` to `url` as a JWS (a POST-as-GET without one): its answer, if it is a
    /// success. A `badNonce` is tried again with the nonce it came with, as RFC 8555 says to.
    async fn post(&mut self, url: &Url, payload: Option<&Value>) -> Result<Answer, Failure> {
        let mut tries = 0;
        loop {
            let nonce = match self.nonce.take() {
                Some(nonce) => nonce,
                None => self.new_nonce().await?,
            };
            let body = self.jws(url, &nonce, payload)?;
            let answer = self
                .acme
                .http
                .jose(url, Some(body.as_bytes()), REQUEST_TIMEOUT)
                .await
                .map_err(|e| {
                    Failure::new(
                        format!("the ACME server: {e}"),
                        "nothing, if it was down a moment: Salsa orders again",
                    )
                })?;
            self.nonce = header(&answer, "replay-nonce");
            if (200..300).contains(&answer.status) {
                return Ok(answer);
            }
            let problem: Problem = serde_json::from_slice(&answer.body).unwrap_or_default();
            tries += 1;
            if problem.short() == "badNonce" && tries < 3 {
                continue;
            }
            return Err(problem_failure(&answer, &self.acme.name));
        }
    }

    async fn new_nonce(&self) -> Result<String, Failure> {
        let answer = self
            .acme
            .http
            .jose(&self.directory.new_nonce, None, REQUEST_TIMEOUT)
            .await
            .map_err(|e| {
                Failure::new(
                    format!("the ACME server's nonce: {e}"),
                    "nothing, if it was down a moment: Salsa orders again",
                )
            })?;
        header(&answer, "replay-nonce").ok_or_else(|| {
            Failure::new(
                "the ACME server gave no nonce",
                "check --acme's URL: it names a directory that isn't ACME's",
            )
        })
    }

    /// The flattened JWS of `payload` for `url` (RFC 8555, section 6.2): ES256, with the account's
    /// URL once it is known, else its key.
    fn jws(&self, url: &Url, nonce: &str, payload: Option<&Value>) -> Result<String, Failure> {
        let key = match &self.kid {
            Some(kid) => format!(r#""kid":{}"#, json!(kid)),
            None => format!(r#""jwk":{}"#, self.acme.jwk()),
        };
        let protected = format!(
            r#"{{"alg":"ES256",{key},"nonce":{},"url":{}}}"#,
            json!(nonce),
            json!(url.as_str())
        );
        let protected = URL_SAFE_NO_PAD.encode(protected);
        let payload = payload.map_or_else(String::new, |p| URL_SAFE_NO_PAD.encode(p.to_string()));
        let signature = self
            .acme
            .account
            .sign(
                &ring::rand::SystemRandom::new(),
                format!("{protected}.{payload}").as_bytes(),
            )
            .map_err(|_| {
                Failure::new(
                    "signing with the account's key failed",
                    "this is Salsa's bug",
                )
            })?;
        Ok(json!({
            "protected": protected,
            "payload": payload,
            "signature": URL_SAFE_NO_PAD.encode(signature.as_ref()),
        })
        .to_string())
    }
}

/// What the log says of an error answer: by its problem's type, why, and what to change.
fn problem_failure(answer: &Answer, name: &str) -> Failure {
    let problem: Problem = serde_json::from_slice(&answer.body).unwrap_or_default();
    let why = if problem.kind.is_empty() {
        format!("the ACME server answered {}", answer.status)
    } else {
        format!(
            "the ACME server refused: {}: {}",
            problem.short(),
            problem.detail
        )
    };
    let change = match problem.short() {
        "rateLimited" => "wait: the ACME server limits how often it issues for a name and an \
                          account (Let's Encrypt's: letsencrypt.org/docs/rate-limits), and Salsa \
                          tries again after the wait it gives; while trying things, use \
                          SALSA_ACME=letsencrypt-staging"
            .to_owned(),
        "rejectedIdentifier" | "unsupportedIdentifier" | "caa" => format!(
            "give a public URL whose name the ACME server issues for: a public DNS name, whose \
             CAA records (if it has any) allow the ACME server; {name} isn't one"
        ),
        "invalidContact" | "unsupportedContact" => {
            "give another --acme-email (SALSA_ACME_EMAIL), or none".to_owned()
        }
        "externalAccountRequired" => {
            "use an ACME server that needs no external account binding: Salsa has none to give"
                .to_owned()
        }
        "userActionRequired" => {
            "see the ACME server's detail: its terms may have changed".to_owned()
        }
        _ => "see the ACME server's detail; Salsa tries again".to_owned(),
    };
    let retry_after = header(answer, "retry-after")
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(Duration::from_secs);
    Failure {
        why,
        change,
        retry_after,
    }
}

fn header(answer: &Answer, name: &str) -> Option<String> {
    answer
        .headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

fn malformed(what: impl std::fmt::Display) -> Failure {
    Failure::new(
        format!("the ACME server's answer {what}"),
        "check --acme's URL: it may name a server that isn't ACME's",
    )
}

fn location(answer: &Answer) -> Result<Url, Failure> {
    header(answer, "location")
        .and_then(|l| Url::parse(&l).ok())
        .ok_or_else(|| malformed("has no Location"))
}

fn json_of(answer: &Answer) -> Result<Value, Failure> {
    serde_json::from_slice(&answer.body).map_err(|e| malformed(format!("isn't JSON: {e}")))
}

fn url_of(object: &Value, member: &str) -> Result<Url, Failure> {
    object[member]
        .as_str()
        .and_then(|u| Url::parse(u).ok())
        .ok_or_else(|| malformed(format!("has no {member}")))
}

fn urls(object: &Value, member: &str) -> Result<Vec<Url>, Failure> {
    object[member]
        .as_array()
        .ok_or_else(|| malformed(format!("has no {member}")))?
        .iter()
        .map(|u| {
            u.as_str()
                .and_then(|u| Url::parse(u).ok())
                .ok_or_else(|| malformed(format!("has a bad URL in {member}")))
        })
        .collect()
}

/// When a certificate valid from `not_before` to `not_after` should be renewed: once a third of
/// its life is left.
fn renew_at(info: &CertInfo) -> i64 {
    info.not_after - (info.not_after - info.not_before) / 3
}

/// Whether the renewal of `info` is [`OVERDUE_S`] late at `now`.
pub(crate) fn overdue(info: &CertInfo, now: i64) -> bool {
    now - renew_at(info) >= OVERDUE_S
}

/// A failure if a certificate just issued is due for renewal at `now` ([`Acme::not_due`]).
pub(crate) fn due_already(info: &CertInfo, name: &str, now: i64) -> Result<(), Failure> {
    if renew_at(info) > now {
        return Ok(());
    }
    Err(Failure::new(
        format!(
            "the certificate just issued for {name}, valid from {} to {}, is due for renewal \
             already by this host's clock ({})",
            salsa_control::store::rfc3339(info.not_before),
            salsa_control::store::rfc3339(info.not_after),
            salsa_control::store::rfc3339(now)
        ),
        "set this host's clock right (NTP): Salsa serves the certificate meanwhile, and orders \
         again after the wait, not at once",
    ))
}

/// The account's key in `path`, made (P-256, 0600) if there is none.
fn account_key(path: &Path) -> Result<ring::signature::EcdsaKeyPair> {
    use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
    if !path.exists() {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
        write_atomically(path, Zeroizing::new(key.serialize_pem()).as_bytes(), 0o600)?;
        tracing::info!(path = %path.display(), "ACME: made the account's key");
    }
    let der = PrivateKeyDer::from_pem_file(path)
        .map_err(|e| anyhow!("the ACME account's key {}: {e}", path.display()))?;
    let PrivateKeyDer::Pkcs8(der) = der else {
        anyhow::bail!("the ACME account's key {} isn't PKCS#8", path.display());
    };
    EcdsaKeyPair::from_pkcs8(
        &ECDSA_P256_SHA256_FIXED_SIGNING,
        der.secret_pkcs8_der(),
        &ring::rand::SystemRandom::new(),
    )
    .map_err(|e| anyhow!("the ACME account's key {}: {e}", path.display()))
}

fn certified_key(
    certs: Vec<CertificateDer<'static>>,
    key: &PrivateKeyDer<'_>,
) -> Result<CertifiedKey> {
    let signing = rustls::crypto::ring::sign::any_supported_type(key)?;
    let certified = CertifiedKey::new(certs, signing);
    certified.keys_match()?;
    Ok(certified)
}

/// The leaf's validity and SHA-256, if it is for `name`.
fn check_leaf(certified: &CertifiedKey, name: &str) -> Result<CertInfo> {
    let leaf = certified.end_entity_cert()?;
    let parsed = rustls::server::ParsedCertificate::try_from(leaf)?;
    let server_name = ServerName::try_from(name.to_owned())?;
    rustls::client::verify_server_name(&parsed, &server_name)
        .map_err(|_| anyhow!("it isn't for {name}"))?;
    let (_, cert) =
        x509_parser::parse_x509_certificate(leaf.as_ref()).map_err(|e| anyhow!("{e}"))?;
    Ok(CertInfo {
        sha256: salsa_ipc::hex(&Sha256::digest(leaf.as_ref())),
        not_before: cert.validity().not_before.timestamp(),
        not_after: cert.validity().not_after.timestamp(),
    })
}

/// The certificate in `acme/`, if there is one for `name` from `directory` that hasn't ended at
/// `now`.
fn stored(
    paths: &Paths,
    name: &str,
    directory: &Url,
    now: i64,
) -> Result<Option<(CertifiedKey, CertInfo)>> {
    if !paths.cert.exists() || !paths.key.exists() {
        return Ok(None);
    }
    let from = std::fs::read_to_string(&paths.directory).unwrap_or_default();
    if from != directory.as_str() {
        tracing::info!(
            %name,
            from = %from,
            directory = %directory,
            "ACME: the certificate in acme/ is another directory's: ordering one"
        );
        return Ok(None);
    }
    let certs = CertificateDer::pem_file_iter(&paths.cert)
        .and_then(|it| it.collect::<Result<Vec<_>, _>>())
        .with_context(|| format!("reading {}", paths.cert.display()))?;
    let key = PrivateKeyDer::from_pem_file(&paths.key)
        .with_context(|| format!("reading {}", paths.key.display()))?;
    let certified = certified_key(certs, &key)?;
    let info = match check_leaf(&certified, name) {
        Ok(info) => info,
        Err(e) => {
            tracing::info!(%name, error = %format!("{e:#}"), "ACME: the certificate in acme/ is another name's: ordering one");
            return Ok(None);
        }
    };
    Ok((info.not_after > now).then_some((certified, info)))
}
