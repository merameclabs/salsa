//! `annotate`: the agent's marks while a person holds the session, under
//! a policy that forbids them, in no observation nor held screen, and at every watcher's view.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use salsa_control::Principal;
use salsa_proto::control::{Egress, LeaseState, MarkKind};
use serde_json::{Value, json};

use crate::AppState;
use crate::desktop::testing::Got;
use crate::desktop_mcp_tests::{decisions, dev_state, ok, refused};
use crate::hub::{Cmd, ConnEvent, Hub};
use crate::mcp::confirm::Retry;
use crate::mcp::tools::{self, Ctx, Reply};
use crate::policy_tests::set_policy;

/// An MCP call as the dev agent: its whole result.
async fn call(state: &AppState, tool: &'static str, args: Value) -> Value {
    let ctx = Ctx {
        state: state.clone(),
        principal: Principal::Dev,
        cap: tools::MAX_WAIT,
        tracker: Arc::new(Mutex::new(tools::Track::default())),
        opened: None,
        call: None,
        elicit: None,
        retry: Retry::default(),
        authority: "127.0.0.1:8443".into(),
        metered: true,
    };
    match tools::call(&ctx, tool, args.as_object().unwrap().clone()).await {
        Reply::Complete(v) => v,
        other => panic!("not a complete result: {other:?}"),
    }
}

/// A played hub of the session's watchers, `viewer` among them: how many times it heard the marks
/// change.
fn watched(lease: &crate::lease::Lease, viewer: &'static str) -> Arc<AtomicUsize> {
    let (hub, mut rx) = Hub::played("dev", false);
    lease.add_hub(hub);
    let heard = Arc::new(AtomicUsize::new(0));
    let count = heard.clone();
    tokio::spawn(async move {
        while let Some(cmd) = rx.recv().await {
            match cmd {
                Cmd::Watching { viewer: v, reply } => {
                    let _ = reply.send((v == viewer).then_some(crate::hub::Watcher {
                        job: None,
                        live: false,
                        embed: None,
                    }));
                }
                Cmd::MarksChanged => {
                    count.fetch_add(1, Ordering::SeqCst);
                }
                _ => {}
            }
        }
    });
    heard
}

/// Waits until `done`, at most 5 s.
async fn until(done: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "it never came");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A circle around a button and a note beside it, in the image's pixels.
fn circle_and_note(h: &str) -> Value {
    json!({"handle": h, "marks": [
        {"type": "circle", "rect": {"x": 600, "y": 360, "width": 160, "height": 48}, "label": "Sign in"},
        {"type": "note", "at": {"x": 780, "y": 370}, "text": "Click <b>Sign in</b>, then type your code"},
    ]})
}

#[tokio::test]
async fn annotate_draws_while_a_person_holds_the_session_and_act_stays_refused() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let heard = watched(&agent.lease, "v1");
    let h = agent.handle.clone();
    ok(&call(&state, "observe", json!({"handle": h})).await);
    played.take();

    // A person takes over: act is control_revoked, as before.
    let v = agent.lease.take_over("dev", "v1").await.unwrap();
    assert_eq!(v.state, LeaseState::Person);
    let click = json!({"handle": h, "actions": [{"type": "click", "x": 1, "y": 1}]});
    refused(&call(&state, "act", click).await, "control_revoked");

    // annotate draws all the same: its ids, how many there are, the step; the watchers hear.
    let r = call(&state, "annotate", circle_and_note(&h)).await;
    let sc = ok(&r);
    assert_eq!(
        (&sc["handle"], &sc["ids"], &sc["count"]),
        (&json!(h), &json!([1, 2]), &json!(2))
    );
    assert!(sc["step"].is_string(), "{sc}");
    let line = r["content"].as_array().unwrap().last().unwrap()["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(line.contains("ids=[1,2] count=2"), "{line}");
    until(|| heard.load(Ordering::SeqCst) == 1).await;
    // On the screen's pixels: the 1365 × 768 image's on the 1920 × 1080 screen.
    let m = agent.lease.marks.message().unwrap();
    assert!(m.valid());
    assert_eq!(m.screen, (1920, 1080));
    assert_eq!(m.kinds, [MarkKind::Circle, MarkKind::Note]);
    assert_eq!(&m.rects[4..], [1097, 521, 0, 0]);
    assert_eq!(m.labels, ["Sign in", ""]);
    assert_eq!(m.texts[1], "Click <b>Sign in</b>, then type your code");
    // Nothing reached the desktop.
    assert_eq!(played.take(), []);

    // clear removes them; a ttl_ms ends them on its own.
    let sc = ok(&call(&state, "annotate", json!({"handle": h, "clear": true})).await).clone();
    assert_eq!((&sc["ids"], &sc["count"]), (&json!([]), &json!(0)));
    assert!(agent.lease.marks.message().unwrap().ids.is_empty());
    let mut short = circle_and_note(&h);
    short["ttl_ms"] = json!(100);
    ok(&call(&state, "annotate", short).await);
    assert_eq!(agent.lease.marks.message().unwrap().ids, [3, 4]);
    until(|| heard.load(Ordering::SeqCst) == 3).await;
    let n = heard.load(Ordering::SeqCst);
    until(|| agent.lease.marks.message().unwrap().ids.is_empty()).await;
    until(|| heard.load(Ordering::SeqCst) == n + 1).await;

    // A point outside the space is out_of_bounds, as an act's; a session of no desktop has none.
    let far = json!({"handle": h, "marks": [{"type": "point", "at": {"x": 1365, "y": 0}}]});
    refused(&call(&state, "annotate", far).await, "out_of_bounds");
    let (ssh, _) = state.agents.insert_fake("dev", "", "desk");
    let r = call(
        &state,
        "annotate",
        json!({"handle": ssh.handle, "clear": true}),
    )
    .await;
    assert_eq!(
        refused(&r, "invalid_request")["message"],
        "desk is an ssh target: observe and act need a vnc or rdp target"
    );
    // The session's end takes them away.
    ok(&call(&state, "annotate", circle_and_note(&h)).await);
    agent.lease.session_ended();
    assert!(agent.lease.marks.message().unwrap().ids.is_empty());
}

#[tokio::test]
async fn a_policy_that_forbids_annotate_denies_it_and_the_audit_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, _played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();
    ok(&call(&state, "observe", json!({"handle": h})).await);
    // The built-in allows it, and decides it as annotate, its command the marks' summary.
    ok(&call(&state, "annotate", circle_and_note(&h)).await);
    set_policy(
        &state,
        "@id(\"no-marks\") forbid (principal, action == Salsa::Action::\"annotate\", resource);",
    );
    let r = call(&state, "annotate", circle_and_note(&h)).await;
    let sc = refused(&r, "policy_denied");
    assert!(
        sc["message"].as_str().unwrap().contains("(no-marks)"),
        "{sc}"
    );
    assert_eq!(
        decisions(&state).await,
        [
            ("observe", "allow"),
            ("annotate", "allow"),
            ("annotate", "denied")
        ]
        .map(|(a, d)| (a.to_owned(), d.to_owned()))
    );
    // What a policy reads, and a hold's description: the marks in the screen's pixels.
    let args = crate::marks::annotate_request(
        br#"{"clear": true, "marks": [
        {"type": "box", "rect": {"x": 0, "y": 0, "width": 10, "height": 10}, "label": "Here"},
        {"type": "note", "at": {"x": 683, "y": 384}, "text": "Sign <i>in</i>"}]}"#,
    )
    .unwrap();
    let placed = crate::marks::place(&args, (1365, 768), (1920, 1080)).unwrap();
    let asked = crate::policy::Asked::new("annotate", &agent, "h".into()).annotate(&placed);
    assert_eq!(asked.action, salsa_control::policy::Action::Annotate);
    assert_eq!(
        asked.call.command,
        "clear; box 0,0 14x14 \"Here\"; note 961,540 \"Sign <i>in</i>\""
    );
    assert_eq!(
        crate::policy::description(&asked),
        "draw over the screen: \"clear; box 0,0 14x14 \"Here\"; note 961,540 \"Sign <i>in</i>\"\""
    );
    // Only the first call's marks are there.
    assert_eq!(agent.lease.marks.message().unwrap().ids, [1, 2]);
}

#[tokio::test]
async fn the_marks_are_in_no_observation_nor_the_screen_a_held_act_shows() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    // On prod-desk, the built-in holds an act for the user's confirmation, with the screen.
    let (agent, played) = state.agents.insert_desk("dev", "", "prod-desk", false);
    let h = agent.handle.clone();
    let before = ok(&call(&state, "observe", json!({"handle": h})).await)["image"].clone();
    ok(&call(&state, "annotate", circle_and_note(&h)).await);
    let after = ok(&call(&state, "observe", json!({"handle": h})).await)["image"].clone();
    assert_eq!(after, before);
    let click = json!({"handle": h, "actions": [{"type": "click", "x": 680, "y": 384}],
        "return": "none"});
    let held = call(&state, "act", click).await;
    let id = refused(&held, "approval_required")["approval"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let screen = state.approvals.get(&id).unwrap().screen.unwrap();
    assert_eq!(
        screen.image.unwrap().sha256,
        before["sha256"].as_str().unwrap()
    );
    // What reached the desktop's frames: observations alone, never a mark.
    assert!(
        played
            .take()
            .iter()
            .all(|g| matches!(g, Got::Observe(..) | Got::Tiles)),
        "a mark reached the desktop"
    );
}

#[tokio::test]
async fn every_watcher_hears_the_marks_and_a_joiner_gets_them_first() {
    use crate::hub::testing::{Conn, settle};
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_watched_desk("dev", "desk");
    let hub = played.hub.clone();
    let marks = |events: Vec<ConnEvent>| -> Vec<Vec<u64>> {
        events
            .into_iter()
            .filter_map(|e| match e {
                ConnEvent::Marks(m) => Some(m.ids),
                _ => None,
            })
            .collect()
    };
    // A watcher before any mark hears none at its join; a live view too.
    let (conn, link) = Conn::new();
    let watcher = hub.join("jkt".into(), link, Egress::Stills).await.unwrap();
    let mut watcher_conn = conn;
    let (mut live, link) = Conn::live("dev (live view)");
    hub.join("jkt".into(), link, Egress::Stills).await.unwrap();
    settle(&hub).await;
    assert!(marks(watcher_conn.take()).is_empty());

    let mut body = circle_and_note("h");
    body.as_object_mut().unwrap().remove("handle");
    let args = crate::marks::annotate_request(&serde_json::to_vec(&body).unwrap()).unwrap();
    let placed = crate::marks::place(&args, (1365, 768), (1920, 1080)).unwrap();
    crate::marks::put(&agent, placed, "dev", None).await;
    settle(&hub).await;
    assert_eq!(marks(watcher_conn.take()), [vec![1, 2]]);
    assert_eq!(marks(live.take()), [vec![1, 2]]);

    // A joiner gets them as it joins, after the lease.
    let (mut joiner, link) = Conn::new();
    hub.join("jkt".into(), link, Egress::Stills).await.unwrap();
    settle(&hub).await;
    let events = joiner.take();
    let lease = events
        .iter()
        .position(|e| matches!(e, ConnEvent::Lease { .. }))
        .unwrap();
    let first = events
        .iter()
        .position(|e| matches!(e, ConnEvent::Marks(_)))
        .unwrap();
    assert!(lease < first, "{events:?}");
    assert_eq!(marks(events), [vec![1, 2]]);

    // A clear reaches everyone as no marks; a watcher that resumes hears them as they are, none.
    let clear = crate::marks::annotate_request(br#"{"clear": true}"#).unwrap();
    let placed = crate::marks::place(&clear, (1365, 768), (1920, 1080)).unwrap();
    hub.send(Cmd::Detach {
        viewer_id: watcher.viewer_id.clone(),
        generation: watcher.generation,
    })
    .await;
    crate::marks::put(&agent, placed, "dev", None).await;
    settle(&hub).await;
    assert_eq!(marks(joiner.take()), [Vec::<u64>::new()]);
    let (mut back, link) = Conn::new();
    hub.resume(
        watcher.viewer_id.clone(),
        "jkt".into(),
        0,
        Egress::Stills,
        None,
        link,
    )
    .await
    .unwrap();
    settle(&hub).await;
    assert_eq!(marks(back.take()), [Vec::<u64>::new()]);
}

/// An Ask's guide's marks on a person's own desktop reach its opener and
/// every joiner, a resumed view as they are now (none after a clear), and its recording.
#[tokio::test]
async fn a_person_s_own_desktop_shows_a_guide_s_marks_to_every_view() {
    use crate::hub::testing::{Conn, settle, vnc_desktop};
    use salsa_ipc::ToAdapter;
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let marks = |events: Vec<ConnEvent>| -> Vec<(Vec<u64>, (u16, u16))> {
        events
            .into_iter()
            .filter_map(|e| match e {
                ConnEvent::Marks(m) => Some((m.ids, m.screen)),
                _ => None,
            })
            .collect()
    };
    let (mut opener, link) = Conn::new();
    let (mut played, _) = vnc_desktop(state.audit.clone(), Egress::Rects, link).await;
    let hub = played.hub.clone();
    settle(&hub).await;
    assert!(marks(opener.take()).is_empty());

    // Drawn in the picture's pixels (its whole screen, scaled): the opener hears them.
    let mut body = circle_and_note("h");
    body.as_object_mut().unwrap().remove("handle");
    let args = crate::marks::annotate_request(&serde_json::to_vec(&body).unwrap()).unwrap();
    let placed = crate::marks::place(&args, (1366, 768), (1366, 768)).unwrap();
    let sc = crate::marks::put_on_hub(&hub, placed, "ru-1/for:dev").await;
    assert_eq!(sc["count"], 2);
    settle(&hub).await;
    assert_eq!(marks(opener.take()), [(vec![1, 2], (1366, 768))]);
    let mut recorded = Vec::new();
    while let Ok(m) = played.adapter.try_recv() {
        if let ToAdapter::Record { payload, .. } = m {
            recorded.push(serde_json::from_slice::<Value>(&payload).unwrap()["event"].clone());
        }
    }
    assert_eq!(recorded, [json!("mark"), json!("mark")]);

    // A joiner gets them as it joins.
    let (mut joiner, link) = Conn::new();
    let joined = hub.join("jkt".into(), link, Egress::Stills).await.unwrap();
    settle(&hub).await;
    assert_eq!(marks(joiner.take()), [(vec![1, 2], (1366, 768))]);

    // The Ask ends: every view has none, and a view that resumes hears none.
    hub.send(Cmd::Detach {
        viewer_id: joined.viewer_id.clone(),
        generation: joined.generation,
    })
    .await;
    crate::marks::clear_on_hub(&hub).await;
    settle(&hub).await;
    assert_eq!(marks(opener.take()), [(vec![], (1366, 768))]);
    let (mut back, link) = Conn::new();
    hub.resume(
        joined.viewer_id.clone(),
        "jkt".into(),
        0,
        Egress::Stills,
        None,
        link,
    )
    .await
    .unwrap();
    settle(&hub).await;
    assert_eq!(marks(back.take()), [(vec![], (1366, 768))]);
}
