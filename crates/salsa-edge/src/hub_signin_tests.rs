//! A tls target's sign-in: the hub holds its
//! `Opened` until `salsa frame`'s pictures tell. The hubs are real; their adapter and display
//! processes are played ([`super::testing`]).

use std::time::Duration;

use salsa_ipc::FromAdapter;
use salsa_ipc::frame::{FromFrame, ToFrame};
use salsa_proto::control::Egress;
use salsa_proto::display::DisplayMessage as D;

use super::passthrough_tests::{acks, batch, dev_state, frame, start};
use super::primary_tests::{ch16, encoded, take};
use super::signin::{MOST, REFUSED, SETTLE};
use super::testing::{Conn, PlayedHub, settle, tls_desktop};
use super::*;

async fn send(played: &PlayedHub, event: Event) {
    played.events.send(event).await.expect("the hub runs");
    settle(&played.hub).await;
}

async fn display(played: &PlayedHub, messages: &[D]) {
    send(
        played,
        Event::Message(FromAdapter::Display(batch(messages))),
    )
    .await;
}

/// `salsa frame` composed the frames up to `n`.
async fn done(played: &PlayedHub, n: u64) {
    let done = FromFrame::Done {
        frame: n,
        width: 64,
        height: 64,
        changed: vec![1],
        refining: 0,
        blank: false,
    };
    send(played, Event::Frame(done)).await;
}

/// The display batches the hub relayed to `salsa frame` so far.
fn relayed(frame: &mut mpsc::UnboundedReceiver<ToFrame>) -> usize {
    std::iter::from_fn(|| frame.try_recv().ok())
        .filter(|m| matches!(m, ToFrame::Display(_)))
        .count()
}

/// The audit's actions so far.
async fn audited(state: &crate::AppState) -> Vec<String> {
    state.audit.written().await;
    let entries = state.db.run(|s| s.audit_entries(0)).await.unwrap();
    entries.into_iter().map(|e| e.action).collect()
}

/// xrdp's refusal: `Opened` and the picture of its log window reach `salsa frame` alone, which
/// acks them; its `XrdpLog` ends the open `auth_failed`. The opener never heard `Opened`, nothing
/// of the display stream reached it, the adapter is stopped, and the audit records no session.
#[tokio::test(start_paused = true)]
async fn xrdps_log_window_fails_a_held_open_auth_failed() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (mut played, controller, mut frame_rx) =
        tls_desktop(state.audit.clone(), Egress::Passthrough, link, false);
    send(&played, Event::Message(FromAdapter::Opened)).await;
    display(&played, &start()).await;
    // xrdp's screen while it logs on (the first picture), then its log window.
    done(&played, 1).await;
    display(&played, &frame(2)).await;
    done(&played, 2).await;
    // Its first part counts as drawn: the refusal comes within SETTLE.
    send(&played, Event::Frame(FromFrame::Drawn)).await;
    assert_eq!(relayed(&mut frame_rx), 2, "salsa frame sees the stream");
    assert_eq!(acks(&mut played).0, [1, 2], "acked by salsa frame alone");
    assert!(take(&mut conn).is_empty(), "the opener hears nothing yet");
    assert!(played.hub.watching(&controller).await.is_none(), "not open");
    send(&played, Event::Frame(FromFrame::XrdpLog)).await;
    let events = take(&mut conn);
    assert!(
        matches!(
            events.as_slice(),
            [ConnEvent::OpenFailed(code, None)] if code == "auth_failed"
        ),
        "{events:?}"
    );
    let (_, other) = acks(&mut played);
    assert!(other.contains(&ToAdapter::Shutdown), "{other:?}");
    assert!(!audited(&state).await.contains(&"session.opened".to_owned()));
    // Long past the hold: nothing opens.
    tokio::time::sleep(MOST * 2).await;
    assert!(take(&mut conn).is_empty());
}

/// A host that logs on: its desktop drawn (`Drawn`), and `SETTLE` with no refusal, open the
/// session. The opener hears `Opened`, then the stream kept since, in order; the audit
/// records it; later batches go to it at once.
#[tokio::test(start_paused = true)]
async fn the_held_open_goes_on_after_a_drawn_picture_shows_no_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (played, _controller, _frame_rx) =
        tls_desktop(state.audit.clone(), Egress::Passthrough, link, false);
    send(&played, Event::Message(FromAdapter::Opened)).await;
    display(&played, &start()).await;
    // The first picture, xrdp's screen while it logs on, for long: still held.
    done(&played, 1).await;
    tokio::time::sleep(MOST / 2).await;
    settle(&played.hub).await;
    assert!(take(&mut conn).is_empty());
    // The desktop, drawn over it.
    display(&played, &frame(2)).await;
    done(&played, 2).await;
    send(&played, Event::Frame(FromFrame::Drawn)).await;
    tokio::time::sleep(SETTLE - Duration::from_millis(10)).await;
    settle(&played.hub).await;
    assert!(take(&mut conn).is_empty(), "not before SETTLE");
    tokio::time::sleep(Duration::from_millis(20)).await;
    settle(&played.hub).await;
    let events = take(&mut conn);
    assert!(
        matches!(events.first(), Some(ConnEvent::Opened)),
        "{events:?}"
    );
    let mut kept = encoded(&start());
    kept.extend(encoded(&frame(2)));
    assert_eq!(ch16(&events), kept, "the kept stream, in order");
    assert!(audited(&state).await.contains(&"session.opened".to_owned()));
    display(&played, &frame(3)).await;
    assert_eq!(ch16(&take(&mut conn)), encoded(&frame(3)));
    // xrdp's window after the open is the session's own picture.
    send(&played, Event::Frame(FromFrame::XrdpLog)).await;
    display(&played, &frame(4)).await;
    assert_eq!(ch16(&take(&mut conn)), encoded(&frame(4)));
}

/// A host whose picture can't be xrdp's own (`Desktop`): the open goes on at once, with the
/// stream kept since, and waits for no `SETTLE`. A `Desktop` after the open, or `XrdpLog` after
/// it, changes nothing.
#[tokio::test(start_paused = true)]
async fn the_held_open_goes_on_at_once_at_a_picture_that_is_not_xrdps_own() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (played, _controller, _frame_rx) =
        tls_desktop(state.audit.clone(), Egress::Passthrough, link, false);
    send(&played, Event::Message(FromAdapter::Opened)).await;
    display(&played, &start()).await;
    // xrdp's screen while it logs on: held.
    done(&played, 1).await;
    assert!(take(&mut conn).is_empty());
    // The desktop: told before its `Done`, and the opener hears `Opened` with no time passed.
    display(&played, &frame(2)).await;
    assert!(take(&mut conn).is_empty(), "held until salsa frame tells");
    send(&played, Event::Frame(FromFrame::Desktop)).await;
    let events = take(&mut conn);
    assert!(
        matches!(events.first(), Some(ConnEvent::Opened)),
        "{events:?}"
    );
    let mut kept = encoded(&start());
    kept.extend(encoded(&frame(2)));
    assert_eq!(ch16(&events), kept, "the kept stream, in order");
    assert!(audited(&state).await.contains(&"session.opened".to_owned()));
    done(&played, 2).await;
    display(&played, &frame(3)).await;
    assert_eq!(ch16(&take(&mut conn)), encoded(&frame(3)));
    // Told again, a `Drawn`, or xrdp's window after the open: the session's own picture.
    send(&played, Event::Frame(FromFrame::Desktop)).await;
    send(&played, Event::Frame(FromFrame::Drawn)).await;
    send(&played, Event::Frame(FromFrame::XrdpLog)).await;
    tokio::time::sleep(MOST * 2).await;
    settle(&played.hub).await;
    display(&played, &frame(4)).await;
    let events = take(&mut conn);
    assert_eq!(ch16(&events), encoded(&frame(4)), "{events:?}");
}

/// A refusal is still a refusal where the log window's first part counted as drawn and no
/// `Desktop` came: `XrdpLog` within `SETTLE` fails the open, as before. And a `Desktop` that no
/// open is held for (a target that isn't tls) does nothing.
#[tokio::test(start_paused = true)]
async fn a_picture_that_may_be_xrdps_own_still_waits_for_its_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (played, _controller, _frame_rx) =
        tls_desktop(state.audit.clone(), Egress::Passthrough, link, false);
    send(&played, Event::Message(FromAdapter::Opened)).await;
    display(&played, &start()).await;
    done(&played, 1).await;
    display(&played, &frame(2)).await;
    send(&played, Event::Frame(FromFrame::Drawn)).await;
    done(&played, 2).await;
    tokio::time::sleep(SETTLE / 2).await;
    settle(&played.hub).await;
    assert!(take(&mut conn).is_empty(), "held for the refusal");
    send(&played, Event::Frame(FromFrame::XrdpLog)).await;
    let events = take(&mut conn);
    assert!(
        matches!(
            events.as_slice(),
            [ConnEvent::OpenFailed(code, None)] if code == "auth_failed"
        ),
        "{events:?}"
    );
    assert!(!audited(&state).await.contains(&"session.opened".to_owned()));
}

/// An opener over V (a `full` rdp session's on a link that is no LAN's) gets no video behind a
/// held `Opened`: its rung starts when the open goes on, not before, since a page takes no video
/// of a session it hasn't heard opened.
#[tokio::test(start_paused = true)]
async fn a_held_open_starts_no_rung_before_it_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (mut played, _controller, _frame_rx) =
        tls_desktop(state.audit.clone(), Egress::V, link, false);
    send(&played, Event::Message(FromAdapter::Opened)).await;
    display(&played, &start()).await;
    done(&played, 1).await;
    let started = |sent: &[ToEncode]| sent.iter().any(|m| matches!(m, ToEncode::Start { .. }));
    assert!(!started(&played.encoded()), "no rung behind a held Opened");
    assert!(take(&mut conn).is_empty());
    send(&played, Event::Frame(FromFrame::Drawn)).await;
    tokio::time::sleep(SETTLE + Duration::from_millis(10)).await;
    settle(&played.hub).await;
    let events = take(&mut conn);
    assert!(
        matches!(events.first(), Some(ConnEvent::Opened)),
        "{events:?}"
    );
    assert!(started(&played.encoded()), "the rung starts with the open");
}

/// A host that draws no desktop opens at `MOST`, as before the hold.
#[tokio::test(start_paused = true)]
async fn a_held_open_goes_on_at_the_most() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (played, _controller, _frame_rx) = tls_desktop(state.audit.clone(), Egress::V, link, false);
    send(&played, Event::Message(FromAdapter::Opened)).await;
    display(&played, &start()).await;
    done(&played, 1).await;
    tokio::time::sleep(MOST - Duration::from_millis(10)).await;
    settle(&played.hub).await;
    assert!(take(&mut conn).is_empty());
    tokio::time::sleep(Duration::from_millis(20)).await;
    settle(&played.hub).await;
    let events = take(&mut conn);
    assert!(
        matches!(events.first(), Some(ConnEvent::Opened)),
        "{events:?}"
    );
}

/// The adapter's own failure while `Opened` is held is the open's, as before it.
#[tokio::test(start_paused = true)]
async fn an_adapters_failure_while_held_fails_the_open() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (played, _controller, _frame_rx) =
        tls_desktop(state.audit.clone(), Egress::Passthrough, link, false);
    send(&played, Event::Message(FromAdapter::Opened)).await;
    display(&played, &start()).await;
    let failed = FromAdapter::Failed {
        code: FailCode::TargetClosed,
        message: "the host closed".into(),
    };
    send(&played, Event::Message(failed)).await;
    let events = take(&mut conn);
    assert!(
        matches!(
            events.as_slice(),
            [ConnEvent::OpenFailed(code, None)] if code == "target_closed"
        ),
        "{events:?}"
    );
    assert!(!audited(&state).await.contains(&"session.opened".to_owned()));
}

/// An agent's session: the refusal is its open's failure, `auth_failed` with what xrdp showed;
/// a host that logs on opens it, with its first picture composed already.
#[tokio::test(start_paused = true)]
async fn an_agents_held_open_fails_or_goes_on_as_a_persons() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (_conn, link) = Conn::new();
    let (mut played, _, _frame_rx) = tls_desktop(state.audit.clone(), Egress::V, link, true);
    send(&played, Event::Message(FromAdapter::Opened)).await;
    display(&played, &start()).await;
    done(&played, 1).await;
    send(&played, Event::Frame(FromFrame::XrdpLog)).await;
    let agent = played.agent.as_mut().expect("an agent's");
    match agent.events.try_recv() {
        Ok(AgentEvent::OpenFailed(FailCode::AuthFailed, message)) => assert_eq!(message, REFUSED),
        other => panic!("{other:?}"),
    }

    let (_conn, link) = Conn::new();
    let (mut played, _, _frame_rx) = tls_desktop(state.audit.clone(), Egress::V, link, true);
    send(&played, Event::Message(FromAdapter::Opened)).await;
    display(&played, &start()).await;
    done(&played, 1).await;
    display(&played, &frame(2)).await;
    done(&played, 2).await;
    send(&played, Event::Frame(FromFrame::Drawn)).await;
    let agent = played.agent.as_mut().expect("an agent's");
    assert!(agent.events.try_recv().is_err(), "held");
    tokio::time::sleep(SETTLE + Duration::from_millis(10)).await;
    settle(&played.hub).await;
    let agent = played.agent.as_mut().expect("an agent's");
    assert!(matches!(
        agent.events.try_recv(),
        Ok(AgentEvent::Opened { .. })
    ));
    assert_eq!(agent.composed.borrow().map(|c| c.0), Some(2));
}

/// Only an rdp target with `auth = "tls"` holds its open.
#[test]
fn only_a_tls_target_signs_in_by_its_picture() {
    let opening = |auth: &str| {
        let text = format!(
            "[[target]]\nname = \"x\"\nkind = \"rdp\"\nhost = \"x.example\"\nport = 3389\n\
             cert_sha256 = \"{}\"\nuser = \"salsa\"\npassword_ref = \"x-pw\"\nauth = \"{auth}\"\n",
            "01".repeat(32)
        );
        let target = crate::config::Config::parse(&text, std::path::Path::new("."))
            .unwrap()
            .targets
            .remove(0);
        let mut password = Some(salsa_ipc::NamedSecret {
            name: "x-pw".into(),
            value: salsa_ipc::Secret::new(b"pw".to_vec()),
        });
        desktop_opening(
            &target,
            &mut password,
            (1024, 768),
            salsa_ipc::ClipboardPolicy::default(),
            salsa_ipc::GfxProfile::Text,
            None,
            None,
            45,
        )
        .unwrap()
    };
    assert!(tls_signin(&opening("tls")));
    assert!(!tls_signin(&opening("ntlm")));
}
