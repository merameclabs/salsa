//! The QUIC front door in process: an edge on loopback with its
//! tickets and its certificate on a fake clock, driven by salsa-dev's client over WebTransport.
//! What the edge logged is read from its log.

use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use salsa_control::Principal;
use salsa_control::oidc::Clock;
use salsa_control::ticket::{Attachment, Jwk};
use salsa_devkit::client::{Client, Event, Rejected, Transport, WebTransportOptions};
use salsa_devkit::ticket::{Launch, PopKey, pop_input};
use salsa_proto::control::{ControlMessage, Proof};

use rustls::pki_types::pem::PemObject;

use super::*;
use crate::testlog::Logs;
use crate::{Edge, EdgeConfig};

struct FakeClock(AtomicI64);

impl Clock for FakeClock {
    fn now(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

const HELLO: &str = "[[target]]\nname = \"hello\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = 9\n\
    user = \"nobody\"\n\
    host_key_sha256 = \"SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"\n";

/// A `--dev` edge that serves WebTransport, with the target `hello`, on `clock`: its state, and
/// its `wss://127.0.0.1:PORT/swp` URL. Its state directory is `dir`/state.
async fn dev_edge(dir: &std::path::Path, clock: Arc<FakeClock>) -> (AppState, String) {
    let config = EdgeConfig {
        web_root: Some(dir.to_path_buf()),
        state_dir: dir.join("state"),
        targets: crate::config::Config::parse(HELLO, dir).unwrap(),
        dev: true,
        webtransport: WebTransport::On,
        ..EdgeConfig::default()
    };
    serve(config, clock).await
}

/// An edge with `config` on `clock`, served on loopback sockets of one port number.
async fn serve(config: EdgeConfig, clock: Arc<FakeClock>) -> (AppState, String) {
    let (listener, udp) = crate::test_sockets();
    serve_on(config, clock, listener, udp).await
}

/// [`serve`], on [`crate::test_sockets`] the test made first, to name their port in `config`.
async fn serve_on(
    config: EdgeConfig,
    clock: Arc<FakeClock>,
    listener: std::net::TcpListener,
    udp: Option<std::net::UdpSocket>,
) -> (AppState, String) {
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = AppState::with_clock(
        Arc::new(config),
        supervisor,
        crate::keys::in_process().await,
        clock,
        None,
    )
    .unwrap();
    state.prepare_store().await.unwrap();
    let swp = format!("wss://{}/swp", listener.local_addr().unwrap());
    let edge = Edge::with_state(state.clone(), listener, udp)
        .await
        .unwrap();
    assert_eq!(
        edge.webtransport_addr(),
        Some(edge.local_addr().unwrap()),
        "QUIC is served on the listener's port number"
    );
    tokio::spawn(edge.serve(std::future::pending()));
    (state, swp)
}

fn now() -> Arc<FakeClock> {
    Arc::new(FakeClock(AtomicI64::new(salsa_control::store::now())))
}

fn pinned(hash: &str) -> WebTransportOptions {
    WebTransportOptions {
        pins: vec![hash.to_owned()],
        ..WebTransportOptions::default()
    }
}

/// A WebTransport connection to `url` that pins `hash`, with `headers` on its session request.
async fn connect(url: &str, hash: &str, headers: &[(&str, &str)]) -> anyhow::Result<Client> {
    Client::connect_webtransport(url, false, headers, &pinned(hash)).await
}

/// The status a refused session request was answered.
fn rejected(result: anyhow::Result<Client>) -> u16 {
    let error = match result {
        Ok(_) => panic!("the session request was accepted"),
        Err(error) => error,
    };
    let rejected = error
        .downcast_ref::<Rejected>()
        .unwrap_or_else(|| panic!("not a refusal: {error:#}"));
    assert!(
        rejected.certificate_sha256.is_some(),
        "the handshake finished"
    );
    rejected.status
}

/// `Ping` → `Pong` on `client`, which is past `Welcome`.
async fn ping(client: &mut Client, nonce: u64) {
    client.send(&ControlMessage::Ping { nonce }).await.unwrap();
    loop {
        match tokio::time::timeout(Duration::from_secs(5), client.recv())
            .await
            .expect("a Pong in time")
            .unwrap()
        {
            Event::Message(ControlMessage::Pong { nonce: n }) if n == nonce => return,
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}

/// Every `UTCTime` in a DER certificate, as `YYMMDDHHMMSSZ`: its `notBefore` and `notAfter`.
fn utc_times(der: &[u8]) -> Vec<String> {
    der.windows(15)
        .filter(|w| {
            w[0] == 0x17 && w[1] == 13 && w[14] == b'Z' && w[2..14].iter().all(u8::is_ascii_digit)
        })
        .map(|w| String::from_utf8(w[2..].to_vec()).unwrap())
        .collect()
}

/// `t` as a certificate's `UTCTime`.
fn utc_time(t: i64) -> String {
    // 2026-11-12T01:08:48Z → 261112010848Z
    let text = rfc3339(t);
    text[2..]
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .filter(|c| *c != 'T')
        .collect()
}

fn holds(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Every file beneath `dir`, sorted.
fn files(dir: &std::path::Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(d) = pending.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                found.push(path.strip_prefix(dir).unwrap().display().to_string());
            }
        }
    }
    found.sort();
    found
}

/// The certificate is ECDSA P-256, with the one name, valid from an hour before it
/// was made until 13 days after; once it is 7 days old it is replaced, the hash a ticket response
/// offers changes with it, and a connection made before still works; nothing is written.
#[tokio::test]
async fn wt_certificate_is_short_lived_and_rotates() {
    let dir = tempfile::tempdir().unwrap();
    let clock = now();
    let t0 = clock.now();
    let (state, swp) = dev_edge(dir.path(), clock.clone()).await;
    let certificates = state
        .webtransport
        .clone()
        .expect("the edge serves WebTransport");
    let key = PopKey::generate();
    let what = Launch::Open("hello".into());
    let offered = || async {
        salsa_devkit::ticket::issue(&swp, &what, &key, &[], true)
            .await
            .unwrap()
            .certificate_hashes
    };

    // The first certificate: what a ticket response offers, and what it is.
    let first = certificates.sha256();
    assert_eq!(offered().await, std::slice::from_ref(&first));
    let der = certificates.der();
    assert_eq!(first, salsa_ipc::hex(&Sha256::digest(&der)));
    // id-ecPublicKey with prime256v1, signed with ecdsa-with-SHA256.
    assert!(holds(
        &der,
        &[0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01]
    ));
    assert!(holds(
        &der,
        &[0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07]
    ));
    assert!(holds(
        &der,
        &[0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02]
    ));
    assert!(holds(&der, CERT_NAME.as_bytes()));
    // 13 days and an hour: under the 14 days a browser allows a pinned certificate.
    assert_eq!(
        utc_times(&der),
        [utc_time(t0 - 3600), utc_time(t0 + 13 * 86_400)]
    );
    assert_eq!(CERT_BACKDATE_S + CERT_LIFETIME_S, 13 * 86_400 + 3600);
    let before = files(dir.path());
    assert!(
        before.contains(&"state/tls/cert.pem".to_owned())
            && before.contains(&"state/tls/key.pem".to_owned()),
        "{before:?}"
    );
    // QUIC serves it, and not the HTTPS certificate in <state>/tls/.
    let https = std::fs::read_to_string(dir.path().join("state/tls/cert.pem")).unwrap();
    let (mut a, _) = Client::attach_over(Transport::Webtransport, &swp, true, &what, &[], &key)
        .await
        .unwrap();
    let presented = a
        .webtransport()
        .unwrap()
        .certificate_sha256()
        .unwrap()
        .to_owned();
    assert_eq!(presented, first);
    let https_der = rustls::pki_types::CertificateDer::from_pem_slice(https.as_bytes()).unwrap();
    assert_ne!(
        presented,
        salsa_ipc::hex(&Sha256::digest(https_der.as_ref()))
    );
    ping(&mut a, 1).await;

    // A day short of a week: it stays.
    clock.0.store(t0 + 7 * 86_400 - 1, Ordering::SeqCst);
    assert!(!certificates.rotate_if_due());
    assert_eq!(certificates.sha256(), first);

    // Seven days old: replaced, served and offered from here on.
    let t1 = t0 + 7 * 86_400;
    clock.0.store(t1, Ordering::SeqCst);
    assert!(certificates.rotate_if_due());
    let second = certificates.sha256();
    assert_ne!(second, first);
    assert_eq!(offered().await, std::slice::from_ref(&second));
    assert_eq!(
        utc_times(&certificates.der()),
        [utc_time(t1 - 3600), utc_time(t1 + 13 * 86_400)]
    );
    assert!(!certificates.rotate_if_due(), "the new one is new");
    let (mut b, _) = Client::attach_over(Transport::Webtransport, &swp, true, &what, &[], &key)
        .await
        .unwrap();
    assert_eq!(
        b.webtransport().unwrap().certificate_sha256(),
        Some(second.as_str())
    );
    ping(&mut b, 2).await;
    // The connection made before the rotation still works.
    ping(&mut a, 3).await;
    // A client that pins the old one fails the handshake, and its error names the certificate.
    let stale = connect(&swp, &first, &[])
        .await
        .err()
        .expect("refused")
        .to_string();
    assert!(
        stale.contains("certificate") && stale.contains(&second),
        "{stale}"
    );

    // Nothing was written: the certificate and its key are in memory only.
    assert_eq!(files(dir.path()), before);
}

/// The stateless-reset token `keys` give a connection ID.
fn reset_token(keys: &QuicKeys) -> Vec<u8> {
    let mut token = vec![0; keys.reset.signature_len()];
    keys.reset.sign(b"a connection id", &mut token);
    token
}

/// Whether a connection ID `issuer` gave is one `knower` knows for its own.
fn knows(issuer: &QuicKeys, knower: &QuicKeys) -> bool {
    use quinn::ConnectionIdGenerator;
    use quinn_proto::HashedConnectionIdGenerator as Ids;
    let cid = Ids::from_key(issuer.cid).generate_cid();
    Ids::from_key(knower.cid).validate(&cid).is_ok()
}

/// Whether an address-validation token `sealer` sealed is one `opener` opens.
fn opens(sealer: &QuicKeys, opener: &QuicKeys) -> bool {
    let mut token = b"an address and when".to_vec();
    sealer
        .token
        .aead_from_hkdf(b"its random bytes")
        .seal(&mut token, &[])
        .unwrap();
    opener
        .token
        .aead_from_hkdf(b"its random bytes")
        .open(&mut token, &[])
        .is_ok()
}

/// QUIC's stateless-reset, connection-ID and token keys are the node's: two edges on one state directory (one
/// started in a kill -9'd one's place) have the same, from the secret the first made in
/// `<state>/tls/quic-secret` (0600, in 0700); another node's are its own. A secret that isn't
/// one is refused, by its file's name.
#[tokio::test]
async fn two_edges_on_one_state_directory_share_their_quic_keys() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (a, _) = dev_edge(dir.path(), now()).await;
    let secret = dir.path().join("state").join(SECRET_FILE);
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(std::fs::read(&secret).unwrap().len(), 32);
    assert_eq!(mode(&secret), 0o600);
    assert_eq!(mode(secret.parent().unwrap()), 0o700);
    let made = std::fs::read(&secret).unwrap();
    let (b, _) = dev_edge(dir.path(), now()).await;
    assert_eq!(
        std::fs::read(&secret).unwrap(),
        made,
        "the second edge read it"
    );
    let keys = |s: &AppState| s.webtransport.as_ref().unwrap().keys.clone();
    let (a, b) = (keys(&a), keys(&b));
    assert_eq!(reset_token(&a), reset_token(&b));
    assert!(knows(&a, &b) && knows(&b, &a));
    assert!(opens(&a, &b) && opens(&b, &a));

    let elsewhere = tempfile::tempdir().unwrap();
    let (c, _) = dev_edge(elsewhere.path(), now()).await;
    let c = keys(&c);
    assert_ne!(reset_token(&a), reset_token(&c));
    assert!(!knows(&a, &c));
    assert!(!opens(&a, &c));

    std::fs::write(&secret, b"short").unwrap();
    let refused = QuicKeys::load_or_create(&dir.path().join("state"))
        .err()
        .expect("refused")
        .to_string();
    assert!(refused.contains("tls/quic-secret"), "{refused}");
}

/// The checks' table, row by row and in its order, in `--dev` and in login mode: the status,
/// and the reason the log names. A request that passes is taken whatever cookie it carries.
#[tokio::test]
async fn wt_session_requests_are_checked() {
    let (logs, _guard) = Logs::capture();
    let refusals = || logs.lines("webtransport session refused");
    let last = |status: u16, reason: &str| {
        let lines = refusals();
        let line = lines.last().expect("a refusal was logged");
        assert!(
            line.contains(&format!("status={status}"))
                && line.contains(&format!("reason=\"{reason}\"")),
            "{line}"
        );
    };

    // --dev.
    let dir = tempfile::tempdir().unwrap();
    let (state, swp) = dev_edge(dir.path(), now()).await;
    let hash = state.webtransport.as_ref().unwrap().sha256();
    let origin = swp.replace("wss://", "https://").replace("/swp", "");
    let base = swp.trim_end_matches("/swp").to_owned();
    assert_eq!(
        rejected(connect(&format!("{base}/nope"), &hash, &[]).await),
        404
    );
    last(404, "path");
    assert_eq!(
        rejected(connect(&format!("{base}/swp/x"), &hash, &[]).await),
        404
    );
    last(404, "path");
    let evil = [("Origin", "https://evil.example")];
    assert_eq!(rejected(connect(&swp, &hash, &evil).await), 403);
    last(403, "origin");
    let http = origin.replace("https://", "http://");
    assert_eq!(
        rejected(connect(&swp, &hash, &[("Origin", &http)]).await),
        403
    );
    last(403, "origin");
    let bad = format!("{swp}?dev_latency_ms=abc");
    assert_eq!(rejected(connect(&bad, &hash, &[]).await), 400);
    last(400, "dev_latency_ms");
    // The order: the path before the Origin, and the Origin before the latency.
    assert_eq!(
        rejected(connect(&format!("{base}/nope"), &hash, &evil).await),
        404
    );
    assert_eq!(rejected(connect(&bad, &hash, &evil).await), 403);
    let refused = refusals().len();
    assert_eq!(refused, 7);
    // Taken: with no Origin, with the page's own, with a query, and with a cookie, which is
    // never read: the ticketless Hello is refused all the same.
    for (url, headers) in [
        (swp.clone(), vec![]),
        (swp.clone(), vec![("Origin", origin.as_str())]),
        (format!("{swp}?dev_latency_ms=5&x=1"), vec![]),
        (swp.clone(), vec![("Cookie", "salsa_session=anything")]),
    ] {
        let mut c = connect(&url, &hash, &headers).await.unwrap();
        refused_without_ticket(&mut c).await;
    }
    assert_eq!(refusals().len(), refused);

    // Login mode, at https://localhost:PORT.
    let dir = tempfile::tempdir().unwrap();
    let (listener, udp) = crate::test_sockets();
    let port = listener.local_addr().unwrap().port();
    let public = format!("https://localhost:{port}");
    let settings = salsa_control::oidc::Settings {
        issuer: "https://127.0.0.1:9/dex".into(),
        client_id: "salsa".into(),
        client_secret: salsa_control::oidc::ClientSecret::new(b"s".to_vec()),
        scopes: vec!["openid".into()],
        extra_roots: Vec::new(),
    };
    let config = EdgeConfig {
        web_root: Some(dir.path().to_path_buf()),
        state_dir: dir.path().join("state"),
        public_url: Some(public.clone()),
        targets: crate::config::Config {
            oidc: Some(crate::config::Oidc(Arc::new(settings))),
            ..crate::config::Config::default()
        },
        dev: false,
        webtransport: WebTransport::On,
        ..EdgeConfig::default()
    };
    let (state, _) = serve_on(config, now(), listener, udp).await;
    let hash = state.webtransport.as_ref().unwrap().sha256();
    let named = format!("wss://localhost:{port}");
    let by_address = format!("wss://127.0.0.1:{port}");
    let ours = [("Origin", public.as_str())];
    // Another authority: 421, before anything else is looked at.
    assert_eq!(
        rejected(connect(&format!("{by_address}/swp"), &hash, &ours).await),
        421
    );
    last(421, "authority");
    assert_eq!(
        rejected(connect(&format!("{by_address}/nope"), &hash, &evil).await),
        421
    );
    last(421, "authority");
    assert_eq!(
        rejected(connect(&format!("{named}/nope"), &hash, &ours).await),
        404
    );
    last(404, "path");
    // The Origin is required, and must be the public one.
    assert_eq!(
        rejected(connect(&format!("{named}/swp"), &hash, &[]).await),
        403
    );
    last(403, "origin");
    assert_eq!(
        rejected(connect(&format!("{named}/swp"), &hash, &evil).await),
        403
    );
    last(403, "origin");
    assert_eq!(refusals().len(), refused + 5);
    // Taken, with a cookie that isn't a session and a parameter that is --dev's alone.
    let cookie = [
        ("Origin", public.as_str()),
        ("Cookie", "salsa_session=nothing"),
    ];
    let mut c = connect(&format!("{named}/swp?dev_latency_ms=abc"), &hash, &cookie)
        .await
        .unwrap();
    refused_without_ticket(&mut c).await;
    assert_eq!(refusals().len(), refused + 5);
}

/// In login mode a session request may name this node's own URL (`[node] url`)
/// too, at `/swp` or the iframe page's `/swp/embed`, from a page of the public origin; another
/// origin there is 403, and another path 404.
#[tokio::test]
async fn a_session_request_at_this_node_s_own_url_is_taken_from_the_public_origin() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, udp) = crate::test_sockets();
    let port = listener.local_addr().unwrap().port();
    let public = format!("https://localhost:{port}");
    let settings = salsa_control::oidc::Settings {
        issuer: "https://127.0.0.1:9/dex".into(),
        client_id: "salsa".into(),
        client_secret: salsa_control::oidc::ClientSecret::new(b"s".to_vec()),
        scopes: vec!["openid".into()],
        extra_roots: Vec::new(),
    };
    let mut targets = crate::config::Config {
        oidc: Some(crate::config::Oidc(Arc::new(settings))),
        ..crate::config::Config::default()
    };
    // The node's own URL: its address, which the public URL isn't.
    targets.node.url = Some(format!("https://127.0.0.1:{port}"));
    // The iframe page's `/swp/embed` is served there too (the embed kit's frame, straight to its
    // session's node).
    targets.embed = Some(crate::config::Embed {
        origins: vec!["https://portal.example".into()],
        principals: vec!["portal".into()],
    });
    let config = EdgeConfig {
        web_root: Some(dir.path().to_path_buf()),
        state_dir: dir.path().join("state"),
        public_url: Some(public.clone()),
        targets,
        dev: false,
        webtransport: WebTransport::On,
        ..EdgeConfig::default()
    };
    let (state, _) = serve_on(config, now(), listener, udp).await;
    let hash = state.webtransport.as_ref().unwrap().sha256();
    let own = format!("wss://127.0.0.1:{port}");
    let ours = [("Origin", public.as_str())];
    let mut c = connect(&format!("{own}/swp"), &hash, &ours).await.unwrap();
    refused_without_ticket(&mut c).await;
    let evil = [("Origin", "https://evil.example")];
    assert_eq!(
        rejected(connect(&format!("{own}/swp"), &hash, &evil).await),
        403
    );
    assert_eq!(
        rejected(connect(&format!("{own}/swp"), &hash, &[]).await),
        403
    );
    assert_eq!(
        rejected(connect(&format!("{own}/nope"), &hash, &ours).await),
        404
    );
    let mut c = connect(&format!("{own}/swp/embed"), &hash, &ours)
        .await
        .unwrap();
    refused_without_ticket(&mut c).await;
    assert_eq!(
        rejected(connect(&format!("{own}/swp/embed"), &hash, &evil).await),
        403
    );
}

/// A `Hello` with no ticket on `c`, whose session request was taken: `ticket_refused`, then 4003.
async fn refused_without_ticket(c: &mut Client) {
    c.hello(salsa_proto::SUPPORTED_VERSIONS, None)
        .await
        .unwrap();
    assert!(matches!(
        c.recv().await.unwrap(),
        Event::Message(ControlMessage::Error { code, .. }) if code == "ticket_refused"
    ));
    assert!(matches!(
        c.recv().await.unwrap(),
        Event::Closed(Some(4003), _)
    ));
}

/// What a connection that sent `Hello` with `ticket` heard, after a `Proof` by `key` over the PoP
/// input that names `named`.
async fn handshake(
    client: &mut Client,
    ticket: &str,
    edge: &str,
    key: &PopKey,
    named: &str,
) -> (bool, Option<String>, Option<u16>) {
    client
        .hello(salsa_proto::SUPPORTED_VERSIONS, Some(ticket))
        .await
        .unwrap();
    let mut error = None;
    loop {
        match client.recv().await.unwrap() {
            Event::Message(ControlMessage::Challenge(c)) => {
                let input = pop_input(&c.nonce, ticket, edge, named);
                let signature = key.sign(input.as_bytes());
                client
                    .send(&ControlMessage::Proof(Proof { signature }))
                    .await
                    .unwrap();
            }
            Event::Message(ControlMessage::Welcome(_)) => return (true, error, None),
            Event::Message(ControlMessage::Error { code, .. }) => error = Some(code),
            Event::Closed(code, _) => return (false, error, code),
            other => panic!("unexpected {other:?}"),
        }
    }
}

/// The PoP input's last line is the transport the connection came on, at the edge:
/// a `Proof` made for the other one is refused, on either.
#[tokio::test]
async fn wt_handshake_binds_the_transport() {
    let (logs, _guard) = Logs::capture();
    let dir = tempfile::tempdir().unwrap();
    let (state, swp) = dev_edge(dir.path(), now()).await;
    let hash = state.webtransport.as_ref().unwrap().sha256();
    let edge = state.tickets.edge().to_owned();
    let key = PopKey::generate();
    let jwk = Jwk::from_value(&key.jwk()).unwrap();
    let ticket = || {
        let what = Attachment::Open {
            target: "hello".into(),
        };
        state
            .tickets
            .mint(&Principal::Dev, &what, &jwk)
            .ticket
            .to_string()
    };
    let refused = (false, Some("ticket_refused".to_owned()), Some(4003));
    let last_reason = || {
        let lines = logs.lines("ticket refused reason=");
        lines
            .last()
            .expect("a refusal")
            .split("reason=")
            .nth(1)
            .unwrap()
            .to_owned()
    };

    // Over WebTransport: Welcome with a webtransport proof, and the log names the transport.
    let mut wt = connect(&swp, &hash, &[]).await.unwrap();
    assert_eq!(
        handshake(&mut wt, &ticket(), &edge, &key, "webtransport").await,
        (true, None, None)
    );
    assert_eq!(logs.count("SWP connection open"), 1);
    assert!(logs.lines("SWP connection open")[0].contains("transport=\"webtransport\""));
    ping(&mut wt, 1).await;
    // A proof made for WSS is refused there.
    let mut wt = connect(&swp, &hash, &[]).await.unwrap();
    assert_eq!(
        handshake(&mut wt, &ticket(), &edge, &key, "wss").await,
        refused
    );
    assert!(last_reason().starts_with("\"proof\""), "{}", last_reason());

    // Over WSS: the same, the other way round.
    let mut ws = Client::connect(&swp, true).await.unwrap();
    assert_eq!(
        handshake(&mut ws, &ticket(), &edge, &key, "webtransport").await,
        refused
    );
    assert!(last_reason().starts_with("\"proof\""), "{}", last_reason());
    assert_eq!(logs.lines("ticket refused reason=").len(), 2);
    let mut ws = Client::connect(&swp, true).await.unwrap();
    assert_eq!(
        handshake(&mut ws, &ticket(), &edge, &key, "wss").await,
        (true, None, None)
    );
    assert!(logs.lines("SWP connection open")[1].contains("transport=\"wss\""));

    // Asked for its Challenge ahead of Hello (`?challenge=early`): it comes on a stream of its
    // own before the client has said a word, and it is the nonce the proof signs, with no other.
    let early = format!("{swp}?challenge=early");
    let mut wt = connect(&early, &hash, &[]).await.unwrap();
    let Event::Message(ControlMessage::Challenge(challenge)) = wt.recv().await.unwrap() else {
        panic!("expected the Challenge first");
    };
    let named = ticket();
    wt.hello(salsa_proto::SUPPORTED_VERSIONS, Some(&named))
        .await
        .unwrap();
    let input = pop_input(&challenge.nonce, &named, &edge, "webtransport");
    wt.send(&ControlMessage::Proof(Proof {
        signature: key.sign(input.as_bytes()),
    }))
    .await
    .unwrap();
    assert!(matches!(
        wt.recv().await.unwrap(),
        Event::Message(ControlMessage::Welcome(_))
    ));
    assert_eq!(logs.count("SWP connection open"), 3);
    ping(&mut wt, 1).await;
    assert_eq!(wt.bulk_streams(), Vec::<u64>::new());
    // A proof over a nonce the edge didn't send is refused, as ever.
    let mut wt = connect(&early, &hash, &[]).await.unwrap();
    assert!(matches!(
        wt.recv().await.unwrap(),
        Event::Message(ControlMessage::Challenge(_))
    ));
    let named = ticket();
    wt.hello(salsa_proto::SUPPORTED_VERSIONS, Some(&named))
        .await
        .unwrap();
    let input = pop_input(&[7u8; 32], &named, &edge, "webtransport");
    wt.send(&ControlMessage::Proof(Proof {
        signature: key.sign(input.as_bytes()),
    }))
    .await
    .unwrap();
    assert!(matches!(
        wt.recv().await.unwrap(),
        Event::Message(ControlMessage::Error { code, .. }) if code == "ticket_refused"
    ));
    assert!(last_reason().starts_with("\"proof\""), "{}", last_reason());
    assert_eq!(logs.lines("ticket refused reason=").len(), 3);
}

/// Over a WebTransport session, a datagram that isn't a numbered motion
/// `Pointer` on channel 1 closes the connection with 4000; a motion datagram before any
/// attachment is dropped, and the connection stays.
#[tokio::test]
async fn client_datagrams_other_than_pointer_motion_close_with_4000() {
    use salsa_proto::channel::{INPUT, TERMINAL};
    use salsa_proto::frame::encode_datagram;
    use salsa_proto::input::{InputMessage, Pointer, Wheel};

    let dir = tempfile::tempdir().unwrap();
    let (state, swp) = dev_edge(dir.path(), now()).await;
    let hash = state.webtransport.as_ref().unwrap().sha256();
    let edge = state.tickets.edge().to_owned();
    let key = PopKey::generate();
    let jwk = Jwk::from_value(&key.jwk()).unwrap();
    let ticket = || {
        let what = Attachment::Open {
            target: "hello".into(),
        };
        state
            .tickets
            .mint(&Principal::Dev, &what, &jwk)
            .ticket
            .to_string()
    };
    let welcomed = || async {
        let mut wt = connect(&swp, &hash, &[]).await.unwrap();
        assert_eq!(
            handshake(&mut wt, &ticket(), &edge, &key, "webtransport").await,
            (true, None, None)
        );
        wt
    };
    let motion = Pointer {
        x: 10,
        y: 20,
        buttons: 0,
        wheel: None,
        seq: Some(1),
        relative: None,
    };

    // Motion before the attachment: dropped, and the connection answers a Ping after it.
    let mut wt = welcomed().await;
    wt.send_input_datagram(&InputMessage::Pointer(motion))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    ping(&mut wt, 1).await;
    wt.send_input_datagram(&InputMessage::Pointer(Pointer {
        seq: Some(2),
        ..motion
    }))
    .unwrap();
    ping(&mut wt, 2).await;

    // Each of these closes its connection with 4000, `bad datagram: …`.
    let keysym = InputMessage::KeySym {
        keysym: 0x61,
        down: true,
        code: None,
    };
    let wheel = InputMessage::Pointer(Pointer {
        wheel: Some(Wheel::Down),
        ..motion
    });
    for (what, datagram) in [
        ("KeySym", encode_datagram(INPUT, &keysym.encode())),
        (
            "channel 3",
            encode_datagram(TERMINAL, &InputMessage::Pointer(motion).encode()),
        ),
        ("wheel", encode_datagram(INPUT, &wheel.encode())),
    ] {
        let mut wt = welcomed().await;
        wt.send_datagram(datagram).unwrap();
        let closed = loop {
            match tokio::time::timeout(Duration::from_secs(5), wt.recv())
                .await
                .expect("closed within 5 s")
                .unwrap()
            {
                Event::Message(ControlMessage::Ping { .. }) => {}
                other => break other,
            }
        };
        match closed {
            Event::Closed(Some(4000), reason) => assert!(
                reason.starts_with("bad datagram: ") && reason.contains(what),
                "{what}: {reason:?}"
            ),
            other => panic!("{what}: expected a close with 4000, got {other:?}"),
        }
    }
}

/// A connection joined to `session`, a stand-in hub the test answers as `role`: over
/// WebTransport or WSS, asking for sound or not. Its client, after `Joined`, and the link the hub
/// would send it events on.
async fn joined(
    state: &AppState,
    swp: &str,
    hub: &mut tokio::sync::mpsc::Receiver<crate::hub::Cmd>,
    session: &str,
    webtransport: bool,
    role: salsa_proto::control::Role,
) -> (Client, crate::hub::Link) {
    use salsa_proto::control::AudioCodec;
    let key = PopKey::generate();
    let jwk = Jwk::from_value(&key.jwk()).unwrap();
    let what = Attachment::Join {
        session: session.into(),
    };
    let ticket = state
        .tickets
        .mint(&Principal::Dev, &what, &jwk)
        .ticket
        .to_string();
    let edge = state.tickets.edge().to_owned();
    let (mut client, named) = if webtransport {
        let hash = state.webtransport.as_ref().unwrap().sha256();
        (connect(swp, &hash, &[]).await.unwrap(), "webtransport")
    } else {
        (Client::connect(swp, true).await.unwrap(), "wss")
    };
    assert_eq!(
        handshake(&mut client, &ticket, &edge, &key, named).await,
        (true, None, None)
    );
    client
        .send(&ControlMessage::Join {
            session_id: session.into(),
            egress: None,
            audio: Some(AudioCodec::Opus),
            pack: None,
            video: Some(salsa_proto::video::VideoCodecs::ALL),
        })
        .await
        .unwrap();
    let link = loop {
        let cmd = tokio::time::timeout(Duration::from_secs(5), hub.recv())
            .await
            .expect("the hub hears the Join")
            .expect("the hub's queue");
        if let crate::hub::Cmd::Join { link, reply, .. } = cmd {
            assert!(link.audio.is_some(), "the attachment asked for sound");
            let _ = reply.send(Ok(crate::hub::Attach {
                viewer_id: format!("v-{named}"),
                role,
                generation: 1,
                channel: salsa_proto::channel::DISPLAY,
                waits: false,
            }));
            break link;
        }
    };
    loop {
        match client.recv().await.unwrap() {
            Event::Message(ControlMessage::Joined { .. }) => break,
            Event::Message(ControlMessage::Ping { .. }) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    (client, link)
}

/// The same frames come as datagrams with `red` over WebTransport, and
/// without `red` on the WebSocket; the hub's counts follow.
#[tokio::test]
async fn audio_rides_datagrams_with_red_over_webtransport_and_the_stream_over_wss() {
    use std::sync::Arc;

    use salsa_proto::audio::AudioMessage;

    use crate::audio::AudioOut;
    use crate::hub::ConnEvent;

    let dir = tempfile::tempdir().unwrap();
    let (state, swp) = dev_edge(dir.path(), now()).await;
    let session = "s-0123abcd";
    let mut cmds = crate::hub::Hub::register_detached(&state.sessions, session, "dev");
    let frames = || {
        (1..=4u64).map(|seq| AudioOut {
            seq,
            data: Arc::new(vec![seq as u8; 80]),
            red: (seq > 1).then(|| Arc::new(vec![seq as u8 - 1; 80])),
            aac: None,
        })
    };
    for webtransport in [true, false] {
        let (mut client, link) = joined(
            &state,
            &swp,
            &mut cmds,
            session,
            webtransport,
            salsa_proto::control::Role::Viewer,
        )
        .await;
        for frame in frames() {
            link.events.send(ConnEvent::Audio(frame)).unwrap();
        }
        let mut got = Vec::new();
        while got.len() < 4 {
            match tokio::time::timeout(Duration::from_secs(5), client.recv())
                .await
                .expect("the sound in time")
                .unwrap()
            {
                Event::Audio {
                    message: AudioMessage::OpusFrame(f),
                    datagram,
                    bytes,
                } => {
                    assert_eq!(f.opus, vec![f.seq as u8; 80]);
                    assert_eq!(datagram, webtransport, "seq {}", f.seq);
                    if datagram {
                        assert!(bytes <= 1000);
                    }
                    got.push((f.seq, f.red));
                }
                Event::Message(ControlMessage::Ping { .. }) => {}
                other => panic!("unexpected {other:?}"),
            }
        }
        // Datagrams keep no order: sort before comparing.
        got.sort_by_key(|(seq, _)| *seq);
        let want: Vec<(u64, Option<Vec<u8>>)> = if webtransport {
            frames()
                .map(|f| (f.seq, f.red.map(|r| r.to_vec())))
                .collect()
        } else {
            frames().map(|f| (f.seq, None)).collect()
        };
        assert_eq!(got, want, "webtransport {webtransport}");
    }
    let hub = crate::hub::lookup(&state.sessions, session).unwrap();
    let counts = hub.audio_out.json(0);
    assert_eq!(
        (counts["datagrams"].as_u64(), counts["stream"].as_u64()),
        (Some(4), Some(4))
    );
    assert_eq!(counts["dropped"], 0);
}

/// The controller's `AudioDelay` reaches its hub as the controller's input,
/// and the hub hands it to the adapter; a viewer's goes nowhere, and gets no error.
#[tokio::test]
async fn audio_delay_from_the_controller_alone_reaches_the_adapter() {
    use salsa_ipc::ToAdapter;
    use salsa_proto::control::Role;
    use salsa_proto::feedback::FeedbackMessage;

    let dir = tempfile::tempdir().unwrap();
    let (state, swp) = dev_edge(dir.path(), now()).await;
    let session = "s-0123abcd";
    let mut cmds = crate::hub::Hub::register_detached(&state.sessions, session, "dev");
    let delays = |cmds: &mut tokio::sync::mpsc::Receiver<crate::hub::Cmd>| {
        let mut out = Vec::new();
        while let Ok(cmd) = cmds.try_recv() {
            if let crate::hub::Cmd::Viewer { viewer_id, message } = cmd
                && let ToAdapter::AudioDelay { ms } = *message
            {
                out.push((viewer_id, ms));
            }
        }
        out
    };
    // The controller's.
    let (mut controller, _link) =
        joined(&state, &swp, &mut cmds, session, true, Role::Controller).await;
    controller
        .send_feedback(&FeedbackMessage::AudioDelay { ms: 85 })
        .await
        .unwrap();
    ping(&mut controller, 1).await;
    assert_eq!(delays(&mut cmds), [("v-webtransport".to_owned(), 85)]);
    // A viewer's: nothing, and no error (the Ping's answer comes, and nothing before it).
    let (mut viewer, _link) = joined(&state, &swp, &mut cmds, session, false, Role::Viewer).await;
    viewer
        .send_feedback(&FeedbackMessage::AudioDelay { ms: 99 })
        .await
        .unwrap();
    viewer
        .send(&ControlMessage::Ping { nonce: 7 })
        .await
        .unwrap();
    loop {
        match tokio::time::timeout(Duration::from_secs(5), viewer.recv())
            .await
            .unwrap()
            .unwrap()
        {
            Event::Message(ControlMessage::Pong { nonce: 7 }) => break,
            Event::Message(ControlMessage::Ping { .. }) => {}
            other => panic!("the viewer got {other:?}"),
        }
    }
    assert!(delays(&mut cmds).is_empty());

    // The hub hands the controller's to the adapter.
    let (_conn, link) = crate::hub::testing::Conn::with_audio();
    let (mut played, opener, _frame) = crate::hub::testing::rdp_desktop(
        state.audit.clone(),
        false,
        salsa_proto::control::Egress::V,
        link,
    )
    .await;
    played
        .hub
        .send(crate::hub::Cmd::Viewer {
            viewer_id: opener,
            message: Box::new(ToAdapter::AudioDelay { ms: 85 }),
        })
        .await;
    crate::hub::testing::settle(&played.hub).await;
    let mut got = Vec::new();
    while let Ok(m) = played.adapter.try_recv() {
        if let ToAdapter::AudioDelay { ms } = m {
            got.push(ms);
        }
    }
    assert_eq!(got, [85]);
}

/// Pre-auth hardening (`design/reliability-and-scale.md` §1): a flood of connections that never
/// authenticate, from one address (127.0.0.2), over TCP and over QUIC, leaves a signed-in person's
/// sessions on another (127.0.0.1) responsive, and their address still gets in; the flood's
/// address has `per_address` connections unproven at most, the rest refused at once, QUIC's
/// unvalidated clients asked to prove their address first, and each refusal counted, those of
/// the connections left to their deadlines too.
#[tokio::test]
async fn a_flood_from_one_address_leaves_a_signed_in_session_responsive() {
    let (logs, _guard) = Logs::capture();
    let dir = tempfile::tempdir().unwrap();
    // Every address capped, loopback included, so that the person's is capped as the flood's.
    let table = "[pre_auth]\nper_address = 16\nquic_retry_above = 4\nuncapped = []\n";
    let config = EdgeConfig {
        web_root: Some(dir.path().to_path_buf()),
        state_dir: dir.path().join("state"),
        targets: crate::config::Config::parse(&format!("{table}{HELLO}"), dir.path()).unwrap(),
        dev: true,
        webtransport: WebTransport::On,
        ..EdgeConfig::default()
    };
    let (state, swp) = serve(config, now()).await;
    let hash = state.webtransport.as_ref().unwrap().sha256();
    let edge = state.tickets.edge().to_owned();
    let addr: std::net::SocketAddr = swp
        .trim_start_matches("wss://")
        .trim_end_matches("/swp")
        .parse()
        .unwrap();
    let key = PopKey::generate();
    let jwk = Jwk::from_value(&key.jwk()).unwrap();
    let ticket = || {
        let what = Attachment::Open {
            target: "hello".into(),
        };
        state
            .tickets
            .mint(&Principal::Dev, &what, &jwk)
            .ticket
            .to_string()
    };
    let (person, flood): (IpAddr, IpAddr) =
        ("127.0.0.1".parse().unwrap(), "127.0.0.2".parse().unwrap());
    let welcome = (true, None, None);

    // The person, signed in over both transports. Until `Welcome` a connection is unproven.
    let mut wss = Client::connect(&swp, true).await.unwrap();
    assert_eq!(
        state.pre_auth.open_from(person),
        1,
        "the upgraded WebSocket"
    );
    assert_eq!(
        handshake(&mut wss, &ticket(), &edge, &key, "wss").await,
        welcome
    );
    let mut wt = connect(&swp, &hash, &[]).await.unwrap();
    assert_eq!(
        state.pre_auth.open_from(person),
        1,
        "the WebTransport session"
    );
    assert_eq!(
        handshake(&mut wt, &ticket(), &edge, &key, "webtransport").await,
        welcome
    );
    assert_eq!(state.pre_auth.open_from(person), 0);

    // The flood, from 127.0.0.2, while the person's sessions are asked to answer.
    let silent = WebTransportOptions {
        local: Some(flood),
        no_main_stream: true,
        ..pinned(&hash)
    };
    let sessions = |n: usize| {
        futures_util::future::join_all(
            (0..n).map(|_| Client::connect_webtransport(&swp, false, &[], &silent)),
        )
    };
    let flooding = async {
        // 12 WebTransport sessions that never send `Hello`: the 4 past `quic_retry_above` and
        // the 8 after them prove their address first (a Retry), and are taken.
        let first = sessions(12).await;
        assert!(first.iter().all(Result::is_ok));
        assert_eq!(state.pre_auth.retried(), 8);
        // 100 TCP connections that never start TLS: 4 fill the address's 16, and the rest are
        // closed at once.
        let mut tcp = Vec::new();
        for _ in 0..100 {
            let socket = tokio::net::TcpSocket::new_v4().unwrap();
            socket.bind((flood, 0).into()).unwrap();
            tcp.push(socket.connect(addr).await.unwrap());
        }
        // 10 more sessions: each proves its address, and is refused.
        let more = sessions(10).await;
        assert!(more.iter().all(Result::is_err));
        (first, tcp)
    };
    // Meanwhile the person's sessions answer, each Ping within a second.
    let pings = async {
        let mut slowest = Duration::ZERO;
        for nonce in 0..20 {
            let started = std::time::Instant::now();
            ping(&mut wss, nonce).await;
            ping(&mut wt, nonce).await;
            slowest = slowest.max(started.elapsed());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        slowest
    };
    let ((_first, mut tcp), slowest) = tokio::join!(flooding, pings);
    assert!(slowest < Duration::from_secs(1), "a Ping took {slowest:?}");
    assert_eq!(state.pre_auth.open_from(flood), 16);
    assert_eq!(state.pre_auth.refused(), [[96, 0], [10, 0]]);
    assert_eq!(state.pre_auth.retried(), 18);
    let mut closed = 0;
    for stream in &mut tcp {
        let mut byte = [0u8; 1];
        use tokio::io::AsyncReadExt;
        match tokio::time::timeout(Duration::from_millis(100), stream.read(&mut byte)).await {
            Ok(Ok(0) | Err(_)) => closed += 1,
            Ok(Ok(_)) => panic!("nothing is sent before TLS"),
            Err(_) => {}
        }
    }
    assert_eq!(closed, 96);

    // The person's address still gets in, over either transport.
    let mut again = Client::connect(&swp, true).await.unwrap();
    assert_eq!(
        handshake(&mut again, &ticket(), &edge, &key, "wss").await,
        welcome
    );
    let mut again = connect(&swp, &hash, &[]).await.unwrap();
    assert_eq!(
        handshake(&mut again, &ticket(), &edge, &key, "webtransport").await,
        welcome
    );

    // The flood's connections reach their deadlines (5 s for TLS, and the first-frame deadline
    // for the sessions): each is closed and counted, and its address has room again. The
    // person's sessions answer throughout (and their heartbeats are answered).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let mut nonce = 100;
    while state.pre_auth.open_from(flood) > 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the flood's slots are held"
        );
        ping(&mut wss, nonce).await;
        ping(&mut wt, nonce).await;
        nonce += 1;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(state.pre_auth.refused(), [[96, 4], [10, 12]]);
    assert_eq!(logs.count("pre-auth refusals"), 1, "once within 10 s");
    for stream in &mut tcp {
        let mut byte = [0u8; 1];
        use tokio::io::AsyncReadExt;
        assert!(
            matches!(stream.read(&mut byte).await, Ok(0) | Err(_)),
            "closed"
        );
    }
}

/// The edge's first flight, lost on the way, goes again three times [`INITIAL_RTT`] on: the
/// one timer that sends it again (a client's repeated Initial is only acknowledged). quinn's own
/// first round trip (333 ms) made it a second.
#[test]
fn a_lost_first_flight_is_sent_again_within_three_first_round_trips() {
    use quinn_proto::{ClientConfig, DatagramEvent, Endpoint, EndpointConfig};

    let keys = QuicKeys::derive(&[7; SECRET_LEN]);
    let served = Current::make(salsa_control::store::now(), &keys).unwrap();
    let mut server = Endpoint::new(
        Arc::new(EndpointConfig::default()),
        Some(Arc::new(served.config)),
        true,
        None,
    );
    let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .unwrap()
    .with_root_certificates(rustls::RootCertStore::empty())
    .with_no_client_auth();
    tls.alpn_protocols = vec![web_transport_quinn::ALPN.as_bytes().to_vec()];
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap();
    let mut client = Endpoint::new(Arc::new(EndpointConfig::default()), None, true, None);
    let start = std::time::Instant::now();
    let server_addr = "127.0.0.1:4433".parse().unwrap();
    let client_addr = "127.0.0.1:4434".parse().unwrap();
    let (_, mut dialing) = client
        .connect(
            start,
            ClientConfig::new(Arc::new(crypto)),
            server_addr,
            CERT_NAME,
        )
        .unwrap();
    // The client's Initial reaches the edge, which accepts it and sends its flight.
    let mut initial = Vec::new();
    let sent = dialing
        .poll_transmit(start, 1, &mut initial)
        .expect("an Initial");
    initial.truncate(sent.size);
    let mut out = Vec::new();
    let Some(DatagramEvent::NewConnection(incoming)) = server.handle(
        start,
        client_addr,
        None,
        None,
        initial.as_slice().into(),
        &mut out,
    ) else {
        panic!("the Initial makes a connection");
    };
    let (_, mut accepted) = server.accept(incoming, start, &mut out, None).unwrap();
    let mut flight = Vec::new();
    let mut sent = 0;
    while sent < 16 && accepted.poll_transmit(start, 1, &mut flight).is_some() {
        flight.clear();
        sent += 1;
    }
    assert!(
        (1..16).contains(&sent),
        "the edge sent its first flight: {sent} datagrams"
    );
    // Nothing of it arrives, and nothing comes back: the flight's timer is the next to ring.
    let again = accepted.poll_timeout().expect("a timer") - start;
    assert!(
        again <= 3 * INITIAL_RTT + Duration::from_millis(5) && again >= INITIAL_RTT,
        "the first flight would go again after {again:?}"
    );
    accepted.handle_timeout(start + again);
    flight.clear();
    assert!(
        accepted
            .poll_transmit(start + again, 1, &mut flight)
            .is_some(),
        "and it does"
    );
}

/// A ClientHello of two datagrams that the edge reads apart, as a browser's often are (its
/// post-quantum key share fills one by itself): the edge's HTTP/3 SETTINGS still go with its
/// handshake flight. Here nothing of the client's after those two datagrams reaches the edge,
/// so its handshake never ends there: SETTINGS that waited for that never come.
#[tokio::test]
async fn settings_go_with_the_flight_when_the_client_hello_comes_in_two_datagrams() {
    let dir = tempfile::tempdir().unwrap();
    let (state, url) = dev_edge(dir.path(), now()).await;
    let edge: std::net::SocketAddr = url
        .trim_start_matches("wss://")
        .trim_end_matches("/swp")
        .parse()
        .unwrap();
    let der = state.webtransport.as_ref().unwrap().der();

    // Between the client and the edge: the client's first datagram at once, its second 50 ms
    // later, and no other; everything of the edge's.
    let relay = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let relay_addr = relay.local_addr().unwrap();
    let relay = Arc::new(relay);
    tokio::spawn({
        let relay = relay.clone();
        async move {
            let mut client = None;
            let mut from_client = 0;
            let mut buf = vec![0; 65536];
            loop {
                let Ok((n, from)) = relay.recv_from(&mut buf).await else {
                    return;
                };
                if from == edge {
                    if let Some(client) = client {
                        let _ = relay.send_to(&buf[..n], client).await;
                    }
                    continue;
                }
                client = Some(from);
                from_client += 1;
                match from_client {
                    1 => {
                        let _ = relay.send_to(&buf[..n], edge).await;
                    }
                    2 => {
                        let (relay, datagram) = (relay.clone(), buf[..n].to_vec());
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            let _ = relay.send_to(&datagram, edge).await;
                        });
                    }
                    _ => {}
                }
            }
        }
    });

    let mut roots = rustls::RootCertStore::empty();
    roots.add(CertificateDer::from(der)).unwrap();
    let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    // Protocols the edge doesn't speak, to make the ClientHello longer than one datagram.
    tls.alpn_protocols = (0..8)
        .map(|i| format!("{i}{}", "x".repeat(200)).into_bytes())
        .chain([web_transport_quinn::ALPN.as_bytes().to_vec()])
        .collect();
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap();
    let mut client = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    client.set_default_client_config(quinn::ClientConfig::new(Arc::new(crypto)));
    let conn = tokio::time::timeout(
        Duration::from_secs(10),
        client.connect(relay_addr, CERT_NAME).unwrap(),
    )
    .await
    .expect("the handshake ends at the client")
    .expect("the handshake");
    // The edge's control stream: its type (0), then its SETTINGS frame (type 4).
    let mut control = tokio::time::timeout(Duration::from_secs(10), conn.accept_uni())
        .await
        .expect("the edge's SETTINGS came with its flight, before the client's Finished")
        .unwrap();
    let mut head = [0; 2];
    control.read_exact(&mut head).await.unwrap();
    assert_eq!(head, [0, 4]);
}
