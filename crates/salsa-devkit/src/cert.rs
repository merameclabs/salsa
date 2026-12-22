//! Test certificates: a fresh test CA (ECDSA P-256), and server certificates it signs. `testenv
//! idp` serves Dex with one; `testenv cert` writes one for `salsa serve`'s
//! `[tls]`.

use std::io::Write as _;
use std::net::IpAddr;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// How long a `testenv cert` certificate, and its CA, are valid.
pub const CERT_VALIDITY: Duration = Duration::from_secs(90 * 86_400);

/// A test CA: its certificate, and what signs with its key.
pub struct TestCa {
    pub cert: rcgen::Certificate,
    issuer: rcgen::Issuer<'static, rcgen::KeyPair>,
}

/// `[now, now + validity]`, for rcgen.
fn validity(params: &mut rcgen::CertificateParams, valid_for: Duration) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let epoch = rcgen::date_time_ymd(1970, 1, 1);
    params.not_before = epoch + now;
    params.not_after = epoch + now + valid_for;
}

impl TestCa {
    /// A new CA named `common_name`, valid for `valid_for` from now (rcgen's default range
    /// without it).
    pub fn new(common_name: &str, valid_for: Option<Duration>) -> Result<Self> {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new())?;
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, common_name);
        params.key_usages = vec![
            rcgen::KeyUsagePurpose::KeyCertSign,
            rcgen::KeyUsagePurpose::CrlSign,
        ];
        if let Some(valid_for) = valid_for {
            validity(&mut params, valid_for);
        }
        let cert = params.self_signed(&key)?;
        Ok(Self {
            cert,
            issuer: rcgen::Issuer::new(params, key),
        })
    }

    /// A server certificate for `names` and `ips` (its SANs; its CN is the first name, else the
    /// first IP), for `serverAuth`, and its key.
    pub fn server_cert(
        &self,
        names: &[String],
        ips: &[IpAddr],
        valid_for: Option<Duration>,
    ) -> Result<(rcgen::Certificate, rcgen::KeyPair)> {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new())?;
        for name in names {
            params
                .subject_alt_names
                .push(rcgen::SanType::DnsName(name.clone().try_into()?));
        }
        params
            .subject_alt_names
            .extend(ips.iter().map(|ip| rcgen::SanType::IpAddress(*ip)));
        let cn = names
            .first()
            .cloned()
            .or_else(|| ips.first().map(ToString::to_string))
            .context("a certificate needs a name or an IP address")?;
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, cn);
        params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        if let Some(valid_for) = valid_for {
            validity(&mut params, valid_for);
        }
        let cert = params.signed_by(&key, &self.issuer)?;
        Ok((cert, key))
    }
}

/// Writes a new file only its owner may read; an existing one is an error.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("creating {}", path.display()))?;
    file.write_all(bytes)?;
    Ok(())
}

/// `testenv cert`: a fresh test CA (`Salsa test CA`) and a certificate it signs for `names` and
/// `ips`, both valid for [`CERT_VALIDITY`], written to `DIR/ca.pem`, `DIR/cert.pem` (the leaf
/// alone) and `DIR/key.pem` (its PKCS#8 key, 0600). DIR is made 0700 if needed; any of the
/// three files existing is an error. Returns `{"ca_file","cert_file","key_file","names","ips",
/// "sha256"}`, with absolute paths and the leaf's DER SHA-256 in lowercase hex.
pub fn write_test_cert(dir: &Path, names: &[String], ips: &[IpAddr]) -> Result<Value> {
    if names.is_empty() {
        bail!("testenv cert needs at least one --name");
    }
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("creating {}", dir.display()))?;
    let dir = std::fs::canonicalize(dir)?;
    let files: [PathBuf; 3] = ["ca.pem", "cert.pem", "key.pem"].map(|f| dir.join(f));
    if let Some(existing) = files.iter().find(|f| f.exists()) {
        bail!(
            "{} exists: testenv cert writes a fresh CA and certificate only",
            existing.display()
        );
    }
    let ca = TestCa::new("Salsa test CA", Some(CERT_VALIDITY))?;
    let (cert, key) = ca.server_cert(names, ips, Some(CERT_VALIDITY))?;
    let [ca_file, cert_file, key_file] = files;
    write_private(&key_file, key.serialize_pem().as_bytes())?;
    std::fs::write(&ca_file, ca.cert.pem())?;
    std::fs::write(&cert_file, cert.pem())?;
    let sha256: String = Sha256::digest(cert.der())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(json!({
        "ca_file": ca_file,
        "cert_file": cert_file,
        "key_file": key_file,
        "names": names,
        "ips": ips.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "sha256": sha256,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn testenv_cert_writes_a_ca_and_a_leaf() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("cert");
        let names = ["salsa.test".to_owned(), "other.test".to_owned()];
        let ips: [IpAddr; 1] = ["10.200.0.1".parse().unwrap()];
        let out = write_test_cert(&dir, &names, &ips).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join("key.pem")), 0o600);
        assert_eq!(out["names"], json!(["salsa.test", "other.test"]));
        assert_eq!(out["ips"], json!(["10.200.0.1"]));
        assert_eq!(out["sha256"].as_str().unwrap().len(), 64);
        assert_eq!(out["cert_file"], json!(dir.join("cert.pem")));

        // The leaf verifies against the CA for each name and IP, and not for others.
        use rustls::client::danger::ServerCertVerifier;
        use rustls::pki_types::pem::PemObject;
        use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
        let ca = CertificateDer::from_pem_file(dir.join("ca.pem")).unwrap();
        let leaf = CertificateDer::from_pem_file(dir.join("cert.pem")).unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(ca).unwrap();
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let verifier = rustls::client::WebPkiServerVerifier::builder_with_provider(
            std::sync::Arc::new(roots),
            provider,
        )
        .build()
        .unwrap();
        for (name, ok) in [
            ("salsa.test", true),
            ("other.test", true),
            ("10.200.0.1", true),
            ("evil.test", false),
        ] {
            let got = verifier.verify_server_cert(
                &leaf,
                &[],
                &ServerName::try_from(name).unwrap(),
                &[],
                UnixTime::now(),
            );
            assert_eq!(got.is_ok(), ok, "{name}: {got:?}");
        }
        // No longer valid after 90 days.
        let later = UnixTime::since_unix_epoch(
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap()
                + Duration::from_secs(91 * 86_400),
        );
        assert!(
            verifier
                .verify_server_cert(
                    &leaf,
                    &[],
                    &ServerName::try_from("salsa.test").unwrap(),
                    &[],
                    later
                )
                .is_err()
        );

        // A second run into the same directory is refused.
        let err = write_test_cert(&dir, &names, &[]).unwrap_err();
        assert!(format!("{err:#}").contains("exists"), "{err:#}");
    }
}
