//! The WASM codecs' core, natively: it draws exactly what `salsa frame`'s
//! model draws, splits Progressive by tile without changing the picture, and refuses what
//! `salsa frame` refuses.

use std::collections::BTreeMap;

use ironrdp_graphics::rdp6::BitmapStreamEncoder;
use ironrdp_graphics::zgfx;
use salsa_adapter::rdp::gfx::{self, Out, Translator};
use salsa_adapter::rdp::sgfx;
use salsa_codecs::codec::{
    self, CODEC_ALPHA, CODEC_CLEARCODEC, CODEC_PLANAR, CODEC_UNCOMPRESSED, Decoders,
    ProgressiveTiles, TILE, progressive_split, unpack_parts, unpack_tiles,
};
use salsa_frame::model::Model;
use salsa_proto::display::{Codec, DisplayMessage, EpochReason};
use sha2::{Digest, Sha256};

/// `windows-clearcodec.sgfx`'s picture (testdata/rdp/gfx/README.md).
const WINDOWS_PICTURE: &str = "03ab3e3927b9610e2b3586f4795479af616d1305fc6fdf3741d1704d5dbc3090";

fn testdata(name: &str) -> Vec<u8> {
    let path = format!("{}/../../testdata/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// One of IronRDP's `WireToSurface1` captures from Windows: its rect and its ClearCodec payload.
fn windows_payload(name: &str) -> ([u16; 4], Vec<u8>) {
    let pdu = testdata(&format!("rdp/gfx/haven/{name}.bin"));
    let le16 = |i: usize| u16::from_le_bytes([pdu[i], pdu[i + 1]]);
    assert_eq!((le16(0), le16(10)), (1, 8), "{name}: a ClearCodec PDU");
    let (left, top, right, bottom) = (le16(13), le16(15), le16(17), le16(19));
    ([left, top, right - left, bottom - top], pdu[25..].to_vec())
}

fn codec_message(codec: u8, [x, y, width, height]: [u16; 4], payload: &[u8]) -> DisplayMessage {
    DisplayMessage::Codec(Codec {
        surface: 1,
        codec: codec.into(),
        x,
        y,
        width,
        height,
        payload: payload.to_vec(),
    })
}

/// A model with one `width` × `height` surface placed at the origin, and frame 1 open.
fn model(width: u16, height: u16) -> Model {
    let mut m = Model::default();
    for msg in [
        DisplayMessage::Epoch {
            epoch: 1,
            reason: EpochReason::Start,
        },
        DisplayMessage::Layout { width, height },
        DisplayMessage::CreateSurface {
            surface: 1,
            width,
            height,
        },
        DisplayMessage::MapSurfaceToOutput {
            surface: 1,
            x: 0,
            y: 0,
        },
        DisplayMessage::FrameBegin { frame: 1 },
    ] {
        m.apply(&msg).unwrap();
    }
    m
}

fn black(width: u16, height: u16) -> Vec<u8> {
    [0, 0, 0, 255].repeat(usize::from(width) * usize::from(height))
}

/// Draws `pixels`, a `w`-wide rect's RGBA, at (x, y) of a `stride`-pixel-wide surface.
fn blit(surface: &mut [u8], stride: u16, [x, y, w, _]: [u16; 4], pixels: &[u8]) {
    let row = usize::from(w) * 4;
    for (r, line) in pixels.chunks_exact(row).enumerate() {
        let at = ((usize::from(y) + r) * usize::from(stride) + usize::from(x)) * 4;
        surface[at..at + row].copy_from_slice(line);
    }
}

/// Decodes `payloads` on a `width` × `height` surface with one `Decoders`, and with salsa frame's
/// model; the two surfaces are the same, pixel for pixel. Returns the surface.
fn same_as_frame(width: u16, height: u16, payloads: &[(u8, [u16; 4], Vec<u8>)]) -> Vec<u8> {
    let mut m = model(width, height);
    let mut decoders = Decoders::new();
    let mut ours = black(width, height);
    for (codec, rect, payload) in payloads {
        m.apply(&codec_message(*codec, *rect, payload))
            .unwrap_or_else(|e| panic!("salsa frame refused codec {codec} at {rect:?}: {e}"));
        let pixels = decoders
            .decode(*codec, rect[2], rect[3], payload)
            .unwrap_or_else(|e| panic!("codec {codec} at {rect:?}: {e}"));
        if *codec == CODEC_ALPHA {
            assert!(pixels.is_empty(), "alpha draws nothing");
            continue;
        }
        assert_eq!(
            pixels.len(),
            usize::from(rect[2]) * usize::from(rect[3]) * 4
        );
        blit(&mut ours, width, *rect, &pixels);
    }
    let theirs = &m.surfaces()[0].pixels;
    assert!(ours == *theirs, "the surfaces differ");
    ours
}

#[test]
fn codecs_decode_like_salsa_frame() {
    // Uncompressed: B, G, R, X, at an odd place and size.
    let bgrx: Vec<u8> = (0..37u32 * 23 * 4).map(|i| (i * 7 % 251) as u8).collect();
    same_as_frame(64, 48, &[(CODEC_UNCOMPRESSED, [5, 7, 37, 23], bgrx)]);

    // Planar: IronRDP's six rdp6 streams, each on a surface of its size, and FreeRDP's shadow
    // server's two.
    let planar = [
        ("32x64_rgb_raw", 32, 64),
        ("64x24_argb_rle", 64, 24),
        ("64x35_ycocg_rle_ss", 64, 35),
        ("64x64_aycocg_rle", 64, 64),
        ("64x64_ycocg_raw_ss", 64, 64),
        ("64x64_ycocg_rle_ss", 64, 64),
        ("shadow_800x600_text", 800, 600),
    ];
    for (name, w, h) in planar {
        let payload = testdata(&format!("rdp/planar/{name}.bin"));
        let drawn = same_as_frame(w, h, &[(CODEC_PLANAR, [0, 0, w, h], payload)]);
        assert!(drawn.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
    }

    // ClearCodec: Windows' three payloads, with one Decoders whose caches they share, give the
    // fixture's picture.
    let payloads: Vec<_> = [
        "wts1_64x32_taskbar_strip",
        "wts1_64x64_clearcodec_tile",
        "wts1_576x128_nscodec_subregion",
    ]
    .iter()
    .map(|name| {
        let (rect, payload) = windows_payload(name);
        (CODEC_CLEARCODEC, rect, payload)
    })
    .collect();
    let drawn = same_as_frame(1280, 800, &payloads);
    let rgb: Vec<u8> = drawn
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|px| [px[0], px[1], px[2]])
        .collect();
    assert_eq!(salsa_ipc::hex(&Sha256::digest(&rgb)), WINDOWS_PICTURE);

    // Alpha: checked, and nothing drawn.
    let raw = [&[0x4C, 0x41, 0, 0][..], &[0x80; 8]].concat();
    let rle = vec![0x4C, 0x41, 1, 0, 0x00, 3, 0xFF, 5];
    same_as_frame(
        8,
        8,
        &[
            (CODEC_ALPHA, [2, 3, 4, 2], raw),
            (CODEC_ALPHA, [2, 3, 4, 2], rle),
        ],
    );
}

/// `shadow-progressive.sgfx`'s display stream, through the adapter's translator.
fn shadow_progressive() -> Vec<DisplayMessage> {
    let file = testdata("rdp/gfx/shadow-progressive.sgfx");
    let messages = sgfx::read(&file).unwrap();
    let mut zgfx = zgfx::Decompressor::new();
    let mut scratch = Vec::new();
    let mut translator = Translator::new();
    let mut display = Vec::new();
    for message in messages {
        let mut outs = Vec::new();
        for pdu in gfx::decode_message(&mut zgfx, message, &mut scratch).unwrap() {
            translator.translate(pdu, &mut outs).unwrap();
        }
        display.extend(outs.into_iter().filter_map(|out| match out {
            Out::Display(m) => Some(m),
            _ => None,
        }));
    }
    display
}

/// One surface of ours: its size and pixels.
struct Ours {
    width: u16,
    height: u16,
    pixels: Vec<u8>,
}

#[test]
fn codecs_progressive_split_decodes_like_one_decoder() {
    let stream = shadow_progressive();
    let payloads = stream
        .iter()
        .filter(|m| matches!(m, DisplayMessage::Codec(c) if c.codec == 5))
        .count();
    assert!(payloads >= 30, "{payloads} progressive payloads");
    for parts in 1..=4u8 {
        let mut m = Model::default();
        let mut pool: Vec<ProgressiveTiles> = Vec::new();
        let mut surfaces: BTreeMap<u16, Ours> = BTreeMap::new();
        let (mut frames, mut tiles_seen) = (0, 0);
        for msg in &stream {
            m.apply(msg).unwrap();
            match msg {
                DisplayMessage::Epoch { .. } => {
                    pool = (0..parts).map(|_| ProgressiveTiles::new()).collect();
                    surfaces.clear();
                }
                DisplayMessage::CreateSurface {
                    surface,
                    width,
                    height,
                } => {
                    let ours = Ours {
                        width: *width,
                        height: *height,
                        pixels: black(*width, *height),
                    };
                    surfaces.insert(*surface, ours);
                }
                DisplayMessage::DeleteSurface { surface } => {
                    surfaces.remove(surface);
                    pool.iter_mut().for_each(|t| t.delete_surface(*surface));
                }
                DisplayMessage::FrameBegin { .. } => pool.iter_mut().for_each(|t| t.begin_frame()),
                DisplayMessage::FrameEnd { .. } => {
                    pool.iter_mut().for_each(|t| t.end_frame());
                    frames += 1;
                    for theirs in m.surfaces() {
                        let ours = &surfaces[&theirs.id];
                        assert!(
                            ours.pixels == theirs.pixels,
                            "{parts} parts: surface {} differs at frame {frames}",
                            theirs.id
                        );
                    }
                }
                DisplayMessage::Codec(c) => {
                    assert_eq!(c.codec, 5, "a progressive stream");
                    let s = surfaces.get_mut(&c.surface).unwrap();
                    let packed = progressive_split(&c.payload, parts).unwrap();
                    let split = unpack_parts(&packed).unwrap();
                    assert_eq!(split.len(), usize::from(parts));
                    for (k, (part, tiles)) in split.iter().zip(&mut pool).enumerate() {
                        let decoded = tiles.decode(c.surface, s.width, s.height, part).unwrap();
                        let decoded = unpack_tiles(&decoded).unwrap();
                        for tile in &decoded {
                            tiles_seen += 1;
                            assert_eq!(
                                (usize::from(tile.x_idx) + usize::from(tile.y_idx))
                                    % usize::from(parts),
                                k,
                                "part {k} owns its tiles only"
                            );
                            assert!(!tile.rects.is_empty());
                            // The packed rects are salsa frame's clipping: within the tile and the
                            // surface, and not empty.
                            let (tx, ty) = (
                                usize::from(tile.x_idx) * TILE,
                                usize::from(tile.y_idx) * TILE,
                            );
                            for &[x0, y0, x1, y1] in &tile.rects {
                                let (x0, y0, x1, y1) = (
                                    usize::from(x0),
                                    usize::from(y0),
                                    usize::from(x1),
                                    usize::from(y1),
                                );
                                assert!(x0 < x1 && y0 < y1, "an empty rect");
                                assert!(x0 >= tx && y0 >= ty && x1 <= tx + TILE && y1 <= ty + TILE);
                                assert!(x1 <= usize::from(s.width) && y1 <= usize::from(s.height));
                            }
                        }
                        codec::draw_tiles(&decoded, &mut s.pixels, s.width);
                    }
                }
                DisplayMessage::Layout { .. } | DisplayMessage::MapSurfaceToOutput { .. } => {}
                other => panic!("an unexpected {} in the fixture", other.name()),
            }
        }
        assert!(frames >= 30, "{frames} frames");
        assert!(tiles_seen > 0, "no tile drawn");
    }
}

/// One run-length plane of `values`, a `width` × `height` picture's: what IronRDP's encoder
/// writes for it.
fn planar_plane(width: u16, height: u16, values: &[u8]) -> Vec<u8> {
    let mut stream = vec![0; 1 + 3 * (values.len() * 2 + 64)];
    let plane = || values.iter().copied();
    let n = BitmapStreamEncoder::new(width.into(), height.into())
        .encode_channels_stream((plane(), plane(), plane()), &mut stream, true)
        .expect("encodes");
    // A header, then the plane three times.
    assert_eq!((n - 1) % 3, 0);
    stream[1..1 + (n - 1) / 3].to_vec()
}

#[test]
fn codecs_planar_run_length_planes_decode_like_salsa_frame_whole_and_spoiled() {
    let mut seed = 2463534242u32;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize
    };
    // Widths around a segment's most (47 values) and a line of several, and one pixel.
    let sizes = [
        (1, 1),
        (1, 9),
        (5, 3),
        (46, 2),
        (47, 5),
        (48, 5),
        (64, 64),
        (95, 17),
        (333, 21),
    ];
    let mut spoiled_and_drawn = 0;
    for (width, height) in sizes {
        let n = usize::from(width) * usize::from(height);
        for kind in 0..4 {
            // Four planes (alpha's first): noise, one value, runs of a few values, and lines
            // that repeat the one above with a change here and there.
            let planes: Vec<Vec<u8>> = (0..4)
                .map(|_| {
                    let mut plane = vec![0u8; n];
                    let mut value = random() as u8;
                    for i in 0..n {
                        plane[i] = match kind {
                            0 => random() as u8,
                            1 => value,
                            2 => {
                                if random().is_multiple_of(9) {
                                    value = random() as u8;
                                }
                                value
                            }
                            _ if i >= usize::from(width) && !random().is_multiple_of(20) => {
                                plane[i - usize::from(width)]
                            }
                            _ => random() as u8,
                        };
                    }
                    plane
                })
                .collect();
            for alpha in [false, true] {
                // 0x10: run-length planes; 0x20: no alpha plane.
                let mut payload = vec![if alpha { 0x10 } else { 0x30 }];
                for plane in planes.iter().skip(1 - usize::from(alpha)).take(4) {
                    payload.extend(planar_plane(width, height, plane));
                }
                let rgb = &planes[1..];
                let picture: Vec<u8> = (0..n)
                    .flat_map(|i| [rgb[0][i], rgb[1][i], rgb[2][i], 255])
                    .collect();
                let rect = [0, 0, width, height];

                // The quick decoder takes it, and draws what salsa frame draws: the picture.
                let fast =
                    codec::planar_rle(&payload, width.into(), height.into(), &mut Vec::new());
                assert!(
                    fast.as_ref() == Some(&picture),
                    "{width}x{height} kind {kind}"
                );
                let drawn = same_as_frame(width, height, &[(CODEC_PLANAR, rect, payload.clone())]);
                assert!(drawn == picture, "{width}x{height} kind {kind}");

                // Spoiled (cut short, a bit turned, a byte or the header replaced), it is
                // refused when salsa frame refuses it, and draws what salsa frame draws when not.
                for round in 0..150 {
                    let mut spoiled = payload.clone();
                    let at = random() % spoiled.len();
                    match round % 4 {
                        0 => spoiled.truncate(at.max(1)),
                        1 => spoiled[at] ^= 1 << (random() % 8),
                        2 => spoiled[at] = random() as u8,
                        _ => spoiled[0] = [0x10, 0x30, 0x18, 0x38, 0x50, 0xB0][random() % 6],
                    }
                    let refused = frame_refuses(width, height, CODEC_PLANAR, rect, &spoiled);
                    let ours = Decoders::new().decode(CODEC_PLANAR, width, height, &spoiled);
                    assert_eq!(
                        ours.is_err(),
                        refused,
                        "{width}x{height} kind {kind} round {round}"
                    );
                    if !refused {
                        same_as_frame(width, height, &[(CODEC_PLANAR, rect, spoiled)]);
                        spoiled_and_drawn += 1;
                    }
                }
            }
        }
    }
    assert!(
        spoiled_and_drawn > 1000,
        "{spoiled_and_drawn} spoiled payloads drawn"
    );
}

/// Whether salsa frame's model refuses a `Codec` message on a `width` × `height` surface.
fn frame_refuses(width: u16, height: u16, codec: u8, rect: [u16; 4], payload: &[u8]) -> bool {
    model(width, height)
        .apply(&codec_message(codec, rect, payload))
        .is_err()
}

#[test]
fn codecs_refuse_what_salsa_frame_refuses() {
    // The 8 × 4 Windows payload alone: it needs V-bar cache entries its session made earlier.
    let (rect, micro) = windows_payload("wts1_8x4_micro_tile");
    assert!(frame_refuses(1280, 800, CODEC_CLEARCODEC, rect, &micro));
    assert!(
        Decoders::new()
            .decode(CODEC_CLEARCODEC, rect[2], rect[3], &micro)
            .is_err()
    );
    // A planar payload cut short.
    let planar = testdata("rdp/planar/64x64_ycocg_rle_ss.bin");
    let cut = &planar[..planar.len() / 2];
    assert!(frame_refuses(64, 64, CODEC_PLANAR, [0, 0, 64, 64], cut));
    assert!(Decoders::new().decode(CODEC_PLANAR, 64, 64, cut).is_err());
    // A clearcodec payload for the wrong size.
    let (_, tile) = windows_payload("wts1_64x64_clearcodec_tile");
    assert!(frame_refuses(
        1280,
        800,
        CODEC_CLEARCODEC,
        [0, 0, 64, 32],
        &tile
    ));
    assert!(
        Decoders::new()
            .decode(CODEC_CLEARCODEC, 64, 32, &tile)
            .is_err()
    );
    // An alpha stream of another size: runs for 8 pixels on 9.
    let rle = [0x4C, 0x41, 1, 0, 0x00, 3, 0xFF, 5];
    assert!(frame_refuses(8, 8, CODEC_ALPHA, [0, 0, 3, 3], &rle));
    assert!(Decoders::new().decode(CODEC_ALPHA, 3, 3, &rle).is_err());
    // An uncompressed payload of the wrong length.
    assert!(frame_refuses(
        8,
        8,
        CODEC_UNCOMPRESSED,
        [0, 0, 2, 2],
        &[0; 15]
    ));
    assert!(
        Decoders::new()
            .decode(CODEC_UNCOMPRESSED, 2, 2, &[0; 15])
            .is_err()
    );
    // An unknown codec, and those Decoders doesn't take: zstd-raw is the page's, and Progressive
    // is the pool's.
    for codec in [0, 1, 5, 7, 255] {
        assert!(
            Decoders::new().decode(codec, 2, 2, &[0; 16]).is_err(),
            "codec {codec}"
        );
    }
    // Sizes outside SWP's.
    for (w, h) in [(0, 1), (1, 0), (8193, 1), (1, 8193)] {
        assert!(
            Decoders::new()
                .decode(CODEC_UNCOMPRESSED, w, h, &[])
                .is_err()
        );
        assert!(ProgressiveTiles::new().decode(1, w, h, &[]).is_err());
    }

    // A Progressive payload that isn't one: cut short, or bytes that aren't blocks.
    let first = testdata("rdp/gfx/shadow-progressive-first.bin");
    for cut in [&first[..first.len() - 7], &first[..40], &first[..10]] {
        let mut m = model(320, 200);
        assert!(
            m.apply(&DisplayMessage::Codec(Codec {
                surface: 1,
                codec: 5,
                x: 0,
                y: 0,
                width: 320,
                height: 200,
                payload: cut.to_vec(),
            }))
            .is_err()
        );
        assert!(
            ProgressiveTiles::new().decode(1, 320, 200, cut).is_err(),
            "{} bytes",
            cut.len()
        );
    }
    assert!(progressive_split(&first[..40], 3).is_err());
    assert!(
        ProgressiveTiles::new()
            .decode(1, 320, 200, &[0xFF; 64])
            .is_err()
    );
    // parts 0 or 9.
    assert!(progressive_split(&first, 0).is_err());
    assert!(progressive_split(&first, 9).is_err());
    assert!(progressive_split(&first, 8).is_ok());
}
