//! RemoteFX and NSCodec: a legacy host's surface bits, and GFX's CAVIDEO, as SWP's `remotefx` (11)
//! and `nscodec` (12). `salsa frame` draws a RemoteFX message's tiles where its region and the rect
//! cover them, and an NSCodec bitmap's top-left rect, its rows bottom to top; what doesn't decode
//! breaks rule 6 before any pixel changes.

use ironrdp_graphics::rlgr;
use ironrdp_pdu::codecs::rfx::{
    Block, CodecChannel, EntropyAlgorithm, FrameBeginPdu, FrameEndPdu, Quant, RegionPdu,
    RfxRectangle, Tile, TileSetPdu,
};
use salsa_frame::model::{Model, RuleError};
use salsa_proto::display::{
    CODEC_NSCODEC, CODEC_REMOTEFX, Codec, DisplayMessage, EpochReason, NscodecHeader,
};

/// A 192 × 64 output with surface 1 on it, its first frame ended, and frame 2 open.
fn drawing() -> Model {
    let mut m = Model::default();
    for msg in [
        DisplayMessage::Epoch {
            epoch: 1,
            reason: EpochReason::Start,
        },
        DisplayMessage::Layout {
            width: 192,
            height: 64,
        },
        DisplayMessage::CreateSurface {
            surface: 1,
            width: 192,
            height: 64,
        },
        DisplayMessage::MapSurfaceToOutput {
            surface: 1,
            x: 0,
            y: 0,
        },
        DisplayMessage::FrameBegin { frame: 1 },
        DisplayMessage::FrameEnd { frame: 1 },
        DisplayMessage::FrameBegin { frame: 2 },
    ] {
        m.apply(&msg).expect("the start keeps the rules");
    }
    m
}

fn codec(codec: u64, rect: [u16; 4], payload: Vec<u8>) -> DisplayMessage {
    let [x, y, width, height] = rect;
    DisplayMessage::Codec(Codec {
        surface: 1,
        codec,
        x,
        y,
        width,
        height,
        payload,
    })
}

/// The picture's RGB at (x, y).
fn at(m: &Model, x: usize, y: usize) -> [u8; 3] {
    let p = m.picture().expect("a picture");
    let i = (y * usize::from(p.width) + x) * 4;
    assert_eq!(p.pixels[i + 3], 255, "opaque at ({x}, {y})");
    [p.pixels[i], p.pixels[i + 1], p.pixels[i + 2]]
}

/// A RemoteFX message of one frame: a region of `rects` (x, y, width, height) and the tiles at
/// `tiles` (tile indices, and the index of their quantization, of which the tileset has one), each
/// of luma coefficients `ll3` in its LL3 band (differentially coded: [`mean`] is a flat tile) and 0
/// elsewhere.
fn remotefx(rects: &[(u16, u16, u16, u16)], tiles: &[(u16, u16, u8)], ll3: [i16; 64]) -> Vec<u8> {
    let quant = Quant {
        ll3: 6,
        lh3: 6,
        hl3: 6,
        hh3: 6,
        lh2: 7,
        hl2: 7,
        hh2: 8,
        lh1: 8,
        hl1: 8,
        hh1: 9,
    };
    let encode = |coefficients: &[i16]| {
        let mut out = vec![0u8; 8192];
        let n = rlgr::encode(EntropyAlgorithm::Rlgr3, coefficients, &mut out).expect("encodes");
        out.truncate(n);
        out
    };
    // LL3 is the last 64 coefficients (8 × 8).
    let mut luma = vec![0i16; 4096];
    luma[4032..].copy_from_slice(&ll3);
    let (y_data, c_data) = (encode(&luma), encode(&[0; 4096]));
    let blocks = [
        Block::CodecChannel(CodecChannel::FrameBegin(FrameBeginPdu {
            index: 0,
            number_of_regions: 1,
        })),
        Block::CodecChannel(CodecChannel::Region(RegionPdu {
            rectangles: rects
                .iter()
                .map(|&(x, y, width, height)| RfxRectangle {
                    x,
                    y,
                    width,
                    height,
                })
                .collect(),
        })),
        Block::CodecChannel(CodecChannel::TileSet(TileSetPdu {
            entropy_algorithm: EntropyAlgorithm::Rlgr3,
            quants: vec![quant],
            tiles: tiles
                .iter()
                .map(|&(x, y, q)| Tile {
                    y_quant_index: q,
                    cb_quant_index: q,
                    cr_quant_index: q,
                    x,
                    y,
                    y_data: &y_data,
                    cb_data: &c_data,
                    cr_data: &c_data,
                })
                .collect(),
        })),
        Block::CodecChannel(CodecChannel::FrameEnd(FrameEndPdu)),
    ];
    blocks
        .iter()
        .flat_map(|b| ironrdp_pdu::encode_vec(b).expect("encodes"))
        .collect()
}

/// A flat tile's LL3: each coefficient is the one before plus its own, so the first alone.
fn mean(dc: i16) -> [i16; 64] {
    let mut ll3 = [0; 64];
    ll3[0] = dc;
    ll3
}

/// A tile draws only where its region's rects and the rect cover it: tile (1, 0) of a message
/// whose rect starts at x 32 lies at x 96–159; the region from the rect's x 80 covers x 112–143 of
/// it. Every pixel drawn is one grey; the rest stays black. A region with no rect covers the rect.
#[test]
fn remotefx_tiles_draw_where_the_region_and_the_rect_cover_them() {
    let mut m = drawing();
    let payload = remotefx(&[(80, 8, 32, 16)], &[(1, 0, 0)], mean(0));
    m.apply(&codec(CODEC_REMOTEFX, [32, 0, 160, 64], payload))
        .expect("draws");
    m.apply(&DisplayMessage::FrameEnd { frame: 2 }).unwrap();
    let grey = at(&m, 112, 8);
    assert_ne!(grey, [0, 0, 0]);
    for (x, y) in [(143, 23), (130, 15)] {
        assert_eq!(at(&m, x, y), grey, "({x}, {y})");
    }
    for (x, y) in [(111, 8), (144, 8), (112, 7), (112, 24), (100, 30), (40, 10)] {
        assert_eq!(at(&m, x, y), [0, 0, 0], "({x}, {y})");
    }
    // No rect: the whole rect, clipped to it: tile (2, 0) from x 32 would reach x 223.
    m.apply(&DisplayMessage::FrameBegin { frame: 3 }).unwrap();
    let payload = remotefx(&[], &[(2, 0, 0)], mean(40));
    m.apply(&codec(CODEC_REMOTEFX, [32, 0, 160, 64], payload))
        .expect("draws");
    m.apply(&DisplayMessage::FrameEnd { frame: 3 }).unwrap();
    let lighter = at(&m, 160, 0);
    assert!(lighter[0] > grey[0], "{lighter:?} over {grey:?}");
    assert_eq!(at(&m, 191, 63), lighter);
    assert_eq!(at(&m, 159, 0), [0, 0, 0]);
}

/// A RemoteFX payload that doesn't parse, or whose tile doesn't decode, breaks rule 6 and changes
/// nothing.
#[test]
fn remotefx_that_doesnt_decode_breaks_rule_6() {
    let mut m = drawing();
    let broken = |m: &mut Model, payload: Vec<u8>| -> RuleError {
        m.apply(&codec(CODEC_REMOTEFX, [0, 0, 192, 64], payload))
            .expect_err("rule 6")
    };
    assert_eq!(broken(&mut m, vec![1, 2, 3]).rule, 6);
    // A tile whose quantization isn't in its tileset: the good tile before it isn't drawn either.
    let payload = remotefx(&[], &[(0, 0, 0), (1, 0, 1)], mean(40));
    let e = broken(&mut m, payload);
    assert_eq!(e.rule, 6, "{e}");
    m.apply(&DisplayMessage::FrameEnd { frame: 2 }).unwrap();
    assert_eq!(at(&m, 0, 0), [0, 0, 0], "nothing was drawn");
}

/// An NSCodec stream of raw planes: each row's luma `luma(row)`, no chroma, no alpha plane, rows
/// bottom to top as the host sends them.
fn nscodec(width: usize, height: usize, luma: impl Fn(usize) -> u8) -> Vec<u8> {
    let n = width * height;
    let mut s = Vec::new();
    for count in [n, n, n, 0] {
        s.extend((count as u32).to_le_bytes());
    }
    s.extend([1, 0, 0, 0]);
    for r in (0..height).rev() {
        s.extend(std::iter::repeat_n(luma(r), width));
    }
    s.extend(vec![0; n * 2]);
    s
}

/// An NSCodec bitmap's top-left rect is drawn, its rows bottom to top; a header that isn't one, a
/// bitmap smaller than its rect or a stream that doesn't decode breaks rule 6.
#[test]
fn nscodec_draws_its_top_left_rows_bottom_to_top() {
    let mut m = drawing();
    let header = NscodecHeader {
        width: 6,
        height: 4,
    };
    let stream = nscodec(6, 4, |r| 10 * (r as u8 + 1));
    m.apply(&codec(
        CODEC_NSCODEC,
        [100, 20, 5, 3],
        header.payload(&stream),
    ))
    .expect("draws");
    m.apply(&DisplayMessage::FrameEnd { frame: 2 }).unwrap();
    assert_eq!(at(&m, 100, 20), [10, 10, 10]);
    assert_eq!(at(&m, 104, 22), [30, 30, 30]);
    // The bitmap's last row and column aren't in the rect.
    assert_eq!(at(&m, 105, 20), [0, 0, 0]);
    assert_eq!(at(&m, 100, 23), [0, 0, 0]);
    m.apply(&DisplayMessage::FrameBegin { frame: 3 }).unwrap();
    for payload in [
        vec![0, 0, 4, 0],
        NscodecHeader {
            width: 4,
            height: 4,
        }
        .payload(&nscodec(4, 4, |_| 1)),
        header.payload(&stream[..30]),
    ] {
        let e = m
            .apply(&codec(CODEC_NSCODEC, [100, 20, 5, 3], payload))
            .expect_err("rule 6");
        assert_eq!(e.rule, 6, "{e}");
    }
}

/// A tile whose luma a host makes far past white converts without overflowing (the yuv crate's
/// conversion panicked in a debug build): its pixels clamp.
#[test]
fn remotefx_extreme_coefficients_clamp() {
    for step in [40, -40, 400, -400] {
        let mut m = drawing();
        m.apply(&codec(
            CODEC_REMOTEFX,
            [0, 0, 64, 64],
            remotefx(&[], &[(0, 0, 0)], [step; 64]),
        ))
        .expect("draws");
        m.apply(&DisplayMessage::FrameEnd { frame: 2 }).unwrap();
        at(&m, 0, 0);
    }
}
