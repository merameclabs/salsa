//! A still screen's pixels as they are, for the viewer of a desktop's video
//! (`docs/design/display-and-media.md` §7.2, "Exact"): parts of the picture as PNGs, which the
//! page draws over what its decoder shows there.
//!
//! - **What is asked for** is rects of the picture (what the video coded since the page last had
//!   them exact), or all of it. They are taken as tiles of [`TILE`] pixels.
//! - **What is sent** is each row of tiles' runs of plain tiles, one PNG a run: a tile of at most
//!   [`MAX_COLOURS`] colours, which is text (smoothed, in colours), a window's furniture, a flat
//!   or a shaded background. A tile of more is a photograph's or a video's: a PNG of it is most of its bytes, and the
//!   video's refined picture of it is as good as a person sees. It is left as the video has it.
//! - **A budget** in bytes ends an answer early: the runs it didn't reach are `left`, for the
//!   next ask, so that a slow link carries a screen a part at a time and never queues behind one.
//!   It is looked at before each part, and a part is [`MAX_RUN`] tiles at most: a whole row of
//!   a 1280-pixel page of text was 20 kB in one part, a fifth of a second of a 1 Mbit/s link in
//!   front of whatever the video had to say next.

use salsa_ipc::picture::Rect;

use crate::model::Surface;

/// The side of a tile.
pub const TILE: u16 = 64;

/// The most tiles in one part: 512 pixels of a row.
pub const MAX_RUN: u16 = 8;

/// The most colours a tile sent as it is has, of its 4,096 pixels. Lines of smoothed text in
/// several colours come to a few hundred (each colour's shades towards the background); a
/// photograph's or a video's tile to thousands.
pub const MAX_COLOURS: usize = 1024;

/// The parts of `picture` within `rects` (all of it for `None`) as PNGs of RGB, until they come
/// to `budget` bytes; and the rects not reached. No part holds a tile that `avoid` touches: what
/// is still changing (a blinking cursor, a field being typed in) is left for when it is still.
pub fn parts(
    picture: &Surface,
    rects: Option<&[Rect]>,
    avoid: &[Rect],
    budget: usize,
) -> (Vec<(Rect, Vec<u8>)>, Vec<Rect>) {
    let (w, h) = (picture.width, picture.height);
    let (across, down) = (w.div_ceil(TILE), h.div_ceil(TILE));
    // The tiles asked for.
    let mut wanted = vec![rects.is_none(); usize::from(across) * usize::from(down)];
    let mut mark = |rects: &[Rect], to: bool| {
        for r in rects {
            let (x1, y1) = (
                r.x.saturating_add(r.width).min(w),
                r.y.saturating_add(r.height).min(h),
            );
            if r.x >= x1 || r.y >= y1 {
                continue;
            }
            for ty in r.y / TILE..=(y1 - 1) / TILE {
                for tx in r.x / TILE..=(x1 - 1) / TILE {
                    wanted[usize::from(ty) * usize::from(across) + usize::from(tx)] = to;
                }
            }
        }
    };
    mark(rects.unwrap_or_default(), true);
    mark(avoid, false);
    let tile = |tx: u16, ty: u16, count: u16| Rect {
        x: tx * TILE,
        y: ty * TILE,
        width: (count * TILE).min(w - tx * TILE),
        height: TILE.min(h - ty * TILE),
    };
    let (mut out, mut left, mut bytes) = (Vec::new(), Vec::new(), 0usize);
    for ty in 0..down {
        let row = &wanted[usize::from(ty) * usize::from(across)..][..usize::from(across)];
        // Runs of wanted tiles; within the budget, of plain ones.
        let mut tx = 0;
        while tx < across {
            let spent = bytes >= budget;
            let keep = |tx: u16| row[usize::from(tx)] && (spent || plain(picture, tile(tx, ty, 1)));
            if !keep(tx) {
                tx += 1;
                continue;
            }
            let start = tx;
            while tx < across && tx - start < MAX_RUN && keep(tx) {
                tx += 1;
            }
            let rect = tile(start, ty, tx - start);
            if spent {
                left.push(rect);
            } else if let Some(png) = png(picture, rect) {
                bytes += png.len();
                out.push((rect, png));
            }
        }
    }
    (out, left)
}

/// Whether the tile has at most [`MAX_COLOURS`] colours.
fn plain(picture: &Surface, tile: Rect) -> bool {
    let stride = usize::from(picture.width) * 4;
    let mut colours = Vec::with_capacity(usize::from(tile.width) * usize::from(tile.height));
    for y in tile.y..tile.y + tile.height {
        let row = &picture.pixels[usize::from(y) * stride + usize::from(tile.x) * 4..]
            [..usize::from(tile.width) * 4];
        colours.extend(
            (row.as_chunks::<4>().0.iter()).map(|p| u32::from_be_bytes([0, p[0], p[1], p[2]])),
        );
    }
    colours.sort_unstable();
    colours.dedup();
    colours.len() <= MAX_COLOURS
}

/// The most colours of a part sent with a palette.
const MAX_PALETTE: usize = 256;

/// The rect of the picture as a PNG: with a palette where it has at most [`MAX_PALETTE`]
/// colours (at 1, 2, 4 or 8 bits a pixel, by how many), else RGB at 8 bits. Text is a few
/// colours and their shades: a 512 × 64 part of small type was 11 kB as RGB, and a slow link's
/// tenth of a second.
pub(crate) fn png(picture: &Surface, rect: Rect) -> Option<Vec<u8>> {
    let stride = usize::from(picture.width) * 4;
    let rows = (rect.y..rect.y + rect.height).map(|y| {
        &picture.pixels[usize::from(y) * stride + usize::from(rect.x) * 4..]
            [..usize::from(rect.width) * 4]
    });
    let colour = |p: &[u8; 4]| u32::from_be_bytes([0, p[0], p[1], p[2]]);
    // The part's colours, while they are few.
    let mut palette: Vec<u32> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    'count: for row in rows.clone() {
        for p in row.as_chunks::<4>().0 {
            if seen.insert(colour(p)) {
                palette.push(colour(p));
                if palette.len() > MAX_PALETTE {
                    break 'count;
                }
            }
        }
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, rect.width.into(), rect.height.into());
    // The bytes are a slow link's seconds; the time is a few milliseconds a row of tiles.
    encoder.set_compression(png::Compression::High);
    if palette.len() > MAX_PALETTE {
        let mut rgb = Vec::with_capacity(usize::from(rect.width) * usize::from(rect.height) * 3);
        for row in rows {
            for p in row.as_chunks::<4>().0 {
                rgb.extend_from_slice(&p[..3]);
            }
        }
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&rgb).ok()?;
        writer.finish().ok()?;
        return Some(out);
    }
    palette.sort_unstable();
    let (depth, bits) = match palette.len() {
        0..=2 => (png::BitDepth::One, 1),
        3..=4 => (png::BitDepth::Two, 2),
        5..=16 => (png::BitDepth::Four, 4),
        _ => (png::BitDepth::Eight, 8),
    };
    // Each row's indices, packed from the high bits down, to a whole byte.
    let across = (usize::from(rect.width) * bits).div_ceil(8);
    let mut indices = vec![0u8; across * usize::from(rect.height)];
    for (row, packed) in rows.zip(indices.chunks_exact_mut(across)) {
        for (x, p) in row.as_chunks::<4>().0.iter().enumerate() {
            let index = palette.binary_search(&colour(p)).ok()? as u8;
            packed[x * bits / 8] |= index << (8 - bits - x * bits % 8);
        }
    }
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_depth(depth);
    encoder.set_palette(
        (palette.iter())
            .flat_map(|c| c.to_be_bytes().into_iter().skip(1))
            .collect::<Vec<u8>>(),
    );
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&indices).ok()?;
    writer.finish().ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u16, h: u16, at: impl Fn(u16, u16) -> [u8; 3]) -> Surface {
        let mut pixels = Vec::new();
        for y in 0..h {
            for x in 0..w {
                pixels.extend_from_slice(&at(x, y));
                pixels.push(255);
            }
        }
        Surface {
            id: 1,
            width: w,
            height: h,
            pixels,
        }
    }

    /// A part's size and its pixels as RGB, whichever way its PNG holds them; and whether it
    /// has a palette.
    fn decoded(png: &[u8]) -> (u32, u32, Vec<u8>, bool) {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
        decoder.set_transformations(png::Transformations::EXPAND);
        let mut reader = decoder.read_info().unwrap();
        let indexed = reader.info().color_type == png::ColorType::Indexed;
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!(
            (info.color_type, info.bit_depth),
            (png::ColorType::Rgb, png::BitDepth::Eight)
        );
        buf.truncate(info.buffer_size());
        (info.width, info.height, buf, indexed)
    }

    fn decode(png: &[u8]) -> (u32, u32, Vec<u8>) {
        let (width, height, rgb, _) = decoded(png);
        (width, height, rgb)
    }

    /// A plain screen comes whole, a run of tiles a row, each PNG the picture's pixels there; a
    /// screen's edge tiles are as small as what is left of it.
    #[test]
    fn a_plain_picture_comes_exact_a_row_of_tiles_at_a_time() {
        let p = picture(200, 100, |x, y| [(x / 8) as u8, (y / 8) as u8, 7]);
        let (parts, left) = parts(&p, None, &[], usize::MAX);
        assert!(left.is_empty());
        let rects: Vec<Rect> = parts.iter().map(|(r, _)| *r).collect();
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        assert_eq!(rects, [rect(0, 0, 200, 64), rect(0, 64, 200, 36)]);
        for (r, png) in &parts {
            let (w, h, rgb) = decode(png);
            assert_eq!((w, h), (u32::from(r.width), u32::from(r.height)));
            for (i, px) in rgb.as_chunks::<3>().0.iter().enumerate() {
                let (x, y) = (r.x + (i % 200) as u16, r.y + (i / 200) as u16);
                assert_eq!(*px, [(x / 8) as u8, (y / 8) as u8, 7], "({x}, {y})");
            }
        }
    }

    /// Only the tiles the rects touch are sent, and a tile of more than 1,024 colours (a
    /// photograph's) is left to the video.
    #[test]
    fn only_what_is_asked_for_and_plain_is_sent() {
        // Noise in the second tile of the first row; plain elsewhere.
        let p = picture(256, 128, |x, y| {
            if (64..128).contains(&x) && y < 64 {
                [(x * 7 + y * 13) as u8, (x * 3 + y * 5) as u8, (x ^ y) as u8]
            } else {
                [10, 20, 30]
            }
        });
        let all: Vec<Rect> = parts(&p, None, &[], usize::MAX)
            .0
            .into_iter()
            .map(|p| p.0)
            .collect();
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        assert_eq!(
            all,
            [
                rect(0, 0, 64, 64),
                rect(128, 0, 128, 64),
                rect(0, 64, 256, 64)
            ]
        );
        // A rect inside one tile asks for that tile; one over a tile's edge for both; one off
        // the picture, or empty, for nothing.
        let asked = [
            rect(130, 70, 4, 4),
            rect(60, 100, 10, 1),
            rect(300, 0, 5, 5),
        ];
        let some: Vec<Rect> = (parts(&p, Some(&asked), &[], usize::MAX).0.into_iter())
            .map(|p| p.0)
            .collect();
        assert_eq!(some, [rect(0, 64, 192, 64)]);
        assert!(parts(&p, Some(&[]), &[], usize::MAX).0.is_empty());
        // What is to be avoided splits a run around its tiles, and is in no part.
        let avoided: Vec<Rect> = (parts(&p, None, &[rect(200, 70, 2, 2)], usize::MAX)
            .0
            .into_iter())
        .map(|p| p.0)
        .collect();
        assert_eq!(
            avoided,
            [
                rect(0, 0, 64, 64),
                rect(128, 0, 128, 64),
                rect(0, 64, 192, 64)
            ]
        );
    }

    /// A budget ends the answer after the row that reaches it, and names what is left.
    #[test]
    fn a_budget_leaves_the_rest_for_the_next_ask() {
        let p = picture(128, 256, |x, y| [(x % 16) as u8, (y % 16) as u8, 0]);
        let (first, left) = parts(&p, None, &[], 1);
        assert_eq!(first.len(), 1, "the first row alone");
        let rect = |y| Rect {
            x: 0,
            y,
            width: 128,
            height: 64,
        };
        assert_eq!(left, [rect(64), rect(128), rect(192)]);
        let (rest, none) = parts(&p, Some(&left), &[], usize::MAX);
        assert_eq!(rest.len(), 3);
        assert!(none.is_empty());
    }

    /// A part is `MAX_RUN` tiles at most, and the budget is looked at before each: a wide row
    /// comes as several, and an answer ends after the part that reaches its budget, in the
    /// middle of a row if need be.
    #[test]
    fn a_wide_row_is_several_parts_and_the_budget_ends_between_them() {
        let p = picture(1280, 128, |x, y| [(x % 16) as u8, (y % 16) as u8, 0]);
        let rect = |x, y, width| Rect {
            x,
            y,
            width,
            height: 64,
        };
        let (all, none) = parts(&p, None, &[], usize::MAX);
        let rects: Vec<Rect> = all.iter().map(|p| p.0).collect();
        assert_eq!(
            rects,
            [
                rect(0, 0, 512),
                rect(512, 0, 512),
                rect(1024, 0, 256),
                rect(0, 64, 512),
                rect(512, 64, 512),
                rect(1024, 64, 256)
            ]
        );
        assert!(none.is_empty());
        // A budget of one byte: the first part, and the rest of its row with the next row.
        let (first, left) = parts(&p, None, &[], 1);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].0, rect(0, 0, 512));
        assert_eq!(left, rects[1..]);
        // What was left comes at the next ask, part for part.
        let (rest, none) = parts(&p, Some(&left), &[], usize::MAX);
        assert_eq!(rest.iter().map(|p| p.0).collect::<Vec<_>>(), rects[1..]);
        assert!(none.is_empty());
    }

    /// A part of few colours comes with a palette, at as few bits a pixel as its colours take,
    /// and one of more as RGB: either way the pixels are the picture's, and text is smaller
    /// with a palette than as RGB.
    #[test]
    fn a_part_of_few_colours_has_a_palette_and_the_same_pixels() {
        let rect = Rect {
            x: 3,
            y: 5,
            width: 61,
            height: 20,
        };
        let pixels_of = |p: &Surface| -> Vec<u8> {
            let mut rgb = Vec::new();
            for y in rect.y..rect.y + rect.height {
                for x in rect.x..rect.x + rect.width {
                    let at = (usize::from(y) * usize::from(p.width) + usize::from(x)) * 4;
                    rgb.extend_from_slice(&p.pixels[at..at + 3]);
                }
            }
            rgb
        };
        for colours in [1u16, 2, 3, 4, 5, 16, 17, 256, 257, 1000] {
            let p = picture(80, 32, |x, y| {
                let c = (x * 7 + y * 13) % colours;
                [(c % 256) as u8, (c / 256) as u8, (c * 3 % 256) as u8]
            });
            let (width, height, rgb, indexed) = decoded(&png(&p, rect).unwrap());
            assert_eq!((width, height), (61, 20), "{colours} colours");
            assert_eq!(rgb, pixels_of(&p), "{colours} colours");
            assert_eq!(indexed, colours <= 256, "{colours} colours");
        }
        // Smoothed text: strokes in shades of two inks on a ground.
        let text = picture(512, 64, |x, y| {
            let glyph = (x / 7 * 31 + y / 13 * 17) % 11;
            let stroke = (x % 7 + glyph) % 5 < 2 && y % 13 > 2;
            let shade = ((x * 5 + y * 3) % 4) as u8 * 40;
            match (stroke, glyph % 2) {
                (true, 0) => [220 - shade, 220 - shade, 220 - shade],
                (true, _) => [90, 200 - shade, 120],
                _ => [24, 26, 30],
            }
        });
        let whole = Rect {
            x: 0,
            y: 0,
            width: 512,
            height: 64,
        };
        let with_palette = png(&text, whole).unwrap();
        let mut rgb = Vec::new();
        for p in text.pixels.as_chunks::<4>().0 {
            rgb.extend_from_slice(&p[..3]);
        }
        let mut as_rgb = Vec::new();
        let mut encoder = png::Encoder::new(&mut as_rgb, 512, 64);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::High);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&rgb).unwrap();
        writer.finish().unwrap();
        assert!(decoded(&with_palette).3);
        assert!(
            with_palette.len() < as_rgb.len(),
            "{} bytes with a palette, {} as RGB",
            with_palette.len(),
            as_rgb.len()
        );
    }
}
