//! Live views at the connection: view tickets, `/swp/live` and live-view slots,
//! in process: an edge on loopback, driven by salsa-dev's client, its agent
//! desktops played ([`crate::hub::testing`]). Each refusal's reason is read from the edge's log.

use std::sync::Arc;
use std::time::Duration;

use salsa_control::Principal;
use salsa_control::ticket::{Attachment, Jwk, claims_unverified};
use salsa_devkit::client::{Client, Event};
use salsa_devkit::ticket::{PopKey, pop_input};
use salsa_proto::clipboard::ClipboardMessage;
use salsa_proto::control::{ControlMessage, Egress, LeaseState, Proof, Role};
use salsa_proto::input::InputMessage;

use crate::lease::Op;
use crate::testlog::Logs;
use crate::{AppState, Edge, EdgeConfig};

/// The reason of the last `ticket refused` line in the edge's log.
fn last_reason(log: &Logs) -> String {
    let lines = log.lines("ticket refused reason=");
    let line = lines.last().expect("a ticket refused line");
    let reason = line.split("reason=").nth(1).expect("a reason");
    reason
        .split_whitespace()
        .next()
        .unwrap()
        .trim_matches('"')
        .to_owned()
}

/// An edge on loopback: its state, and its authority (`127.0.0.1:PORT`).
pub(crate) struct Running {
    pub(crate) state: AppState,
    pub(crate) authority: String,
    _dir: tempfile::TempDir,
}

impl Running {
    /// `--dev`, or login mode whose public URL is the edge's own address.
    pub(crate) async fn start(dev: bool) -> Self {
        Self::start_embed(dev, None).await
    }

    /// As [`Running::start`], with `[embed]` when given.
    pub(crate) async fn start_embed(dev: bool, embed: Option<crate::config::Embed>) -> Self {
        Self::start_with(dev, |config| config.targets.embed = embed).await
    }

    /// As [`Running::start`], its config changed by `change` first.
    pub(crate) async fn start_with(dev: bool, change: impl FnOnce(&mut EdgeConfig)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        // Login mode's public URL names a domain: localhost, at the listener's port.
        let port = listener.local_addr().unwrap().port();
        let authority = if dev {
            format!("127.0.0.1:{port}")
        } else {
            format!("localhost:{port}")
        };
        let mut config = EdgeConfig {
            web_root: Some(dir.path().to_path_buf()),
            state_dir: dir.path().join("state"),
            first_frame_timeout: Duration::from_secs(2),
            dev,
            ..EdgeConfig::default()
        };
        if !dev {
            let settings = salsa_control::oidc::Settings {
                issuer: "https://127.0.0.1:9/dex".into(),
                client_id: "salsa".into(),
                client_secret: salsa_control::oidc::ClientSecret::new(b"s".to_vec()),
                scopes: vec!["openid".into()],
                extra_roots: Vec::new(),
            };
            config.public_url = Some(format!("https://{authority}"));
            config.targets.oidc = Some(crate::config::Oidc(Arc::new(settings)));
        }
        change(&mut config);
        let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
        let state = crate::test_state(config, supervisor).await;
        let edge = Edge::with_state(state.clone(), listener, None)
            .await
            .unwrap();
        tokio::spawn(edge.serve(std::future::pending()));
        Self {
            state,
            authority,
            _dir: dir,
        }
    }

    pub(crate) fn url(&self, path: &str) -> String {
        format!("wss://{}{path}", self.authority)
    }

    /// A ticket for `attachment`, of `principal`, bound to `key`.
    pub(crate) fn mint(
        &self,
        principal: &Principal,
        attachment: Attachment,
        key: &PopKey,
    ) -> String {
        let jwk = Jwk::from_value(&key.jwk()).unwrap();
        self.state
            .tickets
            .mint(principal, &attachment, &jwk)
            .ticket
            .to_string()
    }
}

/// What a connection that sent `Hello` heard.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Welcome,
    /// `Error{code}` (if any), then the close code.
    Refused(Option<String>, Option<u16>),
}

fn refused() -> Outcome {
    Outcome::Refused(Some("ticket_refused".into()), Some(4003))
}

/// Connects to `url` with `origin` (if any), and sends `Hello` with `ticket`, proved by `key`.
pub(crate) async fn handshake(
    url: &str,
    origin: Option<&str>,
    ticket: &str,
    edge: &str,
    key: &PopKey,
) -> (Client, Outcome) {
    let headers: Vec<(&str, &str)> = origin.map(|o| ("origin", o)).into_iter().collect();
    let mut client = Client::connect_with(url, true, &headers).await.unwrap();
    client
        .hello(salsa_proto::SUPPORTED_VERSIONS, Some(ticket))
        .await
        .unwrap();
    let mut error = None;
    loop {
        match tokio::time::timeout(Duration::from_secs(5), client.recv())
            .await
            .expect("an answer")
            .unwrap()
        {
            Event::Message(ControlMessage::Challenge(c)) => {
                let input = pop_input(&c.nonce, ticket, edge, "wss");
                let signature = key.sign(input.as_bytes());
                client
                    .send(&ControlMessage::Proof(Proof { signature }))
                    .await
                    .unwrap();
            }
            Event::Message(ControlMessage::Welcome(_)) => return (client, Outcome::Welcome),
            Event::Message(ControlMessage::Error { code, .. }) => error = Some(code),
            Event::Closed(code, _) => return (client, Outcome::Refused(error, code)),
            other => panic!("unexpected {other:?}"),
        }
    }
}

/// The next control message, skipping pings (answered) and other channels' messages.
pub(crate) async fn next_control(client: &mut Client) -> ControlMessage {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), client.recv())
            .await
            .expect("a control message")
            .unwrap()
        {
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            Event::Message(m) => return m,
            Event::Closed(code, reason) => panic!("closed {code:?} {reason}"),
            _ => {}
        }
    }
}

/// The next control message that isn't a `Lease` or `Watchers`.
async fn next_answer(client: &mut Client) -> ControlMessage {
    loop {
        match next_control(client).await {
            ControlMessage::Lease { .. } | ControlMessage::Watchers(_) => {}
            m => return m,
        }
    }
}

pub(crate) async fn join(client: &mut Client, handle: &str, egress: Egress) {
    client
        .send(&ControlMessage::Join {
            session_id: handle.into(),
            egress: Some(egress),
            audio: None,
            pack: None,
            video: Some(salsa_proto::video::VideoCodecs::ALL),
        })
        .await
        .unwrap();
}

/// A live view of `handle` for `principal`: connected, welcomed and joined over `egress`, its
/// viewer id.
pub(crate) async fn live_view(
    edge: &Running,
    principal: &Principal,
    handle: &str,
    egress: Egress,
) -> (Client, String) {
    let key = PopKey::generate();
    let ticket = edge.mint(
        principal,
        Attachment::View {
            session: handle.into(),
        },
        &key,
    );
    let (mut client, outcome) = handshake(
        &edge.url("/swp/live"),
        Some("null"),
        &ticket,
        edge.state.tickets.edge(),
        &key,
    )
    .await;
    assert_eq!(outcome, Outcome::Welcome);
    join(&mut client, handle, egress).await;
    match next_answer(&mut client).await {
        ControlMessage::Joined {
            viewer_id, role, ..
        } => {
            assert_eq!(role, Role::Viewer);
            (client, viewer_id)
        }
        other => panic!("unexpected {other:?}"),
    }
}

fn error_code(m: &ControlMessage) -> Option<&str> {
    match m {
        ControlMessage::Error { code, .. } => Some(code),
        _ => None,
    }
}

#[tokio::test]
async fn view_tickets_are_key_bound_single_use_and_join_only() {
    let (log, _logging) = Logs::capture();
    let edge = Running::start(true).await;
    let (agent, _played) = edge.state.agents.insert_watched_desk("dev", "desk");
    let h = agent.handle.clone();
    let edge_id = edge.state.tickets.edge().to_owned();
    let view = || Attachment::View { session: h.clone() };

    // Exactly the common claims and sid, act view.
    let key = PopKey::generate();
    let ticket = edge.mint(&Principal::Dev, view(), &key);
    let claims = claims_unverified(&ticket);
    let mut names: Vec<&str> = claims
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["act", "aud", "cnf", "exp", "iat", "jti", "sid", "sub"]
    );
    assert_eq!(
        (claims["act"].as_str(), claims["sid"].as_str()),
        (Some("view"), Some(h.as_str()))
    );
    assert_eq!(claims["sub"], "dev");

    // Its key must sign the proof: another key's is refused, and the ticket is spent.
    let other = PopKey::generate();
    let (_, outcome) = handshake(&edge.url("/swp/live"), None, &ticket, &edge_id, &other).await;
    assert_eq!(outcome, refused());
    assert_eq!(last_reason(&log), "proof");
    let (_, outcome) = handshake(&edge.url("/swp/live"), None, &ticket, &edge_id, &key).await;
    assert_eq!(outcome, refused());
    assert_eq!(last_reason(&log), "replayed");

    // A fresh one works once: it joins; the same ticket again is replayed.
    let ticket = edge.mint(&Principal::Dev, view(), &key);
    let (mut c, outcome) = handshake(&edge.url("/swp/live"), None, &ticket, &edge_id, &key).await;
    assert_eq!(outcome, Outcome::Welcome);
    join(&mut c, &h, Egress::V).await;
    assert!(matches!(
        next_answer(&mut c).await,
        ControlMessage::Joined {
            role: Role::Viewer,
            ..
        }
    ));
    let (_, outcome) = handshake(&edge.url("/swp/live"), None, &ticket, &edge_id, &key).await;
    assert_eq!(outcome, refused());
    assert_eq!(last_reason(&log), "replayed");

    // Join only: its connection opens nothing and resumes nothing.
    let ticket = edge.mint(&Principal::Dev, view(), &key);
    let (mut c, _) = handshake(&edge.url("/swp/live"), None, &ticket, &edge_id, &key).await;
    c.send(&ControlMessage::Open(salsa_proto::control::Open {
        video: Some(salsa_proto::video::VideoCodecs::ALL),
        target: "desk".into(),
        ..Default::default()
    }))
    .await
    .unwrap();
    assert_eq!(
        error_code(&next_answer(&mut c).await),
        Some("ticket_mismatch")
    );
    c.send(&ControlMessage::Resume {
        session_id: h.clone(),
        viewer_id: "v-1".into(),
        last_seq: 0,
        egress: None,
        display_seq: None,
        audio: None,
        pack: None,
        video: Some(salsa_proto::video::VideoCodecs::ALL),
    })
    .await
    .unwrap();
    assert_eq!(
        error_code(&next_answer(&mut c).await),
        Some("ticket_mismatch")
    );

    // launch_create (`POST /api/v1/launches`) can't make one: a launch body names no view.
    use tower::ServiceExt;
    let app = crate::http::router(edge.state.clone());
    for body in [
        serde_json::json!({"view": h}),
        serde_json::json!({"join": h, "view": true}),
    ] {
        let request = axum::http::Request::post("/api/v1/launches")
            .header("host", &edge.authority)
            .body(axum::body::Body::from(body.to_string()))
            .unwrap();
        let res = app.clone().oneshot(request).await.unwrap();
        assert_eq!(res.status().as_u16(), 400, "{body}");
    }
}

#[tokio::test]
async fn swp_live_takes_any_origin_and_only_view_tickets() {
    let (log, _logging) = Logs::capture();
    for dev in [true, false] {
        let edge = Running::start(dev).await;
        let edge_id = edge.state.tickets.edge().to_owned();
        let own = format!("https://{}", edge.authority);
        let (agent_principal, person) = if dev {
            (Principal::Dev, Principal::Dev)
        } else {
            (
                Principal::Service("sp-0123456789abcdef01234567".into()),
                Principal::User("u-0123456789abcdef01234567".into()),
            )
        };
        let (agent, _played) = edge
            .state
            .agents
            .insert_watched_desk(agent_principal.id(), "desk");
        let h = agent.handle.clone();
        let key = PopKey::generate();
        let view = Attachment::View { session: h.clone() };

        // Any Origin, null, or none: the view ticket is the credential.
        for origin in [
            Some("https://evil.example"),
            Some("null"),
            Some(own.as_str()),
            Some("https://claudemcpcontent.com"),
            None,
        ] {
            let ticket = edge.mint(&agent_principal, view.clone(), &key);
            let (_, outcome) =
                handshake(&edge.url("/swp/live"), origin, &ticket, &edge_id, &key).await;
            assert_eq!(outcome, Outcome::Welcome, "dev={dev} {origin:?}");
        }

        // /swp/live refuses open, join and resume tickets; /swp refuses view ones. Spent either way.
        for attachment in [
            Attachment::Open {
                target: "desk".into(),
            },
            Attachment::Join { session: h.clone() },
            Attachment::Resume {
                session: h.clone(),
                viewer: "v-1".into(),
            },
        ] {
            let ticket = edge.mint(&person, attachment.clone(), &key);
            let (_, outcome) = handshake(
                &edge.url("/swp/live"),
                Some("null"),
                &ticket,
                &edge_id,
                &key,
            )
            .await;
            assert_eq!(outcome, refused(), "dev={dev} {attachment:?}");
            assert_eq!(last_reason(&log), "endpoint");
            assert!(!edge.state.tickets.accept(Some(&ticket)).is_ok(), "spent");
        }
        let ticket = edge.mint(&agent_principal, view.clone(), &key);
        let origin = own.as_str();
        let (_, outcome) =
            handshake(&edge.url("/swp"), Some(origin), &ticket, &edge_id, &key).await;
        assert_eq!(outcome, refused(), "dev={dev}: a view ticket at /swp");
        assert_eq!(last_reason(&log), "endpoint");
    }
}

#[tokio::test]
async fn a_live_view_joins_only_its_principals_desktop() {
    let edge = Running::start(true).await;
    let edge_id = edge.state.tickets.edge().to_owned();
    let (mine, _p1) = edge.state.agents.insert_watched_desk("dev", "desk");
    let (theirs, _p2) = edge
        .state
        .agents
        .insert_watched_desk("sp-0123456789abcdef01234567", "desk");
    let (ssh, _) = edge.state.agents.insert_fake("dev", "", "dev-ssh");
    let _person = crate::hub::Hub::register_detached(&edge.state.sessions, "s-mine", "dev");
    let key = PopKey::generate();
    let attempt = |handle: &str, join: &str, egress: Egress| {
        let ticket = edge.mint(
            &Principal::Dev,
            Attachment::View {
                session: handle.into(),
            },
            &key,
        );
        let (url, edge_id, key, join) = (
            edge.url("/swp/live"),
            edge_id.clone(),
            &key,
            join.to_owned(),
        );
        async move {
            let (mut c, outcome) = handshake(&url, None, &ticket, &edge_id, key).await;
            assert_eq!(outcome, Outcome::Welcome);
            self::join(&mut c, &join, egress).await;
            match next_answer(&mut c).await {
                ControlMessage::Joined { role, .. } => {
                    assert_eq!(role, Role::Viewer);
                    "joined".to_owned()
                }
                ControlMessage::Error { code, .. } => code,
                other => panic!("unexpected {other:?}"),
            }
        }
    };
    // Its principal's desktop, over V or stills.
    assert_eq!(
        attempt(&mine.handle, &mine.handle, Egress::V).await,
        "joined"
    );
    assert_eq!(
        attempt(&mine.handle, &mine.handle, Egress::Stills).await,
        "joined"
    );
    // Another principal's, an ssh session, a person's session, another handle than the ticket's.
    assert_eq!(
        attempt(&theirs.handle, &theirs.handle, Egress::V).await,
        "unknown_session"
    );
    assert_eq!(
        attempt(&ssh.handle, &ssh.handle, Egress::V).await,
        "unknown_session"
    );
    assert_eq!(
        attempt("s-mine", "s-mine", Egress::V).await,
        "unknown_session"
    );
    assert_eq!(
        attempt(&mine.handle, &theirs.handle, Egress::V).await,
        "unknown_session"
    );
    assert_eq!(
        attempt(&theirs.handle, &mine.handle, Egress::V).await,
        "unknown_session"
    );
    // Passthrough, which a page in desktop mode asks for, is served V; rects is
    // egress_unsupported.
    assert_eq!(
        attempt(&mine.handle, &mine.handle, Egress::Passthrough).await,
        "joined"
    );
    assert_eq!(
        attempt(&mine.handle, &mine.handle, Egress::Rects).await,
        "egress_unsupported"
    );
}

/// Waits until `client`'s newest `Lease` is `(state, role)`, answering pings.
async fn lease_now(client: &mut Client, state: LeaseState) -> Role {
    loop {
        if let ControlMessage::Lease { state: s, role, .. } = next_control(client).await
            && s == state
        {
            return role;
        }
    }
}

#[tokio::test]
async fn a_live_view_slot_is_view_only() {
    let edge = Running::start(true).await;
    let (agent, played) = edge.state.agents.insert_watched_desk("dev", "desk");
    let h = agent.handle.clone();
    let (mut live, live_id) = live_view(&edge, &Principal::Dev, &h, Egress::V).await;
    assert_eq!(lease_now(&mut live, LeaseState::Agent).await, Role::Viewer);

    // A person's watcher, which takes over and hands back: the live view stays a viewer.
    let (person, mut pc) = {
        let (conn, link) = crate::hub::testing::Conn::new();
        let a = played
            .hub
            .join("jkt".into(), link, Egress::V)
            .await
            .unwrap();
        (a, conn)
    };
    let _ = &mut pc;
    // Watchers names it `dev (live view)`.
    let names = loop {
        if let ControlMessage::Watchers(w) = next_control(&mut live).await
            && w.count == 2
        {
            break w.names;
        }
    };
    assert!(names.contains(&"dev (live view)".to_owned()), "{names:?}");
    assert!(names.contains(&"dev".to_owned()), "{names:?}");
    let long = "é".repeat(80);
    let name = crate::hub::watchers::live_view_name(&long);
    assert_eq!(name.chars().count(), 64);
    assert!(name.ends_with(" (live view)"));

    // take_over naming it is 409, precondition_failed; naming the person's slot works.
    let err = agent.lease.take_over("dev", &live_id).await.unwrap_err();
    assert_eq!(err.code.status().as_u16(), 409);
    assert_eq!(err.code.as_str(), "precondition_failed");
    assert_eq!(
        err.message,
        format!(
            "viewer {live_id} is a live view: take over from Salsa's page, or, for a view in an \
             embedder's own page, ask for its ticket with \"control\": true (embed_ticket)"
        )
    );
    agent.lease.op(Op::Pause, "dev").await;
    assert_eq!(lease_now(&mut live, LeaseState::Paused).await, Role::Viewer);
    agent
        .lease
        .take_over("dev", &person.viewer_id)
        .await
        .unwrap();
    assert_eq!(lease_now(&mut live, LeaseState::Person).await, Role::Viewer);

    // Its input and clipboard are dropped, with one not_controller a second at most.
    let key = InputMessage::KeySym {
        keysym: 0x61,
        down: true,
        code: None,
    };
    live.send_input(&key).await.unwrap();
    assert_eq!(
        error_code(&next_answer(&mut live).await),
        Some("not_controller")
    );
    live.send_input(&key).await.unwrap();
    live.send_clipboard(&ClipboardMessage::Text {
        text: "secret".into(),
    })
    .await
    .unwrap();
    // Nothing more within the second; then the clipboard's own.
    let quiet = tokio::time::timeout(Duration::from_millis(500), next_answer(&mut live)).await;
    assert!(
        quiet.is_err(),
        "a second not_controller within the second: {quiet:?}"
    );
    tokio::time::sleep(Duration::from_millis(600)).await;
    live.send_clipboard(&ClipboardMessage::Text {
        text: "secret".into(),
    })
    .await
    .unwrap();
    assert_eq!(
        error_code(&next_answer(&mut live).await),
        Some("not_controller")
    );
    agent.lease.op(Op::HandBack, "dev").await;
    assert_eq!(lease_now(&mut live, LeaseState::Agent).await, Role::Viewer);
    // None of it reached the adapter.
    let mut played = played;
    let sent = played.inputs();
    assert!(sent.is_empty(), "{sent:?}");

    // Removed when its connection ends: it no longer watches, and isn't listed.
    drop(live);
    let mut gone = false;
    for _ in 0..50 {
        if played.hub.watching(&live_id).await.is_none() {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(gone, "the live view's slot went");
    crate::hub::testing::settle(&played.hub).await;
    assert!(
        agent.lease.take_over("dev", &live_id).await.is_err(),
        "no slot to resume or take over"
    );
}

/// require_observer at the connection: a terminal attachment's channel 2 takes its page's
/// `Visibility`, which is the proof that a person watches an agent's tty job. The watcher's slot
/// attaches visible; `hidden` ends the proof and `visible` brings it back; whatever else a
/// terminal's page sends there is ignored, and the connection stays; the connection's end ends
/// the proof.
#[tokio::test]
async fn a_terminal_watcher_s_page_says_whether_it_is_visible() {
    use salsa_proto::feedback::{FeedbackMessage, Visibility};
    const JOB: &str = "j-0123456789abcdef01234567";
    let edge = Running::start_with(true, |config| {
        config.targets.targets = vec![crate::lease::tests::target("dev-ssh")];
    })
    .await;
    let (agent, _) = edge.state.agents.insert_fake("dev", "", "dev-ssh");
    agent.note_tty_job(JOB, "bash -i", salsa_ipc::TtySize { cols: 80, rows: 24 });
    let kept = Arc::new(std::sync::Mutex::new(Vec::new()));
    let keep = kept.clone();
    crate::hub::testing::PLAYED_WATCH.with(|p| {
        *p.borrow_mut() = Some(Box::new(move |_: &salsa_ipc::ToAdapter| {
            let (session, adapter, events) = crate::session::Session::played(None);
            events
                .try_send(crate::session::Event::Message(
                    salsa_ipc::FromAdapter::Opened,
                ))
                .unwrap();
            keep.lock().unwrap().push((adapter, events));
            session
        }))
    });
    let lease = agent.lease.clone();
    let observed = |want: bool| {
        let lease = lease.clone();
        async move {
            let start = std::time::Instant::now();
            while lease.observed().await != want {
                assert!(
                    start.elapsed() < Duration::from_secs(5),
                    "never observed == {want}"
                );
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    };
    assert!(!lease.observed().await);

    let id = format!("{}/{JOB}", agent.handle);
    let key = PopKey::generate();
    let ticket = edge.mint(
        &Principal::Dev,
        Attachment::Join {
            session: id.clone(),
        },
        &key,
    );
    let origin = format!("https://{}", edge.authority);
    let (mut client, outcome) = handshake(
        &edge.url("/swp"),
        Some(&origin),
        &ticket,
        edge.state.tickets.edge(),
        &key,
    )
    .await;
    assert_eq!(outcome, Outcome::Welcome);
    join(&mut client, &id, Egress::V).await;
    // Its `Joined` names the watch session's recording, where the lines its terminal skips are
    // read: the watch session's id, which the `HANDLE/JOB` it was joined by isn't.
    let recording = match next_answer(&mut client).await {
        ControlMessage::Joined {
            channel: 3,
            session_id,
            recording: Some(recording),
            ..
        } if session_id == id => recording,
        other => panic!("unexpected {other:?}"),
    };
    let watch = agent.watch_slot(JOB).lock().await.clone().unwrap();
    assert_eq!(watch.recording(), Some(recording.as_str()));
    assert!(salsa_rec::valid_id(&recording), "{recording}");
    observed(true).await;
    let mut say = async |message: FeedbackMessage| client.send_feedback(&message).await.unwrap();
    say(FeedbackMessage::Visibility {
        state: Visibility::Hidden,
    })
    .await;
    observed(false).await;
    // A desktop's feedback means nothing on a terminal: ignored, and the connection stays.
    say(FeedbackMessage::Lost).await;
    say(FeedbackMessage::Presented { frame: 1 }).await;
    say(FeedbackMessage::Visibility {
        state: Visibility::Visible,
    })
    .await;
    observed(true).await;
    client.close().await.unwrap();
    observed(false).await;
    drop(kept);
}
