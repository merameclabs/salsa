//! `salsa frame` decodes the Video profile's H.264 with OpenH264, one decoder a
//! surface, drawing a main view's region rects with FreeRDP's conversion. The H.264 is built at test
//! time by OpenH264's encoder from YUV planes the tests fill, and wrapped by `salsa-h264`.

use openh264::OpenH264API;
use openh264::decoder::{Decoder, DecoderConfig};
use openh264::encoder::{Encoder, EncoderConfig, IntraFramePeriod};
use openh264::formats::{YUVBuffer, YUVSource};
use salsa_frame::h264::yuv_to_rgb;
use salsa_frame::model::{Model, RuleError};
use salsa_h264::avc::{Avc420, Rect16, ViewKind};
use salsa_h264::nal;
use salsa_proto::display::{
    CODEC_AVC420, CODEC_AVC444, CODEC_AVC444V2, Codec, DisplayMessage, EpochReason,
};

const W: usize = 64;
const H: usize = 48;

/// An encoder for `W` × `H` pictures: the first an IDR with its SPS and PPS, the rest P-slices.
fn encoder() -> Encoder {
    let config = EncoderConfig::new()
        .skip_frames(false)
        .intra_frame_period(IntraFramePeriod::from_num_frames(0))
        .scene_change_detect(false);
    Encoder::with_api_config(OpenH264API::from_source(), config).unwrap()
}

/// A flat picture of (y, u, v).
fn flat(y: u8, u: u8, v: u8) -> YUVBuffer {
    let mut yuv = vec![y; W * H];
    yuv.extend(vec![u; W * H / 4]);
    yuv.extend(vec![v; W * H / 4]);
    YUVBuffer::from_vec(yuv, W, H)
}

fn encode(e: &mut Encoder, picture: &YUVBuffer) -> Vec<u8> {
    e.encode(picture).unwrap().to_vec()
}

fn view(kind: ViewKind, rects: &[(u16, u16, u16, u16)], au: &[u8]) -> Vec<u8> {
    let quant = vec![22; rects.len() * 2];
    Avc420 {
        kind,
        rects: rects
            .iter()
            .map(|&(left, top, right, bottom)| Rect16 {
                left,
                top,
                right,
                bottom,
            })
            .collect(),
        quant: &quant,
        access_unit: au,
    }
    .build(au)
}

fn avc420(rects: &[(u16, u16, u16, u16)], au: &[u8]) -> Vec<u8> {
    view(ViewKind::Main, rects, au)
}

/// An AVC444 payload at LC 0.
/// Region rects, each (left, top, right, bottom).
type Rects<'a> = &'a [(u16, u16, u16, u16)];

fn avc444(main: (Rects, &[u8]), aux: (Rects, &[u8])) -> Vec<u8> {
    let (m, a) = (
        view(ViewKind::Main, main.0, main.1),
        view(ViewKind::Aux, aux.0, aux.1),
    );
    let mut out = ((m.len() as u32).to_le_bytes()).to_vec();
    out.extend(m);
    out.extend(a);
    out
}

fn codec(id: u16, codec: u64, payload: Vec<u8>) -> DisplayMessage {
    DisplayMessage::Codec(Codec {
        surface: id,
        codec,
        x: 0,
        y: 0,
        width: W as u16,
        height: H as u16,
        payload,
    })
}

/// A model with a `W` × `H` layout and surface 1 placed at its origin.
fn opened(m: &mut Model, epoch: u64) {
    for msg in [
        DisplayMessage::Epoch {
            epoch,
            reason: if epoch == 1 {
                EpochReason::Start
            } else {
                EpochReason::Reset
            },
        },
        DisplayMessage::Layout {
            width: W as u16,
            height: H as u16,
        },
        DisplayMessage::CreateSurface {
            surface: 1,
            width: W as u16,
            height: H as u16,
        },
        DisplayMessage::MapSurfaceToOutput {
            surface: 1,
            x: 0,
            y: 0,
        },
    ] {
        m.apply(&msg).unwrap();
    }
}

/// Applies one frame of `messages`.
fn frame(m: &mut Model, n: u64, messages: Vec<DisplayMessage>) -> Result<(), RuleError> {
    m.apply(&DisplayMessage::FrameBegin { frame: n })?;
    for msg in messages {
        m.apply(&msg)?;
    }
    m.apply(&DisplayMessage::FrameEnd { frame: n })?;
    Ok(())
}

fn pixel(m: &Model, x: usize, y: usize) -> [u8; 3] {
    let p = m.picture().unwrap();
    let at = (y * usize::from(p.width) + x) * 4;
    [p.pixels[at], p.pixels[at + 1], p.pixels[at + 2]]
}

fn near(got: [u8; 3], want: [u8; 3], by: u8) -> bool {
    got.iter().zip(want).all(|(&g, w)| g.abs_diff(w) <= by)
}

/// `salsa rdp probe` in a build without the decoder: the views are checked and counted, and
/// nothing of them is drawn; a stream that doesn't start with an IDR still breaks rule 8.
#[test]
fn a_model_that_counts_h264_draws_none_of_it() {
    let mut e = encoder();
    let grey = encode(&mut e, &flat(223, 128, 128));
    let dark = encode(&mut e, &flat(40, 128, 128));
    let mut m = Model::default();
    m.count_h264 = true;
    opened(&mut m, 1);
    // A P-slice first: rule 8.
    assert!(
        frame(
            &mut m,
            1,
            vec![codec(1, CODEC_AVC420, avc420(&[(0, 0, 32, 48)], &dark))]
        )
        .is_err()
    );
    let mut m = Model::default();
    m.count_h264 = true;
    opened(&mut m, 1);
    for (n, view) in [&grey, &dark].into_iter().enumerate() {
        frame(
            &mut m,
            n as u64 + 1,
            vec![codec(1, CODEC_AVC420, avc420(&[(0, 0, 32, 48)], view))],
        )
        .unwrap();
    }
    assert_eq!((m.h264_decoders(), m.h264_views), (0, 2));
    assert_eq!(pixel(&m, 5, 5), [0, 0, 0], "nothing is drawn");
}

/// AVC420 and AVC444 payloads decode; only the main view's region rects change the picture; a
/// P-slice first, or a view that doesn't decode, breaks the rules; an `Epoch` drops the decoders.
#[test]
fn frame_decodes_h264_main_views_only() {
    let mut e = encoder();
    let grey = encode(&mut e, &flat(223, 128, 128));
    let dark = encode(&mut e, &flat(40, 128, 128));
    let grey_again = encode(&mut e, &flat(223, 128, 128));

    // AVC420: the IDR draws its left half only, the region rect; the right stays black.
    let mut m = Model::default();
    opened(&mut m, 1);
    frame(
        &mut m,
        1,
        vec![codec(1, CODEC_AVC420, avc420(&[(0, 0, 32, 48)], &grey))],
    )
    .unwrap();
    assert!(near(pixel(&m, 5, 5), [223; 3], 3), "{:?}", pixel(&m, 5, 5));
    assert!(near(pixel(&m, 31, 47), [223; 3], 3));
    assert_eq!(pixel(&m, 32, 0), [0, 0, 0]);
    assert_eq!(pixel(&m, 63, 47), [0, 0, 0]);
    assert_eq!((m.h264_decoders(), m.h264_views), (1, 1));
    // A P-slice: drawn where its rects say.
    frame(
        &mut m,
        2,
        vec![codec(1, CODEC_AVC420, avc420(&[(32, 0, 64, 24)], &dark))],
    )
    .unwrap();
    assert!(
        near(pixel(&m, 40, 10), [40; 3], 3),
        "{:?}",
        pixel(&m, 40, 10)
    );
    assert!(near(pixel(&m, 5, 5), [223; 3], 3));
    assert_eq!(pixel(&m, 40, 30), [0, 0, 0]);
    assert_eq!(m.h264_views, 2);
    assert_eq!(m.decode_json()["h264"]["n"], 2);

    // AVC444v2 and AVC444 at LC 0: both views go to the one decoder in order; only the main
    // view's rects are drawn, the auxiliary view's (the whole surface, dark) never.
    for codec_id in [CODEC_AVC444V2, CODEC_AVC444] {
        let mut e = encoder();
        let (grey, dark, grey_again) = (
            encode(&mut e, &flat(223, 128, 128)),
            encode(&mut e, &flat(40, 128, 128)),
            encode(&mut e, &flat(223, 128, 128)),
        );
        let whole = [(0, 0, W as u16, H as u16)];
        let mut m = Model::default();
        opened(&mut m, 1);
        frame(
            &mut m,
            1,
            vec![codec(
                1,
                codec_id,
                avc444((&[(0, 0, 32, 48)], &grey), (&whole, &dark)),
            )],
        )
        .unwrap();
        assert!(near(pixel(&m, 5, 5), [223; 3], 3));
        assert_eq!(
            pixel(&m, 40, 5),
            [0, 0, 0],
            "the auxiliary view isn't drawn"
        );
        assert_eq!((m.h264_decoders(), m.h264_views), (1, 2));
        // The next main view references the auxiliary one's picture: decoded in order.
        frame(
            &mut m,
            2,
            vec![codec(1, codec_id, avc420_as_lc1(&whole, &grey_again))],
        )
        .unwrap();
        assert!(
            near(pixel(&m, 40, 5), [223; 3], 3),
            "{:?}",
            pixel(&m, 40, 5)
        );
        assert_eq!(m.h264_views, 3);
    }

    // A P-slice first: rule 8.
    let mut m = Model::default();
    opened(&mut m, 1);
    let err = frame(
        &mut m,
        1,
        vec![codec(1, CODEC_AVC420, avc420(&[(0, 0, 8, 8)], &dark))],
    )
    .unwrap_err();
    assert_eq!(err.rule, 8, "{err}");
    assert_eq!(m.h264_decoders(), 0);

    // A view that doesn't decode: an IDR with its SPS and PPS, its slice cut short.
    let cut: Vec<u8> = nal::split(&grey)
        .unwrap()
        .iter()
        .flat_map(|n| {
            let bytes = if n.kind() == nal::kind::IDR {
                &n.bytes[..3]
            } else {
                n.bytes
            };
            [&[0u8, 0, 0, 1][..], bytes].concat()
        })
        .collect();
    let mut m = Model::default();
    opened(&mut m, 1);
    let err = frame(
        &mut m,
        1,
        vec![codec(1, CODEC_AVC420, avc420(&[(0, 0, 8, 8)], &cut))],
    )
    .unwrap_err();
    assert_eq!(err.rule, 6, "{err}");
    // A payload that breaks rule 6's structure: a rect outside the surface.
    let mut m = Model::default();
    opened(&mut m, 1);
    let err = frame(
        &mut m,
        1,
        vec![codec(1, CODEC_AVC420, avc420(&[(0, 0, 65, 8)], &grey))],
    )
    .unwrap_err();
    assert_eq!(err.rule, 6, "{err}");

    // An Epoch drops the decoders: the next view must be an IDR again.
    let mut m = Model::default();
    opened(&mut m, 1);
    frame(
        &mut m,
        1,
        vec![codec(1, CODEC_AVC420, avc420(&[(0, 0, 8, 8)], &grey))],
    )
    .unwrap();
    frame(
        &mut m,
        2,
        vec![codec(1, CODEC_AVC420, avc420(&[(0, 0, 8, 8)], &dark))],
    )
    .unwrap();
    opened(&mut m, 2);
    assert_eq!(m.h264_decoders(), 0);
    let err = frame(
        &mut m,
        3,
        vec![codec(1, CODEC_AVC420, avc420(&[(0, 0, 8, 8)], &grey_again))],
    )
    .unwrap_err();
    assert_eq!(err.rule, 8);
    // So does a DeleteSurface.
    let mut m = Model::default();
    opened(&mut m, 1);
    frame(
        &mut m,
        1,
        vec![codec(1, CODEC_AVC420, avc420(&[(0, 0, 8, 8)], &grey))],
    )
    .unwrap();
    m.apply(&DisplayMessage::DeleteSurface { surface: 1 })
        .unwrap();
    assert_eq!(m.h264_decoders(), 0);
}

/// An AVC444 payload at LC 1: the main view alone.
fn avc420_as_lc1(rects: &[(u16, u16, u16, u16)], au: &[u8]) -> Vec<u8> {
    let mut out = (1u32 << 30).to_le_bytes().to_vec();
    out.extend(view(ViewKind::Main, rects, au));
    out
}

/// F4's integer BT.709 full-range matrix: grey 223 stays 223, and the red patch's YUV (FreeRDP's
/// encoder's for #ff0000) gives (252, 0, 0). One chroma sample serves its 2 × 2 pixels: salsa
/// frame's picture is FreeRDP's conversion of the decoder's own planes, bit for bit.
#[test]
fn frame_converts_bt709_full_range_as_freerdp() {
    assert_eq!(yuv_to_rgb(223, 128, 128), [223, 223, 223]);
    assert_eq!(yuv_to_rgb(53, 99, 255), [252, 0, 0]);
    assert_eq!(yuv_to_rgb(0, 128, 128), [0, 0, 0]);
    assert_eq!(yuv_to_rgb(255, 128, 128), [255, 255, 255]);
    // Clipped at both ends.
    assert_eq!(yuv_to_rgb(255, 255, 255), [255, 171, 255]);
    assert_eq!(yuv_to_rgb(0, 0, 0), [0, 84, 0]);
    // BT.601 would give (231, 0, 2) for the red patch's limited-range reading; this is BT.709's.
    assert_ne!(yuv_to_rgb(53, 99, 255), [231, 0, 2]);

    // A picture whose chroma changes every 2 × 2 block, and luma every pixel.
    let mut planes = Vec::with_capacity(W * H * 3 / 2);
    planes.extend((0..W * H).map(|i| (16 + (i * 7) % 220) as u8));
    planes.extend((0..W * H / 4).map(|i| (40 + (i * 13) % 180) as u8));
    planes.extend((0..W * H / 4).map(|i| (200 - (i * 11) % 160) as u8));
    let au = encode(&mut encoder(), &YUVBuffer::from_vec(planes, W, H));
    // The decoder's own planes, decoded apart.
    let mut decoder =
        Decoder::with_api_config(OpenH264API::from_source(), DecoderConfig::new()).unwrap();
    let decoded = decoder.decode(&au).unwrap().unwrap();
    let (ys, us, vs) = decoded.strides();
    let (y, u, v) = (decoded.y(), decoded.u(), decoded.v());
    let mut m = Model::default();
    opened(&mut m, 1);
    frame(
        &mut m,
        1,
        vec![codec(1, CODEC_AVC420, avc420(&[(0, 0, 64, 48)], &au))],
    )
    .unwrap();
    for row in 0..H {
        for col in 0..W {
            let want = yuv_to_rgb(
                y[row * ys + col],
                u[(row / 2) * us + col / 2],
                v[(row / 2) * vs + col / 2],
            );
            assert_eq!(pixel(&m, col, row), want, "({col}, {row})");
        }
    }
    // A region rect at odd coordinates takes its chroma from the same 2 × 2 blocks.
    let mut m = Model::default();
    opened(&mut m, 1);
    frame(
        &mut m,
        1,
        vec![codec(1, CODEC_AVC420, avc420(&[(3, 5, 10, 9)], &au))],
    )
    .unwrap();
    let want = yuv_to_rgb(y[5 * ys + 3], u[2 * us + 1], v[2 * vs + 1]);
    assert_eq!(pixel(&m, 3, 5), want);
    assert_eq!(pixel(&m, 2, 5), [0, 0, 0]);
    assert_eq!(pixel(&m, 10, 5), [0, 0, 0]);
}
