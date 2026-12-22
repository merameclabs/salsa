//! The edge's certificate.
//!
//! - **`[tls]`**: a configured certificate chain and key, read at startup.
//!   The key file may have no group or other permission bits, and the key must be the leaf's. In
//!   login mode the leaf must cover the public URL's host. Expiry and the chain are the browser's
//!   to judge. Renewal needs a restart: the edge's sandbox reads no file after its start. Within
//!   [`TLS_WARN_DAYS`] of its end the edge warns, in the log once a day ([`watch`]) and on the
//!   admin's Operations page.
//! - **`--acme`:** the certificate an ACME server gives for the public URL's name, renewed while
//!   the edge serves (`acme`).
//! - **Without it:** a self-signed ECDSA P-256 certificate for `localhost`, `127.0.0.1` and
//!   `::1`, kept under `<state-dir>/tls/` and reused across restarts: valid
//!   [`DEV_CERT_DAYS`] from an hour before it is made, with `digitalSignature` and `serverAuth`,
//!   as Apple's platforms require. Each start makes a new one in its place when a file is missing,
//!   when fewer than [`DEV_CERT_RENEW_DAYS`] remain or it has expired (`expiring`), or when it is
//!   valid for longer than [`DEV_CERT_DAYS`] (`no_expiry`: every one an older build made). A
//!   server that runs into those 30 days renews it while it serves ([`watch`]): the supervisor,
//!   which may write `tls/` as the sandboxed edge may not, makes the new files and sends them, and
//!   new connections get the new certificate ([`Served`]), which a Salsa client's code pins from
//!   then on.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use rustls::ServerConfig;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::config::TlsFiles;

/// The names the dev certificate covers.
pub const DEV_CERT_NAMES: [&str; 3] = ["localhost", "127.0.0.1", "::1"];

/// Where the dev certificate and its key live.
#[derive(Debug, Clone)]
pub struct DevCertPaths {
    pub cert: PathBuf,
    pub key: PathBuf,
}

impl DevCertPaths {
    pub fn new(state_dir: &Path) -> Self {
        let dir = state_dir.join("tls");
        Self {
            cert: dir.join("cert.pem"),
            key: dir.join("key.pem"),
        }
    }
}

/// How long a new self-signed certificate is valid: within the CA/Browser Forum's 398 days and
/// Apple's 825.
pub const DEV_CERT_DAYS: i64 = 397;
/// A start renews the self-signed certificate when fewer days than this remain.
pub const DEV_CERT_RENEW_DAYS: i64 = 30;
/// How far a new self-signed certificate's `notBefore` is backdated, for clocks a little behind
/// (the dev certificate's and QUIC's).
pub(crate) const CERT_BACKDATE_S: i64 = 3600;
const DAY_S: i64 = 86_400;

/// Loads the dev certificate from `state_dir`: made first if a file is missing, and made again in
/// its place when it nears its end or has none.
pub fn load_or_create_dev_cert(
    state_dir: &Path,
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)> {
    let paths = DevCertPaths::new(state_dir);
    ensure_dev_cert(&paths, salsa_control::store::now())?;
    let certs = CertificateDer::pem_file_iter(&paths.cert)
        .and_then(|it| it.collect::<Result<Vec<_>, _>>())
        .with_context(|| format!("reading {}", paths.cert.display()))?;
    anyhow::ensure!(
        !certs.is_empty(),
        "{} holds no certificate",
        paths.cert.display()
    );
    let key = PrivateKeyDer::from_pem_file(&paths.key)
        .with_context(|| format!("reading {}", paths.key.display()))?;
    Ok((certs, key))
}

/// Why a start made a new self-signed certificate in place of the old one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renewal {
    /// Fewer than [`DEV_CERT_RENEW_DAYS`] remained, or it had expired.
    Expiring,
    /// It was valid for longer than [`DEV_CERT_DAYS`].
    NoExpiry,
}

impl Renewal {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Expiring => "expiring",
            Self::NoExpiry => "no_expiry",
        }
    }
}

/// A certificate's SHA-256 (of its DER, lowercase hex) and validity (Unix seconds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertInfo {
    pub sha256: String,
    pub not_before: i64,
    pub not_after: i64,
}

/// The first certificate in the PEM file at `path`. A file that holds none is an error.
pub fn read_cert_info(path: &Path) -> Result<CertInfo> {
    let der = CertificateDer::pem_file_iter(path)
        .and_then(|mut it| it.next().transpose())
        .with_context(|| format!("reading {}", path.display()))?
        .ok_or_else(|| anyhow!("{} holds no certificate", path.display()))?;
    leaf_info(&der).with_context(|| path.display().to_string())
}

/// Why the certificate `info` must be made again at `now`, if it must.
fn renewal(info: &CertInfo, now: i64) -> Option<Renewal> {
    if info.not_after - info.not_before > DEV_CERT_DAYS * DAY_S {
        Some(Renewal::NoExpiry)
    } else if info.not_after - now < DEV_CERT_RENEW_DAYS * DAY_S {
        Some(Renewal::Expiring)
    } else {
        None
    }
}

/// Makes sure `paths` hold a self-signed certificate good at `now` (Unix seconds), making one in
/// place of what is missing, expiring or without an expiry, and logs the one kept. Returns why
/// it renewed one, if it did.
fn ensure_dev_cert(paths: &DevCertPaths, now: i64) -> Result<Option<Renewal>> {
    let old = if paths.cert.exists() && paths.key.exists() {
        Some(read_cert_info(&paths.cert)?)
    } else {
        None
    };
    let reason = old.as_ref().and_then(|info| renewal(info, now));
    let info = match (&old, reason) {
        (Some(info), None) => info.clone(),
        _ => create_dev_cert(paths, now)?,
    };
    let not_after = salsa_control::store::rfc3339(info.not_after);
    if let (Some(old), Some(reason)) = (&old, reason) {
        tracing::info!(
            reason = reason.as_str(),
            old_sha256 = %old.sha256,
            sha256 = %info.sha256,
            not_after = %not_after,
            "renewed the self-signed certificate"
        );
    }
    tracing::info!(sha256 = %info.sha256, not_after = %not_after, "self-signed certificate");
    Ok(reason)
}

/// A configured certificate, read and checked.
pub struct Configured {
    pub certs: Vec<CertificateDer<'static>>,
    pub key: PrivateKeyDer<'static>,
    /// SHA-256 of the leaf's DER, in lowercase hex.
    pub sha256: String,
}

/// Reads `[tls]`'s files: the chain (leaf first) and its key. With `host` (login mode: the public
/// URL's), the leaf must be valid for it, wildcards included. Each error names the key, and the
/// file.
pub fn load_configured(files: &TlsFiles, host: Option<&str>) -> Result<Configured> {
    use std::os::unix::fs::PermissionsExt;
    let (cert_file, key_file) = (files.cert_file.display(), files.key_file.display());
    let mode = fs::metadata(&files.key_file)
        .map_err(|e| anyhow!("[tls] key_file {key_file}: {e}"))?
        .permissions()
        .mode();
    if mode & 0o077 != 0 {
        bail!(
            "[tls] key_file {key_file} is readable or writable by others (mode {:o}); run chmod \
             600 on it",
            mode & 0o777
        );
    }
    let cert_pem =
        fs::read(&files.cert_file).map_err(|e| anyhow!("[tls] cert_file {cert_file}: {e}"))?;
    let key_pem = Zeroizing::new(
        fs::read(&files.key_file).map_err(|e| anyhow!("[tls] key_file {key_file}: {e}"))?,
    );
    let certs = CertificateDer::pem_slice_iter(&cert_pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| anyhow!("[tls] cert_file {cert_file}: {e}"))?;
    let Some(leaf) = certs.first() else {
        bail!("[tls] cert_file {cert_file} holds no certificate");
    };
    let key = match PrivateKeyDer::from_pem_slice(&key_pem) {
        Ok(key) => key,
        Err(rustls::pki_types::pem::Error::NoItemsFound) => {
            bail!("[tls] key_file {key_file} holds no private key")
        }
        Err(e) => bail!("[tls] key_file {key_file}: {e}"),
    };
    let signing = rustls::crypto::ring::sign::any_supported_type(&key)
        .map_err(|e| anyhow!("[tls] key_file {key_file}: {e}"))?;
    match rustls::sign::CertifiedKey::new(certs.clone(), signing).keys_match() {
        Ok(()) | Err(rustls::Error::InconsistentKeys(rustls::InconsistentKeys::Unknown)) => {}
        Err(rustls::Error::InconsistentKeys(_)) => bail!(
            "[tls] key_file {key_file} doesn't match the certificate in cert_file {cert_file}"
        ),
        Err(e) => bail!("[tls] cert_file {cert_file}: {e}"),
    }
    if let Some(host) = host {
        let parsed = rustls::server::ParsedCertificate::try_from(leaf)
            .map_err(|e| anyhow!("[tls] cert_file {cert_file}: {e}"))?;
        let name = ServerName::try_from(host.to_owned())
            .map_err(|e| anyhow!("--public-url's host {host}: {e}"))?;
        if rustls::client::verify_server_name(&parsed, &name).is_err() {
            bail!("[tls] cert_file {cert_file} isn't valid for {host}, --public-url's host");
        }
    }
    let sha256 = salsa_ipc::hex(&Sha256::digest(leaf.as_ref()));
    Ok(Configured { certs, key, sha256 })
}

/// Makes a new key and self-signed certificate valid from an hour before `now` for
/// [`DEV_CERT_DAYS`], writes them (the key 0600, the certificate 0644), and syncs `tls/`.
fn create_dev_cert(paths: &DevCertPaths, now: i64) -> Result<CertInfo> {
    let dir = paths.cert.parent().expect("the cert path has a parent");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("creating {}", dir.display()))?;
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
    let mut params = rcgen::CertificateParams::new(DEV_CERT_NAMES.map(String::from).to_vec())?;
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "Salsa dev (self-signed)");
    let not_before = now - CERT_BACKDATE_S;
    let not_after = not_before + DEV_CERT_DAYS * DAY_S;
    set_validity(&mut params, not_before, not_after);
    params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let cert = params.self_signed(&key)?;
    write_atomically(&paths.key, key.serialize_pem().as_bytes(), 0o600)?;
    write_atomically(&paths.cert, cert.pem().as_bytes(), 0o644)?;
    fs::File::open(dir)
        .and_then(|d| d.sync_all())
        .with_context(|| format!("syncing {}", dir.display()))?;
    tracing::info!(cert = %paths.cert.display(), "created a self-signed dev certificate");
    Ok(CertInfo {
        sha256: salsa_ipc::hex(&Sha256::digest(cert.der().as_ref())),
        not_before,
        not_after,
    })
}

/// Sets a certificate's validity from Unix seconds (a time before 1970 as 1970).
pub(crate) fn set_validity(params: &mut rcgen::CertificateParams, not_before: i64, not_after: i64) {
    let epoch = rcgen::date_time_ymd(1970, 1, 1);
    let at = |t: i64| epoch + std::time::Duration::from_secs(u64::try_from(t).unwrap_or(0));
    params.not_before = at(not_before);
    params.not_after = at(not_after);
}

/// Writes `contents` to a new temporary file with `mode`, then renames it to `path`.
pub(crate) fn write_atomically(path: &Path, contents: &[u8], mode: u32) -> Result<()> {
    let tmp = path.with_extension("tmp");
    // A leftover from a crash may have another mode: start afresh.
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&tmp)
        .with_context(|| format!("creating {}", tmp.display()))?;
    f.write_all(contents)?;
    f.sync_all()?;
    fs::rename(&tmp, path).with_context(|| format!("renaming to {}", path.display()))?;
    Ok(())
}

/// ALPN's name for HTTP/2, which the edge offers first ([`server_config`]).
pub const H2: &[u8] = b"h2";

/// A rustls server config for the edge: TLS 1.2 and 1.3 with ring, HTTP/2 or HTTP/1.1 by ALPN
/// (`h2` first). A client that offers no ALPN (the relay's link, the CLIs) gets HTTP/1.1.
pub fn server_config(
    certs: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> Result<Arc<ServerConfig>> {
    Ok(with_alpn(builder()?.with_single_cert(certs, key)?))
}

/// The edge's server config for `served`, whose certificate may change while it serves.
pub(crate) fn served_config(served: Arc<Served>) -> Result<Arc<ServerConfig>> {
    Ok(with_alpn(builder()?.with_cert_resolver(served)))
}

fn with_alpn(mut config: ServerConfig) -> Arc<ServerConfig> {
    // HTTP/2 lets a browser's tabs share one connection; a WebSocket still takes an HTTP/1.1 one
    // (no extended CONNECT: `serve_http`).
    config.alpn_protocols = vec![H2.to_vec(), b"http/1.1".to_vec()];
    Arc::new(config)
}

/// A `[tls]` certificate this near its end is a warning.
pub const TLS_WARN_DAYS: i64 = 14;
/// How often the edge looks at its certificate's end.
const WATCH_EVERY: std::time::Duration = std::time::Duration::from_secs(3600);

/// Where the certificate the edge serves comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `<state>/tls/`'s, which the server makes and renews.
    SelfSigned,
    /// `[tls]`'s, which the operator replaces.
    Configured,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SelfSigned => "self_signed",
            Self::Configured => "configured",
        }
    }
}

/// The certificate the edge serves now, which a renewal replaces for the connections after it:
/// the TLS acceptor's resolver, and what the Operations page and a Salsa client's code read.
pub struct Served {
    kind: Kind,
    now: std::sync::RwLock<(Arc<rustls::sign::CertifiedKey>, CertInfo)>,
}

impl std::fmt::Debug for Served {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Served")
            .field("kind", &self.kind)
            .field("info", &self.info())
            .finish()
    }
}

impl Served {
    /// The chain `certs` (leaf first) and its key, from `kind`.
    pub fn new(
        kind: Kind,
        certs: Vec<CertificateDer<'static>>,
        key: &PrivateKeyDer<'static>,
    ) -> Result<Self> {
        Ok(Self {
            kind,
            now: std::sync::RwLock::new(certified(certs, key)?),
        })
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The leaf's SHA-256 and validity.
    pub fn info(&self) -> CertInfo {
        self.now.read().unwrap_or_else(|e| e.into_inner()).1.clone()
    }

    /// Serves `certs` and `key` from the next handshake on: their leaf's info.
    pub fn replace(
        &self,
        certs: Vec<CertificateDer<'static>>,
        key: &PrivateKeyDer<'static>,
    ) -> Result<CertInfo> {
        let made = certified(certs, key)?;
        let info = made.1.clone();
        *self.now.write().unwrap_or_else(|e| e.into_inner()) = made;
        Ok(info)
    }
}

impl rustls::server::ResolvesServerCert for Served {
    fn resolve(
        &self,
        _hello: rustls::server::ClientHello<'_>,
    ) -> Option<Arc<rustls::sign::CertifiedKey>> {
        Some(self.now.read().unwrap_or_else(|e| e.into_inner()).0.clone())
    }
}

/// `certs` and `key` as rustls serves them, with the leaf's info.
fn certified(
    certs: Vec<CertificateDer<'static>>,
    key: &PrivateKeyDer<'static>,
) -> Result<(Arc<rustls::sign::CertifiedKey>, CertInfo)> {
    let leaf = certs.first().context("a chain with no certificate")?;
    let info = leaf_info(leaf)?;
    let signing = rustls::crypto::ring::sign::any_supported_type(key)?;
    Ok((
        Arc::new(rustls::sign::CertifiedKey::new(certs, signing)),
        info,
    ))
}

/// A certificate's SHA-256 and validity, from its DER.
pub(crate) fn leaf_info(der: &CertificateDer<'_>) -> Result<CertInfo> {
    let (_, cert) =
        x509_parser::parse_x509_certificate(der.as_ref()).map_err(|e| anyhow!("{e}"))?;
    let validity = cert.validity();
    Ok(CertInfo {
        sha256: salsa_ipc::hex(&Sha256::digest(der.as_ref())),
        not_before: validity.not_before.timestamp(),
        not_after: validity.not_after.timestamp(),
    })
}

/// Whether the certificate `info` of `kind` needs an admin at `now`: a self-signed one the server
/// should renew (under [`DEV_CERT_RENEW_DAYS`] left), or a `[tls]` one under [`TLS_WARN_DAYS`].
pub(crate) fn due(kind: Kind, info: &CertInfo, now: i64) -> bool {
    let days = match kind {
        Kind::SelfSigned => DEV_CERT_RENEW_DAYS,
        Kind::Configured => TLS_WARN_DAYS,
    };
    info.not_after - now < days * DAY_S
}

/// Whole days from `now` to the end of `info` (negative once it has ended).
pub(crate) fn days_left(info: &CertInfo, now: i64) -> i64 {
    (info.not_after - now).div_euclid(DAY_S)
}

/// Renews the self-signed certificate whose SHA-256 is `sha256` in `state_dir`'s `tls/`, making
/// a new one in its place unless the files already hold another; returns the files as they are
/// then (the chain's PEM, the key's PEM). The supervisor's half of a renewal while serving: the
/// edge's sandbox can't write `tls/`.
pub fn renew_dev_cert(state_dir: &Path, sha256: &str) -> Result<(Vec<u8>, Zeroizing<Vec<u8>>)> {
    let paths = DevCertPaths::new(state_dir);
    let old = read_cert_info(&paths.cert)?;
    if old.sha256 == sha256 {
        let info = create_dev_cert(&paths, salsa_control::store::now())?;
        tracing::info!(
            reason = Renewal::Expiring.as_str(),
            old_sha256 = %old.sha256,
            sha256 = %info.sha256,
            not_after = %salsa_control::store::rfc3339(info.not_after),
            "renewed the self-signed certificate while serving"
        );
    }
    let cert =
        fs::read(&paths.cert).with_context(|| format!("reading {}", paths.cert.display()))?;
    let key = Zeroizing::new(
        fs::read(&paths.key).with_context(|| format!("reading {}", paths.key.display()))?,
    );
    Ok((cert, key))
}

/// Looks at the served certificate's end once an hour, until shutdown: a self-signed one due is
/// renewed by the supervisor ([`check`]); a `[tls]` one due is a warning, logged once a day.
pub(crate) async fn watch(state: crate::AppState, served: Arc<Served>) {
    let mut tick = tokio::time::interval(WATCH_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut warned_day = None;
    loop {
        tokio::select! {
            () = state.shutdown.cancelled() => return,
            _ = tick.tick() => {}
        }
        check(
            &state,
            &served,
            salsa_control::store::now(),
            &mut warned_day,
        )
        .await;
    }
}

/// One look at `served` at `now`. `warned_day` is the day (since 1970) of the last warning.
pub(crate) async fn check(
    state: &crate::AppState,
    served: &Served,
    now: i64,
    warned_day: &mut Option<i64>,
) {
    let info = served.info();
    if !due(served.kind(), &info, now) {
        return;
    }
    let not_after = salsa_control::store::rfc3339(info.not_after);
    let days_left = days_left(&info, now);
    match served.kind() {
        Kind::Configured => {
            let day = now.div_euclid(DAY_S);
            if *warned_day != Some(day) {
                *warned_day = Some(day);
                tracing::warn!(
                    sha256 = %info.sha256,
                    %not_after,
                    days_left,
                    hint = "replace [tls] cert_file and key_file, then restart salsa serve",
                    "the [tls] certificate nears its end"
                );
            }
        }
        Kind::SelfSigned => match state.supervisor.renew_certificate(&info.sha256).await {
            Ok((cert, key)) => match chain_and_key(&cert, key.expose())
                .and_then(|(certs, key)| served.replace(certs, &key))
            {
                Ok(new) if new.sha256 != info.sha256 => tracing::info!(
                    old_sha256 = %info.sha256,
                    sha256 = %new.sha256,
                    not_after = %salsa_control::store::rfc3339(new.not_after),
                    "serving the renewed self-signed certificate"
                ),
                Ok(_) => tracing::warn!(
                    sha256 = %info.sha256,
                    %not_after,
                    "the self-signed certificate nears its end, and its renewal gave the same one"
                ),
                Err(e) => tracing::error!(
                    error = %format!("{e:#}"),
                    "the renewed self-signed certificate doesn't load"
                ),
            },
            Err(e) => tracing::error!(
                error = %e,
                sha256 = %info.sha256,
                %not_after,
                days_left,
                "renewing the self-signed certificate failed; it is tried again in an hour"
            ),
        },
    }
}

/// A chain and its key from their PEM.
fn chain_and_key(
    cert: &[u8],
    key: &[u8],
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)> {
    let certs = CertificateDer::pem_slice_iter(cert).collect::<Result<Vec<_>, _>>()?;
    let key = PrivateKeyDer::from_pem_slice(key)?;
    Ok((certs, key))
}

/// A self-signed certificate made in `dir`, served by `state`'s edge: its SHA-256.
#[cfg(test)]
pub(crate) fn test_served(dir: &Path, state: &crate::AppState) -> String {
    let (certs, key) = load_or_create_dev_cert(dir).unwrap();
    let served = Served::new(Kind::SelfSigned, certs, &key).unwrap();
    let sha256 = served.info().sha256;
    state.serving_cert.set(Arc::new(served)).unwrap();
    sha256
}

/// [`server_config`]'s, with the certificate ACME gets: what `certs` serves at each handshake,
/// and `acme-tls/1` offered after HTTP's, for the ACME server's TLS-ALPN-01 checks alone.
pub(crate) fn acme_server_config(certs: Arc<crate::acme::Certs>) -> Result<Arc<ServerConfig>> {
    let mut config = builder()?.with_cert_resolver(certs);
    config.alpn_protocols = vec![
        H2.to_vec(),
        b"http/1.1".to_vec(),
        crate::acme::ACME_TLS_ALPN.to_vec(),
    ];
    Ok(Arc::new(config))
}

fn builder() -> Result<rustls::ConfigBuilder<ServerConfig, rustls::server::WantsServerCert>> {
    Ok(
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()?
            .with_no_client_auth(),
    )
}

#[cfg(test)]
mod tests {
    use salsa_devkit::cert::TestCa;

    use super::*;

    /// The leaf a client is served by `config`, over a pipe.
    async fn served_leaf(config: Arc<ServerConfig>) -> CertInfo {
        let (ours, theirs) = tokio::io::duplex(64 * 1024);
        let acceptor = tokio_rustls::TlsAcceptor::from(config);
        let server = tokio::spawn(async move { acceptor.accept(theirs).await.map(drop) });
        let tls = tokio_rustls::TlsConnector::from(Arc::new(crate::relay::link_tls().unwrap()))
            .connect(ServerName::try_from("localhost").unwrap(), ours)
            .await
            .unwrap();
        let leaf = tls.get_ref().1.peer_certificates().unwrap()[0].clone();
        server.await.unwrap().unwrap();
        leaf_info(&leaf).unwrap()
    }

    /// The supervisor's half of a renewal makes new files only for the certificate the edge named,
    /// and the edge serves what it sends from the next handshake on.
    #[tokio::test]
    async fn a_renewal_is_served_from_the_next_handshake() {
        let dir = tempfile::tempdir().unwrap();
        let (certs, key) = load_or_create_dev_cert(dir.path()).unwrap();
        let served = Arc::new(Served::new(Kind::SelfSigned, certs, &key).unwrap());
        let config = served_config(served.clone()).unwrap();
        let first = served.info();
        assert_eq!(served_leaf(config.clone()).await, first);

        // Files that already hold another than the one named are sent as they are.
        let paths = DevCertPaths::new(dir.path());
        let (cert, _) = renew_dev_cert(dir.path(), &"0".repeat(64)).unwrap();
        assert_eq!(cert, fs::read(&paths.cert).unwrap());
        assert_eq!(read_cert_info(&paths.cert).unwrap(), first, "not renewed");

        let (cert, key) = renew_dev_cert(dir.path(), &first.sha256).unwrap();
        let (certs, key) = chain_and_key(&cert, &key).unwrap();
        let renewed = served.replace(certs, &key).unwrap();
        assert_ne!(renewed.sha256, first.sha256);
        assert!(renewed.not_after >= first.not_after);
        assert_eq!(read_cert_info(&paths.cert).unwrap(), renewed);
        assert_eq!(served_leaf(config).await, renewed, "the next handshake");
        assert_eq!(served.info(), renewed);
    }

    /// The supervisor's renewal, as `salsa serve` gives it (main.rs's).
    fn renew_as_serve_does(
        dir: &Path,
        sha256: &str,
    ) -> Result<salsa_ipc::control::CertificateFiles, String> {
        let (cert, key) = renew_dev_cert(dir, sha256).map_err(|e| format!("{e:#}"))?;
        Ok(salsa_ipc::control::CertificateFiles {
            cert,
            key: salsa_ipc::Secret::new(key.to_vec()),
        })
    }

    /// A serving edge's hourly look: with time left it renews nothing; in the certificate's last
    /// 30 days the supervisor renews the files, and the edge's next connection gets the new one,
    /// which a Salsa client's code pins from then on.
    #[tokio::test]
    async fn a_serving_edge_renews_its_certificate_through_the_supervisor() {
        let dir = tempfile::tempdir().unwrap();
        let state_dir = dir.path().join("state");
        fs::create_dir_all(&state_dir).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let config = crate::EdgeConfig {
            listen: listener.local_addr().unwrap(),
            state_dir: state_dir.clone(),
            dev: true,
            ..crate::EdgeConfig::default()
        };
        let adapters = salsa_supervisor::Adapters::new("/nonexistent".into()).with_certificates(
            Some(salsa_supervisor::Certificates {
                state_dir: state_dir.clone(),
                renew: renew_as_serve_does,
            }),
        );
        let socket = salsa_supervisor::in_process(adapters).unwrap();
        let supervisor = crate::Supervisor::connect(socket).await.unwrap();
        let state = crate::test_state(config, supervisor).await;
        let edge = crate::Edge::with_state(state.clone(), listener, None)
            .await
            .unwrap();
        tokio::spawn(edge.serve(std::future::pending()));
        let served = state.serving_cert.get().unwrap().clone();
        let first = served.info();

        check(&state, &served, salsa_control::store::now(), &mut None).await;
        assert_eq!(served.info(), first, "time left: nothing renewed");

        check(&state, &served, first.not_after - 29 * DAY_S, &mut None).await;
        let renewed = served.info();
        assert_ne!(renewed.sha256, first.sha256);
        let paths = DevCertPaths::new(&state_dir);
        assert_eq!(read_cert_info(&paths.cert).unwrap(), renewed, "the files");
        let tcp = tokio::net::TcpStream::connect(state.config.listen)
            .await
            .unwrap();
        let tls = tokio_rustls::TlsConnector::from(Arc::new(crate::relay::link_tls().unwrap()))
            .connect(ServerName::try_from("localhost").unwrap(), tcp)
            .await
            .unwrap();
        let leaf = &tls.get_ref().1.peer_certificates().unwrap()[0];
        assert_eq!(leaf_info(leaf).unwrap(), renewed, "the next connection");
    }

    /// A self-signed certificate is due in its last 30 days, a `[tls]` one in its last 14.
    #[test]
    fn a_certificate_is_due_near_its_end() {
        let info = CertInfo {
            sha256: String::new(),
            not_before: NOW - 300 * DAY_S,
            not_after: NOW,
        };
        let before = |days: i64| NOW - days * DAY_S;
        assert!(!due(Kind::SelfSigned, &info, before(30)));
        assert!(due(Kind::SelfSigned, &info, before(30) + 1));
        assert!(!due(Kind::Configured, &info, before(14)));
        assert!(due(Kind::Configured, &info, before(14) + 1));
        assert!(due(Kind::Configured, &info, NOW + 1), "ended");
        assert_eq!(days_left(&info, before(13) - 5), 13);
        assert_eq!(days_left(&info, NOW + 1), -1);
    }

    #[test]
    fn the_dev_cert_is_created_once_and_reused() {
        let dir = tempfile::tempdir().unwrap();
        let (certs, _) = load_or_create_dev_cert(dir.path()).unwrap();
        let paths = DevCertPaths::new(dir.path());
        let mode = fs::metadata(&paths.key).unwrap().permissions();
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777,
            0o600
        );
        let (again, key) = load_or_create_dev_cert(dir.path()).unwrap();
        assert_eq!(certs, again, "the certificate is reused across restarts");
        server_config(again, key).unwrap();
    }

    /// 2026-11-21T00:00:00Z: the tests' "now".
    const NOW: i64 = 1_795_219_200;

    fn x509(paths: &DevCertPaths) -> Vec<u8> {
        CertificateDer::pem_file_iter(&paths.cert)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .as_ref()
            .to_vec()
    }

    #[test]
    fn the_dev_cert_is_valid_397_days_for_server_auth() {
        use x509_parser::extensions::GeneralName;
        let dir = tempfile::tempdir().unwrap();
        let paths = DevCertPaths::new(dir.path());
        assert_eq!(
            ensure_dev_cert(&paths, NOW).unwrap(),
            None,
            "a new one renews nothing"
        );
        let der = x509(&paths);
        let (_, cert) = x509_parser::parse_x509_certificate(&der).unwrap();
        let validity = cert.validity();
        assert_eq!(
            validity.not_before.timestamp(),
            NOW - 3600,
            "backdated an hour"
        );
        assert_eq!(
            validity.not_after.timestamp() - validity.not_before.timestamp(),
            397 * 86_400
        );
        let eku = cert.extended_key_usage().unwrap().unwrap().value;
        assert!(eku.server_auth && !eku.client_auth && !eku.any, "{eku:?}");
        let ku = cert.key_usage().unwrap().unwrap().value;
        assert!(ku.digital_signature() && !ku.key_cert_sign(), "{ku:?}");
        let sans: Vec<String> = cert
            .subject_alternative_name()
            .unwrap()
            .unwrap()
            .value
            .general_names
            .iter()
            .map(|n| match n {
                GeneralName::DNSName(d) => format!("DNS:{d}"),
                GeneralName::IPAddress(ip) => format!("IP:{}", ip.len()),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(sans, ["DNS:localhost", "IP:4", "IP:16"]);
        let cn = cert.subject().iter_common_name().next().unwrap();
        assert_eq!(cn.as_str().unwrap(), "Salsa dev (self-signed)");
        let info = read_cert_info(&paths.cert).unwrap();
        assert_eq!(info.sha256, salsa_ipc::hex(&Sha256::digest(&der)));
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&paths.key), mode(&paths.cert)), (0o600, 0o644));
    }

    #[test]
    fn a_dev_cert_with_under_30_days_left_is_renewed() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DevCertPaths::new(dir.path());
        ensure_dev_cert(&paths, NOW).unwrap();
        let made = read_cert_info(&paths.cert).unwrap();
        // 29 days and 23 hours left: renewed, valid 397 days from then.
        let later = made.not_after - 30 * 86_400 + 3600;
        assert_eq!(
            ensure_dev_cert(&paths, later).unwrap(),
            Some(Renewal::Expiring)
        );
        let renewed = read_cert_info(&paths.cert).unwrap();
        assert_ne!(renewed.sha256, made.sha256);
        assert_eq!(renewed.not_before, later - 3600);
        assert_eq!(renewed.not_after - renewed.not_before, 397 * 86_400);
        // Expired: renewed too.
        let expired = renewed.not_after + 86_400;
        assert_eq!(
            ensure_dev_cert(&paths, expired).unwrap(),
            Some(Renewal::Expiring)
        );
        assert_eq!(
            read_cert_info(&paths.cert).unwrap().not_before,
            expired - 3600
        );
        // The renewed key and certificate are a pair.
        let (certs, key) = load_or_create_dev_cert(dir.path()).unwrap();
        server_config(certs, key).unwrap();
    }

    #[test]
    fn a_dev_cert_without_an_expiry_is_renewed() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DevCertPaths::new(dir.path());
        // One made as an older build did: rcgen's defaults, 1975 to 4096, no key usage.
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let params =
            rcgen::CertificateParams::new(DEV_CERT_NAMES.map(String::from).to_vec()).unwrap();
        let cert = params.self_signed(&key).unwrap();
        fs::create_dir_all(paths.cert.parent().unwrap()).unwrap();
        write_atomically(&paths.key, key.serialize_pem().as_bytes(), 0o600).unwrap();
        write_atomically(&paths.cert, cert.pem().as_bytes(), 0o644).unwrap();
        let old = read_cert_info(&paths.cert).unwrap();
        assert!(old.not_after - old.not_before > 397 * 86_400);
        assert_eq!(
            ensure_dev_cert(&paths, NOW).unwrap(),
            Some(Renewal::NoExpiry)
        );
        let new = read_cert_info(&paths.cert).unwrap();
        assert_ne!(new.sha256, old.sha256);
        assert_eq!(new.not_after - new.not_before, 397 * 86_400);
        // A file that holds no certificate still stops the start.
        fs::write(&paths.cert, "not a certificate\n").unwrap();
        let e = format!("{:#}", ensure_dev_cert(&paths, NOW).unwrap_err());
        assert!(e.contains("holds no certificate"), "{e}");
    }

    #[test]
    fn a_dev_cert_with_time_left_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DevCertPaths::new(dir.path());
        ensure_dev_cert(&paths, NOW).unwrap();
        let made = read_cert_info(&paths.cert).unwrap();
        let key = fs::read(&paths.key).unwrap();
        // 300 days on, and with 31 days left: kept, files and all.
        for later in [NOW + 300 * 86_400, made.not_after - 31 * 86_400] {
            assert_eq!(ensure_dev_cert(&paths, later).unwrap(), None);
            assert_eq!(read_cert_info(&paths.cert).unwrap(), made);
            assert_eq!(fs::read(&paths.key).unwrap(), key);
        }
    }

    /// A leaf for `names` that `ca` signs: its PEM, and its key's PEM (PKCS#8).
    fn leaf(names: &[&str], ca: &TestCa) -> (String, String) {
        let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
        let (cert, key) = ca.server_cert(&names, &[], None).unwrap();
        (cert.pem(), key.serialize_pem())
    }

    fn write(dir: &Path, name: &str, contents: &str, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        fs::write(&path, contents).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    /// The chain an edge with `tls` presents, in `--dev`.
    async fn served(state_dir: &Path, tls: Option<TlsFiles>) -> Vec<CertificateDer<'static>> {
        let config = crate::EdgeConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            state_dir: state_dir.to_path_buf(),
            web_root: Some(state_dir.join("web")),
            dev: true,
            targets: crate::config::Config {
                tls,
                ..crate::config::Config::default()
            },
            ..crate::EdgeConfig::default()
        };
        let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
        let keys = crate::keys::in_process().await;
        let edge = crate::Edge::bind(config, supervisor, keys).await.unwrap();
        let addr = edge.local_addr().unwrap();
        let stop = tokio_util::sync::CancellationToken::new();
        let serving = tokio::spawn(edge.serve(stop.clone().cancelled_owned()));
        let connector = tokio_rustls::TlsConnector::from(Arc::new(
            salsa_devkit::client::tls_config(true).unwrap(),
        ));
        let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let stream = connector
            .connect(ServerName::try_from("localhost").unwrap(), tcp)
            .await
            .unwrap();
        let chain = stream.get_ref().1.peer_certificates().unwrap().to_vec();
        drop(stream);
        stop.cancel();
        serving.await.unwrap().unwrap();
        chain
    }

    #[tokio::test]
    async fn edge_loads_the_configured_certificate() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let ca = TestCa::new("test", None).unwrap();
        let (leaf_pem, key_pem) = leaf(&["salsa.test"], &ca);
        let chain_pem = format!("{leaf_pem}{}", ca.cert.pem());
        let cert = write(d, "chain.pem", &chain_pem, 0o644);
        let key = write(d, "key.pem", &key_pem, 0o600);
        let files = |cert: &Path, key: &Path| TlsFiles {
            cert_file: cert.to_path_buf(),
            key_file: key.to_path_buf(),
        };
        let err = |f: TlsFiles, host: Option<&str>| match load_configured(&f, host) {
            Ok(_) => panic!("{f:?} loaded"),
            Err(e) => format!("{e:#}"),
        };

        // The configured chain: the leaf first, then the CA; its SHA-256 is the leaf's.
        let loaded = load_configured(&files(&cert, &key), Some("salsa.test")).unwrap();
        assert_eq!(loaded.certs.len(), 2);
        assert_eq!(loaded.certs[1].as_ref(), ca.cert.der().as_ref());
        let want_sha = salsa_ipc::hex(&Sha256::digest(loaded.certs[0].as_ref()));
        assert_eq!(loaded.sha256, want_sha);
        assert_eq!(loaded.sha256.len(), 64);
        // rcgen writes PKCS#8.
        assert!(matches!(loaded.key, PrivateKeyDer::Pkcs8(_)));

        // …and an edge serves it, and makes no self-signed certificate.
        let served_chain = served(&d.join("state-a"), Some(files(&cert, &key))).await;
        assert_eq!(served_chain, loaded.certs);
        assert!(!DevCertPaths::new(&d.join("state-a")).cert.exists());

        // A wildcard leaf covers its host, and not another level.
        let (wild, wild_key) = leaf(&["*.example.test"], &ca);
        let wild = write(d, "wild.pem", &wild, 0o644);
        let wild_key = write(d, "wild-key.pem", &wild_key, 0o600);
        assert!(load_configured(&files(&wild, &wild_key), Some("salsa.example.test")).is_ok());
        assert!(load_configured(&files(&wild, &wild_key), Some("a.b.example.test")).is_err());
        // Without a host (--dev), any name will do.
        assert!(load_configured(&files(&wild, &wild_key), None).is_ok());

        // The errors, each naming the key and the file.
        let (c, k) = (cert.display(), key.display());
        let missing = d.join("missing.pem");
        let e = err(files(&missing, &key), None);
        assert!(
            e.starts_with(&format!("[tls] cert_file {}: ", missing.display())),
            "{e}"
        );
        let e = err(files(&cert, &missing), None);
        assert!(
            e.starts_with(&format!("[tls] key_file {}: ", missing.display())),
            "{e}"
        );
        let open = write(d, "open-key.pem", &key_pem, 0o640);
        assert_eq!(
            err(files(&cert, &open), None),
            format!(
                "[tls] key_file {} is readable or writable by others (mode 640); run chmod 600 on it",
                open.display()
            )
        );
        let other = write(d, "other-key.pem", &leaf(&["x.test"], &ca).1, 0o600);
        assert_eq!(
            err(files(&cert, &other), None),
            format!(
                "[tls] key_file {} doesn't match the certificate in cert_file {c}",
                other.display()
            )
        );
        assert_eq!(
            err(files(&key, &key), None),
            format!("[tls] cert_file {k} holds no certificate")
        );
        let cert_as_key = write(d, "cert-as-key.pem", &leaf_pem, 0o600);
        assert_eq!(
            err(files(&cert, &cert_as_key), None),
            format!(
                "[tls] key_file {} holds no private key",
                cert_as_key.display()
            )
        );
        assert_eq!(
            err(files(&cert, &key), Some("other.test")),
            format!("[tls] cert_file {c} isn't valid for other.test, --public-url's host")
        );

        // Without [tls], the self-signed certificate, made once.
        let state = d.join("state-b");
        let served_chain = served(&state, None).await;
        let (dev, _) = load_or_create_dev_cert(&state).unwrap();
        assert_eq!(served_chain, dev);
    }
}
