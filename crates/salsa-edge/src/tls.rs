//! The certificate the edge serves ([`salsa_ledger::tls`]), the hourly look at its end, and its
//! name for the Salsa clients that pin it: `{"certificate": {"sha256", "key", "signature"}}` on
//! each link, signed with the client build key (`docs/design/security.md`, "The Salsa client's
//! trust in its server").

use std::sync::Arc;

use anyhow::Context as _;

pub use salsa_ledger::tls::*;

/// Looks at the served certificate's end once an hour, until shutdown ([`check`]): one in its last
/// 30 days is renewed by the supervisor; a `[tls]` one with nothing after it, once due, is a
/// warning, logged once a day.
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
        name_to_clients(&state, &served).await;
    }
}

/// What a server on this state directory serves, for the CLI beside it (`salsa target code`): the
/// URL browsers use and the SHA-256 of its certificate, as the app shows both. Neither is a secret.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ServedAt {
    pub url: String,
    /// `None` when the certificate isn't Salsa's to name: ACME's, or plain HTTP.
    pub pin: Option<String>,
    /// `[tls]`'s certificate file, which the server takes a new certificate from as it runs.
    #[serde(default)]
    pub cert_file: Option<std::path::PathBuf>,
}

impl ServedAt {
    fn path(state_dir: &std::path::Path) -> std::path::PathBuf {
        state_dir.join("served.json")
    }

    /// What the server that ran last on `state_dir` wrote down, with the pin of what `cert_file`
    /// has now, when it can be read; `None` when no server has.
    pub fn read(state_dir: &std::path::Path) -> Option<Self> {
        let mut at: Self =
            serde_json::from_slice(&std::fs::read(Self::path(state_dir)).ok()?).ok()?;
        if let Some(pin) = at
            .cert_file
            .as_ref()
            .and_then(|file| pin_of(&std::fs::read(file).ok()?).ok())
        {
            at.pin = Some(pin);
        }
        Some(at)
    }

    /// Writes it. The edge's sandbox lets it make no file there, so it is written before it goes on
    /// ([`crate::Edge::prepare`]), and after a renewal by the supervisor ([`Self::renewed`]).
    pub(crate) fn write(&self, state_dir: &std::path::Path) -> anyhow::Result<()> {
        write_atomically(&Self::path(state_dir), &serde_json::to_vec(self)?, 0o600)
    }

    /// Writes down the certificate that the supervisor just sent the edge, a PEM chain, in place
    /// of the one served before.
    pub fn renewed(state_dir: &std::path::Path, cert: &[u8]) -> anyhow::Result<()> {
        let Some(mut at) = Self::read(state_dir) else {
            return Ok(());
        };
        at.pin = Some(pin_of(cert).context("the renewed certificate")?);
        at.write(state_dir)
    }
}

/// The SHA-256 of the first certificate of `pem`, a chain.
fn pin_of(pem: &[u8]) -> anyhow::Result<String> {
    use rustls::pki_types::pem::PemObject as _;
    let leaf = rustls::pki_types::CertificateDer::from_pem_slice(pem)
        .map_err(|e| anyhow::anyhow!("no certificate in PEM: {e}"))?;
    Ok(leaf_info(&leaf)?.sha256)
}

/// Tells this node's links which certificate is served, when they haven't been told.
pub(crate) async fn name_to_clients(state: &crate::AppState, served: &Served) {
    let sha256 = served.info().sha256;
    let told = &state.salsa_clients.certificate;
    if told
        .borrow()
        .as_ref()
        .is_some_and(|t| t["certificate"]["sha256"] == *sha256)
    {
        return;
    }
    match state.keys.sign_client_certificate(&sha256).await {
        Ok((key, signature)) => {
            told.send_replace(Some(serde_json::json!({ "certificate": {
                "sha256": sha256,
                "key": key,
                "signature": signature,
            }})));
        }
        Err(e) => tracing::warn!(
            error = %e,
            "the certificate isn't named to the Salsa clients; it is tried again in an hour"
        ),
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
    if !due(Kind::SelfSigned, &info, now) {
        return;
    }
    if served.kind() == Kind::Configured {
        // `salsa cert`'s next one, or an operator's new files.
        match state.supervisor.renew_certificate(&info.sha256).await {
            Ok((cert, key)) => match chain_and_key(&cert, key.expose())
                .and_then(|(certs, key)| served.replace(certs, &key, now))
            {
                Ok(new) if new.sha256 != info.sha256 => {
                    tracing::info!(
                        old_sha256 = %info.sha256,
                        sha256 = %new.sha256,
                        not_after = %salsa_control::store::rfc3339(new.not_after),
                        "serving the next [tls] certificate"
                    );
                    return;
                }
                Ok(_) => {}
                Err(e) => tracing::warn!(
                    error = %format!("{e:#}"),
                    "the next [tls] certificate doesn't load"
                ),
            },
            Err(e) => tracing::warn!(error = %e, "[tls]'s files don't load now"),
        }
        if !due(served.kind(), &info, now) {
            return;
        }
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
                    hint = "replace [tls] cert_file and key_file: they are read again within the hour",
                    "the [tls] certificate nears its end"
                );
            }
        }
        Kind::SelfSigned => match state.supervisor.renew_certificate(&info.sha256).await {
            Ok((cert, key)) => match chain_and_key(&cert, key.expose())
                .and_then(|(certs, key)| served.replace(certs, &key, now))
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

/// A self-signed certificate made in `dir`, served by `state`'s edge: its SHA-256.
#[cfg(test)]
pub(crate) fn test_served(dir: &std::path::Path, state: &crate::AppState) -> String {
    let (certs, key) = load_or_create_dev_cert(dir).unwrap();
    let served = Served::new(Kind::SelfSigned, certs, &key).unwrap();
    let sha256 = served.info().sha256;
    state.serving_cert.set(Arc::new(served)).unwrap();
    sha256
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use rustls::ServerConfig;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
    use salsa_devkit::cert::TestCa;
    use sha2::{Digest, Sha256};

    use super::*;
    use crate::config::TlsFiles;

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
        let renewed = served
            .replace(certs, &key, salsa_control::store::now())
            .unwrap();
        assert_ne!(renewed.sha256, first.sha256);
        assert!(renewed.not_after >= first.not_after);
        assert_eq!(read_cert_info(&paths.cert).unwrap(), renewed);
        assert_eq!(served_leaf(config).await, renewed, "the next handshake");
        assert_eq!(served.info(), renewed);
    }

    /// The address and the pin are read back as written, and a renewed certificate's replaces them.
    #[test]
    fn what_is_served_is_written_down_beside_the_store() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(ServedAt::read(dir.path()), None);
        let mut at = ServedAt {
            url: "https://salsa.example".into(),
            pin: Some("ab".repeat(32)),
            cert_file: None,
        };
        at.write(dir.path()).unwrap();
        assert_eq!(ServedAt::read(dir.path()), Some(at.clone()));
        let (certs, _) = load_or_create_dev_cert(dir.path()).unwrap();
        let pem = fs::read(DevCertPaths::new(dir.path()).cert).unwrap();
        ServedAt::renewed(dir.path(), &pem).unwrap();
        at.pin = Some(leaf_info(&certs[0]).unwrap().sha256);
        assert_eq!(ServedAt::read(dir.path()), Some(at.clone()));
        // `[tls]`'s file, given a new certificate since; and one that can't be read.
        let pin = at.pin.replace("ab".repeat(32));
        at.cert_file = Some(DevCertPaths::new(dir.path()).cert);
        at.write(dir.path()).unwrap();
        assert_eq!(ServedAt::read(dir.path()).unwrap().pin, pin);
        at.cert_file = Some(dir.path().join("gone.pem"));
        at.write(dir.path()).unwrap();
        assert_eq!(ServedAt::read(dir.path()), Some(at));
        fs::write(dir.path().join("served.json"), "half").unwrap();
        assert_eq!(ServedAt::read(dir.path()), None);
    }

    /// The supervisor's renewal, as `salsa serve` gives it (main.rs's).
    fn renew_as_serve_does(
        from: &salsa_supervisor::Certificates,
        sha256: &str,
    ) -> Result<salsa_ipc::control::CertificateFiles, String> {
        let (cert, key) = match &from.config {
            Some(config) => renew_configured(
                &from.state_dir,
                &crate::config::load_tls(config).unwrap().unwrap(),
                from.host.as_deref(),
                sha256,
            ),
            None => renew_dev_cert(&from.state_dir, sha256),
        }
        .map_err(|e| format!("{e:#}"))?;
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
                config: None,
                host: None,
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

    /// `salsa cert`'s certificate in its last 30 days gives way, while the edge serves, to the next
    /// it made, from files nothing wrote to: the same authority vouches for it, a Salsa client that
    /// pinned the old one is still shown that, and the next start serves the same. In a config whose
    /// [tls] has no next one, nothing changes.
    #[tokio::test]
    async fn a_serving_edge_goes_on_to_salsa_certs_next_certificate() {
        const HOST: &str = "salsa.home.example";
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let (state_dir, out) = (d.join("state"), d.join("tls"));
        fs::create_dir_all(&state_dir).unwrap();
        let now = salsa_control::store::now();
        private_cert(&out, HOST, now - 800 * DAY_S).unwrap();
        let config = d.join("salsa.toml");
        fs::write(
            &config,
            "[tls]\ncert_file = \"tls/cert.pem\"\nkey_file = \"tls/key.pem\"\n",
        )
        .unwrap();
        let files = crate::config::load_tls(&config).unwrap().unwrap();
        let old = load_configured(&files, Some(HOST)).unwrap();
        let source = crate::kept::Source::Files(&files.cert_file, &files.key_file);
        let info = leaf_info(&old.certs[0]).unwrap();
        crate::kept::keep(&state_dir, &info, source, now).unwrap();
        let served = Served::new(Kind::Configured, old.certs, &old.key).unwrap();

        let adapters = salsa_supervisor::Adapters::new("/nonexistent".into()).with_certificates(
            Some(salsa_supervisor::Certificates {
                state_dir: state_dir.clone(),
                config: Some(config),
                host: Some(HOST.to_owned()),
                renew: renew_as_serve_does,
            }),
        );
        let socket = salsa_supervisor::in_process(adapters).unwrap();
        let supervisor = crate::Supervisor::connect(socket).await.unwrap();
        let state = crate::test_state(
            crate::EdgeConfig {
                state_dir: state_dir.clone(),
                dev: true,
                ..crate::EdgeConfig::default()
            },
            supervisor,
        )
        .await;

        // Its successors out of the way: it is served to its end, with a warning once it is due.
        fs::rename(out.join("next"), out.join("away")).unwrap();
        let mut warned = None;
        check(&state, &served, now, &mut warned).await;
        assert_eq!(
            (served.info(), warned),
            (info.clone(), None),
            "25 days left"
        );
        check(&state, &served, now + 15 * DAY_S, &mut warned).await;
        assert!(served.info() == info && warned.is_some(), "10 days left");
        fs::rename(out.join("away"), out.join("next")).unwrap();

        check(&state, &served, now, &mut None).await;
        let new = served.info();
        assert!(new.not_after - now > 700 * DAY_S, "{new:?}");
        assert_eq!(read_cert_info(&files.cert_file).unwrap(), info, "unwritten");
        let (next, from) = configured_now(&files, Some(HOST), now).unwrap();
        assert_eq!(next.sha256, new.sha256, "the next start's");
        let source = crate::kept::Source::Files(&from.cert_file, &from.key_file);
        let kept = crate::kept::keep(&state_dir, &new, source, now).unwrap();
        assert_eq!(kept.len(), 1, "for the clients that pinned it");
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
