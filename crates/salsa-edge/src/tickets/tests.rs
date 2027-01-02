//! The ticketed handshake, in process: an edge on loopback with its
//! tickets on a fake clock, driven by salsa-dev's client. Each refusal's reason is read from the
//! edge's log.

use std::io::Write;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use salsa_control::Principal;
use salsa_control::oidc::Clock;
use salsa_control::ticket::{Attachment, Jwk, Tickets, claims_unverified};
use salsa_devkit::client::{Client, Event};
use salsa_devkit::ticket::{PopKey, pop_input};
use salsa_proto::control::{ControlMessage, Open, Proof};

use crate::{AppState, Edge, EdgeConfig};

struct FakeClock(AtomicI64);

impl Clock for FakeClock {
    fn now(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// The edge's log, in memory.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Log {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }

    /// The reason of the last `ticket refused` line.
    fn last_reason(&self) -> String {
        let text = self.text();
        let line = text
            .lines()
            .rfind(|l| l.contains("ticket refused reason="))
            .expect("a ticket refused line");
        let reason = line.split("reason=").nth(1).expect("a reason");
        reason
            .split_whitespace()
            .next()
            .unwrap()
            .trim_matches('"')
            .to_owned()
    }
}

const HELLO: &str = "[[target]]\nname = \"hello\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = 9\n\
    user = \"nobody\"\n\
    host_key_sha256 = \"SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"\n";

/// An edge serving `state` on `listener`; the SWP URL is `wss://HOST:PORT/swp`.
async fn serve(state: AppState, listener: std::net::TcpListener) {
    let edge = Edge::with_state(state, listener, None).await.unwrap();
    tokio::spawn(edge.serve(std::future::pending()));
}

fn open(target: &str) -> Attachment {
    Attachment::Open {
        target: target.into(),
    }
}

fn jwk(key: &PopKey) -> Jwk {
    Jwk::from_value(&key.jwk()).unwrap()
}

/// What a connection that sent `Hello` with `ticket` heard: Welcome after a proof by `key` (or
/// none), or the refusal.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Welcome,
    /// `Error{code}` (if any), then the close code.
    Refused(Option<String>, Option<u16>),
}

async fn handshake(
    client: &mut Client,
    ticket: Option<&str>,
    edge: &str,
    key: Option<&PopKey>,
) -> Outcome {
    client
        .hello(salsa_proto::SUPPORTED_VERSIONS, ticket)
        .await
        .unwrap();
    let mut error = None;
    loop {
        match client.recv().await.unwrap() {
            Event::Message(ControlMessage::Challenge(c)) => {
                if let Some(key) = key {
                    let input = pop_input(&c.nonce, ticket.unwrap_or_default(), edge, "wss");
                    let signature = key.sign(input.as_bytes());
                    client
                        .send(&ControlMessage::Proof(Proof { signature }))
                        .await
                        .unwrap();
                }
            }
            Event::Message(ControlMessage::Welcome(_)) => return Outcome::Welcome,
            Event::Message(ControlMessage::Error { code, .. }) => error = Some(code),
            Event::Closed(code, _) => return Outcome::Refused(error, code),
            other => panic!("unexpected {other:?}"),
        }
    }
}

fn refused() -> Outcome {
    Outcome::Refused(Some("ticket_refused".into()), Some(4003))
}

#[tokio::test]
async fn swp_handshake_needs_a_ticket_and_a_proof() {
    let log = Log::default();
    let writer = log.clone();
    let _logging = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::INFO)
            .with_writer(move || writer.clone())
            .finish(),
    );
    let now = salsa_control::store::now();
    let clock = Arc::new(FakeClock(AtomicI64::new(now)));
    let dir = tempfile::tempdir().unwrap();
    let config = EdgeConfig {
        web_root: Some(dir.path().to_path_buf()),
        state_dir: dir.path().join("state"),
        targets: crate::config::Config::parse(HELLO, dir.path()).unwrap(),
        first_frame_timeout: Duration::from_millis(500),
        dev: true,
        ..EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = AppState::with_clock(
        Arc::new(config),
        supervisor,
        crate::keys::in_process().await,
        clock.clone(),
        None,
    )
    .unwrap();
    state.prepare_store().await.unwrap();
    let tickets = state.tickets.clone();
    let edge = tickets.edge().to_owned();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let swp = format!("wss://{}/swp", listener.local_addr().unwrap());
    serve(state, listener).await;
    let connect = || async { Client::connect(&swp, true).await.unwrap() };
    let key = PopKey::generate();
    let mint = |principal: &Principal, key: &PopKey| -> String {
        tickets
            .mint(principal, &open("hello"), &jwk(key))
            .ticket
            .to_string()
    };
    let dev = Principal::Dev;

    // A ticket and its proof: Welcome, and the log names the ticket.
    let ticket = mint(&dev, &key);
    let mut c = connect().await;
    assert_eq!(
        handshake(&mut c, Some(&ticket), &edge, Some(&key)).await,
        Outcome::Welcome
    );
    assert!(log.text().contains("ticket accepted"), "{}", log.text());

    // The reasons, each refused with Error{ticket_refused} and 4003.
    // 7: replayed.
    let mut c = connect().await;
    assert_eq!(
        handshake(&mut c, Some(&ticket), &edge, Some(&key)).await,
        refused()
    );
    assert_eq!(log.last_reason(), "replayed");
    // 1: missing.
    let mut c = connect().await;
    assert_eq!(handshake(&mut c, None, &edge, Some(&key)).await, refused());
    assert_eq!(log.last_reason(), "missing");
    // 2: malformed, including a footer. A ticket over 4,096 bytes doesn't get that far: the
    // Hello fails to decode.
    let fresh = mint(&dev, &key);
    let mut c = connect().await;
    let long = format!("v4.public.{}", "A".repeat(4087));
    assert_eq!(
        handshake(&mut c, Some(&long), &edge, Some(&key)).await,
        Outcome::Refused(Some("invalid_value".into()), Some(4000))
    );
    for garbage in [
        "nonsense".to_owned(),
        "v4.public.AAAA".into(),
        "v4.local.AAAA".into(),
        format!("{fresh}.Zm9vdGVy"),
    ] {
        let mut c = connect().await;
        assert_eq!(
            handshake(&mut c, Some(&garbage), &edge, Some(&key)).await,
            refused(),
            "{garbage}"
        );
        assert_eq!(log.last_reason(), "malformed", "{garbage}");
    }
    // 3: signature: one character changed, and another edge's ticket.
    let mut tampered = fresh.into_bytes();
    let i = tampered.len() / 2;
    tampered[i] = if tampered[i] == b'B' { b'C' } else { b'B' };
    let tampered = String::from_utf8(tampered).unwrap();
    let elsewhere = Tickets::new(clock.clone(), true);
    let foreign = elsewhere
        .mint(&dev, &open("hello"), &jwk(&key))
        .ticket
        .to_string();
    for bad in [tampered, foreign] {
        let mut c = connect().await;
        assert_eq!(
            handshake(&mut c, Some(&bad), &edge, Some(&key)).await,
            refused()
        );
        assert_eq!(log.last_reason(), "signature");
    }
    // 4: claims: a user's ticket in --dev, and an extra claim.
    let mut c = connect().await;
    let user = mint(&Principal::User("u-0123456789abcdef01234567".into()), &key);
    assert_eq!(
        handshake(&mut c, Some(&user), &edge, Some(&key)).await,
        refused()
    );
    assert_eq!(log.last_reason(), "claims");
    let mut extra = claims_unverified(&mint(&dev, &key));
    extra["nbf"] = extra["iat"].clone();
    let mut c = connect().await;
    let forged = tickets.sign_claims(&extra);
    assert_eq!(
        handshake(&mut c, Some(&forged), &edge, Some(&key)).await,
        refused()
    );
    assert_eq!(log.last_reason(), "claims");
    // 5: expired, at exp.
    let old = mint(&dev, &key);
    clock.0.fetch_add(60, Ordering::SeqCst);
    let mut c = connect().await;
    assert_eq!(
        handshake(&mut c, Some(&old), &edge, Some(&key)).await,
        refused()
    );
    assert_eq!(log.last_reason(), "expired");
    // 6: audience: this edge's signature, another edge's id.
    let mut aud = claims_unverified(&mint(&dev, &key));
    aud["aud"] = elsewhere.edge().into();
    let mut c = connect().await;
    let forged = tickets.sign_claims(&aud);
    assert_eq!(
        handshake(&mut c, Some(&forged), &edge, Some(&key)).await,
        refused()
    );
    assert_eq!(log.last_reason(), "audience");
    let line = log.text();
    let line = line
        .lines()
        .rfind(|l| l.contains("ticket refused reason="))
        .unwrap();
    assert!(
        line.contains(aud["jti"].as_str().unwrap()),
        "the jti is logged once the signature verified: {line}"
    );

    // The version comes first: refused with 4001, and the ticket isn't spent.
    let ticket = mint(&dev, &key);
    let mut c = connect().await;
    c.hello(&[2], Some(&ticket)).await.unwrap();
    assert!(matches!(
        c.recv().await.unwrap(),
        Event::Message(ControlMessage::Error { code, .. }) if code == "unsupported_version"
    ));
    assert!(matches!(
        c.recv().await.unwrap(),
        Event::Closed(Some(4001), _)
    ));
    let mut c = connect().await;
    assert_eq!(
        handshake(&mut c, Some(&ticket), &edge, Some(&key)).await,
        Outcome::Welcome
    );

    // The ticket is spent at Hello: a connection that never proves leaves it replayed. And
    // the deadline covers the Proof: 4008 at 500 ms.
    let ticket = mint(&dev, &key);
    let mut c = connect().await;
    let start = Instant::now();
    assert_eq!(
        handshake(&mut c, Some(&ticket), &edge, None).await,
        Outcome::Refused(None, Some(4008))
    );
    let elapsed = start.elapsed();
    assert!(
        elapsed >= Duration::from_millis(400) && elapsed < Duration::from_secs(3),
        "{elapsed:?}"
    );
    let mut c = connect().await;
    assert_eq!(
        handshake(&mut c, Some(&ticket), &edge, Some(&key)).await,
        refused()
    );
    assert_eq!(log.last_reason(), "replayed");

    // The proof: by another key, over another edge's id, or another message in its place.
    let other = PopKey::generate();
    let mut c = connect().await;
    assert_eq!(
        handshake(&mut c, Some(&mint(&dev, &key)), &edge, Some(&other)).await,
        refused()
    );
    assert_eq!(log.last_reason(), "proof");
    let mut c = connect().await;
    assert_eq!(
        handshake(
            &mut c,
            Some(&mint(&dev, &key)),
            elsewhere.edge(),
            Some(&key)
        )
        .await,
        refused()
    );
    assert_eq!(log.last_reason(), "proof");
    let mut c = connect().await;
    c.hello(salsa_proto::SUPPORTED_VERSIONS, Some(&mint(&dev, &key)))
        .await
        .unwrap();
    assert!(matches!(
        c.recv().await.unwrap(),
        Event::Message(ControlMessage::Challenge(_))
    ));
    c.send(&ControlMessage::Ping { nonce: 1 }).await.unwrap();
    assert!(matches!(
        c.recv().await.unwrap(),
        Event::Message(ControlMessage::Error { code, .. }) if code == "ticket_refused"
    ));
    assert!(matches!(
        c.recv().await.unwrap(),
        Event::Closed(Some(4003), _)
    ));
    assert_eq!(log.last_reason(), "proof");

    // No code, ticket, nonce or signature in the log.
    assert!(!log.text().contains("v4.public."), "{}", log.text());

    // Login mode: after Welcome, the connection's principal is the ticket's sub. Alice may use
    // dev-ssh, so her Open reaches the hub (whose adapter can't start: internal); bob's is
    // unknown_target. A dev ticket is a claims refusal there.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let public = format!(
        "https://localhost:{}",
        listener.local_addr().unwrap().port()
    );
    let dir = tempfile::tempdir().unwrap();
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
        ..EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = AppState::with_clock(
        Arc::new(config),
        supervisor,
        crate::keys::in_process().await,
        clock.clone(),
        None,
    )
    .unwrap();
    state.prepare_store().await.unwrap();
    let (alice, bob) = state
        .db
        .run(|s| {
            let entry = salsa_control::inventory::TargetInput {
                group: None,
                client: false,
                client_of: None,
                cert_sha256: None,
                cert_ca: None,
                clipboard: None,
                clipboard_max_bytes: None,
                clipboard_formats: None,
                clipboard_max_image_bytes: None,
                files: None,
                files_via: None,
                class: None,
                audio: None,
                session_hosts: Vec::new(),
                rdp_login: Default::default(),
                name: "hello".into(),
                kind: salsa_control::inventory::TargetKind::Ssh,
                host: Some("127.0.0.1".into()),
                port: Some(9),
                url: None,
                headers: Vec::new(),
                user: "nobody".into(),
                host_key_sha256: Some("SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into()),
                host_ca: None,
                max_sessions: None,
                sudo_path: None,
                password_ref: None,
                osc52: None,
                osc8_schemes: None,
                roles: vec!["ops".into()],
                tags: Vec::new(),
            }
            .check()
            .map_err(anyhow::Error::msg)?;
            s.add_target(&entry, false, 1)?;
            s.grant("alice@example.test", "ops", 1)?;
            let mut user = |sub: &str| {
                s.upsert_user(
                    &salsa_control::users::Identity {
                        issuer: "https://127.0.0.1:9/dex".into(),
                        subject: sub.into(),
                        email: Some(format!("{sub}@example.test")),
                        email_verified: true,
                        name: None,
                    },
                    1,
                )
            };
            Ok((user("alice")?, user("bob")?))
        })
        .await
        .unwrap();
    let tickets = state.tickets.clone();
    let edge = tickets.edge().to_owned();
    serve(state, listener).await;
    let swp = format!("wss://localhost:{}/swp", public.rsplit(':').next().unwrap());
    let origin = [("Origin", public.as_str())];
    for (principal, want) in [
        (Principal::User(alice), "internal"),
        (Principal::User(bob), "unknown_target"),
    ] {
        let ticket = tickets
            .mint(&principal, &open("hello"), &jwk(&key))
            .ticket
            .to_string();
        // No cookie: the ticket is the connection's only credential.
        let mut c = Client::connect_with(&swp, true, &origin).await.unwrap();
        assert_eq!(
            handshake(&mut c, Some(&ticket), &edge, Some(&key)).await,
            Outcome::Welcome
        );
        c.send(&ControlMessage::Open(Open {
            target: "hello".into(),
            cols: Some(80),
            rows: Some(24),
            ..Open::default()
        }))
        .await
        .unwrap();
        let answer = loop {
            match c.recv().await.unwrap() {
                Event::Message(ControlMessage::Error { code, .. }) => break code,
                Event::Message(ControlMessage::Ping { .. }) => {}
                other => panic!("unexpected {other:?}"),
            }
        };
        assert_eq!(answer, want, "{principal:?}");
    }
    let dev_ticket = tickets
        .mint(&Principal::Dev, &open("hello"), &jwk(&key))
        .ticket
        .to_string();
    let mut c = Client::connect_with(&swp, true, &origin).await.unwrap();
    assert_eq!(
        handshake(&mut c, Some(&dev_ticket), &edge, Some(&key)).await,
        refused()
    );
    assert_eq!(log.last_reason(), "claims");
}

/// The browser sends its `Open` right behind its
/// `Proof`, in the same WebSocket message, before `Welcome`. The edge reads it once the proof has
/// passed and answers it after `Welcome`; behind a proof that fails, it is never read.
#[tokio::test]
async fn an_open_behind_its_proof_is_answered_after_welcome() {
    let log = Log::default();
    let writer = log.clone();
    let _logging = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::INFO)
            .with_writer(move || writer.clone())
            .finish(),
    );
    let dir = tempfile::tempdir().unwrap();
    let config = EdgeConfig {
        web_root: Some(dir.path().to_path_buf()),
        state_dir: dir.path().join("state"),
        targets: crate::config::Config::parse(HELLO, dir.path()).unwrap(),
        dev: true,
        ..EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = AppState::with_clock(
        Arc::new(config),
        supervisor,
        crate::keys::in_process().await,
        Arc::new(FakeClock(AtomicI64::new(salsa_control::store::now()))),
        None,
    )
    .unwrap();
    state.prepare_store().await.unwrap();
    let tickets = state.tickets.clone();
    let edge = tickets.edge().to_owned();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let swp = format!("wss://{}/swp", listener.local_addr().unwrap());
    serve(state, listener).await;
    let open_message = ControlMessage::Open(Open {
        target: "hello".into(),
        cols: Some(80),
        rows: Some(24),
        ..Open::default()
    });

    for (signer, proved) in [(PopKey::generate(), true), (PopKey::generate(), false)] {
        let key = PopKey::generate();
        let signer = if proved { &key } else { &signer };
        let ticket = tickets
            .mint(&Principal::Dev, &open("hello"), &jwk(&key))
            .ticket
            .to_string();
        let mut c = Client::connect(&swp, true).await.unwrap();
        c.hello(salsa_proto::SUPPORTED_VERSIONS, Some(&ticket))
            .await
            .unwrap();
        let Event::Message(ControlMessage::Challenge(challenge)) = c.recv().await.unwrap() else {
            panic!("expected Challenge");
        };
        let input = pop_input(&challenge.nonce, &ticket, &edge, "wss");
        let proof = ControlMessage::Proof(Proof {
            signature: signer.sign(input.as_bytes()),
        });
        let mut wire = Vec::new();
        salsa_proto::frame::encode_message(0, &proof.encode(), &mut wire);
        salsa_proto::frame::encode_message(0, &open_message.encode(), &mut wire);
        c.send_binary(wire).await.unwrap();
        let mut heard = Vec::new();
        loop {
            match c.recv().await.unwrap() {
                Event::Message(ControlMessage::Welcome(_)) => heard.push("Welcome".to_owned()),
                Event::Message(ControlMessage::Error { code, .. }) => {
                    heard.push(code);
                    if proved {
                        break;
                    }
                }
                Event::Message(ControlMessage::Ping { .. }) => {}
                Event::Closed(code, _) => {
                    heard.push(format!("closed {code:?}"));
                    break;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        if proved {
            // The adapter can't start here: the Open was read, after Welcome, and answered.
            assert_eq!(heard.len(), 2, "{heard:?}");
            assert_eq!(heard[0], "Welcome", "{heard:?}");
            assert!(
                heard[1] != "ticket_refused" && heard[1] != "unexpected_message",
                "{heard:?}"
            );
        } else {
            assert_eq!(heard, ["ticket_refused", "closed Some(4003)"]);
            assert_eq!(log.last_reason(), "proof");
        }
    }
}

/// A connection that asks (`?challenge=early`) gets its `Challenge` ahead of `Hello`, as its first
/// message, and no other: the `Proof` signs that nonce, with `Hello` and the `Open` in the same
/// flight. The proof proves what it did: a signature over another nonce is refused, and so is a
/// ticket that fails its checks. A connection that doesn't ask gets nothing before its `Hello`.
#[tokio::test]
async fn a_challenge_asked_early_comes_before_hello_and_is_the_one_the_proof_signs() {
    let dir = tempfile::tempdir().unwrap();
    let config = EdgeConfig {
        web_root: Some(dir.path().to_path_buf()),
        state_dir: dir.path().join("state"),
        targets: crate::config::Config::parse(HELLO, dir.path()).unwrap(),
        dev: true,
        ..EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = crate::test_state(config, supervisor).await;
    let tickets = state.tickets.clone();
    let edge = tickets.edge().to_owned();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let swp = format!("wss://{}/swp", listener.local_addr().unwrap());
    serve(state, listener).await;
    let early = format!("{swp}?challenge=early");
    let key = PopKey::generate();
    let mint = || {
        tickets
            .mint(&Principal::Dev, &open("hello"), &jwk(&key))
            .ticket
            .to_string()
    };
    let open_message = ControlMessage::Open(Open {
        target: "hello".into(),
        cols: Some(80),
        rows: Some(24),
        ..Open::default()
    });
    let nonce_of = |event| match event {
        Event::Message(ControlMessage::Challenge(challenge)) => challenge.nonce,
        other => panic!("expected the Challenge first, got {other:?}"),
    };

    // The nonce comes before a word from the client; Hello, the Proof over it and the Open go
    // without waiting for anything more, and are answered Welcome, then the Open's answer.
    let mut nonces = Vec::new();
    for signed_nonce in [true, false] {
        let ticket = mint();
        let mut c = Client::connect(&early, true).await.unwrap();
        let nonce = nonce_of(c.recv().await.unwrap());
        nonces.push(nonce);
        c.hello(salsa_proto::SUPPORTED_VERSIONS, Some(&ticket))
            .await
            .unwrap();
        // The other signs a nonce the edge didn't send this connection.
        let signs = if signed_nonce { nonce } else { [7u8; 32] };
        let input = pop_input(&signs, &ticket, &edge, "wss");
        let proof = ControlMessage::Proof(Proof {
            signature: key.sign(input.as_bytes()),
        });
        let mut wire = Vec::new();
        salsa_proto::frame::encode_message(0, &proof.encode(), &mut wire);
        salsa_proto::frame::encode_message(0, &open_message.encode(), &mut wire);
        c.send_binary(wire).await.unwrap();
        let mut heard = Vec::new();
        loop {
            match c.recv().await.unwrap() {
                Event::Message(ControlMessage::Welcome(_)) => heard.push("Welcome".to_owned()),
                Event::Message(ControlMessage::Challenge(_)) => heard.push("Challenge".to_owned()),
                Event::Message(ControlMessage::Error { code, .. }) => {
                    heard.push(code);
                    if signed_nonce {
                        break;
                    }
                }
                Event::Message(ControlMessage::Ping { .. }) => {}
                Event::Closed(code, _) => {
                    heard.push(format!("closed {code:?}"));
                    break;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        if signed_nonce {
            // No second Challenge; the adapter can't start here, so the Open's answer is an error.
            assert_eq!(heard.len(), 2, "{heard:?}");
            assert_eq!(heard[0], "Welcome", "{heard:?}");
            assert_ne!(heard[1], "ticket_refused", "{heard:?}");
        } else {
            assert_eq!(heard, ["ticket_refused", "closed Some(4003)"]);
        }
    }
    assert_ne!(
        nonces[0], nonces[1],
        "each connection has a nonce of its own"
    );
    assert_ne!(nonces[0], [0u8; 32]);

    // The ticket's checks are what they were: one that fails them is refused, proof or none.
    let mut c = Client::connect(&early, true).await.unwrap();
    nonce_of(c.recv().await.unwrap());
    c.hello(salsa_proto::SUPPORTED_VERSIONS, Some("v4.public.nothing"))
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
    // A ticket is still spent once: the same one on a second connection is a replay.
    let ticket = mint();
    let mut c = Client::connect(&early, true).await.unwrap();
    assert_eq!(
        handshake(&mut c, Some(&ticket), &edge, Some(&key)).await,
        Outcome::Welcome
    );
    let mut c = Client::connect(&early, true).await.unwrap();
    nonce_of(c.recv().await.unwrap());
    c.hello(salsa_proto::SUPPORTED_VERSIONS, Some(&ticket))
        .await
        .unwrap();
    assert!(matches!(
        c.recv().await.unwrap(),
        Event::Message(ControlMessage::Error { code, .. }) if code == "ticket_refused"
    ));

    // Not asked for, or asked for in another word: nothing before Hello, and the handshake as
    // it was.
    for url in [
        swp.clone(),
        format!("{swp}?challenge=late"),
        format!("{swp}?challenge"),
    ] {
        let mut c = Client::connect(&url, true).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(150), c.recv())
                .await
                .is_err(),
            "{url}: a message before Hello"
        );
        assert_eq!(
            handshake(&mut c, Some(&mint()), &edge, Some(&key)).await,
            Outcome::Welcome,
            "{url}"
        );
    }
    assert!(crate::swp::early_challenge(Some("a=b&challenge=early&c")));
    assert!(!crate::swp::early_challenge(Some("challenge=early2")));
    assert!(!crate::swp::early_challenge(Some("xchallenge=early")));
    assert!(!crate::swp::early_challenge(None));
}

/// A launch code issued at node 1 is redeemed for a ticket at node 2, and the
/// ticket opens a connection at node 3, its proof made for node 2's edge, the one the ticket
/// names. The same ticket at node 1 is a replay; a ticket of another instance is refused.
#[tokio::test]
async fn a_launch_a_ticket_and_its_connection_reach_three_nodes() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir
        .path()
        .join("1/state")
        .join(salsa_control::store::DB_FILE);
    let node = |i: usize| {
        let root = dir.path().join(i.to_string());
        let mut targets = crate::config::Config::parse(HELLO, &root).unwrap();
        targets.store.location = Some(salsa_control::store::Location::File(store.clone()));
        targets.node.name = Some(format!("n{i}"));
        EdgeConfig {
            web_root: Some(root.clone()),
            state_dir: root.join("state"),
            targets,
            first_frame_timeout: Duration::from_millis(500),
            dev: true,
            ..EdgeConfig::default()
        }
    };
    let mut nodes = Vec::new();
    let mut urls = Vec::new();
    for i in 1..=3 {
        let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
        let state = crate::test_state(node(i), supervisor).await;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        urls.push(format!("wss://{}/swp", listener.local_addr().unwrap()));
        nodes.push(state.clone());
        serve(state, listener).await;
    }
    let key = PopKey::generate();
    let launch = salsa_control::ticket::Launch {
        principal: Principal::Dev,
        attachment: open("hello"),
        login: None,
        unlisted: false,
    };
    let (code, _) = nodes[0].launches.issue(launch).unwrap();
    let redeemed = nodes[1]
        .launches
        .redeem(&code)
        .expect("node 2 redeems node 1's code");
    assert_eq!(nodes[2].launches.redeem(&code), None, "a code is used once");
    let answer = crate::tickets::mint(&nodes[1], &redeemed, &jwk(&key), false);
    let ticket = answer["ticket"].as_str().unwrap().to_owned();
    let edge = answer["edge"].as_str().unwrap().to_owned();
    assert_eq!(edge, nodes[1].tickets.edge());

    // With other nodes in the store a connection may be another node's to carry, which its
    // `Hello` says: a `Challenge` asked early isn't sent ahead of it, and comes after, once.
    let mut c = Client::connect(&format!("{}?challenge=early", urls[2]), true)
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(150), c.recv())
            .await
            .is_err(),
        "a message before Hello"
    );
    assert_eq!(
        handshake(&mut c, Some(&ticket), &edge, Some(&key)).await,
        Outcome::Welcome
    );
    let mut c = Client::connect(&urls[0], true).await.unwrap();
    assert_eq!(
        handshake(&mut c, Some(&ticket), &edge, Some(&key)).await,
        refused(),
        "the same ticket at another node"
    );
    // Another instance's edge (its own store) signs a ticket none of these takes.
    let elsewhere = tempfile::tempdir().unwrap();
    let other = crate::test_state(
        EdgeConfig {
            web_root: Some(elsewhere.path().to_path_buf()),
            state_dir: elsewhere.path().join("state"),
            targets: crate::config::Config::parse(HELLO, elsewhere.path()).unwrap(),
            dev: true,
            ..EdgeConfig::default()
        },
        crate::supervisor::in_process("/nonexistent".into()).await,
    )
    .await;
    let foreign = other
        .tickets
        .mint(&Principal::Dev, &open("hello"), &jwk(&key))
        .ticket
        .to_string();
    let mut c = Client::connect(&urls[1], true).await.unwrap();
    assert_eq!(
        handshake(&mut c, Some(&foreign), other.tickets.edge(), Some(&key)).await,
        refused()
    );
}
