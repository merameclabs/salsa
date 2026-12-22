//! The ack floor's hub tests: an agent's rdp desktop's ack floor. The hubs are real; their adapter and
//! display processes are played ([`super::testing`]).

use std::time::Duration;

use salsa_proto::control::Egress;

use super::passthrough_tests::{dev_state, frame_done, video_stats};
use super::primary_tests::done;
use super::testing::{PlayedHub, settle};
use super::watch_tests::join;
use super::*;

fn off() -> ClipboardPolicy {
    ClipboardPolicy::from_mode("off").expect("off is a mode")
}

/// The time moves on by `ms`, and the hub has run.
async fn advance(played: &PlayedHub, ms: u64) {
    tokio::time::advance(Duration::from_millis(ms)).await;
    settle(&played.hub).await;
}

/// Unwatched, with no call in progress, the hub acks one frame every 500 ms, the one after the
/// last it acked; a call's hold acks every frame composed at once, and full rate holds until it
/// lets go; a watcher's attach does the same until it leaves. The stats say which.
#[tokio::test(start_paused = true)]
async fn an_unwatched_agent_desktop_acks_one_frame_every_500_ms() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (_agent, mut played) =
        state
            .agents
            .insert_watched_desk_floor("dev", "desk", off(), Some(true));
    let screen = played
        .agent
        .as_ref()
        .expect("an agent's hub")
        .screen
        .clone();
    frame_done(&played, 10).await;
    assert_eq!(done(&mut played), [1], "the first at once");
    advance(&played, 499).await;
    assert_eq!(done(&mut played), [] as [u64; 0]);
    advance(&played, 1).await;
    assert_eq!(done(&mut played), [2]);
    advance(&played, 500).await;
    assert_eq!(done(&mut played), [3]);
    // (The stats' wait lets the paused clock run on: the floor's acks go meanwhile, in order.)
    let stats = video_stats(&mut played).await;
    assert_eq!(stats["pacing"], "floor");
    assert_eq!(stats["floor"]["paced"], true);
    assert_eq!(stats["floor"]["held"], false);
    assert!(stats["floor"]["acks"].as_u64() >= Some(3), "{stats}");
    let meanwhile = done(&mut played);
    assert!(
        meanwhile.iter().copied().eq(4..4 + meanwhile.len() as u64),
        "{meanwhile:?}"
    );

    // An act's hold: every frame composed, at once, and each new one as it comes.
    let hold = screen.full_rate.hold();
    settle(&played.hub).await;
    assert_eq!(done(&mut played), [10]);
    frame_done(&played, 12).await;
    assert_eq!(done(&mut played), [12]);
    assert_eq!(video_stats(&mut played).await["pacing"], "frame");
    // Let go: the floor again, at most one frame per 500 ms.
    drop(hold);
    frame_done(&played, 15).await;
    assert_eq!(done(&mut played), [13]);
    advance(&played, 250).await;
    assert_eq!(done(&mut played), [] as [u64; 0]);
    // A hold that lasts until a time (an act that takes no screen).
    screen
        .full_rate
        .hold()
        .until(tokio::time::Instant::now() + Duration::from_millis(1000));
    settle(&played.hub).await;
    assert_eq!(done(&mut played), [15]);
    frame_done(&played, 16).await;
    assert_eq!(done(&mut played), [16]);
    advance(&played, 1000).await;
    frame_done(&played, 18).await;
    assert_eq!(done(&mut played), [17], "the floor once it lapsed");

    // A watcher: full rate while it is connected.
    let (attach, _conn) = join(&played.hub, Egress::Rects).await;
    settle(&played.hub).await;
    assert_eq!(done(&mut played), [18]);
    frame_done(&played, 20).await;
    assert_eq!(done(&mut played), [20]);
    played
        .hub
        .send(Cmd::Close {
            viewer_id: attach.viewer_id.clone(),
            generation: attach.generation,
        })
        .await;
    settle(&played.hub).await;
    advance(&played, 500).await;
    frame_done(&played, 23).await;
    assert_eq!(done(&mut played), [21], "the floor once it left");
}

/// Under `agent_rate = "full_rate"` the floor never applies: every frame is acked as `salsa
/// frame` composes it.
#[tokio::test(start_paused = true)]
async fn full_rate_recording_acks_every_frame() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (_agent, mut played) =
        state
            .agents
            .insert_watched_desk_floor("dev", "desk", off(), Some(false));
    frame_done(&played, 10).await;
    assert_eq!(done(&mut played), [10]);
    frame_done(&played, 11).await;
    assert_eq!(done(&mut played), [11]);
    let stats = video_stats(&mut played).await;
    assert_eq!(stats["pacing"], "frame");
    assert_eq!(stats["floor"]["paced"], false);
}
