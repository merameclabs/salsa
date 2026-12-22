//! A tty job's watch session whose login asks keyboard-interactive questions
//! ([`super::asking`]): its joiners wait, the first
//! answers, and the login's end attaches them or fails them. The hub is real; its adapter is
//! played.

use std::sync::{Arc, Mutex};

use salsa_control::Principal;
use salsa_ipc::{Answers, FailCode, FromAdapter, PromptLine, Secret, ToAdapter};
use salsa_proto::control::{CloseReason, Egress, LeaseState, Role};
use tokio::sync::mpsc;

use super::testing::{Conn, settle};
use super::watch_tests::{dev_state, join, lease_of};
use super::*;
use crate::AppState;

const JOB: &str = "j-0123456789abcdef01234567";

/// The played adapter's end: what the hub sends it, and its events.
type Played = (mpsc::Receiver<ToAdapter>, mpsc::Sender<Event>);

/// A round of the login's prompts, as the adapter relays it.
fn prompt(round: u32) -> FromAdapter {
    FromAdapter::AuthPrompt(salsa_ipc::AuthPrompt {
        round,
        name: String::new(),
        instruction: "A code, please.".into(),
        prompts: vec![PromptLine {
            text: "Code: ".into(),
            echo: false,
        }],
    })
}

/// A tty job on dev-ssh, and its watch session's hub, whose played adapter relayed the login's
/// first prompt: the open returned without `Opened`.
async fn asking(state: &AppState) -> (Hub, Played) {
    let (agent, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    agent.note_tty_job(JOB, "bash -i", salsa_ipc::TtySize { cols: 80, rows: 24 });
    let played: Arc<Mutex<Option<Played>>> = Arc::default();
    let kept = played.clone();
    testing::PLAYED_WATCH.with(|p| {
        *p.borrow_mut() = Some(Box::new(move |_: &ToAdapter| {
            let (session, adapter, events) = Session::played(None);
            events.try_send(Event::Message(prompt(1))).unwrap();
            *kept.lock().unwrap() = Some((adapter, events));
            session
        }))
    });
    let hub = crate::watch::join_hub(state, &Principal::Dev, &format!("{}/{JOB}", agent.handle))
        .await
        .expect("the open returns at the first prompt");
    let played = played.lock().unwrap().take().unwrap();
    (hub, played)
}

/// A join of the watch session by its owner, whom its login asks, or by another person (an
/// admin's watch of the agent), whom it doesn't.
async fn joins(hub: &Hub, owner: bool) -> (Attach, Conn) {
    let (conn, link) = Conn::new();
    let attach = hub
        .join("jkt".into(), Link { owner, ..link }, Egress::V)
        .await
        .expect("joined");
    (attach, conn)
}

fn round_of(e: &ConnEvent) -> Option<u64> {
    match e {
        ConnEvent::Prompt(p) => Some(p.round),
        _ => None,
    }
}

fn answer(round: u32) -> ToAdapter {
    ToAdapter::AuthAnswer {
        round,
        answers: Answers(vec![Secret::new(b"271828".to_vec())]),
    }
}

#[tokio::test]
async fn the_first_joiner_answers_the_login_and_every_waiting_joiner_is_attached() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (hub, (mut adapter, events)) = asking(&state).await;

    // Each join waits; the first is sent the prompt out, the second nothing.
    let (a, mut ca) = joins(&hub, true).await;
    let (b, mut cb) = joins(&hub, true).await;
    assert!(a.waits && b.waits);
    assert_eq!(round_of(&ca.next().await), Some(1));
    settle(&hub).await;
    assert!(cb.take().is_empty());

    // A closes: it hears Closed, and B is sent the prompt out.
    hub.send(Cmd::Close {
        viewer_id: a.viewer_id.clone(),
        generation: a.generation,
    })
    .await;
    assert!(matches!(
        ca.next().await,
        ConnEvent::Closed(c) if c.reason == CloseReason::ClientClosed
    ));
    assert_eq!(round_of(&cb.next().await), Some(1));

    // B answers; the next round is B's too, and C, who joins meanwhile, waits.
    hub.input(answer(1)).await;
    let (c, mut cc) = joins(&hub, true).await;
    assert!(c.waits);
    events.send(Event::Message(prompt(2))).await.unwrap();
    assert_eq!(round_of(&cb.next().await), Some(2));
    hub.input(answer(2)).await;
    settle(&hub).await;
    assert!(cc.take().is_empty());
    let mut answered = Vec::new();
    while let Ok(m) = adapter.try_recv() {
        if let ToAdapter::AuthAnswer { round, .. } = m {
            answered.push(round);
        }
    }
    assert_eq!(answered, [1, 2]);

    // Opened: B and C are attached, `Joined` first, then the lease; the adapter adds both.
    events
        .send(Event::Message(FromAdapter::Opened))
        .await
        .unwrap();
    for conn in [&mut cb, &mut cc] {
        assert!(matches!(conn.next().await, ConnEvent::Joined));
        assert_eq!(
            lease_of(&conn.next().await),
            Some((LeaseState::Agent, Role::Viewer))
        );
    }
    settle(&hub).await;
    let mut added = Vec::new();
    while let Ok(m) = adapter.try_recv() {
        if let ToAdapter::AddViewer { viewer_id } = m {
            added.push(viewer_id);
        }
    }
    assert_eq!(added, [b.viewer_id.clone(), c.viewer_id.clone()]);
    // A join from now on doesn't wait.
    let (d, mut cd) = join(&hub, Egress::V).await;
    assert!(!d.waits);
    assert_eq!(
        lease_of(&cd.next().await),
        Some((LeaseState::Agent, Role::Viewer))
    );
    // A's slot is gone for good: its resume finds nothing.
    let (_conn, link) = Conn::new();
    let resumed = hub
        .resume(a.viewer_id, "jkt".into(), 0, Egress::V, None, link)
        .await;
    assert!(matches!(resumed, Err("unknown_viewer")));
}

#[tokio::test]
async fn a_failed_login_fails_every_waiting_joiner() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (hub, (_adapter, events)) = asking(&state).await;
    let (_, mut ca) = joins(&hub, true).await;
    let (_, mut cb) = joins(&hub, true).await;
    assert_eq!(round_of(&ca.next().await), Some(1));
    events
        .send(Event::Message(FromAdapter::Failed {
            code: FailCode::AuthFailed,
            message: "wrong".into(),
        }))
        .await
        .unwrap();
    for conn in [&mut ca, &mut cb] {
        assert!(matches!(
            conn.next().await,
            ConnEvent::OpenFailed(code, None) if code == "auth_failed"
        ));
    }
}

#[tokio::test]
async fn the_login_ends_when_no_joiner_is_left_to_answer() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (hub, _played) = asking(&state).await;
    let (a, mut ca) = joins(&hub, true).await;
    assert_eq!(round_of(&ca.next().await), Some(1));
    // Its connection drops: no one else can answer, so the session ends, and the next join of the
    // job opens a new one.
    hub.send(Cmd::Detach {
        viewer_id: a.viewer_id,
        generation: a.generation,
    })
    .await;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while !hub.is_closed() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the session never ended"
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn only_the_owner_s_joins_are_asked_the_login_s_questions() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (hub, (_adapter, events)) = asking(&state).await;

    // Another person's join that comes first waits unasked; the owner's, after it, is asked.
    let (_, mut other) = joins(&hub, false).await;
    settle(&hub).await;
    assert!(other.take().is_empty());
    let (a, mut ca) = joins(&hub, true).await;
    assert_eq!(round_of(&ca.next().await), Some(1));
    events.send(Event::Message(prompt(2))).await.unwrap();
    assert_eq!(round_of(&ca.next().await), Some(2));
    settle(&hub).await;
    assert!(other.take().is_empty());

    // The owner's join leaves: the login is never handed to the other person, the session ends,
    // and the other hears that it did (its next Watch opens one that logs in as them).
    hub.send(Cmd::Close {
        viewer_id: a.viewer_id,
        generation: a.generation,
    })
    .await;
    match other.next().await {
        ConnEvent::OpenFailed(code, None) => assert_eq!(code, "unknown_session"),
        e => panic!("the other join heard {e:?}"),
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while !hub.is_closed() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the session never ended"
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}
