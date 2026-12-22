//! The audio hub tests: a desktop session's sound reaches the slots that asked for it, with the
//! frame before as `red`, never past the backpressure mark. The hubs are real; their adapter is
//! played ([`super::testing`]). The connections' side is `crate::quic`'s tests.

use salsa_ipc::{AudioFrame, FromAdapter, VIEWER_BACKPRESSURE_BYTES};
use salsa_proto::control::Egress;

use super::passthrough_tests::dev_state;
use super::primary_tests::resume;
use super::testing::{Conn, PlayedHub, rdp_desktop, settle};
use super::*;

/// The adapter sends frame `seq`, whose packet is `[seq; 3]`.
async fn sound(played: &PlayedHub, seq: u64) {
    played
        .events
        .send(Event::Message(FromAdapter::Audio(AudioFrame {
            seq,
            data: vec![seq as u8; 3],
            aac: None,
        })))
        .await
        .unwrap();
    settle(&played.hub).await;
}

/// The sound a connection got: each frame's seq, and its `red`'s first byte.
fn heard(conn: &mut Conn) -> Vec<(u64, Option<u8>)> {
    conn.take()
        .into_iter()
        .filter_map(|e| match e {
            ConnEvent::Audio(f) => {
                assert_eq!(*f.data, vec![f.seq as u8; 3]);
                Some((f.seq, f.red.map(|r| r[0])))
            }
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn audio_reaches_only_the_slots_that_asked() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut asked, link) = Conn::with_audio();
    let (mut played, controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::V, link).await;
    let hub = played.hub.clone();
    // A viewer that didn't ask, and one that did.
    let (mut quiet, link) = Conn::new();
    hub.join("key".into(), link, Egress::V).await.unwrap();
    let (mut other, link) = Conn::with_audio();
    let other_queue = link.queued.clone();
    hub.join("key".into(), link, Egress::V).await.unwrap();
    settle(&hub).await;
    for c in [&mut asked, &mut quiet, &mut other] {
        c.take();
    }

    // Frames 1 and 2, then 4: `red` is the frame before, when it is the one before.
    for seq in [1, 2, 4, 5] {
        sound(&played, seq).await;
    }
    let want = [(1, None), (2, Some(1)), (4, None), (5, Some(4))];
    assert_eq!(heard(&mut asked), want);
    assert_eq!(heard(&mut other), want);
    assert!(heard(&mut quiet).is_empty());
    // Audio isn't counted in the queue.
    assert_eq!(other_queue.get(), 0);

    // A slot over the backpressure mark misses frames, counted dropped; the others don't.
    other_queue.add(VIEWER_BACKPRESSURE_BYTES);
    sound(&played, 6).await;
    assert_eq!(heard(&mut asked), [(6, Some(5))]);
    assert!(heard(&mut other).is_empty());
    assert_eq!(hub.audio_out.json(0)["dropped"], 1);
    other_queue.sub(VIEWER_BACKPRESSURE_BYTES);
    sound(&played, 7).await;
    assert_eq!(heard(&mut other), [(7, Some(6))]);
    asked.take();

    // A Resume without `audio` stops them; one with it starts them again.
    let (_, mut resumed) = resume(&hub, &controller, Egress::V, None).await;
    sound(&played, 8).await;
    assert!(heard(&mut resumed).is_empty());
    assert_eq!(heard(&mut other), [(8, Some(7))]);
    let (mut again, link) = Conn::with_audio();
    let resumed_again = hub
        .resume(controller.clone(), "key".into(), 0, Egress::V, None, link)
        .await;
    assert!(resumed_again.is_ok());
    settle(&hub).await;
    again.take();
    sound(&played, 9).await;
    assert_eq!(heard(&mut again), [(9, Some(8))]);
    other.take();

    // A connection that stops taking sound (a stalled WebSocket over a still desktop, whose
    // queue stays under the mark) holds 1 s of it at most; the rest is dropped, counted, and it
    // gets frames again once it takes them.
    let first = 100;
    let over = 10;
    for seq in first..first + AUDIO_QUEUE_FRAMES + over {
        sound(&played, seq).await;
        again.take();
    }
    assert_eq!(hub.audio_out.json(0)["dropped"], 1 + over);
    let got = heard(&mut other);
    assert_eq!(got.len() as u64, AUDIO_QUEUE_FRAMES);
    assert_eq!(got.last().unwrap().0, first + AUDIO_QUEUE_FRAMES - 1);
    sound(&played, 200).await;
    assert_eq!(heard(&mut other), [(200, None)]);
    again.take();

    // The adapter heard none of it: sound goes one way.
    assert!(played.inputs().is_empty());
}

/// AAC passthrough: an AAC frame reaches the slots that play AAC alone, with its config and no
/// `red`; a slot that plays Opus alone misses it, counted unplayable, and gets the Opus frames
/// around it. The Opus frame after an AAC one has no `red`: the frame before wasn't Opus.
#[tokio::test]
async fn aac_frames_reach_only_the_slots_that_play_aac() {
    use salsa_proto::control::AudioCodec;
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut aac, link) = Conn::with_codec(AudioCodec::Aac);
    let (played, _controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::V, link).await;
    let hub = played.hub.clone();
    let (mut opus, link) = Conn::with_audio();
    hub.join("key".into(), link, Egress::V).await.unwrap();
    settle(&hub).await;
    aac.take();
    opus.take();
    let send = |seq: u64, codec: Option<Vec<u8>>| {
        let events = played.events.clone();
        async move {
            events
                .send(Event::Message(FromAdapter::Audio(AudioFrame {
                    seq,
                    data: vec![seq as u8; 3],
                    aac: codec,
                })))
                .await
                .unwrap();
        }
    };
    send(1, None).await;
    send(2, Some(vec![0x12, 0x10])).await;
    send(3, Some(vec![0x12, 0x10])).await;
    send(4, None).await;
    settle(&hub).await;
    let got = |conn: &mut Conn| -> Vec<(u64, bool, bool)> {
        conn.take()
            .into_iter()
            .filter_map(|e| match e {
                ConnEvent::Audio(f) => Some((f.seq, f.aac.is_some(), f.red.is_some())),
                _ => None,
            })
            .collect()
    };
    assert_eq!(
        got(&mut aac),
        [
            (1, false, false),
            (2, true, false),
            (3, true, false),
            (4, false, false)
        ]
    );
    assert_eq!(got(&mut opus), [(1, false, false), (4, false, false)]);
    assert_eq!(hub.audio_out.json(0)["unplayable"], 2);
}

/// AAC passthrough: `OpenRdp.audio_aac` is set when the person who opens an rdp desktop plays AAC
/// (`Open.audio` `aac`), not when they play Opus alone or asked for no sound, and never for an
/// agent's session, which has no sound.
#[test]
fn open_audio_aac_reaches_a_persons_rdp_adapter_alone() {
    use salsa_ipc::{ClipboardPolicy, GfxProfile, NamedSecret, Secret, ToAdapter};
    use salsa_proto::control::AudioCodec;
    let aac_of = |audio: Option<AudioCodec>, agent: bool| {
        let mut password = Some(NamedSecret {
            name: "desk-pw".into(),
            value: Secret::new(b"pw".to_vec()),
        });
        let opening = desktop_opening(
            &super::keyboard_tests::target(salsa_control::inventory::TargetKind::Rdp),
            &mut password,
            (1280, 800),
            ClipboardPolicy::from_mode("off").unwrap(),
            GfxProfile::Text,
            None,
            None,
            60,
        )
        .unwrap()
        .with_audio(audio);
        match open_message(opening, password, "v-1", agent, None) {
            ToAdapter::OpenRdp { audio_aac, .. } => audio_aac,
            other => panic!("expected OpenRdp, got {other:?}"),
        }
    };
    assert!(aac_of(Some(AudioCodec::Aac), false));
    assert!(!aac_of(Some(AudioCodec::Opus), false));
    assert!(!aac_of(None, false));
    assert!(!aac_of(Some(AudioCodec::Aac), true));
}
