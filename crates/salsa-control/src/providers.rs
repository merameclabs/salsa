//! LLM providers (Agents in the app): what an admin sets up so that Salsa starts agents itself. Each has a
//! name (the target names' rule), a kind (`anthropic`, `openai` or `gemini`), a model, a base URL (so that a
//! gateway or a compatible endpoint works), the roles whose users may run tasks on it, and a
//! token budget per run. Its API key is the keys process's (`keys/vault/providers/`), never the
//! store's: the store keeps only when it was last written.
//!
//! - **The base URL** is `https://HOST[:PORT][/PATH]`, or `http://` to a loopback host alone (a
//!   gateway on the same machine, or a test's fake vendor), with no query, fragment or userinfo.
//!   The dialer reads it from here to reach the provider: the edge names the provider, never an
//!   address. The key was written for the address it was written with: a change of the base URL
//!   needs the key again, so that no change of settings sends a kept key somewhere new.
//! - **Its CA certificates** (`ca_certificates`): PEM certificates its connection trusts beside
//!   the web PKI's roots, for that provider alone: a gateway whose certificate a private CA
//!   signed. A change of them needs the key again, as a change of the base URL does: a kept key
//!   is never sent through a trust it wasn't written with.
//! - **Who may use one:** a user with one of its roles; `--dev`'s user every one.

use crate::db::{OptionalExtension, params};
use anyhow::Result;
use salsa_ipc::keys::Precondition;
use serde_json::{Value, json};

use rustls::pki_types::CertificateDer;
use sha2::{Digest, Sha256};

use crate::store::Store;
use crate::validate;

/// The kinds of provider the runner speaks: `anthropic` (the Messages API), `openai` (the
/// Responses API) and `gemini` (the Interactions API).
pub const KINDS: [&str; 3] = ["anthropic", "openai", "gemini"];

/// A kind's own API address, the base URL a provider of it has when none is given (`salsa
/// provider set` without `--base-url`). Every member of [`KINDS`] has one.
pub fn vendor_base_url(kind: &str) -> Option<&'static str> {
    match kind {
        "anthropic" => Some("https://api.anthropic.com"),
        // OpenAI's tools take its base URL with the version: the runner's path is `/responses`.
        "openai" => Some("https://api.openai.com/v1"),
        // Google's tools take its base URL without the version: the runner's path is
        // `/v1beta/interactions`.
        "gemini" => Some("https://generativelanguage.googleapis.com"),
        _ => None,
    }
}
/// The longest model name, in bytes.
pub const MAX_MODEL: usize = 128;
/// The longest base URL, in bytes.
pub const MAX_BASE_URL: usize = 512;
/// The most roles a provider names.
pub const MAX_ROLES: usize = 64;
/// A run's token budget: its least and largest values, and the default.
pub const MIN_RUN_TOKENS: u64 = 1_000;
pub const MAX_RUN_TOKENS: u64 = 100_000_000;
pub const DEFAULT_RUN_TOKENS: u64 = 2_000_000;
/// The longest `ca_certificates`, in bytes: some 40 certificates.
pub const MAX_CA: usize = 65_536;

/// An LLM provider, as the store holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provider {
    pub name: String,
    pub settings: Settings,
    /// When its key was last written, Unix seconds; 0 for none.
    pub key_updated_at: i64,
    pub updated_at: i64,
}

/// What an admin sets of a provider: `ProviderSettings`, members in the schema's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub kind: String,
    pub model: String,
    pub base_url: String,
    /// Sorted, once each.
    pub roles: Vec<String>,
    pub run_tokens: u64,
    /// PEM certificates trusted for it beside the web PKI's roots ([`check_ca`]); empty for none.
    pub ca_certificates: String,
}

impl Settings {
    /// `{"kind", "model", "base_url", "roles", "run_tokens", "ca_certificates"}`.
    pub fn document(&self) -> Value {
        json!({
            "kind": self.kind,
            "model": self.model,
            "base_url": self.base_url,
            "roles": self.roles,
            "run_tokens": self.run_tokens,
            "ca_certificates": self.ca_certificates,
        })
    }

    /// The certificates its connection trusts beside the web PKI's: none when it names none.
    pub fn extra_roots(&self) -> Result<Vec<CertificateDer<'static>>, String> {
        if self.ca_certificates.is_empty() {
            return Ok(Vec::new());
        }
        check_ca(&self.ca_certificates)
    }
}

impl Provider {
    /// Its tag: the first 32 hex digits of SHA-256 over its settings and when its key was
    /// written, so that a new key is a new tag.
    pub fn etag(&self) -> String {
        let mut doc = self.settings.document();
        doc["key_updated_at"] = self.key_updated_at.into();
        crate::settings::etag(&doc)
    }
}

/// A base URL's parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseUrl {
    pub tls: bool,
    /// A DNS name, or an IP literal without an IPv6 one's brackets.
    pub host: String,
    pub port: u16,
    /// The path, without a trailing `/`: what the API's paths follow.
    pub path: String,
    /// The `Host` header: the URL's authority.
    pub authority: String,
}

/// Parses and checks a base URL (the module's rule).
pub fn parse_base_url(text: &str) -> Result<BaseUrl, String> {
    let rule = "the base URL must be https://HOST[:PORT][/PATH] (or http:// to a loopback host), \
                with no query, fragment or user";
    if text.is_empty() || text.len() > MAX_BASE_URL {
        return Err(format!("{rule}, of at most {MAX_BASE_URL} bytes"));
    }
    let url = url::Url::parse(text).map_err(|_| rule.to_owned())?;
    if url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(rule.to_owned());
    }
    let (host, loopback) = match url.host() {
        Some(url::Host::Domain(d)) => (d.to_owned(), d.eq_ignore_ascii_case("localhost")),
        Some(url::Host::Ipv4(ip)) => (ip.to_string(), ip.is_loopback()),
        Some(url::Host::Ipv6(ip)) => (ip.to_string(), ip.is_loopback()),
        None => return Err(rule.to_owned()),
    };
    let tls = match url.scheme() {
        "https" => true,
        "http" if loopback => false,
        "http" => {
            return Err(
                "an http:// base URL must name a loopback host (127.0.0.1, ::1 or localhost): \
                 anything else is https://, so that the key never crosses a network in clear"
                    .into(),
            );
        }
        _ => return Err(rule.to_owned()),
    };
    let port = url.port_or_known_default().ok_or_else(|| rule.to_owned())?;
    let authority = match url.port() {
        Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
        None => url.host_str().unwrap_or_default().to_owned(),
    };
    Ok(BaseUrl {
        tls,
        host,
        port,
        path: url.path().trim_end_matches('/').to_owned(),
        authority,
    })
}

/// A provider's name: the target names' rule.
pub fn check_name(name: &str) -> Result<(), String> {
    if salsa_ipc::control::valid_target_name(name) {
        Ok(())
    } else {
        Err("a provider's name must match ^[a-z0-9][a-z0-9-]{0,62}$".into())
    }
}

/// Checks a model's name: 1–128 bytes, no whitespace or control characters.
pub fn check_model(model: &str) -> Result<(), String> {
    if model.is_empty()
        || model.len() > MAX_MODEL
        || model.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(format!(
            "the model must be 1 to {MAX_MODEL} bytes, with no spaces or control characters"
        ));
    }
    Ok(())
}

/// Checks roles: at most [`MAX_ROLES`], each a role's name, once each.
pub fn check_roles(roles: &[String]) -> Result<(), String> {
    if roles.len() > MAX_ROLES {
        return Err(format!("at most {MAX_ROLES} roles"));
    }
    for (i, role) in roles.iter().enumerate() {
        validate::check_role("role", role)?;
        if roles[..i].contains(role) {
            return Err(format!("the role {role} is named twice"));
        }
    }
    Ok(())
}

/// The SHA-256 of each of `pem`'s certificates, in hex: what the audit says of them.
pub fn ca_fingerprints(pem: &str) -> Vec<String> {
    use rustls::pki_types::pem::PemObject;
    CertificateDer::pem_slice_iter(pem.as_bytes())
        .filter_map(Result::ok)
        .map(|c| {
            Sha256::digest(c.as_ref())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect()
        })
        .collect()
}

/// Checks a provider's `ca_certificates`: at most [`MAX_CA`] bytes of PEM, one `CERTIFICATE`
/// block at least, no block of another kind (a private key, pasted by mistake), each a
/// certificate a root store takes. Text around the blocks is left as it is. Its certificates, or
/// why not, in words for the person who typed it.
pub fn check_ca(pem: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    if pem.len() > MAX_CA {
        return Err(format!(
            "the CA certificates must be at most {MAX_CA} bytes of PEM: give the private CA's \
             alone, or a whole bundle to salsa provider set --ca-file, which keeps only those the \
             web PKI lacks"
        ));
    }
    parse_ca(pem)
}

/// [`check_ca`]'s rules but the size.
pub(crate) fn parse_ca(pem: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    use rustls::pki_types::pem::{PemObject, SectionKind};
    let rule = "the CA certificates must be PEM: one or more blocks from \
                -----BEGIN CERTIFICATE----- to -----END CERTIFICATE-----";
    let mut certs = Vec::new();
    for section in <(SectionKind, Vec<u8>)>::pem_slice_iter(pem.as_bytes()) {
        match section {
            Ok((SectionKind::Certificate, der)) => certs.push(CertificateDer::from(der)),
            Ok((kind, _)) => {
                return Err(format!(
                    "the CA certificates hold a {} block: give the CA's certificates alone, never a key",
                    section_name(kind)
                ));
            }
            Err(e) => return Err(format!("{rule} ({e})")),
        }
    }
    if certs.is_empty() {
        return Err(rule.to_owned());
    }
    let mut roots = rustls::RootCertStore::empty();
    for (i, cert) in certs.iter().enumerate() {
        roots.add(cert.clone()).map_err(|e| {
            format!(
                "the CA certificates' block {} isn't a CA's certificate: {e}",
                i + 1
            )
        })?;
    }
    Ok(certs)
}

fn section_name(kind: rustls::pki_types::pem::SectionKind) -> &'static str {
    use rustls::pki_types::pem::SectionKind;
    match kind {
        SectionKind::Certificate => "CERTIFICATE",
        SectionKind::PublicKey => "PUBLIC KEY",
        SectionKind::RsaPrivateKey => "RSA PRIVATE KEY",
        SectionKind::PrivateKey => "PRIVATE KEY",
        SectionKind::EcPrivateKey => "EC PRIVATE KEY",
        SectionKind::Crl => "X509 CRL",
        SectionKind::Csr => "CERTIFICATE REQUEST",
        SectionKind::EchConfigList => "ECHCONFIG",
        _ => "non-certificate",
    }
}

/// The certificates of a PEM bundle (a file such as a system's `SSL_CERT_FILE`) that the web
/// PKI's roots don't already hold, as PEM: what a provider's `ca_certificates` needs of it. Empty
/// when the web PKI holds them all. Refused as [`check_ca`] refuses, but for the size, which is
/// checked on what is left.
pub fn own_certificates(bundle: &str) -> Result<String, String> {
    own_of(bundle, webpki_roots::TLS_SERVER_ROOTS)
}

fn own_of(bundle: &str, held: &[rustls::pki_types::TrustAnchor<'_>]) -> Result<String, String> {
    let certs = parse_ca(bundle)?;
    let mut pem = String::new();
    for cert in certs {
        let mut one = rustls::RootCertStore::empty();
        one.add(cert.clone()).map_err(|e| e.to_string())?;
        let anchor = &one.roots[0];
        let known = held.iter().any(|r| {
            r.subject.as_ref() == anchor.subject.as_ref()
                && r.subject_public_key_info.as_ref() == anchor.subject_public_key_info.as_ref()
        });
        if known {
            continue;
        }
        pem.push_str(&crate::oauth::client::pem_block(
            "CERTIFICATE",
            cert.as_ref(),
        ));
    }
    if pem.len() > MAX_CA {
        return Err(format!(
            "the certificates the web PKI doesn't already trust are more than {MAX_CA} bytes of PEM"
        ));
    }
    Ok(pem)
}

/// What [`Store::put_provider`] did.
#[derive(Debug)]
pub enum Put {
    Created(Provider),
    Replaced(Provider),
}

/// Why [`Store::put_provider`] or [`Store::delete_provider`] wrote nothing.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    Exists,
    NotFound,
    Stale,
    /// The base URL or the CA certificates change and no key was written: the kept key isn't
    /// sent to a new address, or to whoever a new CA vouches for.
    KeyRequired,
}

const COLUMNS: &str = "name, kind, model, base_url, run_tokens, key_updated_at, updated_at, \
    COALESCE((SELECT certificates FROM provider_cas WHERE provider = name), '')";

fn row_of(tx: &crate::db::Connection, r: &crate::db::Row<'_>) -> crate::db::Result<Provider> {
    let name: String = r.get(0)?;
    let roles = roles_of(tx, &name)?;
    Ok(Provider {
        settings: Settings {
            kind: r.get(1)?,
            model: r.get(2)?,
            base_url: r.get(3)?,
            roles,
            run_tokens: r.get::<_, i64>(4)?.max(0) as u64,
            ca_certificates: r.get(7)?,
        },
        name,
        key_updated_at: r.get(5)?,
        updated_at: r.get(6)?,
    })
}

fn roles_of(conn: &crate::db::Connection, name: &str) -> crate::db::Result<Vec<String>> {
    conn.prepare_cached("SELECT role FROM provider_roles WHERE provider = ?1 ORDER BY role")?
        .query_map(params![name], |r| r.get(0))?
        .collect()
}

pub(crate) fn named(
    conn: &crate::db::Connection,
    name: &str,
) -> crate::db::Result<Option<Provider>> {
    conn.prepare_cached(&format!("SELECT {COLUMNS} FROM providers WHERE name = ?1"))?
        .query_row(params![name], |r| row_of(conn, r))
        .optional()
}

impl Store {
    /// Every provider, by name.
    pub fn providers(&self) -> Result<Vec<Provider>> {
        let conn = &self.conn;
        Ok(conn
            .prepare_cached(&format!("SELECT {COLUMNS} FROM providers ORDER BY name"))?
            .query_map([], |r| row_of(conn, r))?
            .collect::<crate::db::Result<_>>()?)
    }

    /// The provider `name`.
    pub fn provider(&self, name: &str) -> Result<Option<Provider>> {
        Ok(named(&self.conn, name)?)
    }

    /// The base URL of the provider `name`, alone: the dialer's read at each dial.
    pub fn provider_base_url(&self, name: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .prepare_cached("SELECT base_url FROM providers WHERE name = ?1")?
            .query_row(params![name], |r| r.get(0))
            .optional()?)
    }

    /// The providers the user `user` (`u-…`) or the service principal (`sp-…`, an embedder's
    /// backend) may run tasks on: those with one of their roles; with `None` (`--dev`'s user),
    /// every one.
    pub fn usable_providers(&self, user: Option<&str>) -> Result<Vec<Provider>> {
        let all = self.providers()?;
        let Some(user) = user else {
            return Ok(all);
        };
        let roles = if crate::is_id(user, "sp-") {
            self.principal_roles(user)?
        } else {
            self.roles_of(user)?
        };
        Ok(all
            .into_iter()
            .filter(|p| p.settings.roles.iter().any(|r| roles.contains(r)))
            .collect())
    }

    /// `admin_provider_put`: writes the provider `name` with `settings` (checked) if
    /// `precondition` holds, marking its key written at `now` when `key_written`, audited as
    /// `actor` (`provider.set`), in one transaction with the check. A base URL or CA certificates
    /// other than those it has are refused unless the key was written with them
    /// ([`Refusal::KeyRequired`]).
    pub fn put_provider(
        &mut self,
        name: &str,
        settings: &Settings,
        key_written: bool,
        precondition: &Precondition,
        actor: &str,
        now: i64,
    ) -> Result<Result<Put, Refusal>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let current = named(&tx, name)?;
        let created = match (precondition, &current) {
            (Precondition::Absent, Some(_)) => return Ok(Err(Refusal::Exists)),
            (Precondition::Absent, None) => true,
            (_, None) => return Ok(Err(Refusal::NotFound)),
            (Precondition::Etag(tag), Some(before)) if *tag != before.etag() => {
                return Ok(Err(Refusal::Stale));
            }
            (_, Some(_)) => false,
        };
        if !key_written
            && current.as_ref().is_some_and(|c| {
                c.settings.base_url != settings.base_url
                    || c.settings.ca_certificates != settings.ca_certificates
            })
        {
            return Ok(Err(Refusal::KeyRequired));
        }
        let key_updated_at = if key_written {
            now
        } else {
            current.as_ref().map_or(0, |c| c.key_updated_at)
        };
        tx.execute(
            "INSERT INTO providers (name, kind, model, base_url, run_tokens, key_updated_at, \
               updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
             ON CONFLICT(name) DO UPDATE SET kind = ?2, model = ?3, base_url = ?4, \
               run_tokens = ?5, key_updated_at = ?6, updated_at = ?7",
            params![
                name,
                settings.kind,
                settings.model,
                settings.base_url,
                settings.run_tokens as i64,
                key_updated_at,
                now
            ],
        )?;
        tx.execute(
            "DELETE FROM provider_cas WHERE provider = ?1",
            params![name],
        )?;
        if !settings.ca_certificates.is_empty() {
            tx.execute(
                "INSERT INTO provider_cas (provider, certificates) VALUES (?1, ?2)",
                params![name, settings.ca_certificates],
            )?;
        }
        tx.execute(
            "DELETE FROM provider_roles WHERE provider = ?1",
            params![name],
        )?;
        for role in &settings.roles {
            tx.execute(
                "INSERT INTO provider_roles (provider, role) VALUES (?1, ?2)",
                params![name, role],
            )?;
        }
        let event = crate::audit::Event::ProviderSet {
            kind: settings.kind.clone(),
            model: settings.model.clone(),
            base_url: settings.base_url.clone(),
            roles: settings.roles.clone(),
            ca_sha256: ca_fingerprints(&settings.ca_certificates),
            key: key_written,
        };
        crate::audit::append(&tx, actor, name, &event, now)?;
        let written =
            named(&tx, name)?.ok_or_else(|| anyhow::anyhow!("provider {name} wasn't written"))?;
        tx.commit()?;
        Ok(Ok(if created {
            Put::Created(written)
        } else {
            Put::Replaced(written)
        }))
    }

    /// `admin_provider_delete`: removes the provider `name` if `precondition` holds, audited as
    /// `actor` (`provider.removed`). Its key is the keys process's to remove.
    pub fn delete_provider(
        &mut self,
        name: &str,
        precondition: &Precondition,
        actor: &str,
        now: i64,
    ) -> Result<Result<(), Refusal>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let Some(before) = named(&tx, name)? else {
            return Ok(Err(Refusal::NotFound));
        };
        match precondition {
            Precondition::Absent => return Ok(Err(Refusal::Exists)),
            Precondition::Etag(tag) if *tag != before.etag() => return Ok(Err(Refusal::Stale)),
            Precondition::Etag(_) | Precondition::Exists => {}
        }
        tx.execute(
            "DELETE FROM provider_roles WHERE provider = ?1",
            params![name],
        )?;
        tx.execute(
            "DELETE FROM provider_cas WHERE provider = ?1",
            params![name],
        )?;
        tx.execute("DELETE FROM providers WHERE name = ?1", params![name])?;
        crate::audit::append(&tx, actor, name, &crate::audit::Event::ProviderRemoved, now)?;
        tx.commit()?;
        Ok(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(roles: &[&str]) -> Settings {
        Settings {
            kind: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            base_url: "https://api.anthropic.com".into(),
            roles: roles.iter().map(|r| (*r).to_owned()).collect(),
            run_tokens: DEFAULT_RUN_TOKENS,
            ca_certificates: String::new(),
        }
    }

    /// A CA's certificate, in PEM.
    fn ca_pem(name: &str) -> String {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, name);
        params.self_signed(&key).unwrap().pem()
    }

    #[test]
    fn ca_certificates_are_pem_certificates_alone() {
        let one = ca_pem("Private CA");
        assert_eq!(check_ca(&one).unwrap().len(), 1);
        let two = format!("Private CA\n{one}\nIts sibling\n{}", ca_pem("Sibling CA"));
        assert_eq!(check_ca(&two).unwrap().len(), 2);
        for (bad, says) in [
            ("".to_owned(), "must be PEM"),
            ("not a certificate".to_owned(), "must be PEM"),
            (
                "-----BEGIN CERTIFICATE-----\nnot base64!\n-----END CERTIFICATE-----\n".to_owned(),
                "must be PEM",
            ),
            (
                format!("{one}-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n"),
                "PRIVATE KEY block",
            ),
            (
                "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n".to_owned(),
                "block 1 isn't a CA's",
            ),
            (
                one.repeat(MAX_CA / one.len() + 1),
                "at most 65536 bytes of PEM: give the private CA's alone, or a whole bundle to salsa provider set --ca-file",
            ),
        ] {
            let err = check_ca(&bad).unwrap_err();
            assert!(err.contains(says), "{bad:.60}: {err}");
            assert!(err.starts_with("the CA certificates"), "{err}");
        }
        // A bundle keeps what the web PKI doesn't already hold: here, the roots are one CA's.
        let web = ca_pem("Web root");
        let mut held = rustls::RootCertStore::empty();
        held.add(check_ca(&web).unwrap().remove(0)).unwrap();
        let bundle = format!("# a system's bundle\n{web}{one}");
        let own = own_of(&bundle, &held.roots).unwrap();
        assert_eq!(ca_fingerprints(&own), ca_fingerprints(&one));
        assert_eq!(own_of(&web, &held.roots).unwrap(), "");
        assert_eq!(ca_fingerprints(&one)[0].len(), 64);
        // A bundle larger than a provider takes is taken for what is left of it.
        let big = format!("{}{one}", web.repeat(MAX_CA / web.len() + 1));
        assert_eq!(
            ca_fingerprints(&own_of(&big, &held.roots).unwrap()),
            ca_fingerprints(&one)
        );
        assert!(own_certificates("text").is_err());
    }

    #[test]
    fn every_kind_has_its_vendor_s_address() {
        for kind in KINDS {
            let url = vendor_base_url(kind).unwrap_or_else(|| panic!("{kind} has no address"));
            assert!(parse_base_url(url).unwrap().tls, "{kind}'s {url}");
        }
        assert_eq!(vendor_base_url("nope"), None);
    }

    #[test]
    fn base_urls_are_https_or_loopback_http() {
        let ok = parse_base_url("https://gw.example.test:8443/anthropic/").unwrap();
        assert_eq!(
            (ok.tls, ok.host.as_str(), ok.port, ok.path.as_str()),
            (true, "gw.example.test", 8443, "/anthropic")
        );
        assert_eq!(ok.authority, "gw.example.test:8443");
        let local = parse_base_url("http://127.0.0.1:5001").unwrap();
        assert_eq!(
            (local.tls, local.port, local.path.as_str()),
            (false, 5001, "")
        );
        assert_eq!(
            parse_base_url("https://api.anthropic.com").unwrap().port,
            443
        );
        for bad in [
            "http://api.anthropic.com",
            "http://10.0.0.5:4000",
            "https://user:pw@api.anthropic.com",
            "https://api.anthropic.com/?x=1",
            "https://api.anthropic.com/#f",
            "ftp://api.anthropic.com",
            "api.anthropic.com",
            "",
        ] {
            assert!(parse_base_url(bad).is_err(), "{bad} passed");
        }
    }

    #[test]
    fn providers_are_put_by_tag_and_used_by_role() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let a = settings(&["ops"]);
        let Ok(Put::Created(made)) = store
            .put_provider("claude", &a, true, &Precondition::Absent, "u-admin", 10)
            .unwrap()
        else {
            panic!("not created");
        };
        assert_eq!(
            (made.key_updated_at, made.settings.roles.clone()),
            (10, vec!["ops".to_owned()])
        );
        assert_eq!(
            store
                .put_provider("claude", &a, true, &Precondition::Absent, "u-admin", 11)
                .unwrap()
                .unwrap_err(),
            Refusal::Exists
        );
        assert_eq!(
            store
                .put_provider(
                    "claude",
                    &a,
                    false,
                    &Precondition::Etag("\"x\"".into()),
                    "u-admin",
                    11
                )
                .unwrap()
                .unwrap_err(),
            Refusal::Stale
        );
        // A replace without a key keeps when the key was written.
        let b = settings(&["dev", "ops"]);
        let Ok(Put::Replaced(changed)) = store
            .put_provider(
                "claude",
                &b,
                false,
                &Precondition::Etag(made.etag()),
                "u-admin",
                12,
            )
            .unwrap()
        else {
            panic!("not replaced");
        };
        assert_eq!(changed.key_updated_at, 10);
        assert_ne!(changed.etag(), made.etag());
        // A new base URL keeps no key: it is refused without one, whatever the precondition, and
        // written with one.
        let moved = Settings {
            base_url: "https://gw.example.test/anthropic".into(),
            ..b.clone()
        };
        for precondition in [Precondition::Exists, Precondition::Etag(changed.etag())] {
            assert_eq!(
                store
                    .put_provider("claude", &moved, false, &precondition, "u-admin", 13)
                    .unwrap()
                    .unwrap_err(),
                Refusal::KeyRequired
            );
        }
        assert_eq!(
            store.provider("claude").unwrap().unwrap().settings.base_url,
            "https://api.anthropic.com"
        );
        let Ok(Put::Replaced(moved)) = store
            .put_provider("claude", &moved, true, &Precondition::Exists, "u-admin", 13)
            .unwrap()
        else {
            panic!("not moved");
        };
        assert_eq!(
            (moved.key_updated_at, moved.settings.base_url.as_str()),
            (13, "https://gw.example.test/anthropic")
        );
        // So do new CA certificates: a kept key is never sent through a trust it wasn't written
        // with.
        let trusting = Settings {
            ca_certificates: ca_pem("Gateway CA"),
            ..moved.settings.clone()
        };
        assert_eq!(
            store
                .put_provider(
                    "claude",
                    &trusting,
                    false,
                    &Precondition::Exists,
                    "u-admin",
                    14
                )
                .unwrap()
                .unwrap_err(),
            Refusal::KeyRequired
        );
        let Ok(Put::Replaced(trusted)) = store
            .put_provider(
                "claude",
                &trusting,
                true,
                &Precondition::Exists,
                "u-admin",
                14,
            )
            .unwrap()
        else {
            panic!("not trusted");
        };
        assert_eq!(trusted.settings, trusting);
        assert_eq!(store.provider("claude").unwrap().unwrap(), trusted);
        assert_eq!(trusted.settings.extra_roots().unwrap().len(), 1);
        assert!(moved.settings.extra_roots().unwrap().is_empty());
        assert_eq!(store.usable_providers(None).unwrap().len(), 1);
        assert!(store.usable_providers(Some("u-nobody")).unwrap().is_empty());
        assert_eq!(
            store
                .delete_provider("claude", &Precondition::Etag(made.etag()), "u-admin", 13)
                .unwrap()
                .unwrap_err(),
            Refusal::Stale
        );
        store
            .delete_provider("claude", &Precondition::Exists, "u-admin", 13)
            .unwrap()
            .unwrap();
        assert!(store.provider("claude").unwrap().is_none());
    }
}
