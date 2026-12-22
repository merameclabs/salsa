//! The lean primary's hub tests: a lean primary whose host resets in-channel starts its
//! stream again at an `Epoch` of its own after a lost picture or a resume that can't continue, and
//! a Video one gets an `Epoch` when it is back from away; a host that makes none ends the session
//! `display_lost`. The hubs are real; their adapter is played ([`super::testing`]).

use std::time::Duration;

use salsa_ipc::{GfxProfile, ToAdapter};
use salsa_proto::control::{CloseReason, Egress};

use super::passthrough_tests::{dev_state, display, frame, presented, start, video_stats};
use super::primary_tests::{
    ch16, closed_reasons, detach, done, encoded, ended, lost, resume, take, visibility,
};
use super::promote_tests::{epoch_answer, reset};
use super::testing::{Conn, PROFILE, PlayedHub, promotable_desktop, settle};
use super::*;

/// What the hub sent the adapter since the last call, in order: `NewEpoch`, `SuppressOutput`s;
/// the rest (the acks) left out.
fn asked(played: &mut PlayedHub) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(m) = played.adapter.try_recv() {
        match m {
            ToAdapter::NewEpoch => out.push("epoch".to_owned()),
            ToAdapter::SuppressOutput { suppress } => out.push(format!("suppress {suppress}")),
            _ => {}
        }
    }
    out
}

/// A lean session whose host resets in-channel, opened over passthrough, its first frame shown.
async fn opened(audit: Arc<crate::audit::Audit>) -> (PlayedHub, String, Conn) {
    let (mut conn, link) = Conn::new();
    let (mut played, controller) = promotable_desktop(audit, link, None).await;
    display(&played, &start()).await;
    take(&mut conn);
    presented(&played.hub, &controller, 1, 1).await;
    asked(&mut played);
    (played, controller, conn)
}

/// A lost picture: the adapter is asked for an `Epoch` (once, while one waits for its answer);
/// nothing of the stream reaches the page before it, and its frames are acked all the same; the
/// stream starts again at that `Epoch`, as message 1, which a resume then continues.
#[tokio::test(start_paused = true)]
async fn a_lean_primary_s_lost_picture_comes_back_at_an_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, controller, mut conn) = opened(state.audit.clone()).await;
    let hub = played.hub.clone();
    lost(&hub, &controller, 1).await;
    assert_eq!(asked(&mut played), ["epoch"]);
    display(&played, &frame(2)).await;
    assert!(
        ch16(&take(&mut conn)).is_empty(),
        "nothing before the Epoch"
    );
    assert_eq!(done(&mut played).last(), Some(&2), "its frames acked");
    lost(&hub, &controller, 1).await;
    assert!(
        asked(&mut played).is_empty(),
        "one NewEpoch waits for its answer"
    );
    // The host's reset: the stream again, from its Epoch.
    display(&played, &reset(3)).await;
    assert_eq!(ch16(&take(&mut conn)), encoded(&reset(3)));
    epoch_answer(&played, true).await;
    assert!(asked(&mut played).is_empty());
    let v = video_stats(&mut played).await;
    assert_eq!(v["primary"]["buffer"]["messages"], 7, "a new stream: {v}");
    assert_eq!(v["epochs"]["forced"], 1);
    // A resume continues it, counted from that Epoch.
    detach(&hub, &controller, 1).await;
    let (answer, _new) = resume(&hub, &controller, Egress::Passthrough, Some(7)).await;
    assert_eq!(answer.unwrap().1, Some(7));
}

/// An `Epoch` that came before the primary waited for one: the answer to its `NewEpoch` asks
/// again.
#[tokio::test(start_paused = true)]
async fn a_lean_primary_asks_again_when_the_epoch_came_before_it_waited() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, controller, mut conn) = opened(state.audit.clone()).await;
    let hub = played.hub.clone();
    lost(&hub, &controller, 1).await;
    assert_eq!(asked(&mut played), ["epoch"]);
    display(&played, &reset(2)).await;
    // Lost again, between the Epoch and its answer.
    lost(&hub, &controller, 1).await;
    assert!(asked(&mut played).is_empty());
    epoch_answer(&played, true).await;
    assert_eq!(asked(&mut played), ["epoch"]);
    take(&mut conn);
    display(&played, &frame(3)).await;
    assert!(ch16(&take(&mut conn)).is_empty());
    let mut again = reset(4);
    again[0] = salsa_proto::display::DisplayMessage::Epoch {
        epoch: 3,
        reason: salsa_proto::display::EpochReason::Reset,
    };
    display(&played, &again).await;
    assert_eq!(ch16(&take(&mut conn)), encoded(&again));
}

/// A host that refuses the `Epoch`, or doesn't answer in 10 s, ends the session `display_lost`,
/// audited.
#[tokio::test(start_paused = true)]
async fn a_lean_primary_whose_host_makes_no_epoch_ends_display_lost() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    for refuses in [true, false] {
        let (mut played, controller, mut conn) = opened(state.audit.clone()).await;
        let hub = played.hub.clone();
        lost(&hub, &controller, 1).await;
        assert_eq!(asked(&mut played), ["epoch"]);
        if refuses {
            epoch_answer(&played, false).await;
        } else {
            tokio::time::advance(crate::epochs::ANSWER_TIMEOUT + Duration::from_secs(1)).await;
            settle(&hub).await;
        }
        let closed = conn.take().into_iter().find_map(|e| match e {
            ConnEvent::Closed(c) => Some(c.reason),
            _ => None,
        });
        assert_eq!(closed, Some(CloseReason::DisplayLost), "refuses {refuses}");
        ended(&hub).await;
        let reasons = closed_reasons(&state).await;
        assert_eq!(reasons.last().map(String::as_str), Some("display_lost"));
    }
}

/// Detached past the replay bound, the lean primary lapses: its buffer goes, the target stops
/// drawing, and its frames are acked. Its resume can't continue: it is answered without a
/// `display_seq`, the target draws again before the `Epoch` is asked for, and the stream starts
/// again there; one that asks for V is still refused `lean_session`, and one without a
/// `display_seq` (a page without its picture) comes back the same way.
#[tokio::test(start_paused = true)]
async fn a_lean_primary_s_resume_past_the_bound_comes_back_at_an_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, controller, _old) = opened(state.audit.clone()).await;
    let hub = played.hub.clone();
    detach(&hub, &controller, 1).await;
    display(&played, &frame(2)).await;
    assert_eq!(video_stats(&mut played).await["primary"]["lapsed"], false);
    tokio::time::advance(Duration::from_secs(31)).await;
    settle(&hub).await;
    assert_eq!(asked(&mut played), ["suppress true"]);
    let v = video_stats(&mut played).await;
    assert_eq!(v["primary"]["lapsed"], true, "{v}");
    assert_eq!(v["primary"]["buffer"]["messages"], 0);
    display(&played, &frame(3)).await;
    assert_eq!(
        done(&mut played).last(),
        Some(&3),
        "a lapsed primary's frames acked"
    );
    let (answer, _) = resume(&hub, &controller, Egress::V, Some(10)).await;
    assert_eq!(answer.unwrap_err(), "lean_session");
    let (answer, mut new) = resume(&hub, &controller, Egress::Passthrough, Some(10)).await;
    let (attach, seq) = answer.unwrap();
    assert_eq!(seq, None, "past the bound: the stream starts again");
    assert_eq!(asked(&mut played), ["suppress false", "epoch"]);
    display(&played, &frame(4)).await;
    assert!(ch16(&take(&mut new)).is_empty());
    assert_eq!(done(&mut played).last(), Some(&4));
    display(&played, &reset(5)).await;
    assert_eq!(ch16(&take(&mut new)), encoded(&reset(5)));
    epoch_answer(&played, true).await;
    assert_eq!(video_stats(&mut played).await["primary"]["lapsed"], false);
    // Without a display_seq: the same.
    detach(&hub, &controller, attach.generation).await;
    let (answer, _new) = resume(&hub, &controller, Egress::Passthrough, None).await;
    assert_eq!(answer.unwrap().1, None);
    assert_eq!(asked(&mut played), ["epoch"]);
}

/// A Video session's lean primary back from away (its `Visibility`, or a resume that continues)
/// draws again from an `Epoch`, its stream numbered on; a Text one's goes on as it was.
#[tokio::test(start_paused = true)]
async fn a_lean_video_primary_back_from_away_gets_an_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    // Text: no Epoch.
    let (mut played, controller, _conn) = opened(state.audit.clone()).await;
    let hub = played.hub.clone();
    visibility(&hub, &controller, 1, Visibility::Away).await;
    visibility(&hub, &controller, 1, Visibility::Visible).await;
    assert_eq!(asked(&mut played), ["suppress true", "suppress false"]);

    PROFILE.with(|p| p.set(Some(GfxProfile::Video)));
    let (mut played, controller, mut conn) = opened(state.audit.clone()).await;
    let hub = played.hub.clone();
    visibility(&hub, &controller, 1, Visibility::Away).await;
    visibility(&hub, &controller, 1, Visibility::Visible).await;
    assert_eq!(
        asked(&mut played),
        ["suppress true", "suppress false", "epoch"]
    );
    display(&played, &frame(2)).await;
    assert!(ch16(&take(&mut conn)).is_empty());
    display(&played, &reset(3)).await;
    assert_eq!(ch16(&take(&mut conn)), encoded(&reset(3)));
    epoch_answer(&played, true).await;
    // The stream goes on: start's 7 messages, then the reset's 7.
    detach(&hub, &controller, 1).await;
    let (answer, _new) = resume(&hub, &controller, Egress::Passthrough, Some(14)).await;
    let (attach, seq) = answer.unwrap();
    assert_eq!(seq, Some(14));
    assert!(asked(&mut played).is_empty(), "not away");
    // Away, then a resume that continues: an Epoch.
    visibility(&hub, &controller, attach.generation, Visibility::Away).await;
    detach(&hub, &controller, attach.generation).await;
    asked(&mut played);
    let (answer, _new) = resume(&hub, &controller, Egress::Passthrough, Some(14)).await;
    assert_eq!(answer.unwrap().1, Some(14));
    assert_eq!(asked(&mut played), ["suppress false", "epoch"]);
    PROFILE.with(|p| p.set(None));
}
