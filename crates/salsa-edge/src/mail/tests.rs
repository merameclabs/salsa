use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use salsa_control::users::Identity;
use serde_json::json;
use tokio::io::{AsyncBufReadExt, BufReader};

use super::*;
use crate::notify::{self, Kind, note};
use crate::oauth::cimd::{Dialing, refused_for_tests};

/// An egress that dials the mail server at `at`, and counts its dials.
struct ToMail {
    at: SocketAddr,
    dials: Mutex<usize>,
}

impl Egress for ToMail {
    fn dial<'a>(&'a self, _host: &'a str, _port: u16) -> Dialing<'a> {
        Box::pin(async { Err(refused_for_tests("not here")) })
    }

    fn mail(&self) -> Dialing<'_> {
        *self.dials.lock().unwrap() += 1;
        let at = self.at;
        Box::pin(async move {
            tokio::net::TcpStream::connect(at)
                .await
                .map_err(|e| refused_for_tests(&e.to_string()))
        })
    }
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// What a fake mail server was told: each command (`tls:` before one said over TLS), and each
/// message's data, its lines as they came.
#[derive(Debug, Default)]
struct Heard {
    commands: Vec<String>,
    data: Vec<String>,
}

/// How the fake server behaves.
#[derive(Clone)]
struct Server {
    /// It offers STARTTLS, and takes it with this.
    starttls: Option<tokio_rustls::TlsAcceptor>,
    /// Its answer to RCPT TO.
    rcpt: u16,
}

/// A mail server on loopback, one connection at a time, until the test ends: what it heard.
async fn mail_server(server: Server) -> (SocketAddr, Arc<Mutex<Heard>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let heard = Arc::new(Mutex::new(Heard::default()));
    let kept = heard.clone();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            converse(Box::new(tcp), server.clone(), kept.clone()).await;
        }
    });
    (at, heard)
}

async fn converse(stream: Box<dyn Io>, server: Server, heard: Arc<Mutex<Heard>>) {
    let mut io = BufReader::new(stream);
    let mut tls = false;
    let _ = io.get_mut().write_all(b"220 fake.test ESMTP\r\n").await;
    loop {
        let mut line = String::new();
        if io.read_line(&mut line).await.unwrap_or(0) == 0 {
            return;
        }
        let line = line.trim_end().to_owned();
        heard
            .lock()
            .unwrap()
            .commands
            .push(format!("{}{line}", if tls { "tls:" } else { "" }));
        let verb = line.split(' ').next().unwrap_or("").to_ascii_uppercase();
        let answer = match verb.as_str() {
            "EHLO" => {
                let offer = if server.starttls.is_some() && !tls {
                    "250-STARTTLS\r\n"
                } else {
                    ""
                };
                format!("250-fake.test\r\n250-AUTH PLAIN\r\n{offer}250 8BITMIME\r\n")
            }
            "STARTTLS" => {
                let _ = io.get_mut().write_all(b"220 go ahead\r\n").await;
                let acceptor = server.starttls.clone().unwrap();
                let Ok(stream) = acceptor.accept(io.into_inner()).await else {
                    return;
                };
                io = BufReader::new(Box::new(stream));
                tls = true;
                continue;
            }
            "AUTH" => "235 ok\r\n".into(),
            "MAIL" => "250 ok\r\n".into(),
            "RCPT" => format!("{} said\r\n", server.rcpt),
            "DATA" => {
                let _ = io.get_mut().write_all(b"354 go ahead\r\n").await;
                loop {
                    let mut data = String::new();
                    if io.read_line(&mut data).await.unwrap_or(0) == 0 {
                        return;
                    }
                    if data == ".\r\n" {
                        break;
                    }
                    heard.lock().unwrap().data.push(data);
                }
                "250 queued\r\n".into()
            }
            "QUIT" => {
                let _ = io.get_mut().write_all(b"221 bye\r\n").await;
                return;
            }
            _ => "500 what\r\n".into(),
        };
        let _ = io.get_mut().write_all(answer.as_bytes()).await;
    }
}

/// A certificate for `localhost`, and an acceptor with it.
fn localhost_tls() -> (CertificateDer<'static>, tokio_rustls::TlsAcceptor) {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let der = cert.cert.der().clone();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(cert.signing_key.serialize_der().into());
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![der.clone()], key)
    .unwrap();
    (der, tokio_rustls::TlsAcceptor::from(Arc::new(config)))
}

fn smtp(security: SmtpSecurity, user: bool) -> Smtp {
    Smtp {
        host: "localhost".into(),
        port: 587,
        security,
        user: user.then(|| "salsa@example.test".into()),
        password: user.then(|| {
            Arc::new(salsa_control::oidc::ClientSecret::new(
                b"PASSWORD-1".to_vec(),
            ))
        }),
        from: "salsa@example.test".into(),
    }
}

/// The message's text, from its data's base64 lines.
fn text_in(data: &[String]) -> String {
    let at = data
        .iter()
        .position(|l| l == "\r\n")
        .expect("a blank line ends the head");
    let body: String = data[at + 1..].iter().map(|l| l.trim_end()).collect();
    String::from_utf8(STANDARD.decode(body).unwrap()).unwrap()
}

/// The mail of the server's disk goes to its admins whatever they chose: it doesn't say they
/// chose it.
#[test]
fn a_mail_of_the_server_s_disk_says_why_an_admin_gets_it() {
    let note = |kind| Note {
        kind,
        title: "The disk is nearly full".into(),
        body: "2 GB left.".into(),
        url: "/app/admin/operations".into(),
        tag: "disk:n1".into(),
    };
    let chosen = text_of(&note("run"), "https://salsa.example");
    assert!(chosen.ends_with(
        "-- \nSalsa mails you this because you chose it in Preferences, and no browser of yours \
         has notifications on.\n"
    ));
    let server = text_of(&note("server"), "https://salsa.example");
    assert!(!server.contains("you chose it"), "{server}");
    assert!(
        server.ends_with("-- \nSalsa mails you this because you are an admin of this server.\n")
    );
}

#[test]
fn a_mail_is_plain_text_with_the_note_and_its_link() {
    let note = Note {
        kind: "confirm",
        title: "A confirmation waits for you".into(),
        body: "Déployer, on prod: confirm or deny the agent's action.".into(),
        url: "/app/confirmations/ap-1".into(),
        tag: "ru-1".into(),
    };
    let text = text_of(&note, "https://salsa.example/");
    assert!(text.starts_with("Déployer, on prod: confirm or deny the agent's action.\n\n"));
    assert!(text.contains("Open it in Salsa: https://salsa.example/app/confirmations/ap-1\n"));
    let m = message(
        "salsa@example.test",
        "alice@example.test",
        &note.title,
        &text,
        1_796_115_903,
        "<m1@salsa.example>",
    );
    let m = String::from_utf8(m).unwrap();
    let (head, body) = m.split_once("\r\n\r\n").unwrap();
    assert_eq!(
        head,
        "From: Salsa <salsa@example.test>\r\nTo: <alice@example.test>\r\n\
         Subject: A confirmation waits for you\r\nDate: Tue, 01 Dec 2026 09:05:03 +0000\r\n\
         Message-ID: <m1@salsa.example>\r\nMIME-Version: 1.0\r\n\
         Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\
         Auto-Submitted: auto-generated"
    );
    assert!(body.ends_with("\r\n"));
    assert!(
        body.split("\r\n")
            .all(|l| l.len() <= 76 && !l.starts_with('.'))
    );
    let decoded = String::from_utf8(STANDARD.decode(body.replace("\r\n", "")).unwrap()).unwrap();
    assert_eq!(decoded, text.replace('\n', "\r\n"));
    // A subject that isn't plain ASCII is encoded, and never a second header.
    let m = message(
        "a@b.test",
        "c@d.test",
        "Évite\r\nBcc: x@y.test",
        "x",
        0,
        "<i@d>",
    );
    let m = String::from_utf8(m).unwrap();
    assert!(m.contains("Date: Thu, 01 Jan 1970 00:00:00 +0000\r\n"));
    assert!(!m.contains("\r\nBcc:"), "{m}");
    assert!(m.contains("Subject: =?utf-8?B?"));
    assert_eq!(date(951_782_400), "Tue, 29 Feb 2000 00:00:00 +0000");
    assert_eq!(date(-1), "Wed, 31 Dec 1969 23:59:59 +0000");
    // A server's refusal that says the recipient is logged without it.
    assert_eq!(
        without_address(
            "the mail server answered RCPT TO with 550 5.1.1 <alice@example.test>: no such user",
            "Alice@Example.test"
        ),
        "the mail server answered RCPT TO with 550 5.1.1 <<the person's address>>: no such user"
    );
    assert_eq!(hello_name("https://salsa.example:8443"), "salsa.example");
    assert_eq!(hello_name("https://127.0.0.1:8443"), "[127.0.0.1]");
    assert_eq!(hello_name("https://[::1]:8443"), "[IPv6:::1]");
}

/// `starttls`: STARTTLS first, then everything over TLS, the sign-in too: the password never
/// crosses in the clear.
#[tokio::test]
async fn a_mail_goes_over_starttls_and_signs_in_inside_it() {
    let (cert, acceptor) = localhost_tls();
    let (at, heard) = mail_server(Server {
        starttls: Some(acceptor),
        rcpt: 250,
    })
    .await;
    let egress = ToMail {
        at,
        dials: Mutex::default(),
    };
    let m = message(
        "salsa@example.test",
        "bob@example.test",
        "Hi",
        "Hello.\n",
        0,
        "<i@d>",
    );
    deliver(
        &egress,
        &smtp(SmtpSecurity::Starttls, true),
        &[cert],
        "salsa.example",
        "bob@example.test",
        &m,
    )
    .await
    .unwrap();
    let heard = heard.lock().unwrap();
    let plain = STANDARD.encode(b"\0salsa@example.test\0PASSWORD-1");
    assert_eq!(
        heard.commands,
        [
            "EHLO salsa.example".to_owned(),
            "STARTTLS".into(),
            "tls:EHLO salsa.example".into(),
            format!("tls:AUTH PLAIN {plain}"),
            "tls:MAIL FROM:<salsa@example.test>".into(),
            "tls:RCPT TO:<bob@example.test>".into(),
            "tls:DATA".into(),
            "tls:QUIT".into(),
        ]
    );
    assert_eq!(text_in(&heard.data), "Hello.\r\n");
}

/// A server that doesn't offer STARTTLS is refused before anything is said to it; one whose
/// certificate isn't trusted, before the sign-in.
#[tokio::test]
async fn a_mail_server_without_tls_hears_no_password() {
    let m = message(
        "salsa@example.test",
        "bob@example.test",
        "Hi",
        "Hello.\n",
        0,
        "<i@d>",
    );
    let (at, heard) = mail_server(Server {
        starttls: None,
        rcpt: 250,
    })
    .await;
    let egress = ToMail {
        at,
        dials: Mutex::default(),
    };
    let e = deliver(
        &egress,
        &smtp(SmtpSecurity::Starttls, true),
        &[],
        "s.test",
        "bob@example.test",
        &m,
    )
    .await
    .unwrap_err();
    assert!(e.contains("doesn't offer STARTTLS"), "{e}");
    assert_eq!(heard.lock().unwrap().commands, ["EHLO s.test"]);

    let (_, acceptor) = localhost_tls();
    let (at, heard) = mail_server(Server {
        starttls: Some(acceptor),
        rcpt: 250,
    })
    .await;
    let egress = ToMail {
        at,
        dials: Mutex::default(),
    };
    let e = deliver(
        &egress,
        &smtp(SmtpSecurity::Starttls, true),
        &[],
        "s.test",
        "bob@example.test",
        &m,
    )
    .await
    .unwrap_err();
    assert!(e.contains("TLS with localhost:587"), "{e}");
    assert_eq!(heard.lock().unwrap().commands, ["EHLO s.test", "STARTTLS"]);
}

/// `none`: plain SMTP with no sign-in; a recipient the server refuses is an error that says so.
#[tokio::test]
async fn a_plain_relay_takes_a_mail_and_a_refusal_is_said() {
    let m = message(
        "salsa@example.test",
        "bob@example.test",
        "Hi",
        "Hello.\n",
        0,
        "<i@d>",
    );
    let (at, heard) = mail_server(Server {
        starttls: None,
        rcpt: 250,
    })
    .await;
    let egress = ToMail {
        at,
        dials: Mutex::default(),
    };
    deliver(
        &egress,
        &smtp(SmtpSecurity::None, false),
        &[],
        "s.test",
        "bob@example.test",
        &m,
    )
    .await
    .unwrap();
    assert_eq!(
        heard.lock().unwrap().commands,
        [
            "EHLO s.test",
            "MAIL FROM:<salsa@example.test>",
            "RCPT TO:<bob@example.test>",
            "DATA",
            "QUIT"
        ]
    );
    let (at, _) = mail_server(Server {
        starttls: None,
        rcpt: 550,
    })
    .await;
    let egress = ToMail {
        at,
        dials: Mutex::default(),
    };
    let e = deliver(
        &egress,
        &smtp(SmtpSecurity::None, false),
        &[],
        "s.test",
        "bob@example.test",
        &m,
    )
    .await
    .unwrap_err();
    assert!(e.contains("RCPT TO with 550"), "{e}");
}

/// The notifier: a person with no browser subscribed is mailed at their verified email; one with
/// a browser, or whose email isn't verified, isn't; with no `[smtp]`, no one is.
#[tokio::test]
async fn a_person_with_no_browser_subscribed_is_mailed_and_one_with_a_browser_isn_t() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = crate::lease::tests::dev_state(dir.path()).await;
    let (at, heard) = mail_server(Server {
        starttls: None,
        rcpt: 250,
    })
    .await;
    let egress = Arc::new(ToMail {
        at,
        dials: Mutex::default(),
    });
    state.runs = Arc::new(crate::runs::Runs::new(
        Some(egress.clone()),
        crate::runs::Spawner::InProcess,
    ));
    let mut config = (*state.config).clone();
    config.targets.smtp = Some(smtp(SmtpSecurity::None, false));
    state.config = Arc::new(config);
    let person = |sub: &str, email: &str, verified: bool| {
        let identity = Identity {
            issuer: "https://idp.test".into(),
            subject: sub.into(),
            email: Some(email.into()),
            email_verified: verified,
            name: None,
        };
        let db = state.db.clone();
        async move { db.run(move |s| s.upsert_user(&identity, 1)).await.unwrap() }
    };
    let alice = person("a", "alice@example.test", true).await;
    let bob = person("b", "bob@example.test", true).await;
    let eve = person("e", "eve@example.test", false).await;
    let held = json!({"kind": "confirmation", "detail": {"approval": "ap-1"}});
    let n = note(Kind::Confirm, "ru-1", "Deploy the change", "prod", &held);

    // Alice has no browser: mailed, at her email, with the link.
    notify::send(&state, &alice, Kind::Confirm, &n, &held).await;
    {
        let heard = heard.lock().unwrap();
        assert!(
            heard
                .commands
                .contains(&"RCPT TO:<alice@example.test>".to_owned())
        );
        let text = text_in(&heard.data);
        assert!(text.contains("Deploy the change, on prod: confirm or deny the agent's action."));
        assert!(text.contains(&format!(
            "Open it in Salsa: {}/app/confirmations/ap-1",
            state.public_url()
        )));
    }
    assert_eq!(*egress.dials.lock().unwrap(), 1);

    // Bob has a browser subscribed: the push is his, and no mail.
    let endpoint = "https://push.example/wpush/bob".to_owned();
    let sub = salsa_control::push::Subscription {
        id: salsa_control::push::id_of(&endpoint),
        principal: bob.clone(),
        endpoint,
        p256dh: vec![4; 65],
        auth: vec![7; 16],
        user_agent: "a test".into(),
        created_at: 1,
    };
    state
        .db
        .run(move |s| s.put_push_subscription(&sub))
        .await
        .unwrap();
    notify::send(&state, &bob, Kind::Confirm, &n, &held).await;
    // Eve's email isn't verified; the dev person has none.
    notify::send(&state, &eve, Kind::Confirm, &n, &held).await;
    notify::send(&state, "dev", Kind::Confirm, &n, &held).await;
    assert_eq!(*egress.dials.lock().unwrap(), 1);

    // With no [smtp], Alice isn't mailed either.
    let mut config = (*state.config).clone();
    config.targets.smtp = None;
    state.config = Arc::new(config);
    notify::send(&state, &alice, Kind::Confirm, &n, &held).await;
    assert_eq!(*egress.dials.lock().unwrap(), 1);
}

/// The server's own news, its disk near its end: every admin and sysadmin is mailed, one with a
/// browser subscribed too, and nobody else; and the program of the principal whose `[[webhook]]`
/// has `server` gets `server.disk`, and no other's.
#[tokio::test]
async fn the_disk_s_news_is_mailed_to_every_admin_and_told_to_their_program() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = crate::lease::tests::dev_state(dir.path()).await;
    let (at, heard) = mail_server(Server {
        starttls: None,
        rcpt: 250,
    })
    .await;
    let egress = Arc::new(ToMail {
        at,
        dials: Mutex::default(),
    });
    state.runs = Arc::new(crate::runs::Runs::new(
        Some(egress.clone()),
        crate::runs::Spawner::InProcess,
    ));
    let (watcher, portal) = state
        .db
        .run(|s| {
            for (sub, role) in [("alice", "admin"), ("bob", "ops"), ("carol", "staff")] {
                let email = format!("{sub}@example.test");
                s.upsert_user(
                    &Identity {
                        issuer: "https://idp.test".into(),
                        subject: sub.into(),
                        email: Some(email.clone()),
                        email_verified: true,
                        name: None,
                    },
                    1,
                )?;
                s.grant(&email, role, 1)?;
            }
            let mut principal = |name: &str| {
                let jwk = salsa_control::oauth::client::ClientKey::from_pkcs8(
                    &salsa_control::oauth::client::ClientKey::generate_pkcs8(),
                )
                .unwrap()
                .jwk()
                .clone();
                anyhow::Ok(s.add_principal(name, &jwk, &["staff".to_owned()], 1)?)
            };
            Ok((principal("watcher")?, principal("portal")?))
        })
        .await
        .unwrap();
    let hook = |principal: &str, server: bool| salsa_config::config::Webhook {
        principal: principal.into(),
        url: "https://a.example/".parse().unwrap(),
        key: Arc::new(vec![7; 32].into()),
        ca_file: None,
        server,
    };
    let mut config = (*state.config).clone();
    config.dev = false;
    config.targets.smtp = Some(smtp(SmtpSecurity::None, false));
    config.targets.admin_roles = vec!["admin".into()];
    config.targets.sysadmin_roles = vec!["ops".into()];
    config.targets.webhooks = vec![hook("watcher", true), hook("portal", false)];
    state.config = Arc::new(config);

    let disk = json!({"free_bytes": 60_000_000_000_u64, "total_bytes": 500_000_000_000_u64,
        "low": true, "full_in_hours": 9});
    let (title, body) = (
        "Salsa's disk is full in about 9 hours at today's pace",
        "Make room.",
    );
    notify::server(&state, title.into(), body.into(), disk).await;
    {
        let heard = heard.lock().unwrap();
        let mut to: Vec<&String> = heard
            .commands
            .iter()
            .filter(|c| c.starts_with("RCPT TO"))
            .collect();
        // Mailed in the order of their ids, which are random.
        to.sort();
        assert_eq!(
            to,
            ["RCPT TO:<alice@example.test>", "RCPT TO:<bob@example.test>"]
        );
        // The second mail, after its own head.
        let second = heard.data.iter().rposition(|l| l.starts_with("Subject:"));
        let text = text_in(&heard.data[second.expect("a subject")..]);
        assert!(text.contains("Make room."), "{text}");
        assert!(text.contains("/app/admin/operations"), "{text}");
    }
    let told = |owner: String| {
        let events = state.events.clone();
        async move {
            let page = events.after(&owner, None, std::time::Duration::ZERO).await;
            page.unwrap().events
        }
    };
    let told_watcher = told(watcher).await;
    assert_eq!(told_watcher.len(), 1, "{told_watcher:?}");
    assert_eq!(told_watcher[0]["type"], "server.disk");
    assert_eq!(told_watcher[0]["full_in_hours"], 9);
    assert_eq!(told_watcher[0]["node"], state.db.node());
    assert_eq!(told_watcher[0].get("low"), None);
    assert_eq!(told(portal).await, Vec::<serde_json::Value>::new());
}

/// An admin sets the mail server in the app, its
/// password into the vault and never answered; Send a test mail says what came of it (no mail
/// server, a TLS failure, the server's refusal, sent) where it was pressed; and a person with no
/// browser subscribed is then mailed through it, with no restart. The config's `[smtp]` wins.
#[tokio::test]
async fn the_app_s_mail_server_is_set_tested_and_mails_with_no_restart() {
    use crate::admin_api::tests::{browser, dev_admin_state, send, tagged};
    use crate::app_api::tests::{header, with};
    let (mut state, dir, _agent) = dev_admin_state().await;
    let (at, heard) = mail_server(Server {
        starttls: Some(localhost_tls().1),
        rcpt: 250,
    })
    .await;
    let egress = Arc::new(ToMail {
        at,
        dials: Mutex::default(),
    });
    state.runs = Arc::new(crate::runs::Runs::new(
        Some(egress.clone()),
        crate::runs::Spawner::InProcess,
    ));
    let person = |sub: &str, email: &str| {
        let identity = Identity {
            issuer: "https://idp.test".into(),
            subject: sub.into(),
            email: Some(email.into()),
            email_verified: true,
            name: None,
        };
        let db = state.db.clone();
        async move { db.run(move |s| s.upsert_user(&identity, 1)).await.unwrap() }
    };
    let carol = salsa_control::Principal::User(person("c", "carol@example.test").await);
    let alice = person("a", "alice@example.test").await;
    let app = crate::http::router(state.clone());
    let b = browser();
    let uri = "/api/v1/admin/mail";

    // Nothing is set: none is in use, and a test mail says so.
    let a = send(&app, "GET", uri, &b, None).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    assert_eq!(
        a.json,
        json!({"in_use": "none", "config": null, "app": null, "etag": null})
    );
    let tested = test(&state, &carol).await;
    assert!(!tested.sent && tested.to.is_none());
    assert!(
        tested.message.starts_with("No mail server is set up"),
        "{}",
        tested.message
    );

    // A host DNS can't carry (300 characters, then a page that scrolled sideways) is
    // refused where it is typed, and nothing is set.
    for host in ["a".repeat(300), format!("{}.example.test", "x".repeat(64))] {
        let body = json!({"host": host, "port": null, "security": "none", "user": null,
                          "from": "x@example.test"});
        let a = send(
            &app,
            "PUT",
            uri,
            &with(&b, &[header("if-none-match", "*")]),
            Some(&body),
        )
        .await;
        assert_eq!(a.status.as_u16(), 400, "{a:?}");
        assert_eq!(a.json["errors"][0]["name"], "/host", "{a:?}");
        let detail = a.json["errors"][0]["detail"].as_str().unwrap();
        assert!(detail.contains("at most 253 characters"), "{detail}");
    }
    let a = send(&app, "GET", uri, &b, None).await;
    assert_eq!(a.json["app"], json!(null), "{a:?}");

    // Set over STARTTLS with a user: the password goes to the vault alone.
    let password = "PASSWORD-in-the-app";
    let body = json!({"host": "LocalHost", "port": at.port(), "security": "starttls",
                      "user": "salsa", "password": password, "from": "salsa@example.test"});
    let a = send(
        &app,
        "PUT",
        uri,
        &with(&b, &[header("if-none-match", "*")]),
        Some(&body),
    )
    .await;
    let made = tagged(&a, 201);
    assert!(!a.json.to_string().contains(password), "{a:?}");
    assert_eq!(a.json["in_use"], "app");
    assert_eq!(a.json["app"]["settings"]["host"], "localhost");
    assert_eq!(a.json["app"]["password"]["set"], true);
    let file = dir.path().join("state/keys/vault/mail/password.key");
    assert_eq!(std::fs::read(&file).unwrap(), password.as_bytes());
    // Its certificate is no web PKI's: the test says TLS failed, and no password crossed.
    let tested = test(&state, &carol).await;
    assert!(!tested.sent, "{}", tested.message);
    assert_eq!(tested.to.as_deref(), Some("carol@example.test"));
    assert!(
        tested
            .message
            .starts_with(&format!("Not sent: TLS with localhost:{}: ", at.port())),
        "{}",
        tested.message
    );
    assert!(
        !heard
            .lock()
            .unwrap()
            .commands
            .iter()
            .any(|c| c.starts_with("AUTH") || c.starts_with("tls:")),
        "{heard:?}"
    );

    // Plain SMTP with no user: the password is forgotten, and the test mail is sent.
    let body = json!({"host": "127.0.0.1", "port": at.port(), "security": "none",
                      "from": "salsa@example.test"});
    let a = send(
        &app,
        "PUT",
        uri,
        &with(&b, &[header("if-match", &made)]),
        Some(&body),
    )
    .await;
    let plain = tagged(&a, 200);
    assert_eq!(
        a.json["app"]["password"],
        json!({"set": false, "updated_at": null})
    );
    assert!(!file.exists());
    let tested = test(&state, &carol).await;
    assert!(tested.sent, "{}", tested.message);
    assert_eq!(
        tested.message,
        format!(
            "Sent to carol@example.test through 127.0.0.1:{}: the mail server took it.",
            at.port()
        )
    );
    {
        let heard = heard.lock().unwrap();
        assert!(
            heard
                .commands
                .contains(&"RCPT TO:<carol@example.test>".to_owned())
        );
        let text = text_in(&heard.data);
        assert!(
            text.starts_with("This is a test mail from Salsa at "),
            "{text}"
        );
        // Its lines are words, not a source file's indentation.
        assert!(
            text.contains(".\r\n\r\nMail through 127.0.0.1:") && !text.contains("  "),
            "{text:?}"
        );
    }

    // Alice, with no browser subscribed, is mailed through it now: no restart.
    let held = json!({"kind": "confirmation", "detail": {"approval": "ap-1"}});
    let n = note(Kind::Confirm, "ru-1", "Deploy the change", "prod", &held);
    let dials = *egress.dials.lock().unwrap();
    notify::send(&state, &alice, Kind::Confirm, &n, &held).await;
    assert_eq!(*egress.dials.lock().unwrap(), dials + 1);
    assert!(
        heard
            .lock()
            .unwrap()
            .commands
            .contains(&"RCPT TO:<alice@example.test>".to_owned())
    );

    // The server's refusal is said where the test was pressed.
    let (refusing, _) = mail_server(Server {
        starttls: None,
        rcpt: 550,
    })
    .await;
    let mut refused = state.clone();
    refused.runs = Arc::new(crate::runs::Runs::new(
        Some(Arc::new(ToMail {
            at: refusing,
            dials: Mutex::default(),
        })),
        crate::runs::Spawner::InProcess,
    ));
    let tested = test(&refused, &carol).await;
    assert!(!tested.sent);
    assert!(
        tested
            .message
            .contains("the mail server answered RCPT TO with 550 said"),
        "{}",
        tested.message
    );

    // --dev's person has no email to send it to.
    let tested = test(&state, &salsa_control::Principal::Dev).await;
    assert!(!tested.sent && tested.message.contains("no verified email"));
    assert!(!tested.message.contains("  "), "{}", tested.message);

    // The config's [smtp] wins when both are there, and says so.
    let mut config = (*state.config).clone();
    config.targets.smtp = Some(smtp(SmtpSecurity::None, false));
    let mut both = state.clone();
    both.config = Arc::new(config);
    let a = send(&crate::http::router(both.clone()), "GET", uri, &b, None).await;
    assert_eq!(a.json["in_use"], "config");
    assert_eq!(a.json["config"]["host"], "localhost");
    assert_eq!(a.json["app"]["settings"]["host"], "127.0.0.1");
    assert_eq!(server(&both).await.unwrap().unwrap().host, "localhost");

    // Removed by its tag, with its password; every write audited, never with a password.
    let a = send(
        &app,
        "DELETE",
        uri,
        &with(&b, &[header("if-match", &plain)]),
        None,
    )
    .await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    assert!(server(&state).await.unwrap().is_none());
    let entries = state.db.run(|s| s.audit_entries(0)).await.unwrap();
    let mail: Vec<_> = entries.iter().filter(|e| e.subject == "mail").collect();
    assert_eq!(
        mail.iter().map(|e| e.action.as_str()).collect::<Vec<_>>(),
        ["mail.set", "mail.set", "mail.removed"]
    );
    assert_eq!(mail[0].detail["password"], true);
    assert!(!format!("{entries:?}").contains(password));
}
