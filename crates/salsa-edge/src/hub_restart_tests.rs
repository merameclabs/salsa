//! The display restart's hub tests: a full desktop's display that fails restarts at the next
//! `Epoch` (a VNC refresh, an rdp host's in-channel reset) and the session goes on: its V slot gets
//! the new `salsa encode`'s key frame, numbered on; the frames no `salsa frame` takes are acked;
//! an agent's query waits for the new `salsa frame`; and a host that makes no `Epoch`, a restart
//! that can't start and a display that keeps failing end the session `display_failed`. The hubs
//! are real; their adapter and display processes are played ([`super::testing`]).

use std::time::Duration;

use salsa_ipc::control::ProcessKind;
use salsa_ipc::encode::{Rung, ToEncode};
use salsa_ipc::frame::{FromFrame, ObserveRequest, ToFrame};
use salsa_ipc::{FromAdapter, ToAdapter};
use salsa_proto::control::{CloseReason, Egress};
use salsa_proto::display::{DisplayMessage as D, EpochReason};

use super::passthrough_tests::{dev_state, display, frame, frame_done, start, video_stats};
use super::restart_hub::{MAX_RESTARTS, RESTART_WINDOW, Restart};
use super::testing::{Conn, PlayedHub, restartable_desktop, settle, vnc_desktop};
use super::video_tests::{Au, V, rung_au, rung_key, v_of};
use super::*;

/// The display of `played` fails: its `process` died.
async fn failed(played: &PlayedHub, link: u64, process: ProcessKind) {
    played
        .events
        .send(Event::DisplayFailed {
            link,
            process,
            detail: "it was killed by signal 9".into(),
        })
        .await
        .unwrap();
    settle(&played.hub).await;
}

/// The adapter's `NewEpoch`s and `FramesDone`s' frames since the last call.
fn adapter_got(played: &mut PlayedHub) -> (usize, Vec<u64>) {
    let (mut epochs, mut acks) = (0, Vec::new());
    while let Ok(m) = played.adapter.try_recv() {
        match m {
            ToAdapter::NewEpoch => epochs += 1,
            ToAdapter::FramesDone { frame, .. } => acks.push(frame),
            _ => {}
        }
    }
    (epochs, acks)
}

/// What the hub sent a display's `salsa frame`: its display batches' first messages, and the
/// rest.
fn frame_got(rx: &mut mpsc::UnboundedReceiver<ToFrame>) -> (Vec<D>, Vec<ToFrame>) {
    let (mut firsts, mut other) = (Vec::new(), Vec::new());
    while let Ok(m) = rx.try_recv() {
        match m {
            ToFrame::Display(b) => firsts.push(D::decode(&b[0]).expect("a display message")),
            m => other.push(m),
        }
    }
    (firsts, other)
}

/// The host's refresh: its `Epoch` and repaint, frame `n`.
fn refresh(n: u64) -> Vec<D> {
    let mut m = start();
    m[0] = D::Epoch {
        epoch: 2,
        reason: EpochReason::Refresh,
    };
    m[4] = D::FrameBegin { frame: n };
    m[6] = D::FrameEnd { frame: n };
    m
}

fn closed(events: &[ConnEvent]) -> Option<CloseReason> {
    events.iter().find_map(|e| match e {
        ConnEvent::Closed(c) => Some(c.reason),
        _ => None,
    })
}

/// A VNC desktop's `salsa frame` dies: the other process is stopped, new ones are asked for, and
/// the adapter for an `Epoch`; `salsa frame` gets the stream from that `Epoch` on. The opener's
/// V stream goes on at the new `salsa encode`'s key frame, its number on from the last one; a
/// stopped display's late failure is no one's, and the session never closes.
#[tokio::test(start_paused = true)]
async fn a_vnc_desktop_s_display_restarts_at_the_next_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let (mut played, _, mut next) = restartable_desktop(
        state.audit.clone(),
        false,
        crate::epochs::RdpEpochs::Off,
        Egress::V,
        link,
    )
    .await;
    display(&played, &start()).await;
    frame_done(&played, 1).await;
    rung_key(&played, Rung::Native, 1).await;
    rung_au(&played, Rung::Native, 2, Au::Ref).await;
    assert_eq!(
        v_of(&opener.take()),
        [V::Config, V::Frame(1, true), V::Frame(2, false)]
    );
    let old = played.link;
    failed(&played, old, ProcessKind::Frame).await;
    let (_, other) = frame_got(played.frame.as_mut().expect("played"));
    assert!(other.contains(&ToFrame::Shutdown), "the old one stops");
    assert_eq!(
        adapter_got(&mut played).0,
        1,
        "the adapter is asked for an Epoch"
    );
    let v = video_stats(&mut played).await;
    assert_eq!(v["restart"]["state"], "epoch");
    assert_eq!(v["restart"]["restarts"], 1);
    assert_eq!(v["class"], "full");

    // The old display's other process's failure is no one's.
    failed(&played, old, ProcessKind::Encode).await;
    assert_eq!(video_stats(&mut played).await["restart"]["restarts"], 1);

    // Before the Epoch the new salsa frame gets nothing; from it, all.
    display(&played, &frame(2)).await;
    assert!(frame_got(&mut next.frame).0.is_empty());
    display(&played, &refresh(3)).await;
    let (firsts, _) = frame_got(&mut next.frame);
    assert!(
        matches!(firsts[..], [D::Epoch { epoch: 2, .. }]),
        "{firsts:?}"
    );
    assert_eq!(
        video_stats(&mut played).await["restart"]["state"],
        "composing"
    );
    frame_done(&played, 3).await;
    assert_eq!(video_stats(&mut played).await["restart"]["state"], "none");

    // The new salsa encode starts the opener's rung; its first key frame reaches the opener,
    // numbered on from the last access unit it had.
    let started = next.encode.try_recv().map(|m| {
        matches!(
            m,
            ToEncode::Start {
                rung: Rung::Native,
                ..
            }
        )
    });
    assert_eq!(
        started,
        Ok(true),
        "the new salsa encode starts the native rung"
    );
    rung_key(&played, Rung::Native, 1).await;
    rung_au(&played, Rung::Native, 2, Au::Ref).await;
    let events = opener.take();
    assert_eq!(
        v_of(&events),
        [V::Config, V::Frame(3, true), V::Frame(4, false)]
    );
    assert_eq!(closed(&events), None, "the session goes on");

    // Its new display's failure restarts it again, but no display is played for that one: the
    // restart can't start, and the session ends.
    failed(&played, next.id, ProcessKind::Encode).await;
    assert_eq!(closed(&opener.take()), Some(CloseReason::DisplayFailed));
}

/// An agent's observation and tile query sent to the `salsa frame` that died, and one asked
/// while the display restarts, all go to the new one once it has composed its first picture,
/// and are answered.
#[tokio::test(start_paused = true)]
async fn an_agent_s_queries_wait_for_the_restarted_salsa_frame() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (_opener, link) = Conn::new();
    let (mut played, _, mut next) = restartable_desktop(
        state.audit.clone(),
        false,
        crate::epochs::RdpEpochs::Off,
        Egress::V,
        link,
    )
    .await;
    display(&played, &start()).await;
    frame_done(&played, 1).await;
    let hub = played.hub.clone();
    let observe = |h: Hub| async move {
        h.observe(ObserveRequest {
            id: 0,
            region: None,
            box_width: 64,
            box_height: 64,
            cursor: None,
            max_bytes: 1024,
            unless_frame: None,
            blank: Vec::new(),
            inks: Vec::new(),
        })
        .await
    };
    let first = tokio::spawn(observe(hub.clone()));
    let tiles = tokio::spawn({
        let h = hub.clone();
        async move { h.tiles(None, Vec::new()).await }
    });
    settle(&hub).await;
    let (_, asked) = frame_got(played.frame.as_mut().expect("played"));
    assert_eq!(asked.len(), 2, "{asked:?}");
    failed(&played, played.link, ProcessKind::Frame).await;
    let second = tokio::spawn(observe(hub.clone()));
    settle(&hub).await;
    display(&played, &refresh(2)).await;
    let (_, other) = frame_got(&mut next.frame);
    assert!(
        other.is_empty(),
        "nothing before its first picture: {other:?}"
    );
    frame_done(&played, 2).await;
    let (_, other) = frame_got(&mut next.frame);
    let mut answered = 0;
    for m in other {
        let answer = match m {
            ToFrame::Observe(r) => FromFrame::Observation(salsa_ipc::frame::Observation {
                id: r.id,
                frame: 2,
                width: 64,
                height: 64,
                region: None,
                age_ms: 0,
                image: None,
                omitted: None,
                tiles: Vec::new(),
                cells: Vec::new(),
                inks: Vec::new(),
            }),
            ToFrame::Tiles { id, .. } => FromFrame::Tiles(salsa_ipc::frame::TileHashes {
                id,
                frame: 2,
                width: 64,
                height: 64,
                hashes: Vec::new(),
                inks: Vec::new(),
                around: None,
                places: Vec::new(),
            }),
            m => panic!("unexpected {m:?}"),
        };
        answered += 1;
        played.events.send(Event::Frame(answer)).await.unwrap();
    }
    assert_eq!(answered, 3);
    assert!(first.await.unwrap().is_some());
    assert!(second.await.unwrap().is_some());
    assert!(tiles.await.unwrap().is_some());
}

/// An rdp desktop whose host resets in-channel restarts as a VNC one does, and the frames no
/// `salsa frame` takes meanwhile are acked: the host isn't left waiting. A refused `Epoch` ends
/// the session `display_failed`.
#[tokio::test(start_paused = true)]
async fn an_rdp_desktop_that_resets_in_channel_restarts_and_its_frames_are_acked() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let (mut played, _, mut next) = restartable_desktop(
        state.audit.clone(),
        true,
        crate::epochs::RdpEpochs::InChannel,
        Egress::V,
        link,
    )
    .await;
    display(&played, &start()).await;
    frame_done(&played, 1).await;
    assert_eq!(adapter_got(&mut played).1, [1]);
    failed(&played, played.link, ProcessKind::Frame).await;
    assert_eq!(adapter_got(&mut played).0, 1);
    display(&played, &frame(2)).await;
    display(&played, &frame(3)).await;
    assert_eq!(
        adapter_got(&mut played).1,
        [2, 3],
        "acked with no salsa frame"
    );
    display(&played, &refresh(4)).await;
    played
        .events
        .send(Event::Message(FromAdapter::EpochAnswer { started: true }))
        .await
        .unwrap();
    settle(&played.hub).await;
    assert!(
        adapter_got(&mut played).1.is_empty(),
        "frame 4 waits for salsa frame"
    );
    frame_done(&played, 4).await;
    assert_eq!(adapter_got(&mut played).1, [4]);
    assert_eq!(frame_got(&mut next.frame).0.len(), 1);
    assert_eq!(closed(&opener.take()), None);

    // A host that refuses the restart's Epoch: the session ends.
    let (mut opener, link) = Conn::new();
    let (played, _, _next) = restartable_desktop(
        state.audit.clone(),
        true,
        crate::epochs::RdpEpochs::InChannel,
        Egress::V,
        link,
    )
    .await;
    display(&played, &start()).await;
    failed(&played, played.link, ProcessKind::Encode).await;
    played
        .events
        .send(Event::Message(FromAdapter::EpochAnswer { started: false }))
        .await
        .unwrap();
    settle(&played.hub).await;
    assert_eq!(closed(&opener.take()), Some(CloseReason::DisplayFailed));

    // No answer in 10 s ends it too.
    let (mut opener, link) = Conn::new();
    let (played, _, _next) = restartable_desktop(
        state.audit.clone(),
        true,
        crate::epochs::RdpEpochs::InChannel,
        Egress::V,
        link,
    )
    .await;
    display(&played, &start()).await;
    failed(&played, played.link, ProcessKind::Frame).await;
    tokio::time::sleep(crate::epochs::ANSWER_TIMEOUT + Duration::from_millis(10)).await;
    settle(&played.hub).await;
    assert_eq!(closed(&opener.take()), Some(CloseReason::DisplayFailed));
}

/// An rdp desktop whose host makes its `Epoch`s by ARC reconnects (its probe found no in-channel
/// reset: every Windows Server) restarts as one that resets in-channel does, the session going on.
/// The reconnect's answer may take longer than a re-advertise's: unanswered at 10 s, the session
/// goes on; at 30 s, it ends `display_failed`.
#[tokio::test(start_paused = true)]
async fn an_rdp_desktop_whose_host_reconnects_by_arc_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let reconnect = crate::epochs::RdpEpochs::Reconnect;
    let (mut opener, link) = Conn::new();
    let (mut played, _, mut next) =
        restartable_desktop(state.audit.clone(), true, reconnect, Egress::V, link).await;
    display(&played, &start()).await;
    frame_done(&played, 1).await;
    assert_eq!(adapter_got(&mut played).1, [1]);
    failed(&played, played.link, ProcessKind::Frame).await;
    assert_eq!(
        adapter_got(&mut played).0,
        1,
        "the adapter is asked for an Epoch"
    );
    display(&played, &frame(2)).await;
    assert_eq!(adapter_got(&mut played).1, [2], "acked with no salsa frame");
    tokio::time::sleep(crate::epochs::ANSWER_TIMEOUT + Duration::from_millis(10)).await;
    settle(&played.hub).await;
    assert_eq!(closed(&opener.take()), None, "a reconnect takes longer");
    display(&played, &refresh(3)).await;
    played
        .events
        .send(Event::Message(FromAdapter::EpochAnswer { started: true }))
        .await
        .unwrap();
    settle(&played.hub).await;
    frame_done(&played, 3).await;
    assert_eq!(adapter_got(&mut played).1, [3]);
    assert_eq!(
        frame_got(&mut next.frame).0.len(),
        1,
        "salsa frame from the Epoch"
    );
    assert_eq!(closed(&opener.take()), None);

    // No answer in 30 s ends it.
    let (mut opener, link) = Conn::new();
    let (played, _, _next) =
        restartable_desktop(state.audit.clone(), true, reconnect, Egress::V, link).await;
    display(&played, &start()).await;
    failed(&played, played.link, ProcessKind::Frame).await;
    tokio::time::sleep(crate::epochs::RECONNECT_ANSWER_TIMEOUT + Duration::from_millis(10)).await;
    settle(&played.hub).await;
    assert_eq!(closed(&opener.take()), Some(CloseReason::DisplayFailed));
}

/// An rdp desktop whose host was never asked for an `Epoch` (no `salsa rdp probe --epoch`) ends
/// `display_failed` as before. A VNC desktop whose new display processes don't start ends so
/// too.
#[tokio::test(start_paused = true)]
async fn a_display_that_can_t_restart_ends_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let (mut played, _, _next) = restartable_desktop(
        state.audit.clone(),
        true,
        crate::epochs::RdpEpochs::Off,
        Egress::V,
        link,
    )
    .await;
    display(&played, &start()).await;
    failed(&played, played.link, ProcessKind::Frame).await;
    assert_eq!(closed(&opener.take()), Some(CloseReason::DisplayFailed));
    assert_eq!(adapter_got(&mut played).0, 0, "no Epoch asked");

    let (mut opener, link) = Conn::new();
    let (played, _) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    display(&played, &start()).await;
    failed(&played, played.link, ProcessKind::Frame).await;
    assert_eq!(closed(&opener.take()), Some(CloseReason::DisplayFailed));
}

/// At most [`MAX_RESTARTS`] restarts in [`RESTART_WINDOW`]: the next failure isn't restarted;
/// once the oldest is out of the window, one is again.
#[test]
fn restarts_are_bounded_in_their_window() {
    let mut r = Restart::default();
    let t0 = Instant::now();
    for i in 0..MAX_RESTARTS {
        assert!(r.admit(t0 + Duration::from_secs(i as u64)), "restart {i}");
    }
    assert!(!r.admit(t0 + Duration::from_secs(10)));
    assert!(!r.admit(t0 + RESTART_WINDOW - Duration::from_millis(1)));
    assert!(r.admit(t0 + RESTART_WINDOW));
    assert_eq!(r.restarts, MAX_RESTARTS as u64 + 1);
}

/// The audit track (`[recording] audit_track`): a full desktop's `salsa frame` is asked for it,
/// and again after its display restarts; its samples go to the recording as `audit` records, an
/// access unit too large for one as the track's end, and a display that fails ends it there too.
#[tokio::test(start_paused = true)]
async fn the_audit_track_goes_to_the_recording_and_ends_where_its_display_fails() {
    use salsa_ipc::frame::{AuditSample, MAX_AUDIT_ACCESS_UNIT};
    use salsa_rec::kind::AUDIT;
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (_opener, link) = Conn::new();
    super::testing::AUDIT_TRACK.with(|a| a.set(true));
    let (mut played, _, mut next) = restartable_desktop(
        state.audit.clone(),
        false,
        crate::epochs::RdpEpochs::Off,
        Egress::V,
        link,
    )
    .await;
    super::testing::AUDIT_TRACK.with(|a| a.set(false));
    let (_, other) = frame_got(played.frame.as_mut().expect("played"));
    assert!(other.contains(&ToFrame::Audit), "{other:?}");
    let sample = |s: AuditSample| Event::Frame(FromFrame::Audit(s));
    for s in [
        AuditSample::Size {
            width: 1024,
            height: 768,
            codec: salsa_ipc::encode::VideoCodec::Av1,
        },
        AuditSample::Video {
            key: true,
            data: vec![0, 0, 1, 0x65],
        },
        AuditSample::Video {
            key: false,
            data: vec![0; MAX_AUDIT_ACCESS_UNIT + 1],
        },
        AuditSample::Stopped,
    ] {
        played.events.send(sample(s)).await.unwrap();
    }
    settle(&played.hub).await;
    let audits = |played: &mut PlayedHub| {
        let mut got = Vec::new();
        while let Ok(m) = played.adapter.try_recv() {
            if let ToAdapter::Record {
                kind: AUDIT,
                payload,
            } = m
            {
                got.push(payload);
            }
        }
        got
    };
    assert_eq!(
        audits(&mut played),
        [
            // The size, and AV1's codec byte.
            vec![1, 4, 0, 3, 0, 1],
            vec![2, 1, 0, 0, 1, 0x65],
            vec![4],
            vec![4]
        ]
    );
    // Its display fails: the track ends there, and the restarted one's is asked for.
    failed(&played, played.link, ProcessKind::Frame).await;
    assert_eq!(audits(&mut played), [vec![4]]);
    let (_, other) = frame_got(&mut next.frame);
    assert!(other.contains(&ToFrame::Audit), "{other:?}");
}

/// Without the policy no audit track is asked for, and a stray sample isn't recorded.
#[tokio::test(start_paused = true)]
async fn no_audit_track_without_the_policy() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (_opener, link) = Conn::new();
    let (mut played, _) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    let (_, other) = frame_got(played.frame.as_mut().expect("played"));
    assert!(!other.contains(&ToFrame::Audit), "{other:?}");
    played
        .events
        .send(Event::Frame(FromFrame::Audit(
            salsa_ipc::frame::AuditSample::Stopped,
        )))
        .await
        .unwrap();
    settle(&played.hub).await;
    while let Ok(m) = played.adapter.try_recv() {
        assert!(!matches!(m, ToAdapter::Record { .. }), "{m:?}");
    }
}

/// Display checkpoints (`[recording] checkpoints`): a full desktop's `salsa frame` is asked for
/// them, and again after its display restarts; each part goes to the recording as a `checkpoint`
/// record, one over a record's size doesn't. Without the policy none is asked for, and a stray
/// part isn't recorded.
#[tokio::test(start_paused = true)]
async fn display_checkpoints_go_to_the_recording_by_the_policy() {
    use salsa_ipc::frame::MAX_CHECKPOINT_PART;
    use salsa_rec::kind::CHECKPOINT;
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (_opener, link) = Conn::new();
    super::testing::CHECKPOINTS.with(|a| a.set(true));
    let (mut played, _, mut next) = restartable_desktop(
        state.audit.clone(),
        false,
        crate::epochs::RdpEpochs::Off,
        Egress::V,
        link,
    )
    .await;
    super::testing::CHECKPOINTS.with(|a| a.set(false));
    let (_, other) = frame_got(played.frame.as_mut().expect("played"));
    assert!(other.contains(&ToFrame::Checkpoints), "{other:?}");
    assert!(!other.contains(&ToFrame::Audit), "{other:?}");
    for part in [vec![1, 2, 3], vec![0; MAX_CHECKPOINT_PART + 1]] {
        played
            .events
            .send(Event::Frame(FromFrame::Checkpoint(part)))
            .await
            .unwrap();
    }
    settle(&played.hub).await;
    let mut got = Vec::new();
    while let Ok(m) = played.adapter.try_recv() {
        if let ToAdapter::Record {
            kind: CHECKPOINT,
            payload,
        } = m
        {
            got.push(payload);
        }
    }
    assert_eq!(got, [vec![1, 2, 3]]);
    failed(&played, played.link, ProcessKind::Frame).await;
    let (_, other) = frame_got(&mut next.frame);
    assert!(other.contains(&ToFrame::Checkpoints), "{other:?}");

    // Without the policy.
    let (_opener, link) = Conn::new();
    let (mut played, _) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    let (_, other) = frame_got(played.frame.as_mut().expect("played"));
    assert!(!other.contains(&ToFrame::Checkpoints), "{other:?}");
    played
        .events
        .send(Event::Frame(FromFrame::Checkpoint(vec![1, 2, 3])))
        .await
        .unwrap();
    settle(&played.hub).await;
    while let Ok(m) = played.adapter.try_recv() {
        assert!(!matches!(m, ToAdapter::Record { .. }), "{m:?}");
    }
}

/// D6: a `salsa frame` a second behind a visible passthrough primary, on a host that resets
/// in-channel, is detached rather than let it hold the acks: its display stops, a new one waits
/// for the next `Epoch` the forced `Epoch`s' rules allow, the primary alone paces meanwhile, and
/// the new `salsa frame` takes the stream from that `Epoch`. A detach is no failure: it doesn't
/// count as a restart, and the session goes on.
#[tokio::test(start_paused = true)]
async fn salsa_frame_a_second_behind_a_passthrough_primary_detaches_until_an_epoch() {
    use super::passthrough_tests::presented;
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let (mut played, controller, mut next) = restartable_desktop(
        state.audit.clone(),
        true,
        crate::epochs::RdpEpochs::InChannel,
        Egress::Passthrough,
        link,
    )
    .await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    frame_done(&played, 1).await;
    // A watcher over V.
    let (mut watcher, link) = Conn::new();
    hub.join("jkw".into(), link, Egress::V).await.unwrap();
    settle(&hub).await;
    display(&played, &frame(2)).await;
    presented(&hub, &controller, 1, 2).await;
    assert_eq!(adapter_got(&mut played).1, [2], "the primary paces");
    assert_eq!(picture_notices(&mut watcher), [] as [&str; 0]);

    // salsa frame composes nothing more: 900 ms on, the acks still run ahead of it.
    tokio::time::advance(Duration::from_millis(900)).await;
    display(&played, &frame(3)).await;
    presented(&hub, &controller, 1, 3).await;
    assert_eq!(adapter_got(&mut played).1, [3], "within its second");
    let (_, other) = frame_got(played.frame.as_mut().expect("played"));
    assert!(!other.contains(&ToFrame::Shutdown));

    // A second behind frame 2: it detaches on its own, with no event, and a new display waits
    // for an Epoch, which the rules allow at once (the first forced one, nothing typed).
    tokio::time::advance(Duration::from_millis(150)).await;
    settle(&hub).await;
    let (_, other) = frame_got(played.frame.as_mut().expect("played"));
    assert!(other.contains(&ToFrame::Shutdown), "the old one stops");
    assert_eq!(adapter_got(&mut played).0, 1, "a forced Epoch is asked for");
    display(&played, &frame(4)).await;
    presented(&hub, &controller, 1, 4).await;
    assert_eq!(
        adapter_got(&mut played).1,
        [4],
        "the primary alone paces the acks"
    );
    assert!(
        frame_got(&mut next.frame).0.is_empty(),
        "nothing before the Epoch"
    );
    assert_eq!(
        picture_notices(&mut watcher),
        ["blocked"],
        "the watcher's picture is paused"
    );
    let v = video_stats(&mut played).await;
    assert_eq!(v["pacing"], "primary", "{v}");
    assert_eq!(v["restart"]["state"], "epoch");
    assert_eq!(v["restart"]["detached"], true);
    assert_eq!(v["restart"]["detaches"], 1);
    assert_eq!(v["restart"]["restarts"], 0, "a detach is no failure");

    // The host resets: the new salsa frame takes the stream from its Epoch, and is attached once
    // it composes.
    display(&played, &refresh(5)).await;
    played
        .events
        .send(Event::Message(FromAdapter::EpochAnswer { started: true }))
        .await
        .unwrap();
    settle(&hub).await;
    let (firsts, _) = frame_got(&mut next.frame);
    assert!(matches!(firsts[..], [D::Epoch { .. }]), "{firsts:?}");
    frame_done(&played, 5).await;
    assert_eq!(picture_notices(&mut watcher), ["allowed"], "and back");
    let v = video_stats(&mut played).await;
    assert_eq!(v["restart"]["state"], "none", "{v}");
    assert_eq!(v["restart"]["detached"], false);
    assert_eq!(v["epochs"]["forced"], 1);
    let events = opener.take();
    assert_eq!(closed(&events), None, "the session goes on");
    assert_eq!(
        pictures(events),
        [] as [&str; 0],
        "the primary's never paused"
    );
}

/// D6: the forced `Epoch`s' budget a detached `salsa frame` waits under spares only the visible
/// passthrough primary's picture. While the person types, the idle rule holds the detach's
/// `Epoch` back; once their page leaves, or is hidden, it is asked for at once, as a crash
/// restart's is, and the watchers' picture comes back.
#[tokio::test(start_paused = true)]
async fn a_detached_salsa_frame_s_epoch_is_asked_at_once_when_no_passthrough_primary_drives() {
    use super::passthrough_tests::presented;
    use super::primary_tests::{detach, visibility};
    use salsa_proto::feedback::Visibility;
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    for how in ["leaves", "hidden"] {
        let (_opener, link) = Conn::new();
        let (mut played, controller, mut next) = restartable_desktop(
            state.audit.clone(),
            true,
            crate::epochs::RdpEpochs::InChannel,
            Egress::Passthrough,
            link,
        )
        .await;
        let hub = played.hub.clone();
        display(&played, &start()).await;
        frame_done(&played, 1).await;
        let (mut watcher, link) = Conn::new();
        hub.join("jkw".into(), link, Egress::V).await.unwrap();
        settle(&hub).await;
        display(&played, &frame(2)).await;
        presented(&hub, &controller, 1, 2).await;

        // The person types 100 ms before salsa frame is a second behind frame 2.
        tokio::time::advance(Duration::from_millis(900)).await;
        hub.input(ToAdapter::Pointer(salsa_ipc::PointerInput {
            x: 3,
            y: 1,
            buttons: 0,
            wheel: None,
            relative: None,
        }))
        .await;
        settle(&hub).await;
        tokio::time::advance(Duration::from_millis(150)).await;
        settle(&hub).await;
        let (_, other) = frame_got(played.frame.as_mut().expect("played"));
        assert!(other.contains(&ToFrame::Shutdown), "{how}: detached");
        assert_eq!(adapter_got(&mut played).0, 0, "{how}: no idle moment yet");
        assert_eq!(picture_notices(&mut watcher), ["blocked"], "{how}");
        tokio::time::advance(Duration::from_millis(300)).await;
        settle(&hub).await;
        assert_eq!(
            adapter_got(&mut played).0,
            0,
            "{how}: the person still drives"
        );

        // No passthrough primary drives now: the Epoch is asked for with no wait.
        match how {
            "leaves" => detach(&hub, &controller, 1).await,
            _ => visibility(&hub, &controller, 1, Visibility::Hidden).await,
        }
        assert_eq!(adapter_got(&mut played).0, 1, "{how}: asked at once");
        let v = video_stats(&mut played).await;
        assert_eq!(v["pacing"], "frame", "{how}: {v}");
        assert_eq!(v["restart"]["state"], "epoch", "{how}");
        tokio::time::advance(Duration::from_secs(5)).await;
        settle(&hub).await;
        assert_eq!(adapter_got(&mut played).0, 0, "{how}: asked once");

        // The host resets, and the watcher's picture comes back.
        display(&played, &refresh(3)).await;
        played
            .events
            .send(Event::Message(FromAdapter::EpochAnswer { started: true }))
            .await
            .unwrap();
        settle(&hub).await;
        let (firsts, _) = frame_got(&mut next.frame);
        assert!(matches!(firsts[..], [D::Epoch { .. }]), "{how}: {firsts:?}");
        frame_done(&played, 3).await;
        assert_eq!(picture_notices(&mut watcher), ["allowed"], "{how}");
        let v = video_stats(&mut played).await;
        assert_eq!(v["restart"]["state"], "none", "{how}: {v}");
        assert_eq!(v["restart"]["detaches"], 1, "{how}");
    }
}

/// The actions of the `picture` notices a connection got since the last look.
fn picture_notices(conn: &mut Conn) -> Vec<&'static str> {
    pictures(conn.take())
}

/// The actions of the `picture` notices among `events`.
fn pictures(events: Vec<ConnEvent>) -> Vec<&'static str> {
    use salsa_proto::input::InputMessage;
    let mut out = Vec::new();
    for e in events {
        let ConnEvent::Desktop(messages, _) = e else {
            continue;
        };
        for (channel, payload) in messages {
            if channel == INPUT
                && let Ok(InputMessage::Notice(n)) = InputMessage::decode(&payload)
                && n.kind == "picture"
            {
                out.push(n.action.as_str());
            }
        }
    }
    out
}
