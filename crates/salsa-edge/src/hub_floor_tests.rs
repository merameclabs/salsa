//! The ack floor's hub tests: an agent's rdp desktop's ack floor. The hubs are real; their adapter and
//! display processes are played ([`super::testing`]).

use std::time::Duration;

use salsa_proto::control::Egress;

use super::passthrough_tests::{dev_state, frame_done, video_stats};
use super::primary_tests::done;
use super::testing::{ON_REQUESTS, PlayedHub, settle};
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

/// The `Paced`s the hub sent its vnc adapter since the last look.
fn paced(played: &mut PlayedHub) -> Vec<(bool, u32)> {
    std::iter::from_fn(|| played.adapter.try_recv().ok())
        .filter_map(|m| match m {
            ToAdapter::Paced { on, seq } => Some((on, seq)),
            _ => None,
        })
        .collect()
}

/// The adapter has caught up, with the frame `frame`.
async fn caught_up(played: &PlayedHub, seq: u32, frame: u64) {
    played
        .events
        .send(Event::Message(FromAdapter::CaughtUp { seq, frame }))
        .await
        .unwrap();
    settle(&played.hub).await;
}

/// A vnc desktop's floor is on its adapter's requests: they are held while no one watches and no
/// call is in progress, and let go at once by a call or a watcher. A call waits until the frame its
/// adapter caught up with is composed, and no longer than 300 ms for an adapter that says nothing.
#[tokio::test(start_paused = true)]
async fn an_unwatched_vnc_desktop_s_requests_are_held_and_a_call_catches_up() {
    ON_REQUESTS.with(|r| r.set(true));
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (_agent, mut played) =
        state
            .agents
            .insert_watched_desk_floor("dev", "desk", off(), Some(true));
    ON_REQUESTS.with(|r| r.set(false));
    let rate = played.agent.as_ref().unwrap().screen.full_rate.clone();
    frame_done(&played, 1).await;
    assert_eq!(paced(&mut played), [(true, 0)]);
    let stats = video_stats(&mut played).await;
    assert_eq!(stats["pacing"], "floor");

    // A call: the requests go, and it goes on with the frame they brought, composed.
    let asked = rate.clone();
    let call = tokio::spawn(async move { asked.current().await });
    settle(&played.hub).await;
    assert_eq!(paced(&mut played), [(false, 1)]);
    // An answer to an older one says nothing, nor does a frame that isn't composed yet.
    caught_up(&played, 0, 1).await;
    caught_up(&played, 1, 3).await;
    frame_done(&played, 2).await;
    assert!(!call.is_finished());
    let before = Instant::now();
    frame_done(&played, 3).await;
    let hold = call.await.unwrap().expect("it held full rate");
    assert!(before.elapsed() < Duration::from_millis(50));
    // Another call meanwhile has nothing to wait for.
    assert!(rate.current().await.is_none());
    drop(hold);
    settle(&played.hub).await;
    assert_eq!(paced(&mut played), [(true, 2)]);

    // An adapter that says nothing holds a call 300 ms at most.
    let before = Instant::now();
    let hold = rate.current().await;
    assert!(hold.is_some());
    assert_eq!(before.elapsed(), Duration::from_millis(300));
    drop(hold);
    settle(&played.hub).await;
    paced(&mut played);

    // A watcher: full rate at once, until it leaves.
    let (attach, _conn) = join(&played.hub, Egress::Rects).await;
    settle(&played.hub).await;
    assert_eq!(
        paced(&mut played).iter().map(|p| p.0).collect::<Vec<_>>(),
        [false]
    );
    played
        .hub
        .send(Cmd::Close {
            viewer_id: attach.viewer_id.clone(),
            generation: attach.generation,
        })
        .await;
    settle(&played.hub).await;
    assert_eq!(
        paced(&mut played).iter().map(|p| p.0).collect::<Vec<_>>(),
        [true]
    );
}

/// A look at a vnc desktop asks its adapter whether the server still answers, one question at a
/// time; an rdp one is asked nothing.
#[tokio::test(start_paused = true)]
async fn a_look_asks_a_vnc_desktop_whether_it_answers() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let asked = |played: &mut PlayedHub| {
        std::iter::from_fn(|| played.adapter.try_recv().ok())
            .filter_map(|m| match m {
                ToAdapter::Alive { seq } => Some(seq),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let (_agent, mut played) =
        state
            .agents
            .insert_watched_desk_floor("dev", "desk", off(), Some(true));
    let alive = played.agent.as_ref().unwrap().screen.alive.clone();
    assert_eq!(alive.look().await, None);
    assert_eq!(alive.look().await, None);
    settle(&played.hub).await;
    assert_eq!(asked(&mut played), [1]);
    // It doesn't answer: a look past ten seconds waits three, and says so.
    tokio::time::advance(Duration::from_secs(10)).await;
    assert!(alive.look().await.unwrap() >= Duration::from_secs(13));
    assert_eq!(asked(&mut played), [0u32; 0]);
    played
        .events
        .send(Event::Message(FromAdapter::Alive { seq: 1 }))
        .await
        .unwrap();
    settle(&played.hub).await;
    assert_eq!(alive.look().await, None);
    settle(&played.hub).await;
    assert_eq!(asked(&mut played), [2]);
}

/// Under `agent_rate = "full_rate"` a vnc adapter is told of no floor, and no call waits.
#[tokio::test(start_paused = true)]
async fn full_rate_recording_holds_no_vnc_request() {
    ON_REQUESTS.with(|r| r.set(true));
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (_agent, mut played) =
        state
            .agents
            .insert_watched_desk_floor("dev", "desk", off(), Some(false));
    ON_REQUESTS.with(|r| r.set(false));
    let rate = played.agent.as_ref().unwrap().screen.full_rate.clone();
    frame_done(&played, 1).await;
    assert!(rate.current().await.is_none());
    settle(&played.hub).await;
    assert_eq!(paced(&mut played), []);
}

/// Something in one place changed, `frame` says.
async fn moved(played: &PlayedHub, frame: u64) {
    played
        .events
        .send(Event::Frame(FromFrame::Done {
            frame,
            width: 1024,
            height: 768,
            changed: vec![0b1000],
            refining: 0,
            blank: false,
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
}

/// What moves under the floor is looked at closely, on its own, with no call: a vnc desktop's adapter
/// is told the floor again, which has its next two requests go at once; an rdp one's next two
/// acks go at once. At full rate none is needed.
#[tokio::test(start_paused = true)]
async fn what_moves_under_the_floor_is_looked_at_closely() {
    for vnc in [true, false] {
        ON_REQUESTS.with(|r| r.set(vnc));
        let dir = tempfile::tempdir().unwrap();
        let state = dev_state(dir.path()).await;
        let (_agent, mut played) =
            state
                .agents
                .insert_watched_desk_floor("dev", "desk", off(), Some(true));
        ON_REQUESTS.with(|r| r.set(false));
        let screen = played.agent.as_ref().unwrap().screen.clone();
        frame_done(&played, 10).await;
        let hz = || screen.active_regions(Instant::now()).first().map(|r| r.hz);
        if vnc {
            assert_eq!(paced(&mut played), [(true, 0)]);
            moved(&played, 11).await;
            advance(&played, 500).await;
            assert_eq!(paced(&mut played), []);
            moved(&played, 12).await;
            assert_eq!(paced(&mut played), [(true, 1)]);
            for n in 13..=14 {
                advance(&played, 50).await;
                moved(&played, n).await;
            }
            assert_eq!(paced(&mut played), []);
        } else {
            assert_eq!(done(&mut played), [1]);
            moved(&played, 11).await;
            advance(&played, 500).await;
            assert_eq!(done(&mut played), [2]);
            moved(&played, 12).await;
            assert_eq!(done(&mut played), [4], "two at once");
            for n in 13..=14 {
                advance(&played, 50).await;
                moved(&played, n).await;
            }
            assert_eq!(done(&mut played), [] as [u64; 0]);
            advance(&played, 400).await;
            assert_eq!(done(&mut played), [5], "and the floor again");
        }
        assert_eq!(hz(), Some(20.0));

        let hold = screen.full_rate.hold();
        settle(&played.hub).await;
        advance(&played, 11_000).await;
        for n in 16..20 {
            advance(&played, 500).await;
            moved(&played, n).await;
        }
        assert!(!paced(&mut played).iter().any(|p| p.0));
        drop(hold);
    }
}
