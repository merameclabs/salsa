//! The take-over clipboard at the hub: on an agent's
//! desktop, the lease holder's slot alone sends text to the target and gets the target's, under
//! the target's policy; another watcher and the agent get nothing of it, and the target is
//! cleared of the holder's text when they leave the lease. The hub is real; its adapter and
//! display processes are played ([`super::testing`]).

use salsa_ipc::{ClipText, ClipboardPolicy, FromAdapter, ToAdapter};
use salsa_proto::channel::INPUT;
use salsa_proto::control::Egress;
use salsa_proto::input::InputMessage;
use serde_json::{Value, json};

use super::testing::{Conn, PlayedHub, settle};
use super::{Cmd, ConnEvent, Event, Hub};
use crate::lease::Op;
use crate::lease::tests::{dev_state, entries};

/// What the hub sent the adapter so far of the clipboard: its texts.
fn texts_to_target(played: &mut PlayedHub) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(m) = played.adapter.try_recv() {
        if let ToAdapter::Clipboard { text } = m {
            out.push(text.as_str().to_owned());
        }
    }
    out
}

/// What a connection heard of the clipboard so far: each text (`text:…`) and each clipboard
/// notice (`KIND/DETAIL`), in order.
fn heard(conn: &mut Conn) -> Vec<String> {
    let mut out = Vec::new();
    for e in conn.take() {
        match e {
            ConnEvent::Clipboard(payload) => {
                let message =
                    salsa_proto::clipboard::ClipboardMessage::decode(&payload).expect("a text");
                let salsa_proto::clipboard::ClipboardMessage::Text { text } = message else {
                    panic!("only text crosses here");
                };
                out.push(format!("text:{text}"));
            }
            ConnEvent::Desktop(messages, _) => {
                for (channel, payload) in messages {
                    if channel != INPUT {
                        continue;
                    }
                    if let Ok(InputMessage::Notice(n)) = InputMessage::decode(&payload)
                        && n.kind.starts_with("clipboard_")
                    {
                        out.push(format!("{}/{}", n.kind, n.detail.unwrap_or_default()));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// A watcher's clipboard text, as its connection's channel 6 sends it.
async fn paste(hub: &Hub, viewer: &str, text: &str) {
    hub.send(Cmd::Clipboard {
        viewer_id: viewer.to_owned(),
        clip: ClipText::new(text.to_owned()).into(),
    })
    .await;
}

/// Text copied on the target.
async fn copied(played: &PlayedHub, text: &str) {
    played
        .events
        .send(Event::Message(FromAdapter::Clipboard { text: text.into() }))
        .await
        .expect("the hub is there");
}

/// The clipboard's audit entries: (actor, action, direction), sorted (the adapter's events and
/// the watchers' commands reach the hub on channels of their own).
async fn audited(state: &crate::AppState) -> Vec<Value> {
    let mut out = Vec::new();
    for action in ["clipboard.transferred", "clipboard.blocked"] {
        for (actor, _, d) in entries(state, action).await {
            out.push(json!([actor, action, d["direction"]]));
        }
    }
    out.sort_by_key(Value::to_string);
    out
}

/// The holder copies and pastes under a target that allows both; a viewer and the agent get
/// nothing, before, during and after; each hand-back clears what the holder put on the target,
/// and only then.
#[tokio::test]
async fn only_the_lease_holder_has_an_agent_desktops_clipboard() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let both = ClipboardPolicy::from_mode("both").expect("a mode");
    let (agent, mut played) = state.agents.insert_watched_desk_with("dev", "desk", both);
    let hub = played.hub.clone();
    let (mut a_conn, a_link) = Conn::new();
    let a = hub.join("jka".into(), a_link, Egress::V).await.unwrap();
    let (mut b_conn, b_link) = Conn::new();
    let b = hub.join("jkb".into(), b_link, Egress::V).await.unwrap();
    settle(&hub).await;
    let _ = (
        heard(&mut a_conn),
        heard(&mut b_conn),
        texts_to_target(&mut played),
    );

    // While the agent holds the lease: no one's text reaches the target, and the target's
    // reaches no one.
    paste(&hub, &a.viewer_id, "early").await;
    copied(&played, "agents-copy").await;
    settle(&hub).await;
    assert!(texts_to_target(&mut played).is_empty());
    assert!(heard(&mut a_conn).is_empty());
    assert!(heard(&mut b_conn).is_empty());

    // A person (frank) takes over through A's slot: A's text goes, B's doesn't; the target's
    // reaches A alone. The entries are frank's.
    agent.lease.take_over("frank", &a.viewer_id).await.unwrap();
    settle(&hub).await;
    paste(&hub, &a.viewer_id, "s3cret").await;
    paste(&hub, &b.viewer_id, "from-b").await;
    copied(&played, "a-link").await;
    settle(&hub).await;
    assert_eq!(texts_to_target(&mut played), ["s3cret"]);
    assert_eq!(heard(&mut a_conn), ["text:a-link"]);
    assert!(heard(&mut b_conn).is_empty());
    assert_eq!(
        audited(&state).await,
        [
            json!(["frank", "clipboard.transferred", "from_remote"]),
            json!(["frank", "clipboard.transferred", "to_remote"]),
        ]
    );

    // The hand-back clears the holder's text from the target, once, before the agent acts;
    // what the target copies after reaches no one.
    agent.lease.op(Op::HandBack, "frank").await;
    settle(&hub).await;
    assert_eq!(texts_to_target(&mut played), [""]);
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    copied(&played, "agents-later").await;
    paste(&hub, &a.viewer_id, "late").await;
    settle(&hub).await;
    assert!(texts_to_target(&mut played).is_empty());
    assert!(heard(&mut a_conn).is_empty());
    assert!(heard(&mut b_conn).is_empty());

    // A take-over that put nothing on the target hands back with no clear: the agent's own
    // clipboard stays.
    agent.lease.take_over("frank", &a.viewer_id).await.unwrap();
    settle(&hub).await;
    agent.lease.op(Op::HandBack, "frank").await;
    settle(&hub).await;
    assert!(texts_to_target(&mut played).is_empty());

    // A pastes, then B takes the lease from A: A's text is cleared before B's input is taken,
    // and B's own paste goes.
    agent.lease.take_over("frank", &a.viewer_id).await.unwrap();
    settle(&hub).await;
    paste(&hub, &a.viewer_id, "a-again").await;
    settle(&hub).await;
    agent.lease.take_over("bob", &b.viewer_id).await.unwrap();
    paste(&hub, &b.viewer_id, "b-own").await;
    settle(&hub).await;
    assert_eq!(texts_to_target(&mut played), ["a-again", "", "b-own"]);
    agent.lease.op(Op::HandBack, "bob").await;
    settle(&hub).await;
    assert_eq!(texts_to_target(&mut played), [""]);
}

/// The target's policy holds for the holder: a direction it refuses is refused with a notice to
/// the holder alone, and audited as theirs; the other direction works.
#[tokio::test]
async fn the_targets_policy_holds_for_the_lease_holder() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let from_remote = ClipboardPolicy::from_mode("from-remote").expect("a mode");
    let (agent, mut played) = state
        .agents
        .insert_watched_desk_with("dev", "desk", from_remote);
    let hub = played.hub.clone();
    let (mut a_conn, a_link) = Conn::new();
    let a = hub.join("jka".into(), a_link, Egress::V).await.unwrap();
    let (mut b_conn, b_link) = Conn::new();
    let _b = hub.join("jkb".into(), b_link, Egress::V).await.unwrap();
    settle(&hub).await;
    agent.lease.take_over("frank", &a.viewer_id).await.unwrap();
    settle(&hub).await;
    let _ = (
        heard(&mut a_conn),
        heard(&mut b_conn),
        texts_to_target(&mut played),
    );

    paste(&hub, &a.viewer_id, "refused").await;
    copied(&played, "allowed").await;
    settle(&hub).await;
    assert!(texts_to_target(&mut played).is_empty());
    let mut a_heard = heard(&mut a_conn);
    a_heard.sort();
    assert_eq!(a_heard, ["clipboard_to_remote/policy", "text:allowed"]);
    assert!(heard(&mut b_conn).is_empty());
    assert_eq!(
        audited(&state).await,
        [
            json!(["frank", "clipboard.blocked", "to_remote"]),
            json!(["frank", "clipboard.transferred", "from_remote"]),
        ]
    );
    // Nothing reached the target: the hand-back has nothing to clear.
    agent.lease.op(Op::HandBack, "frank").await;
    settle(&hub).await;
    assert!(texts_to_target(&mut played).is_empty());
}

/// What the hub sent the adapter so far, in order: each text (`text:…`) and `Shutdown`.
fn to_adapter(played: &mut PlayedHub) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(m) = played.adapter.try_recv() {
        match m {
            ToAdapter::Clipboard { text } => out.push(format!("text:{}", text.as_str())),
            ToAdapter::Shutdown => out.push("Shutdown".into()),
            _ => {}
        }
    }
    out
}

/// The agent's session ends while a person holds it, with their text on the target (its run
/// stopped, the server shutting down, the session suspended or ended by the server): the target
/// is cleared of it ahead of the adapter's `Shutdown`, and the edge's shutdown waits for the
/// hub's end, which waits for that to be written. With nothing of the holder's on the target,
/// the end clears nothing.
#[tokio::test]
async fn a_holders_text_is_cleared_before_the_agents_session_ends() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let both = ClipboardPolicy::from_mode("both").expect("a mode");
    let ends = [
        Cmd::Stop,
        Cmd::End(salsa_proto::control::CloseReason::EndedByAdmin),
    ];
    for end in ends {
        let (agent, mut played) = state.agents.insert_watched_desk_with("dev", "desk", both);
        let hub = played.hub.clone();
        let (_a_conn, a_link) = Conn::new();
        let a = hub.join("jka".into(), a_link, Egress::V).await.unwrap();
        // The edge's tracker, as `Agents::watch_desk` gives it.
        let tracker = tokio_util::task::TaskTracker::new();
        hub.send(Cmd::Watched(
            agent.lease.clone(),
            std::time::Duration::from_secs(60),
            Some(tracker.token()),
        ))
        .await;
        agent.lease.take_over("frank", &a.viewer_id).await.unwrap();
        settle(&hub).await;
        paste(&hub, &a.viewer_id, "Hunter2").await;
        settle(&hub).await;
        assert_eq!(to_adapter(&mut played), ["text:Hunter2"]);
        // The edge shuts down: its wait isn't over while the hub runs.
        tracker.close();
        let waited = tokio::time::timeout(std::time::Duration::from_millis(50), tracker.wait());
        assert!(waited.await.is_err(), "the shutdown waits for the hub");
        hub.send(end).await;
        tokio::time::timeout(std::time::Duration::from_secs(5), tracker.wait())
            .await
            .expect("the hub ended");
        assert_eq!(to_adapter(&mut played), ["text:", "Shutdown"]);
    }

    // A take-over that put nothing on the target ends with no clear.
    let (agent, mut played) = state.agents.insert_watched_desk_with("dev", "desk", both);
    let hub = played.hub.clone();
    let (_a_conn, a_link) = Conn::new();
    let a = hub.join("jka".into(), a_link, Egress::V).await.unwrap();
    let tracker = tokio_util::task::TaskTracker::new();
    hub.send(Cmd::Watched(
        agent.lease.clone(),
        std::time::Duration::from_secs(60),
        Some(tracker.token()),
    ))
    .await;
    agent.lease.take_over("frank", &a.viewer_id).await.unwrap();
    settle(&hub).await;
    tracker.close();
    hub.send(Cmd::Stop).await;
    tokio::time::timeout(std::time::Duration::from_secs(5), tracker.wait())
        .await
        .expect("the hub ended");
    assert_eq!(to_adapter(&mut played), ["Shutdown"]);
}

/// An agent's desktop that connects is cleared, before the agent acts, of what a holder's text
/// an earlier connection may have left: at its open, whatever the target holds, if its policy
/// lets text reach it (a session that ended where no clear could go, the server killed or the
/// target's connection lost, leaves no mark); at a resume, only if a holder's text reached it.
#[tokio::test]
async fn an_agent_desktops_connection_clears_what_an_earlier_one_left() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let both = ClipboardPolicy::from_mode("both").expect("a mode");
    let (agent, mut played) = state.agents.insert_watched_desk_with("dev", "desk", both);
    let hub = played.hub.clone();
    hub.send(Cmd::Connected { fresh: true }).await;
    settle(&hub).await;
    assert_eq!(texts_to_target(&mut played), [""]);
    // A resume with nothing of a holder's on the target: the agent's own clipboard stays.
    hub.send(Cmd::Connected { fresh: false }).await;
    settle(&hub).await;
    assert!(texts_to_target(&mut played).is_empty());
    // A resume after a holder's text reached the target: cleared, once.
    let (_a_conn, a_link) = Conn::new();
    let a = hub.join("jka".into(), a_link, Egress::V).await.unwrap();
    agent.lease.take_over("frank", &a.viewer_id).await.unwrap();
    settle(&hub).await;
    paste(&hub, &a.viewer_id, "s3cret").await;
    hub.send(Cmd::Connected { fresh: false }).await;
    settle(&hub).await;
    assert_eq!(texts_to_target(&mut played), ["s3cret", ""]);
    agent.lease.op(Op::HandBack, "frank").await;
    settle(&hub).await;
    assert!(texts_to_target(&mut played).is_empty());

    // A target whose policy lets no text reach it: nothing to clear at the open.
    let from_remote = ClipboardPolicy::from_mode("from-remote").expect("a mode");
    let (_agent, mut played) = state
        .agents
        .insert_watched_desk_with("dev", "desk", from_remote);
    played.hub.send(Cmd::Connected { fresh: true }).await;
    settle(&played.hub).await;
    assert!(texts_to_target(&mut played).is_empty());
}
