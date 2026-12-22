//! Legacy RDP hosts' bitmaps (codec 10): a host that draws without the graphics pipeline sends
//! Bitmap Updates, rows bottom to top, uncompressed at 15, 16, 24 or 32 bpp, Interleaved RLE below
//! 32 and an RDP 6.0 stream at 32. `salsa frame` draws the bitmap's top-left rect, top row first.

use salsa_frame::model::{Model, RuleError};
use salsa_proto::display::{BitmapHeader, CODEC_BITMAP, Codec, DisplayMessage, EpochReason};

/// A 16 × 8 output with surface 1 on it, its first frame ended, and frame 2 open.
fn drawing() -> Model {
    let mut m = Model::default();
    for msg in [
        DisplayMessage::Epoch {
            epoch: 1,
            reason: EpochReason::Start,
        },
        DisplayMessage::Layout {
            width: 16,
            height: 8,
        },
        DisplayMessage::CreateSurface {
            surface: 1,
            width: 16,
            height: 8,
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

fn bitmap(rect: [u16; 4], header: BitmapHeader, data: &[u8]) -> DisplayMessage {
    let [x, y, width, height] = rect;
    DisplayMessage::Codec(Codec {
        surface: 1,
        codec: CODEC_BITMAP,
        x,
        y,
        width,
        height,
        payload: header.payload(data),
    })
}

fn header(width: u16, height: u16, bpp: u8, compressed: bool) -> BitmapHeader {
    BitmapHeader {
        width,
        height,
        bpp,
        compressed,
    }
}

/// The picture's RGB at (x, y).
fn at(m: &Model, x: usize, y: usize) -> [u8; 3] {
    let p = m.picture().expect("a picture");
    let i = (y * usize::from(p.width) + x) * 4;
    assert_eq!(p.pixels[i + 3], 255, "opaque at ({x}, {y})");
    [p.pixels[i], p.pixels[i + 1], p.pixels[i + 2]]
}

/// The rows of a bitmap whose row `r` (from the top) is all `color(r)`, as the host sends them:
/// bottom row first.
fn bottom_up(width: usize, height: usize, pixel: impl Fn(usize) -> Vec<u8>) -> Vec<u8> {
    (0..height)
        .rev()
        .flat_map(|r| (0..width).flat_map(|_| pixel(r)).collect::<Vec<_>>())
        .collect()
}

/// A depth, row r's pixel at it, and the red seen for a red put in.
type Case<'a> = (
    u8,
    Box<dyn Fn(usize) -> Vec<u8> + 'a>,
    Box<dyn Fn(u8) -> u8>,
);

#[test]
fn legacy_uncompressed_bitmaps_draw_top_down_at_every_depth() {
    // A 4 × 3 bitmap, row r red 10 × (r + 1), drawn at (5, 2) as its top-left 3 × 2.
    let red = |r: usize| (10 * (r + 1)) as u8;
    let cases: [Case<'_>; 4] = [
        (32, Box::new(|r| vec![0, 0, red(r), 0]), Box::new(|v| v)),
        (24, Box::new(|r| vec![0, 0, red(r)]), Box::new(|v| v)),
        // RGB565 and RGB555 keep the top 5 bits of red, widened back by their top bits.
        (
            16,
            Box::new(|r| (u16::from(red(r) >> 3) << 11).to_le_bytes().to_vec()),
            Box::new(|v| (v & 0xf8) | (v >> 5)),
        ),
        (
            15,
            Box::new(|r| (u16::from(red(r) >> 3) << 10).to_le_bytes().to_vec()),
            Box::new(|v| (v & 0xf8) | (v >> 5)),
        ),
    ];
    for (bpp, pixel, seen) in cases {
        let mut m = drawing();
        let data = bottom_up(4, 3, pixel);
        m.apply(&bitmap([5, 2, 3, 2], header(4, 3, bpp, false), &data))
            .unwrap_or_else(|e| panic!("{bpp} bpp: {e:?}"));
        m.apply(&DisplayMessage::FrameEnd { frame: 2 }).unwrap();
        for (x, y, r) in [(5, 2, 0), (7, 2, 0), (5, 3, 1), (7, 3, 1)] {
            assert_eq!(
                at(&m, x, y),
                [seen(red(r)), 0, 0],
                "{bpp} bpp at ({x}, {y})"
            );
        }
        // The bitmap's third row and fourth column are outside the rect: nothing else drew.
        for (x, y) in [(5, 4), (8, 2), (4, 2)] {
            assert_eq!(at(&m, x, y), [0, 0, 0], "{bpp} bpp at ({x}, {y})");
        }
    }
}

#[test]
fn legacy_interleaved_rle_draws_bottom_up() {
    // 24 bpp: the bottom row a color image (blue, green, red, white), the top row a color run.
    let mut data = vec![0x84];
    for bgr in [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]] {
        data.extend(bgr);
    }
    data.extend([0x64, 1, 2, 3]);
    let mut m = drawing();
    m.apply(&bitmap([0, 0, 4, 2], header(4, 2, 24, true), &data))
        .unwrap();
    m.apply(&DisplayMessage::FrameEnd { frame: 2 }).unwrap();
    for x in 0..4 {
        assert_eq!(at(&m, x, 0), [3, 2, 1], "top row at {x}");
    }
    let bottom = [[0, 0, 255], [0, 255, 0], [255, 0, 0], [255, 255, 255]];
    for (x, rgb) in bottom.into_iter().enumerate() {
        assert_eq!(at(&m, x, 1), rgb, "bottom row at {x}");
    }
    // 16 bpp: one run of pure green (RGB565 0x07E0) over both rows.
    let mut m = drawing();
    m.apply(&bitmap(
        [8, 4, 4, 2],
        header(4, 2, 16, true),
        &[0x68, 0xE0, 0x07],
    ))
    .unwrap();
    m.apply(&DisplayMessage::FrameEnd { frame: 2 }).unwrap();
    assert_eq!(at(&m, 8, 4), [0, 255, 0]);
    assert_eq!(at(&m, 11, 5), [0, 255, 0]);
}

#[test]
fn legacy_rdp6_streams_draw_bottom_up() {
    // An RDP 6.0 stream with no RLE (format header 0x20): its planes R, G, B and a pad byte. Row
    // r of the stream is the bitmap's row from the bottom.
    let (w, h) = (2usize, 3usize);
    let mut data = vec![0x20];
    data.extend((0..h).flat_map(|r| std::iter::repeat_n((r * 50) as u8, w)));
    data.extend(std::iter::repeat_n(7, w * h));
    data.extend(std::iter::repeat_n(9, w * h));
    data.push(0);
    let mut m = drawing();
    m.apply(&bitmap([1, 1, 2, 3], header(2, 3, 32, true), &data))
        .unwrap();
    m.apply(&DisplayMessage::FrameEnd { frame: 2 }).unwrap();
    assert_eq!(
        at(&m, 1, 1),
        [100, 7, 9],
        "the top row is the stream's last"
    );
    assert_eq!(
        at(&m, 2, 3),
        [0, 7, 9],
        "the bottom row is the stream's first"
    );
}

#[test]
fn legacy_bitmaps_that_break_rule_6() {
    let one = |rect, h: BitmapHeader, data: &[u8]| {
        let mut m = drawing();
        let RuleError { rule, .. } = m
            .apply(&bitmap(rect, h, data))
            .expect_err("a bitmap that doesn't draw its rect");
        rule
    };
    // A bitmap narrower or lower than its rect.
    assert_eq!(one([0, 0, 4, 2], header(3, 2, 32, false), &[0; 24]), 6);
    assert_eq!(one([0, 0, 4, 2], header(4, 1, 32, false), &[0; 16]), 6);
    // Uncompressed data of the wrong length.
    assert_eq!(one([0, 0, 4, 2], header(4, 2, 24, false), &[0; 23]), 6);
    // RLE that runs past its bitmap, and an RDP 6.0 stream cut short.
    assert_eq!(
        one([0, 0, 4, 2], header(4, 2, 24, true), &[0x7f, 1, 2, 3]),
        6
    );
    assert_eq!(one([0, 0, 2, 2], header(2, 2, 32, true), &[0x20, 1, 2]), 6);
    // A header that isn't one.
    let mut m = drawing();
    let bad = DisplayMessage::Codec(Codec {
        surface: 1,
        codec: CODEC_BITMAP,
        x: 0,
        y: 0,
        width: 1,
        height: 1,
        payload: vec![1, 0, 1, 0, 8, 0, 0],
    });
    assert_eq!(m.apply(&bad).expect_err("an 8 bpp bitmap").rule, 6);
}
