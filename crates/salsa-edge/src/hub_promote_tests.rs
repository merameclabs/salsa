//! The promotion's hub tests: a joiner promotes a lean session whose host resets
//! in-channel, `salsa frame` starts at the `Epoch` it asks for, the joiner is owed a still of its
//! first picture, the opener's stream goes on, and the display processes stop a hold-down after
//! the last joiner left; a refused `Epoch`, display processes that don't start and a full frame
//! budget each leave the session lean. The hubs are real; their adapter and display processes are
//! played ([`super::testing`]).

use std::time::Duration;

use salsa_ipc::encode::ToEncode;
use salsa_ipc::frame::ToFrame;
use salsa_ipc::{FromAdapter, ToAdapter};
use salsa_proto::control::{CloseReason, Egress, Role};
use salsa_proto::display::{DisplayMessage as D, EpochReason};

use super::passthrough_tests::{batch, dev_state, display, frame, frame_done, start, video_stats};
use super::promote_hub::HOLD_DOWN;
use super::testing::{Conn, PlayedHub, promotable_desktop, settle};
use super::*;

/// What the hub sent `salsa frame`: each display batch, and how many other messages (stills
/// asked, queries, `Shutdown`).
fn to_frame(played: &mut PlayedHub) -> (Vec<Vec<Vec<u8>>>, Vec<ToFrame>) {
    let (mut displays, mut other) = (Vec::new(), Vec::new());
    while let Ok(m) = played.frame.as_mut().expect("played").try_recv() {
        match m {
            ToFrame::Display(b) => displays.push(b),
            m => other.push(m),
        }
    }
    (displays, other)
}

/// The `FrameEnd`s of the display stream a connection got.
fn frame_ends(events: &[ConnEvent]) -> Vec<u64> {
    super::passthrough_tests::desktop(events)
        .into_iter()
        .flat_map(|(batch, _)| batch)
        .filter(|(channel, _)| *channel == DISPLAY)
        .filter_map(|(_, m)| match D::decode(&m) {
            Ok(D::FrameEnd { frame }) => Some(frame),
            _ => None,
        })
        .collect()
}

/// The adapter's `NewEpoch`s and `RemoveViewer`s since the last call.
fn asked(played: &mut PlayedHub) -> (usize, Vec<String>) {
    let (mut epochs, mut removed) = (0, Vec::new());
    while let Ok(m) = played.adapter.try_recv() {
        match m {
            ToAdapter::NewEpoch => epochs += 1,
            ToAdapter::RemoveViewer { viewer_id } => removed.push(viewer_id),
            _ => {}
        }
    }
    (epochs, removed)
}

/// The host's in-channel reset: its `Epoch` and repaint, frame `n`.
pub(super) fn reset(n: u64) -> Vec<D> {
    let mut m = start();
    m[0] = D::Epoch {
        epoch: 2,
        reason: EpochReason::Reset,
    };
    m[4] = D::FrameBegin { frame: n };
    m[6] = D::FrameEnd { frame: n };
    m
}

pub(super) async fn epoch_answer(played: &PlayedHub, started: bool) {
    played
        .events
        .send(Event::Message(FromAdapter::EpochAnswer { started }))
        .await
        .unwrap();
    settle(&played.hub).await;
}

/// A joiner promotes the lean session: the display processes are asked for, the adapter is asked
/// for an `Epoch`, and `salsa frame` gets the stream from that `Epoch` on, nothing before it; the
/// session is `full` from there, the joiner is owed a still of `salsa frame`'s first picture, and
/// the opener's passthrough stream never paused. The joiner's leaving starts the hold-down; one
/// back within it stops it; once it runs out the joiner's slot goes and the display processes
/// stop, with no `Epoch`, and the session is lean again.
#[tokio::test(start_paused = true)]
async fn a_joiner_promotes_a_lean_session_and_its_leaving_demotes_it() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let (mut played, _controller) = promotable_desktop(state.audit.clone(), link, None).await;
    display(&played, &start()).await;
    assert!(
        attach_refused(&played.hub, Egress::V).is_none(),
        "the hub decides"
    );
    // One whose display stream `salsa frame` couldn't draw (its host's H.264, on a server with
    // no decoder for it) admits no joiner, whatever its host's `Epoch`s.
    let mut undrawn = played.hub.clone();
    undrawn.frame_draws = false;
    assert_eq!(attach_refused(&undrawn, Egress::V), Some("lean_session"));
    let v = video_stats(&mut played).await;
    assert_eq!(
        (v["class"].as_str(), v["promotion"]["state"].as_str()),
        (Some("lean"), Some("lean"))
    );
    assert_eq!(v["promotion"]["launched"], "class");
    assert!(v["frame_done"].is_null());
    asked(&mut played);

    // The join: a V viewer, and the promotion begins.
    let (mut joiner, link) = Conn::named("frank");
    let attach = played
        .hub
        .join("jkt".into(), link, Egress::Passthrough)
        .await
        .expect("admitted");
    assert_eq!(attach.role, Role::Viewer);
    settle(&played.hub).await;
    assert_eq!(asked(&mut played).0, 1, "the adapter is asked for an Epoch");
    let v = video_stats(&mut played).await;
    assert_eq!(v["promotion"]["state"], "epoch");
    assert_eq!(v["class"], "lean", "not full before its Epoch");

    // Before the Epoch, salsa frame gets nothing; from it, all.
    display(&played, &frame(2)).await;
    assert!(
        to_frame(&mut played).0.is_empty(),
        "nothing before the Epoch"
    );
    let mut both = frame(3);
    both.extend(reset(4));
    played
        .events
        .send(Event::Message(FromAdapter::Display(batch(&both))))
        .await
        .unwrap();
    epoch_answer(&played, true).await;
    let (displays, _) = to_frame(&mut played);
    assert_eq!(displays.len(), 1);
    assert_eq!(
        D::decode(&displays[0][0]).unwrap(),
        reset(4)[0],
        "from the Epoch"
    );
    assert_eq!(displays[0].len(), reset(4).len());
    let v = video_stats(&mut played).await;
    assert_eq!(v["class"], "full");
    assert_eq!(v["promotion"]["state"], "full");
    assert_eq!(v["promotion"]["promotions"], 1);
    assert_eq!(
        v["viewers"]["passthrough"], 1,
        "the opener stays on passthrough"
    );
    assert_eq!(v["viewers"]["v"], 1);
    // The opener got every frame, the reset's included.
    let frames: Vec<u64> = frame_ends(&opener.take());
    assert_eq!(frames, [1, 2, 3, 4]);

    // salsa frame's first picture: a still for the joiner, asked of it.
    frame_done(&played, 4).await;
    tokio::time::sleep(Duration::from_millis(10)).await;
    settle(&played.hub).await;
    let (_, other) = to_frame(&mut played);
    assert!(
        other.iter().any(|m| matches!(m, ToFrame::Still { .. })),
        "{other:?}"
    );
    joiner.take();

    // The joiner drops: the hold-down. Back within it: none.
    played
        .hub
        .send(Cmd::Detach {
            viewer_id: attach.viewer_id.clone(),
            generation: attach.generation,
        })
        .await;
    settle(&played.hub).await;
    assert_eq!(
        video_stats(&mut played).await["promotion"]["hold_down"],
        true
    );
    tokio::time::sleep(HOLD_DOWN / 2).await;
    let (_back, link) = Conn::new();
    let (resumed, _) = played
        .hub
        .resume(
            attach.viewer_id.clone(),
            "jkt".into(),
            0,
            Egress::V,
            None,
            link,
        )
        .await
        .expect("the joiner resumes");
    assert_eq!(resumed.role, Role::Viewer);
    tokio::time::sleep(HOLD_DOWN).await;
    settle(&played.hub).await;
    assert_eq!(
        video_stats(&mut played).await["class"],
        "full",
        "it came back"
    );

    // It goes for good: after the hold-down, its slot goes and the display stops, no Epoch.
    played
        .hub
        .send(Cmd::Close {
            viewer_id: attach.viewer_id.clone(),
            generation: resumed.generation,
        })
        .await;
    settle(&played.hub).await;
    to_frame(&mut played);
    played.encoded();
    asked(&mut played);
    tokio::time::sleep(HOLD_DOWN + Duration::from_millis(100)).await;
    settle(&played.hub).await;
    let (_, other) = to_frame(&mut played);
    assert!(other.contains(&ToFrame::Shutdown), "{other:?}");
    assert!(played.encoded().contains(&ToEncode::Shutdown));
    let (epochs, _) = asked(&mut played);
    assert_eq!(epochs, 0, "no Epoch at a demotion");
    let v = video_stats(&mut played).await;
    assert_eq!(v["class"], "lean");
    assert_eq!(v["promotion"]["demotions"], 1);
    assert!(v["frame_done"].is_null());
    // The opener's stream goes on, and salsa frame gets no more.
    opener.take();
    display(&played, &frame(5)).await;
    assert_eq!(frame_ends(&opener.take()), [5]);
    assert!(to_frame(&mut played).0.is_empty());
}

/// A promotion that fails leaves the session lean: display processes that don't start, or a host
/// that refuses the `Epoch` (its joiner hears `Closed{display_failed}`, and later joins are refused
/// `lean_session`, saying why); a full frame budget refuses the join `at_capacity`.
#[tokio::test(start_paused = true)]
async fn a_failed_promotion_leaves_the_session_lean() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let closed = |events: &[ConnEvent]| {
        events.iter().find_map(|e| match e {
            ConnEvent::Closed(c) => Some(c.reason),
            _ => None,
        })
    };

    // The host refuses the Epoch.
    let (_opener, link) = Conn::new();
    let (mut played, _) = promotable_desktop(state.audit.clone(), link, None).await;
    display(&played, &start()).await;
    let (mut joiner, link) = Conn::new();
    played
        .hub
        .join("jkt".into(), link, Egress::V)
        .await
        .expect("admitted");
    settle(&played.hub).await;
    epoch_answer(&played, false).await;
    assert_eq!(closed(&joiner.take()), Some(CloseReason::DisplayFailed));
    let (_, other) = to_frame(&mut played);
    assert!(other.contains(&ToFrame::Shutdown));
    let v = video_stats(&mut played).await;
    assert_eq!(v["promotion"]["state"], "lean");
    assert_eq!(v["viewers"]["v"], 0);
    let (_, link) = Conn::new();
    let refused = played
        .hub
        .join("jkt".into(), link, Egress::V)
        .await
        .unwrap_err();
    assert_eq!(refused, promote_hub::Refused::lean());

    // The display processes don't start: the second promotion finds none to play.
    let (_opener, link) = Conn::new();
    let (mut played, _) = promotable_desktop(state.audit.clone(), link, None).await;
    display(&played, &start()).await;
    for round in 0..2 {
        let (mut joiner, link) = Conn::new();
        let attach = played
            .hub
            .join("jkt".into(), link, Egress::V)
            .await
            .expect("admitted");
        settle(&played.hub).await;
        if round == 0 {
            display(&played, &reset(2)).await;
            epoch_answer(&played, true).await;
            assert_eq!(closed(&joiner.take()), None);
            assert_eq!(video_stats(&mut played).await["promotion"]["state"], "full");
            played
                .hub
                .send(Cmd::Close {
                    viewer_id: attach.viewer_id,
                    generation: attach.generation,
                })
                .await;
            tokio::time::sleep(HOLD_DOWN + Duration::from_millis(100)).await;
            settle(&played.hub).await;
            assert_eq!(video_stats(&mut played).await["promotion"]["state"], "lean");
        } else {
            assert_eq!(closed(&joiner.take()), Some(CloseReason::DisplayFailed));
            assert_eq!(video_stats(&mut played).await["promotion"]["state"], "lean");
        }
    }

    // salsa frame dies while promoted: the joiner hears display_failed, the session is lean
    // again, and the opener's goes on; a stopped display's late failure is no one's.
    let (mut opener, link) = Conn::new();
    let (mut played, _) = promotable_desktop(state.audit.clone(), link, None).await;
    display(&played, &start()).await;
    let (mut joiner, link) = Conn::new();
    played
        .hub
        .join("jkt".into(), link, Egress::V)
        .await
        .expect("admitted");
    settle(&played.hub).await;
    display(&played, &reset(2)).await;
    epoch_answer(&played, true).await;
    assert_eq!(video_stats(&mut played).await["promotion"]["state"], "full");
    opener.take();
    for _ in 0..2 {
        played
            .events
            .send(Event::DisplayFailed {
                link: played.link,
                process: salsa_ipc::control::ProcessKind::Frame,
                detail: "it was killed".into(),
            })
            .await
            .unwrap();
        settle(&played.hub).await;
    }
    assert_eq!(closed(&joiner.take()), Some(CloseReason::DisplayFailed));
    let (_, other) = to_frame(&mut played);
    assert!(other.contains(&ToFrame::Shutdown));
    let v = video_stats(&mut played).await;
    assert_eq!(v["promotion"]["state"], "lean");
    assert_eq!(v["viewers"]["v"], 0);
    display(&played, &frame(3)).await;
    let events = opener.take();
    assert_eq!(closed(&events), None, "the opener's session goes on");
    assert_eq!(frame_ends(&events), [3]);

    // A full frame budget: refused at_capacity, and nothing asked.
    let ledger = crate::budget::Ledger::new(crate::config::Budget {
        desktops: 1,
        encode_units: 9,
        lean_launch: true,
    });
    let _taken = ledger.admit("someone").unwrap();
    let (_opener, link) = Conn::new();
    let (mut played, _) = promotable_desktop(state.audit.clone(), link, Some(ledger)).await;
    display(&played, &start()).await;
    asked(&mut played);
    let (_, link) = Conn::new();
    let refused = played
        .hub
        .join("jkt".into(), link, Egress::V)
        .await
        .unwrap_err();
    assert_eq!(refused.code, "at_capacity");
    assert!(
        refused
            .message
            .as_deref()
            .unwrap()
            .contains("[budget] desktops = 1"),
        "{refused:?}"
    );
    settle(&played.hub).await;
    assert_eq!(asked(&mut played).0, 0);
}

/// A `full` target's session launched lean for want of a place says so in its
/// stats; a joiner is refused `at_capacity` while every place is taken, and promotes it once one
/// has freed, taking it.
#[tokio::test(start_paused = true)]
async fn a_lean_launch_is_promoted_once_a_place_frees() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let ledger = crate::budget::Ledger::new(crate::config::Budget {
        desktops: 1,
        encode_units: 9,
        lean_launch: true,
    });
    let taken = ledger.admit("someone").unwrap();
    super::testing::LEAN_FOR_ROOM.with(|c| c.set(true));
    let (_opener, link) = Conn::new();
    let (mut played, _) = promotable_desktop(state.audit.clone(), link, Some(ledger.clone())).await;
    display(&played, &start()).await;
    asked(&mut played);
    let v = video_stats(&mut played).await;
    assert_eq!(v["class"], "lean");
    assert_eq!(v["promotion"]["launched"], "at_capacity");
    assert_eq!(v["promotion"]["state"], "lean");

    // Every place taken: refused at_capacity, nothing asked.
    let (_, link) = Conn::new();
    let refused = played
        .hub
        .join("jkt".into(), link, Egress::V)
        .await
        .unwrap_err();
    assert_eq!(refused.code, "at_capacity");
    settle(&played.hub).await;
    assert_eq!(asked(&mut played).0, 0);

    // The place frees: the next joiner promotes it, taking the place.
    drop(taken);
    assert_eq!(ledger.json()["desktops"]["used"], 0);
    let (_joiner, link) = Conn::new();
    played
        .hub
        .join("jkt".into(), link, Egress::V)
        .await
        .expect("admitted once a place freed");
    settle(&played.hub).await;
    assert_eq!(asked(&mut played).0, 1, "an Epoch asked for");
    display(&played, &reset(2)).await;
    epoch_answer(&played, true).await;
    let v = video_stats(&mut played).await;
    assert_eq!(v["class"], "full");
    assert_eq!(v["promotion"]["state"], "full");
    assert_eq!(v["promotion"]["launched"], "at_capacity");
    assert_eq!(ledger.json()["desktops"]["used"], 1);
}
