//! An agent's observation of the picture: the region cropped, scaled into
//! the box by area, the pointer's arrow drawn in, encoded as PNG, and left out when the picture
//! hasn't changed.
//!
//! **Lossy images:** a PNG over the request's `max_bytes` is made a JPEG by the stills' encoder
//! ([`crate::jpeg`]), at each of [`JPEG_QUALITIES`] in turn until one fits; only an
//! image over the cap at the last of them too is left out.
//!
//! The work is bounded: one observation at a time (the edge's loop answers each before the next),
//! the region clamped to the picture, the image at most [`MAX_OBSERVE_BYTES`], and at most one PNG
//! and three JPEGs made for it.

use salsa_ipc::frame::{
    Image, ImageFormat, MAX_BLANKS, MAX_OBSERVE_BYTES, Observation, ObserveRequest, Omitted, fit,
    to_image,
};
use salsa_ipc::picture::Rect;

use crate::model::Surface;

/// The arrow, 12 × 19 from its tip at the top left: `B` black outline, `W` white fill.
const ARROW: [&str; 19] = [
    "B",
    "BB",
    "BWB",
    "BWWB",
    "BWWWB",
    "BWWWWB",
    "BWWWWWB",
    "BWWWWWWB",
    "BWWWWWWWB",
    "BWWWWWWWWB",
    "BWWWWWWWWWB",
    "BWWWWWWBBBBB",
    "BWWWBWWB",
    "BWWBBWWB",
    "BWB BWWB",
    "BB   BWWB",
    "B    BWWB",
    "      BWWB",
    "       BB",
];

/// The JPEG qualities an image over `max_bytes` as a PNG is tried at, in turn: the stills' first,
/// then lower ones, the last still legible for a screen's larger text.
pub const JPEG_QUALITIES: [u8; 3] = [crate::still::QUALITY, 50, 25];

/// The arrow's size.
pub const ARROW_WIDTH: u32 = 12;
pub const ARROW_HEIGHT: u32 = 19;

/// Observes `picture`, the newest composed frame `frame`, composed `age_ms` ago. `None` before
/// there is a picture: the answer then has a 0 × 0 picture and no image.
pub fn observe(
    picture: Option<&Surface>,
    frame: u64,
    age_ms: u32,
    request: &ObserveRequest,
) -> Observation {
    let mut answer = Observation {
        id: request.id,
        frame,
        width: 0,
        height: 0,
        region: None,
        age_ms,
        image: None,
        omitted: None,
        tiles: Vec::new(),
        cells: Vec::new(),
        inks: Vec::new(),
    };
    let Some(picture) = picture.filter(|p| p.width > 0 && p.height > 0) else {
        return answer;
    };
    answer.width = picture.width;
    answer.height = picture.height;
    answer.region = request
        .region
        .map(|r| clamp(r, picture.width, picture.height));
    if request.unless_frame == Some(frame) {
        answer.omitted = Some(Omitted::Unchanged);
        return answer;
    }
    let area = answer.region.unwrap_or_else(|| picture.rect());
    let (width, height) = fit(
        area.width.into(),
        area.height.into(),
        request.box_width.max(1).into(),
        request.box_height.max(1).into(),
    );
    let mut rgb = scale(picture, area, width, height);
    for &b in request.blank.iter().take(MAX_BLANKS) {
        paint_blank(&mut rgb, area, width, height, b);
    }
    // What a type_secret drew, wherever it is now ([`crate::ink::boxes`]).
    answer.inks = crate::ink::boxes(picture, &request.inks);
    for &b in &answer.inks {
        paint_blank(&mut rgb, area, width, height, b);
    }
    if let Some((cx, cy)) = request.cursor {
        let (cx, cy) = (u32::from(cx), u32::from(cy));
        let inside =
            cx >= area.x.into() && cx < area.right() && cy >= area.y.into() && cy < area.bottom();
        if inside {
            let tip_x = to_image(cx - u32::from(area.x), area.width.into(), width);
            let tip_y = to_image(cy - u32::from(area.y), area.height.into(), height);
            draw_arrow(&mut rgb, width, height, tip_x, tip_y);
        }
    }
    let max = request.max_bytes.min(MAX_OBSERVE_BYTES) as usize;
    let (width, height) = (width as u16, height as u16);
    let png = encode_png(&rgb, width.into(), height.into());
    let image = if png.len() <= max {
        Some((ImageFormat::Png, png))
    } else {
        JPEG_QUALITIES.iter().find_map(|&quality| {
            crate::jpeg::encode(&rgb, width, height, quality)
                .filter(|jpeg| jpeg.len() <= max)
                .map(|jpeg| (ImageFormat::Jpeg, jpeg))
        })
    };
    match image {
        Some((format, data)) => {
            answer.image = Some(Image {
                width,
                height,
                format,
                data,
            });
        }
        None => answer.omitted = Some(Omitted::MaxBytes),
    }
    answer
}

/// A blank's colour: a flat dark grey, which no field's dots or text survive.
pub const BLANK_RGB: [u8; 3] = [0x40, 0x40, 0x40];

/// Paints `blank` (picture pixels) over the `width` × `height` image of `area`: every image pixel
/// that covers any of its picture pixels, so that none of them shows through the scaling.
fn paint_blank(rgb: &mut [u8], area: Rect, width: u32, height: u32, blank: Rect) {
    let (ax, ay) = (u32::from(area.x), u32::from(area.y));
    let (aw, ah) = (u32::from(area.width), u32::from(area.height));
    let x0 = u32::from(blank.x).max(ax);
    let y0 = u32::from(blank.y).max(ay);
    let x1 = (u32::from(blank.x) + u32::from(blank.width)).min(ax + aw);
    let y1 = (u32::from(blank.y) + u32::from(blank.height)).min(ay + ah);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    // Output pixel i covers source pixels [i·aw/width, (i+1)·aw/width): the first that touches
    // source s0 is ⌊s0·width/aw⌋, the last that touches s1 - 1 is ⌈s1·width/aw⌉ - 1.
    let (u64w, u64h) = (u64::from(width), u64::from(height));
    let first = |s: u32, len: u32, out: u64| (u64::from(s) * out / u64::from(len)) as u32;
    let end = |s: u32, len: u32, out: u64| (u64::from(s) * out).div_ceil(u64::from(len)) as u32;
    let (ix0, ix1) = (first(x0 - ax, aw, u64w), end(x1 - ax, aw, u64w).min(width));
    let (iy0, iy1) = (first(y0 - ay, ah, u64h), end(y1 - ay, ah, u64h).min(height));
    for y in iy0..iy1 {
        let row = (y * width) as usize * 3;
        for x in ix0..ix1 {
            let at = row + x as usize * 3;
            rgb[at..at + 3].copy_from_slice(&BLANK_RGB);
        }
    }
}

/// `picture`'s RGBA pixels into `out`, with each of `rects` (picture pixels) painted over in
/// [`BLANK_RGB`]: the video's pictures of what the agent's screens greyed (`salsa replay`'s, and
/// the audit track's).
pub fn grey(out: &mut Vec<u8>, picture: &Surface, rects: impl IntoIterator<Item = Rect>) {
    out.clear();
    out.extend_from_slice(&picture.pixels);
    let (w, h) = (usize::from(picture.width), usize::from(picture.height));
    for r in rects {
        let (x0, y0) = (usize::from(r.x).min(w), usize::from(r.y).min(h));
        let x1 = (usize::from(r.x) + usize::from(r.width)).min(w);
        let y1 = (usize::from(r.y) + usize::from(r.height)).min(h);
        for row in out.chunks_exact_mut(w * 4).take(y1).skip(y0) {
            for px in row[x0 * 4..x1 * 4].as_chunks_mut::<4>().0 {
                px[..3].copy_from_slice(&BLANK_RGB);
            }
        }
    }
}

/// A region clamped to a `width` × `height` picture: at least one pixel, within it.
pub fn clamp(region: Rect, width: u16, height: u16) -> Rect {
    let x = region.x.min(width - 1);
    let y = region.y.min(height - 1);
    Rect {
        x,
        y,
        width: region.width.clamp(1, width - x),
        height: region.height.clamp(1, height - y),
    }
}

/// For each of `out` output pixels on an axis of `len` source pixels starting at `start`: the
/// source pixels it covers and their integer weights, which sum to `len` for each. On a common
/// scale of `len · out`, source pixel s spans [s·out, (s+1)·out) and output pixel i spans
/// [i·len, (i+1)·len).
fn weights(start: u32, len: u32, out: u32) -> Vec<Vec<(u32, u32)>> {
    (0..out)
        .map(|i| {
            let (a, b) = (i * len, (i + 1) * len);
            let (first, last) = (a / out, (b - 1) / out);
            (first..=last)
                .map(|s| {
                    let w = b.min((s + 1) * out) - a.max(s * out);
                    (start + s, w)
                })
                .filter(|&(_, w)| w > 0)
                .collect()
        })
        .collect()
}

/// The area's pixels scaled to `width` × `height` by area, as RGB rows: each pixel is the
/// area-weighted mean of the picture pixels it covers, rounded to the nearest integer. At scale 1
/// the pixels are copied.
pub(crate) fn scale(picture: &Surface, area: Rect, width: u32, height: u32) -> Vec<u8> {
    let stride = usize::from(picture.width) * 4;
    let (aw, ah) = (u32::from(area.width), u32::from(area.height));
    let mut out = Vec::with_capacity(width as usize * height as usize * 3);
    if (aw, ah) == (width, height) {
        for y in area.y..area.y + area.height {
            let row = usize::from(y) * stride + usize::from(area.x) * 4;
            let row = &picture.pixels[row..row + usize::from(area.width) * 4];
            out.extend(
                row.as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|px| [px[0], px[1], px[2]]),
            );
        }
        return out;
    }
    let columns = weights(area.x.into(), aw, width);
    let rows = weights(area.y.into(), ah, height);
    // Each source row, summed across: per output column and channel, Σ w·c, out of `aw`. A
    // source row that two output rows share (an output row's last, the next one's first) is
    // summed once: `across` still holds it.
    let mut across: Vec<u32> = vec![0; width as usize * 3];
    let mut across_row = None;
    let mut sums: Vec<u64> = vec![0; width as usize * 3];
    let total = u64::from(aw) * u64::from(ah);
    for taps in &rows {
        sums.fill(0);
        for &(sy, wy) in taps {
            if across_row != Some(sy) {
                let row = &picture.pixels[sy as usize * stride..(sy as usize + 1) * stride];
                for (i, cols) in columns.iter().enumerate() {
                    let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
                    for &(sx, wx) in cols {
                        let px = &row[sx as usize * 4..sx as usize * 4 + 3];
                        r += wx * u32::from(px[0]);
                        g += wx * u32::from(px[1]);
                        b += wx * u32::from(px[2]);
                    }
                    across[i * 3..i * 3 + 3].copy_from_slice(&[r, g, b]);
                }
                across_row = Some(sy);
            }
            for (sum, a) in sums.iter_mut().zip(&across) {
                *sum += u64::from(wy) * u64::from(*a);
            }
        }
        out.extend(sums.iter().map(|&s| ((2 * s + total) / (2 * total)) as u8));
    }
    out
}

/// Draws the arrow with its tip at (`x`, `y`), clipped to the image.
fn draw_arrow(rgb: &mut [u8], width: u32, height: u32, x: u32, y: u32) {
    for (dy, line) in ARROW.iter().enumerate() {
        for (dx, c) in line.bytes().enumerate() {
            let colour = match c {
                b'B' => 0,
                b'W' => 255,
                _ => continue,
            };
            let (px, py) = (x + dx as u32, y + dy as u32);
            if px < width && py < height {
                let at = (py as usize * width as usize + px as usize) * 3;
                rgb[at..at + 3].fill(colour);
            }
        }
    }
}

/// RGB rows as an 8-bit RGB PNG, not interlaced.
fn encode_png(rgb: &[u8], width: u32, height: u32) -> Vec<u8> {
    let mut data = Vec::new();
    let mut encoder = png::Encoder::new(&mut data, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    // Writing to memory with a known size and length can't fail.
    let mut writer = encoder.write_header().expect("a PNG header in memory");
    writer.write_image_data(rgb).expect("PNG data in memory");
    writer.finish().expect("a PNG in memory");
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `width` × `height` picture of `tile`-pixel tiles, each its own colour.
    fn tiles(width: u16, height: u16, tile: u16) -> Surface {
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                pixels.extend(tile_colour(x / tile, y / tile));
                pixels.push(255);
            }
        }
        Surface {
            id: 0,
            width,
            height,
            pixels,
        }
    }

    fn tile_colour(tx: u16, ty: u16) -> [u8; 3] {
        [
            (tx * 37 % 256) as u8,
            (ty * 59 % 256) as u8,
            ((tx + ty) * 23 % 256) as u8,
        ]
    }

    fn request(region: Option<Rect>, bw: u16, bh: u16) -> ObserveRequest {
        ObserveRequest {
            id: 7,
            region,
            box_width: bw,
            box_height: bh,
            cursor: None,
            max_bytes: MAX_OBSERVE_BYTES,
            unless_frame: None,
            blank: Vec::new(),
            inks: Vec::new(),
        }
    }

    /// A field a secret was typed into is painted over in the
    /// image, at full size and scaled, in a region that cuts it, and nowhere else; pixels beside
    /// it are untouched.
    #[test]
    fn observe_blanks_the_fields_it_is_given() {
        let picture = tiles(400, 200, 20);
        let field = Rect {
            x: 101,
            y: 43,
            width: 37,
            height: 11,
        };
        let pixel = |rgb: &[u8], w: u32, x: u32, y: u32| {
            let at = (y * w + x) as usize * 3;
            [rgb[at], rgb[at + 1], rgb[at + 2]]
        };
        // At full size: exactly the field.
        let mut r = request(None, 400, 200);
        r.blank = vec![field];
        let (w, _, rgb) = decode(observe(Some(&picture), 1, 0, &r).image.as_ref().unwrap());
        for y in 0..200 {
            for x in 0..400 {
                let inside = (101..138).contains(&x) && (43..54).contains(&y);
                let want = if inside {
                    BLANK_RGB
                } else {
                    tile_colour((x / 20) as u16, (y / 20) as u16)
                };
                assert_eq!(pixel(&rgb, w, x, y), want, "{x},{y}");
            }
        }
        // Scaled to a quarter: every image pixel that covers a field pixel, and no other.
        let mut r = request(None, 100, 50);
        r.blank = vec![field];
        let (w, h, rgb) = decode(observe(Some(&picture), 1, 0, &r).image.as_ref().unwrap());
        assert_eq!((w, h), (100, 50));
        for y in 0..h {
            for x in 0..w {
                let covers = (x * 4 + 4 > 101 && x * 4 < 138) && (y * 4 + 4 > 43 && y * 4 < 54);
                assert_eq!(pixel(&rgb, w, x, y) == BLANK_RGB, covers, "{x},{y}");
            }
        }
        // A region that cuts the field: its part in the region; and one beside it: nothing.
        let mut r = request(
            Some(Rect {
                x: 120,
                y: 40,
                width: 100,
                height: 100,
            }),
            100,
            100,
        );
        r.blank = vec![field];
        let (w, _, rgb) = decode(observe(Some(&picture), 1, 0, &r).image.as_ref().unwrap());
        assert_eq!(pixel(&rgb, w, 0, 3), BLANK_RGB);
        assert_eq!(pixel(&rgb, w, 17, 13), BLANK_RGB);
        assert_ne!(pixel(&rgb, w, 18, 13), BLANK_RGB);
        assert_ne!(pixel(&rgb, w, 17, 14), BLANK_RGB);
        r.region = Some(Rect {
            x: 200,
            y: 100,
            width: 100,
            height: 100,
        });
        let (_, _, rgb) = decode(observe(Some(&picture), 1, 0, &r).image.as_ref().unwrap());
        assert!(rgb.chunks(3).all(|px| px != BLANK_RGB));
    }

    /// The PNG decoded: (width, height, RGB rows).
    fn decode(png: &Image) -> (u32, u32, Vec<u8>) {
        let decoder = png::Decoder::new(std::io::Cursor::new(&png.data));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!(info.color_type, png::ColorType::Rgb);
        assert_eq!(info.bit_depth, png::BitDepth::Eight);
        buf.truncate(info.buffer_size());
        (info.width, info.height, buf)
    }

    fn at(rgb: &[u8], width: u32, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * width + x) * 3) as usize;
        [rgb[i], rgb[i + 1], rgb[i + 2]]
    }

    #[test]
    fn observe_scales_by_area_and_crops_regions() {
        let picture = tiles(1920, 1080, 120);
        let o = observe(Some(&picture), 57, 12, &request(None, 1366, 768));
        assert_eq!(
            (o.id, o.frame, o.width, o.height, o.age_ms),
            (7, 57, 1920, 1080, 12)
        );
        assert_eq!((o.region, o.omitted), (None, None));
        let png = o.image.as_ref().unwrap();
        assert_eq!((png.width, png.height), (1365, 768));
        let (w, h, rgb) = decode(png);
        assert_eq!((w, h), (1365, 768));
        // Each tile keeps its colour at its centre.
        for ty in 0..9u16 {
            for tx in 0..16u16 {
                let (cx, cy) = (u32::from(tx) * 120 + 60, u32::from(ty) * 120 + 60);
                let (ix, iy) = (to_image(cx, 1920, w), to_image(cy, 1080, h));
                assert_eq!(at(&rgb, w, ix, iy), tile_colour(tx, ty), "tile {tx},{ty}");
            }
        }
        // A uniform picture keeps its colour everywhere.
        let mut grey = tiles(1000, 700, 2000);
        for px in grey.pixels.as_chunks_mut::<4>().0 {
            px[..3].copy_from_slice(&[13, 200, 77]);
        }
        let o = observe(Some(&grey), 1, 0, &request(None, 333, 333));
        let (w, h, rgb) = decode(o.image.as_ref().unwrap());
        assert_eq!((w, h), (333, 233));
        assert!(rgb.as_chunks::<3>().0.iter().all(|px| *px == [13, 200, 77]));

        // A region at scale 1 is an exact copy.
        let region = Rect {
            x: 100,
            y: 50,
            width: 300,
            height: 200,
        };
        let o = observe(Some(&picture), 57, 0, &request(Some(region), 1366, 768));
        assert_eq!(o.region, Some(region));
        let (w, h, rgb) = decode(o.image.as_ref().unwrap());
        assert_eq!((w, h), (300, 200));
        for y in 0..200u32 {
            for x in 0..300u32 {
                let i = (((y + 50) * 1920 + x + 100) * 4) as usize;
                assert_eq!(
                    at(&rgb, w, x, y),
                    [
                        picture.pixels[i],
                        picture.pixels[i + 1],
                        picture.pixels[i + 2]
                    ]
                );
            }
        }

        // A region past the picture is clamped.
        let past = Rect {
            x: 1800,
            y: 1000,
            width: 500,
            height: 400,
        };
        let o = observe(Some(&picture), 57, 0, &request(Some(past), 1366, 768));
        let clamped = Rect {
            x: 1800,
            y: 1000,
            width: 120,
            height: 80,
        };
        assert_eq!(o.region, Some(clamped));
        let (w, h, rgb) = decode(o.image.as_ref().unwrap());
        assert_eq!((w, h), (120, 80));
        assert_eq!(at(&rgb, w, 119, 79), tile_colour(15, 8));
        let far = Rect {
            x: 5000,
            y: 5000,
            width: 10,
            height: 10,
        };
        let o = observe(Some(&picture), 57, 0, &request(Some(far), 1366, 768));
        assert_eq!(
            o.region,
            Some(Rect {
                x: 1919,
                y: 1079,
                width: 1,
                height: 1
            })
        );

        // A region bigger than the box is scaled into it.
        let big = Rect {
            x: 0,
            y: 0,
            width: 960,
            height: 540,
        };
        let o = observe(Some(&picture), 57, 0, &request(Some(big), 480, 480));
        let (w, h, rgb) = decode(o.image.as_ref().unwrap());
        assert_eq!((w, h), (480, 270));
        assert_eq!(at(&rgb, w, 30, 30), tile_colour(0, 0));
        assert_eq!(at(&rgb, w, 450, 240), tile_colour(7, 4));

        // No picture yet: no image, and no size.
        let o = observe(None, 0, 0, &request(None, 1366, 768));
        assert_eq!((o.width, o.height, o.image, o.omitted), (0, 0, None, None));
    }

    #[test]
    fn observe_skips_an_unchanged_picture_and_caps_bytes() {
        let picture = tiles(1024, 768, 64);
        let mut r = request(None, 1366, 768);
        r.unless_frame = Some(9);
        let o = observe(Some(&picture), 9, 3, &r);
        assert_eq!((o.image, o.omitted), (None, Some(Omitted::Unchanged)));
        assert_eq!((o.frame, o.width, o.height, o.age_ms), (9, 1024, 768, 3));
        // Another frame: the image.
        let o = observe(Some(&picture), 10, 3, &r);
        let size = o.image.as_ref().unwrap().data.len();
        assert_eq!(o.omitted, None);

        // The PNG's size itself is sent as a PNG.
        r.unless_frame = None;
        r.max_bytes = size as u32;
        let o = observe(Some(&picture), 10, 3, &r);
        let png = o.image.unwrap();
        assert_eq!((png.format, png.data.len()), (ImageFormat::Png, size));
        assert_eq!(ImageFormat::of(&png.data), Some(ImageFormat::Png));
        assert_eq!(o.omitted, None);

        // Its Debug gives the image's size, never its bytes.
        let image = Image {
            width: 2,
            height: 1,
            format: ImageFormat::Png,
            data: vec![0xAB; 40],
        };
        assert_eq!(
            format!("{image:?}"),
            "Image { width: 2, height: 1, format: Png, bytes: 40 }"
        );
    }

    /// A busy picture, as a photo or a video is: gradients under a grain that no PNG filter
    /// predicts.
    fn photo(width: u16, height: u16) -> Surface {
        let mut seed: u32 = 0x1234_5678;
        let mut pixels = Vec::with_capacity(usize::from(width) * usize::from(height) * 4);
        for y in 0..u32::from(height) {
            for x in 0..u32::from(width) {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let grain = |shift: u32| (seed >> shift & 31) as i32 - 16;
                let base = [
                    x * 200 / u32::from(width),
                    y * 200 / u32::from(height),
                    (x + y) % 256,
                ];
                for (c, shift) in base.into_iter().zip([0, 8, 16]) {
                    pixels.push((c as i32 + 28 + grain(shift)).clamp(0, 255) as u8);
                }
                pixels.push(255);
            }
        }
        Surface {
            id: 0,
            width,
            height,
            pixels,
        }
    }

    #[test]
    fn observe_sends_a_jpeg_when_the_png_is_over_max_bytes() {
        let picture = photo(1366, 768);
        let mut r = request(None, 1366, 768);
        let o = observe(Some(&picture), 4, 0, &r);
        let png = o.image.unwrap();
        assert_eq!(png.format, ImageFormat::Png);

        // One byte under the PNG's size: a JPEG within it, of the same size in pixels, that
        // decodes to the picture's size.
        r.max_bytes = png.data.len() as u32 - 1;
        let o = observe(Some(&picture), 4, 0, &r);
        assert_eq!(o.omitted, None);
        let jpeg = o.image.unwrap();
        assert_eq!(jpeg.format, ImageFormat::Jpeg);
        assert_eq!(ImageFormat::of(&jpeg.data), Some(ImageFormat::Jpeg));
        assert!(jpeg.data.len() <= r.max_bytes as usize);
        assert_eq!((jpeg.width, jpeg.height), (png.width, png.height));
        let mut decoder = jpeg_decoder::Decoder::new(jpeg.data.as_slice());
        decoder.decode().unwrap();
        let info = decoder.info().unwrap();
        assert_eq!((info.width, info.height), (1366, 768));

        // Each quality in turn: a cap between the first's size and the last's takes a lower one.
        let rgb = scale(&picture, picture.rect(), 1366, 768);
        let sizes: Vec<usize> = JPEG_QUALITIES
            .iter()
            .map(|&q| crate::jpeg::encode(&rgb, 1366, 768, q).unwrap().len())
            .collect();
        assert!(sizes.windows(2).all(|w| w[0] > w[1]), "{sizes:?}");
        assert_eq!(jpeg.data.len(), sizes[0]);
        r.max_bytes = sizes[0] as u32 - 1;
        let o = observe(Some(&picture), 4, 0, &r);
        assert_eq!(o.image.unwrap().data.len(), sizes[1]);
        r.max_bytes = sizes[2] as u32;
        let o = observe(Some(&picture), 4, 0, &r);
        assert_eq!(o.image.unwrap().data.len(), sizes[2]);

        // Over the cap at the last quality too: left out.
        r.max_bytes = sizes[2] as u32 - 1;
        let o = observe(Some(&picture), 4, 0, &r);
        assert_eq!((o.image, o.omitted), (None, Some(Omitted::MaxBytes)));
        assert_eq!((o.width, o.height), (1366, 768));
    }

    #[test]
    fn observe_draws_the_pointer_only_when_asked() {
        // A mid-grey picture: neither of the arrow's colours.
        let mut picture = tiles(800, 600, 1000);
        for px in picture.pixels.as_chunks_mut::<4>().0 {
            px[..3].copy_from_slice(&[128, 128, 128]);
        }
        let plain = observe(Some(&picture), 1, 0, &request(None, 1366, 768));
        let (w, _, rgb) = decode(plain.image.as_ref().unwrap());
        assert!(rgb.as_chunks::<3>().0.iter().all(|px| *px == [128; 3]));

        let mut r = request(None, 1366, 768);
        r.cursor = Some((300, 200));
        let o = observe(Some(&picture), 1, 0, &r);
        let (_, _, drawn) = decode(o.image.as_ref().unwrap());
        assert_eq!(at(&drawn, w, 300, 200), [0, 0, 0], "the tip is black");
        let mut black = 0;
        let mut white = 0;
        for y in 0..600 {
            for x in 0..800 {
                let px = at(&drawn, w, x, y);
                if px == [128; 3] {
                    continue;
                }
                assert!(
                    (300..300 + ARROW_WIDTH).contains(&x) && (200..200 + ARROW_HEIGHT).contains(&y),
                    "a pixel of the arrow at {x},{y}"
                );
                match px {
                    [0, 0, 0] => black += 1,
                    [255, 255, 255] => white += 1,
                    other => panic!("{other:?} at {x},{y}"),
                }
            }
        }
        assert!(black > 30 && white > 30, "{black} black, {white} white");

        // Scaled: the tip is at the position mapped into the image.
        let mut big = tiles(1600, 1200, 1600);
        for px in big.pixels.as_chunks_mut::<4>().0 {
            px[..3].copy_from_slice(&[128, 128, 128]);
        }
        let mut r = request(None, 800, 600);
        r.cursor = Some((1000, 500));
        let (w, _, rgb) = decode(observe(Some(&big), 1, 0, &r).image.as_ref().unwrap());
        assert_eq!(at(&rgb, w, 500, 250), [0, 0, 0]);
        assert_ne!(at(&rgb, w, 499, 250), [0, 0, 0]);

        // In a region: taken within it; outside it, nothing is drawn.
        let region = Rect {
            x: 200,
            y: 100,
            width: 300,
            height: 200,
        };
        let mut r = request(Some(region), 1366, 768);
        r.cursor = Some((300, 200));
        let (w, _, rgb) = decode(observe(Some(&picture), 1, 0, &r).image.as_ref().unwrap());
        assert_eq!(at(&rgb, w, 100, 100), [0, 0, 0]);
        r.cursor = Some((100, 50));
        let (_, _, rgb) = decode(observe(Some(&picture), 1, 0, &r).image.as_ref().unwrap());
        assert!(rgb.as_chunks::<3>().0.iter().all(|px| *px == [128; 3]));
    }
}
