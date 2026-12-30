//! The edge's certificate.
//!
//! - **`[tls]`**: a configured certificate chain and key, read at startup.
//!   The key file may have no group or other permission bits, and the key must be the leaf's. In
//!   login mode the leaf must cover the public URL's host. Expiry and the chain are the browser's
//!   to judge. `salsa cert`'s ([`private_cert`]) has its successors beside it, and each is served
//!   once the one before has fewer than [`DEV_CERT_RENEW_DAYS`] left ([`configured_now`]), also
//!   while serving: the supervisor reads the files, which the edge's sandbox can't after its start.
//!   Any other's renewal is the operator's: new files, taken up at a restart, or within the hour in
//!   the old one's last [`DEV_CERT_RENEW_DAYS`]. Within [`TLS_WARN_DAYS`] of its end the edge warns,
//!   in the log once a day ([`watch`]) and on the admin's Operations page. The Salsa clients that
//!   pinned the one before learn of it from the server itself ([`crate::kept`]).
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
//!   then on, and which the linked clients are told of.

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

use salsa_config::config::TlsFiles;

use crate::kept::{Kept, PIN_ALPN};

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
pub const CERT_BACKDATE_S: i64 = 3600;
pub const DAY_S: i64 = 86_400;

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

/// `[tls]`'s certificate to serve at `now`, and its files: `cert_file`'s, or, in its last
/// [`DEV_CERT_RENEW_DAYS`], the first of the successors `salsa cert` made with it that has longer.
/// With none that has, the one that ends last. Nothing is written: the directory may be read-only.
pub fn configured_now(
    files: &TlsFiles,
    host: Option<&str>,
    now: i64,
) -> Result<(Configured, TlsFiles)> {
    let first = load_configured(files, host)?;
    let ends = leaf_info(&first.certs[0])?.not_after;
    let authority = issuer(&first.certs[0])?;
    let mut best = (first, files.clone(), ends);
    for next in (1..PRIVATE_CERTS).map(|n| successor(&files.cert_file, n)) {
        if best.2 - now >= DEV_CERT_RENEW_DAYS * DAY_S || !next.cert_file.exists() {
            break;
        }
        // Another authority's: an operator's own certificate took cert_file's place since.
        let load = || -> Result<Option<(Configured, i64)>> {
            let loaded = load_configured(&next, host)?;
            let info = leaf_info(&loaded.certs[0])?;
            let ours = issuer(&loaded.certs[0])? == authority && info.not_before <= now;
            Ok(ours.then_some((loaded, info.not_after)))
        };
        match load() {
            Ok(Some((loaded, ends))) if ends > best.2 => best = (loaded, next, ends),
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "a certificate salsa cert made for later doesn't load");
            }
        }
    }
    Ok((best.0, best.1))
}

/// The `n`th successor of `cert_file`'s certificate, as [`private_cert`] writes it.
fn successor(cert_file: &Path, n: i64) -> TlsFiles {
    let dir = cert_file.with_file_name("next");
    TlsFiles {
        cert_file: dir.join(format!("cert-{n}.pem")),
        key_file: dir.join(format!("key-{n}.pem")),
    }
}

/// Who signed `der`: the issuer's name and key identifier.
fn issuer(der: &CertificateDer<'_>) -> Result<(Vec<u8>, Option<Vec<u8>>)> {
    use x509_parser::extensions::ParsedExtension;
    let (_, cert) =
        x509_parser::parse_x509_certificate(der.as_ref()).map_err(|e| anyhow!("{e}"))?;
    let key = cert
        .extensions()
        .iter()
        .find_map(|e| match e.parsed_extension() {
            ParsedExtension::AuthorityKeyIdentifier(id) => {
                id.key_identifier.as_ref().map(|k| k.0.to_vec())
            }
            _ => None,
        });
    Ok((cert.issuer().as_raw().to_vec(), key))
}

/// The supervisor's half of a renewal while serving, for `[tls]`'s `files`: the chain's PEM and the
/// key's to serve now, with the edge's own (`sha256`) kept for the Salsa clients that pinned it.
pub fn renew_configured(
    state_dir: &Path,
    files: &TlsFiles,
    host: Option<&str>,
    sha256: &str,
) -> Result<(Vec<u8>, Zeroizing<Vec<u8>>)> {
    let now = salsa_control::store::now();
    let (serve, from) = configured_now(files, host, now)?;
    if serve.sha256 != sha256 {
        let source = if host.is_some_and(|h| publicly_trusted(&serve.certs, h, now)) {
            crate::kept::Source::Public
        } else {
            crate::kept::Source::Files(&from.cert_file, &from.key_file)
        };
        // The edge has the old one in memory; this is for the next start.
        if let Err(e) = crate::kept::keep(state_dir, &leaf_info(&serve.certs[0])?, source, now) {
            tracing::warn!(error = %format!("{e:#}"), "keeping the old certificate for Salsa clients");
        }
    }
    let read = |p: &Path| fs::read(p).with_context(|| format!("reading {}", p.display()));
    Ok((
        read(&from.cert_file)?,
        Zeroizing::new(read(&from.key_file)?),
    ))
}

/// Whether browsers take the chain `certs` (leaf first) for `host` at `now` (Unix seconds) by a
/// public authority's word: a Salsa client does too, whatever it pinned.
pub fn publicly_trusted(certs: &[CertificateDer<'_>], host: &str, now: i64) -> bool {
    use rustls::client::danger::ServerCertVerifier;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let time = std::time::Duration::from_secs(u64::try_from(now).unwrap_or(0));
    let (Some((leaf, rest)), Ok(name), Ok(verifier)) = (
        certs.split_first(),
        ServerName::try_from(host.to_owned()),
        rustls::client::WebPkiServerVerifier::builder_with_provider(roots.into(), provider).build(),
    ) else {
        return false;
    };
    let at = rustls::pki_types::UnixTime::since_unix_epoch(time);
    verifier
        .verify_server_cert(leaf, rest, &name, &[], at)
        .is_ok()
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
    if let Err(e) = crate::kept::copy_own(paths) {
        tracing::warn!(error = %format!("{e:#}"), "the certificate replaced isn't kept for Salsa clients");
    }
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

/// How long [`private_cert`]'s certificate is valid: Apple's most for a server whose authority a
/// person added.
pub const PRIVATE_CERT_DAYS: i64 = 825;
/// How many certificates [`private_cert`] makes at once, one after another: over ten years.
pub const PRIVATE_CERTS: i64 = 5;
/// How long each overlaps the one before: twice what is left of that one when it takes its place.
const PRIVATE_CERT_OVERLAP_DAYS: i64 = 2 * DEV_CERT_RENEW_DAYS;

/// The certificate `salsa cert` made or kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivateCert {
    /// The server's, now served.
    pub info: CertInfo,
    /// When its last successor ends, and the authority with it: devices must trust another then.
    pub until: i64,
    /// The authority's, by which a person compares what a device installs.
    pub ca_sha256: String,
    pub made: bool,
}

/// A certificate for `host` in `dir`, for a server no public authority can vouch for: `cert.pem`
/// and `key.pem` (0600), `[tls]`'s files, signed by an authority of its own, `ca.pem`, which the
/// devices that use the server trust; and in `next/` those that follow it, each with its own key,
/// which [`configured_now`] serves in their time. The authority's key is dropped as soon as it has
/// signed these [`PRIVATE_CERTS`], so a renewal needs no key kept, and a device that trusts it can
/// never be shown a certificate for another name. Those already there for `host` with more than
/// [`DEV_CERT_RENEW_DAYS`] left are kept.
pub fn private_cert(dir: &Path, host: &str, now: i64) -> Result<PrivateCert> {
    let [cert, key, ca] = ["cert.pem", "key.pem", "ca.pem"].map(|f| dir.join(f));
    if ca.exists() && cert.exists() && key.exists() {
        let files = TlsFiles {
            cert_file: cert.clone(),
            key_file: key.clone(),
        };
        // The last of them says how long there is one to serve (an older build made one alone).
        let far = i64::MAX / 2;
        if let Ok((last, _)) = configured_now(&files, Some(host), far)
            && let until = leaf_info(&last.certs[0])?.not_after
            && until - now >= DEV_CERT_RENEW_DAYS * DAY_S
        {
            let (serve, _) = configured_now(&files, Some(host), now)?;
            return Ok(PrivateCert {
                info: leaf_info(&serve.certs[0])?,
                until,
                ca_sha256: read_cert_info(&ca)?.sha256,
                made: false,
            });
        }
    } else if cert.exists() || key.exists() {
        bail!(
            "{} has a cert.pem or key.pem with no ca.pem beside it, which salsa cert didn't make: \
             give another directory",
            dir.display()
        );
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("creating {}", dir.display()))?;
    let not_before = now - CERT_BACKDATE_S;
    let step = (PRIVATE_CERT_DAYS - PRIVATE_CERT_OVERLAP_DAYS) * DAY_S;
    let until = not_before + (PRIVATE_CERTS - 1) * step + PRIVATE_CERT_DAYS * DAY_S;

    let ca_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new())?;
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, format!("Salsa on {host}"));
    set_validity(&mut params, not_before, until);
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
    params.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign];
    let ca_cert = params.self_signed(&ca_key)?;
    let issuer = rcgen::Issuer::new(params, ca_key);

    let sign = |n: i64| -> Result<(rcgen::Certificate, rcgen::KeyPair)> {
        let leaf_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
        let mut params = rcgen::CertificateParams::new(vec![host.to_owned()])?;
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, host);
        let from = not_before + n * step;
        set_validity(&mut params, from, from + PRIVATE_CERT_DAYS * DAY_S);
        params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        params.use_authority_key_identifier_extension = true;
        Ok((params.signed_by(&leaf_key, &issuer)?, leaf_key))
    };
    let (leaf, leaf_key) = sign(0)?;

    // The later ones first: a stop half way leaves the old cert.pem, with successors of another
    // authority's, which aren't served.
    let next = dir.join("next");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&next)
        .with_context(|| format!("creating {}", next.display()))?;
    for n in 1..PRIVATE_CERTS {
        let (leaf, leaf_key) = sign(n)?;
        let files = successor(&cert, n);
        write_atomically(&files.key_file, leaf_key.serialize_pem().as_bytes(), 0o600)?;
        write_atomically(&files.cert_file, leaf.pem().as_bytes(), 0o644)?;
    }
    write_atomically(&key, leaf_key.serialize_pem().as_bytes(), 0o600)?;
    write_atomically(&cert, leaf.pem().as_bytes(), 0o644)?;
    write_atomically(&ca, ca_cert.pem().as_bytes(), 0o644)?;
    for dir in [&next, dir] {
        fs::File::open(dir)
            .and_then(|d| d.sync_all())
            .with_context(|| format!("syncing {}", dir.display()))?;
    }
    Ok(PrivateCert {
        info: leaf_info(leaf.der())?,
        until,
        ca_sha256: leaf_info(ca_cert.der())?.sha256,
        made: true,
    })
}

/// Sets a certificate's validity from Unix seconds (a time before 1970 as 1970).
pub fn set_validity(params: &mut rcgen::CertificateParams, not_before: i64, not_after: i64) {
    let epoch = rcgen::date_time_ymd(1970, 1, 1);
    let at = |t: i64| epoch + std::time::Duration::from_secs(u64::try_from(t).unwrap_or(0));
    params.not_before = at(not_before);
    params.not_after = at(not_after);
}

/// Writes `contents` to a new temporary file with `mode`, then renames it to `path`.
pub fn write_atomically(path: &Path, contents: &[u8], mode: u32) -> Result<()> {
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
pub fn served_config(served: Arc<Served>) -> Result<Arc<ServerConfig>> {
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
pub const WATCH_EVERY: std::time::Duration = std::time::Duration::from_secs(3600);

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
    /// Those served before, each shown to a Salsa client that asks for it by its pin.
    kept: std::sync::RwLock<Vec<Kept>>,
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
            kept: std::sync::RwLock::default(),
        })
    }

    /// With the certificates served before this one ([`crate::kept::keep`]).
    pub fn with_kept(mut self, kept: Vec<Kept>) -> Self {
        self.kept = std::sync::RwLock::new(kept);
        self
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The leaf's SHA-256 and validity.
    pub fn info(&self) -> CertInfo {
        self.now.read().unwrap_or_else(|e| e.into_inner()).1.clone()
    }

    /// Serves `certs` and `key` from the next handshake on: their leaf's info. The one replaced is
    /// kept from `now` on for the clients that pinned it.
    pub fn replace(
        &self,
        certs: Vec<CertificateDer<'static>>,
        key: &PrivateKeyDer<'static>,
        now: i64,
    ) -> Result<CertInfo> {
        let made = certified(certs, key)?;
        let info = made.1.clone();
        let (key, old) = std::mem::replace(
            &mut *self.now.write().unwrap_or_else(|e| e.into_inner()),
            made,
        );
        if old.sha256 != info.sha256 {
            let mut kept = self.kept.write().unwrap_or_else(|e| e.into_inner());
            kept.push(Kept {
                key,
                until: crate::kept::until(&old, now),
                sha256: old.sha256,
            });
        }
        Ok(info)
    }

    /// The certificate for a handshake whose ALPN offers are `offers`, at `now`: the one served,
    /// but for a Salsa client that pinned one served before, which gets that one.
    fn for_offers<'a>(
        &self,
        mut offers: impl Iterator<Item = &'a [u8]>,
        now: i64,
    ) -> Arc<rustls::sign::CertifiedKey> {
        if let Some(pin) = offers.find_map(|o| o.strip_prefix(PIN_ALPN)) {
            let kept = self.kept.read().unwrap_or_else(|e| e.into_inner());
            let asked = kept
                .iter()
                .find(|k| k.sha256.as_bytes() == pin && k.until > now);
            if let Some(asked) = asked {
                return asked.key.clone();
            }
        }
        self.now.read().unwrap_or_else(|e| e.into_inner()).0.clone()
    }
}

impl rustls::server::ResolvesServerCert for Served {
    fn resolve(
        &self,
        hello: rustls::server::ClientHello<'_>,
    ) -> Option<Arc<rustls::sign::CertifiedKey>> {
        let offers = hello.alpn().into_iter().flatten();
        Some(self.for_offers(offers, salsa_control::store::now()))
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
pub fn leaf_info(der: &CertificateDer<'_>) -> Result<CertInfo> {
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
pub fn due(kind: Kind, info: &CertInfo, now: i64) -> bool {
    let days = match kind {
        Kind::SelfSigned => DEV_CERT_RENEW_DAYS,
        Kind::Configured => TLS_WARN_DAYS,
    };
    info.not_after - now < days * DAY_S
}

/// Whole days from `now` to the end of `info` (negative once it has ended).
pub fn days_left(info: &CertInfo, now: i64) -> i64 {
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
        let now = salsa_control::store::now();
        let info = create_dev_cert(&paths, now)?;
        // The edge has the old one in memory; this is for the next start.
        if let Err(e) = crate::kept::keep(state_dir, &info, crate::kept::Source::Own, now) {
            tracing::warn!(error = %format!("{e:#}"), "keeping the old certificate for Salsa clients");
        }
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

/// A chain and its key from their PEM.
pub fn chain_and_key(
    cert: &[u8],
    key: &[u8],
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)> {
    let certs = CertificateDer::pem_slice_iter(cert).collect::<Result<Vec<_>, _>>()?;
    let key = PrivateKeyDer::from_pem_slice(key)?;
    Ok((certs, key))
}

/// [`server_config`]'s, with the certificate ACME gets: what `certs` serves at each handshake,
/// and `acme-tls/1` offered after HTTP's, for the ACME server's TLS-ALPN-01 checks alone.
pub fn acme_server_config(certs: Arc<crate::acme::Certs>) -> Result<Arc<ServerConfig>> {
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
    use super::*;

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

    /// `salsa cert`'s files are what `[tls]` takes for the name; whoever trusts its authority
    /// accepts the server under that name and no other; it is kept until its last 30 days; and
    /// certificates it didn't make are left alone.
    #[test]
    fn a_private_cert_is_for_its_name_kept_and_made_again_near_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("tls");
        let made = private_cert(&out, "salsa.home.example", NOW).unwrap();
        assert!(made.made);
        assert_eq!(
            made.info.not_after - made.info.not_before,
            PRIVATE_CERT_DAYS * DAY_S
        );
        let files = TlsFiles {
            cert_file: out.join("cert.pem"),
            key_file: out.join("key.pem"),
        };
        let configured = load_configured(&files, Some("salsa.home.example")).unwrap();
        assert_eq!(configured.sha256, made.info.sha256);
        assert!(load_configured(&files, Some("other.example")).is_err());

        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_file(out.join("ca.pem")).unwrap())
            .unwrap();
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier =
            rustls::client::WebPkiServerVerifier::builder_with_provider(roots.into(), provider)
                .build()
                .unwrap();
        let at = |name: &str, s: i64| {
            use rustls::client::danger::ServerCertVerifier;
            let time = std::time::Duration::from_secs(u64::try_from(s).unwrap());
            verifier
                .verify_server_cert(
                    &configured.certs[0],
                    &[],
                    &ServerName::try_from(name.to_owned()).unwrap(),
                    &[],
                    rustls::pki_types::UnixTime::since_unix_epoch(time),
                )
                .is_ok()
        };
        assert!(at("salsa.home.example", NOW));
        assert!(!at("other.example", NOW));
        assert!(!at("salsa.home.example", made.info.not_after + 1));

        let kept = private_cert(&out, "salsa.home.example", NOW + 700 * DAY_S).unwrap();
        assert_eq!((kept.made, &kept.info), (false, &made.info));
        assert_eq!(kept.ca_sha256, made.ca_sha256);

        // From its last 30 days on, one it made with it is served, under the same authority: at
        // any time for ten years, one that browsers take, with 30 days left or more.
        let mut served = std::collections::BTreeSet::new();
        let days = (made.until - NOW) / DAY_S;
        assert!(days > 3653, "{days}");
        for now in (0..days - 30).step_by(5).map(|d| NOW + d * DAY_S) {
            let (one, _) = configured_now(&files, Some("salsa.home.example"), now).unwrap();
            let info = leaf_info(&one.certs[0]).unwrap();
            assert!(info.not_before <= now && info.not_after - now >= 30 * DAY_S);
            assert!(info.not_after - info.not_before <= PRIVATE_CERT_DAYS * DAY_S);
            use rustls::client::danger::ServerCertVerifier;
            let time = std::time::Duration::from_secs(u64::try_from(now).unwrap());
            let name = ServerName::try_from("salsa.home.example").unwrap();
            let time = rustls::pki_types::UnixTime::since_unix_epoch(time);
            verifier
                .verify_server_cert(&one.certs[0], &[], &name, &[], time)
                .unwrap();
            served.insert(info.sha256);
        }
        assert_eq!(served.len(), usize::try_from(PRIVATE_CERTS).unwrap());
        let kept = private_cert(&out, "salsa.home.example", NOW + 800 * DAY_S).unwrap();
        assert!(!kept.made && kept.info != made.info && kept.until == made.until);
        assert_eq!(kept.ca_sha256, made.ca_sha256);

        // An operator's own in its place never gives way to one of salsa cert's.
        let other = dir.path().join("other");
        private_cert(&other, "salsa.home.example", NOW).unwrap();
        let (own, own_key) = (out.join("cert.pem"), out.join("key.pem"));
        let before = [fs::read(&own).unwrap(), fs::read(&own_key).unwrap()];
        fs::copy(other.join("cert.pem"), &own).unwrap();
        fs::copy(other.join("key.pem"), &own_key).unwrap();
        let late = NOW + 800 * DAY_S;
        let (one, from) = configured_now(&files, Some("salsa.home.example"), late).unwrap();
        assert_eq!((from.cert_file, one.certs.len()), (own.clone(), 1));
        fs::write(&own, &before[0]).unwrap();
        fs::write(&own_key, &before[1]).unwrap();

        // One an older build made has none after it: made again, with another authority.
        let next = dir.path().join("next");
        fs::rename(out.join("next"), &next).unwrap();
        let kept = private_cert(&out, "salsa.home.example", NOW + 700 * DAY_S).unwrap();
        assert_eq!((kept.made, kept.until), (false, made.info.not_after));
        fs::rename(&next, out.join("next")).unwrap();

        let renewed = private_cert(&out, "salsa.home.example", made.until - 29 * DAY_S).unwrap();
        assert!(renewed.made && renewed.ca_sha256 != made.ca_sha256);
        assert!(
            private_cert(&out, "new.home.example", NOW + 800 * DAY_S)
                .unwrap()
                .made
        );

        // Someone else's certificate, with no ca.pem of salsa cert's.
        fs::remove_file(out.join("ca.pem")).unwrap();
        let before = fs::read(out.join("cert.pem")).unwrap();
        assert!(private_cert(&out, "new.home.example", NOW).is_err());
        assert_eq!(fs::read(out.join("cert.pem")).unwrap(), before);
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
}
