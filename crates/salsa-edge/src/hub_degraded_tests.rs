//! The degraded-link hub tests: a `full` primary whose link holds its
//! acks for 3 s after the shaping goes to V, and comes back at an `Epoch` once the link has been
//! healthy for 30 s; a deficit that breaks, a decode backlog, or a stream the link's V can't carry
//! keeps it where it is. The hubs are real; their adapter and display processes are played
//! ([`super::testing`]).

use std::time::Duration;

use salsa_ipc::ToAdapter;
use salsa_proto::control::Egress;
use salsa_proto::display::{CODEC_PROGRESSIVE, Codec, DisplayMessage as D, EpochReason};

use super::passthrough_tests::{dev_state, display, frame, presented, start, video_stats};
use super::primary_tests::{ch16, ch17, encode_key, received, sent, take};
use super::testing::{Conn, PlayedHub, rdp_desktop_with, settle};
use super::*;

/// A full session of a host that resets in-channel, its opener over passthrough with frame 1
/// received and presented: the hub, the opener's id, its connection and `salsa frame`'s relay.
async fn opened(
    state: &crate::AppState,
) -> (
    PlayedHub,
    String,
    Conn,
    mpsc::UnboundedReceiver<salsa_ipc::frame::ToFrame>,
) {
    let (mut conn, link) = Conn::new();
    let (played, controller, relay) = rdp_desktop_with(
        state.audit.clone(),
        false,
        Egress::Passthrough,
        link,
        Duration::from_secs(60),
        Vec::new(),
        crate::epochs::RdpEpochs::InChannel,
    )
    .await;
    display(&played, &start()).await;
    composed(&played, 1).await;
    take(&mut conn);
    received(&played.hub, &controller, 1, 1).await;
    presented(&played.hub, &controller, 1, 1).await;
    (played, controller, conn, relay.expect("a full session"))
}

/// The host draws frames `from..` one every 100 ms for `ms`, each taken by the transport and none
/// received: a link that holds them. The next frame's number, and how many of them went to the
/// primary on channel 16.
///
/// The dev stats aren't read while a deficit counts: their query waits on the played display
/// processes, and the paused clock jumps to the hub's next wake meanwhile.
async fn starved(
    played: &mut PlayedHub,
    conn: &mut Conn,
    relay: &mut mpsc::UnboundedReceiver<salsa_ipc::frame::ToFrame>,
    from: u64,
    ms: u64,
) -> (u64, usize) {
    let (mut n, mut passed) = (from, 0);
    for _ in 0..ms / 100 {
        display(played, &frame(n)).await;
        if !ch16(&take(conn)).is_empty() {
            passed += 1;
        }
        kept_up(played, relay, n).await;
        sent(played);
        tokio::time::advance(Duration::from_millis(100)).await;
        settle(&played.hub).await;
        n += 1;
    }
    (n, passed)
}

/// `salsa frame` takes what it was sent and keeps up, composing the frames up to `n` and
/// answering a still asked of it: these tests are the link's, and one a second behind would be
/// detached (D6).
async fn kept_up(
    played: &PlayedHub,
    relay: &mut mpsc::UnboundedReceiver<salsa_ipc::frame::ToFrame>,
    n: u64,
) {
    let mut stills = Vec::new();
    while let Ok(m) = relay.try_recv() {
        if let salsa_ipc::frame::ToFrame::Still { id } = m {
            stills.push(id);
        }
    }
    composed(played, n).await;
    // The masking still of a primary sent to V.
    for id in stills {
        super::video_tests::answer_still(played, id, n).await;
    }
}

/// `salsa frame` composed the frames up to `n`, of the 64 × 64 desktop the rungs encode.
pub(super) async fn composed(played: &PlayedHub, n: u64) {
    let done = salsa_ipc::frame::FromFrame::Done {
        frame: n,
        width: 64,
        height: 64,
        changed: Vec::new(),
        refining: 0,
        blank: false,
    };
    played.events.send(Event::Frame(done)).await.unwrap();
    settle(&played.hub).await;
}

/// `secs` seconds with no event and no command: only the hub's own wakes run.
async fn idle(secs: u64) {
    for _ in 0..secs * 10 {
        tokio::time::advance(Duration::from_millis(100)).await;
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }
}

fn new_epochs(played: &mut PlayedHub) -> usize {
    sent(played)
        .2
        .iter()
        .filter(|m| matches!(m, ToAdapter::NewEpoch))
        .count()
}

/// The host's in-channel reset as epoch `n`, and frame `f`.
pub(super) fn reset_epoch(n: u64, f: u64) -> Vec<D> {
    let mut out = vec![
        D::Epoch {
            epoch: n,
            reason: EpochReason::Reset,
        },
        D::Layout {
            width: 64,
            height: 64,
        },
        D::CreateSurface {
            surface: 1,
            width: 64,
            height: 64,
        },
        D::MapSurfaceToOutput {
            surface: 1,
            x: 0,
            y: 0,
        },
    ];
    out.extend(frame(f));
    out
}

/// A link that holds the primary's frames for 3 s sends it to V: its cursor and position, then
/// the native rung's `VideoConfig` and key frame, and no channel 16 from there. The stats say so.
/// After 30 s of a healthy link, a forced `Epoch` brings it back to passthrough.
#[tokio::test(start_paused = true)]
async fn a_link_short_for_three_seconds_sends_the_primary_to_v_and_back() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, _controller, mut conn, mut relay) = opened(&state).await;

    // 2.5 s of a starved link: still passthrough.
    let (n, passed) = starved(&mut played, &mut conn, &mut relay, 2, 2500).await;
    assert_eq!(passed, 25);

    // Past 3 s: V.
    let (n, passed) = starved(&mut played, &mut conn, &mut relay, n, 1000).await;
    assert!(passed < 10, "{passed}");
    let video = video_stats(&mut played).await;
    assert_eq!(video["viewers"]["v"], 1, "{video}");
    assert_eq!(video["viewers"]["passthrough"], 0);
    assert_eq!(video["primary"], serde_json::Value::Null);
    assert_eq!(video["degraded"]["count"], 1);
    assert!(video["degraded"]["since_ms"].is_u64(), "{video}");
    take(&mut conn);
    encode_key(&played, 1).await;
    let events = take(&mut conn);
    assert_eq!(ch17(&events).len(), 2, "the VideoConfig and key frame");
    display(&played, &frame(n)).await;
    kept_up(&played, &mut relay, n).await;
    assert!(ch16(&take(&mut conn)).is_empty(), "no channel 16 on V");

    // The link is healthy (the rate control shows no queue, and the stream's few bytes are far
    // under its target): no return before 30 s of it. The screen is still and nothing asks the
    // hub anything: it looks at the link on its own.
    sent(&mut played);
    idle(28).await;
    assert_eq!(new_epochs(&mut played), 0, "within the hysteresis");
    let video = video_stats(&mut played).await;
    assert_eq!(video["epochs"]["returning"], false);
    let healthy = video["degraded"]["healthy_ms"].as_u64().unwrap();
    assert!((27_000..30_000).contains(&healthy), "{video}");
    tokio::time::advance(Duration::from_secs(3)).await;
    settle(&played.hub).await;
    assert_eq!(
        new_epochs(&mut played),
        1,
        "a forced Epoch once healthy for 30 s"
    );

    // The host resets: passthrough again, from the Epoch on; the adapter's answer follows it.
    display(&played, &reset_epoch(2, n + 1)).await;
    super::promote_tests::epoch_answer(&played, true).await;
    assert_eq!(
        ch16(&take(&mut conn)),
        super::primary_tests::encoded(&reset_epoch(2, n + 1))
    );
    let video = video_stats(&mut played).await;
    assert_eq!(video["viewers"]["passthrough"], 1, "{video}");
    assert_eq!(video["degraded"]["count"], 1);
    assert!(video["degraded"]["since_ms"].is_null(), "{video}");
    let (v, back) = (
        &video["degraded"]["last_ms"],
        &video["epochs"]["last_forced_ms"],
    );
    assert!(
        back.as_f64().unwrap() - v.as_f64().unwrap() >= 30_000.0,
        "{video}"
    );
}

/// A link short for less than 80% of any 3 s stays on passthrough: starved for 2 s, then 2 s of
/// frames received as they come, then starved again. A decode backlog isn't the link's; and a
/// hidden primary counts none.
#[tokio::test(start_paused = true)]
async fn a_short_deficit_or_a_slow_decoder_stays_on_passthrough() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, controller, mut conn, mut relay) = opened(&state).await;
    let hub = played.hub.clone();

    let mut n = 2;
    for _ in 0..3 {
        let (next, passed) = starved(&mut played, &mut conn, &mut relay, n, 2000).await;
        assert_eq!(passed, 20, "frames {n} to {next}");
        received(&hub, &controller, 1, next - 1).await;
        presented(&hub, &controller, 1, next - 1).await;
        n = next;
        for _ in 0..20 {
            display(&played, &frame(n)).await;
            assert!(!ch16(&take(&mut conn)).is_empty(), "frame {n}");
            received(&hub, &controller, 1, n).await;
            presented(&hub, &controller, 1, n).await;
            kept_up(&played, &mut relay, n).await;
            sent(&mut played);
            tokio::time::advance(Duration::from_millis(100)).await;
            settle(&hub).await;
            n += 1;
        }
    }

    // Every frame received at once, none presented: a backlog holds the acks, not the link.
    for _ in 0..50 {
        display(&played, &frame(n)).await;
        assert!(!ch16(&take(&mut conn)).is_empty(), "frame {n}");
        kept_up(&played, &mut relay, n).await;
        sent(&mut played);
        received(&hub, &controller, 1, n).await;
        tokio::time::advance(Duration::from_millis(100)).await;
        settle(&hub).await;
        n += 1;
    }
    let video = video_stats(&mut played).await;
    assert!(video["primary"]["backlog"].as_u64().unwrap() > 2, "{video}");
    assert_eq!(video["primary"]["short_ms"], 0.0, "{video}");
    presented(&hub, &controller, 1, n - 1).await;

    // Hidden, a starved link counts no deficit; visible again, it starts from there.
    super::primary_tests::visibility(&hub, &controller, 1, Visibility::Hidden).await;
    let (n, passed) = starved(&mut played, &mut conn, &mut relay, n, 2000).await;
    assert_eq!(passed, 20);
    super::primary_tests::visibility(&hub, &controller, 1, Visibility::Visible).await;
    let (n, passed) = starved(&mut played, &mut conn, &mut relay, n, 2000).await;
    assert_eq!(passed, 20);
    received(&hub, &controller, 1, n - 1).await;
    presented(&hub, &controller, 1, n - 1).await;
    let video = video_stats(&mut played).await;
    assert_eq!(video["viewers"]["passthrough"], 1, "{video}");
    assert_eq!(video["degraded"]["count"], 0);
}

/// On V for its link, a primary whose host's stream is more than the link's V carries isn't
/// healthy: it doesn't return while that lasts, and does 30 s after it calms.
#[tokio::test(start_paused = true)]
async fn a_stream_over_the_links_target_keeps_the_primary_on_v() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, _controller, mut conn, mut relay) = opened(&state).await;
    let (mut n, _) = starved(&mut played, &mut conn, &mut relay, 2, 3500).await;
    let video = video_stats(&mut played).await;
    assert_eq!(video["viewers"]["v"], 1, "{video}");
    encode_key(&played, 1).await;
    take(&mut conn);
    sent(&mut played);

    // 40 s of a stream at 20 Mbit/s, over the rate control's top (16): 250 kB every 100 ms.
    let big = vec![0u8; 250_000];
    for _ in 0..400 {
        let f = vec![
            D::FrameBegin { frame: n },
            D::Codec(Codec {
                surface: 1,
                codec: CODEC_PROGRESSIVE,
                x: 0,
                y: 0,
                width: 64,
                height: 64,
                payload: big.clone(),
            }),
            D::FrameEnd { frame: n },
        ];
        display(&played, &f).await;
        kept_up(&played, &mut relay, n).await;
        // Its acks: the adapter's queue is bounded.
        sent(&mut played);
        tokio::time::advance(Duration::from_millis(100)).await;
        n += 1;
    }
    settle(&played.hub).await;
    assert_eq!(
        new_epochs(&mut played),
        0,
        "not while the stream is over V's target"
    );
    let video = video_stats(&mut played).await;
    assert!(
        video["degraded"]["demand_kbps"].as_u64().unwrap() > 16_000,
        "{video}"
    );
    assert!(video["degraded"]["healthy_ms"].is_null(), "{video}");

    // The stream calms: 30 s later, an Epoch. The screen is still and nothing asks the hub
    // anything: it sees the demand's window age out on its own.
    idle(29).await;
    assert_eq!(new_epochs(&mut played), 0, "the demand's window, then 30 s");
    idle(7).await;
    assert_eq!(new_epochs(&mut played), 1);
}
