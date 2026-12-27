//! The take-over's hold: while a person holds an agent desktop's lease, its live views get
//! nothing on channels 4, 16 and 17, on every path, and count as away for the rungs; at the
//! hand-back each comes back as at a return from away. The hubs are real; their adapter and
//! display processes are played ([`super::testing`]).

use std::time::Duration;

use salsa_ipc::encode::{Rung, ToEncode};
use salsa_ipc::{FromAdapter, PointerInput, ToAdapter};
use salsa_proto::control::{Egress, LeaseState, Role};
use salsa_proto::cursor::CursorMessage;
use salsa_proto::video::StillReason;

use super::passthrough_tests::dev_state;
use super::testing::{Conn, positions, settle};
use super::video_tests::{
    Au, V, answer_still, done, encoded, holds_of, queue, resume, rung_au, rung_key, still_asks,
    v_of,
};
// A person's watcher of a hub over an egress.
use super::watch_tests::{join as watcher, lease_of};
use super::*;
use crate::lease::Op;

/// A live view of `hub` over `egress`.
async fn live(hub: &Hub, egress: Egress) -> (Attach, Conn) {
    let (conn, link) = Conn::live("dev (live view)");
    let attach = hub.join("jkt".into(), link, egress).await.expect("joined");
    (attach, conn)
}

/// The channels of the picture and cursor messages among `events`.
fn pictured(events: &[ConnEvent]) -> Vec<u64> {
    events
        .iter()
        .filter_map(|e| match e {
            ConnEvent::Desktop(messages, _) => Some(messages.iter().map(|(c, _)| *c)),
            _ => None,
        })
        .flatten()
        .filter(|c| matches!(*c, CURSOR | DISPLAY | VIDEO))
        .collect()
}

fn leases(events: &[ConnEvent]) -> Vec<(LeaseState, Role)> {
    events.iter().filter_map(lease_of).collect()
}

/// The adapter's cursor shape, as its display batch carries it.
async fn shape(played: &super::testing::PlayedHub) {
    let message = CursorMessage::CursorShape(salsa_proto::cursor::CursorShape {
        width: 2,
        height: 2,
        hot_x: 0,
        hot_y: 0,
        pixels: vec![0xff; 16],
    })
    .encode();
    played
        .events
        .send(Event::Message(FromAdapter::Display(vec![
            salsa_ipc::DisplayOut {
                channel: CURSOR,
                message,
            },
        ])))
        .await
        .unwrap();
    settle(&played.hub).await;
}

fn pointer(x: u16, y: u16) -> ToAdapter {
    ToAdapter::Pointer(PointerInput {
        x,
        y,
        buttons: 0,
        wheel: None,
        relative: None,
    })
}

#[tokio::test]
async fn live_views_are_held_while_a_person_holds_the_lease() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, mut played) = state.agents.insert_watched_desk("dev", "desk");
    let hub = played.hub.clone();
    done(&played, 1).await;
    // A live view on V, one on stills, and the person's watcher on V.
    let (_l, mut lc) = live(&hub, Egress::V).await;
    let (_l2, mut l2c) = live(&hub, Egress::Stills).await;
    let (p, mut pc) = watcher(&hub, Egress::V).await;
    settle(&hub).await;
    for id in still_asks(&mut played) {
        answer_still(&played, id, 1).await;
    }
    rung_key(&played, Rung::Watch, 2).await;
    shape(&played).await;
    hub.input(pointer(5, 5)).await;
    tokio::time::sleep(Duration::from_millis(60)).await;
    settle(&hub).await;
    assert!(
        v_of(&lc.take()).contains(&V::Frame(2, true)),
        "L is live first"
    );
    assert!(!v_of(&l2c.take()).is_empty(), "L2 has a still");
    pc.take();

    // The person takes over: each live view hears it, and from then on gets no picture.
    agent.lease.take_over("dev", &p.viewer_id).await.unwrap();
    settle(&hub).await;
    // The frames, a new still, the cursor's shape and the holder's pointer go on.
    rung_au(&played, Rung::Watch, 3, Au::Ref).await;
    rung_au(&played, Rung::Watch, 4, Au::Key).await;
    shape(&played).await;
    for (x, y) in [(100, 100), (300, 200), (500, 300)] {
        hub.send(Cmd::Viewer {
            viewer_id: p.viewer_id.clone(),
            message: Box::new(pointer(x, y)),
        })
        .await;
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    done(&played, 4).await;
    for id in still_asks(&mut played) {
        answer_still(&played, id, 4).await;
    }
    // A live view that joins during the take-over: held from the start, with no cursor replay.
    let (_l3, mut l3c) = live(&hub, Egress::V).await;
    tokio::time::sleep(Duration::from_millis(60)).await;
    settle(&hub).await;
    for id in still_asks(&mut played) {
        answer_still(&played, id, 4).await;
    }
    let (l_events, l2_events, l3_events) = (lc.take(), l2c.take(), l3c.take());
    assert_eq!(leases(&l_events), [(LeaseState::Person, Role::Viewer)]);
    assert_eq!(leases(&l2_events), [(LeaseState::Person, Role::Viewer)]);
    assert_eq!(leases(&l3_events), [(LeaseState::Person, Role::Viewer)]);
    for (name, events) in [("L", &l_events), ("L2", &l2_events), ("L3", &l3_events)] {
        assert_eq!(pictured(events), [] as [u64; 0], "{name}: {events:?}");
    }
    // Control messages still go: the participant list names the newcomer.
    assert!(
        l_events
            .iter()
            .any(|e| matches!(e, ConnEvent::Watchers(w) if w.count == 4)),
        "{l_events:?}"
    );
    // The person's own watcher isn't held: the frames go on. (Where its own input put the
    // pointer it isn't told: `a_viewer_is_not_told_where_its_own_input_put_the_pointer`.)
    let p_events = pc.take();
    let frames = v_of(&p_events);
    assert!(
        frames.contains(&V::Frame(3, false)) && frames.contains(&V::Frame(4, true)),
        "{frames:?}"
    );
    assert_eq!(positions(&p_events), [], "{p_events:?}");

    // The held slots are away for the rungs: with the person's watcher on stills and the live
    // views the V slots, the watch rung would have none.
    let (agent2, mut played2) = state.agents.insert_watched_desk("dev", "desk");
    let hub2 = played2.hub.clone();
    done(&played2, 1).await;
    let (lv, mut lvc) = live(&hub2, Egress::V).await;
    let (p2, _p2c) = watcher(&hub2, Egress::Stills).await;
    settle(&hub2).await;
    for id in still_asks(&mut played2) {
        answer_still(&played2, id, 1).await;
    }
    rung_key(&played2, Rung::Watch, 2).await;
    lvc.take();
    encoded(&mut played2);
    agent2.lease.take_over("dev", &p2.viewer_id).await.unwrap();
    settle(&hub2).await;
    let sent = encoded(&mut played2);
    assert_eq!(holds_of(&sent, Rung::Watch), [true], "{sent:?}");
    let video = super::passthrough_tests::video_stats(&mut played2).await;
    assert_eq!(video["rungs"]["watch"]["wanted"], false, "{video}");
    // A held view's decoder fails, past the 2 s rule's gap: no key frame is asked for, which it
    // couldn't take. Its return asks.
    tokio::time::sleep(super::video::JOIN_KEY_GAP + Duration::from_millis(100)).await;
    hub2.send(Cmd::Lost {
        viewer_id: lv.viewer_id.clone(),
        generation: lv.generation,
    })
    .await;
    settle(&hub2).await;
    let sent = encoded(&mut played2);
    assert_eq!(
        super::video_tests::keyframes(&sent, Rung::Watch),
        0,
        "{sent:?}"
    );
    agent2.lease.op(Op::HandBack, "dev").await;
    settle(&hub2).await;
    let video = super::passthrough_tests::video_stats(&mut played2).await;
    assert_eq!(video["rungs"]["watch"]["wanted"], true, "{video}");
}

#[tokio::test]
async fn a_held_live_view_returns_with_a_still_and_a_key_frame() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, mut played) = state.agents.insert_watched_desk("dev", "desk");
    let hub = played.hub.clone();
    done(&played, 1).await;
    let (_l, mut lc) = live(&hub, Egress::V).await;
    let (_l2, mut l2c) = live(&hub, Egress::Stills).await;
    let (p, mut pc) = watcher(&hub, Egress::Stills).await;
    settle(&hub).await;
    for id in still_asks(&mut played) {
        answer_still(&played, id, 1).await;
    }
    rung_key(&played, Rung::Watch, 2).await;
    shape(&played).await;
    hub.input(pointer(7, 9)).await;
    tokio::time::sleep(Duration::from_millis(60)).await;
    settle(&hub).await;
    lc.take();
    l2c.take();
    pc.take();
    agent.lease.take_over("dev", &p.viewer_id).await.unwrap();
    settle(&hub).await;
    // While held, the screen changes and the person moves the pointer.
    done(&played, 3).await;
    hub.send(Cmd::Viewer {
        viewer_id: p.viewer_id.clone(),
        message: Box::new(pointer(40, 50)),
    })
    .await;
    // Longer than the still pace: the holder's stills slot gets a new one meanwhile.
    tokio::time::sleep(super::video::STILL_EVERY + Duration::from_millis(100)).await;
    settle(&hub).await;
    let asks = still_asks(&mut played);
    assert!(!asks.is_empty(), "the holder's stills go on");
    for id in asks {
        answer_still(&played, id, 3).await;
    }
    assert_eq!(pictured(&lc.take()), [] as [u64; 0]);
    assert_eq!(pictured(&l2c.take()), [] as [u64; 0]);
    encoded(&mut played);

    // The hand-back: Lease agent; the cursor's last shape and position; a still (join) for the V
    // slot, then the rung's config and its next key frame, asked for at once (the rung was let
    // go); a stills slot the next still. The still is one made after the hand-back,
    // so it comes once the still pace allows the request: the holder's last was just now.
    agent.lease.op(Op::HandBack, "dev").await;
    settle(&hub).await;
    assert_eq!(still_asks(&mut played), [] as [u64; 0], "the pace holds");
    tokio::time::sleep(super::video::STILL_EVERY).await;
    settle(&hub).await;
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1, "a still of the screen after the hand-back");
    for id in &asks {
        answer_still(&played, *id, 3).await;
    }
    let sent = encoded(&mut played);
    assert!(
        sent.contains(&ToEncode::Keyframe { rung: Rung::Watch })
            || sent.iter().any(|m| matches!(
                m,
                ToEncode::Start {
                    rung: Rung::Watch,
                    ..
                }
            )),
        "a key frame is asked for: {sent:?}"
    );
    rung_key(&played, Rung::Watch, 5).await;
    let events = lc.take();
    assert_eq!(leases(&events), [(LeaseState::Agent, Role::Viewer)]);
    let lease_at = events
        .iter()
        .position(|e| matches!(e, ConnEvent::Lease { .. }))
        .unwrap();
    let first_picture = events
        .iter()
        .position(|e| matches!(e, ConnEvent::Desktop(..)))
        .unwrap();
    assert!(lease_at < first_picture, "the Lease first: {events:?}");
    let cursor: Vec<String> = events
        .iter()
        .filter_map(|e| match e {
            ConnEvent::Desktop(messages, _) => Some(messages.clone()),
            _ => None,
        })
        .flatten()
        .filter(|(c, _)| *c == CURSOR)
        .map(|(_, m)| match CursorMessage::decode(&m).unwrap() {
            CursorMessage::CursorShape(_) => "shape".to_owned(),
            CursorMessage::CursorPosition { x, y } => format!("{x},{y}"),
            CursorMessage::Act(a) => a.kind.as_str().to_owned(),
        })
        .collect();
    assert_eq!(&cursor[..2], ["shape", "40,50"], "{cursor:?}");
    let v = v_of(&events);
    assert_eq!(
        &v[..3],
        [V::Still(StillReason::Join, 3), V::Config, V::Frame(5, true)],
        "{v:?}"
    );
    let v2 = v_of(&l2c.take());
    assert!(
        v2.iter()
            .any(|m| matches!(m, V::Still(StillReason::Stills, _))),
        "{v2:?}"
    );
}

/// `salsa frame` composed frame `n`, which changed the picture.
async fn changed(played: &super::testing::PlayedHub, n: u64) {
    played
        .events
        .send(Event::Frame(salsa_ipc::frame::FromFrame::Done {
            frame: n,
            width: 1024,
            height: 768,
            changed: vec![1],
            refining: 0,
            blank: false,
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
}

/// The watch rung's key frame `n`, of the picture as of display frame `source`.
async fn key_of(played: &super::testing::PlayedHub, n: u64, source: u64) {
    played
        .events
        .send(Event::Encode(salsa_ipc::encode::FromEncode::Frame {
            coded: None,
            rung: Rung::Watch,
            frame: n,
            source,
            key: true,
            layer: 0,
            refine: false,
            data: vec![0, 0, 0, 1, 0x65, 0x88],
            droppable: false,
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
}

fn stills(events: &[ConnEvent]) -> Vec<u64> {
    v_of(events)
        .into_iter()
        .filter_map(|m| match m {
            V::Still(_, source) => Some(source),
            _ => None,
        })
        .collect()
}

/// A picture made while the person held the session reached a live view at
/// the hand-back, when another slot wanted stills meanwhile: the kept still, served while the
/// still pace held back the next; a still in flight; a key frame on its way.
#[tokio::test]
async fn a_returning_live_view_gets_no_picture_from_the_take_over() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, mut played) = state.agents.insert_watched_desk("dev", "desk");
    let hub = played.hub.clone();
    done(&played, 1).await;
    let (_l, mut lc) = live(&hub, Egress::V).await;
    let (_l2, mut l2c) = live(&hub, Egress::Stills).await;
    // The person's page on stills, and another of their watchers on V.
    let (p, mut pc) = watcher(&hub, Egress::Stills).await;
    let (_q, mut qc) = watcher(&hub, Egress::V).await;
    settle(&hub).await;
    for id in still_asks(&mut played) {
        answer_still(&played, id, 1).await;
    }
    rung_key(&played, Rung::Watch, 2).await;
    for c in [&mut lc, &mut l2c, &mut pc, &mut qc] {
        c.take();
    }

    // --- A still in flight at the hand-back ---------------------------------------------------
    agent.lease.take_over("dev", &p.viewer_id).await.unwrap();
    settle(&hub).await;
    changed(&played, 3).await;
    tokio::time::sleep(super::video::STILL_EVERY + Duration::from_millis(100)).await;
    settle(&hub).await;
    let in_flight = still_asks(&mut played);
    assert_eq!(in_flight.len(), 1, "the person's stills go on");
    // The screen changes again, and the person hands back before the still is made.
    changed(&played, 4).await;
    agent.lease.op(Op::HandBack, "dev").await;
    settle(&hub).await;
    answer_still(&played, in_flight[0], 3).await;
    assert_eq!(stills(&pc.take()), [3], "the person's own page has it");
    let (l, l2) = (lc.take(), l2c.take());
    assert_eq!(
        leases(&l),
        [
            (LeaseState::Person, Role::Viewer),
            (LeaseState::Agent, Role::Viewer)
        ]
    );
    assert_eq!(stills(&l), [] as [u64; 0], "L: a still of the take-over");
    assert_eq!(stills(&l2), [] as [u64; 0], "L2: a still of the take-over");
    // The next one shows the screen as the person left it: that is theirs.
    tokio::time::sleep(super::video::STILL_EVERY).await;
    settle(&hub).await;
    let asks = still_asks(&mut played);
    assert_eq!(
        asks.len(),
        1,
        "a still of the screen at the hand-back is asked for"
    );
    answer_still(&played, asks[0], 4).await;
    assert_eq!(v_of(&lc.take())[..1], [V::Still(StillReason::Join, 4)]);
    assert_eq!(stills(&l2c.take()), [4]);
    pc.take();

    // --- The kept still while the pace holds, and a key frame on its way ------------------------
    key_of(&played, 5, 4).await;
    assert!(v_of(&lc.take()).contains(&V::Frame(5, true)), "L is live");
    agent.lease.take_over("dev", &p.viewer_id).await.unwrap();
    settle(&hub).await;
    tokio::time::sleep(super::video::STILL_EVERY).await;
    changed(&played, 5).await;
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1);
    answer_still(&played, asks[0], 5).await;
    assert_eq!(stills(&pc.take()), [5]);
    // The screen changes at once, then stops: two frames that change nothing follow.
    changed(&played, 6).await;
    done(&played, 7).await;
    done(&played, 8).await;
    assert_eq!(still_asks(&mut played), [] as [u64; 0], "the pace holds");
    encoded(&mut played);
    agent.lease.op(Op::HandBack, "dev").await;
    settle(&hub).await;
    // A live view that joins now is owed a masking still too.
    let (_l3, mut l3c) = live(&hub, Egress::V).await;
    settle(&hub).await;
    for (name, c) in [("L", &mut lc), ("L2", &mut l2c), ("L3", &mut l3c)] {
        let events = c.take();
        assert_eq!(stills(&events), [] as [u64; 0], "{name}: {events:?}");
    }
    let video = super::passthrough_tests::video_stats(&mut played).await;
    assert_eq!(
        video["stills"]["live_floor"],
        serde_json::json!({"still": 8, "source": 5}),
        "{video}"
    );
    // A key frame of the picture before frame 6's change, on its way since before the hand-back:
    // the person's watcher takes it as any frame, and no live view starts on it.
    key_of(&played, 6, 5).await;
    assert!(v_of(&qc.take()).contains(&V::Frame(6, true)));
    tokio::time::sleep(super::video::STILL_EVERY).await;
    settle(&hub).await;
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1);
    answer_still(&played, asks[0], 8).await;
    key_of(&played, 7, 5).await;
    for (name, c) in [("L", &mut lc), ("L3", &mut l3c)] {
        let v = v_of(&c.take());
        assert_eq!(v, [V::Still(StillReason::Join, 8)], "{name}");
    }
    assert_eq!(stills(&l2c.take()), [8]);
    // The screen hasn't changed since frame 6: a key frame of that picture is the one to take,
    // though frames 7 and 8 came after it.
    key_of(&played, 8, 6).await;
    for (name, c) in [("L", &mut lc), ("L3", &mut l3c)] {
        let v = v_of(&c.take());
        assert_eq!(v, [V::Config, V::Frame(8, true)], "{name}");
    }

    // --- A still screen: the kept still shows the newest frame, and is from the take-over -------
    for c in [&mut pc, &mut qc, &mut l2c] {
        c.take();
    }
    agent.lease.take_over("dev", &p.viewer_id).await.unwrap();
    settle(&hub).await;
    changed(&played, 9).await;
    tokio::time::sleep(super::video::STILL_EVERY).await;
    settle(&hub).await;
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1);
    answer_still(&played, asks[0], 9).await;
    assert_eq!(stills(&pc.take()), [9]);
    // Nothing changes for longer than the pace: no still is asked for, and the kept one shows
    // the screen as it is.
    tokio::time::sleep(super::video::STILL_EVERY + Duration::from_millis(100)).await;
    settle(&hub).await;
    assert_eq!(still_asks(&mut played), [] as [u64; 0]);
    agent.lease.op(Op::HandBack, "dev").await;
    settle(&hub).await;
    // It was made while the person held the session: the live views get one made now, of the
    // same frame, asked for at once.
    for (name, c) in [("L", &mut lc), ("L2", &mut l2c), ("L3", &mut l3c)] {
        let events = c.take();
        assert_eq!(stills(&events), [] as [u64; 0], "{name}: {events:?}");
    }
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1, "a still made after the hand-back");
    answer_still(&played, asks[0], 9).await;
    assert_eq!(v_of(&lc.take())[..1], [V::Still(StillReason::Join, 9)]);
    assert_eq!(v_of(&l3c.take())[..1], [V::Still(StillReason::Join, 9)]);
    assert_eq!(stills(&l2c.take()), [9]);
    // The person's page had that picture: no second still of it, and no third request.
    assert_eq!(stills(&pc.take()), [] as [u64; 0]);
    tokio::time::sleep(super::video::STILL_EVERY + Duration::from_millis(100)).await;
    settle(&hub).await;
    assert_eq!(still_asks(&mut played), [] as [u64; 0]);
}

/// A person takes over through watcher `p`, changes nothing and hands back. The hub then asks for
/// one still, for the live views (made after the hand-back, of the unchanged screen), which
/// `salsa frame` answers, of `frame`.
async fn over_and_back(
    lease: &std::sync::Arc<crate::lease::Lease>,
    played: &mut super::testing::PlayedHub,
    p: &Attach,
    frame: u64,
) {
    lease.take_over("dev", &p.viewer_id).await.unwrap();
    settle(&played.hub).await;
    lease.op(Op::HandBack, "dev").await;
    settle(&played.hub).await;
    tokio::time::sleep(super::video::STILL_EVERY).await;
    settle(&played.hub).await;
    let asks = still_asks(played);
    assert_eq!(asks.len(), 1, "a still made after the hand-back");
    answer_still(played, asks[0], frame).await;
}

/// The still made for a live view's return to an unchanged screen shows the frame the
/// kept one did. A slot whose page shows that frame gets no second copy, and that was read from
/// the stills' numbers: a stills watcher that attached afterwards looked like one that had the
/// picture, and got none until the screen changed. So did one that missed the still before, over
/// 64 KiB queued. And after an answer without an image, a live view owed a still on an
/// unchanged screen had nothing asked for it.
#[tokio::test]
async fn a_watcher_on_stills_gets_the_picture_after_a_live_views_return() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, mut played) = state.agents.insert_watched_desk("dev", "desk");
    let hub = played.hub.clone();
    done(&played, 1).await;
    let (_l, mut lc) = live(&hub, Egress::V).await;
    // The person's page, on stills.
    let (p, mut pc) = watcher(&hub, Egress::Stills).await;
    settle(&hub).await;
    for id in still_asks(&mut played) {
        answer_still(&played, id, 1).await;
    }
    rung_key(&played, Rung::Watch, 2).await;
    lc.take();
    assert_eq!(stills(&pc.take()), [1]);

    // --- A watcher that joins, or resumes, after the return --------------------------------------
    over_and_back(&agent.lease, &mut played, &p, 1).await;
    assert_eq!(v_of(&lc.take()), [V::Still(StillReason::Join, 1)]);
    assert_eq!(stills(&pc.take()), [] as [u64; 0], "P's page shows frame 1");
    let (p2, mut p2c) = watcher(&hub, Egress::Stills).await;
    settle(&hub).await;
    assert_eq!(stills(&p2c.take()), [1], "P2, a new watcher on stills");
    let (p2, mut p2c) = resume(&played, &p2, Egress::Stills).await;
    assert_eq!(stills(&p2c.take()), [1], "P2, resumed: its page is new");
    let (_q, mut qc) = watcher(&hub, Egress::V).await;
    settle(&hub).await;
    assert_eq!(
        v_of(&qc.take()),
        [V::Still(StillReason::Join, 1)],
        "Q, on V"
    );
    tokio::time::sleep(super::video::STILL_EVERY + Duration::from_millis(100)).await;
    settle(&hub).await;
    assert_eq!(still_asks(&mut played), [] as [u64; 0], "nothing is new");

    // --- A watcher that missed the still, over 64 KiB queued --------------------------------------
    queue(&played, &p2, &p2c, 70_000).await;
    changed(&played, 2).await;
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1);
    answer_still(&played, asks[0], 2).await;
    assert_eq!(stills(&pc.take()), [2]);
    assert_eq!(stills(&p2c.take()), [] as [u64; 0], "P2 misses it");
    queue(&played, &p2, &p2c, -70_000).await;
    assert_eq!(stills(&p2c.take()), [] as [u64; 0], "and gets the next");
    lc.take();
    over_and_back(&agent.lease, &mut played, &p, 2).await;
    assert_eq!(stills(&lc.take()), [2]);
    assert_eq!(stills(&p2c.take()), [2], "P2 never had frame 2");
    assert_eq!(stills(&pc.take()), [] as [u64; 0], "P's page shows it");

    // --- A live view owed a still, after an answer without an image -------------------------------
    agent.lease.take_over("dev", &p.viewer_id).await.unwrap();
    settle(&hub).await;
    agent.lease.op(Op::HandBack, "dev").await;
    settle(&hub).await;
    tokio::time::sleep(super::video::STILL_EVERY).await;
    settle(&hub).await;
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1);
    played
        .events
        .send(Event::Frame(salsa_ipc::frame::FromFrame::Still(
            salsa_ipc::frame::Still {
                id: asks[0],
                frame: 2,
                surface: (1024, 768),
                width: 0,
                height: 0,
                jpeg: None,
            },
        )))
        .await
        .unwrap();
    settle(&hub).await;
    // L goes on to its key frame without one. The kept still is from before the
    // hand-back, and the screen is as it shows: a live view that joins now is owed one made
    // after, which only its owing asks for.
    assert_eq!(stills(&lc.take()), [] as [u64; 0]);
    let (_l3, mut l3c) = live(&hub, Egress::V).await;
    settle(&hub).await;
    assert_eq!(stills(&l3c.take()), [] as [u64; 0], "the take-over's still");
    tokio::time::sleep(super::video::STILL_EVERY).await;
    settle(&hub).await;
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1, "a still for the live view that owes one");
    answer_still(&played, asks[0], 2).await;
    assert_eq!(v_of(&l3c.take()), [V::Still(StillReason::Join, 2)]);
    for (name, c) in [("P", &mut pc), ("P2", &mut p2c)] {
        assert_eq!(stills(&c.take()), [] as [u64; 0], "{name} had frame 2");
    }
    tokio::time::sleep(super::video::STILL_EVERY + Duration::from_millis(100)).await;
    settle(&hub).await;
    assert_eq!(still_asks(&mut played), [] as [u64; 0], "asked for once");
}

/// A take-over and a hand-back may both be over before the hub hears of
/// either, with nothing sent to a live view between them to mark it held. Its view starts again
/// all the same: it is on a stream from before the hand-back.
#[tokio::test]
async fn a_take_over_the_hub_never_saw_restarts_the_live_views() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, mut played) = state.agents.insert_watched_desk("dev", "desk");
    let hub = played.hub.clone();
    done(&played, 1).await;
    let (_l, mut lc) = live(&hub, Egress::V).await;
    let (p, _pc) = watcher(&hub, Egress::V).await;
    settle(&hub).await;
    for id in still_asks(&mut played) {
        answer_still(&played, id, 1).await;
    }
    rung_key(&played, Rung::Watch, 2).await;
    assert!(v_of(&lc.take()).contains(&V::Frame(2, true)), "L is live");
    played.inputs();
    // The take-over is in force, waiting for an act to stop, and the hub has answered who
    // watches. Then the hub stalls: the adapter takes no more of the agent's keys.
    let act = agent.desk().expect("a desktop").acting().await;
    let (lease, viewer) = (agent.lease.clone(), p.viewer_id.clone());
    let op = tokio::spawn(async move { lease.take_over("dev", &viewer).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(agent.lease.holds(&p.viewer_id), "in force");
    for _ in 0..=crate::session::QUEUE {
        hub.input(ToAdapter::KeySym {
            keysym: 0x61,
            down: true,
            code: None,
        })
        .await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    // The take-over ends and the person hands back, both unseen by the hub.
    drop(act);
    assert_eq!(op.await.unwrap().unwrap().state, LeaseState::Person);
    let view = agent.lease.op(Op::HandBack, "dev").await;
    assert_eq!(view.state, LeaseState::Agent);
    assert_eq!(pictured(&lc.take()), [] as [u64; 0]);
    // The hub goes on: it hears of a lease the agent holds, as before, with one return more.
    assert_eq!(played.inputs().len(), crate::session::QUEUE);
    settle(&hub).await;
    tokio::time::sleep(super::video::STILL_EVERY).await;
    settle(&hub).await;
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1, "L is owed a still made after the hand-back");
    answer_still(&played, asks[0], 1).await;
    // A frame of the old stream isn't its to take: it waits for a key frame.
    rung_au(&played, Rung::Watch, 3, Au::Ref).await;
    assert_eq!(v_of(&lc.take()), [V::Still(StillReason::Join, 1)]);
}

/// A take-over is in force, and its holder's input taken, from before
/// the act in progress has stopped, and the lease's view says `person` only after. The hold
/// follows the lease's own state.
#[tokio::test]
async fn live_views_are_held_from_a_take_overs_start() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, mut played) = state.agents.insert_watched_desk("dev", "desk");
    let hub = played.hub.clone();
    done(&played, 1).await;
    let (_l, mut lc) = live(&hub, Egress::V).await;
    let (_l2, mut l2c) = live(&hub, Egress::Stills).await;
    let (p, mut pc) = watcher(&hub, Egress::V).await;
    settle(&hub).await;
    for id in still_asks(&mut played) {
        answer_still(&played, id, 1).await;
    }
    rung_key(&played, Rung::Watch, 2).await;
    for c in [&mut lc, &mut l2c, &mut pc] {
        c.take();
    }
    // An act is in progress: the take-over waits for it to stop.
    let act = agent.desk().expect("a desktop").acting().await;
    let (lease, viewer) = (agent.lease.clone(), p.viewer_id.clone());
    let op = tokio::spawn(async move { lease.take_over("dev", &viewer).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(agent.lease.view().state, LeaseState::Agent, "not announced");
    assert!(agent.lease.holds(&p.viewer_id), "and in force");
    // What the screen shows meanwhile is the person's.
    rung_au(&played, Rung::Watch, 3, Au::Ref).await;
    shape(&played).await;
    changed(&played, 3).await;
    tokio::time::sleep(super::video::STILL_EVERY).await;
    settle(&hub).await;
    for id in still_asks(&mut played) {
        answer_still(&played, id, 3).await;
    }
    assert_eq!(pictured(&lc.take()), [] as [u64; 0], "L");
    assert_eq!(pictured(&l2c.take()), [] as [u64; 0], "L2");
    assert!(v_of(&pc.take()).contains(&V::Frame(3, false)));
    drop(act);
    assert_eq!(op.await.unwrap().unwrap().state, LeaseState::Person);
    settle(&hub).await;
    assert_eq!(leases(&lc.take()), [(LeaseState::Person, Role::Viewer)]);

    // The same wait, and the take-over's caller goes away during it: the op still ends, announced
    // to every watcher.
    agent.lease.op(Op::HandBack, "dev").await;
    settle(&hub).await;
    lc.take();
    let act = agent.desk().expect("a desktop").acting().await;
    let cut = tokio::time::timeout(
        Duration::from_millis(50),
        agent.lease.take_over("dev", &p.viewer_id),
    )
    .await;
    assert!(cut.is_err(), "the take-over waits for the act");
    drop(act);
    let mut view = agent.lease.subscribe();
    tokio::time::timeout(
        Duration::from_secs(5),
        view.wait_for(|v| v.state == LeaseState::Person),
    )
    .await
    .expect("the take-over ends without its caller")
    .unwrap();
    settle(&hub).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    settle(&hub).await;
    let events = lc.take();
    assert_eq!(leases(&events), [(LeaseState::Person, Role::Viewer)]);
    assert_eq!(pictured(&events), [] as [u64; 0]);
}

/// A live view's slot goes with its connection however the hub learns of it: here
/// by a send that fails, before the connection's own `Detach`. And no `Resume` finds one.
#[tokio::test]
async fn a_live_views_slot_goes_when_a_send_finds_its_connection_gone() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (_agent, mut played) = state.agents.insert_watched_desk("dev", "desk");
    let hub = played.hub.clone();
    done(&played, 1).await;
    let (l, lc) = live(&hub, Egress::V).await;
    let (l2, mut l2c) = live(&hub, Egress::Stills).await;
    settle(&hub).await;
    for id in still_asks(&mut played) {
        answer_still(&played, id, 1).await;
    }
    assert!(hub.watching(&l.viewer_id).await.is_some());
    // An attached live view's slot isn't one to resume, by its own key or not.
    let (_c, link) = Conn::live("dev (live view)");
    let resumed = hub
        .resume(
            l2.viewer_id.clone(),
            "jkt".into(),
            0,
            Egress::Stills,
            None,
            link,
        )
        .await;
    assert_eq!(resumed.err(), Some("unknown_viewer"));
    assert!(!stills(&l2c.take()).is_empty(), "L2 goes on");
    drop(lc);
    shape(&played).await;
    assert!(
        hub.watching(&l.viewer_id).await.is_none(),
        "L's slot stayed"
    );
    assert!(hub.watching(&l2.viewer_id).await.is_some());
}
