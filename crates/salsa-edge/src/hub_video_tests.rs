//! The video hub tests: the rungs, per-watcher delivery on the watch rung, join key frames under
//! the 2 s rule, stills and the `stills` egress. The hubs are real; their adapter and display
//! processes are played ([`super::testing`]), and time is tokio's, paused.

use std::time::Duration;

use salsa_ipc::encode::{FromEncode, Level, Rung, ToEncode};
use salsa_ipc::frame::{FromFrame, Still, ToFrame};
use salsa_proto::control::Egress;
use salsa_proto::video::{StillReason, VideoMessage};

use super::passthrough_tests::{dev_state, video_stats};
use super::testing::{Conn, PlayedHub, settle, vnc_desktop};
use super::*;
use crate::budget::WatchLevel;

/// What a rung's access unit is, by its NAL headers.
#[derive(Debug, Clone, Copy)]
pub(super) enum Au {
    /// An IDR.
    Key,
    /// A P slice that is a reference (`nal_ref_idc` 2), of the base layer.
    Ref,
    /// A P slice that is a reference (`nal_ref_idc` 1) of the watch rung's middle layer (L1T3:
    /// layer 1).
    Mid,
    /// A P slice that isn't (`nal_ref_idc` 0): droppable, the watch rung's top layer.
    Drop,
}

/// `salsa encode`'s `Config` for `rung`.
pub(super) async fn rung_config(played: &PlayedHub, rung: Rung) {
    played
        .events
        .send(Event::Encode(FromEncode::Config {
            rung,
            codec: "avc1.42e01f".into(),
            width: 64,
            height: 64,
            picture_width: 64,
            picture_height: 64,
            color: salsa_ipc::encode::VideoColor::Bt709Full,
        }))
        .await
        .unwrap();
}

/// `salsa encode`'s access unit `n` of `rung`.
pub(super) async fn rung_au(played: &PlayedHub, rung: Rung, n: u64, au: Au) {
    rung_au_of(played, rung, n, au, 6).await;
}

/// [`rung_au`] of `len` bytes.
async fn rung_au_of(played: &PlayedHub, rung: Rung, n: u64, au: Au, len: usize) {
    let mut data = vec![0, 0, 0, 1, 0, 0x88];
    let (header, layer) = match au {
        Au::Key => (0x65, 0),
        Au::Ref => (0x41, 0),
        Au::Mid => (0x21, 1),
        Au::Drop => (0x01, 2),
    };
    played
        .events
        .send(Event::Encode(FromEncode::Frame {
            coded: None,
            rung,
            frame: n,
            source: 1,
            key: matches!(au, Au::Key),
            layer,
            droppable: matches!(au, Au::Drop),
            refine: false,
            data: {
                data[4] = header;
                data.resize(len, 0x88);
                data
            },
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
}

/// A new stream on `rung`: its `Config`, then key frame `n`.
pub(super) async fn rung_key(played: &PlayedHub, rung: Rung, n: u64) {
    rung_config(played, rung).await;
    rung_au(played, rung, n, Au::Key).await;
}

/// `salsa frame` composed frame `n` of a 1024 × 768 desktop.
pub(super) async fn done(played: &PlayedHub, n: u64) {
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

/// The still requests the hub sent `salsa frame` since the last call.
pub(super) fn still_asks(played: &mut PlayedHub) -> Vec<u64> {
    let mut out = Vec::new();
    if let Some(rx) = played.frame.as_mut() {
        while let Ok(m) = rx.try_recv() {
            if let ToFrame::Still { id } = m {
                out.push(id);
            }
        }
    }
    out
}

/// `salsa frame` answers still request `id` with a JPEG of frame `frame`.
pub(super) async fn answer_still(played: &PlayedHub, id: u64, frame: u64) {
    played
        .events
        .send(Event::Frame(FromFrame::Still(Still {
            id,
            frame,
            surface: (1024, 768),
            width: 960,
            height: 720,
            jpeg: Some(vec![0xFF, 0xD8, 1, 2, 3, 0xFF, 0xD9]),
        })))
        .await
        .unwrap();
    settle(&played.hub).await;
}

/// A connection's channel-17 messages, as the client sees them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum V {
    Config,
    Frame(u64, bool),
    Still(StillReason, u64),
}

pub(super) fn v_of(events: &[ConnEvent]) -> Vec<V> {
    let mut out = Vec::new();
    for e in events {
        let ConnEvent::Desktop(messages, _) = e else {
            continue;
        };
        for (channel, m) in messages {
            if *channel != VIDEO {
                continue;
            }
            out.push(match VideoMessage::decode(m).expect("a video message") {
                VideoMessage::VideoConfig(_) => V::Config,
                VideoMessage::VideoFrame(f) => V::Frame(f.frame, f.key),
                VideoMessage::Still(s) => V::Still(s.reason, s.source),
                VideoMessage::Exact(_) | VideoMessage::Screen(_) => continue,
            });
        }
    }
    out
}

/// What the hub sent `salsa encode` since the last call, but the dev stats' queries.
pub(super) fn encoded(played: &mut PlayedHub) -> Vec<ToEncode> {
    played
        .encoded()
        .into_iter()
        .filter(|m| !matches!(m, ToEncode::Query { .. }))
        .collect()
}

/// The `Keyframe`s among `encoded`, by rung.
pub(super) fn keyframes(encoded: &[ToEncode], rung: Rung) -> usize {
    encoded
        .iter()
        .filter(|m| **m == ToEncode::Keyframe { rung })
        .count()
}

/// The holds among `encoded` for `rung`, in order.
pub(super) fn holds_of(encoded: &[ToEncode], rung: Rung) -> Vec<bool> {
    encoded
        .iter()
        .filter_map(|m| match m {
            ToEncode::Hold { rung: r, held } if *r == rung => Some(*held),
            _ => None,
        })
        .collect()
}

/// Whether `encoded` has anything for `rung`.
fn touches(encoded: &[ToEncode], rung: Rung) -> bool {
    encoded.iter().any(|m| match m {
        ToEncode::Start { rung: r, .. }
        | ToEncode::Stop { rung: r }
        | ToEncode::Keyframe { rung: r }
        | ToEncode::Hold { rung: r, .. }
        | ToEncode::Exact { rung: r, .. }
        | ToEncode::Sharpen { rung: r, .. }
        | ToEncode::Rate { rung: r, .. }
        | ToEncode::Pace { rung: r, .. } => *r == rung,
        ToEncode::Query { .. }
        | ToEncode::Shutdown
        | ToEncode::Input
        | ToEncode::Pressed { .. }
        | ToEncode::Codec { .. } => false,
    })
}

async fn join(played: &PlayedHub, egress: Egress) -> (Attach, Conn) {
    let (conn, link) = Conn::new();
    let attach = played
        .hub
        .join("jkt".into(), link, egress)
        .await
        .expect("joined");
    settle(&played.hub).await;
    (attach, conn)
}

async fn detach(played: &PlayedHub, a: &Attach) {
    played
        .hub
        .send(Cmd::Detach {
            viewer_id: a.viewer_id.clone(),
            generation: a.generation,
        })
        .await;
    settle(&played.hub).await;
}

async fn close(played: &PlayedHub, a: &Attach) {
    played
        .hub
        .send(Cmd::Close {
            viewer_id: a.viewer_id.clone(),
            generation: a.generation,
        })
        .await;
    settle(&played.hub).await;
}

pub(super) async fn resume(played: &PlayedHub, a: &Attach, egress: Egress) -> (Attach, Conn) {
    let (conn, link) = Conn::new();
    let attach = played
        .hub
        .resume(a.viewer_id.clone(), "jkt".into(), 0, egress, None, link)
        .await
        .expect("resumed")
        .0;
    settle(&played.hub).await;
    (attach, conn)
}

async fn visibility(played: &PlayedHub, a: &Attach, state: Visibility) {
    played
        .hub
        .send(Cmd::Visibility {
            viewer_id: a.viewer_id.clone(),
            generation: a.generation,
            state,
        })
        .await;
    settle(&played.hub).await;
}

/// The connection's queue is `bytes` more (or less), and the hub hears of a crossing as the
/// connection would tell it.
pub(super) async fn queue(played: &PlayedHub, a: &Attach, conn: &Conn, bytes: i64) {
    if bytes >= 0 {
        conn.queued.add(bytes as u64);
    } else {
        conn.queued.sub(bytes.unsigned_abs());
    }
    played
        .hub
        .send(Cmd::Drained {
            viewer_id: a.viewer_id.clone(),
            queued: conn.queued.get(),
        })
        .await;
    settle(&played.hub).await;
}

/// The slot numbered `n` in the dev stats' `video.slots`.
fn slot_stats(video: &serde_json::Value, n: u64) -> serde_json::Value {
    video["slots"]
        .as_array()
        .expect("slots")
        .iter()
        .find(|s| s["number"] == n)
        .cloned()
        .unwrap_or(serde_json::Value::Null)
}

/// A person's vnc desktop opened over V, its native rung's first key frame (access unit 1) sent:
/// the hub, the opener's connection.
async fn opened_vnc(state: &crate::AppState) -> (PlayedHub, Conn) {
    let (mut opener, link) = Conn::new();
    let (mut played, _) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    let sent = encoded(&mut played);
    assert_eq!(
        sent,
        [ToEncode::Start {
            rung: Rung::Native,
            level: Level::Full
        }],
        "the opener's native rung starts at the open"
    );
    rung_key(&played, Rung::Native, 1).await;
    assert_eq!(v_of(&opener.take()), [V::Config, V::Frame(1, true)]);
    (played, opener)
}

#[tokio::test(start_paused = true)]
async fn the_opener_gets_the_native_rung_and_others_the_watch_rung() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    // A vnc opener on V: the native rung. Joiners over V: the watch rung, which starts for them.
    let (mut played, mut opener) = opened_vnc(&state).await;
    let (_w, mut w) = join(&played, Egress::V).await;
    let sent = encoded(&mut played);
    assert_eq!(
        sent,
        [ToEncode::Start {
            rung: Rung::Watch,
            level: Level::Full
        }],
        "a joiner starts the watch rung, and asks nothing of the native one"
    );
    rung_key(&played, Rung::Watch, 2).await;
    assert_eq!(v_of(&w.take()), [V::Config, V::Frame(2, true)]);
    assert!(
        v_of(&opener.take()).is_empty(),
        "the watch rung isn't the opener's"
    );
    rung_au(&played, Rung::Native, 3, Au::Ref).await;
    assert_eq!(v_of(&opener.take()), [V::Frame(3, false)]);
    assert!(
        v_of(&w.take()).is_empty(),
        "the native rung isn't the joiner's"
    );
    // Rects and stills joiners use no rung.
    let (_r, _rc) = join(&played, Egress::Rects).await;
    let (_s, _sc) = join(&played, Egress::Stills).await;
    let sent = encoded(&mut played);
    assert!(
        !touches(&sent, Rung::Native) && !touches(&sent, Rung::Watch),
        "{sent:?}"
    );
    let video = video_stats(&mut played).await;
    let rungs: Vec<_> = (1..=4)
        .map(|n| {
            let s = slot_stats(&video, n);
            (s["egress"].clone(), s["rung"].clone(), s["state"].clone())
        })
        .collect();
    use serde_json::json;
    assert_eq!(
        rungs,
        [
            (json!("v"), json!("native"), json!("live")),
            (json!("v"), json!("watch"), json!("live")),
            (json!("rects"), json!(null), json!(null)),
            (json!("stills"), json!(null), json!(null)),
        ]
    );
    assert_eq!(video["rungs"]["native"]["slots"], 1);
    assert_eq!(video["rungs"]["watch"]["slots"], 1);
    assert_eq!(
        video["viewers"],
        json!({"v": 2, "rects": 1, "passthrough": 0})
    );

    // An rdp opener on passthrough: no rung; once `continue_over_v` makes it V (a `Lost`), the
    // native rung.
    let (_conn, link) = Conn::new();
    let (mut played, controller, _frame) =
        super::testing::rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    assert!(
        encoded(&mut played).is_empty(),
        "no rung for a passthrough opener"
    );
    let video = video_stats(&mut played).await;
    assert_eq!(video["rungs"]["native"]["wanted"], false);
    played
        .hub
        .send(Cmd::Lost {
            viewer_id: controller.clone(),
            generation: 1,
        })
        .await;
    settle(&played.hub).await;
    assert_eq!(
        encoded(&mut played),
        [ToEncode::Start {
            rung: Rung::Native,
            level: Level::Full
        }]
    );

    // An agent's session: the watch rung only.
    let (_agent, mut played) = state.agents.insert_watched_desk("dev", "desk");
    let (_a, _ac) = join(&played, Egress::V).await;
    let sent = encoded(&mut played);
    assert_eq!(
        sent,
        [ToEncode::Start {
            rung: Rung::Watch,
            level: Level::Full
        }]
    );
    let video = video_stats(&mut played).await;
    assert_eq!(video["rungs"]["native"], serde_json::Value::Null);
    assert_eq!(video["rungs"]["watch"]["wanted"], true);
}

#[tokio::test(start_paused = true)]
async fn a_join_never_asks_the_native_rung_for_a_key_frame() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, mut opener) = opened_vnc(&state).await;
    done(&played, 1).await;
    let mut all = encoded(&mut played);
    let mut frame = 1;
    // Joins (with their stills), resumes, a return from away, a Lost, congestion, a rejoin and
    // closes of watchers.
    let (a, ac) = join(&played, Egress::V).await;
    for id in still_asks(&mut played) {
        answer_still(&played, id, 1).await;
    }
    all.extend(encoded(&mut played));
    frame += 1;
    rung_key(&played, Rung::Watch, frame).await;
    let (b, _bc) = join(&played, Egress::V).await;
    all.extend(encoded(&mut played));
    detach(&played, &a).await;
    let (a, ac2) = resume(&played, &a, Egress::V).await;
    drop((ac, ac2));
    visibility(&played, &b, Visibility::Away).await;
    visibility(&played, &b, Visibility::Visible).await;
    played
        .hub
        .send(Cmd::Lost {
            viewer_id: b.viewer_id.clone(),
            generation: b.generation,
        })
        .await;
    settle(&played.hub).await;
    tokio::time::advance(Duration::from_secs(3)).await;
    settle(&played.hub).await;
    all.extend(encoded(&mut played));
    frame += 1;
    rung_key(&played, Rung::Watch, frame).await;
    let (c, cc) = join(&played, Egress::V).await;
    queue(&played, &c, &cc, 300_000).await;
    frame += 1;
    rung_au(&played, Rung::Watch, frame, Au::Ref).await;
    queue(&played, &c, &cc, -300_000).await;
    tokio::time::advance(Duration::from_secs(3)).await;
    settle(&played.hub).await;
    close(&played, &a).await;
    close(&played, &b).await;
    close(&played, &c).await;
    all.extend(encoded(&mut played));
    assert!(
        !touches(&all, Rung::Native),
        "a watcher touched the native rung: {all:?}"
    );
    assert!(keyframes(&all, Rung::Watch) >= 1, "{all:?}");
    // The opener's stream never restarted.
    frame += 1;
    rung_au(&played, Rung::Native, frame, Au::Ref).await;
    let got = v_of(&opener.take());
    assert!(
        !got.iter()
            .any(|m| matches!(m, V::Config | V::Frame(_, true))),
        "{got:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn join_key_frames_are_one_per_rung_every_2_s() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, _opener) = opened_vnc(&state).await;
    // No picture in salsa frame: no stills, so the joins ask for key frames at once.
    // A rung's start asks nothing: its first access unit is a key frame anyway.
    let (_w0, mut w0) = join(&played, Egress::V).await;
    let sent = encoded(&mut played);
    assert_eq!(keyframes(&sent, Rung::Watch), 0, "{sent:?}");
    rung_key(&played, Rung::Watch, 2).await;
    assert_eq!(v_of(&w0.take()), [V::Config, V::Frame(2, true)]);
    // A join 0.5 s after the key frame asks 1.5 s later; three joins meanwhile share it.
    tokio::time::advance(Duration::from_millis(500)).await;
    let (_w1, mut w1) = join(&played, Egress::V).await;
    assert_eq!(keyframes(&encoded(&mut played), Rung::Watch), 0, "not yet");
    tokio::time::advance(Duration::from_millis(1000)).await;
    let (_w2, mut w2) = join(&played, Egress::V).await;
    let (w3a, w3c) = join(&played, Egress::V).await;
    // A watcher that resumes again and again can't make key frames faster.
    detach(&played, &w3a).await;
    drop(w3c);
    let (w3a, _) = resume(&played, &w3a, Egress::V).await;
    detach(&played, &w3a).await;
    let (_w3a, mut w3) = resume(&played, &w3a, Egress::V).await;
    assert_eq!(keyframes(&encoded(&mut played), Rung::Watch), 0, "not yet");
    tokio::time::advance(Duration::from_millis(499)).await;
    settle(&played.hub).await;
    assert_eq!(keyframes(&encoded(&mut played), Rung::Watch), 0, "not yet");
    tokio::time::advance(Duration::from_millis(2)).await;
    settle(&played.hub).await;
    assert_eq!(
        keyframes(&encoded(&mut played), Rung::Watch),
        1,
        "one request, 2 s after the last key frame"
    );
    rung_au(&played, Rung::Watch, 3, Au::Key).await;
    for w in [&mut w1, &mut w2, &mut w3] {
        assert_eq!(v_of(&w.take()), [V::Config, V::Frame(3, true)]);
    }
    assert_eq!(v_of(&w0.take()), [V::Frame(3, true)]);
    // A join 3 s after asks at once.
    tokio::time::advance(Duration::from_secs(3)).await;
    let (_w4, _) = join(&played, Egress::V).await;
    assert_eq!(keyframes(&encoded(&mut played), Rung::Watch), 1, "at once");
    let video = video_stats(&mut played).await;
    assert_eq!(video["rungs"]["watch"]["join_requests"], 2);
    assert_eq!(video["rungs"]["watch"]["key_frames"], 2);
}

#[tokio::test(start_paused = true)]
async fn joiners_see_a_still_before_their_key_frame() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, mut opener) = opened_vnc(&state).await;
    // No picture in salsa frame yet: nothing waits.
    let (_w0, mut w0) = join(&played, Egress::V).await;
    assert!(still_asks(&mut played).is_empty());
    rung_key(&played, Rung::Watch, 2).await;
    assert_eq!(v_of(&w0.take()), [V::Config, V::Frame(2, true)]);
    // With a picture: a Join gets a still first. The hub asks salsa frame, and asks no key frame
    // until the still has gone; a key frame that comes meanwhile passes the joiner by.
    done(&played, 5).await;
    tokio::time::advance(Duration::from_secs(3)).await;
    let (w1a, mut w1) = join(&played, Egress::V).await;
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1);
    assert_eq!(
        keyframes(&encoded(&mut played), Rung::Watch),
        0,
        "the still first"
    );
    rung_au(&played, Rung::Watch, 3, Au::Key).await;
    assert!(v_of(&w1.take()).is_empty(), "no key frame before its still");
    answer_still(&played, asks[0], 5).await;
    assert_eq!(v_of(&w1.take()), [V::Still(StillReason::Join, 5)]);
    // Its key frame, 2 s after the rung's last.
    assert_eq!(keyframes(&encoded(&mut played), Rung::Watch), 0);
    tokio::time::advance(Duration::from_secs(2)).await;
    settle(&played.hub).await;
    assert_eq!(keyframes(&encoded(&mut played), Rung::Watch), 1);
    rung_au(&played, Rung::Watch, 4, Au::Key).await;
    assert_eq!(v_of(&w1.take()), [V::Config, V::Frame(4, true)]);
    // A Resume: the kept still is the newest picture's, so it goes at once.
    detach(&played, &w1a).await;
    let (w1a, mut w1) = resume(&played, &w1a, Egress::V).await;
    assert_eq!(v_of(&w1.take()), [V::Still(StillReason::Join, 5)]);
    assert!(still_asks(&mut played).is_empty(), "the kept one serves");
    tokio::time::advance(Duration::from_secs(2)).await;
    settle(&played.hub).await;
    assert_eq!(keyframes(&encoded(&mut played), Rung::Watch), 1);
    rung_au(&played, Rung::Watch, 5, Au::Key).await;
    assert_eq!(v_of(&w1.take()), [V::Config, V::Frame(5, true)]);
    // A return from away, after the picture changed: the next still.
    visibility(&played, &w1a, Visibility::Away).await;
    done(&played, 6).await;
    tokio::time::advance(Duration::from_secs(2)).await;
    visibility(&played, &w1a, Visibility::Visible).await;
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1);
    answer_still(&played, asks[0], 6).await;
    assert_eq!(v_of(&w1.take()), [V::Still(StillReason::Join, 6)]);
    assert_eq!(keyframes(&encoded(&mut played), Rung::Watch), 1);
    rung_au(&played, Rung::Watch, 6, Au::Key).await;
    assert_eq!(v_of(&w1.take()), [V::Config, V::Frame(6, true)]);
    // A rejoin: a still with reason behind.
    queue(&played, &w1a, &w1, 300_000).await;
    rung_au(&played, Rung::Watch, 7, Au::Ref).await;
    assert!(v_of(&w1.take()).is_empty(), "behind");
    queue(&played, &w1a, &w1, -300_000).await;
    assert_eq!(v_of(&w1.take()), [V::Still(StillReason::Behind, 6)]);
    // An Open gets none: the opener's stream started at a key frame.
    assert!(
        !v_of(&opener.take())
            .iter()
            .any(|m| matches!(m, V::Still(..)))
    );
}

/// A join's masking still is immediate: within 500 ms of the last still request (so none may be
/// asked yet), with a newer picture in salsa frame, the joiner gets the kept still at once and
/// no request goes; past 500 ms, it waits for a new one, which is asked at once.
#[tokio::test(start_paused = true)]
async fn a_join_within_the_stills_pace_gets_the_kept_still_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, _opener) = opened_vnc(&state).await;
    done(&played, 1).await;
    let (_w0, mut w0) = join(&played, Egress::V).await;
    let asks = still_asks(&mut played);
    answer_still(&played, asks[0], 1).await;
    assert_eq!(v_of(&w0.take()), [V::Still(StillReason::Join, 1)]);
    done(&played, 2).await;
    tokio::time::advance(Duration::from_millis(200)).await;
    let (_w1, mut w1) = join(&played, Egress::V).await;
    assert_eq!(v_of(&w1.take()), [V::Still(StillReason::Join, 1)]);
    assert!(still_asks(&mut played).is_empty(), "the kept one serves");
    tokio::time::advance(Duration::from_millis(400)).await;
    let (_w2, mut w2) = join(&played, Egress::V).await;
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1, "past the pace: a new still");
    assert!(v_of(&w2.take()).is_empty());
    answer_still(&played, asks[0], 2).await;
    assert_eq!(v_of(&w2.take()), [V::Still(StillReason::Join, 2)]);
}

#[tokio::test(start_paused = true)]
async fn a_congested_watcher_drops_only_droppable_frames() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, _opener) = opened_vnc(&state).await;
    let (_a, mut ac) = join(&played, Egress::V).await;
    let (s, mut sc) = join(&played, Egress::V).await;
    rung_key(&played, Rung::Watch, 2).await;
    ac.take();
    sc.take();
    // At 64 KiB: droppable access units are skipped and counted; the others are sent.
    queue(&played, &s, &sc, 70_000).await;
    rung_au(&played, Rung::Watch, 3, Au::Drop).await;
    rung_au(&played, Rung::Watch, 4, Au::Ref).await;
    rung_au(&played, Rung::Watch, 5, Au::Drop).await;
    rung_au(&played, Rung::Watch, 6, Au::Key).await;
    assert_eq!(v_of(&sc.take()), [V::Frame(4, false), V::Frame(6, true)]);
    assert_eq!(
        v_of(&ac.take()).len(),
        4,
        "the other watcher gets every one"
    );
    // At 256 KiB: the next reference access unit makes it behind, and nothing more comes.
    queue(&played, &s, &sc, 200_000).await;
    rung_au(&played, Rung::Watch, 7, Au::Drop).await;
    rung_au(&played, Rung::Watch, 8, Au::Ref).await;
    rung_au(&played, Rung::Watch, 9, Au::Drop).await;
    rung_au(&played, Rung::Watch, 10, Au::Key).await;
    assert!(v_of(&sc.take()).is_empty());
    assert_eq!(v_of(&ac.take()).len(), 4);
    let video = video_stats(&mut played).await;
    let stats = slot_stats(&video, 3);
    assert_eq!(stats["state"], "behind");
    assert_eq!(stats["dropped"], 4, "two droppable, and the reference one");
}

/// L1T3 on the watch rung: a watcher queued 64 KiB
/// misses the top layer, and at 128 KiB the middle layer too, with every upper-layer access unit
/// after a missed middle-layer one until the base layer's next, however short its queue is by
/// then: its picture keeps moving on the base layer. Only a base-layer access unit at 256 KiB
/// makes it `behind`.
#[tokio::test(start_paused = true)]
async fn a_congested_watcher_misses_the_middle_layer_and_its_picture_keeps_moving() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, _opener) = opened_vnc(&state).await;
    let (_a, mut ac) = join(&played, Egress::V).await;
    let (s, mut sc) = join(&played, Egress::V).await;
    rung_key(&played, Rung::Watch, 2).await;
    ac.take();
    sc.take();
    let gop = |n: u64| {
        [
            (n, Au::Drop),
            (n + 1, Au::Mid),
            (n + 2, Au::Drop),
            (n + 3, Au::Ref),
        ]
    };
    // At 64 KiB: the top layer is missed, the middle one sent.
    queue(&played, &s, &sc, 70_000).await;
    for (n, au) in gop(3) {
        rung_au(&played, Rung::Watch, n, au).await;
    }
    assert_eq!(v_of(&sc.take()), [V::Frame(4, false), V::Frame(6, false)]);
    // At 128 KiB: the middle layer too, and the top layer's after it.
    queue(&played, &s, &sc, 70_000).await;
    for (n, au) in gop(7) {
        rung_au(&played, Rung::Watch, n, au).await;
    }
    rung_au(&played, Rung::Watch, 11, Au::Drop).await;
    rung_au(&played, Rung::Watch, 12, Au::Mid).await;
    assert_eq!(v_of(&sc.take()), [V::Frame(10, false)]);
    // Drained: what follows a missed middle-layer access unit is missed until the base layer's
    // next, which is sent; then every layer is.
    queue(&played, &s, &sc, -140_000).await;
    for (n, au) in [(13, Au::Drop), (14, Au::Ref), (15, Au::Drop), (16, Au::Mid)] {
        rung_au(&played, Rung::Watch, n, au).await;
    }
    assert_eq!(
        v_of(&sc.take()),
        [
            V::Frame(14, false),
            V::Frame(15, false),
            V::Frame(16, false)
        ]
    );
    let video = video_stats(&mut played).await;
    let stats = slot_stats(&video, 3);
    assert_eq!(stats["state"], "live");
    assert_eq!(
        (&stats["dropped"], &stats["dropped_middle"]),
        (&8.into(), &2.into())
    );
    // At 256 KiB a middle-layer access unit is missed as before; a base-layer one makes it behind.
    queue(&played, &s, &sc, 270_000).await;
    for (n, au) in gop(17) {
        rung_au(&played, Rung::Watch, n, au).await;
    }
    assert!(v_of(&sc.take()).is_empty());
    assert_eq!(
        v_of(&ac.take()).len(),
        18,
        "the other watcher gets every one"
    );
    let video = video_stats(&mut played).await;
    let stats = slot_stats(&video, 3);
    assert_eq!(stats["state"], "behind");
    assert_eq!(
        (&stats["dropped"], &stats["dropped_middle"]),
        (&12.into(), &3.into())
    );
}

/// A WebTransport watcher that missed a middle-layer access unit gets no frame stream for the
/// top layer's after it, however short its queue is, until the base layer's next.
#[tokio::test(start_paused = true)]
async fn a_webtransport_watcher_past_a_missed_middle_layer_gets_no_frame_stream() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, _opener) = opened_vnc(&state).await;
    let (conn, link) = Conn::webtransport();
    let w = played
        .hub
        .join("jkt".into(), link, Egress::V)
        .await
        .expect("joined");
    settle(&played.hub).await;
    let mut wc = conn;
    rung_key(&played, Rung::Watch, 2).await;
    wc.take();
    let streams = |events: &[ConnEvent]| -> Vec<u64> {
        events
            .iter()
            .filter_map(|e| match e {
                ConnEvent::Droppable { payload, .. } => match VideoMessage::decode(payload) {
                    Ok(VideoMessage::VideoFrame(f)) => Some(f.frame),
                    other => panic!("a VideoFrame for a frame stream, not {other:?}"),
                },
                _ => None,
            })
            .collect()
    };
    queue(&played, &w, &wc, 140_000).await;
    rung_au(&played, Rung::Watch, 3, Au::Drop).await;
    rung_au(&played, Rung::Watch, 4, Au::Mid).await;
    queue(&played, &w, &wc, -140_000).await;
    rung_au(&played, Rung::Watch, 5, Au::Drop).await;
    rung_au(&played, Rung::Watch, 6, Au::Ref).await;
    rung_au(&played, Rung::Watch, 7, Au::Drop).await;
    let events = wc.take();
    assert_eq!(v_of(&events), [V::Frame(6, false)]);
    assert_eq!(
        streams(&events),
        [7],
        "only the top layer's after the base layer's"
    );
    let video = video_stats(&mut played).await;
    assert_eq!(slot_stats(&video, 2)["dropped_middle"], 1);
    assert_eq!(slot_stats(&video, 2)["dropped"], 3);
}

/// README §3a's frame streams, the hub's side: a WebTransport watcher's droppable access units
/// go each for a frame stream of its own, naming the frame channel 17's stream carried it last
/// and the watch rung's frame interval; its reference ones, and a WSS watcher's every one, go on
/// channel 17's stream. Congested, it misses droppable ones as before.
#[tokio::test(start_paused = true)]
async fn a_webtransport_watcher_s_droppable_frames_ride_frame_streams() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, _opener) = opened_vnc(&state).await;
    let (_a, mut ac) = join(&played, Egress::V).await;
    let (conn, link) = Conn::webtransport();
    let w = played
        .hub
        .join("jkt".into(), link, Egress::V)
        .await
        .expect("joined");
    settle(&played.hub).await;
    let mut wc = conn;
    rung_key(&played, Rung::Watch, 2).await;
    assert_eq!(v_of(&ac.take()), [V::Config, V::Frame(2, true)]);
    assert_eq!(v_of(&wc.take()), [V::Config, V::Frame(2, true)]);
    let droppables = |events: &[ConnEvent]| -> Vec<(u64, Option<u64>, Duration)> {
        events
            .iter()
            .filter_map(|e| match e {
                ConnEvent::Droppable { payload, wait } => match VideoMessage::decode(payload) {
                    Ok(VideoMessage::VideoFrame(f)) => Some((f.frame, f.after, *wait)),
                    other => panic!("a VideoFrame for a frame stream, not {other:?}"),
                },
                _ => None,
            })
            .collect()
    };
    rung_au(&played, Rung::Watch, 3, Au::Drop).await;
    rung_au(&played, Rung::Watch, 4, Au::Ref).await;
    rung_au(&played, Rung::Watch, 5, Au::Drop).await;
    assert_eq!(
        v_of(&ac.take()),
        [V::Frame(3, false), V::Frame(4, false), V::Frame(5, false)]
    );
    let events = wc.take();
    assert_eq!(v_of(&events), [V::Frame(4, false)]);
    let interval = Duration::from_secs(1) / 30;
    assert_eq!(
        droppables(&events),
        [(3, Some(2), interval), (5, Some(4), interval)]
    );
    // At 64 KiB it misses droppable ones, on a frame stream or not.
    queue(&played, &w, &wc, 70_000).await;
    rung_au(&played, Rung::Watch, 6, Au::Drop).await;
    rung_au(&played, Rung::Watch, 7, Au::Ref).await;
    let events = wc.take();
    assert_eq!(v_of(&events), [V::Frame(7, false)]);
    assert!(droppables(&events).is_empty());
    // The dev stats show the connection's frame streams (its own counts), and none over WSS.
    let video = video_stats(&mut played).await;
    assert_eq!(
        slot_stats(&video, 2)["frame_streams"],
        serde_json::Value::Null
    );
    assert_eq!(
        slot_stats(&video, 3)["frame_streams"],
        serde_json::json!({"sent": 0, "reset": 0})
    );
    assert_eq!(slot_stats(&video, 3)["dropped"], 1);
}

#[tokio::test(start_paused = true)]
async fn a_watcher_behind_rejoins_with_a_still_and_a_key_frame() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, _opener) = opened_vnc(&state).await;
    let (_a, mut ac) = join(&played, Egress::V).await;
    let (s, mut sc) = join(&played, Egress::V).await;
    rung_key(&played, Rung::Watch, 2).await;
    done(&played, 4).await;
    ac.take();
    sc.take();
    queue(&played, &s, &sc, 300_000).await;
    rung_au(&played, Rung::Watch, 3, Au::Ref).await;
    // (The dev stats wait a second for the played display processes: time moves on.)
    assert_eq!(
        slot_stats(&video_stats(&mut played).await, 3)["state"],
        "behind"
    );
    rung_au(&played, Rung::Watch, 4, Au::Key).await;
    assert!(v_of(&sc.take()).is_empty(), "behind: nothing");
    // Below 64 KiB: awaiting, a still (behind), and a key-frame request under the 2 s rule.
    encoded(&mut played);
    queue(&played, &s, &sc, -250_000).await;
    let asks = still_asks(&mut played);
    assert_eq!(
        asks.len(),
        1,
        "salsa frame has no still yet: one is asked for"
    );
    answer_still(&played, asks[0], 4).await;
    assert_eq!(v_of(&sc.take()), [V::Still(StillReason::Behind, 4)]);
    assert_eq!(
        keyframes(&encoded(&mut played), Rung::Watch),
        0,
        "within 2 s of the last"
    );
    assert_eq!(
        slot_stats(&video_stats(&mut played).await, 3)["state"],
        "awaiting"
    );
    tokio::time::advance(Duration::from_secs(2)).await;
    settle(&played.hub).await;
    assert_eq!(keyframes(&encoded(&mut played), Rung::Watch), 1);
    rung_au(&played, Rung::Watch, 5, Au::Drop).await;
    rung_au(&played, Rung::Watch, 6, Au::Key).await;
    assert_eq!(v_of(&sc.take()), [V::Config, V::Frame(6, true)]);
    assert_eq!(
        slot_stats(&video_stats(&mut played).await, 3)["state"],
        "live"
    );
    rung_au(&played, Rung::Watch, 7, Au::Drop).await;
    assert_eq!(v_of(&sc.take()), [V::Frame(7, false)]);
}

#[tokio::test(start_paused = true)]
async fn a_congested_watcher_never_holds_the_watch_rung() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, _opener) = opened_vnc(&state).await;
    let (_a, mut ac) = join(&played, Egress::V).await;
    let (s, sc) = join(&played, Egress::V).await;
    rung_key(&played, Rung::Watch, 2).await;
    ac.take();
    encoded(&mut played);
    queue(&played, &s, &sc, 300 * 1024).await;
    for n in 3..10 {
        let au = if n % 2 == 0 { Au::Ref } else { Au::Drop };
        rung_au(&played, Rung::Watch, n, au).await;
    }
    let sent = encoded(&mut played);
    assert_eq!(holds_of(&sent, Rung::Watch), [] as [bool; 0], "{sent:?}");
    assert_eq!(
        v_of(&ac.take()).len(),
        7,
        "the others get every access unit"
    );
}

#[tokio::test(start_paused = true)]
async fn a_rung_is_held_while_unwanted_and_stops_after_10_s() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, _opener) = opened_vnc(&state).await;
    let (w, _wc) = join(&played, Egress::V).await;
    rung_key(&played, Rung::Watch, 2).await;
    encoded(&mut played);
    // The last watcher's close: held, then stopped at 10 s.
    close(&played, &w).await;
    assert_eq!(holds_of(&encoded(&mut played), Rung::Watch), [true]);
    tokio::time::advance(Duration::from_secs(9)).await;
    settle(&played.hub).await;
    assert!(encoded(&mut played).is_empty(), "not stopped yet");
    // A watcher back within 10 s: the hold lifts, and a key frame is asked for; no Start.
    let (w, _wc) = join(&played, Egress::V).await;
    let sent = encoded(&mut played);
    assert_eq!(holds_of(&sent, Rung::Watch), [false]);
    assert_eq!(keyframes(&sent, Rung::Watch), 1);
    assert!(
        !sent
            .iter()
            .any(|m| matches!(m, ToEncode::Start { .. } | ToEncode::Stop { .. })),
        "{sent:?}"
    );
    close(&played, &w).await;
    assert_eq!(holds_of(&encoded(&mut played), Rung::Watch), [true]);
    tokio::time::advance(Duration::from_millis(9_900)).await;
    settle(&played.hub).await;
    assert!(encoded(&mut played).is_empty());
    tokio::time::advance(Duration::from_millis(200)).await;
    settle(&played.hub).await;
    assert_eq!(encoded(&mut played), [ToEncode::Stop { rung: Rung::Watch }]);
    let video = video_stats(&mut played).await;
    assert_eq!(video["rungs"]["watch"]["wanted"], false);
    // A watcher after the stop starts it again: a Start, whose first access unit is a key frame.
    let (_w, mut wc) = join(&played, Egress::V).await;
    assert_eq!(
        encoded(&mut played),
        [ToEncode::Start {
            rung: Rung::Watch,
            level: Level::Full
        }]
    );
    rung_key(&played, Rung::Watch, 3).await;
    assert_eq!(v_of(&wc.take()), [V::Config, V::Frame(3, true)]);
}

/// Watchers one after another: a rung let go since its last key frame has no slot
/// with its stream, so a watcher back 0.3 s later, after its still, has its key frame asked at
/// once. A second joiner while the first is there waits under the 2 s rule again.
#[tokio::test(start_paused = true)]
async fn a_rung_let_go_asks_its_key_frame_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, _opener) = opened_vnc(&state).await;
    done(&played, 1).await;
    let (w, _wc) = join(&played, Egress::V).await;
    let asks = still_asks(&mut played);
    answer_still(&played, asks[0], 1).await;
    rung_key(&played, Rung::Watch, 2).await;
    encoded(&mut played);
    close(&played, &w).await;
    assert_eq!(holds_of(&encoded(&mut played), Rung::Watch), [true]);
    tokio::time::advance(Duration::from_millis(300)).await;
    settle(&played.hub).await;
    // The kept still shows salsa frame's newest picture: it goes at once, and then the key
    // frame is asked for.
    let (_w1, mut w1) = join(&played, Egress::V).await;
    assert_eq!(v_of(&w1.take()), [V::Still(StillReason::Join, 1)]);
    let sent = encoded(&mut played);
    assert_eq!(keyframes(&sent, Rung::Watch), 1, "at once: {sent:?}");
    assert_eq!(holds_of(&sent, Rung::Watch), [false]);
    rung_key(&played, Rung::Watch, 3).await;
    assert_eq!(v_of(&w1.take()), [V::Config, V::Frame(3, true)]);
    // W1 is live: the next joiner's key frame waits for 2 s after that one.
    tokio::time::advance(Duration::from_millis(300)).await;
    let (_w2, _) = join(&played, Egress::V).await;
    settle(&played.hub).await;
    assert_eq!(keyframes(&encoded(&mut played), Rung::Watch), 0, "not yet");
    tokio::time::advance(Duration::from_millis(1701)).await;
    settle(&played.hub).await;
    assert_eq!(keyframes(&encoded(&mut played), Rung::Watch), 1);
}

#[tokio::test(start_paused = true)]
async fn stills_slots_get_a_changed_picture_at_most_twice_a_second() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, mut opener) = opened_vnc(&state).await;
    done(&played, 1).await;
    // A stills slot: a still asked for at once, and it gets it. It uses no rung.
    let (_s, mut sc) = join(&played, Egress::Stills).await;
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1);
    answer_still(&played, asks[0], 1).await;
    assert_eq!(v_of(&sc.take()), [V::Still(StillReason::Stills, 1)]);
    let sent = encoded(&mut played);
    assert!(!touches(&sent, Rung::Watch), "{sent:?}");
    // No newer picture: no request.
    tokio::time::advance(Duration::from_secs(1)).await;
    settle(&played.hub).await;
    assert!(
        still_asks(&mut played).is_empty(),
        "only for a newer Done.frame"
    );
    // A newer one, 1 s after the last request: at once.
    done(&played, 2).await;
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1);
    // At most one in flight.
    done(&played, 3).await;
    tokio::time::advance(Duration::from_secs(1)).await;
    settle(&played.hub).await;
    assert!(still_asks(&mut played).is_empty(), "one in flight");
    answer_still(&played, asks[0], 2).await;
    assert_eq!(v_of(&sc.take()), [V::Still(StillReason::Stills, 2)]);
    // The answer came 1 s after its request: frame 3 is asked for at once.
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1);
    answer_still(&played, asks[0], 3).await;
    assert_eq!(v_of(&sc.take()), [V::Still(StillReason::Stills, 3)]);
    // Within 500 ms of that request, a newer picture waits for its time.
    done(&played, 4).await;
    tokio::time::advance(Duration::from_millis(400)).await;
    settle(&played.hub).await;
    assert!(still_asks(&mut played).is_empty(), "at most one per 500 ms");
    tokio::time::advance(Duration::from_millis(101)).await;
    settle(&played.hub).await;
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1);
    // A second stills slot over 64 KiB misses it, and gets the next one; each goes once.
    let (s2, s2c) = join(&played, Egress::Stills).await;
    let mut s2c = s2c;
    queue(&played, &s2, &s2c, 70_000).await;
    answer_still(&played, asks[0], 4).await;
    assert_eq!(v_of(&sc.take()), [V::Still(StillReason::Stills, 4)]);
    assert!(v_of(&s2c.take()).is_empty());
    queue(&played, &s2, &s2c, -70_000).await;
    assert!(v_of(&s2c.take()).is_empty(), "it gets the next one");
    done(&played, 5).await;
    tokio::time::advance(Duration::from_millis(500)).await;
    settle(&played.hub).await;
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1);
    answer_still(&played, asks[0], 5).await;
    assert_eq!(v_of(&sc.take()), [V::Still(StillReason::Stills, 5)]);
    assert_eq!(v_of(&s2c.take()), [V::Still(StillReason::Stills, 5)]);
    tokio::time::advance(Duration::from_secs(1)).await;
    settle(&played.hub).await;
    assert!(v_of(&sc.take()).is_empty(), "once");
    // The V opener gets none, and stills slots aren't V viewers.
    assert!(v_of(&opener.take()).is_empty());
    let video = video_stats(&mut played).await;
    assert_eq!(video["viewers"]["v"], 1);
    assert_eq!(video["stills"]["made"], 5);
    assert_eq!(video["stills"]["sent"], 6);
    assert_eq!(video["stills"]["last_frame"], 5);
    assert_eq!(slot_stats(&video, 2)["egress"], "stills");
    assert_eq!(slot_stats(&video, 2)["stills"], 5);
}

#[tokio::test(start_paused = true)]
async fn an_open_asking_for_stills_is_refused() {
    use salsa_control::inventory::RdpClass;
    for rdp in [false, true] {
        for class in [RdpClass::Full, RdpClass::Lean] {
            assert_eq!(
                open_served(rdp, Egress::Stills, class, false),
                Err("egress_unsupported")
            );
        }
    }
    // Join and Resume with stills attach, of a vnc session and of an rdp one.
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (played, _opener) = opened_vnc(&state).await;
    let (s, _sc) = join(&played, Egress::Stills).await;
    assert_eq!(attach_refused(&played.hub, Egress::Stills), None);
    detach(&played, &s).await;
    let (s, _sc) = resume(&played, &s, Egress::Stills).await;
    assert_eq!(s.role, Role::Viewer);
    let (_conn, link) = Conn::new();
    let (rdp, _, _frame) =
        super::testing::rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    assert_eq!(attach_refused(&rdp.hub, Egress::Stills), None);
    assert_eq!(resume_refused(&rdp.hub, Egress::Stills, None), None);
    let (_s, _) = join(&rdp, Egress::Stills).await;
}

/// The server's own video is AV1, and H.264 only from a build with Salsa's H.264 (the cargo
/// feature); NVENC makes H.264 alone, so the GPU broker takes the desktops whose opener decodes
/// that, and its software stand-in makes what `salsa encode` would. A host's H.264 needs the
/// opener's decoder, and the server's unless the session is lean.
#[test]
fn the_server_makes_av1_and_the_broker_takes_what_its_opener_decodes() {
    use salsa_proto::video::{VideoCodec, VideoCodecs};
    assert_eq!(ENCODERS[0], VideoCodec::Av1);
    assert_eq!(ENCODERS.contains(&VideoCodec::H264), cfg!(feature = "h264"));
    assert_eq!(session_codec(VideoCodecs::ALL), Some(VideoCodec::Av1));
    // A client older than `video` decodes H.264 alone: V only from a build that makes it.
    assert_eq!(
        session_codec(VideoCodecs::LEGACY),
        cfg!(feature = "h264").then_some(VideoCodec::H264)
    );
    let av1 = VideoCodecs::of(&[VideoCodec::Av1]);
    assert_eq!(
        broker_codec(true, VideoCodecs::ALL, VideoCodec::Av1),
        Some(VideoCodec::H264)
    );
    assert_eq!(broker_codec(true, av1, VideoCodec::Av1), None);
    assert_eq!(
        broker_codec(false, av1, VideoCodec::Av1),
        Some(VideoCodec::Av1)
    );
    // The encoders' own first choice needs no telling; another is asked for.
    assert_eq!(codec_message(VideoCodec::Av1), None);
    assert_eq!(
        codec_message(VideoCodec::H264),
        Some(ToEncode::Codec {
            codec: salsa_ipc::encode::VideoCodec::H264
        })
    );
    for (opener, server, lean, decoders) in [
        (true, true, false, true),
        (true, false, false, false),
        (true, false, true, true),
        (false, true, false, false),
        (false, false, true, false),
    ] {
        assert_eq!(video_decoders(opener, server, lean), decoders);
    }
}

/// A viewer names the codecs it decodes (`video`): one that decodes the session's is served V,
/// and one that doesn't the lossless rects in its place, or stills of an rdp desktop (whose
/// display stream the rects path doesn't decode) and for a live view (which draws no rects). An
/// opener's choice follows the server's order.
#[tokio::test(start_paused = true)]
async fn a_viewer_that_cant_decode_the_sessions_video_gets_rects_or_stills() {
    use salsa_proto::video::{VideoCodec, VideoCodecs};
    let codec = ENCODERS[0];
    let others: Vec<VideoCodec> = (VideoCodec::ALL.into_iter())
        .filter(|c| !ENCODERS.contains(c))
        .collect();
    let cant = VideoCodecs::of(&others);
    assert_eq!(session_codec(VideoCodecs::ALL), Some(codec));
    assert_eq!(session_codec(VideoCodecs::of(ENCODERS)), Some(codec));
    assert_eq!(session_codec(cant), None);
    assert_eq!(session_codec(VideoCodecs::default()), None);
    for egress in [Egress::Rects, Egress::Stills, Egress::Passthrough] {
        assert_eq!(
            viewable(egress, cant, codec, false),
            egress,
            "only V falls back"
        );
    }
    assert_eq!(
        viewable(Egress::V, VideoCodecs::of(&[codec]), codec, true),
        Egress::V
    );
    assert_eq!(viewable(Egress::V, cant, codec, false), Egress::Rects);
    assert_eq!(viewable(Egress::V, cant, codec, true), Egress::Stills);

    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, _opener) = opened_vnc(&state).await;
    let join_as = |video: VideoCodecs, live: bool, asked: Egress| {
        let (conn, mut link) = Conn::new();
        link.video = video;
        link.live = live;
        let hub = played.hub.clone();
        async move {
            (
                hub.join("jkt".into(), link, asked).await.expect("joined"),
                conn,
            )
        }
    };
    // Slots 2 to 5: a watcher that decodes it, one that doesn't (V, and passthrough, which a
    // joiner is served as V), and a live view that doesn't.
    let _a = join_as(VideoCodecs::of(&[codec]), false, Egress::V).await;
    let _b = join_as(cant, false, Egress::V).await;
    let _c = join_as(cant, false, Egress::Passthrough).await;
    let _d = join_as(cant, true, Egress::V).await;
    settle(&played.hub).await;
    let video = video_stats(&mut played).await;
    let served: Vec<_> = (2..=5)
        .map(|n| slot_stats(&video, n)["egress"].clone())
        .collect();
    assert_eq!(served, ["v", "rects", "rects", "stills"]);
    // An rdp desktop's watcher: stills.
    let (_conn, link) = Conn::new();
    let (mut rdp, _, _frame) =
        super::testing::rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    let (conn, mut link) = Conn::new();
    link.video = cant;
    let _e = (
        rdp.hub
            .join("jkt".into(), link, Egress::V)
            .await
            .expect("joined"),
        conn,
    );
    settle(&rdp.hub).await;
    let video = video_stats(&mut rdp).await;
    assert_eq!(slot_stats(&video, 2)["egress"], "stills");
}

#[tokio::test(start_paused = true)]
async fn a_watch_rung_off_sends_its_watchers_stills() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, mut opener) = opened_vnc(&state).await;
    let (_w, mut wc) = join(&played, Egress::V).await;
    rung_key(&played, Rung::Watch, 2).await;
    wc.take();
    done(&played, 1).await;
    encoded(&mut played);
    // Off: the watch rung stops, and its watchers get stills (budget) at the stills' pace.
    played.hub.send(Cmd::WatchLevel(WatchLevel::Off)).await;
    settle(&played.hub).await;
    assert_eq!(encoded(&mut played), [ToEncode::Stop { rung: Rung::Watch }]);
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1);
    answer_still(&played, asks[0], 1).await;
    assert_eq!(v_of(&wc.take()), [V::Still(StillReason::Budget, 1)]);
    done(&played, 2).await;
    assert!(still_asks(&mut played).is_empty(), "500 ms apart");
    tokio::time::advance(Duration::from_millis(500)).await;
    settle(&played.hub).await;
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1);
    answer_still(&played, asks[0], 2).await;
    assert_eq!(v_of(&wc.take()), [V::Still(StillReason::Budget, 2)]);
    let video = video_stats(&mut played).await;
    assert_eq!(video["rungs"]["watch"]["level"], "off");
    assert_eq!(video["rungs"]["watch"]["units"], 0);
    assert_eq!(slot_stats(&video, 2)["state"], "awaiting");
    // Back to half_rate: a Start, then the config and a key frame to each.
    played.hub.send(Cmd::WatchLevel(WatchLevel::HalfRate)).await;
    settle(&played.hub).await;
    assert_eq!(
        encoded(&mut played),
        [ToEncode::Start {
            rung: Rung::Watch,
            level: Level::HalfRate
        }]
    );
    rung_key(&played, Rung::Watch, 3).await;
    assert_eq!(v_of(&wc.take()), [V::Config, V::Frame(3, true)]);
    // No more stills to it; the opener's native rung never saw any of it.
    done(&played, 3).await;
    tokio::time::advance(Duration::from_secs(1)).await;
    settle(&played.hub).await;
    assert!(still_asks(&mut played).is_empty());
    assert!(v_of(&opener.take()).is_empty());
    let video = video_stats(&mut played).await;
    assert_eq!(video["rungs"]["watch"]["level"], "half_rate");
    assert_eq!(video["rungs"]["watch"]["units"], 2);
}

/// A watch rung newly wanted starts at the level the budget plans for it; the
/// level falls at once when another session wants more, and rises a step every 2 s when units free
/// up; the native rungs are never touched.
#[tokio::test(start_paused = true)]
async fn watch_rungs_start_at_the_budgets_level() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let ledger = crate::budget::Ledger::new(crate::config::Budget {
        desktops: 4,
        encode_units: 6,
        lean_launch: true,
    });
    let (_opener, link) = Conn::new();
    let place = ledger.admit("dev").unwrap();
    let (mut played, _) =
        super::testing::vnc_desktop_budgeted(state.audit.clone(), Egress::V, link, Some(place))
            .await;
    done(&played, 1).await;
    encoded(&mut played);
    // 1024 x 768: the native rung costs 4 of 6; the watch rung's 4 at full doesn't fit, its 2 at
    // half_rate does. It starts at half_rate.
    let (_w, _wc) = join(&played, Egress::V).await;
    for id in still_asks(&mut played) {
        answer_still(&played, id, 1).await;
    }
    assert_eq!(
        encoded(&mut played),
        [ToEncode::Start {
            rung: Rung::Watch,
            level: Level::HalfRate
        }]
    );
    let budget = ledger.json();
    assert_eq!(
        budget["encode_units"],
        serde_json::json!({"used": 6, "max": 6})
    );
    assert_eq!(budget["rungs"][1]["level"], "half_rate");
    // A second desktop's opener (4 more units): the watch rung goes off, at once.
    let other = ledger.admit("dev").unwrap();
    other.report(Some((1024, 768)), None);
    settle(&played.hub).await;
    assert_eq!(encoded(&mut played), [ToEncode::Stop { rung: Rung::Watch }]);
    // It ends: the watch rung rises a step, 2 s after its last change.
    drop(other);
    settle(&played.hub).await;
    assert!(encoded(&mut played).is_empty(), "not at once");
    tokio::time::advance(Duration::from_millis(2100)).await;
    settle(&played.hub).await;
    assert_eq!(
        encoded(&mut played),
        [ToEncode::Start {
            rung: Rung::Watch,
            level: Level::HalfRate
        }]
    );
    let video = video_stats(&mut played).await;
    assert_eq!(video["rungs"]["watch"]["level"], "half_rate");
    assert_eq!(video["rungs"]["native"]["units"], 4);
}

/// The edge copies `Config.color` into each slot's `VideoConfig`, so the
/// page configures its decoder with the encoder's colour.
#[tokio::test(start_paused = true)]
async fn a_config_color_reaches_the_slots_video_config() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (played, mut opener) = opened_vnc(&state).await;
    let colors = |events: &[ConnEvent]| -> Vec<salsa_proto::video::VideoColor> {
        let mut out = Vec::new();
        for e in events {
            let ConnEvent::Desktop(messages, _) = e else {
                continue;
            };
            for (channel, m) in messages {
                if *channel == VIDEO
                    && let Ok(VideoMessage::VideoConfig(c)) = VideoMessage::decode(m)
                {
                    out.push(c.color);
                }
            }
        }
        out
    };
    // A new stream from the broker's encoder: BT.601 at limited range.
    played
        .events
        .send(Event::Encode(FromEncode::Config {
            rung: Rung::Native,
            codec: "avc1.640028".into(),
            width: 64,
            height: 64,
            picture_width: 64,
            picture_height: 64,
            color: salsa_ipc::encode::VideoColor::Bt601Limited,
        }))
        .await
        .unwrap();
    rung_au(&played, Rung::Native, 2, Au::Key).await;
    assert_eq!(
        colors(&opener.take()),
        [salsa_proto::video::VideoColor::Bt601Limited]
    );
    // And back to salsa encode's.
    rung_key(&played, Rung::Native, 3).await;
    assert_eq!(
        colors(&opener.take()),
        [salsa_proto::video::VideoColor::Bt709Full]
    );
}

/// `salsa frame` composed frame `n`, which changed the picture of the 1024 × 768 desktop.
async fn changed_done(played: &PlayedHub, n: u64) {
    played
        .events
        .send(Event::Frame(FromFrame::Done {
            frame: n,
            width: 1024,
            height: 768,
            changed: vec![1],
            refining: 0,
            blank: false,
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
}

/// A thumbnail's read, begun now; its answer once the hub gives it.
fn read_thumbnail(played: &PlayedHub) -> tokio::task::JoinHandle<Option<Thumbnail>> {
    let hub = played.hub.clone();
    tokio::spawn(async move { hub.thumbnail().await })
}

#[tokio::test(start_paused = true)]
async fn thumbnails_ask_for_stills_while_read_and_say_their_age() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, mut opener) = opened_vnc(&state).await;
    // No picture yet: no thumbnail, and no still asked for.
    assert!(played.hub.thumbnail().await.is_none());
    assert!(still_asks(&mut played).is_empty());
    // Without a reader for 5 s, a picture asks for no still.
    tokio::time::advance(Duration::from_secs(5)).await;
    changed_done(&played, 1).await;
    assert!(still_asks(&mut played).is_empty(), "no reader, no still");
    // A read asks for a still, and has it with age 0, the screen being unchanged.
    let read = read_thumbnail(&played);
    settle(&played.hub).await;
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1);
    answer_still(&played, asks[0], 1).await;
    let thumb = read.await.unwrap().expect("a thumbnail");
    assert_eq!(thumb.jpeg.as_slice(), [0xFF, 0xD8, 1, 2, 3, 0xFF, 0xD9]);
    assert_eq!(thumb.age, Duration::ZERO);
    // Read again on an unchanged screen: the kept still at once, and no request.
    let thumb = played.hub.thumbnail().await.expect("kept");
    assert_eq!(thumb.age, Duration::ZERO);
    assert!(still_asks(&mut played).is_empty());
    // The picture changes: the kept still is 300 ms old, which is fresh enough at once; the next
    // still waits for the pace, 500 ms after the last request.
    changed_done(&played, 2).await;
    tokio::time::advance(Duration::from_millis(300)).await;
    let thumb = played.hub.thumbnail().await.expect("fresh");
    assert_eq!(thumb.age, Duration::from_millis(300));
    assert!(still_asks(&mut played).is_empty(), "at most two a second");
    tokio::time::advance(Duration::from_millis(200)).await;
    settle(&played.hub).await;
    let asks = still_asks(&mut played);
    assert_eq!(asks.len(), 1, "the reader's next still");
    // Over 800 ms old, a read waits for that still.
    tokio::time::advance(Duration::from_millis(600)).await;
    let read = read_thumbnail(&played);
    settle(&played.hub).await;
    assert!(!read.is_finished(), "it waits for the next still");
    answer_still(&played, asks[0], 2).await;
    let thumb = read.await.unwrap().expect("the next still");
    assert_eq!(thumb.age, Duration::ZERO);
    // Five seconds without a read: a changed picture asks for no still.
    tokio::time::advance(Duration::from_secs(5)).await;
    changed_done(&played, 3).await;
    tokio::time::advance(Duration::from_secs(2)).await;
    settle(&played.hub).await;
    assert!(still_asks(&mut played).is_empty(), "no reader, no still");
    // The stills went to no viewer: the V opener has its frames alone.
    assert!(v_of(&opener.take()).is_empty());
    let video = video_stats(&mut played).await;
    assert_eq!(video["stills"]["made"], 2);
    assert_eq!(video["stills"]["sent"], 0);
}

/// A person's keys and pointer reach `salsa encode` as
/// `Input`, at most one per `ENCODE_INPUT_EVERY` however many come, so its native rung sends
/// every picture while someone types or drags.
#[tokio::test(start_paused = true)]
async fn salsa_encode_hears_of_input_at_most_once_per_50_ms() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, _opener) = opened_vnc(&state).await;
    let inputs = |played: &mut PlayedHub| {
        encoded(played)
            .iter()
            .filter(|m| **m == ToEncode::Input)
            .count()
    };
    let pointer = |x| {
        ToAdapter::Pointer(salsa_ipc::PointerInput {
            x,
            y: 1,
            buttons: 0,
            wheel: None,
            relative: None,
        })
    };
    let key = ToAdapter::KeySym {
        keysym: 0x61,
        down: true,
        code: None,
    };
    // A drag's moves and a key within the interval: one `Input`.
    for x in 0..10 {
        played.hub.input(pointer(x)).await;
    }
    played.hub.input(key.clone()).await;
    settle(&played.hub).await;
    assert_eq!(inputs(&mut played), 1);
    tokio::time::advance(ENCODE_INPUT_EVERY - Duration::from_millis(1)).await;
    played.hub.input(pointer(20)).await;
    settle(&played.hub).await;
    assert_eq!(inputs(&mut played), 0, "within the interval");
    // Once the interval has passed, the next input is told.
    tokio::time::advance(Duration::from_millis(1)).await;
    played.hub.input(key).await;
    settle(&played.hub).await;
    assert_eq!(inputs(&mut played), 1);
    // What isn't a key or pointer event isn't input.
    tokio::time::advance(ENCODE_INPUT_EVERY).await;
    played.hub.input(ToAdapter::Focus(true)).await;
    settle(&played.hub).await;
    assert_eq!(inputs(&mut played), 0);
}

/// `salsa encode`'s reference access unit `n` of the native rung, of `len` bytes.
async fn native_au(played: &PlayedHub, n: u64, len: usize) {
    let mut data = vec![0, 0, 0, 1, 0x41];
    data.resize(len, 0x88);
    played
        .events
        .send(Event::Encode(FromEncode::Frame {
            coded: None,
            rung: Rung::Native,
            frame: n,
            source: 1,
            key: false,
            layer: 0,
            refine: false,
            data,
            droppable: false,
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
}

async fn video_received(played: &PlayedHub, viewer: &str, generation: u64, frame: u64, at_us: u64) {
    played
        .hub
        .send(Cmd::VideoReceived {
            viewer_id: viewer.to_owned(),
            generation,
            frame,
            at_us,
        })
        .await;
    settle(&played.hub).await;
}

/// The link's WSS writer of the hub's slot (`crate::wss`).
fn wss_of(link: &Link) -> Arc<crate::wss::WssLink> {
    match &link.transport {
        Transport::Wss { link } => link.clone(),
        Transport::WebTransport { .. } => panic!("a WSS link"),
    }
}

/// A WSS viewer's writer sends at what the hub knows of
/// its link: the opener on the native rung at its rate control's target, which falls on a link
/// with a growing queue, and a watcher on the watch rung, whose link it doesn't measure, at none.
#[tokio::test(start_paused = true)]
async fn a_wss_viewer_s_rate_is_its_rung_s_target() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let opener_wss = wss_of(&link);
    let (mut played, controller) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    rung_key(&played, Rung::Native, 1).await;
    let (_wc, link) = Conn::new();
    let watcher_wss = wss_of(&link);
    let _w = played
        .hub
        .join("jkt".into(), link, Egress::V)
        .await
        .expect("joined");
    settle(&played.hub).await;
    rung_key(&played, Rung::Watch, 2).await;
    let _ = encoded(&mut played);
    let _ = opener.take();
    let start = 5_000_000u64;
    for n in 3..=20u64 {
        tokio::time::advance(Duration::from_millis(33)).await;
        native_au(&played, n, 4_000).await;
        opener.queued.sub(opener.queued.get());
        video_received(&played, &controller, 1, n, start + n * 63_000).await;
    }
    let stats = video_stats(&mut played).await;
    let target = stats["rungs"]["native"]["rate"]["target_bps"]
        .as_u64()
        .unwrap();
    assert!(target < 1_100_000, "{stats}");
    assert_eq!(u64::from(opener_wss.rate.load(Ordering::Relaxed)), target);
    assert_eq!(watcher_wss.rate.load(Ordering::Relaxed), 0);
    // The dev stats show it, with the chunk it makes (the test's link has no socket of its own).
    let link = &stats["rungs"]["native"]["rate"]["link"];
    assert_eq!(link["transport"], "wss");
    assert_eq!(link["rate"], target);
    assert_eq!(link["chunk"], crate::wss::chunk(target as u32));
    assert_eq!(link["notsent_lowat"], serde_json::Value::Null);
}

/// The native rung's rate follows its viewer's `VideoReceived`s. Arrivals each 30 ms
/// later than the one before (a queue growing on the link) bring the target down, which `salsa
/// encode` hears as `Rate`; access units sent faster than the link has shown it carries then
/// hold the rung until they have arrived. A watcher's `VideoReceived`, and one of an old
/// attachment, change nothing.
#[tokio::test(start_paused = true)]
async fn the_native_rung_s_rate_follows_its_viewer_s_arrivals() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let (mut played, controller) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    rung_key(&played, Rung::Native, 1).await;
    let (w, _wc) = join(&played, Egress::V).await;
    rung_key(&played, Rung::Watch, 2).await;
    let _ = encoded(&mut played);
    let _ = opener.take();

    // Access units of 4,000 bytes every 33 ms (about 1 Mbps), each arriving 30 ms later than it
    // would on an empty link. The watcher's and an old attachment's arrivals are ignored.
    let start = 5_000_000u64;
    let mut rates = Vec::new();
    for n in 3..=20u64 {
        tokio::time::advance(Duration::from_millis(33)).await;
        native_au(&played, n, 4_000).await;
        // The connection took it: its queue stays empty.
        opener.queued.sub(opener.queued.get());
        let at = start + n * 33_000 + n * 30_000;
        video_received(&played, &w.viewer_id, w.generation, n, at).await;
        video_received(&played, &controller, 7, n, at).await;
        video_received(&played, &controller, 1, n, at).await;
        rates.extend(encoded(&mut played).into_iter().filter_map(|m| match m {
            ToEncode::Rate { rung, bps } => Some((rung, bps)),
            _ => None,
        }));
    }
    assert!(!rates.is_empty(), "salsa encode heard no rate");
    assert!(
        rates
            .iter()
            .all(|&(rung, bps)| rung == Rung::Native && bps < 1_100_000),
        "{rates:?}"
    );
    let stats = video_stats(&mut played).await;
    let rate = &stats["rungs"]["native"]["rate"];
    assert_eq!(rate["told_bps"], rates.last().unwrap().1, "{rate}");
    assert!(rate["decreases"].as_u64().unwrap() >= 1, "{rate}");
    assert_eq!(stats["rungs"]["watch"]["rate"], serde_json::Value::Null);

    // Now access units with no arrival: once more are in flight than the link's rate carries
    // over the least round trip and two frame intervals, the rung is held; their arrival lets
    // it go.
    let mut held_at = None;
    for n in 21..=40u64 {
        tokio::time::advance(Duration::from_millis(33)).await;
        native_au(&played, n, 4_000).await;
        opener.queued.sub(opener.queued.get());
        if holds_of(&encoded(&mut played), Rung::Native) == [true] {
            held_at = Some(n);
            break;
        }
    }
    let held_at = held_at.expect("held");
    assert!(held_at <= 30, "held only after access unit {held_at}");
    let at = start + held_at * 33_000 + 20 * 30_000;
    video_received(&played, &controller, 1, held_at, at).await;
    assert_eq!(holds_of(&encoded(&mut played), Rung::Native), [false]);
}

async fn video_late(played: &PlayedHub, viewer: &str, generation: u64, frame: u64, ms: u16) {
    played
        .hub
        .send(Cmd::VideoLate {
            viewer_id: viewer.to_owned(),
            generation,
            frame,
            ms,
        })
        .await;
    settle(&played.hub).await;
}

/// The native rung makes fewer pictures for a viewer that shows them late. Each `VideoLate` of
/// its slot widens the rung's pace by a quarter, from a 30 a second stream's interval, and
/// `salsa encode` hears it as `Pace`; one within [`super::video::LATE_GAP`] of the last isn't
/// counted, and as time passes the next step starts from an interval that narrowed back. A
/// watcher's, an old attachment's, a hidden page's and one of a frame never made change nothing.
#[tokio::test(start_paused = true)]
async fn the_native_rung_s_pace_follows_its_viewer_s_lateness() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (_opener, link) = Conn::new();
    let (mut played, controller) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    rung_key(&played, Rung::Native, 1).await;
    let (w, _wc) = join(&played, Egress::V).await;
    rung_key(&played, Rung::Watch, 2).await;
    native_au(&played, 3, 4_000).await;
    let _ = encoded(&mut played);
    let paces = |played: &mut PlayedHub| -> Vec<(Rung, u16)> {
        encoded(played)
            .into_iter()
            .filter_map(|m| match m {
                ToEncode::Pace { rung, interval_ms } => Some((rung, interval_ms)),
                _ => None,
            })
            .collect()
    };

    // Nobody's but the native rung's slot's, of a frame the session made.
    video_late(&played, &w.viewer_id, w.generation, 3, 120).await;
    video_late(&played, &controller, 7, 3, 120).await;
    video_late(&played, &controller, 1, 99, 120).await;
    assert_eq!(paces(&mut played), []);
    let stats = video_stats(&mut played).await;
    assert_eq!(stats["rungs"]["native"]["late"]["counted"], 0, "{stats}");
    assert_eq!(stats["rungs"]["watch"]["late"], serde_json::Value::Null);

    // Its own: 33.3 ms × 1.25, then again once the gap has passed, and not within it.
    video_late(&played, &controller, 1, 3, 120).await;
    assert_eq!(paces(&mut played), [(Rung::Native, 41)]);
    tokio::time::advance(Duration::from_millis(100)).await;
    video_late(&played, &controller, 1, 3, 150).await;
    assert_eq!(paces(&mut played), []);
    tokio::time::advance(Duration::from_millis(100)).await;
    video_late(&played, &controller, 1, 3, 180).await;
    // (41 ms, a fifth of a second later 40.1, a quarter wider.)
    assert_eq!(paces(&mut played), [(Rung::Native, 50)]);
    let stats = video_stats(&mut played).await;
    let late = &stats["rungs"]["native"]["late"];
    assert_eq!(late["counted"], 2, "{late}");
    assert_eq!(late["ignored"], 1, "{late}");
    assert_eq!(late["last_ms"], 180, "{late}");
    assert_eq!(late["interval_ms"], 50, "{late}");

    // Ten seconds on the pace has narrowed back to none, and a step starts from the full rate.
    tokio::time::advance(Duration::from_secs(10)).await;
    let stats = video_stats(&mut played).await;
    let late = &stats["rungs"]["native"]["late"];
    assert_eq!(late["interval_ms"], serde_json::Value::Null, "{late}");
    video_late(&played, &controller, 1, 3, 90).await;
    assert_eq!(paces(&mut played), [(Rung::Native, 41)]);

    // A hidden page shows nothing: its lateness is no decoder's.
    played
        .hub
        .send(Cmd::Visibility {
            viewer_id: controller.clone(),
            generation: 1,
            state: Visibility::Hidden,
        })
        .await;
    settle(&played.hub).await;
    tokio::time::advance(Duration::from_secs(1)).await;
    video_late(&played, &controller, 1, 3, 90).await;
    assert_eq!(paces(&mut played), []);
}

/// The rate control's hold of the native rung ends by time. Once overuse has
/// held the rung, with its access units still in flight and none arriving (a link that takes
/// longer than the window to drain), the hold lifts [`super::rate::QUEUED_HOLD`] after the
/// overuse: the picture doesn't freeze for good. An arrival after that doesn't hold it again.
#[tokio::test(start_paused = true)]
async fn the_rate_control_s_hold_ends_by_time() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let (mut played, controller) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    rung_key(&played, Rung::Native, 1).await;
    let _ = encoded(&mut played);
    let _ = opener.take();

    // Overuse: each access unit arrives 30 ms later than the one before.
    let start = 5_000_000u64;
    for n in 3..=20u64 {
        tokio::time::advance(Duration::from_millis(33)).await;
        native_au(&played, n, 4_000).await;
        opener.queued.sub(opener.queued.get());
        video_received(&played, &controller, 1, n, start + n * 63_000).await;
    }
    let overused = Instant::now();
    let _ = encoded(&mut played);
    // Then none arrive: the rung is held.
    let mut n = 20;
    loop {
        n += 1;
        assert!(n <= 40, "never held");
        tokio::time::advance(Duration::from_millis(33)).await;
        native_au(&played, n, 4_000).await;
        opener.queued.sub(opener.queued.get());
        if holds_of(&encoded(&mut played), Rung::Native) == [true] {
            break;
        }
    }
    // Nothing arrives, and the window's time passes: the hub lets the rung go by itself.
    let until = overused + super::rate::QUEUED_HOLD;
    tokio::time::advance(until - Instant::now() - Duration::from_millis(5)).await;
    settle(&played.hub).await;
    assert!(
        holds_of(&encoded(&mut played), Rung::Native).is_empty(),
        "still held"
    );
    tokio::time::advance(Duration::from_millis(10)).await;
    settle(&played.hub).await;
    assert_eq!(holds_of(&encoded(&mut played), Rung::Native), [false]);
    // The access units in flight arrive late: no new hold, and no Hold at all.
    video_received(&played, &controller, 1, n, start + n * 63_000 + 2_000_000).await;
    assert!(holds_of(&encoded(&mut played), Rung::Native).is_empty());
    let stats = video_stats(&mut played).await;
    assert_eq!(stats["rungs"]["native"]["rate"]["in_flight"], 0);
}

/// A page that says it answers each access unit
/// (`Hello.video_received`) is held from its link's first ones, before any `VideoReceived` came:
/// once more than [`super::rate::START_WINDOW`] is in flight, and its first arrival lets the rung
/// go. Its vnc adapter isn't told the link is full: nothing is known of it yet, and a fast link's
/// first round trip is held as well (`desktop.vnc.pacing.link`). One that didn't say so is never
/// held for them, however many go unanswered.
#[tokio::test(start_paused = true)]
async fn a_page_that_answers_is_held_from_its_first_access_unit() {
    for answers in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let state = dev_state(dir.path()).await;
        let (mut opener, link) = Conn::new();
        let link = Link {
            video_received: answers,
            ..link
        };
        let (mut played, controller) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
        rung_key(&played, Rung::Native, 1).await;
        let _ = opener.take();
        let mut held_at = None;
        for n in 2..=60u64 {
            tokio::time::advance(Duration::from_millis(33)).await;
            native_au(&played, n, 10_000).await;
            opener.queued.sub(opener.queued.get());
            if holds_of(&encoded(&mut played), Rung::Native) == [true] {
                held_at = Some(n);
                break;
            }
        }
        if !answers {
            assert_eq!(held_at, None, "a page that doesn't answer was held");
            continue;
        }
        // The key frame, and two of 10,000 bytes: over 16 KiB.
        assert_eq!(held_at, Some(3));
        assert_eq!(fulls(&mut played), [], "a link's start isn't a full link");
        // The key frame arrives, and the first of them: 10,000 bytes left in flight.
        video_received(&played, &controller, 1, 2, 5_000_000).await;
        assert_eq!(holds_of(&encoded(&mut played), Rung::Native), [false]);
    }
}

/// A simulated link of `bps` under one watcher's connection: the connection takes what the hub
/// queues for it while less than a QUIC receive window's [`WINDOW`] is on the link, the link
/// carries it at `bps`, and the watcher answers each `VideoFrame` with its `VideoReceived` as it
/// arrives whole, [`ONE_WAY`] later at the edge.
struct SimLink {
    bps: u64,
    /// What the hub queued and the connection hasn't taken: (its frames, bytes).
    edge: VecDeque<(Vec<u64>, u64)>,
    /// What is on the link: (its frames, bytes, when it was queued, when it arrives), in µs of
    /// the run.
    link: VecDeque<(Vec<u64>, u64, u64, u64)>,
    on_link: u64,
    free_us: u64,
    /// The `VideoReceived`s on their way: (when they reach the edge, frame, arrival).
    feedback: VecDeque<(u64, u64, u64)>,
    /// When each message the hub queued was: by its first frame.
    queued_at: HashMap<u64, u64>,
    /// The most the edge held queued that the connection couldn't take, and each arrival's
    /// queue delay (ms, its link's time to carry it included) with its second.
    most_queued: u64,
    queue_ms: Vec<(u64, u64)>,
    /// The frames that arrived, with the second they did.
    arrived: Vec<(u64, u64)>,
}

impl SimLink {
    const WINDOW: u64 = 65_536;
    const ONE_WAY: u64 = 20_000;

    fn new(bps: u64) -> Self {
        Self {
            bps,
            edge: VecDeque::new(),
            link: VecDeque::new(),
            on_link: 0,
            free_us: 0,
            feedback: VecDeque::new(),
            queued_at: HashMap::new(),
            most_queued: 0,
            queue_ms: Vec::new(),
            arrived: Vec::new(),
        }
    }

    /// What the hub sent the connection at `now_us`.
    fn queued(&mut self, conn: &mut Conn, now_us: u64) {
        for event in conn.take() {
            let (frames, bytes) = match &event {
                ConnEvent::Desktop(messages, _) => (
                    messages
                        .iter()
                        .filter(|(channel, _)| *channel == VIDEO)
                        .filter_map(|(_, m)| match VideoMessage::decode(m) {
                            Ok(VideoMessage::VideoFrame(f)) => Some(f.frame),
                            _ => None,
                        })
                        .collect::<Vec<_>>(),
                    messages.iter().map(|(_, m)| m.len() as u64).sum(),
                ),
                _ => continue,
            };
            if let Some(&f) = frames.first() {
                self.queued_at.insert(f, now_us);
            }
            self.edge.push_back((frames, bytes));
        }
    }

    /// Moves the run on to `now_us`: what arrives, what the connection takes, and the
    /// `VideoReceived`s that reach the edge.
    async fn step(&mut self, played: &PlayedHub, a: &Attach, conn: &Conn, now_us: u64) {
        while self.link.front().is_some_and(|l| l.3 <= now_us) {
            let (frames, bytes, queued_us, arrive_us) = self.link.pop_front().unwrap();
            self.on_link -= bytes;
            let second = arrive_us / 1_000_000;
            self.queue_ms
                .push((second, (arrive_us - queued_us - Self::ONE_WAY) / 1000));
            for f in frames {
                self.arrived.push((second, f));
                self.feedback
                    .push_back((arrive_us + Self::ONE_WAY, f, arrive_us));
            }
        }
        let mut taken = 0;
        while self.on_link < Self::WINDOW
            && let Some((frames, bytes)) = self.edge.pop_front()
        {
            let queued_us = frames
                .first()
                .and_then(|f| self.queued_at.remove(f))
                .unwrap_or(now_us);
            self.free_us = self.free_us.max(now_us) + bytes * 8 * 1_000_000 / self.bps;
            self.on_link += bytes;
            taken += bytes;
            self.link
                .push_back((frames, bytes, queued_us, self.free_us + Self::ONE_WAY));
        }
        if taken > 0 {
            queue(played, a, conn, -(taken as i64)).await;
        }
        self.most_queued = self.most_queued.max(conn.queued.get());
        while self.feedback.front().is_some_and(|f| f.0 <= now_us) {
            let (_, frame, at_us) = self.feedback.pop_front().unwrap();
            // The page's clock is 3 s ahead of the edge's: only differences count.
            video_received(played, &a.viewer_id, a.generation, frame, at_us + 3_000_000).await;
        }
    }
}

/// A watcher on a link slower than the watch rung
/// (800 kbit/s under a rung of about 960: 360 the base layer, 180 the middle one, 420 the top)
/// misses the top layer from what its `VideoReceived`s measure, long before the edge's queue to
/// it would grow: the edge never holds a byte of it past the connection's window, its arrivals
/// queue little, it stays live, and its picture moves at the base and middle layers' rate all
/// the way (now and then it tries the top layer again, less and less often). The watcher on a
/// fast link, whose page stalls a moment (its arrivals late, not spread out), and the opener on
/// the native rung get every access unit, and the rungs are neither held nor retargeted.
#[tokio::test(start_paused = true)]
async fn a_watcher_s_link_takes_its_top_layer_away_before_its_queue_grows() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut played, mut opener) = opened_vnc(&state).await;
    let (a, mut ac) = join(&played, Egress::V).await;
    let (s, mut sc) = join(&played, Egress::V).await;
    // The key frame starts it, bigger than any other.
    rung_config(&played, Rung::Watch).await;
    rung_au_of(&played, Rung::Watch, 2, Au::Key, 20_000).await;
    let _ = encoded(&mut played);
    let _ = opener.take();
    ac.take();
    let mut link = SimLink::new(800_000);
    link.queued(&mut sc, 0);

    // 20 s at 30 access units a second on each rung, the watch rung in L1T3's order.
    let gop = [
        (Au::Ref, 6_000),
        (Au::Drop, 3_500),
        (Au::Mid, 3_000),
        (Au::Drop, 3_500),
    ];
    let seconds = 20u64;
    let mut n = 2;
    let (mut native, mut watch, mut tops) = (0, 0, vec![0u32; seconds as usize]);
    // The fast watcher's page answers each frame at once, but for 300 ms from 10 s, when it
    // stalls and answers them all at its end, late and together.
    let stall = 10_000_000..10_300_000;
    let (mut fast, mut stalled) = (0, Vec::new());
    for now_us in (0..seconds * 1_000_000).step_by(1_000) {
        if now_us > 0 {
            tokio::time::advance(Duration::from_millis(1)).await;
        }
        if now_us % 33_000 == 0 {
            n += 1;
            native_au(&played, n, 4_000).await;
            opener.queued.sub(opener.queued.get());
            native += 1;
            n += 1;
            let (au, len) = gop[watch % 4];
            rung_au_of(&played, Rung::Watch, n, au, len).await;
            if matches!(au, Au::Drop) {
                tops[(now_us / 1_000_000) as usize] += 1;
            }
            watch += 1;
            ac.queued.sub(ac.queued.get());
            for v in v_of(&ac.take()) {
                if let V::Frame(f, _) = v {
                    fast += 1;
                    stalled.push(f);
                }
            }
            link.queued(&mut sc, now_us);
        }
        if !stall.contains(&now_us) {
            for f in stalled.drain(..) {
                video_received(&played, &a.viewer_id, a.generation, f, now_us + 3_000_000).await;
            }
        }
        link.step(&played, &s, &sc, now_us).await;
    }

    // The connection's window was never full: the edge held nothing back for it.
    assert!(
        link.most_queued < 16_384,
        "the edge held {} bytes for it",
        link.most_queued
    );
    // Its arrivals queued little once its link was measured (from 2 s on).
    let mut late: Vec<u64> = link
        .queue_ms
        .iter()
        .filter(|&&(second, _)| second >= 2)
        .map(|&(_, ms)| ms)
        .collect();
    late.sort_unstable();
    let p95 = late[(late.len() - 1) * 95 / 100];
    assert!(p95 <= 150, "its queue delay's p95 is {p95} ms");
    // Its picture moved every second, at least at the base and middle layers' 15 a second.
    for second in 1..seconds - 1 {
        let got = link.arrived.iter().filter(|&&(t, _)| t == second).count();
        assert!(got >= 14, "{got} frames arrived in second {second}");
    }
    let video = video_stats(&mut played).await;
    let stats = slot_stats(&video, 3);
    assert_eq!(stats["state"], "live", "{stats}");
    assert_eq!(stats["dropped_middle"], 0, "{stats}");
    // It missed most of the top layer, from its link.
    let top_rung: u32 = tops[10..].iter().sum();
    let missed = stats["link"]["dropped"].as_u64().unwrap();
    assert!(
        missed >= u64::from(top_rung) * 3 / 4,
        "missed {missed}: {stats}"
    );
    assert_eq!(
        stats["dropped"], missed,
        "every miss was its link's: {stats}"
    );
    // It takes two layers, and tries the third less and less often.
    assert_eq!(stats["link"]["layers"], 2, "{stats}");
    assert!(
        stats["link"]["more_wait_ms"].as_u64().unwrap() >= 8_000,
        "{stats}"
    );
    // Everyone else got every access unit.
    assert_eq!(fast, watch, "the fast watcher");
    assert_eq!(slot_stats(&video, 2)["dropped"], 0, "{video}");
    assert!(
        slot_stats(&video, 2)["link"]["decreases"].as_u64().unwrap() >= 1,
        "its stall was an overuse: {video}"
    );
    assert_eq!(v_of(&opener.take()).len(), native, "the opener");
    let sent = encoded(&mut played);
    assert!(
        !sent
            .iter()
            .any(|m| matches!(m, ToEncode::Hold { .. } | ToEncode::Rate { .. })),
        "{sent:?}"
    );
}

/// The `LinkFull`s the hub sent the adapter since the last call: each one's viewer, and whether
/// its link is full.
fn fulls(played: &mut PlayedHub) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    while let Ok(m) = played.adapter.try_recv() {
        if let ToAdapter::LinkFull { viewer_id, full } = m {
            out.push((viewer_id, full));
        }
    }
    out
}

/// VNC pacing: a vnc session's requests are paced to the opener's link. On a slow link (each
/// access unit arriving later than the one before, then none arriving), the adapter is told the
/// link is full once more bytes are in flight than it carries over its round trip and two frame
/// intervals, never before, and that it has room once they arrived; a hold that ends by time
/// tells it too, and so does the opener's detach. It is told exactly as the native rung is
/// held. A watcher's arrivals tell it nothing.
#[tokio::test(start_paused = true)]
async fn a_vnc_opener_s_full_link_holds_its_adapter_s_requests() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let (mut played, controller) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    rung_key(&played, Rung::Native, 1).await;
    let (w, _wc) = join(&played, Egress::V).await;
    rung_key(&played, Rung::Watch, 2).await;
    let _ = encoded(&mut played);
    let _ = opener.take();

    // The queue grows on the link: overuse, and the target comes down. Everything sent has
    // arrived, so the link isn't full.
    let start = 5_000_000u64;
    for n in 3..=20u64 {
        tokio::time::advance(Duration::from_millis(33)).await;
        native_au(&played, n, 4_000).await;
        opener.queued.sub(opener.queued.get());
        video_received(&played, &w.viewer_id, w.generation, n, start + n * 63_000).await;
        video_received(&played, &controller, 1, n, start + n * 63_000).await;
    }
    assert_eq!(fulls(&mut played), [], "nothing in flight");
    let _ = encoded(&mut played);

    // Then access units with no arrival: the adapter hears nothing while the bytes in flight
    // are within the link's window, and that the link is full with the access unit that
    // passes it, as the rung is held.
    let mut n = 20;
    loop {
        n += 1;
        assert!(n <= 40, "never full");
        tokio::time::advance(Duration::from_millis(33)).await;
        native_au(&played, n, 4_000).await;
        opener.queued.sub(opener.queued.get());
        let told = fulls(&mut played);
        let holds = holds_of(&encoded(&mut played), Rung::Native);
        if told.is_empty() {
            assert!(holds.is_empty(), "held with room on the link");
            continue;
        }
        assert_eq!(told, [(controller.clone(), true)]);
        assert_eq!(holds, [true]);
        break;
    }
    // The window is the link's incoming rate over its least round trip and two frame intervals:
    // what is in flight passed it with the last access unit, and not with the one before.
    let stats = video_stats(&mut played).await;
    let rate = &stats["rungs"]["native"]["rate"];
    let bps = rate["incoming_bps"].as_f64().expect("an incoming rate");
    let trip = rate["min_trip_ms"].as_f64().expect("a round trip") / 1000.0;
    let in_flight = rate["in_flight"].as_f64().expect("bytes in flight");
    let window = bps / 8.0 * (trip + super::rate::SLACK.as_secs_f64());
    let one = in_flight / (n - 20) as f64;
    assert!(
        in_flight > window,
        "{in_flight} in flight, a window of {window}"
    );
    assert!(in_flight - one <= window, "full before the window: {rate}");
    // More of what was in flight changes nothing; the arrival of the last makes room.
    video_received(&played, &controller, 1, n - 1, start + n * 63_000).await;
    assert_eq!(fulls(&mut played), []);
    video_received(&played, &controller, 1, n, start + n * 63_000 + 30_000).await;
    assert_eq!(fulls(&mut played), [(controller.clone(), false)]);
    assert_eq!(holds_of(&encoded(&mut played), Rung::Native), [false]);

    // Full again, and nothing arrives: the hold ends by time, and the adapter hears that too.
    let mut m = n;
    loop {
        m += 1;
        assert!(m <= n + 20, "never full again");
        tokio::time::advance(Duration::from_millis(33)).await;
        native_au(&played, m, 4_000).await;
        opener.queued.sub(opener.queued.get());
        let told = fulls(&mut played);
        if !told.is_empty() {
            assert_eq!(told, [(controller.clone(), true)]);
            break;
        }
    }
    tokio::time::advance(super::rate::QUEUED_HOLD + Duration::from_millis(5)).await;
    settle(&played.hub).await;
    assert_eq!(fulls(&mut played), [(controller.clone(), false)]);
    assert_eq!(holds_of(&encoded(&mut played), Rung::Native), [true, false]);
}

/// VNC pacing: on a fast link nothing is held back. Access units that arrive as they are sent,
/// a round trip later, show no queue: the adapter is never told the link is full, however much
/// is sent, and the rung is never held. An rdp desktop's adapter is never told either: its
/// target hears of the link through autodetect.
#[tokio::test(start_paused = true)]
async fn a_fast_link_holds_no_vnc_request() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let (mut played, controller) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    rung_key(&played, Rung::Native, 1).await;
    let _ = encoded(&mut played);
    let _ = opener.take();
    // 60,000 bytes every 33 ms (about 14.5 Mbps), each access unit back 20 ms after it went,
    // with two more in flight behind it.
    let start = 5_000_000u64;
    for n in 3..=120u64 {
        tokio::time::advance(Duration::from_millis(33)).await;
        native_au(&played, n, 60_000).await;
        opener.queued.sub(opener.queued.get());
        if n >= 5 {
            video_received(&played, &controller, 1, n - 2, start + (n - 2) * 33_000).await;
        }
    }
    assert_eq!(fulls(&mut played), [], "a fast link is never full");
    assert!(holds_of(&encoded(&mut played), Rung::Native).is_empty());
    let stats = video_stats(&mut played).await;
    let rate = &stats["rungs"]["native"]["rate"];
    assert_eq!(rate["decreases"], 0, "{rate}");
    assert!(rate["in_flight"].as_u64().unwrap() >= 120_000, "{rate}");

    // The slow link again, on an rdp desktop: its rung is held, and its adapter told nothing.
    let (mut opener, link) = Conn::new();
    let (mut played, controller, _frame) =
        super::testing::rdp_desktop(state.audit.clone(), false, Egress::V, link).await;
    rung_key(&played, Rung::Native, 1).await;
    let _ = encoded(&mut played);
    let _ = opener.take();
    for n in 3..=20u64 {
        tokio::time::advance(Duration::from_millis(33)).await;
        native_au(&played, n, 4_000).await;
        opener.queued.sub(opener.queued.get());
        video_received(&played, &controller, 1, n, start + n * 63_000).await;
    }
    let _ = encoded(&mut played);
    let mut held = false;
    for n in 21..=40u64 {
        tokio::time::advance(Duration::from_millis(33)).await;
        native_au(&played, n, 4_000).await;
        opener.queued.sub(opener.queued.get());
        held |= holds_of(&encoded(&mut played), Rung::Native) == [true];
    }
    assert!(held, "the rdp desktop's rung was never held");
    assert_eq!(
        fulls(&mut played),
        [],
        "an rdp host hears of the link by autodetect"
    );
}

/// A person's rdp session on V has no passthrough primary, so its target's bandwidth
/// answers are bounded by twice the native rung's rate, and its RTT answers are the target
/// leg's. A vnc desktop's adapter is told nothing: it has no autodetect.
#[tokio::test(start_paused = true)]
async fn an_rdp_opener_on_v_bounds_autodetect_by_its_rung() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    for rdp in [true, false] {
        let (mut opener, link) = Conn::new();
        let (mut played, controller) = if rdp {
            let (played, controller, _frame) =
                super::testing::rdp_desktop(state.audit.clone(), false, Egress::V, link).await;
            (played, controller)
        } else {
            vnc_desktop(state.audit.clone(), Egress::V, link).await
        };
        rung_key(&played, Rung::Native, 1).await;
        let _ = encoded(&mut played);
        let _ = opener.take();
        // The queue grows on the link: the target comes down.
        let start = 5_000_000u64;
        for n in 3..=20u64 {
            tokio::time::advance(Duration::from_millis(33)).await;
            native_au(&played, n, 4_000).await;
            opener.queued.sub(opener.queued.get());
            video_received(&played, &controller, 1, n, start + n * 63_000).await;
        }
        let mut links = Vec::new();
        while let Ok(m) = played.adapter.try_recv() {
            if let ToAdapter::Link { rtt_ms, kbps } = m {
                links.push((rtt_ms, kbps));
            }
        }
        let stats = video_stats(&mut played).await;
        if !rdp {
            assert_eq!(links, [], "a vnc desktop has no autodetect");
            assert_eq!(stats["link"], serde_json::Value::Null);
            continue;
        }
        let target = stats["rungs"]["native"]["rate"]["target_bps"]
            .as_u64()
            .expect("a target");
        let &(rtt, kbps) = links.last().expect("the adapter was told the link");
        assert_eq!(rtt, 0, "the target leg's RTT");
        let bound = u64::from(kbps);
        let want = target / 1000 * u64::from(super::link::TOP_RUNG_SHARE);
        // Told when it moved 10%: within that of the target's now.
        assert!(
            bound.abs_diff(want) * 10 <= want,
            "bound {bound} against {want}: {links:?}"
        );
        assert!(bound < 2 * 16_000, "the rate came down: {links:?}");
    }
}

/// The `Exact` asks the hub sent `salsa frame` since the last call: each one's id, rects (`None`,
/// the whole picture) and budget.
fn exact_asks(played: &mut PlayedHub) -> Vec<(u64, Option<Vec<salsa_ipc::picture::Rect>>, u32)> {
    let mut out = Vec::new();
    if let Some(rx) = played.frame.as_mut() {
        while let Ok(m) = rx.try_recv() {
            if let ToFrame::Exact {
                id, rects, budget, ..
            } = m
            {
                out.push((id, rects, budget));
            }
        }
    }
    out
}

/// The `Exact` parts a connection was sent: each one's place.
fn exact_of(events: &[ConnEvent]) -> Vec<(u16, u16, u16, u16)> {
    let mut out = Vec::new();
    for e in events {
        let ConnEvent::Desktop(messages, _) = e else {
            continue;
        };
        for (channel, m) in messages {
            if let (true, Ok(VideoMessage::Exact(e))) = (*channel == VIDEO, VideoMessage::decode(m))
            {
                out.push((e.x, e.y, e.width, e.height));
            }
        }
    }
    out
}

/// Whether each `Exact` among the viewer's events says it is fresh.
fn fresh_of(events: &[ConnEvent]) -> Vec<bool> {
    let mut out = Vec::new();
    for e in events {
        let ConnEvent::Desktop(messages, _) = e else {
            continue;
        };
        for (channel, m) in messages {
            if let (true, Ok(VideoMessage::Exact(e))) = (*channel == VIDEO, VideoMessage::decode(m))
            {
                out.push(e.fresh);
            }
        }
    }
    out
}

/// A still screen's pixels over the video (`hub_exact.rs`). The native rung's viewer, whose
/// client says it takes them, is sent `salsa frame`'s exact parts once what is stale has been
/// left alone for 700 ms (a key typed or a cursor's blink is no exact part of its own), with no
/// wait for the encoder's refinement, which is told to hold: first the whole picture, then
/// what later access units coded. A part an access unit crossed is not sent and is asked for
/// again; what the budget left is asked for once the sent bytes have had their time. With
/// nothing left to ask for, the encoder is told what the viewer has exact, and refines the
/// rest; where something changes for good (a cursor's blink), 2 s after the change. A client
/// that doesn't say it takes them is asked for nothing, and its encoder told nothing.
#[tokio::test(start_paused = true)]
async fn a_settled_native_rung_s_viewer_is_sent_the_screen_exact() {
    use salsa_ipc::picture::Rect;
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    let au = |played: &PlayedHub, n: u64, refine: bool, coded: Option<Vec<Rect>>| {
        let events = played.events.clone();
        async move {
            events
                .send(Event::Encode(FromEncode::Frame {
                    rung: Rung::Native,
                    frame: n,
                    source: 1,
                    key: false,
                    layer: 0,
                    droppable: false,
                    refine,
                    data: vec![0, 0, 0, 1, 0x41, 0x88],
                    coded,
                }))
                .await
                .unwrap();
        }
    };
    let answer = |played: &PlayedHub, id: u64, parts: Vec<Rect>, left: Vec<Rect>| {
        let events = played.events.clone();
        async move {
            events
                .send(Event::Frame(FromFrame::Exact {
                    id,
                    source: 1,
                    parts: parts.into_iter().map(|r| (r, vec![0x89, b'P'])).collect(),
                    left,
                }))
                .await
                .unwrap();
        }
    };
    // What the encoder was told of the exact parts since the last call: whether its viewer
    // takes them, and each word to refine with what the viewer has exact.
    let told = |played: &mut PlayedHub| {
        let (mut modes, mut sharpens) = (Vec::new(), Vec::new());
        for m in encoded(played) {
            match m {
                ToEncode::Exact { rung, on } => {
                    assert_eq!(rung, Rung::Native);
                    modes.push(on);
                }
                ToEncode::Sharpen { rung, exact } => {
                    assert_eq!(rung, Rung::Native);
                    sharpens.push(exact);
                }
                _ => {}
            }
        }
        (modes, sharpens)
    };

    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let link = Link {
        exact: true,
        ..link
    };
    let (mut played, _) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    rung_key(&played, Rung::Native, 1).await;
    settle(&played.hub).await;
    opener.take();
    // The encoder hears with the first picture that its viewer takes the parts; nothing is
    // asked for while the key frame is new.
    assert_eq!(told(&mut played), (vec![true], vec![]));
    assert!(exact_asks(&mut played).is_empty(), "not at once");

    // Left alone for long enough: the whole picture is asked for, within a budget, with no
    // word from the encoder.
    tokio::time::advance(Duration::from_secs(1)).await;
    settle(&played.hub).await;
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    let (id, rects, budget) = asks[0].clone();
    assert_eq!(rects, None, "everything is stale after a key frame");
    assert!((4 * 1024..=256 * 1024).contains(&budget), "{budget}");
    // The answer's parts go to the viewer, and what the budget left is asked for next.
    answer(
        &played,
        id,
        vec![rect(0, 0, 64, 32)],
        vec![rect(0, 32, 64, 32)],
    )
    .await;
    settle(&played.hub).await;
    let sent = opener.take();
    assert_eq!(exact_of(&sent), [(0, 0, 64, 32)]);
    assert_eq!(fresh_of(&sent), [false], "the stream's picture, made exact");
    assert_eq!(told(&mut played).1, Vec::<Vec<Rect>>::new(), "more to ask");
    tokio::time::advance(Duration::from_millis(200)).await;
    settle(&played.hub).await;
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert_eq!(asks[0].1, Some(vec![rect(0, 32, 64, 32)]));
    answer(&played, asks[0].0, vec![rect(0, 32, 64, 32)], Vec::new()).await;
    settle(&played.hub).await;
    assert_eq!(exact_of(&opener.take()), [(0, 32, 64, 32)]);
    // Nothing is left: the encoder refines what the viewer doesn't have exact.
    assert_eq!(
        told(&mut played),
        (vec![], vec![vec![rect(0, 0, 64, 32), rect(0, 32, 64, 32)]])
    );
    tokio::time::advance(Duration::from_secs(1)).await;
    settle(&played.hub).await;
    assert!(exact_asks(&mut played).is_empty(), "nothing is stale");

    // A refinement is no change of the screen's: what it coded is asked for with no wait.
    au(&played, 2, true, Some(vec![rect(64, 0, 64, 64)])).await;
    settle(&played.hub).await;
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert_eq!(asks[0].1, Some(vec![rect(64, 0, 64, 64)]));
    answer(&played, asks[0].0, vec![rect(64, 0, 64, 64)], Vec::new()).await;
    settle(&played.hub).await;
    assert_eq!(exact_of(&opener.take()), [(64, 0, 64, 64)]);
    assert_eq!(told(&mut played).1, [vec![rect(64, 0, 64, 64)]]);

    // An access unit that says what it codes: that alone is stale, and asked for once it has
    // been left alone.
    au(&played, 3, false, Some(vec![rect(16, 16, 32, 16)])).await;
    settle(&played.hub).await;
    assert!(
        exact_asks(&mut played).is_empty(),
        "what was just coded may be coded again"
    );
    tokio::time::advance(Duration::from_secs(1)).await;
    settle(&played.hub).await;
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert_eq!(asks[0].1, Some(vec![rect(16, 16, 32, 16)]), "{asks:?}");
    assert!(told(&mut played).1.is_empty(), "the refinement is held");
    // An access unit crosses the answer: the part it touches isn't sent, and is asked for again
    // with what the access unit coded.
    au(&played, 4, false, Some(vec![rect(0, 0, 16, 16)])).await;
    settle(&played.hub).await;
    answer(&played, asks[0].0, vec![rect(0, 0, 64, 64)], Vec::new()).await;
    settle(&played.hub).await;
    assert!(
        exact_of(&opener.take()).is_empty(),
        "a part older than the video's picture"
    );
    // At once, for what was not just coded (`salsa frame` is told to avoid what was, and has
    // nothing else here).
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert_eq!(
        asks[0].1,
        Some(vec![rect(0, 0, 16, 16), rect(0, 0, 64, 64)]),
        "{asks:?}"
    );
    let stats = video_stats(&mut played).await;
    assert_eq!(stats["exact"]["crossed"], 1, "{stats}");
    assert_eq!(stats["exact"]["parts"], 3, "{stats}");
    answer(&played, asks[0].0, Vec::new(), Vec::new()).await;
    // What was just coded is asked for once it has been left alone.
    tokio::time::advance(Duration::from_secs(1)).await;
    settle(&played.hub).await;
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert_eq!(asks[0].1, Some(vec![rect(0, 0, 16, 16)]), "{asks:?}");
    answer(&played, asks[0].0, vec![rect(0, 0, 64, 64)], Vec::new()).await;
    settle(&played.hub).await;
    assert_eq!(exact_of(&opener.take()), [(0, 0, 64, 64)]);
    assert_eq!(told(&mut played).1, [vec![rect(0, 0, 64, 64)]]);

    // A cursor that blinks is never left alone: no part is asked for, and the encoder is told
    // to refine 2 s after the first blink, so that nothing else waits for the cursor.
    for n in 0..3 {
        au(&played, 5 + n, false, Some(vec![rect(128, 128, 16, 16)])).await;
        settle(&played.hub).await;
        tokio::time::advance(Duration::from_millis(600)).await;
        settle(&played.hub).await;
    }
    assert!(exact_asks(&mut played).is_empty());
    assert!(
        told(&mut played).1.is_empty(),
        "1.8 s after the first blink"
    );
    au(&played, 8, false, Some(vec![rect(128, 128, 16, 16)])).await;
    settle(&played.hub).await;
    tokio::time::advance(Duration::from_millis(300)).await;
    settle(&played.hub).await;
    assert!(exact_asks(&mut played).is_empty());
    assert_eq!(told(&mut played).1, [Vec::<Rect>::new()]);

    // A client that doesn't say it takes them is asked for nothing, and its encoder refines
    // by itself.
    let (mut plain, link) = Conn::new();
    let (mut played, _) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    rung_key(&played, Rung::Native, 1).await;
    tokio::time::advance(Duration::from_secs(1)).await;
    settle(&played.hub).await;
    assert!(exact_asks(&mut played).is_empty());
    assert!(exact_of(&plain.take()).is_empty());
    assert_eq!(told(&mut played), (vec![], vec![]));
}

/// A small change that `salsa frame` sends as it is (`FromFrame::Direct`) goes to the exact
/// parts' viewer at once, with no access unit; `salsa frame` is told when the viewer takes
/// such parts, after the encoder. An access unit of an older picture that codes over such a
/// part shows what was there before it: that is asked for at once, not once it has been left
/// alone. With nobody to take it, the part is stale for whoever is next.
#[tokio::test(start_paused = true)]
async fn a_small_change_goes_to_the_viewer_as_it_is() {
    use salsa_ipc::picture::Rect;
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let link = Link {
        exact: true,
        ..link
    };
    let (mut played, _) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    rung_key(&played, Rung::Native, 1).await;
    settle(&played.hub).await;
    opener.take();
    // `salsa frame` hears that the viewer takes parts.
    let mut direct = Vec::new();
    while let Ok(m) = played.frame.as_mut().unwrap().try_recv() {
        if let ToFrame::Direct { on } = m {
            direct.push(on);
        }
    }
    assert_eq!(direct.last(), Some(&true), "{direct:?}");
    // The whole picture comes exact first.
    tokio::time::advance(Duration::from_secs(1)).await;
    settle(&played.hub).await;
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    let answer = |played: &PlayedHub, id: u64, parts: Vec<Rect>| {
        let events = played.events.clone();
        async move {
            events
                .send(Event::Frame(FromFrame::Exact {
                    id,
                    source: 1,
                    parts: parts.into_iter().map(|r| (r, vec![0x89, b'P'])).collect(),
                    left: Vec::new(),
                }))
                .await
                .unwrap();
        }
    };
    answer(&played, asks[0].0, vec![rect(0, 0, 1024, 64)]).await;
    settle(&played.hub).await;
    opener.take();

    // A key's glyph, as it is: to the viewer at once, and nothing is asked for.
    let glyph = rect(8, 8, 10, 18);
    (played.events)
        .send(Event::Frame(FromFrame::Direct {
            source: 5,
            parts: vec![(glyph, vec![0x89, b'P', b'N', b'G'])],
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
    let sent = opener.take();
    assert_eq!(exact_of(&sent), [(8, 8, 10, 18)]);
    assert_eq!(fresh_of(&sent), [true], "it is the screen's change");
    tokio::time::advance(Duration::from_secs(1)).await;
    settle(&played.hub).await;
    assert!(exact_asks(&mut played).is_empty(), "nothing is stale");
    let stats = video_stats(&mut played).await;
    assert_eq!(stats["exact"]["direct"]["parts"], 1, "{stats}");

    // An access unit of display frame 4, which codes over it: the viewer shows frame 4's
    // picture there again, and is sent frame 5's at once.
    (played.events)
        .send(Event::Encode(FromEncode::Frame {
            rung: Rung::Native,
            frame: 2,
            source: 4,
            key: false,
            layer: 0,
            droppable: false,
            refine: false,
            data: vec![0, 0, 0, 1, 0x41, 0x88],
            coded: Some(vec![rect(0, 0, 64, 64)]),
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "at once: {asks:?}");
    assert_eq!(asks[0].1, Some(vec![rect(0, 0, 64, 64)]));
}

/// A drag's pauses are no still screen. While the controller holds a pointer button down,
/// `salsa encode` is told so (`Pressed`, when it changes), and nothing is asked for until
/// the screen has been left alone for a second: an RDP desktop's dragged window comes in
/// bursts with a quarter of a second and more between them, and each pause was long enough for
/// the parts of the whole window's place to be asked for, made and sent. With the button up, or
/// a second after the last change, what is stale is asked for as ever. A controller whose
/// connection goes takes its button with it.
#[tokio::test(start_paused = true)]
async fn a_drag_s_pauses_are_asked_no_exact_parts() {
    use salsa_ipc::picture::Rect;
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let link = Link {
        exact: true,
        ..link
    };
    let (mut played, controller) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    rung_key(&played, Rung::Native, 1).await;
    settle(&played.hub).await;
    // The whole picture comes exact first.
    tokio::time::advance(Duration::from_secs(1)).await;
    settle(&played.hub).await;
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    let whole = Rect {
        x: 0,
        y: 0,
        width: 1024,
        height: 768,
    };
    (played.events)
        .send(Event::Frame(FromFrame::Exact {
            id: asks[0].0,
            source: 1,
            parts: vec![(whole, vec![0x89, b'P'])],
            left: Vec::new(),
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
    opener.take();
    encoded(&mut played);

    let pointer = |buttons| {
        ToAdapter::Pointer(salsa_ipc::PointerInput {
            x: 300,
            y: 200,
            buttons,
            wheel: None,
            relative: None,
        })
    };
    let pressed = |played: &mut PlayedHub| -> Vec<bool> {
        encoded(played)
            .iter()
            .filter_map(|m| match m {
                ToEncode::Pressed { on } => Some(*on),
                _ => None,
            })
            .collect()
    };
    // A window of 512 × 384 moved: one access unit, far under a moving screen's bytes.
    let window = Rect {
        x: 256,
        y: 128,
        width: 512,
        height: 384,
    };
    let moved = |played: &PlayedHub, frame: u64| {
        let events = played.events.clone();
        async move {
            events
                .send(Event::Encode(FromEncode::Frame {
                    rung: Rung::Native,
                    frame,
                    source: frame,
                    key: false,
                    layer: 0,
                    droppable: false,
                    refine: false,
                    data: vec![0, 0, 0, 1, 0x41, 0x88],
                    coded: Some(vec![window]),
                }))
                .await
                .unwrap();
        }
    };

    // The button goes down, and the window moves once every 400 ms: each pause is longer than
    // a large part waits (250 ms), and nothing is asked for.
    played.hub.input(pointer(1)).await;
    played.hub.input(pointer(1)).await;
    settle(&played.hub).await;
    assert_eq!(pressed(&mut played), [true], "told once");
    for frame in 2..5 {
        moved(&played, frame).await;
        settle(&played.hub).await;
        tokio::time::advance(Duration::from_millis(400)).await;
        settle(&played.hub).await;
        assert!(exact_asks(&mut played).is_empty(), "the button is down");
    }
    // The button comes up: what the window left is asked for at once (it has been left alone
    // for 400 ms).
    played.hub.input(pointer(0)).await;
    settle(&played.hub).await;
    assert_eq!(pressed(&mut played), [false]);
    tokio::time::advance(Duration::from_millis(1)).await;
    settle(&played.hub).await;
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert_eq!(asks[0].1, Some(vec![window]));
    (played.events)
        .send(Event::Frame(FromFrame::Exact {
            id: asks[0].0,
            source: 4,
            parts: vec![(window, vec![0x89, b'P'])],
            left: Vec::new(),
        }))
        .await
        .unwrap();
    settle(&played.hub).await;

    // A button held over a screen that changed once holds nothing back past a second.
    played.hub.input(pointer(1)).await;
    moved(&played, 5).await;
    settle(&played.hub).await;
    tokio::time::advance(Duration::from_millis(900)).await;
    settle(&played.hub).await;
    assert!(exact_asks(&mut played).is_empty(), "within the second");
    tokio::time::advance(Duration::from_millis(200)).await;
    settle(&played.hub).await;
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");

    // A controller whose connection goes with its button down (it still is) holds it no
    // more: the encoder is told, and nothing is held back for it.
    assert_eq!(pressed(&mut played), [true]);
    played
        .hub
        .send(Cmd::Detach {
            viewer_id: controller,
            generation: 1,
        })
        .await;
    settle(&played.hub).await;
    assert_eq!(pressed(&mut played), [false], "its connection went");
}

/// A moving screen is one that changes by 128 × 128 pixels or more, twice within a quarter of
/// a second: as an access unit codes it, or as `salsa frame` composes it (which it does for
/// every frame, whatever the link let the video send). Nothing is asked for meanwhile. A
/// spinner's few pixels, however often, are no moving screen: what is stale beside it is
/// asked for as soon as it has been left alone.
#[tokio::test(start_paused = true)]
async fn a_screen_moves_by_what_changes_of_it_not_by_how_often() {
    use salsa_ipc::picture::Rect;
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let link = Link {
        exact: true,
        ..link
    };
    let (mut played, _) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    rung_key(&played, Rung::Native, 1).await;
    settle(&played.hub).await;
    tokio::time::advance(Duration::from_secs(1)).await;
    settle(&played.hub).await;
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    (played.events)
        .send(Event::Frame(FromFrame::Exact {
            id: asks[0].0,
            source: 1,
            parts: vec![(rect(0, 0, 1024, 768), vec![0x89, b'P'])],
            left: Vec::new(),
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
    opener.take();
    let coded = |played: &PlayedHub, frame: u64, r: Rect| {
        let events = played.events.clone();
        async move {
            events
                .send(Event::Encode(FromEncode::Frame {
                    rung: Rung::Native,
                    frame,
                    source: frame,
                    key: false,
                    layer: 0,
                    droppable: false,
                    refine: false,
                    data: vec![0, 0, 0, 1, 0x41, 0x88],
                    coded: Some(vec![r]),
                }))
                .await
                .unwrap();
        }
    };
    let (window, spinner) = (rect(256, 128, 512, 384), rect(900, 700, 32, 32));

    // A window appears, and a spinner turns beside it ten times a second: the window's place
    // is asked for once it has been left alone (250 ms), spinner or no.
    coded(&played, 2, window).await;
    settle(&played.hub).await;
    for frame in 3..6 {
        tokio::time::advance(Duration::from_millis(100)).await;
        coded(&played, frame, spinner).await;
        settle(&played.hub).await;
    }
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert!(
        asks[0].1.as_ref().is_some_and(|r| r.contains(&window)),
        "{asks:?}"
    );
    (played.events)
        .send(Event::Frame(FromFrame::Exact {
            id: asks[0].0,
            source: 5,
            parts: vec![(window, vec![0x89, b'P'])],
            left: Vec::new(),
        }))
        .await
        .unwrap();
    settle(&played.hub).await;

    // The window's place changes once (stale again), and then `salsa frame` composes frames
    // that change a quarter of the screen every 100 ms, of which the link lets the video send
    // none: the screen moves, and nothing is asked for.
    coded(&played, 6, window).await;
    settle(&played.hub).await;
    let moved = vec![0xFF; 6];
    for frame in 7..14 {
        tokio::time::advance(Duration::from_millis(100)).await;
        (played.events)
            .send(Event::Frame(FromFrame::Done {
                frame,
                width: 1024,
                height: 768,
                changed: moved.clone(),
                refining: 0,
                blank: false,
            }))
            .await
            .unwrap();
        settle(&played.hub).await;
        assert!(
            exact_asks(&mut played).is_empty(),
            "frame {frame}: it moves"
        );
    }
    // It stops: asked for a quarter of a second on.
    tokio::time::advance(Duration::from_millis(300)).await;
    settle(&played.hub).await;
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
}

/// What changed last is asked for first, by itself, when more than it is stale: a window that
/// closed over a page still on its way is what the person looks at. The rest stays stale, and
/// is asked for next. And while the screen has changed within the last second the parts take
/// half the link: the next ask waits twice the sent bytes' time on it.
#[tokio::test(start_paused = true)]
async fn what_changed_last_comes_exact_first_and_leaves_the_video_half_the_link() {
    use salsa_ipc::picture::Rect;
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let link = Link {
        exact: true,
        ..link
    };
    let (mut played, _) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    rung_key(&played, Rung::Native, 1).await;
    settle(&played.hub).await;
    tokio::time::advance(Duration::from_secs(1)).await;
    settle(&played.hub).await;
    // The whole picture is asked for; the answer is its first row, and the rest is left.
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert_eq!(asks[0].1, None);
    let rows: Vec<Rect> = (1..12).map(|i| rect(0, i * 64, 1024, 64)).collect();
    let window = rect(256, 256, 512, 256);
    // Before the answer, a window closes over the page: one access unit of its place.
    (played.events)
        .send(Event::Encode(FromEncode::Frame {
            rung: Rung::Native,
            frame: 2,
            source: 2,
            key: false,
            layer: 0,
            droppable: false,
            refine: false,
            data: vec![0, 0, 0, 1, 0x41, 0x88],
            coded: Some(vec![window]),
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
    // The answer's part is 100,000 bytes: at the 24 Mbit/s the parts' rate starts at, 33 ms of
    // the link.
    (played.events)
        .send(Event::Frame(FromFrame::Exact {
            id: asks[0].0,
            source: 1,
            parts: vec![(rect(0, 0, 1024, 64), vec![0x89; 100_000])],
            left: rows.clone(),
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
    opener.take();
    // The screen changed a moment ago: the next ask waits twice the bytes' time, and no less.
    tokio::time::advance(Duration::from_millis(40)).await;
    settle(&played.hub).await;
    assert!(
        exact_asks(&mut played).is_empty(),
        "half the link is the video's"
    );
    // Then the page goes on, without the window's place, which is still changing.
    tokio::time::advance(Duration::from_millis(40)).await;
    settle(&played.hub).await;
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert!(
        asks[0].1.as_ref().is_some_and(|r| r.contains(&rows[0])),
        "{asks:?}"
    );
    // Its answer comes once the window's place has been left alone (250 ms): one more row.
    tokio::time::advance(Duration::from_millis(200)).await;
    (played.events)
        .send(Event::Frame(FromFrame::Exact {
            id: asks[0].0,
            source: 2,
            parts: vec![(rows[0], vec![0x89, b'P'])],
            left: rows[1..].to_vec(),
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
    opener.take();
    // What changed last is asked for next, by itself, before the rows that are left.
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert_eq!(asks[0].1, Some(vec![window]), "what changed last, first");
    (played.events)
        .send(Event::Frame(FromFrame::Exact {
            id: asks[0].0,
            source: 2,
            parts: vec![(window, vec![0x89, b'P'])],
            left: Vec::new(),
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
    assert_eq!(exact_of(&opener.take()), [(256, 256, 512, 256)]);
    // Then the rest of the page: the rows still left.
    tokio::time::advance(Duration::from_millis(50)).await;
    settle(&played.hub).await;
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    let rest = asks[0].1.clone().expect("rects");
    assert!(rows[1..].iter().all(|r| rest.contains(r)), "{rest:?}");
    assert!(!rest.contains(&window), "{rest:?}");
}

/// A screen that changed at a pace and then stopped is asked for sooner than a quarter of a
/// second on: twice the time between its last two changes and 30 ms, 100 ms at least. A video
/// that drew every 33 ms and went is asked for 100 ms after its last picture, by itself, before
/// the page that was still on its way; what the budget left of its place comes next, by
/// itself again; and only then the rest.
#[tokio::test(start_paused = true)]
async fn what_stopped_at_a_pace_is_asked_for_sooner_and_until_none_of_it_is_left() {
    use salsa_ipc::picture::Rect;
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let link = Link {
        exact: true,
        ..link
    };
    let (mut played, _) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    rung_key(&played, Rung::Native, 1).await;
    settle(&played.hub).await;
    tokio::time::advance(Duration::from_secs(1)).await;
    settle(&played.hub).await;
    // The whole picture is asked for; its answer will be the first row, the others left.
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    let rows: Vec<Rect> = (1..12).map(|i| rect(0, i * 64, 1024, 64)).collect();
    let page = asks[0].0;
    // A video plays over the page: a picture every 33 ms, composed and coded. The page's
    // answer comes while it plays.
    let video = rect(256, 256, 512, 256);
    for frame in 2..10u64 {
        tokio::time::advance(Duration::from_millis(33)).await;
        if frame == 4 {
            (played.events)
                .send(Event::Frame(FromFrame::Exact {
                    id: page,
                    source: 1,
                    parts: vec![(rect(0, 0, 1024, 64), vec![0x89, b'P'])],
                    left: rows.clone(),
                }))
                .await
                .unwrap();
        }
        (played.events)
            .send(Event::Frame(FromFrame::Done {
                frame,
                width: 1024,
                height: 768,
                changed: vec![0xFF; 6],
                refining: 0,
                blank: false,
            }))
            .await
            .unwrap();
        (played.events)
            .send(Event::Encode(FromEncode::Frame {
                rung: Rung::Native,
                frame,
                source: frame,
                key: false,
                layer: 0,
                droppable: false,
                refine: false,
                data: vec![0, 0, 0, 1, 0x41, 0x88],
                coded: Some(vec![video]),
            }))
            .await
            .unwrap();
        settle(&played.hub).await;
        assert!(
            exact_asks(&mut played).is_empty(),
            "frame {frame}: it plays"
        );
    }
    opener.take();
    // It stops. 80 ms on nothing is asked for; 120 ms on its place is, by itself.
    tokio::time::advance(Duration::from_millis(80)).await;
    settle(&played.hub).await;
    assert!(exact_asks(&mut played).is_empty(), "80 ms: not yet stopped");
    tokio::time::advance(Duration::from_millis(40)).await;
    settle(&played.hub).await;
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert_eq!(asks[0].1, Some(vec![video]), "what stopped, first");
    // The budget reaches half of it: the other half is asked for next, before the page's rows.
    let (top, bottom) = (rect(256, 256, 512, 128), rect(256, 384, 512, 128));
    (played.events)
        .send(Event::Frame(FromFrame::Exact {
            id: asks[0].0,
            source: 9,
            parts: vec![(top, vec![0x89, b'P'])],
            left: vec![bottom],
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
    tokio::time::advance(Duration::from_millis(5)).await;
    settle(&played.hub).await;
    assert_eq!(exact_of(&opener.take()), [(256, 256, 512, 128)]);
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert_eq!(asks[0].1, Some(vec![bottom]), "what was left of it, next");
    (played.events)
        .send(Event::Frame(FromFrame::Exact {
            id: asks[0].0,
            source: 9,
            parts: vec![(bottom, vec![0x89, b'P'])],
            left: Vec::new(),
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
    tokio::time::advance(Duration::from_millis(5)).await;
    settle(&played.hub).await;
    // Then the rest of the page.
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    let rest = asks[0].1.clone().expect("rects");
    assert!(rows.iter().all(|r| rest.contains(r)), "{rest:?}");
    assert!(!rest.contains(&bottom), "{rest:?}");
}

/// A `full` rdp session's opener that asked for passthrough is served V when its link isn't
/// near and its browser decodes the server's video; a lean session, a near link, a browser that
/// decodes none of it, a vnc session and any other egress are as they were.
#[test]
fn a_far_rdp_opener_is_served_v_in_passthrough_s_place() {
    assert!(far_link(true, Egress::Passthrough, false, false, true));
    assert!(
        !far_link(true, Egress::Passthrough, false, true, true),
        "a near link"
    );
    assert!(
        !far_link(true, Egress::Passthrough, true, false, true),
        "lean"
    );
    assert!(
        !far_link(true, Egress::Passthrough, false, false, false),
        "no codec"
    );
    assert!(
        !far_link(false, Egress::Passthrough, false, false, true),
        "vnc"
    );
    for egress in [Egress::V, Egress::Rects, Egress::Stills] {
        assert!(!far_link(true, egress, false, false, true), "{egress:?}");
    }
    assert!(LAN_HANDSHAKE >= 2 * super::link::LAN_TRIP);
}

/// A viewer whose client draws an `Exact` that is a zstd frame (`Hello.exact_zstd`) is asked
/// for its parts in that form and sent them saying so; one that draws PNGs alone is asked for
/// PNGs, as before.
#[tokio::test(start_paused = true)]
async fn a_viewer_that_draws_zstd_frames_is_sent_its_exact_parts_as_them() {
    use salsa_ipc::picture::Rect;
    for zstd in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let state = dev_state(dir.path()).await;
        let (mut opener, link) = Conn::new();
        let link = Link {
            exact: true,
            exact_zstd: zstd,
            ..link
        };
        let (mut played, _) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
        rung_key(&played, Rung::Native, 1).await;
        settle(&played.hub).await;
        opener.take();
        tokio::time::advance(Duration::from_secs(1)).await;
        settle(&played.hub).await;
        let mut asks = Vec::new();
        while let Ok(m) = played.frame.as_mut().unwrap().try_recv() {
            if let ToFrame::Exact { id, zstd, .. } = m {
                asks.push((id, zstd));
            }
        }
        assert_eq!(asks.len(), 1, "{asks:?}");
        assert_eq!(asks[0].1, zstd, "the form asked for");
        let part = Rect {
            x: 0,
            y: 0,
            width: 64,
            height: 32,
        };
        (played.events)
            .send(Event::Frame(FromFrame::Exact {
                id: asks[0].0,
                source: 1,
                parts: vec![(part, vec![0x28, 0xb5, 0x2f, 0xfd])],
                left: Vec::new(),
            }))
            .await
            .unwrap();
        settle(&played.hub).await;
        let mut forms = Vec::new();
        for e in opener.take() {
            let ConnEvent::Desktop(messages, _) = e else {
                continue;
            };
            for (channel, m) in messages {
                if let (true, Ok(VideoMessage::Exact(e))) =
                    (channel == VIDEO, VideoMessage::decode(&m))
                {
                    forms.push(((e.x, e.y, e.width, e.height), e.zstd));
                }
            }
        }
        assert_eq!(forms, [((0, 0, 64, 32), zstd)]);
    }
}

/// The `Exact` asks the hub sent `salsa frame` since the last call, whole.
fn exact_asks_whole(played: &mut PlayedHub) -> Vec<ToFrame> {
    let mut out = Vec::new();
    if let Some(rx) = played.frame.as_mut() {
        while let Ok(m) = rx.try_recv() {
            if matches!(m, ToFrame::Exact { .. }) {
                out.push(m);
            }
        }
    }
    out
}

/// An access unit of a wide change (256 × 256 pixels or more in all) is left alone a quarter
/// of a second whatever the sizes of its rects: a window uncovered is coded as rects of every
/// size, and its small ones are its end as its large one is, not a caret's blink. And what the
/// viewer was sent is named in the asks after it (`have`), so that no part holds it again.
#[tokio::test(start_paused = true)]
async fn a_wide_change_s_small_rects_wait_no_longer_than_its_large_ones() {
    use salsa_ipc::picture::Rect;
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    let au = |played: &PlayedHub, n: u64, coded: Vec<Rect>| {
        let events = played.events.clone();
        async move {
            events
                .send(Event::Encode(FromEncode::Frame {
                    rung: Rung::Native,
                    frame: n,
                    source: n,
                    key: false,
                    layer: 0,
                    droppable: false,
                    refine: false,
                    data: vec![0, 0, 0, 1, 0x41, 0x88],
                    coded: Some(coded),
                }))
                .await
                .unwrap();
        }
    };
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let link = Link {
        exact: true,
        ..link
    };
    let (mut played, _) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    rung_key(&played, Rung::Native, 1).await;
    settle(&played.hub).await;
    tokio::time::advance(Duration::from_secs(1)).await;
    settle(&played.hub).await;
    // The whole picture, answered whole: nothing is stale.
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    (played.events)
        .send(Event::Frame(FromFrame::Exact {
            id: asks[0].0,
            source: 1,
            parts: vec![(rect(0, 0, 1024, 768), vec![0x89, b'P'])],
            left: Vec::new(),
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
    opener.take();
    assert!(exact_asks(&mut played).is_empty());
    // A window is uncovered: its place, and the run of blocks its edge cut.
    let (place, edge) = (rect(256, 256, 512, 256), rect(256, 512, 64, 16));
    au(&played, 2, vec![place, edge]).await;
    settle(&played.hub).await;
    tokio::time::advance(Duration::from_millis(200)).await;
    settle(&played.hub).await;
    assert!(exact_asks(&mut played).is_empty(), "200 ms: left alone");
    tokio::time::advance(Duration::from_millis(100)).await;
    settle(&played.hub).await;
    let asks = exact_asks_whole(&mut played);
    let [
        ToFrame::Exact {
            id,
            rects,
            avoid,
            have,
            ..
        },
    ] = &asks[..]
    else {
        panic!("one ask: {asks:?}");
    };
    assert_eq!(rects.as_deref(), Some(&[place, edge][..]), "both at once");
    assert!(avoid.is_empty(), "{avoid:?}");
    // (The whole picture's part was sent, and the access unit coded over these two since.)
    assert!(have.iter().all(|h| *h != place && *h != edge), "{have:?}");
    // Its answer is the place alone; the edge is left, and asked for next, with what the
    // viewer has now named.
    (played.events)
        .send(Event::Frame(FromFrame::Exact {
            id: *id,
            source: 2,
            parts: vec![(place, vec![0x89, b'P'])],
            left: vec![edge],
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
    tokio::time::advance(Duration::from_millis(50)).await;
    settle(&played.hub).await;
    assert_eq!(exact_of(&opener.take()), [(256, 256, 512, 256)]);
    let asks = exact_asks_whole(&mut played);
    let [ToFrame::Exact { rects, have, .. }] = &asks[..] else {
        panic!("one ask: {asks:?}");
    };
    assert_eq!(rects.as_deref(), Some(&[edge][..]));
    assert!(have.contains(&place), "{have:?}");

    // A caret's blink by itself is still left alone 700 ms.
    let caret = rect(100, 100, 8, 16);
    (played.events)
        .send(Event::Frame(FromFrame::Exact {
            id: match &asks[0] {
                ToFrame::Exact { id, .. } => *id,
                _ => unreachable!(),
            },
            source: 2,
            parts: vec![(edge, vec![0x89, b'P'])],
            left: Vec::new(),
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
    opener.take();
    au(&played, 3, vec![caret]).await;
    settle(&played.hub).await;
    tokio::time::advance(Duration::from_millis(400)).await;
    settle(&played.hub).await;
    assert!(exact_asks(&mut played).is_empty(), "400 ms: a small change");
    tokio::time::advance(Duration::from_millis(400)).await;
    settle(&played.hub).await;
    assert_eq!(exact_asks(&mut played).len(), 1);
}

/// What little is stale besides what changed last is asked for with it: the ring of blocks a
/// video's access units coded around its window is no page still on its way.
#[tokio::test(start_paused = true)]
async fn what_little_is_stale_besides_what_changed_last_goes_along() {
    use salsa_ipc::picture::Rect;
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let link = Link {
        exact: true,
        ..link
    };
    let (mut played, _) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    rung_key(&played, Rung::Native, 1).await;
    settle(&played.hub).await;
    tokio::time::advance(Duration::from_secs(1)).await;
    settle(&played.hub).await;
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    (played.events)
        .send(Event::Frame(FromFrame::Exact {
            id: asks[0].0,
            source: 1,
            parts: vec![(rect(0, 0, 1024, 768), vec![0x89, b'P'])],
            left: Vec::new(),
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
    opener.take();
    // A video plays: a picture every 33 ms, each coded as its window and one of nine strips
    // beside it in turn (the blocks its edges cut). Nine rects in all are stale at its end,
    // and the eight coded last are what changed last.
    let window = rect(256, 256, 512, 256);
    let strip = |i: u16| rect(192, 256 + 16 * i, 64, 16);
    for frame in 2..20u64 {
        tokio::time::advance(Duration::from_millis(33)).await;
        (played.events)
            .send(Event::Frame(FromFrame::Done {
                frame,
                width: 1024,
                height: 768,
                changed: vec![0xFF; 6],
                refining: 0,
                blank: false,
            }))
            .await
            .unwrap();
        (played.events)
            .send(Event::Encode(FromEncode::Frame {
                rung: Rung::Native,
                frame,
                source: frame,
                key: false,
                layer: 0,
                droppable: false,
                refine: false,
                data: vec![0, 0, 0, 1, 0x41, 0x88],
                coded: Some(vec![window, strip(frame as u16 % 9)]),
            }))
            .await
            .unwrap();
        settle(&played.hub).await;
    }
    assert!(exact_asks(&mut played).is_empty(), "it plays");
    // It stops: 120 ms on, everything stale is asked for at once (ten rects, two of them no
    // longer among the eight coded last).
    tokio::time::advance(Duration::from_millis(120)).await;
    settle(&played.hub).await;
    let asks = exact_asks(&mut played);
    assert_eq!(asks.len(), 1, "{asks:?}");
    let rects = asks[0].1.clone().expect("rects");
    assert_eq!(rects.len(), 10, "{rects:?}");
    assert!(rects.contains(&window) && (0..9).all(|i| rects.contains(&strip(i))));
}

/// An ask is sure the screen has stopped (a part of far more than the budget may go) once its
/// last wide change, as `salsa frame` composed it, is half a second old where no pace says it
/// stopped: a quarter of a second with no picture is as often a queueing link's as a video's
/// end. An answer that sent nothing and left a part for that is asked for again a tenth of a
/// second on. With no such change at all, an ask is sure.
#[tokio::test(start_paused = true)]
async fn an_ask_is_sure_once_the_screen_is_known_to_have_stopped() {
    use salsa_ipc::picture::Rect;
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let link = Link {
        exact: true,
        exact_zstd: true,
        ..link
    };
    let (mut played, _) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    rung_key(&played, Rung::Native, 1).await;
    settle(&played.hub).await;
    tokio::time::advance(Duration::from_secs(1)).await;
    settle(&played.hub).await;
    // The whole picture of a screen that never moved: sure.
    let sure_of = |asks: &[ToFrame]| -> Vec<(u64, bool)> {
        (asks.iter())
            .map(|m| match m {
                ToFrame::Exact { id, sure, .. } => (*id, *sure),
                _ => unreachable!(),
            })
            .collect()
    };
    let asks = sure_of(&exact_asks_whole(&mut played));
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert!(asks[0].1, "nothing moved");
    (played.events)
        .send(Event::Frame(FromFrame::Exact {
            id: asks[0].0,
            source: 1,
            parts: vec![(rect(0, 0, 1024, 768), vec![0x28, 0xb5, 0x2f, 0xfd])],
            left: Vec::new(),
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
    opener.take();
    // A window is uncovered: one picture composed, at no pace, and its access unit.
    let window = rect(256, 256, 512, 256);
    (played.events)
        .send(Event::Frame(FromFrame::Done {
            frame: 2,
            width: 1024,
            height: 768,
            changed: vec![0xFF; 6],
            refining: 0,
            blank: false,
        }))
        .await
        .unwrap();
    (played.events)
        .send(Event::Encode(FromEncode::Frame {
            rung: Rung::Native,
            frame: 2,
            source: 2,
            key: false,
            layer: 0,
            droppable: false,
            refine: false,
            data: vec![0, 0, 0, 1, 0x41, 0x88],
            coded: Some(vec![window]),
        }))
        .await
        .unwrap();
    settle(&played.hub).await;
    // 300 ms on it is asked for, and the ask isn't sure; its part was too large, and is left.
    let unanswered = |played: &PlayedHub, id: u64| {
        let events = played.events.clone();
        async move {
            events
                .send(Event::Frame(FromFrame::Exact {
                    id,
                    source: 2,
                    parts: Vec::new(),
                    left: vec![window],
                }))
                .await
                .unwrap();
        }
    };
    tokio::time::advance(Duration::from_millis(300)).await;
    settle(&played.hub).await;
    let asks = sure_of(&exact_asks_whole(&mut played));
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert!(!asks[0].1, "300 ms after a change at no pace");
    unanswered(&played, asks[0].0).await;
    settle(&played.hub).await;
    // Not at once again: a tenth of a second on, and still not sure.
    tokio::time::advance(Duration::from_millis(50)).await;
    settle(&played.hub).await;
    assert!(exact_asks_whole(&mut played).is_empty(), "50 ms on");
    tokio::time::advance(Duration::from_millis(60)).await;
    settle(&played.hub).await;
    let asks = sure_of(&exact_asks_whole(&mut played));
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert!(!asks[0].1, "410 ms after it");
    unanswered(&played, asks[0].0).await;
    settle(&played.hub).await;
    // Half a second after the change: sure.
    tokio::time::advance(Duration::from_millis(110)).await;
    settle(&played.hub).await;
    let asks = sure_of(&exact_asks_whole(&mut played));
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert!(asks[0].1, "520 ms after it");
    assert!(
        exact_of(&opener.take()).is_empty(),
        "nothing was sent meanwhile"
    );
}
