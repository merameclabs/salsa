//! The `Epoch` hub tests: a `full` primary's return to passthrough at an `Epoch`, who
//! returns and who doesn't, forced `Epoch`s and their idle rule and answer,
//! `display_seq` across a stream's `Epoch`s, and D6's acks. The hubs are
//! real; their adapter and display processes are played ([`super::testing`]).

use std::time::Duration;

use salsa_ipc::encode::ToEncode;
use salsa_ipc::{FromAdapter, PointerInput, ToAdapter};
use salsa_proto::control::Egress;
use salsa_proto::display::{DisplayMessage as D, EpochReason};

use super::passthrough_tests::{
    bad_feedback, dev_state, display, frame, frame_done, presented, start, video_stats,
};
use super::primary_tests::{
    ch16, ch17, detach, done, encode_delta, encode_key, encoded, lost, received, resume, sent,
    take, visibility,
};
use super::testing::{Conn, PlayedHub, rdp_desktop_with, settle};
use super::*;

/// These hubs force `Epoch`s: their host resets in-channel (`RdpEpochs::InChannel`).
async fn rdp_desktop(
    audit: Arc<crate::audit::Audit>,
    lean: bool,
    egress: Egress,
    link: Link,
) -> (
    PlayedHub,
    String,
    Option<mpsc::UnboundedReceiver<salsa_ipc::frame::ToFrame>>,
) {
    let (linger, mode) = (Duration::from_secs(60), crate::epochs::RdpEpochs::InChannel);
    rdp_desktop_with(audit, lean, egress, link, linger, Vec::new(), mode).await
}

/// A full session of a host that makes no `Epoch` when asked (`RdpEpochs::Off`): a `salsa
/// frame` a second behind its passthrough primary can't be detached there, and paces the acks
/// again (D6's `both`).
async fn unresetting_desktop(
    audit: Arc<crate::audit::Audit>,
    link: Link,
) -> (
    PlayedHub,
    String,
    Option<mpsc::UnboundedReceiver<salsa_ipc::frame::ToFrame>>,
) {
    let (linger, mode) = (Duration::from_secs(60), crate::epochs::RdpEpochs::Off);
    rdp_desktop_with(
        audit,
        false,
        Egress::Passthrough,
        link,
        linger,
        Vec::new(),
        mode,
    )
    .await
}

/// A host's in-channel reset: `Epoch{n, reset}`, the layout and surface again, and frame `f`.
fn reset_epoch(n: u64, f: u64) -> Vec<D> {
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

/// Whether the hub sent the adapter a `NewEpoch` since the last look, and the `FramesDone`s.
fn new_epochs(played: &mut PlayedHub) -> usize {
    sent(played)
        .2
        .iter()
        .filter(|m| matches!(m, ToAdapter::NewEpoch))
        .count()
}

async fn answer(played: &PlayedHub, started: bool) {
    played
        .events
        .send(Event::Message(FromAdapter::EpochAnswer { started }))
        .await
        .unwrap();
    settle(&played.hub).await;
}

async fn pointer(hub: &Hub, x: u16) {
    hub.input(ToAdapter::Pointer(PointerInput {
        x,
        y: 1,
        buttons: 0,
        wheel: None,
        relative: None,
    }))
    .await;
    settle(hub).await;
}

/// A full session whose opener is over passthrough, its stream started, and `salsa encode`'s
/// first key frame sent: the hub, the opener's id and its connection.
async fn opened(state: &crate::AppState) -> (PlayedHub, String, Conn) {
    let (mut conn, link) = Conn::new();
    let (played, controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    display(&played, &start()).await;
    encode_key(&played, 1).await;
    take(&mut conn);
    (played, controller, conn)
}

/// The opener away past its grace, then visible again: V.
async fn away_and_back(played: &PlayedHub, controller: &str, generation: u64) {
    visibility(&played.hub, controller, generation, Visibility::Away).await;
    visibility(&played.hub, controller, generation, Visibility::Visible).await;
}

/// An opener lapsed by away, shown again (V), gets channel 16 from the next `Epoch` on, its first
/// message that `Epoch`; no channel 17 follows; its new stream's `Received` and `Presented` are
/// checked; the encoder is held with no V viewer left. The same after `Lost`, and after a resume
/// served V.
#[tokio::test]
async fn a_primary_on_v_returns_at_the_next_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    for how in ["away", "lost", "resume"] {
        let (mut played, controller, mut conn) = opened(&state).await;
        let hub = played.hub.clone();
        let generation = match how {
            "away" => {
                away_and_back(&played, &controller, 1).await;
                1
            }
            "lost" => {
                lost(&hub, &controller, 1).await;
                1
            }
            _ => {
                detach(&hub, &controller, 1).await;
                let (answer, new) = resume(&hub, &controller, Egress::Passthrough, None).await;
                let (attach, seq) = answer.expect("served");
                assert_eq!(seq, None, "{how}: served V");
                conn = new;
                attach.generation
            }
        };
        let video = video_stats(&mut played).await;
        assert_eq!(video["viewers"]["v"], 1, "{how}");
        assert_eq!(video["epochs"]["returning"], true, "{how}");
        sent(&mut played);
        // V first: its key frame, then the forced Epoch's NewEpoch.
        encode_key(&played, 2).await;
        assert_eq!(
            new_epochs(&mut played),
            1,
            "{how}: a NewEpoch once V is keyed"
        );
        let events = take(&mut conn);
        assert_eq!(
            ch17(&events).len(),
            2,
            "{how}: the VideoConfig and key frame"
        );
        assert!(ch16(&events).is_empty(), "{how}");
        played.encoded();
        // salsa frame keeps up: one a second behind the returned primary would be detached (D6).
        super::degraded_tests::composed(&played, 1).await;
        // The host resets: the Epoch's batch goes to the slot, from the Epoch on.
        display(&played, &reset_epoch(2, 3)).await;
        answer(&played, true).await;
        let events = take(&mut conn);
        assert_eq!(ch16(&events), encoded(&reset_epoch(2, 3)), "{how}");
        assert!(ch17(&events).is_empty(), "{how}");
        assert!(
            played.encoded().contains(&ToEncode::Hold {
                rung: salsa_ipc::encode::Rung::Native,
                held: true
            }),
            "{how}: no V viewer holds the encoder"
        );
        encode_delta(&played, 3).await;
        assert!(
            ch17(&conn.take()).is_empty(),
            "{how}: no channel 17 after it"
        );
        display(&played, &frame(4)).await;
        super::degraded_tests::composed(&played, 4).await;
        assert_eq!(ch16(&take(&mut conn)), encoded(&frame(4)), "{how}");
        let video = video_stats(&mut played).await;
        assert_eq!(video["viewers"]["passthrough"], 1, "{how}");
        assert_eq!(video["viewers"]["v"], 0, "{how}");
        assert_eq!(video["epochs"]["forced"], 1, "{how}");
        assert_eq!(video["epochs"]["count"], 2, "{how}");
        assert_eq!(video["epochs"]["capable"], true, "{how}");
        assert_eq!(video["epochs"]["returning"], false, "{how}");
        assert_eq!(
            video["primary"]["sent"], 4,
            "{how}: the new stream's frames"
        );
        assert_eq!(video["primary"]["resumes"], 0, "{how}: a new primary");
        // The new stream's feedback is checked.
        received(&hub, &controller, generation, 3).await;
        presented(&hub, &controller, generation, 3).await;
        assert!(!bad_feedback(&conn.take()), "{how}");
        presented(&hub, &controller, generation, 9).await;
        assert!(bad_feedback(&conn.take()), "{how}: a frame not sent it");
    }
}

/// A joiner, a hidden or detached opener, an opener whose last `Open` or `Resume` asked for `v`,
/// and a `lean` session's slot don't switch at an `Epoch`.
#[tokio::test]
async fn only_the_opener_asking_for_passthrough_returns() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;

    // A joiner who asked for passthrough is served V, and stays V at an Epoch.
    let (mut played, _controller, _conn) = opened(&state).await;
    let hub = played.hub.clone();
    let (mut joiner, link) = Conn::new();
    let attach = hub
        .join("jkt".into(), link, Egress::Passthrough)
        .await
        .unwrap();
    settle(&hub).await;
    encode_key(&played, 2).await;
    joiner.take();
    display(&played, &reset_epoch(2, 3)).await;
    assert!(ch16(&joiner.take()).is_empty(), "a joiner");
    let video = video_stats(&mut played).await;
    assert_eq!(video["viewers"]["v"], 1);
    assert_eq!(video["epochs"]["returning"], false);
    assert_eq!(new_epochs(&mut played), 0);
    let _ = attach;

    // The opener on V, hidden; then detached: neither switches.
    let (mut played, controller, mut conn) = opened(&state).await;
    let hub = played.hub.clone();
    away_and_back(&played, &controller, 1).await;
    visibility(&hub, &controller, 1, Visibility::Hidden).await;
    encode_key(&played, 2).await;
    take(&mut conn);
    display(&played, &reset_epoch(2, 3)).await;
    assert!(ch16(&take(&mut conn)).is_empty(), "a hidden opener");
    assert_eq!(video_stats(&mut played).await["epochs"]["returning"], false);
    detach(&hub, &controller, 1).await;
    display(&played, &reset_epoch(3, 4)).await;
    let video = video_stats(&mut played).await;
    assert_eq!(video["epochs"]["returning"], false, "a detached opener");
    assert_eq!(video["viewers"]["passthrough"], 0);
    assert_eq!(new_epochs(&mut played), 0);

    // An opener that asked for V; and a passthrough opener that resumed asking for V.
    let (mut conn, link) = Conn::new();
    let (mut played, _controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::V, link).await;
    display(&played, &start()).await;
    encode_key(&played, 1).await;
    take(&mut conn);
    display(&played, &reset_epoch(2, 2)).await;
    assert!(ch16(&take(&mut conn)).is_empty(), "an opener over V");
    assert_eq!(video_stats(&mut played).await["epochs"]["returning"], false);
    let (mut played, controller, _conn) = opened(&state).await;
    let hub = played.hub.clone();
    detach(&hub, &controller, 1).await;
    let (answer, mut conn) = resume(&hub, &controller, Egress::V, None).await;
    answer.expect("served");
    encode_key(&played, 2).await;
    take(&mut conn);
    display(&played, &reset_epoch(2, 3)).await;
    assert!(
        ch16(&take(&mut conn)).is_empty(),
        "a resume that asked for V"
    );
    assert_eq!(video_stats(&mut played).await["epochs"]["returning"], false);
    assert_eq!(new_epochs(&mut played), 0);

    // Lean: its slot is passthrough or nothing, and never returning.
    let (mut conn, link) = Conn::new();
    let (mut played, _controller, _) =
        rdp_desktop(state.audit.clone(), true, Egress::Passthrough, link).await;
    display(&played, &start()).await;
    take(&mut conn);
    display(&played, &reset_epoch(2, 2)).await;
    assert_eq!(ch16(&take(&mut conn)), encoded(&reset_epoch(2, 2)));
    let video = video_stats(&mut played).await;
    assert_eq!(video["epochs"]["returning"], false);
    assert_eq!(video["epochs"]["count"], 2);
    assert_eq!(new_epochs(&mut played), 0);
}

/// Legacy RDP hosts: a host that draws without the graphics pipeline (`Legacy` before `Opened`)
/// serves its opener V from the start, though it asked for passthrough, and the opener never
/// returns, even where the host makes `Epoch`s in-channel; a resume over passthrough with a
/// `display_seq` is served V too. No browser draws its bitmaps.
#[tokio::test]
async fn a_legacy_hosts_opener_is_served_v_and_never_returns() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (linger, mode) = (Duration::from_secs(60), crate::epochs::RdpEpochs::InChannel);
    let (mut played, controller, _frame) = rdp_desktop_with(
        state.audit.clone(),
        false,
        Egress::Passthrough,
        link,
        linger,
        vec![FromAdapter::Legacy],
        mode,
    )
    .await;
    let hub = played.hub.clone();
    settle(&hub).await;
    let video = video_stats(&mut played).await;
    assert_eq!(video["viewers"]["v"], 1, "the opener is on V at Opened");
    assert_eq!(video["viewers"]["passthrough"], 0);
    display(&played, &start()).await;
    encode_key(&played, 1).await;
    let events = take(&mut conn);
    assert!(ch16(&events).is_empty(), "no display stream to the opener");
    assert_eq!(ch17(&events).len(), 2, "the VideoConfig and key frame");
    assert_eq!(video_stats(&mut played).await["epochs"]["returning"], false);
    assert_eq!(new_epochs(&mut played), 0, "no Epoch is forced for it");
    detach(&hub, &controller, 1).await;
    let (answer, mut conn) = resume(&hub, &controller, Egress::Passthrough, Some(0)).await;
    let (_attach, seq) = answer.expect("served");
    assert_eq!(seq, None, "a resume is served V");
    encode_key(&played, 2).await;
    display(&played, &frame(2)).await;
    assert!(ch16(&take(&mut conn)).is_empty(), "a resumed opener");
    let video = video_stats(&mut played).await;
    assert_eq!(video["viewers"]["passthrough"], 0);
    assert_eq!(video["epochs"]["returning"], false);
    assert_eq!(new_epochs(&mut played), 0);
}

/// RemoteFX inside GFX (RemoteFX and NSCodec): a GFX session's `Legacy` after `Opened` says its
/// host is about to send what only `salsa frame` draws. The passthrough opener continues over V
/// before the next display message, and never returns at a later `Epoch`; a second `Legacy`
/// changes nothing. A lean session, with no `salsa frame`, ends `display_lost`.
#[tokio::test]
async fn remotefx_inside_gfx_serves_the_opener_v_from_then_on() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    // As `opened`, keeping `salsa frame`'s side: V asks it for a still.
    let (mut conn, link) = Conn::new();
    let (mut played, _controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    display(&played, &start()).await;
    encode_key(&played, 1).await;
    take(&mut conn);
    display(&played, &frame(2)).await;
    assert!(
        !ch16(&take(&mut conn)).is_empty(),
        "passthrough before Legacy"
    );
    for _ in 0..2 {
        played
            .events
            .send(Event::Message(FromAdapter::Legacy))
            .await
            .unwrap();
        settle(&played.hub).await;
    }
    display(&played, &frame(3)).await;
    encode_key(&played, 2).await;
    let events = take(&mut conn);
    assert!(ch16(&events).is_empty(), "no display stream after Legacy");
    assert!(!ch17(&events).is_empty(), "V");
    display(&played, &reset_epoch(3, 4)).await;
    assert!(ch16(&take(&mut conn)).is_empty(), "never back at an Epoch");
    let video = video_stats(&mut played).await;
    assert_eq!(video["viewers"]["passthrough"], 0);
    assert_eq!(video["viewers"]["v"], 1);
    assert_eq!(video["epochs"]["returning"], false);
    assert_eq!(new_epochs(&mut played), 0);

    let (mut conn, link) = Conn::new();
    let (played, _controller, _frame) =
        rdp_desktop(state.audit.clone(), true, Egress::Passthrough, link).await;
    display(&played, &start()).await;
    played
        .events
        .send(Event::Message(FromAdapter::Legacy))
        .await
        .unwrap();
    settle(&played.hub).await;
    let closed = conn.take().into_iter().find_map(|e| match e {
        ConnEvent::Closed(c) => Some(c.reason),
        _ => None,
    });
    assert_eq!(closed, Some(salsa_proto::control::CloseReason::DisplayLost));
}

/// A kept desktop's record says so at once when its host starts to send RemoteFX: the next
/// edge, which adopts the session from the record, must not return its opener to a passthrough
/// stream no browser draws.
#[tokio::test]
async fn remotefx_inside_gfx_is_in_the_kept_record_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    super::testing::KEEPABLE.with(|k| k.set(true));
    let (_conn, link) = Conn::new();
    let (played, _controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    super::testing::KEEPABLE.with(|k| k.set(false));
    display(&played, &start()).await;
    let framed_only = async || {
        let record = played.hub.kept().await?;
        Some(record.desktop.expect("a desktop's record").framed_only)
    };
    assert_ne!(framed_only().await, Some(true), "before Legacy");
    played
        .events
        .send(Event::Message(FromAdapter::Legacy))
        .await
        .unwrap();
    settle(&played.hub).await;
    assert_eq!(framed_only().await, Some(true), "kept as Legacy came");
}

/// Input within 1 s holds the `NewEpoch`, and 10 s of returning sends it anyway; no `NewEpoch`
/// goes while the returning slot awaits its V key frame, even after 10 s, and it goes once the hub
/// routes that key frame.
#[tokio::test(start_paused = true)]
async fn forced_epochs_wait_for_an_idle_moment() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;

    // No key frame for 11 s: no NewEpoch; the key frame, and it goes at once.
    let (mut played, controller, _conn) = opened(&state).await;
    let hub = played.hub.clone();
    away_and_back(&played, &controller, 1).await;
    sent(&mut played);
    tokio::time::advance(Duration::from_secs(11)).await;
    settle(&hub).await;
    assert_eq!(new_epochs(&mut played), 0, "it awaits its V key frame");
    pointer(&hub, 5).await;
    encode_key(&played, 2).await;
    assert_eq!(
        new_epochs(&mut played),
        1,
        "keyed, and returning for 10 s: input doesn't hold it"
    );

    // Input within 1 s holds it; a quiet second sends it.
    let (mut played, controller, _conn) = opened(&state).await;
    let hub = played.hub.clone();
    away_and_back(&played, &controller, 1).await;
    pointer(&hub, 5).await;
    encode_key(&played, 2).await;
    assert_eq!(new_epochs(&mut played), 0, "input 0 s ago");
    tokio::time::advance(Duration::from_millis(600)).await;
    pointer(&hub, 6).await;
    tokio::time::advance(Duration::from_millis(600)).await;
    settle(&hub).await;
    assert_eq!(new_epochs(&mut played), 0, "input 600 ms ago");
    tokio::time::advance(Duration::from_millis(500)).await;
    settle(&hub).await;
    assert_eq!(
        new_epochs(&mut played),
        1,
        "a quiet second: the run loop woke"
    );

    // Constant input: 10 s of returning sends it anyway.
    let (mut played, controller, _conn) = opened(&state).await;
    let hub = played.hub.clone();
    away_and_back(&played, &controller, 1).await;
    let started = tokio::time::Instant::now();
    pointer(&hub, 0).await;
    encode_key(&played, 2).await;
    assert_eq!(new_epochs(&mut played), 0, "input 0 s ago");
    let mut sent_at = None;
    for n in 0..30 {
        // `encode_key` and `pointer` settle; the hub's own clock is the paused one.
        pointer(&hub, n).await;
        if new_epochs(&mut played) > 0 {
            sent_at = Some(started.elapsed());
            break;
        }
        tokio::time::advance(Duration::from_millis(500)).await;
        settle(&hub).await;
        if new_epochs(&mut played) > 0 {
            sent_at = Some(started.elapsed());
            break;
        }
    }
    let at = sent_at.expect("sent within 15 s");
    assert!(
        at >= Duration::from_millis(9_000) && at <= Duration::from_millis(10_500),
        "{at:?}"
    );
}

/// `EpochAnswer{started: false}`, or no answer in 10 s, makes `capable` false; no `NewEpoch`
/// follows in the session; the slot stays V and keeps its key frames; a natural `Epoch` still
/// returns it.
#[tokio::test(start_paused = true)]
async fn a_refused_epoch_leaves_the_primary_on_v() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    for refusal in ["false", "timeout"] {
        let (mut played, controller, mut conn) = opened(&state).await;
        let hub = played.hub.clone();
        away_and_back(&played, &controller, 1).await;
        encode_key(&played, 2).await;
        assert_eq!(new_epochs(&mut played), 1, "{refusal}");
        if refusal == "false" {
            answer(&played, false).await;
        } else {
            tokio::time::advance(Duration::from_secs(9)).await;
            settle(&hub).await;
            let video = video_stats(&mut played).await;
            assert_eq!(video["epochs"]["asking"], true, "{refusal}");
            assert_eq!(video["epochs"]["capable"], serde_json::Value::Null);
            tokio::time::advance(Duration::from_secs(2)).await;
            settle(&hub).await;
        }
        let video = video_stats(&mut played).await;
        assert_eq!(video["epochs"]["capable"], false, "{refusal}");
        assert_eq!(video["epochs"]["refused"], 1, "{refusal}");
        assert_eq!(video["epochs"]["forced"], 0, "{refusal}");
        assert_eq!(video["epochs"]["returning"], true, "{refusal}");
        // Never asked again: not after 20 minutes, a Lost, and its key frame.
        tokio::time::advance(Duration::from_secs(1200)).await;
        settle(&hub).await;
        lost(&hub, &controller, 1).await;
        encode_key(&played, 3).await;
        assert_eq!(new_epochs(&mut played), 0, "{refusal}");
        // It stays V, and keeps its key frames.
        take(&mut conn);
        encode_delta(&played, 4).await;
        encode_key(&played, 5).await;
        let events = take(&mut conn);
        assert_eq!(ch17(&events).len(), 3, "{refusal}");
        assert!(ch16(&events).is_empty(), "{refusal}");
        // A host's own reset still returns it.
        display(&played, &reset_epoch(2, 3)).await;
        assert_eq!(
            ch16(&take(&mut conn)),
            encoded(&reset_epoch(2, 3)),
            "{refusal}: a natural Epoch"
        );
        assert_eq!(video_stats(&mut played).await["viewers"]["passthrough"], 1);
    }
}

/// A passthrough primary across a later `Epoch` keeps counting, and a continuing resume whose
/// `display_seq` lies after that `Epoch`, or before it within the buffer, replays exactly the
/// messages after it. A returned primary's stream counts from its `Epoch`.
#[tokio::test]
async fn display_seq_counts_across_epochs_within_a_stream() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (mut played, controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await; // messages 1-7
    display(&played, &frame(2)).await; // 8-10
    display(&played, &reset_epoch(2, 3)).await; // 11-17: the Epoch is message 11
    display(&played, &frame(4)).await; // 18-20
    take(&mut conn);
    let mut all: Vec<Vec<u8>> = encoded(&start());
    all.extend(encoded(&frame(2)));
    all.extend(encoded(&reset_epoch(2, 3)));
    all.extend(encoded(&frame(4)));
    assert_eq!(all.len(), 20);
    let mut generation = 1;
    // Before the Epoch (11), then after it; each resume confirms what it holds.
    for seq in [9u64, 12, 17] {
        detach(&hub, &controller, generation).await;
        let (answer, mut new) = resume(&hub, &controller, Egress::Passthrough, Some(seq)).await;
        let (attach, echoed) = answer.expect("served");
        assert_eq!(echoed, Some(seq), "within the buffer");
        generation = attach.generation;
        assert_eq!(
            ch16(&take(&mut new)),
            all[seq as usize..].to_vec(),
            "exactly the messages after {seq}"
        );
    }
    assert_eq!(video_stats(&mut played).await["primary"]["resumes"], 3);

    // A returned primary's stream starts at its Epoch, message 1.
    let (mut played, controller, mut conn) = opened(&state).await;
    let hub = played.hub.clone();
    away_and_back(&played, &controller, 1).await;
    encode_key(&played, 2).await;
    display(&played, &reset_epoch(2, 3)).await; // the new stream's 1-7
    answer(&played, true).await;
    display(&played, &frame(4)).await; // 8-10
    take(&mut conn);
    detach(&hub, &controller, 1).await;
    let (answer, mut new) = resume(&hub, &controller, Egress::Passthrough, Some(7)).await;
    assert_eq!(answer.expect("served").1, Some(7));
    assert_eq!(ch16(&take(&mut new)), encoded(&frame(4)));
    assert_eq!(video_stats(&mut played).await["viewers"]["passthrough"], 1);
}

/// With a visible primary, `FramesDone` follows the egress pacer past `salsa frame`'s `Done`
/// while the lag is under 1 s, and, on a host that can't make the `Epoch` a detached `salsa frame`
/// would wait for, holds at `Done` once it reaches 1 s (paused clock); `pacing` is `primary` then
/// `both`; `FramesDone` never falls.
#[tokio::test(start_paused = true)]
async fn acks_run_ahead_of_salsa_frame_within_its_second() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (mut played, controller, _frame) = unresetting_desktop(state.audit.clone(), link).await;
    let hub = played.hub.clone();
    let mut all = Vec::new();
    display(&played, &start()).await;
    for n in 2..=4 {
        display(&played, &frame(n)).await;
    }
    take(&mut conn);
    settle(&hub).await;
    all.extend(done(&mut played));
    assert_eq!(
        all.last(),
        Some(&4),
        "the egress pacer, ahead of salsa frame's nothing"
    );
    // The client keeps up: nothing of the primary's is overdue or backlogged.
    received(&hub, &controller, 1, 4).await;
    presented(&hub, &controller, 1, 4).await;
    // 900 ms on, salsa frame still trails, within its second.
    tokio::time::advance(Duration::from_millis(900)).await;
    display(&played, &frame(5)).await;
    take(&mut conn);
    settle(&hub).await;
    let got = done(&mut played);
    assert_eq!(got, [5], "within its second");
    all.extend(got);
    // At 1 s: both pace, and the acks hold at salsa frame's Done.
    tokio::time::advance(Duration::from_millis(100)).await;
    display(&played, &frame(6)).await;
    take(&mut conn);
    settle(&hub).await;
    assert_eq!(
        done(&mut played),
        [] as [u64; 0],
        "held: salsa frame a second behind"
    );
    frame_done(&played, 2).await;
    assert_eq!(
        done(&mut played),
        [] as [u64; 0],
        "2 is behind the acks: they never fall"
    );
    // Still behind (frame 3's FrameEnd went a second ago).
    received(&hub, &controller, 1, 6).await;
    presented(&hub, &controller, 1, 6).await;
    assert_eq!(done(&mut played), [] as [u64; 0]);
    // It catches up: the egress pacer again, at once.
    frame_done(&played, 6).await;
    let got = done(&mut played);
    assert_eq!(got, [6]);
    all.extend(got);
    assert!(all.windows(2).all(|w| w[0] < w[1]), "never falls: {all:?}");
    let _ = controller;
}

/// The pacing the stats show while `salsa frame` trails: `primary` within its second, `both` from
/// it on where it can't be detached, with its lag and newest `Done`, read when the request
/// reaches the hub.
#[tokio::test(start_paused = true)]
async fn the_stats_show_salsa_frames_lag() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (mut played, _controller, _frame) = unresetting_desktop(state.audit.clone(), link).await;
    display(&played, &start()).await;
    take(&mut conn);
    frame_done(&played, 1).await;
    let video = video_stats(&mut played).await;
    assert_eq!(video["pacing"], "primary");
    assert_eq!(video["frame_done"], 1);
    assert_eq!(video["frame_lag_ms"], 0.0);
    display(&played, &frame(2)).await;
    tokio::time::advance(Duration::from_millis(400)).await;
    let video = video_stats(&mut played).await;
    assert_eq!(video["pacing"], "primary");
    let lag = video["frame_lag_ms"].as_f64().unwrap();
    assert!((400.0..1000.0).contains(&lag), "{lag}");
    // The stats' own wait passed a second on the paused clock.
    let video = video_stats(&mut played).await;
    assert_eq!(video["pacing"], "both");
    assert!(video["frame_lag_ms"].as_f64().unwrap() >= 1000.0);
}

/// Legacy RDP hosts: a failed open says why beside its code only where a person is told more than
/// the code. A lean session's legacy host, `legacy`; a host that draws with what Salsa doesn't
/// relay, `drawing`; NLA's refusals, nothing, so the page's words for them stand.
#[test]
fn an_unsupported_hosts_open_says_why() {
    use crate::hub::{legacy_lean, open_failed_message};
    let unsupported = FailCode::TargetUnsupported;
    assert_eq!(
        open_failed_message(unsupported, &legacy_lean()).as_deref(),
        Some("legacy")
    );
    let orders = salsa_ipc::unsupported(salsa_ipc::UNSUPPORTED_DRAWING, "drawing orders");
    assert_eq!(
        open_failed_message(unsupported, &orders).as_deref(),
        Some("drawing")
    );
    assert_eq!(
        open_failed_message(unsupported, "the RDP server doesn't offer NLA: legacy: x"),
        None
    );
    // Only target_unsupported's.
    assert_eq!(
        open_failed_message(FailCode::TargetProtocol, &legacy_lean()),
        None
    );
    // A computer that waits for an admin: target_unreachable's `waiting`,
    // and no other word of a dial's.
    let unreachable = FailCode::TargetUnreachable;
    let waiting = salsa_ipc::unreachable(salsa_ipc::UNREACHABLE_WAITING, "pc-1 waits");
    assert_eq!(
        open_failed_message(unreachable, &waiting).as_deref(),
        Some("waiting")
    );
    // A computer whose Salsa client isn't connected: `offline`.
    let offline = salsa_ipc::unreachable(salsa_ipc::UNREACHABLE_OFFLINE, "pc-1's client");
    assert_eq!(
        open_failed_message(unreachable, &offline).as_deref(),
        Some("offline")
    );
    assert_eq!(open_failed_message(unreachable, &legacy_lean()), None);
    assert_eq!(
        open_failed_message(unreachable, "10.0.0.1:5900: refused"),
        None
    );
    assert_eq!(open_failed_message(unsupported, &waiting), None);
}

/// A broker's redirect that wasn't followed says why beside its code, each
/// word with its own code; a session host's pin never as `presented`, which the page would offer
/// as the target's (the broker's) pin.
#[test]
fn a_redirect_not_followed_says_why() {
    use crate::hub::open_failed_message;
    for (code, why) in salsa_ipc::REDIRECT_WHYS {
        let message = salsa_ipc::redirect(why, "rdsh9.corp.example");
        assert_eq!(open_failed_message(code, &message).as_deref(), Some(why));
        assert_eq!(open_failed_message(FailCode::Internal, &message), None);
    }
    let pin = salsa_ipc::redirect(
        salsa_ipc::REDIRECT_PIN,
        &format!("the session host's SHA-256 is {}", "ab".repeat(32)),
    );
    assert_eq!(
        open_failed_message(FailCode::CertificateMismatch, &pin).as_deref(),
        Some("session_host_pin")
    );
    // A target's own mismatch still names what it presented.
    let presented = format!("presented {}", "ab".repeat(32));
    assert_eq!(
        open_failed_message(FailCode::CertificateMismatch, &presented),
        Some(presented.clone())
    );
}
