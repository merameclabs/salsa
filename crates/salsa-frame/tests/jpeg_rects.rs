//! Tight's JPEG (codec 13): a VNC server's JPEG of exactly its rect's size, SOF0 to SOF2 of 8
//! bits with 1 or 3 components, which `salsa frame` decodes for V, recordings, stills and agents'
//! observations. Rule 6 refuses one of another size, another frame, or that doesn't decode.

use salsa_frame::model::{Model, RuleError};
use salsa_proto::display::{CODEC_JPEG, Codec, DisplayMessage, EpochReason};

/// A 64 × 32 single-surface epoch (a VNC desktop's), all black, with frame 2 open.
fn drawing() -> Model {
    let mut m = Model::default();
    for msg in [
        DisplayMessage::Epoch {
            epoch: 1,
            reason: EpochReason::Start,
        },
        DisplayMessage::CreateSurface {
            surface: 1,
            width: 64,
            height: 32,
        },
        DisplayMessage::FrameBegin { frame: 1 },
        DisplayMessage::FrameEnd { frame: 1 },
        DisplayMessage::FrameBegin { frame: 2 },
    ] {
        m.apply(&msg).expect("the start keeps the rules");
    }
    m
}

fn jpeg(rect: [u16; 4], payload: Vec<u8>) -> DisplayMessage {
    let [x, y, width, height] = rect;
    DisplayMessage::Codec(Codec {
        surface: 1,
        codec: CODEC_JPEG,
        x,
        y,
        width,
        height,
        payload,
    })
}

/// A smooth 40 × 24 picture, RGB, and a JPEG of it.
fn photo() -> (Vec<u8>, Vec<u8>) {
    let rgb: Vec<u8> = (0..24u8)
        .flat_map(|y| (0..40u8).flat_map(move |x| [x * 6, y * 10, 200 - x * 2]))
        .collect();
    let jpeg = salsa_frame::jpeg::encode(&rgb, 40, 24, 95).expect("encodes");
    (rgb, jpeg)
}

/// The picture's RGB of the rect at (`x`, `y`), `w` wide and `h` high.
fn rgb_of(m: &Model, [x, y, w, h]: [u16; 4]) -> Vec<u8> {
    let p = m.picture().expect("a picture");
    let mut out = Vec::new();
    for row in y..y + h {
        for col in x..x + w {
            let i = (usize::from(row) * usize::from(p.width) + usize::from(col)) * 4;
            assert_eq!(p.pixels[i + 3], 255, "opaque at ({col}, {row})");
            out.extend_from_slice(&p.pixels[i..i + 3]);
        }
    }
    out
}

/// Where the encoder's SOF0 marker is.
fn sof(jpeg: &[u8]) -> usize {
    jpeg.windows(2)
        .position(|w| w == [0xFF, 0xC0])
        .expect("a SOF0")
}

fn rule6(m: &mut Model, msg: &DisplayMessage) -> String {
    match m.apply(msg) {
        Err(RuleError { rule: 6, detail }) => detail,
        other => panic!("not a rule 6 error: {other:?}"),
    }
}

#[test]
fn frame_draws_a_jpeg_rect_of_its_size() {
    let (rgb, payload) = photo();
    let mut m = drawing();
    let rect = [8, 4, 40, 24];
    m.apply(&jpeg(rect, payload.clone()))
        .expect("a JPEG of its rect's size");
    let drawn = rgb_of(&m, rect);
    // Lossy, close to what went in.
    let worst = drawn
        .iter()
        .zip(&rgb)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    assert!(worst <= 16, "off by {worst}");
    // Nothing outside the rect.
    assert!(rgb_of(&m, [0, 0, 64, 4]).iter().all(|&b| b == 0));
    assert!(rgb_of(&m, [48, 4, 16, 24]).iter().all(|&b| b == 0));
    m.apply(&DisplayMessage::FrameEnd { frame: 2 }).unwrap();
    assert_eq!(m.decode_json()["jpeg"]["n"], 1);

    // SOF1 (extended sequential, Huffman) of 8 bits decodes as SOF0 does.
    let mut extended = payload;
    let at = sof(&extended);
    extended[at + 1] = 0xC1;
    let mut m = drawing();
    m.apply(&jpeg(rect, extended)).expect("SOF1 of 8 bits");
    assert_eq!(rgb_of(&m, rect), drawn);
}

#[test]
fn frame_refuses_a_jpeg_that_isnt_its_rects() {
    let (_, payload) = photo();
    let mut m = drawing();
    // Another size than its rect's, either way.
    for rect in [[8, 4, 40, 23], [8, 4, 41, 24]] {
        let why = rule6(&mut m, &jpeg(rect, payload.clone()));
        assert!(why.contains("of 40x24"), "{why}");
    }
    // A frame the decoders don't take: lossless, arithmetic, 12 bits.
    let at = sof(&payload);
    for (byte, value) in [(at + 1, 0xC3), (at + 1, 0xC9), (at + 4, 12)] {
        let mut other = payload.clone();
        other[byte] = value;
        let why = rule6(&mut m, &jpeg([8, 4, 40, 24], other));
        assert!(why.contains("isn't SOF0 to SOF2"), "{why}");
    }
    // Not a JPEG; one cut off in its frame header; one whose tables are wrong.
    let why = rule6(&mut m, &jpeg([8, 4, 40, 24], vec![0x89, b'P', b'N', b'G']));
    assert!(why.contains("isn't SOF0 to SOF2"), "{why}");
    let why = rule6(&mut m, &jpeg([8, 4, 40, 24], payload[..at + 6].to_vec()));
    assert!(why.contains("isn't SOF0 to SOF2"), "{why}");
    let mut no_tables = payload.clone();
    let dqt = no_tables
        .windows(2)
        .position(|w| w == [0xFF, 0xDB])
        .unwrap();
    no_tables[dqt + 4] = 3; // its luma table as table 3, which no component uses
    let why = rule6(&mut m, &jpeg([8, 4, 40, 24], no_tables));
    assert!(why.contains("doesn't decode"), "{why}");
    // Nothing was drawn.
    assert!(rgb_of(&m, [0, 0, 64, 32]).iter().all(|&b| b == 0));
}
