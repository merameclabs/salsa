//! Watching an agent shows each act: what an act shows its watchers as it
//! goes, never what it typed; Follow along's pace, ahead of each pointer action that presses or
//! scrolls; and the pace ending when the watcher who asked for it leaves.

use std::time::Duration;

use salsa_proto::channel::CURSOR;
use salsa_proto::control::Egress;
use salsa_proto::cursor::{Act, ActKind, CursorMessage};
use serde_json::json;

use crate::desktop::testing::{Got, played};
use crate::desktop::{
    DEFAULT_PROFILE, FOLLOW_PACE, Op, Plan, Return, act_request, chord_label, compile,
};
use crate::hub::testing::{Conn, settle};
use crate::hub::{Cmd, ConnEvent};

/// An act of `actions`, in screen pixels, on a 1920 × 1080 screen.
fn plan(actions: serde_json::Value) -> Plan {
    let body = json!({"actions": actions, "space": "screen", "return": "none"});
    let args = act_request(&serde_json::to_vec(&body).unwrap()).unwrap();
    compile(
        &args,
        (1920, 1080),
        DEFAULT_PROFILE,
        Some((5, 5)),
        crate::desktop::Keys::Vnc,
        Duration::from_secs(25),
    )
    .unwrap()
}

fn act(kind: ActKind, fill: impl FnOnce(&mut Act)) -> Act {
    let mut a = Act::new(kind);
    fill(&mut a);
    a
}

#[test]
fn an_act_shows_each_action_before_its_input_and_never_what_it_typed() {
    let p = plan(json!([
        {"type": "click", "x": 100, "y": 200, "count": 2},
        {"type": "key", "keys": "ctrl+s"},
        {"type": "type", "text": "hello"},
        {"type": "drag", "path": [{"x": 10, "y": 10}, {"x": 30, "y": 40}], "button": "right"},
        {"type": "scroll", "x": 5, "y": 6, "dy": -3},
        {"type": "key_down", "key": "shift"},
        {"type": "key_up", "key": "shift"},
        {"type": "move", "x": 7, "y": 8},
        {"type": "wait", "ms": 10},
    ]));
    let acts: Vec<&Act> = p.shown.acts.iter().map(|(_, a)| a).collect();
    assert_eq!(
        acts,
        [
            &act(ActKind::Click, |a| {
                a.at = Some((100, 200));
                a.button = Some(1);
                a.count = Some(2);
            }),
            &act(ActKind::Key, |a| a.keys = Some("Ctrl+S".into())),
            &act(ActKind::Type, |a| a.count = Some(5)),
            &act(ActKind::Drag, |a| {
                a.button = Some(4);
                a.path = Some(vec![(10, 10), (30, 40)]);
            }),
            &act(ActKind::Scroll, |a| {
                a.at = Some((5, 6));
                a.dy = Some(-3);
            }),
            &act(ActKind::KeyDown, |a| a.keys = Some("Shift".into())),
            &act(ActKind::KeyUp, |a| a.keys = Some("Shift".into())),
        ]
    );
    // Typed text is a count: "hello" is nowhere in what the watchers get.
    assert!(!format!("{:?}", p.shown).contains("hello"));
    // Each goes just before its action's first press, notch or key.
    let firsts: Vec<Op> = p.shown.acts.iter().map(|&(i, _)| p.ops[i]).collect();
    assert_eq!(
        firsts,
        [
            Op::Button(1, true),
            Op::Key(0xffe3, true),
            Op::Key(u32::from(b'h'), true),
            Op::Button(4, true),
            Op::Wheel(salsa_ipc::WheelStep::Up),
            Op::Key(0xffe1, true),
            Op::Key(0xffe1, false),
        ]
    );
    // Follow along's targets: the actions that press or scroll, each at its first op, the move
    // to its point. A move alone, a key, a type and a wait have none.
    let targets: Vec<(Op, (u16, u16))> = p
        .shown
        .targets
        .iter()
        .map(|&(i, at)| (p.ops[i], at))
        .collect();
    assert_eq!(
        targets,
        [
            (Op::Move(100, 200), (100, 200)),
            (Op::Move(10, 10), (10, 10)),
            (Op::Move(5, 6), (5, 6)),
        ]
    );
    // A chord's label is a person's: named keys by their common names, characters in upper case.
    assert_eq!(chord_label("ctrl+shift+t"), "Ctrl+Shift+T");
    assert_eq!(chord_label("Return"), "Enter");
    assert_eq!(chord_label("alt+f4"), "Alt+F4");
    assert_eq!(chord_label("ctrl+plus"), "Ctrl++");
    assert_eq!(
        chord_label("del+del+del+del+del+del+del+del")
            .chars()
            .count(),
        55
    );
}

/// On tokio's paused clock: the played hub stamps what it gets as it takes it, so on the wall
/// clock a stall of the machine between the target's send and its stamp shortened the pace it
/// measured. Paused, time moves only on the desk's own waits.
#[tokio::test(start_paused = true)]
async fn follow_along_shows_a_pointer_action_s_target_600_ms_before_its_input() {
    let d = played(false);
    let first_input = |d: &crate::desktop::testing::Played| d.log.lock().unwrap()[0].1;
    // Off: the click shows as it goes, with no target ahead of it.
    let click = || plan(json!([{"type": "click", "x": 100, "y": 200}]));
    d.desk.act(click(), Return::None).await.unwrap();
    let acts: Vec<ActKind> = d.acts.lock().unwrap().iter().map(|(a, _)| a.kind).collect();
    assert_eq!(acts, [ActKind::Click]);
    let shown = d.acts.lock().unwrap()[0].1;
    assert!(first_input(&d) <= shown + Duration::from_millis(100));
    d.take();
    d.acts.lock().unwrap().clear();

    // On: the target first, the click's inputs at least 600 ms after it, then the click.
    d.desk
        .hub()
        .follow
        .store(true, std::sync::atomic::Ordering::Relaxed);
    d.desk.act(click(), Return::None).await.unwrap();
    let acts = d.acts.lock().unwrap().clone();
    assert_eq!(
        acts.iter().map(|(a, _)| a.clone()).collect::<Vec<_>>(),
        [
            act(ActKind::Target, |a| a.at = Some((100, 200))),
            act(ActKind::Click, |a| {
                a.at = Some((100, 200));
                a.button = Some(1);
                a.count = Some(1);
            }),
        ]
    );
    assert!(first_input(&d) >= acts[0].1 + FOLLOW_PACE);
    assert_eq!(
        d.take(),
        [
            Got::P(100, 200, 0, None),
            Got::P(100, 200, 1, None),
            Got::P(100, 200, 0, None),
        ]
    );
    d.acts.lock().unwrap().clear();

    // The keyboard isn't paced: a key goes at once, with no target.
    let started = tokio::time::Instant::now();
    d.desk
        .act(plan(json!([{"type": "key", "keys": "a"}])), Return::None)
        .await
        .unwrap();
    assert!(started.elapsed() < FOLLOW_PACE);
    let acts: Vec<ActKind> = d.acts.lock().unwrap().iter().map(|(a, _)| a.kind).collect();
    assert_eq!(acts, [ActKind::Key]);
}

/// The agent's acts among a connection's events, by kind.
fn acts(events: &[ConnEvent]) -> Vec<ActKind> {
    let mut out = Vec::new();
    for e in events {
        if let ConnEvent::Desktop(messages, _) = e {
            for (channel, payload) in messages {
                if *channel == CURSOR
                    && let Ok(CursorMessage::Act(a)) = CursorMessage::decode(payload)
                {
                    out.push(a.kind);
                }
            }
        }
    }
    out
}

#[tokio::test]
async fn a_watcher_who_leaves_with_follow_along_on_leaves_the_pace_at_normal() {
    let dir = tempfile::tempdir().unwrap();
    let state = crate::desktop_mcp_tests::dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_watched_desk("dev", "desk");
    let hub = played.hub.clone();
    let desk = agent.desk().unwrap();
    let follow = || hub.follow.load(std::sync::atomic::Ordering::Relaxed);
    let (mut a_conn, link) = Conn::new();
    let a = hub.join("jkt".into(), link, Egress::Stills).await.unwrap();
    let (mut b_conn, link) = Conn::new();
    let b = hub.join("jkt".into(), link, Egress::Stills).await.unwrap();
    let set = |viewer: &crate::hub::Attach, on: bool| Cmd::Follow {
        viewer_id: viewer.viewer_id.clone(),
        generation: viewer.generation,
        on,
    };
    settle(&hub).await;
    assert!(!follow());

    // Each watcher sees the agent's acts; a click shows with no target while no one follows.
    let click = || plan(json!([{"type": "click", "x": 100, "y": 200}]));
    desk.act(click(), Return::None).await.unwrap();
    settle(&hub).await;
    assert_eq!(acts(&a_conn.take()), [ActKind::Click]);
    assert_eq!(acts(&b_conn.take()), [ActKind::Click]);

    // A turns Follow along on: the pace is the session's, and every watcher sees the target.
    hub.send(set(&a, true)).await;
    settle(&hub).await;
    assert!(follow());
    desk.act(click(), Return::None).await.unwrap();
    settle(&hub).await;
    assert_eq!(acts(&b_conn.take()), [ActKind::Target, ActKind::Click]);
    a_conn.take();
    // B's off changes nothing while A's is on; a stale connection's on is ignored.
    hub.send(set(&b, false)).await;
    let mut stale = a.clone();
    stale.generation += 1;
    hub.send(set(&stale, false)).await;
    settle(&hub).await;
    assert!(follow());

    // A closes its tab: its connection drops, and the pace is normal again.
    hub.send(Cmd::Detach {
        viewer_id: a.viewer_id.clone(),
        generation: a.generation,
    })
    .await;
    settle(&hub).await;
    assert!(!follow());
    desk.act(click(), Return::None).await.unwrap();
    settle(&hub).await;
    assert_eq!(acts(&b_conn.take()), [ActKind::Click]);

    // A resumed slot starts with it off, until its page says it again.
    let (_back, link) = Conn::new();
    let (back, _) = hub
        .resume(
            a.viewer_id.clone(),
            "jkt".into(),
            0,
            Egress::Stills,
            None,
            link,
        )
        .await
        .unwrap();
    settle(&hub).await;
    assert!(!follow());
    hub.send(set(&back, true)).await;
    settle(&hub).await;
    assert!(follow());
    // A Close ends it too.
    hub.send(Cmd::Close {
        viewer_id: back.viewer_id.clone(),
        generation: back.generation,
    })
    .await;
    settle(&hub).await;
    assert!(!follow());
}
