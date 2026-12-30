//! The agent client: the agent file that says which server and
//! which service principal, the principal's key, and the TLS roots to trust.
//!
//! - **Which file:** `--agent-file`, else a non-empty `$SALSA_AGENT_FILE`, else `--dev`'s
//!   `<state>/dev-agent.json` ([`locate`]).
//! - **The file:** exactly `url`, `principal`, `key_file` and an optional `ca_file`, relative paths
//!   against the file's directory ([`load`]). `--url` overrides its `url`.
//! - **The key:** a P-256 PKCS#8 PEM file that no one else may read or write ([`read_key`]).
//! - **TLS:** with a `ca_file`, exactly its certificates as roots, through rustls's webpki
//!   verifier, which checks the URL's host; without one, the web PKI's roots.

use std::ffi::OsString;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use salsa_control::oauth::client::{AgentFile, ClientKey, pkcs8_pem};
use salsa_edge::oauth::DEV_AGENT_FILE;
use zeroize::Zeroizing;

/// The environment variable that names an agent file.
pub(crate) const AGENT_FILE_ENV: &str = "SALSA_AGENT_FILE";

/// The agent file to read, and whether it is `--dev`'s: `flag`, else `env` when it isn't empty,
/// else `dev-agent.json` in the state directory `state` finds.
pub(crate) fn locate(
    flag: Option<&Path>,
    env: Option<OsString>,
    state: impl FnOnce() -> Result<PathBuf>,
) -> Result<(PathBuf, bool)> {
    if let Some(file) = flag {
        return Ok((file.to_path_buf(), false));
    }
    if let Some(file) = env.filter(|v| !v.is_empty()) {
        return Ok((PathBuf::from(file), false));
    }
    Ok((state()?.join(DEV_AGENT_FILE), true))
}

/// Where the server is: its URL's authority and path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Server {
    /// The scheme, authority and path, without a trailing `/`: what requests' paths follow, in
    /// proofs' `htu` and the assertion's `aud`.
    pub(crate) url: String,
    /// Whether it is `https`: else plain HTTP, to this machine alone.
    pub(crate) tls: bool,
    /// `HOST` or `HOST:PORT`, as the URL has it: the `Host` header.
    pub(crate) authority: String,
    pub(crate) host: String,
    pub(crate) port: u16,
    /// The URL's path, without a trailing `/`.
    pub(crate) base_path: String,
}

impl Server {
    /// Its scheme and authority: what a request's whole path follows in its proof's `htu`.
    pub(crate) fn origin(&self) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        format!("{scheme}://{}", self.authority)
    }
}

/// Parses a server URL: `https://HOST[:PORT]`, with an optional path, and no query, fragment or
/// userinfo. `http://` is taken for this machine alone (`localhost`, or a loopback address), where
/// the quick start serves it: a token never crosses a network in the clear.
pub(crate) fn server(url: &str) -> Result<Server> {
    let bad = || {
        anyhow!(
            "the server URL {url:?} must be https://HOST[:PORT], with an optional path (http:// \
             only for this machine: localhost or 127.0.0.1)"
        )
    };
    let (tls, rest) = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
        (Some(rest), _) => (true, rest),
        (None, Some(rest)) => (false, rest),
        (None, None) => return Err(bad()),
    };
    if rest.contains(['?', '#', '@']) {
        return Err(bad());
    }
    let authority = rest.split('/').next().unwrap_or(rest);
    if authority.is_empty() {
        return Err(bad());
    }
    let (host, port) = split_authority(authority, if tls { 443 } else { 80 })?;
    if !tls && !loopback(&host) {
        return Err(bad());
    }
    let scheme = if tls { "https" } else { "http" };
    let base_path = rest[authority.len()..].trim_end_matches('/').to_owned();
    Ok(Server {
        url: format!("{scheme}://{authority}{base_path}"),
        tls,
        authority: authority.to_owned(),
        host,
        port,
        base_path,
    })
}

/// Whether `host` is this machine: `localhost`, or a loopback address.
fn loopback(host: &str) -> bool {
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// `host[:port]` or `[v6][:port]`, the port `default` when it isn't given.
pub(crate) fn split_authority(authority: &str, default: u16) -> Result<(String, u16)> {
    let default = default.to_string();
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !port.ends_with(']') => (host, port),
        _ => (authority, default.as_str()),
    };
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    let port = port
        .parse()
        .map_err(|_| anyhow!("the server URL's port {port:?} isn't a number"))?;
    if host.is_empty() {
        bail!("the server URL has no host: {authority:?}");
    }
    Ok((host.to_owned(), port))
}

/// What TLS trusts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Trust {
    /// Exactly the certificates of the agent file's `ca_file`, as roots.
    Ca {
        file: PathBuf,
        certs: Vec<CertificateDer<'static>>,
    },
    /// The web PKI's roots.
    WebPki,
}

impl Trust {
    /// For error messages: what salsa trusts.
    pub(crate) fn describe(&self) -> String {
        match self {
            Self::Ca { file, .. } => {
                format!("salsa trusts only the certificates in {}", file.display())
            }
            Self::WebPki => {
                "salsa trusts the web PKI's roots (the agent file names no ca_file)".to_owned()
            }
        }
    }

    /// A rustls client config that trusts it, with the webpki verifier, which checks the name.
    pub(crate) fn client_config(&self) -> Result<rustls::ClientConfig> {
        let mut roots = rustls::RootCertStore::empty();
        match self {
            Self::Ca { file, certs } => {
                for cert in certs {
                    roots
                        .add(cert.clone())
                        .with_context(|| format!("reading {}", file.display()))?;
                }
            }
            Self::WebPki => roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned()),
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        Ok(rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth())
    }
}

/// An agent file, read and checked. No `Debug`: it holds the key.
pub(crate) struct Agent {
    pub(crate) server: Server,
    pub(crate) principal: String,
    pub(crate) key: ClientKey,
    pub(crate) trust: Trust,
}

/// Reads the agent file `path` (`dev` says whether it is `--dev`'s), its key and its CA file;
/// `url` overrides its `url`.
pub(crate) fn load(path: &Path, dev: bool, url: Option<&str>) -> Result<Agent> {
    let read = || -> Result<(AgentFile, Server)> {
        let bytes = std::fs::read(path)?;
        let file: AgentFile = serde_json::from_slice(&bytes)?;
        let server = server(url.unwrap_or(&file.url))?;
        Ok((file, server))
    };
    let (file, server) = read().map_err(|e| {
        let mut message = format!("reading {}: {e:#}", path.display());
        if dev {
            message.push_str(
                "; is salsa serve --dev running with this state directory? Outside --dev, pass \
                 --agent-file or set SALSA_AGENT_FILE",
            );
        }
        anyhow!(message)
    })?;
    let dir = path.parent().unwrap_or(Path::new("."));
    let key = read_key(&dir.join(&file.key_file))?;
    let trust = match file.ca_file {
        Some(ca) => {
            let ca = dir.join(ca);
            let certs = read_ca_file(&ca)?;
            Trust::Ca { file: ca, certs }
        }
        None => Trust::WebPki,
    };
    Ok(Agent {
        server,
        principal: file.principal,
        key,
        trust,
    })
}

/// One or more PEM certificates.
fn read_ca_file(path: &Path) -> Result<Vec<CertificateDer<'static>>> {
    let certs = CertificateDer::pem_file_iter(path)
        .and_then(|certs| certs.collect::<Result<Vec<_>, _>>())
        .map_err(|e| anyhow!("reading {}: {e}", path.display()))?;
    if certs.is_empty() {
        bail!("reading {}: it holds no PEM certificate", path.display());
    }
    Ok(certs)
}

/// Reads the key in `path`, refusing a file with any group or other permission bit.
pub(crate) fn read_key(path: &Path) -> Result<ClientKey> {
    let file = std::fs::File::open(path).with_context(|| format!("reading {}", path.display()))?;
    let mode = file
        .metadata()
        .with_context(|| format!("reading {}", path.display()))?
        .permissions()
        .mode();
    if mode & 0o077 != 0 {
        bail!(
            "{} is readable or writable by others (mode {:03o}); run chmod 600 {}",
            path.display(),
            mode & 0o777,
            path.display()
        );
    }
    let mut pem = Zeroizing::new(Vec::new());
    std::io::Read::read_to_end(&mut &file, &mut pem)
        .with_context(|| format!("reading {}", path.display()))?;
    ClientKey::from_pem(&pem).map_err(|e| anyhow!("reading {}: {e}", path.display()))
}

/// The key in `path`: a new one, written there as PKCS#8 PEM with mode 0600, when the file
/// doesn't exist; else the one it holds ([`read_key`]).
pub(crate) fn key_file(path: &Path) -> Result<ClientKey> {
    let created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path);
    match created {
        Ok(mut file) => {
            let der = ClientKey::generate_pkcs8();
            let pem = pkcs8_pem(&der);
            file.write_all(pem.as_bytes())
                .and_then(|()| file.sync_all())
                .with_context(|| format!("writing {}", path.display()))?;
            ClientKey::from_pkcs8(&der).map_err(|e| anyhow!(e))
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => read_key(path),
        Err(e) => Err(e).with_context(|| format!("creating {}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str, mode: u32) {
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn error(result: Result<Agent>) -> String {
        match result {
            Ok(_) => panic!("loaded"),
            Err(e) => format!("{e:#}"),
        }
    }

    /// A self-signed certificate for localhost, as PEM.
    fn cert_pem() -> String {
        rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])
            .unwrap()
            .cert
            .pem()
    }

    #[test]
    fn agent_files_are_read_and_checked() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let state = d.join("state");
        let from_state = || Ok(state.clone());

        // The order: --agent-file, then a non-empty $SALSA_AGENT_FILE, then the dev file.
        let flag = d.join("flag.json");
        assert_eq!(
            locate(Some(&flag), Some("env.json".into()), from_state).unwrap(),
            (flag.clone(), false)
        );
        assert_eq!(
            locate(None, Some("env.json".into()), from_state).unwrap(),
            (PathBuf::from("env.json"), false)
        );
        for env in [None, Some(OsString::new())] {
            assert_eq!(
                locate(None, env, from_state).unwrap(),
                (state.join("dev-agent.json"), true)
            );
        }
        assert!(locate(None, None, || bail!("no state directory")).is_err());

        // A file with relative paths: against the file's directory, not the current one.
        let sub = d.join("agents");
        std::fs::create_dir_all(sub.join("keys")).unwrap();
        key_file(&sub.join("keys/ci.pem")).unwrap();
        write(&sub.join("ca.pem"), &cert_pem(), 0o644);
        let file = sub.join("ci.json");
        write(
            &file,
            r#"{"url":"https://localhost:8444","principal":"ci","key_file":"keys/ci.pem","ca_file":"ca.pem"}"#,
            0o600,
        );
        let agent = load(&file, false, None).unwrap();
        assert_eq!(agent.principal, "ci");
        assert_eq!(
            agent.server,
            Server {
                url: "https://localhost:8444".into(),
                tls: true,
                authority: "localhost:8444".into(),
                host: "localhost".into(),
                port: 8444,
                base_path: String::new(),
            }
        );
        let Trust::Ca { file: ca, certs } = &agent.trust else {
            panic!("no CA")
        };
        assert_eq!((ca, certs.len()), (&sub.join("ca.pem"), 1));
        assert!(agent.trust.client_config().is_ok());
        assert_eq!(
            agent.key.jwk(),
            read_key(&sub.join("keys/ci.pem")).unwrap().jwk()
        );

        // --url overrides the file's url; a path is kept, without its trailing slash.
        let agent = load(&file, false, Some("https://[::1]:9/base/")).unwrap();
        assert_eq!(
            (
                agent.server.url.as_str(),
                agent.server.host.as_str(),
                agent.server.port,
                agent.server.base_path.as_str()
            ),
            ("https://[::1]:9/base", "::1", 9, "/base")
        );

        // The app's agent file has the page's origin: no port on 443, and plain HTTP on a quick
        // start's localhost.
        for (url, tls, port) in [
            ("https://salsa.example.com", true, 443),
            ("https://[2001:db8::1]", true, 443),
            ("http://localhost:8443", false, 8443),
            ("http://127.0.0.1", false, 80),
            ("http://[::1]:9", false, 9),
        ] {
            let server = load(&file, false, Some(url)).unwrap().server;
            assert_eq!(
                (server.url.as_str(), server.tls, server.port),
                (url, tls, port)
            );
            assert_eq!(server.origin(), url);
        }

        // No ca_file, or a null one: the web PKI.
        for ca in ["", r#","ca_file":null"#] {
            write(
                &file,
                &format!(
                    r#"{{"url":"https://localhost:8444","principal":"ci","key_file":"keys/ci.pem"{ca}}}"#
                ),
                0o600,
            );
            assert_eq!(load(&file, false, None).unwrap().trust, Trust::WebPki);
        }

        // An unknown member, a missing one, a wrong type, a bad URL, or no file: refused, naming
        // the file. The dev file's message says how to get one.
        for bad in [
            r#"{"url":"https://localhost:8444","principal":"ci","key_file":"keys/ci.pem","extra":1}"#,
            r#"{"url":"https://localhost:8444","key_file":"keys/ci.pem"}"#,
            r#"{"url":"https://localhost:8444","principal":"ci"}"#,
            r#"{"principal":"ci","key_file":"keys/ci.pem"}"#,
            r#"{"url":"https://localhost:8444","principal":7,"key_file":"keys/ci.pem"}"#,
            r#"{"url":"https://localhost:8444","principal":"ci","key_file":"keys/ci.pem","ca_file":5}"#,
            r#"{"url":"http://salsa.example.com:8444","principal":"ci","key_file":"keys/ci.pem"}"#,
            r#"{"url":"https://localhost:8444/?q","principal":"ci","key_file":"keys/ci.pem"}"#,
            r#"{"url":"https://u@localhost:8444","principal":"ci","key_file":"keys/ci.pem"}"#,
            r#"["not an object"]"#,
            "not json",
        ] {
            write(&file, bad, 0o600);
            let e = error(load(&file, false, None));
            assert!(
                e.starts_with(&format!("reading {}: ", file.display())),
                "{bad}: {e}"
            );
            assert!(!e.contains("salsa serve --dev"), "{e}");
        }
        let e = error(load(&d.join("none.json"), true, None));
        assert!(
            e.starts_with(&format!("reading {}: ", d.join("none.json").display()))
                && e.ends_with(
                    "; is salsa serve --dev running with this state directory? Outside --dev, \
                     pass --agent-file or set SALSA_AGENT_FILE"
                ),
            "{e}"
        );

        // The key file: any group or other bit is refused; so is a file that isn't a key.
        write(
            &file,
            r#"{"url":"https://localhost:8444","principal":"ci","key_file":"keys/ci.pem"}"#,
            0o600,
        );
        let key = sub.join("keys/ci.pem");
        for mode in [0o640, 0o604, 0o620, 0o602, 0o644] {
            std::fs::set_permissions(&key, std::fs::Permissions::from_mode(mode)).unwrap();
            let e = error(load(&file, false, None));
            assert_eq!(
                e,
                format!(
                    "{} is readable or writable by others (mode {mode:03o}); run chmod 600 {}",
                    key.display(),
                    key.display()
                )
            );
        }
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o400)).unwrap();
        assert!(load(&file, false, None).is_ok());
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        write(&key, "not a key\n", 0o600);
        assert!(error(load(&file, false, None)).contains("PKCS#8"));
        std::fs::remove_file(&key).unwrap();
        assert!(error(load(&file, false, None)).starts_with(&format!("reading {}", key.display())));

        // keygen: a new key is 0600 PKCS#8 PEM, and the same file gives the same key again.
        let made = d.join("made.pem");
        let jwk = key_file(&made).unwrap().jwk().clone();
        let meta = std::fs::metadata(&made).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert!(
            std::fs::read_to_string(&made)
                .unwrap()
                .starts_with("-----BEGIN PRIVATE KEY-----\n")
        );
        assert_eq!(key_file(&made).unwrap().jwk(), &jwk);
    }
}
