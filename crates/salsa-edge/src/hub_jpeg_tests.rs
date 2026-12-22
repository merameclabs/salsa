//! Tight's JPEG's hub tests (`hub_link`'s module doc): a person's vnc opener that asked for
//! passthrough is served V, returns to passthrough at a forced `Epoch` once its V link is a LAN's,
//! and its adapter is told to ask for JPEG while that primary is on passthrough and visible and no
//! rects viewer is attached. The hubs are real; their adapter and display processes are played
//! ([`super::testing`]).

use std::time::Duration;

use salsa_ipc::ToAdapter;
use salsa_proto::control::Egress;
use salsa_proto::display::{DisplayMessage as D, EpochReason};

use super::degraded_tests::composed;
use super::link::LAN_TRIP;
use super::passthrough_tests::{dev_state, display, frame, video_stats};
use super::primary_tests::{ch16, detach, encode_key, encoded, sent, take, visibility};
use super::testing::{Conn, PlayedHub, settle, vnc_desktop};
use super::watch_tests::join;
use super::*;

/// A vnc adapter's epoch `n` (single-surface, as the refresh's), and its frame `f`.
fn vnc_epoch(n: u64, reason: EpochReason, f: u64) -> Vec<D> {
    let mut out = vec![
        D::Epoch { epoch: n, reason },
        D::CreateSurface {
            surface: 1,
            width: 64,
            height: 64,
        },
    ];
    out.extend(frame(f));
    out
}

/// The opener's V access unit `frame` arrives `after` it was sent.
async fn arrives(played: &PlayedHub, viewer: &str, frame: u64, after: Duration) {
    tokio::time::advance(after).await;
    played
        .hub
        .send(Cmd::VideoReceived {
            viewer_id: viewer.to_owned(),
            generation: 1,
            frame,
            at_us: 1_000_000 + frame * 33_000,
        })
        .await;
    settle(&played.hub).await;
}

/// What the hub sent the adapter since the last look, but its `FramesDone`s and `LinkFull`s.
fn told(played: &mut PlayedHub) -> Vec<ToAdapter> {
    sent(played)
        .2
        .into_iter()
        .filter(|m| !matches!(m, ToAdapter::LinkFull { .. }))
        .collect()
}

fn jpeg(on: bool) -> ToAdapter {
    ToAdapter::Jpeg { on }
}

/// A person's vnc desktop whose opener asked for `asked`, its stream started and its V key frame
/// sent: the hub, the opener's id and its connection.
async fn opened(state: &crate::AppState, asked: Egress) -> (PlayedHub, String, Conn) {
    let (mut conn, link) = Conn::new();
    let (mut played, controller) = vnc_desktop(state.audit.clone(), asked, link).await;
    display(&played, &vnc_epoch(1, EpochReason::Start, 1)).await;
    composed(&played, 1).await;
    encode_key(&played, 1).await;
    take(&mut conn);
    told(&mut played);
    (played, controller, conn)
}

/// The opener asked for passthrough and is served V. Its link a LAN's (an access unit back
/// within [`LAN_TRIP`]), the hub forces an `Epoch` (the vnc adapter's refresh), and the opener
/// is on passthrough from that `Epoch` on; the adapter is then told to ask for JPEG. A rects
/// viewer turns it off before its `AddViewer`, and on again once it leaves; a hidden page turns
/// it off, and shown again on.
#[tokio::test(start_paused = true)]
async fn a_vnc_opener_on_a_lan_returns_to_passthrough_and_its_adapter_asks_for_jpeg() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, controller, mut conn) = opened(&state, Egress::Passthrough).await;
    let hub = played.hub.clone();
    let video = video_stats(&mut played).await;
    assert_eq!(video["viewers"]["v"], 1, "served V: {video}");
    assert_eq!(
        video["epochs"]["returning"], false,
        "no link known: {video}"
    );
    assert_eq!(video["jpeg"], false, "{video}");
    told(&mut played);

    // The next access unit back 2 ms after it went.
    encode_key(&played, 2).await;
    arrives(&played, &controller, 2, Duration::from_millis(2)).await;
    assert_eq!(
        told(&mut played),
        [ToAdapter::NewEpoch],
        "a LAN: the refresh"
    );
    // salsa frame keeps up: one a second behind the primary would be detached (D6).
    composed(&played, 1).await;
    display(&played, &vnc_epoch(2, EpochReason::Refresh, 3)).await;
    composed(&played, 3).await;
    assert_eq!(told(&mut played), [jpeg(true)]);
    let events = take(&mut conn);
    assert_eq!(
        ch16(&events),
        encoded(&vnc_epoch(2, EpochReason::Refresh, 3)),
        "passthrough from the Epoch on"
    );
    let video = video_stats(&mut played).await;
    assert_eq!(video["viewers"]["passthrough"], 1, "{video}");
    assert_eq!(video["viewers"]["v"], 0, "{video}");
    assert_eq!(video["jpeg"], true, "{video}");

    // A rects viewer: the lossless SetEncodings goes before its refresh.
    let (watcher, _w) = join(&hub, Egress::Rects).await;
    settle(&hub).await;
    assert_eq!(
        told(&mut played),
        [
            jpeg(false),
            ToAdapter::AddViewer {
                viewer_id: watcher.viewer_id.clone()
            }
        ]
    );
    detach(&hub, &watcher.viewer_id, watcher.generation).await;
    assert_eq!(
        told(&mut played),
        [
            ToAdapter::Detach {
                viewer_id: watcher.viewer_id
            },
            jpeg(true)
        ]
    );

    // Hidden, then visible again.
    visibility(&hub, &controller, 1, Visibility::Hidden).await;
    assert_eq!(told(&mut played), [jpeg(false)]);
    visibility(&hub, &controller, 1, Visibility::Visible).await;
    assert_eq!(told(&mut played), [jpeg(true)]);

    // Away, it lapses to V: no JPEG.
    visibility(&hub, &controller, 1, Visibility::Away).await;
    assert_eq!(told(&mut played), [jpeg(false)]);
}

/// An opener whose V link isn't a LAN's stays on V, and one that asked for V stays there on a
/// LAN: neither is ever asked an `Epoch` for, nor its adapter told to ask for JPEG.
#[tokio::test(start_paused = true)]
async fn a_vnc_opener_off_a_lan_or_asking_for_v_stays_on_v() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    for (asked, trip) in [
        (Egress::Passthrough, LAN_TRIP + Duration::from_millis(1)),
        (Egress::V, Duration::from_millis(1)),
    ] {
        let (mut played, controller, _conn) = opened(&state, asked).await;
        for n in 2..5 {
            encode_key(&played, n).await;
            arrives(&played, &controller, n, trip).await;
        }
        tokio::time::advance(Duration::from_secs(20)).await;
        settle(&played.hub).await;
        assert_eq!(told(&mut played), [], "{asked:?} at {trip:?}");
        let video = video_stats(&mut played).await;
        assert_eq!(video["viewers"]["v"], 1, "{asked:?}: {video}");
        assert_eq!(video["jpeg"], false, "{asked:?}: {video}");
    }
}
