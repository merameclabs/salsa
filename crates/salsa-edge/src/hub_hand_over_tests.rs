//! The lease hand-over's hub tests: on an agent's rdp desktop whose host
//! resets in-channel, a lease hand-over is a V → passthrough transition. The person who takes it
//! over is on the native rung on V and comes to passthrough at the hand-over's `Epoch`; the one
//! who held it before, or who hands it back, is a watcher on V again. The hubs are real; their
//! adapter and display processes are played ([`super::testing`]).

use salsa_ipc::ToAdapter;
use salsa_ipc::encode::{FromEncode, Rung as EncodeRung, VideoColor};
use salsa_proto::control::Egress;

use super::degraded_tests::reset_epoch;
use super::passthrough_tests::{dev_state, display, presented, start, video_stats};
use super::primary_tests::{ch16, ch17, encoded, received, sent, take, visibility};
use super::promote_tests::epoch_answer;
use super::testing::{AGENT_RDP, Conn, PlayedHub, settle};
use super::*;
use crate::lease::Op;

/// `salsa encode`'s `Config` and key frame `n` on `rung`.
async fn key_on(played: &PlayedHub, rung: EncodeRung, n: u64) {
    let config = FromEncode::Config {
        rung,
        codec: "avc1.42e01f".into(),
        width: 64,
        height: 64,
        picture_width: 64,
        picture_height: 64,
        color: VideoColor::Bt709Full,
    };
    let frame = FromEncode::Frame {
        coded: None,
        rung,
        frame: n,
        source: 1,
        key: true,
        layer: 0,
        refine: false,
        data: vec![0, 0, 0, 1, 0x65],
        droppable: false,
    };
    for e in [config, frame] {
        played.events.send(Event::Encode(e)).await.unwrap();
    }
    settle(&played.hub).await;
}

/// The `NewEpoch`s the hub sent the adapter since the last look.
fn new_epochs(played: &mut PlayedHub) -> usize {
    sent(played)
        .2
        .iter()
        .filter(|m| matches!(m, ToAdapter::NewEpoch))
        .count()
}

/// Each attached slot's egress and rung, in the order the hub made them.
async fn slots(played: &mut PlayedHub) -> Vec<(String, String)> {
    let video = video_stats(played).await;
    video["slots"]
        .as_array()
        .expect("slots")
        .iter()
        .map(|s| {
            let rung = s["rung"].as_str().unwrap_or("none");
            (s["egress"].as_str().unwrap().to_owned(), rung.to_owned())
        })
        .collect()
}

fn pair(egress: &str, rung: &str) -> (String, String) {
    (egress.to_owned(), rung.to_owned())
}

/// Agent → person → person → agent, each watcher's page asking for passthrough as Salsa's does:
/// the holder goes from the watch rung to the native one, and to passthrough at a forced `Epoch`;
/// the next take-over's `Epoch` isn't held back by the forced `Epoch`s' ten minutes, and its old
/// holder goes back to V on the watch rung, as the last one does at the hand-back. A return of
/// the holder's own (back from away) is under the time rule again.
#[tokio::test(start_paused = true)]
async fn a_take_over_hands_the_holder_passthrough_and_a_hand_back_takes_it_away() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    AGENT_RDP.with(|r| r.set(Some(crate::epochs::RdpEpochs::InChannel)));
    let off = salsa_ipc::ClipboardPolicy::from_mode("off").unwrap();
    let (agent, mut played) =
        state
            .agents
            .insert_watched_desk_floor("dev", "desk", off, Some(false));
    let hub = played.hub.clone();
    display(&played, &start()).await;
    let (mut ann, link) = Conn::named("Ann");
    let a = hub
        .join("jka".into(), link, Egress::Passthrough)
        .await
        .unwrap();
    let (mut bob, link) = Conn::named("Bob");
    let b = hub
        .join("jkb".into(), link, Egress::Passthrough)
        .await
        .unwrap();
    settle(&hub).await;
    // Watchers: V on the watch rung, whatever they asked for.
    let watching = vec![pair("v", "watch"), pair("v", "watch")];
    assert_eq!(slots(&mut played).await, watching);
    key_on(&played, EncodeRung::Watch, 1).await;
    assert_eq!(
        ch17(&take(&mut ann)).len(),
        2,
        "the VideoConfig and key frame"
    );
    take(&mut bob);
    assert_eq!(new_epochs(&mut played), 0);

    // Ann takes over: the native rung, then at once (nothing typed) a forced Epoch.
    agent.lease.take_over("ann", &a.viewer_id).await.unwrap();
    settle(&hub).await;
    assert_eq!(
        slots(&mut played).await,
        vec![pair("v", "native"), pair("v", "watch")]
    );
    assert!(
        played.encoded().iter().any(|m| matches!(
            m,
            salsa_ipc::encode::ToEncode::Start {
                rung: EncodeRung::Native,
                ..
            }
        )),
        "the native rung starts"
    );
    assert_eq!(new_epochs(&mut played), 0, "not before its V key frame");
    key_on(&played, EncodeRung::Native, 2).await;
    assert_eq!(ch17(&take(&mut ann)).len(), 2);
    assert_eq!(new_epochs(&mut played), 1);

    // salsa frame keeps up: one a second behind Ann's passthrough would be detached (D6).
    super::degraded_tests::composed(&played, 1).await;
    // The host resets: Ann is on passthrough from the Epoch on, Bob on V.
    display(&played, &reset_epoch(2, 2)).await;
    epoch_answer(&played, true).await;
    super::degraded_tests::composed(&played, 2).await;
    assert_eq!(ch16(&take(&mut ann)), encoded(&reset_epoch(2, 2)));
    assert!(ch16(&take(&mut bob)).is_empty());
    received(&hub, &a.viewer_id, a.generation, 2).await;
    presented(&hub, &a.viewer_id, a.generation, 2).await;
    assert_eq!(
        slots(&mut played).await,
        vec![pair("passthrough", "none"), pair("v", "watch")]
    );
    // Her link paces the host's acks: `salsa frame` keeps up.
    let video = video_stats(&mut played).await;
    assert_eq!(video["pacing"], "primary", "{video}");
    assert_eq!(video["epochs"]["forced"], 1);

    // Bob takes it from her, within the forced Epochs' ten minutes: his hand-over's Epoch comes
    // all the same, and Ann is a watcher on V again.
    agent.lease.take_over("bob", &b.viewer_id).await.unwrap();
    settle(&hub).await;
    assert_eq!(
        slots(&mut played).await,
        vec![pair("v", "watch"), pair("v", "native")]
    );
    // salsa frame has a picture: Bob's masking still first.
    for id in super::video_tests::still_asks(&mut played) {
        super::video_tests::answer_still(&played, id, 2).await;
    }
    key_on(&played, EncodeRung::Native, 3).await;
    assert_eq!(
        ch17(&take(&mut bob)).len(),
        3,
        "the still, the VideoConfig and key frame"
    );
    assert_eq!(new_epochs(&mut played), 1);
    display(&played, &reset_epoch(3, 3)).await;
    epoch_answer(&played, true).await;
    super::degraded_tests::composed(&played, 3).await;
    assert_eq!(ch16(&take(&mut bob)), encoded(&reset_epoch(3, 3)));
    let events = take(&mut ann);
    assert!(ch16(&events).is_empty(), "no channel 16 to Ann on V");
    key_on(&played, EncodeRung::Watch, 4).await;
    assert_eq!(ch17(&take(&mut ann)).len(), 2, "the watch rung's key frame");
    received(&hub, &b.viewer_id, b.generation, 3).await;
    presented(&hub, &b.viewer_id, b.generation, 3).await;
    assert_eq!(
        slots(&mut played).await,
        vec![pair("v", "watch"), pair("passthrough", "none")]
    );

    // Bob's own return, from away, is no hand-over's: the time rule holds it.
    visibility(&hub, &b.viewer_id, b.generation, Visibility::Away).await;
    visibility(&hub, &b.viewer_id, b.generation, Visibility::Visible).await;
    key_on(&played, EncodeRung::Native, 5).await;
    assert_eq!(
        slots(&mut played).await,
        vec![pair("v", "watch"), pair("v", "native")]
    );
    tokio::time::advance(Duration::from_secs(30)).await;
    settle(&hub).await;
    assert_eq!(new_epochs(&mut played), 0, "within the ten minutes");
    assert_eq!(video_stats(&mut played).await["epochs"]["returning"], true);

    // He hands back: a watcher on V on the watch rung, and nothing returns.
    agent.lease.op(Op::HandBack, "bob").await;
    settle(&hub).await;
    assert_eq!(slots(&mut played).await, watching);
    let video = video_stats(&mut played).await;
    assert_eq!(video["epochs"]["returning"], false, "{video}");
    assert_eq!(video["pacing"], "frame", "{video}");
    tokio::time::advance(Duration::from_secs(700)).await;
    settle(&hub).await;
    assert_eq!(new_epochs(&mut played), 0);
}

/// A holder on passthrough whose connection drops resumes it within the replay bound as an
/// opener does, and hears the lease again with the role it holds: the controller's.
#[tokio::test(start_paused = true)]
async fn a_holder_on_passthrough_resumes_as_the_controller() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    AGENT_RDP.with(|r| r.set(Some(crate::epochs::RdpEpochs::InChannel)));
    let off = salsa_ipc::ClipboardPolicy::from_mode("off").unwrap();
    let (agent, mut played) =
        state
            .agents
            .insert_watched_desk_floor("dev", "desk", off, Some(false));
    let hub = played.hub.clone();
    display(&played, &start()).await;
    let (mut ann, link) = Conn::named("Ann");
    let a = hub
        .join("jka".into(), link, Egress::Passthrough)
        .await
        .unwrap();
    settle(&hub).await;
    agent.lease.take_over("ann", &a.viewer_id).await.unwrap();
    settle(&hub).await;
    key_on(&played, EncodeRung::Native, 1).await;
    assert_eq!(new_epochs(&mut played), 1);
    display(&played, &reset_epoch(2, 2)).await;
    epoch_answer(&played, true).await;
    super::degraded_tests::composed(&played, 2).await;
    let at_epoch = ch16(&take(&mut ann)).len() as u64;
    received(&hub, &a.viewer_id, a.generation, 2).await;

    // Her connection drops, and a new one continues the stream.
    hub.send(Cmd::Detach {
        viewer_id: a.viewer_id.clone(),
        generation: a.generation,
    })
    .await;
    settle(&hub).await;
    let (mut again, link) = Conn::named("Ann");
    let (attach, seq) = hub
        .resume(
            a.viewer_id.clone(),
            "jka".into(),
            0,
            Egress::Passthrough,
            Some(at_epoch),
            link,
        )
        .await
        .unwrap();
    assert_eq!(seq, Some(at_epoch), "it continues");
    assert_eq!(attach.role, Role::Controller);
    settle(&hub).await;
    let lease = again.take().iter().find_map(super::watch_tests::lease_of);
    assert_eq!(
        lease,
        Some((salsa_proto::control::LeaseState::Person, Role::Controller))
    );
    assert_eq!(slots(&mut played).await, vec![pair("passthrough", "none")]);
}
