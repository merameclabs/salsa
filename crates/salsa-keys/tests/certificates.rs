//! The keys crate's certificates against a real OpenSSH (`salsa-dev testenv sshd`), logged in
//! with russh as the adapter logs in.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use russh::client::{self, Handle};
use russh::keys::ssh_key::private::{Ed25519Keypair, KeypairData};
use russh::keys::{Certificate, HashAlg, PrivateKey, PublicKeyOrCertificate};
use russh::{ChannelMsg, Disconnect};
use salsa_devkit::testenv::{Sshd, SshdOptions};
use salsa_ipc::keys::{CertKind, UserCertRequest};
use salsa_keys::template::{openssh, public_line, sign_user};
use salsa_keys::{FileKeyStore, KeyStore};

const SESSION: &str = "s-0123456789abcdef01234567";

struct Pinned(String);

impl client::Handler for Pinned {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(matches!(key, PublicKeyOrCertificate::PublicKey { .. })
            && key.public_key().fingerprint(HashAlg::Sha256).to_string() == self.0)
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn session_key(seed: u8) -> Arc<PrivateKey> {
    Arc::new(
        PrivateKey::new(
            KeypairData::Ed25519(Ed25519Keypair::from_seed(&[seed; 32])),
            "",
        )
        .unwrap(),
    )
}

/// A CA in a fresh state directory, and an sshd that trusts it and lists `targets`.
fn setup(options: SshdOptions) -> (tempfile::TempDir, FileKeyStore, Sshd) {
    let state = tempfile::tempdir().unwrap();
    let (store, _) = FileKeyStore::open(state.path()).unwrap();
    let sshd = Sshd::start_with(&options).expect("starting the test sshd");
    sshd.info().trust_user_ca(&store.public_line()).unwrap();
    (state, store, sshd)
}

fn certificate(
    store: &dyn KeyStore,
    key: &PrivateKey,
    target: &str,
    user: &str,
    kind: CertKind,
    valid_for_s: u32,
) -> Certificate {
    let who = match kind {
        CertKind::Terminal => "user",
        CertKind::Agent => "agent",
    };
    let request = UserCertRequest {
        public_key: public_line(key.public_key()),
        target: target.into(),
        user: user.into(),
        kind,
        key_id: format!("{who}:dev/s:{SESSION}"),
        valid_for_s,
    };
    let cert = sign_user(store, &request, now()).unwrap();
    // The form the edge carries it in parses back.
    Certificate::from_openssh(&openssh(&cert).unwrap()).unwrap()
}

/// Connects to the sshd and logs in with `cert`: the handle, or `None` if it was refused.
async fn login(sshd: &Sshd, key: &Arc<PrivateKey>, cert: Certificate) -> Option<Handle<Pinned>> {
    let info = sshd.info();
    let config = Arc::new(client::Config::default());
    let mut handle = client::connect(
        config,
        ("127.0.0.1", info.port),
        Pinned(info.host_key_sha256.clone()),
    )
    .await
    .expect("connecting to the test sshd");
    let auth = handle
        .authenticate_openssh_cert(info.user.clone(), key.clone(), cert)
        .await
        .expect("authenticating");
    auth.success().then_some(handle)
}

/// Runs `command` on a new channel: its output.
async fn exec(handle: &Handle<Pinned>, command: &str) -> String {
    let mut channel = handle.channel_open_session().await.unwrap();
    channel.exec(true, command).await.unwrap();
    let mut out = Vec::new();
    while let Some(message) = channel.wait().await {
        match message {
            ChannelMsg::Data { data } => out.extend_from_slice(&data),
            ChannelMsg::Close | ChannelMsg::Eof => break,
            _ => {}
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Waits until sshd's log has `text`.
async fn log_has(sshd: &Sshd, text: &str) -> bool {
    for _ in 0..100 {
        let log = std::fs::read_to_string(&sshd.info().log_file).unwrap_or_default();
        if log.contains(text) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

#[tokio::test]
async fn renewed_certificates_authenticate() {
    let (_state, store, sshd) = setup(SshdOptions {
        targets: vec!["t1".into()],
        ..SshdOptions::default()
    });
    let user = sshd.info().user.clone();
    let key = session_key(1);

    // A certificate valid for 3 s logs in.
    let short = certificate(&store, &key, "t1", &user, CertKind::Agent, 3);
    assert_eq!(short.valid_before() - short.valid_after(), 63);
    let handle = login(&sshd, &key, short.clone())
        .await
        .expect("a fresh certificate logs in");
    assert!(
        exec(&handle, "echo renewed-ok")
            .await
            .contains("renewed-ok")
    );
    handle
        .disconnect(Disconnect::ByApplication, "", "en")
        .await
        .unwrap();

    // Once it has expired it is refused, and sshd says why.
    while now() < short.valid_before() + 1 {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        login(&sshd, &key, short.clone()).await.is_none(),
        "an expired certificate logged in"
    );
    assert!(
        log_has(&sshd, "Certificate invalid: expired").await,
        "sshd didn't log the expired certificate"
    );

    // A renewal for the same key logs in.
    let renewed = certificate(&store, &key, "t1", &user, CertKind::Agent, 3);
    assert_eq!(renewed.public_key(), short.public_key());
    assert_ne!(renewed.serial(), short.serial());
    let handle = login(&sshd, &key, renewed)
        .await
        .expect("the renewal logs in");
    assert!(exec(&handle, "echo again-ok").await.contains("again-ok"));
}

#[tokio::test]
async fn certificate_extensions_are_enforced() {
    let (_state, store, sshd) = setup(SshdOptions {
        targets: vec!["t1".into()],
        allow_tcp_forwarding: true,
        ..SshdOptions::default()
    });
    let user = sshd.info().user.clone();
    let port = sshd.info().port;

    for kind in [CertKind::Terminal, CertKind::Agent] {
        let key = session_key(2);
        let cert = certificate(&store, &key, "t1", &user, kind, 60);
        let handle = login(&sshd, &key, cert)
            .await
            .unwrap_or_else(|| panic!("the {kind:?} certificate didn't log in"));

        // A PTY for a terminal certificate (permit-pty), and none for an agent's.
        let mut channel = handle.channel_open_session().await.unwrap();
        channel
            .request_pty(true, "xterm", 80, 24, 0, 0, &[])
            .await
            .unwrap();
        let pty = loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => break true,
                Some(ChannelMsg::Failure) => break false,
                Some(_) => continue,
                None => panic!("the channel closed"),
            }
        };
        assert_eq!(pty, kind == CertKind::Terminal, "{kind:?}: the PTY request");
        channel.close().await.unwrap();

        // Its exec runs either way.
        assert!(exec(&handle, "echo exec-ok").await.contains("exec-ok"));

        // A direct-tcpip channel is refused for both: the certificate has no
        // permit-port-forwarding, though the sshd allows forwarding.
        let before = std::fs::read_to_string(&sshd.info().log_file).unwrap();
        let forwarded = handle
            .channel_open_direct_tcpip("127.0.0.1", u32::from(port), "127.0.0.1", 40000)
            .await;
        assert!(
            forwarded.is_err(),
            "{kind:?}: a direct-tcpip channel opened"
        );
        assert!(
            log_has(&sshd, "refused local port forward").await,
            "{kind:?}: sshd didn't log the refused forward"
        );
        let after = std::fs::read_to_string(&sshd.info().log_file).unwrap();
        assert!(
            after[before.len()..].contains("refused local port forward"),
            "{kind:?}: no new 'refused local port forward' line"
        );
        handle
            .disconnect(Disconnect::ByApplication, "", "en")
            .await
            .unwrap();
    }

    // A principal for another target is refused, and sshd says why.
    let key = session_key(3);
    let elsewhere = certificate(&store, &key, "t2", &user, CertKind::Terminal, 60);
    assert!(
        login(&sshd, &key, elsewhere).await.is_none(),
        "a certificate for t2 logged in on t1's host"
    );
    assert!(
        log_has(
            &sshd,
            "Certificate does not contain an authorized principal"
        )
        .await,
        "sshd didn't log the unlisted principal"
    );
    // Listing it lets it in, with no restart.
    sshd.info().allow("t2").unwrap();
    let listed = certificate(&store, &key, "t2", &user, CertKind::Terminal, 60);
    assert!(login(&sshd, &key, listed).await.is_some());
}
