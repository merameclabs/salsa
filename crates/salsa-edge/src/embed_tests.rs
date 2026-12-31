//! The embed origin rule at the connection: an upgrade from an origin
//! `[embed] origins` lists is admitted whatever its `Sec-Fetch-Site` says, and its `Hello` takes
//! only an embed ticket; an embed ticket is refused from any other origin, Salsa's own and none
//! included. In process, over WSS, in `--dev` and login mode; each refusal's reason is read from
//! the edge's log. WebTransport's is the black-box check's
//! (`checks/52-embeddable-viewer-the-client-library/origins.sh`).

use std::time::Duration;

use salsa_control::Principal;
use salsa_control::ticket::{Attachment, Jwk};
use salsa_devkit::client::{Client, Event};
use salsa_devkit::ticket::{PopKey, pop_input};
use salsa_proto::control::{ControlMessage, Proof};

use crate::config::Embed;
use crate::live_tests::Running;
use crate::testlog::Logs;

const LISTED: &str = "http://localhost:8453";

/// What a connection that sent `Hello` heard; `None` when the upgrade was refused.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Welcome,
    Refused(Option<String>, Option<u16>),
}

fn refused() -> Option<Outcome> {
    Some(Outcome::Refused(Some("ticket_refused".into()), Some(4003)))
}

/// Connects to `url` with `headers`, and sends `Hello` with `ticket`, proved by `key`.
async fn hello(
    url: &str,
    headers: &[(&str, &str)],
    ticket: &str,
    edge: &str,
    key: &PopKey,
) -> Option<Outcome> {
    let mut client = Client::connect_with(url, true, headers).await.ok()?;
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
            Event::Message(ControlMessage::Welcome(_)) => return Some(Outcome::Welcome),
            Event::Message(ControlMessage::Error { code, .. }) => error = Some(code),
            Event::Closed(code, _) => return Some(Outcome::Refused(error, code)),
            other => panic!("unexpected {other:?}"),
        }
    }
}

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

fn listing() -> Option<Embed> {
    Some(Embed {
        origins: vec![LISTED.into(), "https://portal.example".into()],
        principals: vec!["dev".into(), "portal".into()],
    })
}

/// The embedder's principal in each mode: `dev`, or a service principal.
fn embedder(dev: bool) -> Principal {
    if dev {
        Principal::Dev
    } else {
        Principal::Service("sp-0123456789abcdef01234567".into())
    }
}

/// A person in each mode: `dev`, or a user.
fn person(dev: bool) -> Principal {
    if dev {
        Principal::Dev
    } else {
        Principal::User("u-0123456789abcdef01234567".into())
    }
}

fn embed_ticket(edge: &Running, p: &Principal, attachment: &Attachment, key: &PopKey) -> String {
    embed_ticket_with(edge, p, attachment, key, false)
}

fn embed_ticket_with(
    edge: &Running,
    p: &Principal,
    attachment: &Attachment,
    key: &PopKey,
    control: bool,
) -> String {
    let jwk = Jwk::from_value(&key.jwk()).unwrap();
    edge.state
        .tickets
        .mint_embed(p, attachment, &jwk, "a@b.example", control)
        .unwrap()
        .ticket
        .to_string()
}

fn open() -> Attachment {
    Attachment::Open {
        target: "dev-ssh".into(),
    }
}

#[tokio::test]
async fn a_listed_origin_takes_only_embed_tickets() {
    let (log, _logging) = Logs::capture();
    for dev in [true, false] {
        let edge = Running::start_embed(dev, listing()).await;
        let id = edge.state.tickets.edge().to_owned();
        let url = edge.url("/swp");
        let key = PopKey::generate();
        // An embed ticket from a listed origin, whatever Sec-Fetch-Site says: the page is on
        // another site, and a browser says so.
        for site in [
            None,
            Some("cross-site"),
            Some("same-site"),
            Some("same-origin"),
        ] {
            let mut headers = vec![("origin", LISTED)];
            if let Some(site) = site {
                headers.push(("sec-fetch-site", site));
            }
            let ticket = embed_ticket(&edge, &embedder(dev), &open(), &key);
            let outcome = hello(&url, &headers, &ticket, &id, &key).await;
            assert_eq!(outcome, Some(Outcome::Welcome), "dev={dev} {site:?}");
        }
        let resume = Attachment::Resume {
            session: "s-000000000000000000000001".into(),
            viewer: "v-1".into(),
        };
        let ticket = embed_ticket(&edge, &embedder(dev), &resume, &key);
        let outcome = hello(
            &url,
            &[("origin", "https://portal.example")],
            &ticket,
            &id,
            &key,
        )
        .await;
        assert_eq!(outcome, Some(Outcome::Welcome), "dev={dev}: a resume");
        // Nothing else from a listed origin: an open, a join or a resume that a cookie could
        // have launched. Each is spent. (In login mode a service principal has no such ticket:
        // its claims are refused before any origin is looked at.)
        for p in [person(dev)] {
            for attachment in [
                open(),
                Attachment::Join {
                    session: "s-000000000000000000000001".into(),
                },
                resume.clone(),
            ] {
                let ticket = edge.mint(&p, attachment.clone(), &key);
                let outcome = hello(
                    &url,
                    &[("origin", LISTED), ("sec-fetch-site", "cross-site")],
                    &ticket,
                    &id,
                    &key,
                )
                .await;
                assert_eq!(outcome, refused(), "dev={dev} {p:?} {attachment:?}");
                assert_eq!(last_reason(&log), "embed_origin");
                assert!(edge.state.tickets.accept(Some(&ticket)).is_err(), "spent");
            }
        }
        // An origin [embed] doesn't list is refused at the upgrade, as before; a listed origin's
        // look-alikes are other origins.
        for origin in [
            "http://localhost:8454",
            "https://localhost:8453",
            "http://LOCALHOST:8453",
            "http://localhost:8453/",
        ] {
            let ticket = embed_ticket(&edge, &embedder(dev), &open(), &key);
            let outcome = hello(&url, &[("origin", origin)], &ticket, &id, &key).await;
            assert_eq!(outcome, None, "dev={dev} {origin}");
        }
        // The HTTP routes keep their rule: a listed origin's cross-site launch (`launch_create`)
        // is refused.
        let status = reqwest_status(&edge.state, &edge.authority, LISTED).await;
        assert_eq!(status, 403, "dev={dev}: launch_create from a listed origin");
    }
}

/// `POST /api/v1/launches` (`launch_create`) from `origin`, cross-site, through the edge's router: its status.
async fn reqwest_status(state: &crate::AppState, authority: &str, origin: &str) -> u16 {
    use tower::ServiceExt;
    let request = axum::http::Request::builder()
        .method("POST")
        .uri("/api/v1/launches")
        .header("host", authority)
        .header("origin", origin)
        .header("sec-fetch-site", "cross-site")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(r#"{"target":"dev-ssh"}"#))
        .unwrap();
    let response = crate::http::router(state.clone())
        .oneshot(request)
        .await
        .unwrap();
    response.status().as_u16()
}

#[tokio::test]
async fn an_embed_ticket_is_refused_from_any_other_origin() {
    let (log, _logging) = Logs::capture();
    for dev in [true, false] {
        for embed in [listing(), None] {
            let edge = Running::start_embed(dev, embed.clone()).await;
            let id = edge.state.tickets.edge().to_owned();
            let url = edge.url("/swp");
            let key = PopKey::generate();
            let own = format!("https://{}", edge.authority);
            // Salsa's own origin, and (in --dev, which admits it) none: the upgrade is admitted,
            // and the embed ticket refused at Hello, spent.
            let mut origins = vec![Some(own.as_str())];
            if dev {
                origins.push(None);
            }
            for origin in origins {
                let headers: Vec<(&str, &str)> =
                    origin.map(|o| ("origin", o)).into_iter().collect();
                let ticket = embed_ticket(&edge, &embedder(dev), &open(), &key);
                let outcome = hello(&url, &headers, &ticket, &id, &key).await;
                assert_eq!(
                    outcome,
                    refused(),
                    "dev={dev} embed={} {origin:?}",
                    embed.is_some()
                );
                assert_eq!(last_reason(&log), "embed_origin");
                assert!(edge.state.tickets.accept(Some(&ticket)).is_err(), "spent");
                // A person's ticket from there is as before.
                let ticket = edge.mint(&person(dev), open(), &key);
                let outcome = hello(&url, &headers, &ticket, &id, &key).await;
                assert_eq!(
                    outcome,
                    Some(Outcome::Welcome),
                    "dev={dev} {origin:?}: a person's"
                );
            }
            // Login mode refuses an upgrade without Origin, as before.
            if !dev {
                let ticket = embed_ticket(&edge, &embedder(dev), &open(), &key);
                assert_eq!(hello(&url, &[], &ticket, &id, &key).await, None);
            }
            // Any other origin is refused at the upgrade; without [embed], the listed one too.
            for origin in ["https://evil.example", "null"] {
                let ticket = embed_ticket(&edge, &embedder(dev), &open(), &key);
                assert_eq!(
                    hello(&url, &[("origin", origin)], &ticket, &id, &key).await,
                    None,
                    "{origin}"
                );
            }
            if embed.is_none() {
                let ticket = embed_ticket(&edge, &embedder(dev), &open(), &key);
                assert_eq!(
                    hello(&url, &[("origin", LISTED)], &ticket, &id, &key).await,
                    None
                );
            }
            // /swp/live takes no embed ticket either (its rule is the endpoint's).
            let ticket = embed_ticket(&edge, &embedder(dev), &open(), &key);
            let outcome = hello(
                &edge.url("/swp/live"),
                &[("origin", LISTED)],
                &ticket,
                &id,
                &key,
            )
            .await;
            assert_eq!(outcome, refused(), "dev={dev}: /swp/live");
            assert_eq!(last_reason(&log), "endpoint");
        }
    }
}

/// The iframe page's connection: `/swp/embed`, from Salsa's own
/// origin, takes an embed ticket and nothing else; another origin than Salsa's or a listed one is
/// refused at the upgrade, and without `[embed]` the route refuses every upgrade.
#[tokio::test]
async fn the_frames_connection_takes_only_embed_tickets_from_salsas_own_origin() {
    let (log, _logging) = Logs::capture();
    for dev in [true, false] {
        let edge = Running::start_embed(dev, listing()).await;
        let id = edge.state.tickets.edge().to_owned();
        let url = edge.url("/swp/embed");
        let key = PopKey::generate();
        let own = format!("https://{}", edge.authority);
        // The frame is on Salsa's origin: its connection says so, and takes the embed ticket its
        // host handed it. A listed origin's page may come here too, as to /swp.
        for origin in [own.as_str(), LISTED] {
            let ticket = embed_ticket(&edge, &embedder(dev), &open(), &key);
            let outcome = hello(&url, &[("origin", origin)], &ticket, &id, &key).await;
            assert_eq!(outcome, Some(Outcome::Welcome), "dev={dev} {origin}");
            // A person's ticket isn't the frame's: refused, and spent.
            let ticket = edge.mint(&person(dev), open(), &key);
            let outcome = hello(&url, &[("origin", origin)], &ticket, &id, &key).await;
            assert_eq!(outcome, refused(), "dev={dev} {origin}: a person's");
            assert_eq!(last_reason(&log), "embed_origin");
            assert!(edge.state.tickets.accept(Some(&ticket)).is_err(), "spent");
        }
        // Any other origin is refused at the upgrade.
        for origin in ["https://evil.example", "null", "http://localhost:8454"] {
            let ticket = embed_ticket(&edge, &embedder(dev), &open(), &key);
            assert_eq!(
                hello(&url, &[("origin", origin)], &ticket, &id, &key).await,
                None,
                "dev={dev} {origin}"
            );
        }
        // Without [embed], nothing is framed: the route refuses Salsa's own origin too.
        let bare = Running::start_embed(dev, None).await;
        let own = format!("https://{}", bare.authority);
        let ticket = embed_ticket(&bare, &embedder(dev), &open(), &key);
        let edge_id = bare.state.tickets.edge().to_owned();
        assert_eq!(
            hello(
                &bare.url("/swp/embed"),
                &[("origin", &own)],
                &ticket,
                &edge_id,
                &key
            )
            .await,
            None,
            "dev={dev}: without [embed]"
        );
    }
}

/// The iframe page connects straight to its session's node, at that node's own URL
/// (`[node] url`), on another host than the page's: its `/swp/embed` takes the frame's embed ticket
/// from Salsa's public origin, and a person's ticket isn't the frame's there either. The node's
/// `/swp` takes no embed ticket from Salsa's origin, which is why the frame names `/swp/embed`
/// (`frameTicket`, web/app/src/frame/protocol.ts). Login mode: `--dev` takes any origin at a
/// node's own URL (`checks/sandbox/cluster_direct.py`).
#[tokio::test]
async fn the_frames_connection_at_a_node_s_own_url_takes_its_embed_ticket_from_salsas_origin() {
    let (log, _logging) = Logs::capture();
    let edge = Running::start_with(false, |config| {
        config.targets.embed = listing();
        // The node's own URL: its address, which the public URL (`localhost`) isn't.
        let public = config.public_url.clone().unwrap();
        config.targets.node.url = Some(public.replace("localhost", "127.0.0.1"));
    })
    .await;
    let id = edge.state.tickets.edge().to_owned();
    let public = format!("https://{}", edge.authority);
    let own = edge.url("").replace("localhost", "127.0.0.1");
    let key = PopKey::generate();
    let origin = [("origin", public.as_str())];
    let ticket = embed_ticket(&edge, &embedder(false), &open(), &key);
    let outcome = hello(&format!("{own}/swp/embed"), &origin, &ticket, &id, &key).await;
    assert_eq!(outcome, Some(Outcome::Welcome), "the frame's embed ticket");
    let ticket = edge.mint(&person(false), open(), &key);
    let outcome = hello(&format!("{own}/swp/embed"), &origin, &ticket, &id, &key).await;
    assert_eq!(outcome, refused(), "a person's ticket");
    assert_eq!(last_reason(&log), "embed_origin");
    let ticket = embed_ticket(&edge, &embedder(false), &open(), &key);
    let outcome = hello(&format!("{own}/swp"), &origin, &ticket, &id, &key).await;
    assert_eq!(
        outcome,
        refused(),
        "the frame's embed ticket at the node's /swp"
    );
    // Another origin is refused at the upgrade there, as at the public URL.
    let ticket = embed_ticket(&edge, &embedder(false), &open(), &key);
    let evil = [("origin", "https://evil.example")];
    let outcome = hello(&format!("{own}/swp/embed"), &evil, &ticket, &id, &key).await;
    assert_eq!(outcome, None, "another origin");
}

/// The answer to a `Join` of `handle` on a connection welcomed with `ticket`: `joined ROLE`, or
/// the error's code.
async fn view_join(
    edge: &Running,
    url: &str,
    origin: &str,
    ticket: &str,
    key: &PopKey,
    handle: &str,
) -> (salsa_devkit::client::Client, String) {
    use crate::live_tests::{Outcome as Live, handshake, join, next_control};
    let (mut client, outcome) =
        handshake(url, Some(origin), ticket, edge.state.tickets.edge(), key).await;
    assert_eq!(outcome, Live::Welcome);
    join(&mut client, handle, salsa_proto::control::Egress::V).await;
    loop {
        match next_control(&mut client).await {
            ControlMessage::Joined { role, .. } => return (client, format!("joined {role:?}")),
            ControlMessage::Error { code, .. } => return (client, code),
            _ => {}
        }
    }
}

/// An embed view: from a listed origin, a view ticket for a desktop the
/// embedder's agent drives (a run it started) joins it as a live view's slot: a viewer, told its
/// lease, whose input never reaches the desktop. It is refused at `/swp/live` and from any other
/// origin, and a desktop another principal's agent drives is unknown to it.
#[tokio::test]
async fn an_embed_view_watches_a_desktop_its_agent_drives() {
    use salsa_proto::control::LeaseState;
    let (log, _logging) = Logs::capture();
    for dev in [true, false] {
        let edge = Running::start_embed(dev, listing()).await;
        let id = edge.state.tickets.edge().to_owned();
        let key = PopKey::generate();
        let p = embedder(dev);
        let spec = crate::runs::Spec {
            task: "Type salsa".into(),
            target: "desk".into(),
            desktop: true,
            about: String::new(),
            also: Vec::new(),
            provider: "claude".into(),
            kind: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            budget: 1000,
            skill: None,
            guide: None,
        };
        let run = edge.state.runs.keep_for_test(p.id(), spec);
        let (desk, mut played) = edge
            .state
            .agents
            .insert_watched_desk(run.principal.id(), "desk");
        let view = Attachment::View {
            session: desk.handle.clone(),
        };

        // From a listed origin: a viewer, and its first Lease says the agent acts.
        let ticket = embed_ticket(&edge, &p, &view, &key);
        let (mut client, joined) = view_join(
            &edge,
            &edge.url("/swp"),
            LISTED,
            &ticket,
            &key,
            &desk.handle,
        )
        .await;
        assert_eq!(joined, "joined Viewer", "dev={dev}");
        loop {
            if let ControlMessage::Lease { state, role, .. } =
                crate::live_tests::next_control(&mut client).await
            {
                assert_eq!(
                    (state, role),
                    (LeaseState::Agent, salsa_proto::control::Role::Viewer)
                );
                break;
            }
        }
        // Its input is dropped: nothing reaches the desktop.
        client
            .send_input(&salsa_proto::input::InputMessage::KeySym {
                keysym: 0x61,
                down: true,
                code: None,
            })
            .await
            .unwrap();
        loop {
            if let ControlMessage::Error { code, .. } =
                crate::live_tests::next_control(&mut client).await
            {
                assert_eq!(code, "not_controller");
                break;
            }
        }
        assert!(
            played.inputs().is_empty(),
            "dev={dev}: no input reached the desktop"
        );

        // The iframe page's connection takes it too.
        let ticket = embed_ticket(&edge, &p, &view, &key);
        let own = format!("https://{}", edge.authority);
        let (_frame, joined) = view_join(
            &edge,
            &edge.url("/swp/embed"),
            &own,
            &ticket,
            &key,
            &desk.handle,
        )
        .await;
        assert_eq!(joined, "joined Viewer", "dev={dev}: /swp/embed");

        // A desktop another principal's agent drives: unknown, though the ticket names it.
        let (theirs, _p) = edge
            .state
            .agents
            .insert_watched_desk("sp-0123456789abcdef01234599", "desk");
        let ticket = embed_ticket(
            &edge,
            &p,
            &Attachment::View {
                session: theirs.handle.clone(),
            },
            &key,
        );
        let (_c, answer) = view_join(
            &edge,
            &edge.url("/swp"),
            LISTED,
            &ticket,
            &key,
            &theirs.handle,
        )
        .await;
        assert_eq!(answer, "unknown_session", "dev={dev}");

        // At /swp/live, or from Salsa's own origin at /swp: refused, and spent.
        let ticket = embed_ticket(&edge, &p, &view, &key);
        let outcome = hello(
            &edge.url("/swp/live"),
            &[("origin", LISTED)],
            &ticket,
            &id,
            &key,
        )
        .await;
        assert_eq!(outcome, refused(), "dev={dev}: /swp/live");
        assert_eq!(last_reason(&log), "endpoint");
        let ticket = embed_ticket(&edge, &p, &view, &key);
        let outcome = hello(&edge.url("/swp"), &[("origin", &own)], &ticket, &id, &key).await;
        assert_eq!(outcome, refused(), "dev={dev}: Salsa's own origin");
        assert_eq!(last_reason(&log), "embed_origin");
        // And a live view's ticket (not an embed's) from the listed origin.
        let ticket = edge.mint(&p, view.clone(), &key);
        let outcome = hello(&edge.url("/swp"), &[("origin", LISTED)], &ticket, &id, &key).await;
        assert_eq!(outcome, refused(), "dev={dev}: a live view's ticket");
        assert_eq!(last_reason(&log), "endpoint");
    }
}

/// The answer to a `Resume` of `handle`'s slot `viewer` on a connection welcomed with `ticket`
/// at `/swp` from the listed origin: `joined ROLE VIEWER`, `resumed ROLE`, or the error's code.
async fn view_resume(
    edge: &Running,
    ticket: &str,
    key: &PopKey,
    handle: &str,
    viewer: &str,
) -> (salsa_devkit::client::Client, String) {
    use crate::live_tests::{Outcome as Live, handshake, next_control};
    let (mut client, outcome) = handshake(
        &edge.url("/swp"),
        Some(LISTED),
        ticket,
        edge.state.tickets.edge(),
        key,
    )
    .await;
    assert_eq!(outcome, Live::Welcome);
    client
        .send(&ControlMessage::Resume {
            session_id: handle.into(),
            viewer_id: viewer.into(),
            last_seq: 0,
            egress: Some(salsa_proto::control::Egress::V),
            display_seq: None,
            audio: None,
            pack: None,
            video: Some(salsa_proto::video::VideoCodecs::ALL),
        })
        .await
        .unwrap();
    loop {
        match next_control(&mut client).await {
            ControlMessage::Joined {
                role, viewer_id, ..
            } => return (client, format!("joined {role:?} {viewer_id}")),
            ControlMessage::Resumed { role, .. } => return (client, format!("resumed {role:?}")),
            ControlMessage::Error { code, .. } => return (client, code),
            _ => {}
        }
    }
}

/// An embed view's connection drops: its slot went
/// with it, as a live view's does, and its `Resume` joins the desktop again as a new live view,
/// answered by `Joined` with the new slot's id: a viewer, told the lease, whose input never
/// reaches the desktop. Again after a second drop. A `Resume` of a desktop the embedder may not
/// watch is `unknown_session`, and so is one whose ticket names another session.
#[tokio::test]
async fn an_embed_view_resumes_after_its_connection_drops() {
    use crate::live_tests::next_control;
    use salsa_proto::control::{LeaseState, Role};
    for dev in [true, false] {
        let edge = Running::start_embed(dev, listing()).await;
        let key = PopKey::generate();
        let p = embedder(dev);
        let spec = crate::runs::Spec {
            task: "Type salsa".into(),
            target: "desk".into(),
            desktop: true,
            about: String::new(),
            also: Vec::new(),
            provider: "claude".into(),
            kind: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            budget: 1000,
            skill: None,
            guide: None,
        };
        let run = edge.state.runs.keep_for_test(p.id(), spec);
        let (desk, mut played) = edge
            .state
            .agents
            .insert_watched_desk(run.principal.id(), "desk");
        let view = Attachment::View {
            session: desk.handle.clone(),
        };
        let ticket = embed_ticket(&edge, &p, &view, &key);
        let (client, joined) = view_join(
            &edge,
            &edge.url("/swp"),
            LISTED,
            &ticket,
            &key,
            &desk.handle,
        )
        .await;
        assert_eq!(joined, "joined Viewer", "dev={dev}");
        let mut viewer = String::new();
        let mut client = Some(client);
        for round in 0..2 {
            // The connection drops with no close, and the frame resumes with a ticket of its own.
            client.take().unwrap().drop_connection();
            // The first names a slot the edge never made: a view's resume names none it keeps.
            let named = if viewer.is_empty() {
                "v-gone".to_owned()
            } else {
                viewer.clone()
            };
            let resume = Attachment::Resume {
                session: desk.handle.clone(),
                viewer: named.clone(),
            };
            let ticket = embed_ticket(&edge, &p, &resume, &key);
            let (mut again, answer) = view_resume(&edge, &ticket, &key, &desk.handle, &named).await;
            let rest = answer
                .strip_prefix("joined Viewer v-")
                .unwrap_or_else(|| panic!("dev={dev} round {round}: {answer}"));
            let id = format!("v-{rest}");
            assert_ne!(id, viewer, "dev={dev} round {round}: a new slot");
            viewer = id;
            // A live view's: told the lease, and its input dropped.
            loop {
                if let ControlMessage::Lease { state, role, .. } = next_control(&mut again).await {
                    assert_eq!((state, role), (LeaseState::Agent, Role::Viewer));
                    break;
                }
            }
            again
                .send_input(&salsa_proto::input::InputMessage::KeySym {
                    keysym: 0x61,
                    down: true,
                    code: None,
                })
                .await
                .unwrap();
            loop {
                if let ControlMessage::Error { code, .. } = next_control(&mut again).await {
                    assert_eq!(code, "not_controller", "dev={dev} round {round}");
                    break;
                }
            }
            client = Some(again);
        }
        assert!(
            played.inputs().is_empty(),
            "dev={dev}: no input reached the desktop"
        );

        // A desktop another principal's agent drives: unknown, though the ticket names it.
        let (theirs, _p) = edge
            .state
            .agents
            .insert_watched_desk("sp-0123456789abcdef01234599", "desk");
        let resume = Attachment::Resume {
            session: theirs.handle.clone(),
            viewer: "v-1".into(),
        };
        let ticket = embed_ticket(&edge, &p, &resume, &key);
        let (_c, answer) = view_resume(&edge, &ticket, &key, &theirs.handle, "v-1").await;
        assert_eq!(answer, "unknown_session", "dev={dev}: theirs");
        // A ticket for one session, a Resume of another: the ticket's mismatch.
        let ticket = embed_ticket(&edge, &p, &resume, &key);
        let (_c, answer) = view_resume(&edge, &ticket, &key, &desk.handle, "v-1").await;
        assert_eq!(answer, "ticket_mismatch", "dev={dev}: another session");
    }
}

/// An embed view with control is a watcher's slot: it watches, its input dropped, until the
/// session is taken over for it; then its input reaches the desktop, the audit log names the
/// embedder's user, and a drop of its connection keeps the lease for its resume. It is no proof
/// that a person watches. A resume whose ticket gives no control is a live view's, and a view with
/// control of a desktop the principal itself drives is unknown.
#[tokio::test]
async fn an_embed_view_with_control_takes_the_session_over() {
    use crate::live_tests::{Outcome as Live, handshake, join, next_control};
    use salsa_proto::control::{LeaseState, Role};
    for dev in [true, false] {
        let edge = Running::start_embed(dev, listing()).await;
        let key = PopKey::generate();
        let p = embedder(dev);
        let spec = crate::runs::Spec {
            task: "Type salsa".into(),
            target: "desk".into(),
            desktop: true,
            about: String::new(),
            also: Vec::new(),
            provider: "claude".into(),
            kind: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            budget: 1000,
            skill: None,
            guide: None,
        };
        let run = edge.state.runs.keep_for_test(p.id(), spec);
        let (desk, mut played) = edge
            .state
            .agents
            .insert_watched_desk(run.principal.id(), "desk");
        let view = Attachment::View {
            session: desk.handle.clone(),
        };
        let lease = async |client: &mut salsa_devkit::client::Client| loop {
            if let ControlMessage::Lease { state, role, .. } = next_control(client).await {
                return (state, role);
            }
        };
        let key_a = salsa_proto::input::InputMessage::KeySym {
            keysym: 0x61,
            down: true,
            code: None,
        };
        let ticket = embed_ticket_with(&edge, &p, &view, &key, true);
        let edge_id = edge.state.tickets.edge();
        let (mut client, outcome) =
            handshake(&edge.url("/swp"), Some(LISTED), &ticket, edge_id, &key).await;
        assert_eq!(outcome, Live::Welcome, "dev={dev}");
        let v = salsa_proto::control::Egress::V;
        join(&mut client, &desk.handle, v).await;
        let viewer = loop {
            if let ControlMessage::Joined {
                role, viewer_id, ..
            } = next_control(&mut client).await
            {
                assert_eq!(role, Role::Viewer, "dev={dev}");
                break viewer_id;
            }
        };
        assert_eq!(lease(&mut client).await, (LeaseState::Agent, Role::Viewer));
        client.send_input(&key_a).await.unwrap();
        loop {
            if let ControlMessage::Error { code, .. } = next_control(&mut client).await {
                assert_eq!(code, "not_controller", "dev={dev}");
                break;
            }
        }
        assert!(played.inputs().is_empty(), "dev={dev}: it only watches yet");
        let hub = desk.desk().unwrap().hub().clone();
        assert!(!hub.observed().await, "dev={dev}: no proof of a person");

        // Taken over for it, its keys are the desktop's.
        desk.lease.take_over(p.id(), &viewer).await.unwrap();
        assert_eq!(
            lease(&mut client).await,
            (LeaseState::Person, Role::Controller),
            "dev={dev}"
        );
        client.send_input(&key_a).await.unwrap();
        while played.inputs().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let entries = crate::lease::tests::entries(&edge.state, "session.lease").await;
        let (actor, _, detail) = entries.last().unwrap();
        assert_eq!(*actor, p.id(), "dev={dev}");
        assert_eq!(detail["user"], "a@b.example", "dev={dev}");

        // Its connection drops: the lease waits for its resume, which has it back.
        client.drop_connection();
        let resume = Attachment::Resume {
            session: desk.handle.clone(),
            viewer: viewer.clone(),
        };
        let ticket = embed_ticket_with(&edge, &p, &resume, &key, true);
        let (_client, answer) = view_resume(&edge, &ticket, &key, &desk.handle, &viewer).await;
        assert_eq!(answer, "resumed Controller", "dev={dev}");
        // Without control in its ticket, a resume is a view's: another slot, which only watches.
        let ticket = embed_ticket(&edge, &p, &resume, &key);
        let (_other, answer) = view_resume(&edge, &ticket, &key, &desk.handle, &viewer).await;
        assert!(
            answer.starts_with("joined Viewer v-"),
            "dev={dev}: {answer}"
        );
        let seen = answer.rsplit(' ').next().unwrap();
        let refused = desk.lease.take_over(p.id(), seen).await.unwrap_err();
        assert!(refused.message.contains("live view"), "{}", refused.message);

        // The principal's own desktop is its agent's: control of it is nobody's.
        let (own, _p) = edge.state.agents.insert_watched_desk(p.id(), "desk");
        let view = Attachment::View {
            session: own.handle.clone(),
        };
        let ticket = embed_ticket_with(&edge, &p, &view, &key, true);
        let (_c, answer) =
            view_join(&edge, &edge.url("/swp"), LISTED, &ticket, &key, &own.handle).await;
        assert_eq!(answer, "unknown_session", "dev={dev}");
    }
}

/// A kill of the embedder ends its embed sessions, and none opens after
/// it: its embed tickets minted before the kill are refused at the handshake (`killed`), and a
/// connection welcomed before the kill attaches nothing after it, refused the same way.
#[tokio::test]
async fn a_killed_embedders_tickets_attach_nothing() {
    let (log, _logging) = Logs::capture();
    for dev in [true, false] {
        let edge = Running::start_embed(dev, listing()).await;
        let id = edge.state.tickets.edge().to_owned();
        let key = PopKey::generate();
        let p = embedder(dev);
        let early = embed_ticket(&edge, &p, &open(), &key);
        let (mut welcomed, outcome) =
            crate::live_tests::handshake(&edge.url("/swp"), Some(LISTED), &early, &id, &key).await;
        assert_eq!(outcome, crate::live_tests::Outcome::Welcome, "dev={dev}");
        let late = embed_ticket(&edge, &p, &open(), &key);

        crate::kills::kill_as(&edge.state, p.id(), "dev", "")
            .await
            .unwrap();
        let outcome = hello(&edge.url("/swp"), &[("origin", LISTED)], &late, &id, &key).await;
        assert_eq!(
            outcome,
            refused(),
            "dev={dev}: a ticket minted before the kill"
        );
        assert_eq!(last_reason(&log), "killed");

        welcomed
            .send(&ControlMessage::Open(salsa_proto::control::Open {
                video: Some(salsa_proto::video::VideoCodecs::ALL),
                target: "dev-ssh".into(),
                cols: Some(80),
                rows: Some(24),
                ..Default::default()
            }))
            .await
            .unwrap();
        let mut error = None;
        let closed = loop {
            match tokio::time::timeout(Duration::from_secs(5), welcomed.recv())
                .await
                .expect("an answer")
                .unwrap()
            {
                Event::Message(ControlMessage::Error { code, .. }) => error = Some(code),
                Event::Closed(code, _) => break code,
                _ => {}
            }
        };
        assert_eq!(
            (error.as_deref(), closed),
            (Some("ticket_refused"), Some(4003)),
            "dev={dev}: a connection welcomed before the kill"
        );
        assert_eq!(last_reason(&log), "killed");
    }
}
