//! The primary's hub tests: the egress pacer and its `queue_bytes`, `Received`'s checks, the replay
//! buffer and a continuing resume, the replay bound in `full` and `lean`, `Visibility` and `Lost`.
//! The hubs are real; their adapter and display processes are played ([`super::testing`]).

use std::time::Duration;

use salsa_ipc::encode::{FromEncode, ToEncode};
use salsa_ipc::{FromAdapter, ToAdapter};
use salsa_proto::control::{CloseReason, Egress};
use salsa_proto::display::{CODEC_PROGRESSIVE, Codec, DisplayMessage as D};

use super::passthrough_tests::{
    bad_feedback, desktop, dev_state, display, frame, frame_done, presented, start, video_stats,
};
use super::testing::{Conn, PlayedHub, rdp_desktop, rdp_desktop_lingering, settle};
use super::*;

/// What the hub sent the adapter since the last call: the `FramesDone`s with their
/// `queue_bytes`, the `SuppressOutput`s, and the rest.
pub(super) fn sent(played: &mut PlayedHub) -> (Vec<(u64, u32)>, Vec<bool>, Vec<ToAdapter>) {
    let (mut done, mut suppress, mut other) = (Vec::new(), Vec::new(), Vec::new());
    while let Ok(m) = played.adapter.try_recv() {
        match m {
            ToAdapter::FramesDone {
                frame, queue_bytes, ..
            } => done.push((frame, queue_bytes)),
            ToAdapter::SuppressOutput { suppress: s } => suppress.push(s),
            m => other.push(m),
        }
    }
    (done, suppress, other)
}

/// The frames of the `FramesDone`s since the last call.
pub(super) fn done(played: &mut PlayedHub) -> Vec<u64> {
    sent(played).0.into_iter().map(|(f, _)| f).collect()
}

/// A connection's events so far, each timed batch marked taken by the transport, as the
/// connection does when the WebSocket takes it.
pub(super) fn take(conn: &mut Conn) -> Vec<ConnEvent> {
    let events = conn.take();
    for e in &events {
        if let ConnEvent::Desktop(_, Some(timed)) = e {
            timed.done();
        }
    }
    events
}

/// The channel-16 messages among a connection's events, in order.
pub(super) fn ch16(events: &[ConnEvent]) -> Vec<Vec<u8>> {
    desktop(events)
        .into_iter()
        .flat_map(|(m, _)| m)
        .filter(|(c, _)| *c == DISPLAY)
        .map(|(_, m)| m)
        .collect()
}

/// Whether the events hold channel-17 messages.
pub(super) fn ch17(events: &[ConnEvent]) -> Vec<Vec<u8>> {
    desktop(events)
        .into_iter()
        .flat_map(|(m, _)| m)
        .filter(|(c, _)| *c == VIDEO)
        .map(|(_, m)| m)
        .collect()
}

pub(super) fn encoded(messages: &[D]) -> Vec<Vec<u8>> {
    messages.iter().map(D::encode).collect()
}

pub(super) async fn received(hub: &Hub, viewer: &str, generation: u64, frame: u64) {
    hub.send(Cmd::Received {
        viewer_id: viewer.to_owned(),
        generation,
        frame,
        held: std::time::Duration::ZERO,
    })
    .await;
    settle(hub).await;
}

pub(super) async fn visibility(hub: &Hub, viewer: &str, generation: u64, state: Visibility) {
    hub.send(Cmd::Visibility {
        viewer_id: viewer.to_owned(),
        generation,
        state,
    })
    .await;
    settle(hub).await;
}

pub(super) async fn lost(hub: &Hub, viewer: &str, generation: u64) {
    hub.send(Cmd::Lost {
        viewer_id: viewer.to_owned(),
        generation,
    })
    .await;
    settle(hub).await;
}

pub(super) async fn detach(hub: &Hub, viewer: &str, generation: u64) {
    hub.send(Cmd::Detach {
        viewer_id: viewer.to_owned(),
        generation,
    })
    .await;
    settle(hub).await;
}

/// A resume of `viewer`'s slot over `egress`, with `display_seq`: its answer, and the new
/// connection.
pub(super) async fn resume(
    hub: &Hub,
    viewer: &str,
    egress: Egress,
    display_seq: Option<u64>,
) -> (Resumed, Conn) {
    let (conn, link) = Conn::new();
    let answer = hub
        .resume(
            viewer.to_owned(),
            "key".into(),
            0,
            egress,
            display_seq,
            link,
        )
        .await;
    settle(hub).await;
    (answer, conn)
}

/// Frame `n` with a Progressive payload of `bytes`: a big frame for the replay bound.
fn big_frame(n: u64, bytes: usize) -> Vec<D> {
    vec![
        D::FrameBegin { frame: n },
        D::Codec(Codec {
            surface: 1,
            codec: CODEC_PROGRESSIVE,
            x: 0,
            y: 0,
            width: 64,
            height: 64,
            payload: vec![n as u8; bytes],
        }),
        D::FrameEnd { frame: n },
    ]
}

/// The channel-16 bytes of `messages`.
fn bytes(messages: &[D]) -> u32 {
    messages.iter().map(|m| m.encode().len() as u32).sum()
}

/// `salsa encode`'s stream: a `Config`, then key frame `n`.
pub(super) async fn encode_key(played: &PlayedHub, n: u64) {
    played
        .events
        .send(Event::Encode(FromEncode::Config {
            rung: salsa_ipc::encode::Rung::Native,
            codec: "avc1.42e01f".into(),
            width: 64,
            height: 64,
            picture_width: 64,
            picture_height: 64,
            color: salsa_ipc::encode::VideoColor::Bt709Full,
        }))
        .await
        .unwrap();
    played
        .events
        .send(Event::Encode(FromEncode::Frame {
            coded: None,
            rung: salsa_ipc::encode::Rung::Native,
            frame: n,
            source: 1,
            key: true,
            layer: 0,
            refine: false,
            data: vec![0, 0, 0, 1, 0x65],
            droppable: false,
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
}

/// A non-key frame of `salsa encode`'s stream.
pub(super) async fn encode_delta(played: &PlayedHub, n: u64) {
    played
        .events
        .send(Event::Encode(FromEncode::Frame {
            coded: None,
            rung: salsa_ipc::encode::Rung::Native,
            frame: n,
            source: 1,
            key: false,
            layer: 0,
            refine: false,
            data: vec![0, 0, 0, 1, 0x41],
            droppable: false,
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
}

/// Whether the native rung was asked for a key frame since the last call, or started
/// (a rung's first access unit is a key frame).
pub(super) fn asked_keyframe(played: &mut PlayedHub) -> bool {
    played.encoded().iter().any(|m| {
        matches!(
            m,
            ToEncode::Keyframe {
                rung: salsa_ipc::encode::Rung::Native
            } | ToEncode::Start {
                rung: salsa_ipc::encode::Rung::Native,
                ..
            }
        )
    })
}

/// Waits until the hub has ended.
pub(super) async fn ended(hub: &Hub) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !hub.is_closed() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the session didn't end"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The audit's `session.closed` reasons so far.
pub(super) async fn closed_reasons(state: &crate::AppState) -> Vec<String> {
    state.audit.written().await;
    state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "session.closed")
        .map(|e| e.detail["reason"].as_str().unwrap().to_owned())
        .collect()
}

/// A visible, clear primary has `FramesDone` follow the transport's `Taken`, before
/// any `Presented`, with `queue_bytes` the frames' unpresented display bytes. In
/// `full` it runs ahead of `salsa frame`'s `Done` while `salsa frame` is within its second
/// (`primary`); in `lean` the egress pacer alone paces.
#[tokio::test]
async fn egress_pacer_acks_ahead_of_presents() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;

    // Full.
    let (mut conn, link) = Conn::new();
    let (mut played, controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    display(&played, &start()).await;
    display(&played, &frame(2)).await;
    display(&played, &frame(3)).await;
    sent(&mut played);
    frame_done(&played, 3).await;
    assert_eq!(done(&mut played), [] as [u64; 0], "nothing taken yet");
    take(&mut conn);
    settle(&played.hub).await;
    let (acks, _, _) = sent(&mut played);
    let (one, two, three) = (bytes(&start()), bytes(&frame(2)), bytes(&frame(3)));
    assert_eq!(
        acks,
        [(1, one), (2, one + two), (3, one + two + three)],
        "acked as each is taken, with the unpresented bytes"
    );
    // Taken runs ahead of salsa frame, which is within its second (D6).
    display(&played, &frame(4)).await;
    display(&played, &frame(5)).await;
    take(&mut conn);
    settle(&played.hub).await;
    assert_eq!(
        done(&mut played),
        [4, 5],
        "ahead of salsa frame's Done of 3"
    );
    frame_done(&played, 5).await;
    assert_eq!(
        done(&mut played),
        [] as [u64; 0],
        "it caught up: nothing new"
    );
    // The primary presents some: the queue is what remains unpresented.
    received(&played.hub, &controller, 1, 5).await;
    presented(&played.hub, &controller, 1, 3).await;
    display(&played, &frame(6)).await;
    take(&mut conn);
    frame_done(&played, 6).await;
    let (acks, _, _) = sent(&mut played);
    assert_eq!(
        acks,
        [(6, bytes(&frame(4)) + bytes(&frame(5)) + bytes(&frame(6)))]
    );
    let video = video_stats(&mut played).await;
    assert_eq!(video["pacing"], "primary");
    assert_eq!(video["acked"], 6, "the newest FramesDone");
    let primary = &video["primary"];
    assert_eq!(primary["visibility"], "visible");
    assert_eq!(primary["attached"], true);
    assert_eq!(primary["sent"], 6);
    assert_eq!(primary["taken"], 6);
    assert_eq!(primary["received"], 5);
    assert_eq!(primary["presented"], 3);
    assert_eq!(primary["backlog"], 2);
    assert!(primary["acked_ahead"].as_u64().unwrap() >= 3);
    assert!(primary["min_rtt_ms"].is_number());
    assert_eq!(
        primary["link"],
        serde_json::json!({
            "transport": "wss",
            "send_window": null,
            "rate": null,
            "chunk": 4000,
            "notsent_lowat": null,
        })
    );
    let frames = primary["frames"].as_array().unwrap();
    assert_eq!(frames.len(), 6);
    assert_eq!(frames[1]["frame"], 2);
    assert_eq!(frames[1]["bytes"], bytes(&frame(2)));
    assert!(frames[4]["received_ms"].is_number());
    assert!(frames[5]["received_ms"].is_null());
    assert!(frames[5]["taken_ms"].is_number());

    // Lean: the egress pacer alone, ahead of the presents.
    let (mut conn, link) = Conn::new();
    let (mut played, _controller, _) =
        rdp_desktop(state.audit.clone(), true, Egress::Passthrough, link).await;
    display(&played, &start()).await;
    display(&played, &frame(2)).await;
    sent(&mut played);
    take(&mut conn);
    settle(&played.hub).await;
    let (acks, _, _) = sent(&mut played);
    let one = bytes(&start());
    assert_eq!(acks, [(1, one), (2, one + bytes(&frame(2)))]);
    assert_eq!(video_stats(&mut played).await["pacing"], "primary");
}

/// A decode backlog of 3, or a frame unreceived past `min_rtt + 2 × interval` (250
/// ms before any `min_rtt`), holds `FramesDone` at the primary's `Presented`; it never falls; and
/// clearing it acks ahead again.
#[tokio::test(start_paused = true)]
async fn backlogged_or_overdue_primary_falls_back_to_presented() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (mut played, controller, _) =
        rdp_desktop(state.audit.clone(), true, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    take(&mut conn);
    settle(&hub).await;
    assert_eq!(done(&mut played), [1]);
    received(&hub, &controller, 1, 1).await;
    presented(&hub, &controller, 1, 1).await;

    // A backlog: frames 2 to 5 arrive, none presented.
    for n in 2..=5 {
        display(&played, &frame(n)).await;
    }
    received(&hub, &controller, 1, 5).await;
    take(&mut conn);
    settle(&hub).await;
    assert_eq!(done(&mut played), [] as [u64; 0], "a backlog of 4");
    presented(&hub, &controller, 1, 2).await;
    assert_eq!(done(&mut played), [2], "a backlog of 3: at the Presented");
    let video = video_stats(&mut played).await;
    assert_eq!(video["primary"]["backlog"], 3);
    presented(&hub, &controller, 1, 3).await;
    assert_eq!(
        done(&mut played),
        [5],
        "a backlog of 2: clear, acking ahead"
    );

    // Overdue, before any min_rtt the round trip measured... here it has one: frame 1 was
    // received at once. A frame taken and not received within min_rtt + 2 intervals.
    display(&played, &frame(6)).await;
    take(&mut conn);
    settle(&hub).await;
    assert_eq!(done(&mut played), [6]);
    tokio::time::advance(Duration::from_millis(300)).await;
    display(&played, &frame(7)).await;
    take(&mut conn);
    settle(&hub).await;
    let video = video_stats(&mut played).await;
    assert_eq!(video["primary"]["overdue"], true);
    assert_eq!(done(&mut played), [] as [u64; 0], "frame 6 is overdue");
    // The frames' times are in ms: frame 7 was read 300 ms after frame 6.
    let frames = video["primary"]["frames"].as_array().unwrap();
    let read = |n: usize| frames[n]["read_ms"].as_f64().unwrap();
    assert_eq!(frames[6]["frame"], 7);
    assert!((read(6) - read(5) - 300.0).abs() < 1.0, "{frames:?}");
    // It never falls: a Presented behind the acks changes nothing.
    presented(&hub, &controller, 1, 4).await;
    assert_eq!(done(&mut played), [] as [u64; 0]);
    received(&hub, &controller, 1, 7).await;
    presented(&hub, &controller, 1, 5).await;
    assert_eq!(done(&mut played), [7], "received: clear again");
    assert_eq!(video_stats(&mut played).await["primary"]["overdue"], false);

    // Before any min_rtt the limit is 250 ms: a fresh session whose first frame waits.
    let (mut conn, link) = Conn::new();
    let (mut played, controller, _) =
        rdp_desktop(state.audit.clone(), true, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    take(&mut conn);
    settle(&hub).await;
    assert_eq!(done(&mut played), [1]);
    tokio::time::advance(Duration::from_millis(240)).await;
    display(&played, &frame(2)).await;
    take(&mut conn);
    settle(&hub).await;
    assert_eq!(done(&mut played), [2], "within 250 ms");
    tokio::time::advance(Duration::from_millis(260)).await;
    display(&played, &frame(3)).await;
    take(&mut conn);
    settle(&hub).await;
    assert_eq!(done(&mut played), [] as [u64; 0], "past 250 ms");
    let video = video_stats(&mut played).await;
    assert_eq!(video["primary"]["overdue"], true);
    assert!(video["primary"]["min_rtt_ms"].is_null());
    received(&hub, &controller, 1, 3).await;
    assert_eq!(done(&mut played), [] as [u64; 0], "a backlog of 3 now");
    presented(&hub, &controller, 1, 1).await;
    assert_eq!(done(&mut played), [3]);
}

/// A hidden primary never paces `full` (`frame`), and a hidden `lean` primary keeps
/// pacing (`primary`). A hidden `full` primary whose buffer passes the bound lapses: its buffer
/// dropped, no more channel 16, and V at its next `visible`.
#[tokio::test(start_paused = true)]
async fn hidden_primary_never_paces_full() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (mut played, controller, frame_rx) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    played.frame = frame_rx;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    display(&played, &frame(2)).await;
    conn.take();
    sent(&mut played);
    visibility(&hub, &controller, 1, Visibility::Hidden).await;
    frame_done(&played, 2).await;
    assert_eq!(done(&mut played), [2], "salsa frame alone");
    let video = video_stats(&mut played).await;
    assert_eq!(video["pacing"], "frame");
    assert_eq!(video["primary"]["visibility"], "hidden");
    // It still gets the stream, and applies it.
    display(&played, &frame(3)).await;
    assert_eq!(ch16(&take(&mut conn)), encoded(&frame(3)));
    received(&hub, &controller, 1, 3).await;
    presented(&hub, &controller, 1, 3).await;
    assert!(!bad_feedback(&conn.take()));
    // Unconfirmed past the bound's age: it lapses.
    display(&played, &frame(4)).await;
    conn.take();
    tokio::time::advance(Duration::from_secs(31)).await;
    settle(&hub).await;
    let video = video_stats(&mut played).await;
    assert_eq!(video["primary"]["lapsed"], true);
    assert_eq!(video["primary"]["buffer"]["bytes"], 0);
    display(&played, &frame(5)).await;
    assert!(ch16(&conn.take()).is_empty(), "no more channel 16");
    // Visible: V, from a still (salsa frame has a picture), then a key frame.
    played.encoded();
    visibility(&hub, &controller, 1, Visibility::Visible).await;
    let asks = super::video_tests::still_asks(&mut played);
    assert_eq!(asks.len(), 1);
    super::video_tests::answer_still(&played, asks[0], 2).await;
    assert!(asked_keyframe(&mut played));
    encode_key(&played, 1).await;
    assert_eq!(
        super::video_tests::v_of(&conn.take()),
        [
            super::video_tests::V::Still(salsa_proto::video::StillReason::Join, 2),
            super::video_tests::V::Config,
            super::video_tests::V::Frame(1, true)
        ],
        "a still, the VideoConfig, then the key frame"
    );
    let video = video_stats(&mut played).await;
    assert_eq!(video["primary"], serde_json::Value::Null);
    assert_eq!(video["viewers"]["v"], 1);

    // Lean: a hidden primary paces, by what it decodes.
    let (mut conn, link) = Conn::new();
    let (mut played, controller, _) =
        rdp_desktop(state.audit.clone(), true, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    visibility(&hub, &controller, 1, Visibility::Hidden).await;
    assert_eq!(video_stats(&mut played).await["pacing"], "primary");
    sent(&mut played);
    display(&played, &frame(2)).await;
    take(&mut conn);
    settle(&hub).await;
    assert_eq!(done(&mut played), [1, 2]);
}

/// At `away` a `full` primary lapses (no more channel 16, its buffer dropped,
/// `lapsed`), and a `lean` one keeps its slot and stream while its target is told once to stop
/// drawing; `visible` tells it to draw again. A `hidden` while away, or the same state again,
/// changes nothing.
#[tokio::test]
async fn away_primary_lapses_in_full_and_suppresses_in_lean() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (mut played, controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    display(&played, &frame(2)).await;
    conn.take();
    visibility(&hub, &controller, 1, Visibility::Hidden).await;
    visibility(&hub, &controller, 1, Visibility::Away).await;
    let video = video_stats(&mut played).await;
    assert_eq!(video["primary"]["visibility"], "away");
    assert_eq!(video["primary"]["lapsed"], true);
    assert_eq!(video["primary"]["buffer"]["messages"], 0);
    assert_eq!(video["pacing"], "frame");
    display(&played, &frame(3)).await;
    assert!(ch16(&conn.take()).is_empty());
    let (_, suppress, _) = sent(&mut played);
    assert!(suppress.is_empty(), "full never suppresses the target");

    // Lean.
    let (mut conn, link) = Conn::new();
    let (mut played, controller, _) =
        rdp_desktop(state.audit.clone(), true, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    conn.take();
    sent(&mut played);
    visibility(&hub, &controller, 1, Visibility::Hidden).await;
    assert_eq!(sent(&mut played).1, [] as [bool; 0]);
    visibility(&hub, &controller, 1, Visibility::Away).await;
    visibility(&hub, &controller, 1, Visibility::Away).await;
    visibility(&hub, &controller, 1, Visibility::Hidden).await;
    assert_eq!(sent(&mut played).1, [true], "once");
    let video = video_stats(&mut played).await;
    assert_eq!(video["primary"]["visibility"], "away");
    assert_eq!(video["primary"]["lapsed"], false);
    assert_eq!(video["primary"]["suppressed"], true);
    assert_eq!(video["pacing"], "primary");
    // The slot keeps its stream.
    display(&played, &frame(2)).await;
    assert_eq!(ch16(&conn.take()), encoded(&frame(2)));
    visibility(&hub, &controller, 1, Visibility::Visible).await;
    assert_eq!(sent(&mut played).1, [false]);
    assert_eq!(
        video_stats(&mut played).await["primary"]["suppressed"],
        false
    );
}

/// An away V slot gets no channel 17 and doesn't keep the encoder going; `visible`
/// asks for a key frame, and the slot starts at it after the cached `VideoConfig`. A lapsed
/// `full` primary becomes V the same way. A joiner is on the watch rung; back from away
/// it gets a still first, then the key frame, within 2 s of the rung's last.
#[tokio::test(start_paused = true)]
async fn visible_again_restarts_v_from_a_key_frame() {
    use super::video_tests::{Au, V, answer_still, done as frame_composed, rung_au, rung_key};
    use salsa_ipc::encode::Rung;
    use salsa_proto::video::StillReason;
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (_opener, link) = Conn::new();
    let (mut played, _, frame_rx) = rdp_desktop(state.audit.clone(), false, Egress::V, link).await;
    played.frame = frame_rx;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    frame_composed(&played, 1).await;
    // A V viewer joins: a still, then the watch rung's stream from a key frame.
    let (mut viewer, link) = Conn::new();
    let attach = hub.join("jkt".into(), link, Egress::V).await.unwrap();
    settle(&hub).await;
    let asks = super::video_tests::still_asks(&mut played);
    assert_eq!(asks.len(), 1);
    answer_still(&played, asks[0], 1).await;
    rung_key(&played, Rung::Watch, 1).await;
    assert_eq!(
        super::video_tests::v_of(&viewer.take()),
        [V::Still(StillReason::Join, 1), V::Config, V::Frame(1, true)]
    );
    rung_au(&played, Rung::Watch, 2, Au::Ref).await;
    assert_eq!(ch17(&viewer.take()).len(), 1);
    // Away: no channel 17.
    visibility(&hub, &attach.viewer_id, attach.generation, Visibility::Away).await;
    rung_au(&played, Rung::Watch, 3, Au::Ref).await;
    assert!(ch17(&viewer.take()).is_empty());
    // Visible: the kept still at once (the picture hasn't changed), then a key frame, within 2 s
    // of the rung's last: at once here, since the rung was let go while its one slot was away
    // (no slot has its stream); `join_key_frames_are_one_per_rung_every_2_s` has the 2 s wait.
    // Nothing until it, then the VideoConfig and it.
    played.encoded();
    tokio::time::advance(Duration::from_millis(500)).await;
    visibility(
        &hub,
        &attach.viewer_id,
        attach.generation,
        Visibility::Visible,
    )
    .await;
    assert_eq!(
        super::video_tests::v_of(&viewer.take()),
        [V::Still(StillReason::Join, 1)]
    );
    let sent = super::video_tests::encoded(&mut played);
    assert_eq!(super::video_tests::keyframes(&sent, Rung::Watch), 1);
    rung_au(&played, Rung::Watch, 4, Au::Ref).await;
    assert!(
        ch17(&viewer.take()).is_empty(),
        "nothing before the key frame"
    );
    rung_au(&played, Rung::Watch, 5, Au::Key).await;
    let got = ch17(&viewer.take());
    assert_eq!(got.len(), 2);
    assert!(matches!(
        salsa_proto::video::VideoMessage::decode(&got[0]),
        Ok(salsa_proto::video::VideoMessage::VideoConfig(_))
    ));

    // A lapsed full primary: V at its visible, the same way.
    let (mut conn, link) = Conn::new();
    let (mut played, controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    encode_key(&played, 1).await;
    visibility(&hub, &controller, 1, Visibility::Away).await;
    conn.take();
    played.encoded();
    visibility(&hub, &controller, 1, Visibility::Visible).await;
    assert!(asked_keyframe(&mut played));
    encode_key(&played, 2).await;
    let events = conn.take();
    assert_eq!(ch17(&events).len(), 2);
    assert!(ch16(&events).is_empty());
    let video = video_stats(&mut played).await;
    assert_eq!(video["viewers"]["v"], 1);
    assert_eq!(video["pacing"], "frame");
}

/// In both classes, a `Resume` over passthrough with a `display_seq` the replay
/// buffer covers continues the stream: `Resumed.display_seq` echoes it, exactly the messages
/// after it follow in order, then the live stream; the old connection is superseded; `R` and the
/// check frame move to the newest `FrameEnd` at or before it, and `resumes` counts it.
#[tokio::test]
async fn resume_within_the_replay_bound_continues_passthrough() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    for lean in [false, true] {
        let (mut old, link) = Conn::new();
        let (mut played, controller, _frame) =
            rdp_desktop(state.audit.clone(), lean, Egress::Passthrough, link).await;
        let hub = played.hub.clone();
        display(&played, &start()).await; // messages 1-7, frame 1
        display(&played, &frame(2)).await; // 8-10
        display(&played, &frame(3)).await; // 11-13
        take(&mut old);
        received(&hub, &controller, 1, 1).await;
        presented(&hub, &controller, 1, 1).await;
        // The client holds through message 11 (frame 3's FrameBegin) when the connection drops.
        detach(&hub, &controller, 1).await;
        display(&played, &frame(4)).await; // 14-16, held
        sent(&mut played);
        let (answer, mut new) = resume(&hub, &controller, Egress::Passthrough, Some(11)).await;
        let (attach, seq) = answer.expect("served");
        assert_eq!(seq, Some(11), "lean {lean}");
        assert!(attach.generation > 1);
        assert!(!hub.is_closed());
        let mut want = encoded(&frame(3))[1..].to_vec();
        want.extend(encoded(&frame(4)));
        let events = take(&mut new);
        assert_eq!(ch16(&events), want, "exactly what follows 11, lean {lean}");
        display(&played, &frame(5)).await;
        assert_eq!(
            ch16(&take(&mut new)),
            encoded(&frame(5)),
            "then the live stream"
        );
        // R is frame 2's, the newest FrameEnd at or before 11, and the check frame follows.
        let video = video_stats(&mut played).await;
        let primary = &video["primary"];
        assert_eq!(primary["received"], 2);
        assert_eq!(primary["sent"], 5);
        assert_eq!(primary["resumes"], 1);
        assert_eq!(primary["attached"], true);
        assert_eq!(video["viewers"]["passthrough"], 1);
        // Frame 2 counts as received: a Received of it again breaks the checks, frame 3 doesn't.
        received(&hub, &controller, attach.generation, 3).await;
        presented(&hub, &controller, attach.generation, 2).await;
        assert!(!bad_feedback(&new.take()));
        // The old connection's feedback is stale.
        presented(&hub, &controller, 1, 99).await;
        assert!(!bad_feedback(&old.take()));
        // In full too, the egress pacer alone while salsa frame keeps up.
        assert_eq!(video["pacing"], "primary");
        if lean {
            // The detach went out without asking the target to stop drawing.
            assert_eq!(sent(&mut played).1, [] as [bool; 0]);
        }
        // A second drop and resume: resumes counts both.
        detach(&hub, &controller, attach.generation).await;
        let (answer, _new) = resume(&hub, &controller, Egress::Passthrough, Some(19)).await;
        assert_eq!(answer.unwrap().1, Some(19));
        assert_eq!(video_stats(&mut played).await["primary"]["resumes"], 2);
    }
}

/// `full`, past the bound while detached, or without a `display_seq`, gets V; `lean`
/// without a usable `display_seq` gets `lean_session`, and keeps lingering.
#[tokio::test(start_paused = true)]
async fn resume_beyond_the_bound_gets_v_or_lean_session() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    // Full, detached past the bound's size: lapsed, and V.
    let (_old, link) = Conn::new();
    let (mut played, controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    detach(&hub, &controller, 1).await;
    display(&played, &big_frame(2, 600_000)).await;
    assert_eq!(video_stats(&mut played).await["primary"]["lapsed"], false);
    display(&played, &big_frame(3, 600_000)).await;
    assert_eq!(video_stats(&mut played).await["primary"]["lapsed"], true);
    played.encoded();
    let (answer, mut new) = resume(&hub, &controller, Egress::Passthrough, Some(7)).await;
    assert_eq!(answer.unwrap().1, None, "V");
    assert!(asked_keyframe(&mut played));
    display(&played, &frame(4)).await;
    assert!(ch16(&new.take()).is_empty());
    assert_eq!(video_stats(&mut played).await["viewers"]["v"], 1);

    // Full, past the bound's age.
    let (_old, link) = Conn::new();
    let (mut played, controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    detach(&hub, &controller, 1).await;
    tokio::time::advance(Duration::from_secs(31)).await;
    settle(&hub).await;
    assert_eq!(video_stats(&mut played).await["primary"]["lapsed"], true);
    let (answer, _new) = resume(&hub, &controller, Egress::Passthrough, Some(7)).await;
    assert_eq!(answer.unwrap().1, None);

    // Full, within the bound but without a display_seq: V.
    let (_old, link) = Conn::new();
    let (mut played, controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    detach(&hub, &controller, 1).await;
    let (answer, _new) = resume(&hub, &controller, Egress::Passthrough, None).await;
    assert_eq!(answer.unwrap().1, None);
    assert_eq!(video_stats(&mut played).await["viewers"]["v"], 1);

    // Lean: no display_seq, one past the newest, or one before the buffer: lean_session; and the
    // session lingers on.
    let (_old, link) = Conn::new();
    let (mut played, controller, _) =
        rdp_desktop(state.audit.clone(), true, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    for egress in [Egress::Passthrough, Egress::V] {
        assert_eq!(resume_refused(&hub, egress, None), Some("lean_session"));
    }
    assert_eq!(resume_refused(&hub, Egress::Passthrough, Some(1)), None);
    assert_eq!(
        attach_refused(&hub, Egress::Passthrough),
        Some("lean_session")
    );
    display(&played, &start()).await;
    display(&played, &frame(2)).await;
    received(&hub, &controller, 1, 2).await;
    detach(&hub, &controller, 1).await;
    for seq in [None, Some(11), Some(5)] {
        let (answer, _new) = resume(&hub, &controller, Egress::Passthrough, seq).await;
        assert_eq!(answer.unwrap_err(), "lean_session", "{seq:?}");
    }
    let (answer, _new) = resume(&hub, &controller, Egress::V, Some(10)).await;
    assert_eq!(answer.unwrap_err(), "lean_session");
    assert!(!hub.is_closed());
    let video = video_stats(&mut played).await;
    assert_eq!(video["primary"]["attached"], false);
    assert_eq!(video["pacing"], "replay");
    // It still continues from what it holds.
    let (answer, _new) = resume(&hub, &controller, Egress::Passthrough, Some(10)).await;
    assert_eq!(answer.unwrap().1, Some(10));
}

/// A detached lean primary's acks follow the replay buffer, each buffered frame acked
/// (`replay`), until the bound; then they pause, and the target is told to stop drawing; 60 s
/// detached tells it too. A buffer of 16 MiB ends the session, audited `replay_overflow`.
#[tokio::test(start_paused = true)]
async fn detached_lean_session_pauses_acks_and_suppresses() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (mut played, controller, _) =
        rdp_desktop(state.audit.clone(), true, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    take(&mut conn);
    settle(&hub).await;
    received(&hub, &controller, 1, 1).await;
    assert_eq!(done(&mut played), [1]);
    detach(&hub, &controller, 1).await;
    assert_eq!(video_stats(&mut played).await["pacing"], "replay");
    display(&played, &frame(2)).await;
    let (acks, _, _) = sent(&mut played);
    assert_eq!(acks, [(2, bytes(&frame(2)))], "acked once buffered");
    display(&played, &big_frame(3, 500_000)).await;
    display(&played, &big_frame(4, 500_000)).await;
    assert_eq!(done(&mut played), [3, 4]);
    let (_, suppress, _) = sent(&mut played);
    assert!(suppress.is_empty());
    // Past the bound: no ack, and the target stops drawing.
    display(&played, &big_frame(5, 100_000)).await;
    let (acks, suppress, _) = sent(&mut played);
    assert!(acks.is_empty(), "{acks:?}");
    assert_eq!(suppress, [true]);
    display(&played, &frame(6)).await;
    assert_eq!(sent(&mut played).0, [] as [(u64, u32); 0]);
    let video = video_stats(&mut played).await;
    assert_eq!(video["primary"]["suppressed"], true);
    assert!(video["primary"]["buffer"]["bytes"].as_u64().unwrap() > crate::primary::REPLAY_BYTES);
    // The resume continues, and the target draws again.
    let (answer, mut new) = resume(&hub, &controller, Egress::Passthrough, Some(7)).await;
    assert_eq!(answer.unwrap().1, Some(7));
    let (_, suppress, _) = sent(&mut played);
    assert_eq!(suppress, [false]);
    assert_eq!(ch16(&new.take()).len(), 15);

    // 60 s detached, within the bound: the target stops drawing then.
    let (_conn, link) = Conn::new();
    let (mut played, controller, _) =
        rdp_desktop(state.audit.clone(), true, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    detach(&hub, &controller, 1).await;
    sent(&mut played);
    received(&hub, &controller, 1, 1).await;
    tokio::time::advance(Duration::from_secs(29)).await;
    settle(&hub).await;
    assert_eq!(sent(&mut played).1, [] as [bool; 0]);
    // The start's messages age out at 30 s: past the bound, so it suppresses then.
    tokio::time::advance(Duration::from_secs(2)).await;
    settle(&hub).await;
    assert_eq!(sent(&mut played).1, [true]);

    // (The session lingers longer than the 60 s here.)
    let (_conn, link) = Conn::new();
    let (mut played, controller, _) = rdp_desktop_lingering(
        state.audit.clone(),
        true,
        Egress::Passthrough,
        link,
        Duration::from_secs(120),
    )
    .await;
    let hub = played.hub.clone();
    detach(&hub, &controller, 1).await;
    sent(&mut played);
    tokio::time::advance(Duration::from_secs(59)).await;
    settle(&hub).await;
    assert_eq!(
        sent(&mut played).1,
        [] as [bool; 0],
        "an empty buffer, 59 s"
    );
    tokio::time::advance(Duration::from_secs(2)).await;
    settle(&hub).await;
    assert_eq!(sent(&mut played).1, [true], "60 s detached");

    // 16 MiB: the session ends.
    let (_conn, link) = Conn::new();
    let (mut played, controller, _) =
        rdp_desktop(state.audit.clone(), true, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    detach(&hub, &controller, 1).await;
    let mut n = 2;
    while !hub.is_closed() && n < 40 {
        played
            .events
            .send(Event::Message(FromAdapter::Display(
                super::passthrough_tests::batch(&big_frame(n, 1_000_000)),
            )))
            .await
            .unwrap();
        n += 1;
        tokio::task::yield_now().await;
    }
    ended(&hub).await;
    assert!(n <= 19, "ended at {n}");
    sent(&mut played);
    let reasons = closed_reasons(&state).await;
    assert_eq!(reasons.last().map(String::as_str), Some("replay_overflow"));
}

/// From the passthrough slot, a `Received` not greater than the last, or ahead of
/// the frames sent, closes with 4000; another slot's is ignored; and after a continuing resume
/// the frames from the old attachment count as sent.
#[tokio::test]
async fn received_is_checked() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (mut played, controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    display(&played, &frame(2)).await;
    conn.take();
    received(&hub, &controller, 1, 3).await;
    assert!(bad_feedback(&conn.take()), "a frame not sent");
    received(&hub, &controller, 1, 1).await;
    assert!(!bad_feedback(&conn.take()));
    received(&hub, &controller, 1, 1).await;
    assert!(bad_feedback(&conn.take()), "not greater than the last");
    received(&hub, &controller, 1, 2).await;
    assert!(!bad_feedback(&conn.take()));
    // A stale generation's is ignored.
    received(&hub, &controller, 7, 1).await;
    assert!(!bad_feedback(&conn.take()));
    // A V viewer's is ignored.
    let (mut viewer, link) = Conn::new();
    let attach = hub.join("jkt".into(), link, Egress::V).await.unwrap();
    received(&hub, &attach.viewer_id, attach.generation, 99).await;
    received(&hub, &attach.viewer_id, attach.generation, 1).await;
    assert!(!bad_feedback(&viewer.take()));
    assert_eq!(video_stats(&mut played).await["primary"]["received"], 2);

    // After a continuing resume, frames sent on the old attachment count as sent.
    display(&played, &frame(3)).await; // 11-13
    detach(&hub, &controller, 1).await;
    let (answer, mut new) = resume(&hub, &controller, Egress::Passthrough, Some(13)).await;
    let (attach, _) = answer.unwrap();
    assert!(ch16(&new.take()).is_empty(), "nothing after 13");
    presented(&hub, &controller, attach.generation, 3).await;
    assert!(
        !bad_feedback(&new.take()),
        "frame 3 was sent on the old attachment"
    );
    received(&hub, &controller, attach.generation, 3).await;
    assert!(
        bad_feedback(&new.take()),
        "frame 3 is received already: R moved"
    );
    // What the resume confirmed is gone from the buffer: a resume from before it can't continue.
    detach(&hub, &controller, attach.generation).await;
    let (answer, _new) = resume(&hub, &controller, Egress::Passthrough, Some(11)).await;
    assert_eq!(answer.unwrap().1, None, "V");
}

/// A passthrough primary whose queue filled holds the adapter; gone to V, its queue is the
/// encoder's, so the adapter is told that nothing holds it: it would ask its server for no more
/// pictures, and the desktop would stand still.
#[tokio::test(start_paused = true)]
async fn a_full_queue_left_for_v_holds_the_adapter_no_longer() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (mut played, controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    conn.take();
    let told = |played: &mut PlayedHub| -> Vec<u64> {
        let (_, _, other) = sent(played);
        other
            .into_iter()
            .filter_map(|m| match m {
                ToAdapter::ViewerBackpressure {
                    viewer_id,
                    queued_bytes,
                } if viewer_id == controller => Some(queued_bytes),
                _ => None,
            })
            .collect()
    };
    told(&mut played);
    // Its queue one byte short of full: the next frame fills it.
    (conn.queued).add(salsa_ipc::VIEWER_BACKPRESSURE_BYTES - 1 - conn.queued.get());
    display(&played, &frame(2)).await;
    let full = told(&mut played);
    assert!(
        matches!(full[..], [n] if n >= salsa_ipc::VIEWER_BACKPRESSURE_BYTES),
        "the full queue: {full:?}"
    );
    lost(&hub, &controller, 1).await;
    assert_eq!(told(&mut played), [0]);
    assert_eq!(video_stats(&mut played).await["viewers"]["v"], 1);
}

/// `Lost` gives a V slot the cached `VideoConfig` and a key frame (within
/// 2 s of its rung's last); a `full` passthrough slot V; and a `lean` one ends the session,
/// `Closed{display_lost}`, audited.
#[tokio::test(start_paused = true)]
async fn lost_restarts_or_ends_the_picture() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    // V.
    let (mut conn, link) = Conn::new();
    let (mut played, controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::V, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    encode_key(&played, 1).await;
    encode_delta(&played, 2).await;
    conn.take();
    played.encoded();
    lost(&hub, &controller, 1).await;
    tokio::time::advance(Duration::from_secs(2)).await;
    settle(&hub).await;
    assert!(asked_keyframe(&mut played));
    encode_delta(&played, 3).await;
    assert!(ch17(&conn.take()).is_empty());
    played
        .events
        .send(Event::Encode(FromEncode::Frame {
            coded: None,
            rung: salsa_ipc::encode::Rung::Native,
            frame: 4,
            source: 1,
            key: true,
            layer: 0,
            refine: false,
            data: vec![0, 0, 0, 1, 0x65],
            droppable: false,
        }))
        .await
        .unwrap();
    settle(&hub).await;
    assert_eq!(ch17(&conn.take()).len(), 2);

    // Full passthrough: V at once.
    let (mut conn, link) = Conn::new();
    let (mut played, controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    encode_key(&played, 1).await;
    played.encoded();
    conn.take();
    lost(&hub, &controller, 1).await;
    assert!(asked_keyframe(&mut played));
    display(&played, &frame(2)).await;
    assert!(ch16(&conn.take()).is_empty());
    encode_key(&played, 2).await;
    assert_eq!(ch17(&conn.take()).len(), 2);
    assert_eq!(video_stats(&mut played).await["viewers"]["v"], 1);

    // Lean: the session ends, display_lost.
    let (mut conn, link) = Conn::new();
    let (played, controller, _) =
        rdp_desktop(state.audit.clone(), true, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    conn.take();
    hub.send(Cmd::Lost {
        viewer_id: controller,
        generation: 1,
    })
    .await;
    match conn.next().await {
        ConnEvent::Closed(c) => assert_eq!(c.reason, CloseReason::DisplayLost),
        other => panic!("expected Closed, got {other:?}"),
    }
    ended(&hub).await;
    let reasons = closed_reasons(&state).await;
    assert_eq!(reasons.last().map(String::as_str), Some("display_lost"));
}

/// The link's window: the bytes taken and not yet received
/// stay within the delivery rate × `min_rtt`, once a frame queued; a link where nothing queued
/// has none.
#[test]
fn egress_pacer_keeps_the_link_within_its_window() {
    use crate::primary::Primary;
    let ms = |n: u64| Duration::from_millis(n);
    let t0 = tokio::time::Instant::now();
    let mut p = Primary::new();
    // A frame of `bytes`, read, sent and taken at `at`.
    let send = |p: &mut Primary, n: u64, bytes: usize, at| {
        p.push(&vec![0; bytes], None, at);
        p.push(&[6], Some(n), at);
        p.sent_through(n);
        p.on_taken(n, at);
    };
    // Frame 1 crosses the path alone: min_rtt 100 ms, and nothing queued, so no window.
    send(&mut p, 1, 100_000, t0);
    p.on_received(1, t0 + ms(100)).unwrap();
    assert_eq!(p.window(t0 + ms(100)), None, "nothing queued");
    // Frame 2, taken before frame 1's Received, arrives 200 ms after it: it queued, and the link
    // carried its 100,001 bytes in 200 ms, 500 kB/s. The window is 500 kB/s × 100 ms.
    send(&mut p, 2, 100_000, t0 + ms(50));
    p.on_received(2, t0 + ms(300)).unwrap();
    let w = p.window(t0 + ms(300)).unwrap();
    assert!((50_000..=50_100).contains(&w), "{w}");
    p.on_presented(2, t0 + ms(300)).unwrap();
    // Frame 3 (35 kB) fits: clear, and the pacer acks it at Taken.
    send(&mut p, 3, 35_000, t0 + ms(310));
    assert_eq!(p.unreceived_bytes(), 35_001);
    assert_eq!(p.egress_frame(t0 + ms(310), false), 3);
    // Frame 4 would put 70 kB on the link: held, at 3, which never falls.
    send(&mut p, 4, 35_000, t0 + ms(320));
    assert!(!p.clear(t0 + ms(320)));
    assert_eq!(p.egress_frame(t0 + ms(320), false), 3);
    // Frame 3's Received makes room: frame 4 is acked.
    p.on_received(3, t0 + ms(400)).unwrap();
    assert_eq!(p.egress_frame(t0 + ms(400), false), 4);
    // Two Receiveds a millisecond apart: the sample spans at least RATE_SPAN of the deliveries,
    // so frame 5's 30 kB don't read as 30 MB/s.
    send(&mut p, 5, 30_000, t0 + ms(330));
    p.on_received(4, t0 + ms(500)).unwrap();
    p.on_received(5, t0 + ms(501)).unwrap();
    let rate = p.delivery_rate(t0 + ms(501)).unwrap();
    assert!((500_000.0..=600_000.0).contains(&rate), "{rate}");
    // The rate's samples age out: past its window the link has none again.
    let later = t0 + crate::primary::RATE_WINDOW + ms(502);
    assert_eq!(p.window(later), None);
}

/// The link's window needs a queue that matters: on
/// a long, fast path, jitter below half a frame interval never holds the acks, and a queue that
/// passes gives a window at the most the path has delivered, which lapses [`QUEUED_HOLD`] later.
///
/// [`QUEUED_HOLD`]: crate::primary::QUEUED_HOLD
#[test]
fn egress_pacer_takes_no_window_from_jitter() {
    use crate::primary::{Primary, QUEUED_HOLD};
    let ms = |n: u64| Duration::from_millis(n);
    let t0 = tokio::time::Instant::now();
    let mut p = Primary::new();
    // 60 kB frames every 33 ms over a 100 ms round trip: frame n is taken at 33·n ms, and its
    // Received comes `delay(n)` later, 100 ms plus 12 ms of jitter on every other frame (frame 40:
    // 60 ms more, a queue). Each frame is presented as it is received.
    let delay = |n: u64| ms(100 + (n % 2) * 12 + if n == 40 { 60 } else { 0 });
    let mut events: Vec<(Duration, bool, u64)> = (1..=40)
        .flat_map(|n| [(ms(33 * n), false, n), (ms(33 * n) + delay(n), true, n)])
        .collect();
    events.sort();
    for (at, received, n) in events {
        let now = t0 + at;
        if received {
            p.on_received(n, now).unwrap();
            p.on_presented(n, now).unwrap();
            if n < 40 {
                assert_eq!(p.window(now), None, "frame {n}: jitter is no queue");
            }
        } else {
            p.push(&vec![0; 60_000], None, now);
            p.push(&[6], Some(n), now);
            p.sent_through(n);
            p.on_taken(n, now);
            assert_eq!(p.egress_frame(now, false), n, "frame {n} is acked at Taken");
        }
    }
    // Frame 40 queued: a window, at the most the path delivered (two frames in 66 ms, about
    // 1.8 MB/s), not frame 40's own 60 kB in the 93 ms since frame 39's Received.
    let received = t0 + ms(33 * 40) + delay(40);
    let rate = p.delivery_rate(received).unwrap();
    assert!(rate > 1_500_000.0, "{rate}");
    assert!(p.window(received).is_some());
    // No frame queues after it: the window lapses.
    assert_eq!(p.window(received + QUEUED_HOLD + ms(1)), None);
}

/// The link's rate reads no faster than the transport took the frames: `Received`s that bunch
/// after a stall at the client don't make the link look faster than it is.
#[test]
fn link_rate_reads_no_faster_than_frames_were_sent() {
    use crate::primary::Primary;
    let ms = |n: u64| Duration::from_millis(n);
    let t0 = tokio::time::Instant::now();
    let mut p = Primary::new();
    // 100 kB frames taken every 100 ms (1 MB/s), each received 50 ms later, but frame 3's
    // Received comes 50 ms late, right before frame 4's.
    for n in 1..=5 {
        let at = t0 + ms(100 * n);
        p.push(&vec![0; 99_999], None, at);
        p.push(&[6], Some(n), at);
        p.sent_through(n);
        p.on_taken(n, at);
    }
    for (n, at) in [(1, 150), (2, 250), (3, 400), (4, 450), (5, 550)] {
        p.on_received(n, t0 + ms(at)).unwrap();
    }
    // From frame 3's Received to frame 5's: 200 kB in 150 ms of Receiveds, but taken over
    // 200 ms: 1 MB/s, not 1.33.
    let rate = p.delivery_rate(t0 + ms(550)).unwrap();
    assert!((990_000.0..=1_010_000.0).contains(&rate), "{rate}");
}

/// A `Received` the page held back for its frame's `Presented` (`held_ms`) counts as of when the
/// `FrameEnd` came: the hub takes the hold off its arrival, so the round trip is the path's. The
/// time is never before the last `Received`'s, nor before the transport took the frame, whatever
/// a page says it held.
#[test]
fn received_held_back_counts_from_when_its_frame_came() {
    use crate::primary::Primary;
    let ms = |n: u64| Duration::from_millis(n);
    let t0 = tokio::time::Instant::now();
    let mut p = Primary::new();
    let send = |p: &mut Primary, n: u64, at| {
        p.push(&[0; 100], None, at);
        p.push(&[6], Some(n), at);
        p.sent_through(n);
        p.on_taken(n, at);
    };
    // Frame 1 came 30 ms after it was taken, and was held 20 ms: the hub hears it at 50 ms and
    // passes 30 ms.
    send(&mut p, 1, t0);
    p.on_received(1, t0 + ms(50) - ms(20)).unwrap();
    assert_eq!(p.min_rtt(t0 + ms(50)), Some(ms(30)));
    // A hold longer than the time since the frame was taken counts from when it was taken.
    send(&mut p, 2, t0 + ms(100));
    p.on_received(2, t0 + ms(90)).unwrap();
    assert_eq!(p.min_rtt(t0 + ms(110)), Some(Duration::ZERO));
    // One that would come before the last Received's time comes at it.
    send(&mut p, 3, t0 + ms(40));
    p.on_received(3, t0 + ms(60)).unwrap();
    assert_eq!(p.min_rtt(t0 + ms(110)), Some(Duration::ZERO));
    assert_eq!(p.received, 3);
}

/// RDP QoE frame acks: the primary's decode and render time is the newest presented frame's,
/// from its `Received` (less `held_ms`) to its `Presented`; a frame presented before its
/// `Received`, or a `Presented` that breaks its checks, leaves it.
#[test]
fn the_primary_s_decode_and_render_time() {
    use crate::primary::Primary;
    let ms = |n: u64| Duration::from_millis(n);
    let t0 = tokio::time::Instant::now();
    let mut p = Primary::new();
    let send = |p: &mut Primary, n: u64, at| {
        p.push(&[0; 100], None, at);
        p.push(&[6], Some(n), at);
        p.sent_through(n);
        p.on_taken(n, at);
    };
    assert_eq!(p.render, None);
    // Frame 1's Received was held 20 ms for its Presented, in one message at 50 ms.
    send(&mut p, 1, t0);
    p.on_received(1, t0 + ms(50) - ms(20)).unwrap();
    p.on_presented(1, t0 + ms(50)).unwrap();
    assert_eq!(p.render, Some(ms(20)));
    // Frame 2's Received came alone at 100 ms, its Presented at 140 ms.
    send(&mut p, 2, t0 + ms(60));
    p.on_received(2, t0 + ms(100)).unwrap();
    p.on_presented(2, t0 + ms(140)).unwrap();
    assert_eq!(p.render, Some(ms(40)));
    // One Received covers frames 3 and 4; only 4 is presented (3 was skipped).
    send(&mut p, 3, t0 + ms(150));
    send(&mut p, 4, t0 + ms(160));
    p.on_received(4, t0 + ms(200)).unwrap();
    p.on_presented(4, t0 + ms(205)).unwrap();
    assert_eq!(p.render, Some(ms(5)));
    // Frame 5 presented before any Received of it: no time.
    send(&mut p, 5, t0 + ms(210));
    p.on_presented(5, t0 + ms(260)).unwrap();
    assert_eq!(p.render, Some(ms(5)));
    // A Presented that doesn't grow is refused, and changes nothing.
    p.on_received(5, t0 + ms(270)).unwrap();
    assert!(p.on_presented(5, t0 + ms(300)).is_err());
    assert_eq!(p.render, Some(ms(5)));
    assert_eq!(p.json(t0 + ms(300), t0)["render_ms"], 5.0);
}

/// RDP QoE frame acks, the times' path: each `FramesDone` carries as `render_ms` the decode and
/// render time of the screen that paces it. A visible primary paces: `salsa frame`'s time (from
/// the relay of a `FrameEnd` to the `Done` that covers it) before its first present, then its
/// own (from `Received` to `Presented`). Hidden, `salsa frame` paces, with its own time.
#[tokio::test(start_paused = true)]
async fn frames_done_carry_the_pacing_screen_s_render_time() {
    let ms = |n: u64| Duration::from_millis(n);
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (mut played, controller, frame_rx) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    played.frame = frame_rx;
    let hub = played.hub.clone();
    let render = |played: &mut PlayedHub| {
        let mut out = Vec::new();
        while let Ok(m) = played.adapter.try_recv() {
            if let ToAdapter::FramesDone {
                frame, render_ms, ..
            } = m
            {
                out.push((frame, render_ms));
            }
        }
        out
    };
    // Frame 1 reaches salsa frame, which composes it 12 ms later; the primary hasn't presented.
    display(&played, &start()).await;
    tokio::time::advance(ms(12)).await;
    frame_done(&played, 1).await;
    take(&mut conn);
    settle(&hub).await;
    assert_eq!(
        render(&mut played),
        [(1, 12)],
        "salsa frame's, before a present"
    );
    // The primary presents frame 1 9 ms after its Received: its time from then on.
    received(&hub, &controller, 1, 1).await;
    tokio::time::advance(ms(9)).await;
    presented(&hub, &controller, 1, 1).await;
    display(&played, &frame(2)).await;
    take(&mut conn);
    settle(&hub).await;
    assert_eq!(render(&mut played), [(2, 9)], "the primary's");
    assert_eq!(video_stats(&mut played).await["pacing"], "primary");
    // Hidden: salsa frame paces, and composes frames 2 and 3 30 ms after frame 3 went.
    visibility(&hub, &controller, 1, Visibility::Hidden).await;
    display(&played, &frame(3)).await;
    take(&mut conn);
    tokio::time::advance(ms(30)).await;
    frame_done(&played, 3).await;
    assert_eq!(render(&mut played), [(3, 30)], "salsa frame's");
    let video = video_stats(&mut played).await;
    assert_eq!(video["pacing"], "frame");
    assert_eq!(video["primary"]["render_ms"], 9.0);
    assert_eq!(video["frame_render_ms"], 30.0);
}

/// The link autodetect answers from. A still screen's few bytes never lower the
/// capacity; a link that queues sets it to what it delivers, down or up; the smoothed RTT
/// follows the taken-to-`Received` times.
#[test]
fn the_link_s_capacity_and_srtt_for_autodetect() {
    use crate::primary::Primary;
    let ms = |n: u64| Duration::from_millis(n);
    let t0 = tokio::time::Instant::now();
    let mut p = Primary::new();
    assert_eq!((p.srtt(), p.capacity()), (None, None));
    // A path of 20 ms one way behind a bottleneck of `rate` bytes a second: frame n of `bytes`,
    // taken at `at`, leaves the bottleneck after the frame before it, and arrives 20 ms later.
    let mut n = 0;
    let mut left = t0;
    let mut send = |p: &mut Primary, bytes: usize, at: tokio::time::Instant, rate: f64| {
        n += 1;
        p.push(&vec![0; bytes - 1], None, at);
        p.push(&[6], Some(n), at);
        p.sent_through(n);
        p.on_taken(n, at);
        left = left.max(at) + Duration::from_secs_f64(bytes as f64 / rate);
        (n, left + ms(20))
    };
    let mut run = |p: &mut Primary, from: u64, frames: u64, every: u64, bytes, rate| {
        let mut arrivals = Vec::new();
        for i in 0..frames {
            arrivals.push(send(p, bytes, t0 + ms(from + i * every), rate));
        }
        // Received in order, each as it arrives (all of them taken by then, as the transport
        // takes a frame at once).
        for (frame, at) in arrivals {
            p.on_received(frame, at).unwrap();
        }
    };
    // 100 kB every 100 ms on a 2 MB/s link: no queue, 1 MB/s delivered, 70 ms a frame.
    run(&mut p, 0, 20, 100, 100_000, 2_000_000.0);
    let capacity = p.capacity().unwrap();
    assert!((900_000.0..=1_100_000.0).contains(&capacity), "{capacity}");
    let srtt = p.srtt().unwrap();
    assert!((ms(65)..=ms(75)).contains(&srtt), "{srtt:?}");
    // A still screen, 1 kB every 100 ms: the samples fall, the capacity doesn't.
    run(&mut p, 2_100, 30, 100, 1_000, 2_000_000.0);
    assert!(p.capacity().unwrap() >= capacity, "{:?}", p.capacity());
    // 100 kB every 25 ms into 500 kB/s: frames queue, and the capacity is what the link delivers.
    run(&mut p, 5_200, 20, 25, 100_000, 500_000.0);
    let slow = p.capacity().unwrap();
    assert!((450_000.0..=560_000.0).contains(&slow), "{slow}");
    assert!(p.srtt().unwrap() > ms(300), "{:?}", p.srtt());
    // The same offered load on a 3 MB/s link: still queued, and the capacity rises with it.
    run(&mut p, 10_000, 40, 25, 100_000, 3_000_000.0);
    let fast = p.capacity().unwrap();
    assert!((2_700_000.0..=3_300_000.0).contains(&fast), "{fast}");
}

/// A deficit after ack shaping: the link is short while
/// a frame the transport took is overdue with the host's next frame waiting on the acks; shaping
/// lets the host draw again only at each `Received`, so the deficit is the share of the last 3 s
/// the link was short, after 3 s of looks. A link short for most of each frame (a stream far over
/// it) reaches it; one short for half of each doesn't, nor a decode backlog, and the looks start
/// again when the primary stops pacing.
#[test]
fn the_link_s_deficit_is_its_short_share_of_three_seconds() {
    use crate::primary::Primary;
    let ms = |n: u64| Duration::from_millis(n);
    let t0 = tokio::time::Instant::now();
    let send = |p: &mut Primary, n: u64, at| {
        p.push(&[0; 100], None, at);
        p.push(&[6], Some(n), at);
        p.sent_through(n);
        p.on_taken(n, at);
    };
    let deliver = |p: &mut Primary, n: u64, at| {
        p.on_received(n, at).unwrap();
        p.on_presented(n, at).unwrap();
        p.egress_frame(at, false);
        p.note_link(at, |_| None);
    };
    // The host draws a frame every 100 ms while the acks let it (its newest acked), and the link
    // carries each in `transfer` ms, one after the other, for `secs`: when the deficit was first
    // reached, and the link's short time over the last 3 s at the end. Frame 1 measures a 20 ms
    // round trip.
    let shaped = |transfer: u64, secs: u64| {
        let mut p = Primary::new();
        send(&mut p, 1, t0);
        deliver(&mut p, 1, t0 + ms(20));
        let (mut n, mut newest, mut drawn_at) = (2, 1, t0);
        let mut in_flight = std::collections::VecDeque::new();
        let mut link_free = t0;
        let mut reached = None;
        let end = t0 + Duration::from_secs(secs);
        let mut t = t0 + ms(20);
        while t < end {
            t += ms(10);
            while let Some(&(f, due)) = in_flight.front() {
                if due > t {
                    break;
                }
                in_flight.pop_front();
                deliver(&mut p, f, t);
            }
            if p.egress_frame(t, false) >= newest && t >= drawn_at + ms(100) {
                send(&mut p, n, t);
                link_free = link_free.max(t) + ms(transfer);
                in_flight.push_back((n, link_free));
                (newest, drawn_at, n) = (n, t, n + 1);
            }
            p.egress_frame(t, false);
            p.note_link(t, |_| None);
            if reached.is_none() && p.deficit(t) {
                reached = Some(t.duration_since(t0));
            }
        }
        (p.short_for(t), reached)
    };
    // 2 s a frame: a deficit once the looks span 3 s.
    let (short, reached) = shaped(2000, 10);
    let reached = reached.expect("a deficit");
    assert!(reached >= ms(3000) && reached < ms(3400), "{reached:?}");
    assert!(short > ms(2400), "{short:?}");
    // 500 ms a frame (a stream 5 times the link's): a deficit too.
    let (_, reached) = shaped(500, 10);
    assert!(reached.is_some());
    // 150 ms a frame, two thirds of the host's stream: shaping holds the host to the link, a
    // frame queued behind each, and the person gets two thirds of the pictures: V does better.
    let (_, reached) = shaped(150, 10);
    assert!(reached.is_some());
    // 60 or 90 ms a frame: the link keeps up, and is never short.
    for transfer in [60, 90] {
        let (short, reached) = shaped(transfer, 10);
        assert_eq!((short, reached), (Duration::ZERO, None), "{transfer}");
    }
    // A host that draws a frame each second whatever its acks say, on a link that carries one in
    // 2.6 s: the frames wait untaken in the edge's own queue, behind the one on the link. Each
    // `Received` comes 2.6 s after its frame was taken, so `min_rtt` is that, and no frame the
    // transport took is ever overdue: the queue before it is the deficit.
    let mut p = Primary::new();
    let mut queue = std::collections::VecDeque::new();
    let mut on_link: Option<(u64, tokio::time::Instant)> = None;
    let mut reached = None;
    let mut t = t0;
    for step in 0..2000u64 {
        t = t0 + ms(step * 10);
        if step % 100 == 0 {
            let n = step / 100 + 1;
            p.push(&[0; 100], None, t);
            p.push(&[6], Some(n), t);
            p.sent_through(n);
            queue.push_back(n);
        }
        if let Some((n, due)) = on_link
            && due <= t
        {
            p.on_received(n, t).unwrap();
            p.on_presented(n, t).unwrap();
            on_link = None;
        }
        if on_link.is_none()
            && let Some(n) = queue.pop_front()
        {
            p.on_taken(n, t);
            on_link = Some((n, t + ms(2600)));
        }
        p.egress_frame(t, false);
        p.note_link(t, |_| None);
        if reached.is_none() && p.deficit(t) {
            reached = Some(t.duration_since(t0));
        }
    }
    assert!(!p.overdue(t), "nothing the transport took is overdue");
    let reached = reached.expect("a deficit");
    assert!(reached < Duration::from_secs(10), "{reached:?}");
    // The wake: while short, when the deficit would be reached; else when the frame taken
    // becomes overdue.
    let mut p = Primary::new();
    send(&mut p, 1, t0);
    deliver(&mut p, 1, t0 + ms(20));
    send(&mut p, 2, t0 + ms(30));
    p.egress_frame(t0 + ms(30), false);
    p.note_link(t0 + ms(30), |_| None);
    // Overdue at min_rtt (20 ms) and two intervals (the one gap so far, 30 ms).
    assert_eq!(
        p.deficit_due(t0 + ms(30)),
        Some(t0 + ms(30) + ms(20) + ms(60))
    );
    send(&mut p, 3, t0 + ms(500));
    p.egress_frame(t0 + ms(500), false);
    p.note_link(t0 + ms(500), |_| None);
    assert_eq!(p.short_for(t0 + ms(500)), Duration::ZERO);
    assert_eq!(p.deficit_due(t0 + ms(500)), Some(t0 + ms(20) + ms(3000)));
    assert!(!p.deficit(t0 + ms(3019)));
    p.note_link(t0 + ms(3020), |_| None);
    assert!(p.deficit(t0 + ms(3020)));
    // Not pacing: the looks start again.
    p.no_deficit();
    assert!(!p.deficit(t0 + ms(3020)));
    assert_eq!(p.short_for(t0 + ms(3020)), Duration::ZERO);
    assert_eq!(p.deficit_due(t0 + ms(3020)), None);
    // A backlog: frames received at once and not presented hold the acks; the link doesn't.
    let mut p = Primary::new();
    send(&mut p, 1, t0);
    deliver(&mut p, 1, t0 + ms(20));
    for n in 2..=60 {
        let at = t0 + ms(20 + n * 100);
        send(&mut p, n, at);
        p.on_received(n, at + ms(1)).unwrap();
        p.egress_frame(at + ms(1), false);
        p.note_link(at + ms(1), |_| None);
    }
    assert!(p.backlog() > 50);
    assert_eq!(p.short_for(t0 + ms(6100)), Duration::ZERO);
}
