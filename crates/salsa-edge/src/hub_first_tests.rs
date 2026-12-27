//! A vnc desktop's first picture as its target sent it ([`super::first`]): which opener is sent
//! the first frame's tiles as a `Screen`, when, and what frame is one's. The hubs are real;
//! their adapter and display processes are played ([`super::testing`]).

use salsa_ipc::encode::Rung;
use salsa_proto::control::Egress;
use salsa_proto::display::{CODEC_JPEG, CODEC_ZSTD_RAW, Codec, DisplayMessage as D, EpochReason};
use salsa_proto::video::{ScreenTile, VideoMessage};

use super::passthrough_tests::{dev_state, display};
use super::testing::{Conn, PlayedHub, settle, vnc_desktop};
use super::video_tests::{Au, rung_au, rung_config};
use super::*;

/// The session's first `Epoch` and its 64 × 64 surface: what a vnc adapter sends as it connects.
fn epoch() -> Vec<D> {
    vec![
        D::Epoch {
            epoch: 1,
            reason: EpochReason::Start,
        },
        D::CreateSurface {
            surface: 1,
            width: 64,
            height: 64,
        },
    ]
}

/// A zstd-raw tile of the surface: its payload is its place's, so a test tells whose bytes went.
fn tile(x: u16, y: u16, width: u16, height: u16) -> D {
    D::Codec(Codec {
        surface: 1,
        codec: CODEC_ZSTD_RAW,
        x,
        y,
        width,
        height,
        payload: vec![x as u8 + 1, y as u8 + 1, 7],
    })
}

/// Frame `n` of `inside`.
fn frame_of(n: u64, inside: Vec<D>) -> Vec<D> {
    let mut out = vec![D::FrameBegin { frame: n }];
    out.extend(inside);
    out.push(D::FrameEnd { frame: n });
    out
}

/// The whole surface in two tiles.
fn whole() -> Vec<D> {
    vec![tile(0, 0, 32, 64), tile(32, 0, 32, 64)]
}

/// The video messages a connection was sent, by name, and its `Screen`s.
fn video_of(conn: &mut Conn) -> (Vec<&'static str>, Vec<salsa_proto::video::Screen>) {
    let (mut names, mut screens) = (Vec::new(), Vec::new());
    for e in conn.take() {
        let ConnEvent::Desktop(messages, _) = e else {
            continue;
        };
        for (channel, m) in messages {
            if channel != VIDEO {
                continue;
            }
            let m = VideoMessage::decode(&m).expect("the hub's own message");
            names.push(m.name());
            if let VideoMessage::Screen(s) = m {
                screens.push(s);
            }
        }
    }
    (names, screens)
}

/// A person's vnc desktop over V whose opener's page takes a `Screen` on a LAN (`screen`), or
/// doesn't.
async fn opened(state: &crate::AppState, screen: bool) -> (PlayedHub, Conn) {
    let (conn, link) = Conn::new();
    let link = Link { screen, ..link };
    let (played, _) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    (played, conn)
}

/// The first frame's tiles go to the opener as one `Screen`, once the frame is whole, after the
/// stream's `VideoConfig` and ahead of its key frame, which then goes alone: tile for tile what
/// the adapter sent. Nothing of a later frame goes so.
#[tokio::test(start_paused = true)]
async fn the_first_frame_goes_to_the_opener_as_it_is_ahead_of_the_key_frame() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (played, mut conn) = opened(&state, true).await;
    display(&played, &epoch()).await;
    rung_config(&played, Rung::Native).await;
    settle(&played.hub).await;
    assert_eq!(video_of(&mut conn).0, ["VideoConfig"], "the config, ahead");
    // Half the frame is no picture yet.
    let mut first = frame_of(1, whole());
    let end = first.split_off(2);
    display(&played, &first).await;
    assert_eq!(
        video_of(&mut conn).0,
        Vec::<&str>::new(),
        "not before its end"
    );
    display(&played, &end).await;
    let (names, screens) = video_of(&mut conn);
    assert_eq!(names, ["Screen"]);
    assert_eq!((screens[0].width, screens[0].height), (64, 64));
    let at = |x, bytes| ScreenTile {
        x,
        y: 0,
        width: 32,
        height: 64,
        bytes,
    };
    assert_eq!(screens[0].tiles, [at(0, 3), at(32, 3)]);
    assert_eq!(screens[0].data, [1, 1, 7, 33, 1, 7]);
    // The key frame follows alone, and the next frames are the stream's.
    rung_au(&played, Rung::Native, 1, Au::Key).await;
    assert_eq!(video_of(&mut conn).0, ["VideoFrame"]);
    display(&played, &frame_of(2, whole())).await;
    rung_au(&played, Rung::Native, 2, Au::Ref).await;
    assert_eq!(video_of(&mut conn).0, ["VideoFrame"]);
}

/// A frame that is whole before the encoder said its stream waits for the `VideoConfig`, and
/// goes right after it. One the key frame came before never goes.
#[tokio::test(start_paused = true)]
async fn the_first_picture_waits_for_the_streams_config_and_not_past_its_key_frame() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (played, mut conn) = opened(&state, true).await;
    display(&played, &epoch()).await;
    display(&played, &frame_of(1, whole())).await;
    assert_eq!(
        video_of(&mut conn).0,
        Vec::<&str>::new(),
        "no canvas for it yet"
    );
    rung_config(&played, Rung::Native).await;
    settle(&played.hub).await;
    assert_eq!(video_of(&mut conn).0, ["VideoConfig", "Screen"]);
    rung_au(&played, Rung::Native, 1, Au::Key).await;
    assert_eq!(video_of(&mut conn).0, ["VideoFrame"]);

    // The key frame first (its config with it): the first picture is the stream's.
    let (played, mut conn) = opened(&state, true).await;
    display(&played, &epoch()).await;
    rung_config(&played, Rung::Native).await;
    rung_au(&played, Rung::Native, 1, Au::Key).await;
    assert_eq!(video_of(&mut conn).0, ["VideoConfig", "VideoFrame"]);
    display(&played, &frame_of(1, whole())).await;
    assert_eq!(video_of(&mut conn).0, Vec::<&str>::new());
}

/// Only a page that takes one on a LAN is sent a `Screen`, and only of a frame that is the whole
/// surface in zstd-raw tiles: a frame that covers less, holds a copy or a JPEG, or follows a
/// second `Epoch` leaves the key frame the first picture, as before.
#[tokio::test(start_paused = true)]
async fn no_screen_for_a_page_that_takes_none_nor_of_a_frame_that_is_not_the_surface_in_tiles() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let copy = D::SurfaceToSurface {
        source: 1,
        rect: [0, 0, 8, 8],
        destination: 1,
        points: vec![8, 8],
    };
    let jpeg = D::Codec(Codec {
        surface: 1,
        codec: CODEC_JPEG,
        x: 32,
        y: 0,
        width: 32,
        height: 64,
        payload: vec![0xff, 0xd8],
    });
    let again = D::Epoch {
        epoch: 2,
        reason: EpochReason::Resize,
    };
    let cases: Vec<(&str, bool, Vec<D>, Vec<D>)> = vec![
        (
            "a page that takes none",
            false,
            epoch(),
            frame_of(1, whole()),
        ),
        (
            "half the surface",
            true,
            epoch(),
            frame_of(1, vec![tile(0, 0, 32, 64)]),
        ),
        (
            "a copy",
            true,
            epoch(),
            frame_of(1, [whole(), vec![copy]].concat()),
        ),
        (
            "a JPEG",
            true,
            epoch(),
            frame_of(1, vec![tile(0, 0, 32, 64), jpeg]),
        ),
        (
            "a second Epoch",
            true,
            [epoch(), vec![again], epoch()[1..].to_vec()].concat(),
            frame_of(1, whole()),
        ),
    ];
    for (what, screen, start, first) in cases {
        let (played, mut conn) = opened(&state, screen).await;
        display(&played, &start).await;
        rung_config(&played, Rung::Native).await;
        display(&played, &first).await;
        assert_eq!(video_of(&mut conn).0, ["VideoConfig"], "{what}");
        rung_au(&played, Rung::Native, 1, Au::Key).await;
        assert_eq!(video_of(&mut conn).0, ["VideoFrame"], "{what}");
    }
}
