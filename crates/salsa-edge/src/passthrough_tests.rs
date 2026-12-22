//! The hub tests: the egress each request is served, a passthrough slot's display stream,
//! the acks' pacing by `salsa frame` and the primary's `Presented`, `Presented`'s checks, and a
//! lean session's life. The hubs are real; their adapter and display processes are played
//! ([`super::testing`]).

use std::time::Duration;

use salsa_ipc::frame::{FromFrame, ToFrame};
use salsa_ipc::{DisplayOut, FromAdapter, Query, ToAdapter};
use salsa_proto::control::{CloseReason, Egress, Role};
use salsa_proto::cursor::CursorMessage;
use salsa_proto::display::{DisplayMessage as D, EpochReason};

use super::testing::{Conn, PlayedHub, rdp_desktop, settle};
use super::*;
use salsa_control::inventory::RdpClass;

/// `--dev`, with no target: the hubs here are played.
pub(super) async fn dev_state(dir: &std::path::Path) -> crate::AppState {
    let config = crate::EdgeConfig {
        web_root: Some(dir.to_path_buf()),
        state_dir: dir.join("state"),
        dev: true,
        session_linger: Duration::from_secs(60),
        ..crate::EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    crate::test_state(config, supervisor).await
}

/// A display batch from the adapter: channel 16's messages, then a cursor shape on 4.
pub(super) fn batch(messages: &[D]) -> Vec<DisplayOut> {
    let mut out: Vec<DisplayOut> = messages
        .iter()
        .map(|m| DisplayOut {
            channel: DISPLAY,
            message: m.encode(),
        })
        .collect();
    out.push(DisplayOut {
        channel: CURSOR,
        message: CursorMessage::CursorPosition { x: 1, y: 2 }.encode(),
    });
    out
}

/// The session's start: its `Epoch`, `Layout`, a surface placed, and frame 1.
pub(super) fn start() -> Vec<D> {
    vec![
        D::Epoch {
            epoch: 1,
            reason: EpochReason::Start,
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
        D::FrameBegin { frame: 1 },
        D::SolidFill {
            surface: 1,
            color: [1, 2, 3],
            rects: vec![0, 0, 8, 8],
        },
        D::FrameEnd { frame: 1 },
    ]
}

/// Frame `n`: a fill.
pub(super) fn frame(n: u64) -> Vec<D> {
    vec![
        D::FrameBegin { frame: n },
        D::SolidFill {
            surface: 1,
            color: [n as u8, 0, 0],
            rects: vec![0, 0, 4, 4],
        },
        D::FrameEnd { frame: n },
    ]
}

pub(super) async fn display(played: &PlayedHub, messages: &[D]) {
    played
        .events
        .send(Event::Message(FromAdapter::Display(batch(messages))))
        .await
        .unwrap();
    settle(&played.hub).await;
}

/// `salsa frame` composed the frames up to `n`.
pub(super) async fn frame_done(played: &PlayedHub, n: u64) {
    played
        .events
        .send(Event::Frame(FromFrame::Done {
            frame: n,
            width: 1024,
            height: 768,
            changed: Vec::new(),
            refining: 0,
            blank: false,
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
}

pub(super) async fn presented(hub: &Hub, viewer: &str, generation: u64, frame: u64) {
    hub.send(Cmd::Presented {
        viewer_id: viewer.to_owned(),
        generation,
        frame,
    })
    .await;
    settle(hub).await;
}

/// The `FramesDone`s the hub sent the adapter since the last call, and everything else it sent.
pub(super) fn acks(played: &mut PlayedHub) -> (Vec<u64>, Vec<ToAdapter>) {
    let (mut done, mut other) = (Vec::new(), Vec::new());
    while let Ok(m) = played.adapter.try_recv() {
        match m {
            ToAdapter::FramesDone { frame, .. } => done.push(frame),
            m => other.push(m),
        }
    }
    (done, other)
}

/// A desktop batch: each message with its channel.
pub(super) type Batch = Vec<(u64, Vec<u8>)>;

/// The desktop messages among a connection's events: each batch, and whether it was timed.
pub(super) fn desktop(events: &[ConnEvent]) -> Vec<(Batch, bool)> {
    events
        .iter()
        .filter_map(|e| match e {
            ConnEvent::Desktop(m, timed) => Some((m.clone(), timed.is_some())),
            _ => None,
        })
        .collect()
}

pub(super) fn bad_feedback(events: &[ConnEvent]) -> bool {
    events.iter().any(|e| matches!(e, ConnEvent::BadFeedback))
}

/// The session's dev stats' `video`, the adapter's and `salsa frame`'s answers played.
pub(super) async fn video_stats(played: &mut PlayedHub) -> serde_json::Value {
    let (reply, rx) = oneshot::channel();
    played
        .hub
        .send(Cmd::Query {
            query: Query::Stats,
            reply,
        })
        .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "no Query reached the adapter"
        );
        match played.adapter.try_recv() {
            Ok(ToAdapter::Query { id, .. }) => {
                played
                    .events
                    .send(Event::Message(FromAdapter::Reply {
                        id,
                        json: "{\"frames\":1}".into(),
                    }))
                    .await
                    .unwrap();
                break;
            }
            Ok(_) => {}
            Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
        }
    }
    let json = rx.await.unwrap().expect("stats");
    let stats: serde_json::Value = serde_json::from_str(&json).unwrap();
    stats["video"].clone()
}

/// Per target: a session's profile is Video only for a person's `full` rdp session whose `Open`
/// is served passthrough, on a server with a decoder (the config), whose target's Video probe
/// found AVC allowed, and that sent H.264 or is opened at a DPR of 2 or more; a lean session by
/// the same rule where its host makes an `Epoch` as Video, in-channel or by ARC; Text for a V or
/// rects opener, an agent, a vnc session, a lean one whose host was never asked for an `Epoch` as
/// Video, a target never probed as Video or whose host declined AVC. Forced `Epoch`s follow the
/// probe's reset for the profile chosen: in-channel where it reset, by ARC where it didn't.
#[test]
fn rdp_profile_follows_config_open_and_agent() {
    use crate::epochs::RdpEpochs::{InChannel, Off, Reconnect};
    use Egress::{Passthrough, Rects, V};
    use salsa_control::rdp_readiness::Readiness;
    use salsa_ipc::GfxProfile::{Text, Video};
    let gpo = Readiness {
        avc: Some(true),
        h264: Some(true),
        reset_video: Some(true),
        ..Readiness::default()
    };
    let allows = Readiness {
        avc: Some(true),
        h264: Some(false),
        reset_text: Some(true),
        reset_video: Some(false),
        ..Readiness::default()
    };
    let declined = Readiness {
        avc: Some(false),
        reset_text: Some(true),
        ..Readiness::default()
    };
    let p = |r: Option<&Readiness>, decoder, rdp, egress, agent, lean, scale| {
        crate::hub::rdp_profile(r, decoder, rdp, egress, agent, lean, scale)
    };
    for (r, decoder, rdp, egress, agent, lean, scale, want) in [
        // A host that sent H.264: Video at any DPR, its Video re-advertise resetting.
        (
            Some(&gpo),
            true,
            true,
            Passthrough,
            false,
            false,
            None,
            (Video, InChannel),
        ),
        (
            Some(&gpo),
            true,
            true,
            Passthrough,
            false,
            false,
            Some(100),
            (Video, InChannel),
        ),
        // A lean session of that host: Video too, since it resets as Video.
        (
            Some(&gpo),
            true,
            true,
            Passthrough,
            false,
            true,
            None,
            (Video, InChannel),
        ),
        // No decoder, a V or rects opener, an agent, a vnc target: Text, and a Text re-advertise
        // this host was never asked.
        (
            Some(&gpo),
            false,
            true,
            Passthrough,
            false,
            false,
            None,
            (Text, Off),
        ),
        (Some(&gpo), true, true, V, false, false, None, (Text, Off)),
        (
            Some(&gpo),
            true,
            true,
            Rects,
            false,
            false,
            None,
            (Text, Off),
        ),
        (
            Some(&gpo),
            true,
            true,
            Passthrough,
            true,
            false,
            None,
            (Text, Off),
        ),
        (
            Some(&gpo),
            true,
            false,
            Passthrough,
            false,
            false,
            None,
            (Text, Off),
        ),
        // A host that allows AVC but sent none: Video from a DPR of 2 (PLAN §5.2).
        (
            Some(&allows),
            true,
            true,
            Passthrough,
            false,
            false,
            None,
            (Text, InChannel),
        ),
        (
            Some(&allows),
            true,
            true,
            Passthrough,
            false,
            false,
            Some(199),
            (Text, InChannel),
        ),
        (
            Some(&allows),
            true,
            true,
            Passthrough,
            false,
            false,
            Some(200),
            (Video, Reconnect),
        ),
        (
            Some(&allows),
            true,
            true,
            Passthrough,
            false,
            false,
            Some(300),
            (Video, Reconnect),
        ),
        // A lean session of a host that allows AVC and doesn't reset as Video: Video by full's
        // rule, its `Epoch`s ARC reconnects.
        (
            Some(&allows),
            true,
            true,
            Passthrough,
            false,
            true,
            Some(300),
            (Video, Reconnect),
        ),
        // A lean session of a host never asked for an `Epoch` as Video: Text, whose re-advertise
        // resets.
        (
            Some(&Readiness {
                reset_video: None,
                ..allows.clone()
            }),
            true,
            true,
            Passthrough,
            false,
            true,
            Some(300),
            (Text, InChannel),
        ),
        // Nor without a decoder: a promotion's salsa frame decodes the H.264.
        (
            Some(&gpo),
            false,
            true,
            Passthrough,
            false,
            true,
            None,
            (Text, Off),
        ),
        // A host that declined AVC, or was never probed: Text.
        (
            Some(&declined),
            true,
            true,
            Passthrough,
            false,
            false,
            Some(300),
            (Text, InChannel),
        ),
        (
            None,
            true,
            true,
            Passthrough,
            false,
            false,
            Some(300),
            (Text, Off),
        ),
    ] {
        assert_eq!(
            p(r, decoder, rdp, egress, agent, lean, scale),
            want,
            "{r:?}, decoder {decoder}, rdp {rdp}, {egress:?}, agent {agent}, lean {lean}, {scale:?}"
        );
    }
    // What a vnc open of passthrough is served (V) is Text too; a person's rdp passthrough open
    // of a lean target, or a full one, is Video.
    let (served, lean) = open_served(false, Passthrough, RdpClass::Full, false).unwrap();
    assert_eq!(
        p(Some(&gpo), true, false, served, false, lean, None).0,
        Text
    );
    let (served, lean) = open_served(true, Passthrough, RdpClass::Lean, false).unwrap();
    assert_eq!(
        p(Some(&gpo), true, true, served, false, lean, None).0,
        Video
    );
    let (served, lean) = open_served(true, Passthrough, RdpClass::Full, false).unwrap();
    assert_eq!(
        p(Some(&gpo), true, true, served, false, lean, None).0,
        Video
    );
}

/// The egress table, row by row: what each `Open`, `Join` and `Resume` is served on
/// an rdp session in `full` and `lean`, and on a vnc session; and an agent desktop's watchers,
/// which follow the `full` columns.
#[tokio::test]
async fn egress_served_follows_the_table() {
    use Egress::{Passthrough, Rects, V};
    // Open, by target and class: (egress, lean) or the error.
    for (rdp, asked, class, want) in [
        (true, Passthrough, RdpClass::Full, Ok((Passthrough, false))),
        (true, Passthrough, RdpClass::Lean, Ok((Passthrough, true))),
        (false, Passthrough, RdpClass::Full, Ok((V, false))),
        (false, Passthrough, RdpClass::Lean, Ok((V, false))),
        // `v`, or no egress (its default): a lean server runs it full.
        (true, V, RdpClass::Full, Ok((V, false))),
        (true, V, RdpClass::Lean, Ok((V, false))),
        (true, Egress::default(), RdpClass::Lean, Ok((V, false))),
        (false, V, RdpClass::Lean, Ok((V, false))),
        (true, Rects, RdpClass::Full, Err("egress_unsupported")),
        (true, Rects, RdpClass::Lean, Err("egress_unsupported")),
        (false, Rects, RdpClass::Full, Ok((Rects, false))),
        (false, Rects, RdpClass::Lean, Ok((Rects, false))),
    ] {
        assert_eq!(
            open_served(rdp, asked, class, false),
            want,
            "Open {asked:?}, rdp {rdp}, {class:?}"
        );
    }
    // xrdp hosts: a lean target whose host draws without the graphics pipeline opens full.
    assert_eq!(
        open_served(true, Passthrough, RdpClass::Lean, true),
        Ok((Passthrough, false))
    );
    assert_eq!(
        open_served(true, Passthrough, RdpClass::Full, true),
        Ok((Passthrough, false))
    );
    // Join and Resume: passthrough is served as V; rects is refused on rdp; a lean session
    // refuses everything.
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (full_conn, link) = Conn::new();
    let (full, full_controller, _) =
        rdp_desktop(state.audit.clone(), false, Passthrough, link).await;
    let (lean_conn, link) = Conn::new();
    let (lean, lean_controller, _) =
        rdp_desktop(state.audit.clone(), true, Passthrough, link).await;
    let (vnc, _) = Hub::played("dev", false);
    for (asked, served) in [(Passthrough, V), (V, V), (Rects, Rects)] {
        assert_eq!(served_attach(asked), served);
        assert_eq!(attach_refused(&vnc, asked), None, "vnc, {asked:?}");
        assert_eq!(attach_refused(&lean.hub, asked), Some("lean_session"));
    }
    assert_eq!(attach_refused(&full.hub, Passthrough), None);
    assert_eq!(attach_refused(&full.hub, V), None);
    assert_eq!(attach_refused(&full.hub, Rects), Some("egress_unsupported"));
    // In full, a Join that asks for passthrough attaches, as a V viewer.
    let (mut joined, link) = Conn::new();
    let attach = full
        .hub
        .join("jkt".into(), link, Passthrough)
        .await
        .unwrap();
    assert_eq!(attach.role, Role::Viewer);
    display(&full, &start()).await;
    let got = desktop(&joined.take());
    assert!(
        got.iter()
            .all(|(m, _)| m.iter().all(|(channel, _)| *channel != DISPLAY)),
        "a joiner over V got channel 16"
    );
    // A Resume asking for passthrough with a display_seq in the buffer is
    // served passthrough, in both classes.
    for (played, controller) in [(&full, &full_controller), (&lean, &lean_controller)] {
        display(played, &start()).await;
        played
            .hub
            .send(Cmd::Detach {
                viewer_id: controller.clone(),
                generation: 1,
            })
            .await;
        settle(&played.hub).await;
        let (_conn, link) = Conn::new();
        let (_, seq) = played
            .hub
            .resume(
                controller.clone(),
                "key".into(),
                0,
                Passthrough,
                Some(7),
                link,
            )
            .await
            .unwrap();
        assert_eq!(seq, Some(7), "served passthrough");
    }
    drop((full_conn, lean_conn));

    // An agent's desktop's watchers follow the full columns: passthrough is served as V.
    let (_agent, mut watched) = state.agents.insert_watched_desk("dev", "desk");
    assert_eq!(attach_refused(&watched.hub, Passthrough), None);
    let (mut watcher, link) = Conn::new();
    watched
        .hub
        .join("jkt".into(), link, Passthrough)
        .await
        .unwrap();
    settle(&watched.hub).await;
    // A V watcher of an agent's desktop starts its watch rung: it was served V.
    assert!(
        watched
            .encoded()
            .contains(&salsa_ipc::encode::ToEncode::Start {
                rung: salsa_ipc::encode::Rung::Watch,
                level: salsa_ipc::encode::Level::Full
            }),
        "the watcher wasn't served V"
    );
    let _ = watcher.take();
}

/// The opener's passthrough slot gets channel 16 from the session's first
/// `Epoch` on, exactly as the adapter sent it, and channel 4; each batch with a `FrameEnd` is
/// timed. The adapter hears no `AddViewer` or `Resume` for it, and `salsa frame` still gets the
/// stream in `full`.
#[tokio::test]
async fn passthrough_primary_gets_the_display_stream() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (mut played, controller, to_frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    let mut to_frame = to_frame.unwrap();
    settle(&played.hub).await;
    assert!(matches!(conn.take()[..], [ConnEvent::Opened]));
    display(&played, &start()).await;
    display(&played, &frame(2)).await;
    let got = desktop(&conn.take());
    assert_eq!(got.len(), 2);
    let want = [start(), frame(2)];
    for ((messages, timed), sent) in got.iter().zip(&want) {
        assert!(*timed, "a batch with a FrameEnd is timed");
        let display: Vec<&Vec<u8>> = messages
            .iter()
            .filter(|(c, _)| *c == DISPLAY)
            .map(|(_, m)| m)
            .collect();
        let encoded: Vec<Vec<u8>> = sent.iter().map(D::encode).collect();
        assert_eq!(display, encoded.iter().collect::<Vec<_>>(), "unchanged");
        assert_eq!(messages.last().unwrap().0, CURSOR, "and channel 4");
    }
    // A batch without a FrameEnd isn't timed.
    display(&played, &[D::FrameBegin { frame: 3 }]).await;
    assert_eq!(
        desktop(&conn.take()),
        [(
            batch(&[D::FrameBegin { frame: 3 }])
                .into_iter()
                .map(|m| (m.channel, m.message))
                .collect(),
            false
        )]
    );
    let (_, other) = acks(&mut played);
    assert!(
        !other
            .iter()
            .any(|m| matches!(m, ToAdapter::AddViewer { .. } | ToAdapter::Resume { .. })),
        "{other:?}"
    );
    // salsa frame gets every display message too.
    let mut relayed = 0;
    while let Ok(m) = to_frame.try_recv() {
        if let ToFrame::Display(messages) = m {
            relayed += messages.len();
        }
    }
    assert_eq!(relayed, start().len() + frame(2).len() + 1);
    // The stats: one passthrough viewer, pacing primary (salsa frame is within its
    // second), and the gateway time once the connection hands the batches on.
    let video = video_stats(&mut played).await;
    assert_eq!(
        video["viewers"],
        serde_json::json!({"v": 0, "rects": 0, "passthrough": 1})
    );
    assert_eq!(video["class"], "full");
    assert_eq!(video["pacing"], "primary");
    assert_eq!(video["passthrough_ms"]["n"], 0);
    display(&played, &[D::FrameEnd { frame: 3 }]).await;
    for e in conn.take() {
        if let ConnEvent::Desktop(_, Some(timed)) = e {
            timed.done();
        }
    }
    let video = video_stats(&mut played).await;
    assert_eq!(video["passthrough_ms"]["n"], 1);
    assert!(video["passthrough_ms"]["p50"].as_f64().unwrap() >= 0.0);
    let _ = controller;
}

/// The pacers' table, `full` rows included: `FramesDone` is the
/// newest frame every pacer has finished, and never falls. In `full` with a visible passthrough
/// primary, its egress pacer alone (`primary`; here, with no `Taken`, its `Presented`) while
/// `salsa frame` is within its second, and the least of the two (`both`) once it is a second or
/// more behind; it falls back to `salsa frame` (`frame`) the moment the primary detaches or is
/// hidden. In `full` without one, `salsa frame` alone. In `lean` with the primary attached
/// (`primary`), its egress pacer alone; detached (`replay`), each frame once it is buffered.
#[tokio::test(start_paused = true)]
async fn acks_follow_the_primary_and_salsa_frame() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;

    // Full, with the opener over passthrough.
    let (mut conn, link) = Conn::new();
    let (mut played, controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    display(&played, &start()).await;
    for n in 2..=6 {
        display(&played, &frame(n)).await;
    }
    acks(&mut played);
    frame_done(&played, 4).await;
    assert_eq!(
        acks(&mut played).0,
        [] as [u64; 0],
        "the primary presented nothing"
    );
    presented(&played.hub, &controller, 1, 2).await;
    assert_eq!(acks(&mut played).0, [2]);
    presented(&played.hub, &controller, 1, 5).await;
    assert_eq!(
        acks(&mut played).0,
        [5],
        "ahead of salsa frame's 4: it is within its second"
    );
    assert_eq!(video_stats(&mut played).await["pacing"], "primary");
    // salsa frame a second behind (frame 5 relayed a second ago, not composed): both pace, and
    // the acks hold where they are.
    tokio::time::advance(Duration::from_millis(1000)).await;
    settle(&played.hub).await;
    let video = video_stats(&mut played).await;
    assert_eq!(video["pacing"], "both");
    assert!(video["frame_lag_ms"].as_f64().unwrap() >= 1000.0);
    assert_eq!(video["frame_done"], 4);
    presented(&played.hub, &controller, 1, 6).await;
    assert_eq!(
        acks(&mut played).0,
        [] as [u64; 0],
        "it never falls, nor passes 4"
    );
    frame_done(&played, 6).await;
    assert_eq!(
        acks(&mut played).0,
        [6],
        "caught up: the egress pacer again"
    );
    let video = video_stats(&mut played).await;
    assert_eq!(video["pacing"], "primary");
    assert_eq!(video["frame_lag_ms"], 0.0);
    assert_eq!(video["presented"], 6);
    // The slot detaches: salsa frame alone, at once.
    played
        .hub
        .send(Cmd::Detach {
            viewer_id: controller.clone(),
            generation: 1,
        })
        .await;
    settle(&played.hub).await;
    assert_eq!(acks(&mut played).0, [] as [u64; 0]);
    let video = video_stats(&mut played).await;
    assert_eq!(video["pacing"], "frame");
    assert_eq!(video["presented"], serde_json::Value::Null);
    frame_done(&played, 7).await;
    assert_eq!(acks(&mut played).0, [7]);
    drop(conn.take());

    // Full, over V: salsa frame alone, as before.
    let (_v, link) = Conn::new();
    let (mut played, _, _) = rdp_desktop(state.audit.clone(), false, Egress::V, link).await;
    display(&played, &start()).await;
    acks(&mut played);
    assert_eq!(video_stats(&mut played).await["pacing"], "frame");
    frame_done(&played, 1).await;
    assert_eq!(acks(&mut played).0, [1]);

    // Lean: the primary's Presented alone.
    let (_lean_conn, link) = Conn::new();
    let (mut played, controller, to_frame) =
        rdp_desktop(state.audit.clone(), true, Egress::Passthrough, link).await;
    assert!(to_frame.is_none(), "no salsa frame in lean");
    display(&played, &start()).await;
    for n in 2..=3 {
        display(&played, &frame(n)).await;
    }
    acks(&mut played);
    // Nothing moves it but a Presented, not even a stray Done.
    frame_done(&played, 3).await;
    assert_eq!(acks(&mut played).0, [] as [u64; 0]);
    let video = video_stats(&mut played).await;
    assert_eq!(video["pacing"], "primary");
    assert_eq!(video["class"], "lean");
    assert_eq!(video["frame"], serde_json::Value::Null);
    assert_eq!(video["encode"], serde_json::Value::Null);
    presented(&played.hub, &controller, 1, 1).await;
    assert_eq!(acks(&mut played).0, [1]);
    presented(&played.hub, &controller, 1, 3).await;
    assert_eq!(acks(&mut played).0, [3]);
    // Detached: the replay bound, each frame acked once it is buffered.
    played
        .hub
        .send(Cmd::Detach {
            viewer_id: controller.clone(),
            generation: 1,
        })
        .await;
    settle(&played.hub).await;
    assert_eq!(video_stats(&mut played).await["pacing"], "replay");
    display(&played, &frame(4)).await;
    assert_eq!(acks(&mut played).0, [4]);

    // Full, the primary hidden: salsa frame alone; visible again: its egress pacer.
    let (_conn, link) = Conn::new();
    let (mut played, controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    display(&played, &start()).await;
    display(&played, &frame(2)).await;
    acks(&mut played);
    let hide = |state| Cmd::Visibility {
        viewer_id: controller.clone(),
        generation: 1,
        state,
    };
    played.hub.send(hide(Visibility::Hidden)).await;
    settle(&played.hub).await;
    assert_eq!(video_stats(&mut played).await["pacing"], "frame");
    frame_done(&played, 1).await;
    assert_eq!(acks(&mut played).0, [1], "salsa frame alone");
    played.hub.send(hide(Visibility::Visible)).await;
    settle(&played.hub).await;
    // salsa frame composes what it was sent (the stats' wait let the paused clock pass a second).
    frame_done(&played, 2).await;
    assert_eq!(video_stats(&mut played).await["pacing"], "primary");
    assert_eq!(
        acks(&mut played).0,
        [] as [u64; 0],
        "the primary presented nothing"
    );
    presented(&played.hub, &controller, 1, 2).await;
    assert_eq!(acks(&mut played).0, [2]);
}

/// In `full`, a `Resume` that supersedes the passthrough primary before
/// its old connection is seen to drop serves it V, and the acks fall back to `salsa frame` alone
/// at once, without waiting for its next `Done`. The old connection's `Detach` is stale
/// and changes nothing.
#[tokio::test]
async fn acks_fall_back_when_the_passthrough_primary_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut old, link) = Conn::new();
    let (mut played, controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    display(&played, &start()).await;
    for n in 2..=6 {
        display(&played, &frame(n)).await;
    }
    frame_done(&played, 6).await;
    presented(&played.hub, &controller, 1, 3).await;
    assert_eq!(acks(&mut played).0, [3], "the primary is the slower");

    // The page resumes while the server still holds its old connection.
    let (_new, link) = Conn::new();
    let attach = played
        .hub
        .resume(
            controller.clone(),
            "key".into(),
            0,
            Egress::Passthrough,
            None,
            link,
        )
        .await
        .expect("the primary resumes")
        .0;
    settle(&played.hub).await;
    assert!(
        old.take()
            .iter()
            .any(|e| matches!(e, ConnEvent::Superseded)),
        "the old connection is superseded"
    );
    assert_eq!(acks(&mut played).0, [6], "salsa frame alone, at once");
    let video = video_stats(&mut played).await;
    assert_eq!(video["pacing"], "frame");
    assert_eq!(video["viewers"]["v"], 1);
    assert_eq!(video["viewers"]["passthrough"], 0);

    // The old connection's late Detach is stale; salsa frame alone paces from here.
    played
        .hub
        .send(Cmd::Detach {
            viewer_id: controller.clone(),
            generation: 1,
        })
        .await;
    settle(&played.hub).await;
    assert_eq!(acks(&mut played).0, [] as [u64; 0]);
    display(&played, &frame(7)).await;
    frame_done(&played, 7).await;
    assert_eq!(acks(&mut played).0, [7]);
    assert!(attach.generation > 1);
}

/// The holds the hub sent `salsa encode` since the last call.
/// The holds of `rung` sent `salsa encode` since the last call.
fn holds(played: &mut PlayedHub, rung: salsa_ipc::encode::Rung) -> Vec<bool> {
    let sent = super::video_tests::encoded(played);
    super::video_tests::holds_of(&sent, rung)
}

/// In `full`, `salsa encode` encodes nothing while no V viewer is attached, so a
/// passthrough opener's session encodes nothing nobody takes. Per rung: a V joiner starts
/// the watch rung; once it leaves, the rung is held; back, it lets it go and asks for a key frame
/// (under the 2 s rule). An opener over V runs its native rung, never held while attached.
#[tokio::test(start_paused = true)]
async fn the_encoder_is_held_without_a_v_viewer() {
    use salsa_ipc::encode::{Level, Rung, ToEncode};
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (_conn, link) = Conn::new();
    let (mut played, _, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    assert_eq!(
        super::video_tests::encoded(&mut played),
        [],
        "no rung runs from the start"
    );
    let (_viewer, link) = Conn::new();
    let attach = played
        .hub
        .join("jkt".into(), link, Egress::V)
        .await
        .unwrap();
    settle(&played.hub).await;
    assert_eq!(
        super::video_tests::encoded(&mut played),
        [ToEncode::Start {
            rung: Rung::Watch,
            level: Level::Full
        }],
        "a joiner over V starts the watch rung, and nothing of the native one"
    );
    super::video_tests::rung_key(&played, Rung::Watch, 1).await;
    played
        .hub
        .send(Cmd::Detach {
            viewer_id: attach.viewer_id.clone(),
            generation: attach.generation,
        })
        .await;
    settle(&played.hub).await;
    assert_eq!(
        holds(&mut played, Rung::Watch),
        [true],
        "held again without a V viewer"
    );
    // An away V viewer counts as none; back, it asks for a key frame and lets it go.
    tokio::time::advance(Duration::from_secs(2)).await;
    let (_viewer, link) = Conn::new();
    let attach = played
        .hub
        .join("jkt".into(), link, Egress::V)
        .await
        .unwrap();
    settle(&played.hub).await;
    let sent = super::video_tests::encoded(&mut played);
    assert_eq!(super::video_tests::holds_of(&sent, Rung::Watch), [false]);
    assert_eq!(super::video_tests::keyframes(&sent, Rung::Watch), 1);
    super::video_tests::rung_au(&played, Rung::Watch, 2, super::video_tests::Au::Key).await;
    played
        .hub
        .send(Cmd::Visibility {
            viewer_id: attach.viewer_id.clone(),
            generation: attach.generation,
            state: Visibility::Away,
        })
        .await;
    settle(&played.hub).await;
    assert_eq!(holds(&mut played, Rung::Watch), [true], "away is no viewer");
    played
        .hub
        .send(Cmd::Visibility {
            viewer_id: attach.viewer_id.clone(),
            generation: attach.generation,
            state: Visibility::Hidden,
        })
        .await;
    settle(&played.hub).await;
    assert_eq!(
        super::video_tests::encoded(&mut played),
        [],
        "hidden while away changes nothing"
    );
    tokio::time::advance(Duration::from_secs(2)).await;
    played
        .hub
        .send(Cmd::Visibility {
            viewer_id: attach.viewer_id.clone(),
            generation: attach.generation,
            state: Visibility::Visible,
        })
        .await;
    settle(&played.hub).await;
    let sent = super::video_tests::encoded(&mut played);
    assert_eq!(super::video_tests::holds_of(&sent, Rung::Watch), [false]);
    assert_eq!(super::video_tests::keyframes(&sent, Rung::Watch), 1);
    assert_eq!(
        super::video_tests::holds_of(&sent, Rung::Native),
        [] as [bool; 0]
    );

    // An opener over V: its native rung starts, and is never held while it is attached.
    let (_v, link) = Conn::new();
    let (mut played, _, _) = rdp_desktop(state.audit.clone(), false, Egress::V, link).await;
    display(&played, &start()).await;
    let sent = super::video_tests::encoded(&mut played);
    assert_eq!(
        sent,
        [ToEncode::Start {
            rung: Rung::Native,
            level: Level::Full
        }]
    );
}

/// From the passthrough slot, a `Presented` that isn't greater than the
/// last, or names a frame the hub hasn't sent that attachment, closes its connection (4000,
/// `bad feedback`); another slot's is ignored.
#[tokio::test]
async fn presented_is_checked() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (mut played, controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    display(&played, &start()).await;
    display(&played, &frame(2)).await;
    frame_done(&played, 2).await;
    conn.take();
    acks(&mut played);
    // Ahead of the frames sent.
    presented(&played.hub, &controller, 1, 3).await;
    assert!(bad_feedback(&conn.take()), "a frame not sent");
    assert_eq!(acks(&mut played).0, [] as [u64; 0]);
    // In order, then the same again, then one lower.
    presented(&played.hub, &controller, 1, 2).await;
    assert!(!bad_feedback(&conn.take()));
    assert_eq!(acks(&mut played).0, [2]);
    presented(&played.hub, &controller, 1, 2).await;
    assert!(bad_feedback(&conn.take()), "not greater than the last");
    presented(&played.hub, &controller, 1, 1).await;
    assert!(bad_feedback(&conn.take()), "lower than the last");
    // A stale generation's is ignored.
    presented(&played.hub, &controller, 9, 1).await;
    assert!(!bad_feedback(&conn.take()));
    // A V viewer's is ignored: no close, and no ack.
    let (mut viewer, link) = Conn::new();
    let attach = played
        .hub
        .join("jkt".into(), link, Egress::V)
        .await
        .unwrap();
    display(&played, &frame(3)).await;
    frame_done(&played, 3).await;
    acks(&mut played);
    presented(&played.hub, &attach.viewer_id, attach.generation, 3).await;
    presented(&played.hub, &attach.viewer_id, attach.generation, 99).await;
    assert!(!bad_feedback(&viewer.take()));
    assert_eq!(acks(&mut played).0, [] as [u64; 0]);

    // After a continuing resume, the frames sent on the old attachment count as sent
    // to the new one, and the old connection's Presented is stale.
    drop(conn.take());
    played
        .hub
        .send(Cmd::Detach {
            viewer_id: controller.clone(),
            generation: 1,
        })
        .await;
    settle(&played.hub).await;
    // The client holds the stream through frame 3's FrameEnd: messages 1-7, 8-10, 11-13.
    let (mut new, link) = Conn::new();
    let (resumed, seq) = played
        .hub
        .resume(
            controller.clone(),
            "key".into(),
            0,
            Egress::Passthrough,
            Some(13),
            link,
        )
        .await
        .unwrap();
    assert_eq!(seq, Some(13));
    presented(&played.hub, &controller, 1, 3).await;
    presented(&played.hub, &controller, resumed.generation, 3).await;
    assert!(!bad_feedback(&new.take()), "frame 3 counts as sent");
    presented(&played.hub, &controller, resumed.generation, 4).await;
    assert!(bad_feedback(&new.take()), "frame 4 wasn't sent");

    // The connection maps it to a protocol error, 4000 `bad feedback`.
    assert_eq!(
        crate::swp::close_code::PROTOCOL_ERROR,
        4000,
        "the protocol error's code"
    );
}

/// A lean session refuses `Join`, and a `Resume` without a usable `display_seq`, with
/// `lean_session`; when its opener's connection drops it lingers for the session linger and then
/// ends, audited `session.closed` with reason `linger`; and it ends `client_closed` at once at a
/// `Close`.
#[tokio::test]
async fn lean_session_ends_when_its_primary_leaves() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let reasons = async |state: &crate::AppState| -> Vec<(String, String)> {
        state.audit.written().await;
        state
            .db
            .run(|s| s.audit_entries(0))
            .await
            .unwrap()
            .into_iter()
            .filter(|e| e.action == "session.closed")
            .map(|e| (e.subject, e.detail["reason"].as_str().unwrap().to_owned()))
            .collect()
    };

    // A drop: the session lingers (1.5 s here), refusing what can't continue, then ends.
    let (mut conn, link) = Conn::new();
    let (mut played, controller, _) = super::testing::rdp_desktop_lingering(
        state.audit.clone(),
        true,
        Egress::Passthrough,
        link,
        Duration::from_millis(1500),
    )
    .await;
    let id = played.hub.clone();
    for egress in [Egress::Passthrough, Egress::V, Egress::Rects] {
        assert_eq!(attach_refused(&id, egress), Some("lean_session"));
        assert_eq!(resume_refused(&id, egress, None), Some("lean_session"));
    }
    display(&played, &start()).await;
    conn.take();
    let dropped = tokio::time::Instant::now();
    played
        .hub
        .send(Cmd::Detach {
            viewer_id: controller.clone(),
            generation: 1,
        })
        .await;
    settle(&played.hub).await;
    // A resume from a message the buffer doesn't hold is refused, and nothing attaches.
    let (_late, link) = Conn::new();
    let refused = played
        .hub
        .resume(
            controller.clone(),
            "key".into(),
            0,
            Egress::Passthrough,
            Some(99),
            link,
        )
        .await;
    assert_eq!(refused.unwrap_err(), "lean_session");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!played.hub.is_closed(), "it lingers");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !played.hub.is_closed() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the lean session didn't end"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(dropped.elapsed() >= Duration::from_millis(1500));
    acks(&mut played);
    let closed = reasons(&state).await;
    assert_eq!(closed.len(), 1, "{closed:?}");
    assert_eq!(closed[0].1, "linger");

    // A Close.
    let (mut conn, link) = Conn::new();
    let (played, controller, _) =
        rdp_desktop(state.audit.clone(), true, Egress::Passthrough, link).await;
    settle(&played.hub).await;
    conn.take();
    played
        .hub
        .send(Cmd::Close {
            viewer_id: controller,
            generation: 1,
        })
        .await;
    match conn.next().await {
        ConnEvent::Closed(c) => assert_eq!(c.reason, CloseReason::ClientClosed),
        other => panic!("expected Closed, got {other:?}"),
    }
    let closed = reasons(&state).await;
    assert_eq!(closed.len(), 2, "{closed:?}");
    assert_eq!(closed[1].1, "client_closed");

    // A full session's opener that drops lingers, as before.
    let (_conn, link) = Conn::new();
    let (played, controller, _) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    played
        .hub
        .send(Cmd::Detach {
            viewer_id: controller,
            generation: 1,
        })
        .await;
    settle(&played.hub).await;
    assert!(!played.hub.is_closed(), "a full session lingers");
}
