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
//! - **As zstd frames** ([`Form::Zstd`], for a viewer whose client draws them): a part is then a
//!   rectangle of tiles, the one that holds the most of what is asked for at each turn (of
//!   plain tiles, at least half of them asked for), up to [`MAX_ZSTD_PIXELS`], and its pixels
//!   go as one zstd frame. A tile to be avoided is asked for by none, and may be in one. A
//!   part of more than twice what the budget has left waits for an ask that is sure the
//!   screen has stopped. A page's lines are the same
//!   glyphs again and again, lines apart: a PNG's deflate looks back 32 kB, a few rows of a
//!   run of tiles and nothing of the run above it, and zstd looks back over the whole part. The
//!   544 × 480 pixels a 480 × 360 window uncovered on a page of small coloured type were
//!   239 kB as runs of PNGs (two seconds of a 1 Mbit/s link), 70 kB as one PNG, and are 20 kB
//!   as one zstd frame.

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

/// What a part's bytes are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// A PNG of a run of tiles.
    Png,
    /// One zstd frame of a rectangle of tiles' pixels, R, G, B and 255 ([`zstd`]). A frame of
    /// more than twice what the budget has left is not sent but left for another ask; unless
    /// `sure`, and the answer's first: the screen is known to have stopped, and nothing but
    /// its parts is behind them.
    Zstd { sure: bool },
}

/// The most pixels in one part that is a zstd frame: 2 MiB of them as they are, 1024 × 512.
/// (The frame's window is the page's most, 1 MiB: [`ZSTD_WINDOW_LOG`].)
pub const MAX_ZSTD_PIXELS: usize = 1 << 19;

/// The parts of `picture` within `rects` (all of it for `None`), as PNGs of runs of tiles or as
/// zstd frames of rectangles of them (`form`), until they come to `budget` bytes; and the rects
/// not reached. No part holds a tile that `avoid` touches: what is still changing (a blinking
/// cursor, a field being typed in) is left for when it is still. Nor one that is wholly within
/// a rect of `have`: the viewer has it exact already.
pub fn parts(
    picture: &Surface,
    rects: Option<&[Rect]>,
    avoid: &[Rect],
    have: &[Rect],
    budget: usize,
    form: Form,
) -> (Vec<(Rect, Vec<u8>)>, Vec<Rect>) {
    let (w, h) = (picture.width, picture.height);
    let (across, down) = (w.div_ceil(TILE), h.div_ceil(TILE));
    // The tiles asked for.
    let mark = |grid: &mut [bool], rects: &[Rect], to: bool| {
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
                    grid[usize::from(ty) * usize::from(across) + usize::from(tx)] = to;
                }
            }
        }
    };
    let mut wanted = vec![rects.is_none(); usize::from(across) * usize::from(down)];
    mark(&mut wanted, rects.unwrap_or_default(), true);
    mark(&mut wanted, avoid, false);
    // What the viewer has: the tiles a rect of it holds whole (its parts are tiles' rects).
    for r in have {
        let (x1, y1) = (
            r.x.saturating_add(r.width).min(w),
            r.y.saturating_add(r.height).min(h),
        );
        for ty in r.y.div_ceil(TILE)..down {
            for tx in r.x.div_ceil(TILE)..across {
                let (right, bottom) = (
                    (tx * TILE).saturating_add(TILE).min(w),
                    (ty * TILE).saturating_add(TILE).min(h),
                );
                if right > x1 || bottom > y1 {
                    break;
                }
                wanted[usize::from(ty) * usize::from(across) + usize::from(tx)] = false;
            }
        }
    }
    let tile = |tx: u16, ty: u16, count: u16| Rect {
        x: tx * TILE,
        y: ty * TILE,
        width: (count * TILE).min(w - tx * TILE),
        height: TILE.min(h - ty * TILE),
    };
    let (mut out, mut left, mut bytes) = (Vec::new(), Vec::new(), 0usize);
    if let Form::Zstd { sure } = form {
        // The plain tiles asked for, as the fewest rectangles of tiles: each the rectangle
        // that holds the most of them yet, of plain tiles, at least half of them asked for,
        // and no more pixels than a part holds. What is asked for is the rects
        // access units coded, ragged at their edges and with holes where the viewer has a
        // tile already: as the runs of its rows it was six frames, none of which had the
        // others' lines to look back at (a window uncovered: 72 kB so, 20 kB as the box
        // around it). The tiles a rectangle takes in besides are exact pixels the viewer may
        // have: a few bytes each where they are more of the same page.
        let at = |tx: u16, ty: u16| usize::from(ty) * usize::from(across) + usize::from(tx);
        let mut kept: Vec<bool> = (0..down)
            .flat_map(|ty| (0..across).map(move |tx| (tx, ty)))
            .map(|(tx, ty)| wanted[at(tx, ty)] && plain(picture, tile(tx, ty, 1)))
            .collect();
        // Whether a tile may be in a part: found out when a rectangle would take it in.
        let mut usable: Vec<Option<bool>> = kept.iter().map(|k| k.then_some(true)).collect();
        let mut rectangles: Vec<Rect> = Vec::new();
        loop {
            // The box of what is left of what is asked for.
            let mut around: Option<(u16, u16, u16, u16)> = None;
            for (tx, ty) in (0..down).flat_map(|ty| (0..across).map(move |tx| (tx, ty))) {
                if kept[at(tx, ty)] {
                    let (x0, x1, y0, y1) = around.unwrap_or((tx, tx, ty, ty));
                    around = Some((x0.min(tx), x1.max(tx), y0.min(ty), y1.max(ty)));
                }
            }
            let Some((x0, x1, y0, y1)) = around else {
                break;
            };
            for (tx, ty) in (y0..=y1).flat_map(|ty| (x0..=x1).map(move |tx| (tx, ty))) {
                let u = &mut usable[at(tx, ty)];
                // (What is to be avoided may be in a rectangle, though it is asked for none:
                // a caret's tile in the middle of a page is no reason to send the page as
                // the eight rectangles around it.)
                if u.is_none() {
                    *u = Some(plain(picture, tile(tx, ty, 1)));
                }
            }
            // Counts over the box of what is left: the tiles asked for, and those of no use.
            let (bw, bh) = (usize::from(x1 - x0) + 1, usize::from(y1 - y0) + 1);
            let mut sums = vec![(0u32, 0u32); (bw + 1) * (bh + 1)];
            for j in 0..bh {
                for i in 0..bw {
                    let t = at(x0 + i as u16, y0 + j as u16);
                    let (k, u) = (u32::from(kept[t]), u32::from(usable[t] != Some(true)));
                    let (up, left, both) = (
                        sums[j * (bw + 1) + i + 1],
                        sums[(j + 1) * (bw + 1) + i],
                        sums[j * (bw + 1) + i],
                    );
                    sums[(j + 1) * (bw + 1) + i + 1] =
                        (k + up.0 + left.0 - both.0, u + up.1 + left.1 - both.1);
                }
            }
            let within = |i0: usize, j0: usize, i1: usize, j1: usize| {
                let s = |j: usize, i: usize| sums[j * (bw + 1) + i];
                let (a, b, c, d) = (s(j1 + 1, i1 + 1), s(j0, i1 + 1), s(j1 + 1, i0), s(j0, i0));
                (a.0 + d.0 - b.0 - c.0, a.1 + d.1 - b.1 - c.1)
            };
            // (asked for, pixels, the rectangle): the most asked for, then the fewest pixels.
            let mut best: Option<(u32, usize, Rect)> = None;
            for j0 in 0..bh {
                for i0 in 0..bw {
                    for j1 in j0..bh {
                        for i1 in i0..bw {
                            let (asked, useless) = within(i0, j0, i1, j1);
                            let tiles = ((i1 - i0 + 1) * (j1 - j0 + 1)) as u32;
                            if useless > 0 || asked * 2 < tiles {
                                continue;
                            }
                            let (x, y) = ((x0 + i0 as u16) * TILE, (y0 + j0 as u16) * TILE);
                            let rect = Rect {
                                x,
                                y,
                                width: ((x0 + i1 as u16 + 1) * TILE).min(w) - x,
                                height: ((y0 + j1 as u16 + 1) * TILE).min(h) - y,
                            };
                            let pixels = usize::from(rect.width) * usize::from(rect.height);
                            let better = best.is_none_or(|(most, least, _)| {
                                asked > most || (asked == most && pixels < least)
                            });
                            if pixels <= MAX_ZSTD_PIXELS && better {
                                best = Some((asked, pixels, rect));
                            }
                        }
                    }
                }
            }
            // (A tile asked for is a rectangle by itself.)
            let Some((_, _, rect)) = best else { break };
            for ty in rect.y / TILE..(rect.y + rect.height).div_ceil(TILE) {
                for tx in rect.x / TILE..(rect.x + rect.width).div_ceil(TILE) {
                    (kept[at(tx, ty)], usable[at(tx, ty)]) = (false, Some(false));
                }
            }
            rectangles.push(rect);
        }
        // A part of more than twice what the budget has left is left for another ask, unless
        // the ask is sure and it is the first: a rectangle is as large as what is asked for,
        // and what is asked for by mistake (a video's frame of few colours, in a gap of its
        // pictures on a link that queues, which looked like its end) was one part of 60 kB in
        // front of the video on a 1 Mbit/s link, where a budget of 12 kB had been asked; the
        // gap that made was taken for the video's end again. (It isn't halved: a page's
        // halves are each most of what the page is, its lines being one another's.)
        let mut coder = None;
        for rect in rectangles {
            if bytes >= budget {
                left.push(rect);
                continue;
            }
            let Some(frame) = zstd(&mut coder, picture, rect) else {
                continue;
            };
            let first = sure && out.is_empty();
            if !first && frame.len() > (budget - bytes).saturating_mul(2) {
                left.push(rect);
                continue;
            }
            bytes += frame.len();
            out.push((rect, frame));
        }
        return (out, left);
    }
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

/// A zstd frame's level: its default.
const ZSTD_LEVEL: i32 = 3;
/// And its window, 1 MiB: the most a page's decoder gives a frame (`zstd-raw`'s rule), and
/// 128 rows of text back in a part 1,280 pixels wide.
const ZSTD_WINDOW_LOG: u32 = 20;

/// The rect of the picture as one zstd frame of its pixels, R, G, B and 255, rows top to
/// bottom: what the display stream's `zstd-raw` payload is, which a page decodes already. The
/// frame states its content's size.
pub(crate) fn zstd(
    coder: &mut Option<zstd::bulk::Compressor<'static>>,
    picture: &Surface,
    rect: Rect,
) -> Option<Vec<u8>> {
    use zstd::zstd_safe::CParameter;
    if coder.is_none() {
        let mut new = zstd::bulk::Compressor::new(ZSTD_LEVEL).ok()?;
        new.set_parameter(CParameter::WindowLog(ZSTD_WINDOW_LOG))
            .ok()?;
        *coder = Some(new);
    }
    let stride = usize::from(picture.width) * 4;
    let mut pixels = Vec::with_capacity(usize::from(rect.width) * usize::from(rect.height) * 4);
    for y in rect.y..rect.y + rect.height {
        pixels.extend_from_slice(
            &picture.pixels[usize::from(y) * stride + usize::from(rect.x) * 4..]
                [..usize::from(rect.width) * 4],
        );
    }
    // (The model's pixels are opaque: their fourth byte is 255 already.)
    coder.as_mut()?.compress(&pixels).ok()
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
        let (parts, left) = parts(&p, None, &[], &[], usize::MAX, Form::Png);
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
        let all: Vec<Rect> = parts(&p, None, &[], &[], usize::MAX, Form::Png)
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
        let some: Vec<Rect> = (parts(&p, Some(&asked), &[], &[], usize::MAX, Form::Png)
            .0
            .into_iter())
        .map(|p| p.0)
        .collect();
        assert_eq!(some, [rect(0, 64, 192, 64)]);
        assert!(
            parts(&p, Some(&[]), &[], &[], usize::MAX, Form::Png)
                .0
                .is_empty()
        );
        // What is to be avoided splits a run around its tiles, and is in no part.
        let avoided: Vec<Rect> =
            (parts(&p, None, &[rect(200, 70, 2, 2)], &[], usize::MAX, Form::Png)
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
        let (first, left) = parts(&p, None, &[], &[], 1, Form::Png);
        assert_eq!(first.len(), 1, "the first row alone");
        let rect = |y| Rect {
            x: 0,
            y,
            width: 128,
            height: 64,
        };
        assert_eq!(left, [rect(64), rect(128), rect(192)]);
        let (rest, none) = parts(&p, Some(&left), &[], &[], usize::MAX, Form::Png);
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
        let (all, none) = parts(&p, None, &[], &[], usize::MAX, Form::Png);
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
        let (first, left) = parts(&p, None, &[], &[], 1, Form::Png);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].0, rect(0, 0, 512));
        assert_eq!(left, rects[1..]);
        // What was left comes at the next ask, part for part.
        let (rest, none) = parts(&p, Some(&left), &[], &[], usize::MAX, Form::Png);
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

    /// A frame's content, checked as a page checks a `zstd-raw` payload: one frame that states
    /// its content's size and asks for no window over 1 MiB.
    fn unzstd(frame: &[u8], rect: Rect) -> Vec<u8> {
        let size = usize::from(rect.width) * usize::from(rect.height) * 4;
        assert_eq!(frame[..4], [0x28, 0xb5, 0x2f, 0xfd]);
        assert_eq!(
            zstd::zstd_safe::get_frame_content_size(frame).unwrap(),
            Some(size as u64)
        );
        // A frame with a window descriptor states a window; one without (a single segment)
        // has its content for one.
        let single = frame[4] & 0x20 != 0;
        if !single {
            let wd = u32::from(frame[5]);
            let base = 1u64 << (10 + (wd >> 3));
            assert!(base + base / 8 * u64::from(wd & 7) <= 1 << 20, "{wd:#x}");
        } else {
            assert!(size <= 1 << 20);
        }
        let pixels = zstd::bulk::decompress(frame, size).unwrap();
        assert_eq!(pixels.len(), size);
        pixels
    }

    /// As zstd frames, the tiles asked for are one part where they are a rectangle, and its
    /// content is the picture's pixels there, R, G, B and 255; a tile avoided or not plain is
    /// in none, and what is around it comes as the largest rectangles there are.
    #[test]
    fn as_zstd_a_part_is_a_rectangle_of_tiles_and_its_pixels_are_the_pictures() {
        let p = picture(300, 200, |x, y| [(x / 8) as u8, (y / 8) as u8, 7]);
        let (parts, left) = parts(&p, None, &[], &[], usize::MAX, Form::Zstd { sure: true });
        assert!(left.is_empty());
        assert_eq!(
            parts.iter().map(|p| p.0).collect::<Vec<_>>(),
            [Rect {
                x: 0,
                y: 0,
                width: 300,
                height: 200
            }]
        );
        let pixels = unzstd(&parts[0].1, parts[0].0);
        assert_eq!(pixels, p.pixels);
        // A tile avoided in the second row: the rows over and under it are whole, its own row
        // is the runs beside it.
        let avoid = [Rect {
            x: 70,
            y: 70,
            width: 2,
            height: 2,
        }];
        let (parts, left) =
            super::parts(&p, None, &avoid, &[], usize::MAX, Form::Zstd { sure: true });
        assert!(left.is_empty());
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        // The tile avoided is asked for by no part, and is in the one part there is: the
        // picture whole.
        assert_eq!(
            parts.iter().map(|p| p.0).collect::<Vec<_>>(),
            [rect(0, 0, 300, 200)]
        );
        for (r, frame) in &parts {
            let pixels = unzstd(frame, *r);
            for (i, px) in pixels.as_chunks::<4>().0.iter().enumerate() {
                let (x, y) = (
                    r.x + (i % usize::from(r.width)) as u16,
                    r.y + (i / usize::from(r.width)) as u16,
                );
                assert_eq!(*px, [(x / 8) as u8, (y / 8) as u8, 7, 255], "({x}, {y})");
            }
        }
        // Only what is asked for; a photograph's tile is left to the video.
        let noisy = picture(256, 128, |x, y| {
            if (64..128).contains(&x) && y < 64 {
                let v = u32::from(x) * 7919 + u32::from(y) * 104_729;
                [
                    (v % 251) as u8,
                    (v / 251 % 241) as u8,
                    (v / 60491 % 239) as u8,
                ]
            } else {
                [10, 20, 30]
            }
        });
        let all: Vec<Rect> = (super::parts(
            &noisy,
            None,
            &[],
            &[],
            usize::MAX,
            Form::Zstd { sure: true },
        )
        .0
        .iter())
        .map(|p| p.0)
        .collect();
        assert_eq!(
            all,
            [
                rect(128, 0, 128, 128),
                rect(0, 0, 64, 128),
                rect(64, 64, 64, 64)
            ]
        );
        let asked = [rect(130, 70, 4, 4)];
        let some: Vec<Rect> = (super::parts(
            &noisy,
            Some(&asked),
            &[],
            &[],
            usize::MAX,
            Form::Zstd { sure: true },
        )
        .0
        .iter())
        .map(|p| p.0)
        .collect();
        assert_eq!(some, [rect(128, 64, 64, 64)]);
    }

    /// The budget is looked at before each zstd part, as before each PNG; and no part is over
    /// [`MAX_ZSTD_PIXELS`]: a taller rectangle is two.
    #[test]
    fn as_zstd_the_budget_leaves_whole_rectangles_and_a_part_has_a_most() {
        let p = picture(1280, 800, |x, y| [(x / 8) as u8, (y / 8) as u8, 7]);
        let (all, none) = parts(&p, None, &[], &[], usize::MAX, Form::Zstd { sure: true });
        assert!(none.is_empty());
        let rects: Vec<Rect> = all.iter().map(|p| p.0).collect();
        // The most tiles in a part's pixels (17 across and 8 down, the screen's last row of
        // tiles being 32 high), then the most of what is left.
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        assert_eq!(
            rects,
            [
                rect(0, 320, 1088, 480),
                rect(0, 0, 1280, 320),
                rect(1088, 320, 192, 480)
            ]
        );
        let (first, left) = parts(&p, None, &[], &[], 1, Form::Zstd { sure: true });
        assert_eq!(first.iter().map(|p| p.0).collect::<Vec<_>>(), rects[..1]);
        assert_eq!(left, rects[1..]);
        // What was left, asked for again, comes whole: every pixel of it is in a part (laid
        // out anew, as the largest rectangles of what is asked for now).
        let (rest, none) = parts(
            &p,
            Some(&left),
            &[],
            &[],
            usize::MAX,
            Form::Zstd { sure: true },
        );
        assert!(none.is_empty());
        let within = |r: &Rect, x: u16, y: u16| {
            (r.x..r.x + r.width).contains(&x) && (r.y..r.y + r.height).contains(&y)
        };
        for l in &left {
            for (x, y) in [(l.x, l.y), (l.x + l.width - 1, l.y + l.height - 1)] {
                assert!(rest.iter().any(|p| within(&p.0, x, y)), "({x}, {y})");
            }
        }
    }

    /// A page of smoothed type whose lines come again lines apart is far smaller as one zstd
    /// frame than as PNGs of runs of tiles: a PNG looks back 32 kB, zstd over the whole part.
    #[test]
    fn a_page_of_type_is_smaller_as_one_zstd_frame_than_as_runs_of_pngs() {
        // Glyphs 7 × 13 in shades of eight inks, a line's text coming again eight lines down.
        let page = picture(544, 480, |x, y| {
            let (col, line) = (u32::from(x / 7), u32::from(y / 16));
            let glyph = (col * 31 + (line % 8) * 17 + col * col) % 23;
            let (gx, gy) = (u32::from(x % 7), u32::from(y % 16));
            let stroke = gy > 2 && gy < 14 && (gx * 3 + gy * 5 + glyph * 7) % 11 < 4;
            let shade = ((gx * 5 + gy * 3 + glyph) % 6) as u8 * 24;
            let ink = (line % 8) as u8;
            match stroke {
                true => [200 - shade + ink, 220 - shade, 90 + ink * 20 - shade / 2],
                false => [0, 0, 0],
            }
        });
        let pngs = parts(&page, None, &[], &[], usize::MAX, Form::Png).0;
        let frames = parts(&page, None, &[], &[], usize::MAX, Form::Zstd { sure: true }).0;
        let bytes = |parts: &[(Rect, Vec<u8>)]| parts.iter().map(|p| p.1.len()).sum::<usize>();
        assert_eq!(frames.len(), 1);
        assert_eq!(unzstd(&frames[0].1, frames[0].0), page.pixels);
        assert!(
            bytes(&frames) * 2 < bytes(&pngs),
            "{} bytes as zstd, {} as PNGs",
            bytes(&frames),
            bytes(&pngs)
        );
    }

    /// A tile the viewer has whole is in no part and isn't left; one it has part of is sent.
    #[test]
    fn what_the_viewer_has_is_in_no_part() {
        let p = picture(300, 200, |x, y| [(x / 8) as u8, (y / 8) as u8, 7]);
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        // It has the first two rows of tiles but for the last, narrow column's second row
        // (236 wide: three tiles and most of a fourth), and a rect that holds no tile whole.
        let have = [
            rect(0, 0, 300, 64),
            rect(0, 64, 236, 64),
            rect(10, 130, 100, 60),
        ];
        // As PNGs, a row of tiles' runs each.
        let (parts, left) = parts(&p, None, &[], &have, usize::MAX, Form::Png);
        assert!(left.is_empty());
        assert_eq!(
            parts.iter().map(|p| p.0).collect::<Vec<_>>(),
            [
                rect(192, 64, 108, 64),
                rect(0, 128, 300, 64),
                rect(0, 192, 300, 8)
            ]
        );
        // And with a budget spent at once, what it has is not among what is left.
        let (first, left) = super::parts(&p, None, &[], &have, 1, Form::Png);
        assert_eq!(first.len(), 1);
        assert_eq!(left, [rect(0, 128, 300, 64), rect(0, 192, 300, 8)]);
        // As zstd, where what it has is no part of a box: the first row's tiles are its own.
        let have = [rect(0, 0, 300, 64), rect(0, 128, 300, 72)];
        let asked = [
            rect(0, 0, 300, 64),
            rect(128, 64, 64, 64),
            rect(0, 128, 300, 72),
        ];
        let (parts, left) = super::parts(
            &p,
            Some(&asked),
            &[],
            &have,
            usize::MAX,
            Form::Zstd { sure: true },
        );
        assert!(left.is_empty());
        assert_eq!(
            parts.iter().map(|p| p.0).collect::<Vec<_>>(),
            [rect(128, 64, 64, 64)]
        );
    }

    /// What is asked for is ragged (the rects access units coded, less a tile the viewer
    /// has): as zstd it comes as the box around it, one part, where at least half the box is
    /// asked for and all of it is plain and left alone; else as the largest such rectangles.
    #[test]
    fn as_zstd_what_is_asked_for_comes_as_its_box_where_it_is_most_of_it() {
        let p = picture(640, 384, |x, y| [(x / 8) as u8, (y / 8) as u8, 7]);
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        // Three rows of tiles, the middle one a tile longer, and a tile of the first the
        // viewer has: nine tiles of a box of twelve.
        let asked = [
            rect(64, 64, 192, 64),
            rect(64, 128, 256, 64),
            rect(64, 192, 192, 64),
        ];
        let have = [rect(128, 64, 64, 64)];
        let (parts, left) = parts(
            &p,
            Some(&asked),
            &[],
            &have,
            usize::MAX,
            Form::Zstd { sure: true },
        );
        assert!(left.is_empty());
        assert_eq!(
            parts.iter().map(|p| p.0).collect::<Vec<_>>(),
            [rect(64, 64, 256, 192)]
        );
        let pixels = unzstd(&parts[0].1, parts[0].0);
        for (i, px) in pixels.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (64 + (i % 256) as u16, 64 + (i / 256) as u16);
            assert_eq!(*px, [(x / 8) as u8, (y / 8) as u8, 7, 255], "({x}, {y})");
        }
        // A tile of the box that is to be avoided is asked for by none, and the box takes it
        // in as it takes in the tile the viewer has. By itself it is no part.
        let avoid = [rect(300, 70, 2, 2)];
        let boxed: Vec<Rect> = (super::parts(
            &p,
            Some(&asked),
            &avoid,
            &have,
            usize::MAX,
            Form::Zstd { sure: true },
        )
        .0
        .iter())
        .map(|p| p.0)
        .collect();
        assert_eq!(boxed, [rect(64, 64, 256, 192)]);
        let alone = [rect(256, 64, 64, 64)];
        assert!(
            (super::parts(
                &p,
                Some(&alone),
                &avoid,
                &[],
                usize::MAX,
                Form::Zstd { sure: true }
            )
            .0)
                .is_empty()
        );
        // Two tiles at the ends of a row: the box would be mostly what wasn't asked for.
        let apart = [rect(0, 0, 64, 64), rect(576, 0, 64, 64)];
        let two: Vec<Rect> = (super::parts(
            &p,
            Some(&apart),
            &[],
            &[],
            usize::MAX,
            Form::Zstd { sure: true },
        )
        .0
        .iter())
        .map(|p| p.0)
        .collect();
        assert_eq!(two, apart);
    }

    /// A part of more than twice what the budget has left is left for another ask, unless
    /// the ask is sure the screen has stopped and the part is its first; with no budget, or
    /// one it is within twice of, it comes.
    #[test]
    fn as_zstd_a_part_far_over_the_budget_waits_for_an_ask_that_is_sure() {
        // Noise of sixteen colours: about half a byte a pixel packed, and plain.
        let p = picture(256, 512, |x, y| {
            let mut v =
                (u32::from(x)).wrapping_mul(0x9E37_79B1) ^ (u32::from(y)).wrapping_mul(0x85EB_CA6B);
            v ^= v >> 15;
            v = v.wrapping_mul(0x2C1B_3C6D);
            v ^= v >> 12;
            [(v % 16 * 16) as u8, 40, 200]
        });
        let whole = Rect {
            x: 0,
            y: 0,
            width: 256,
            height: 512,
        };
        let unsure = Form::Zstd { sure: false };
        let all = parts(&p, None, &[], &[], usize::MAX, unsure).0;
        assert_eq!(all.iter().map(|p| p.0).collect::<Vec<_>>(), [whole]);
        let size = all[0].1.len();
        assert!(size > 16_000, "{size} bytes");
        // A budget of an eighth of it: nothing is sent, and it is left, whole.
        let (none, left) = parts(&p, None, &[], &[], size / 8, unsure);
        assert!(none.is_empty());
        assert_eq!(left, [whole]);
        // Within twice the budget, it comes; and whatever the budget, when the ask is sure.
        let (one, left) = parts(&p, None, &[], &[], size * 2 / 3, unsure);
        assert_eq!((one.len(), left.len()), (1, 0));
        let (one, left) = parts(&p, None, &[], &[], size / 8, Form::Zstd { sure: true });
        assert_eq!((one.len(), left.len()), (1, 0));
        assert_eq!(unzstd(&one[0].1, whole), p.pixels);
    }
}
