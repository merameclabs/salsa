//! Planar's run-length planes, decoded straight to RGBA: the kind a desktop's pixels come as
//! (xrdp draws a screen as 64 × 64 tiles of it, 3,700 a second while a window is dragged).
//! IronRDP's decoder, which answers every other kind and whatever this refuses, makes RGB of
//! the planes through a buffer of its own and took 13 µs a tile; the browser's codecs have had
//! this decoder since they decoded Planar themselves (`salsa-codecs`' `codec.rs`, which this
//! follows line for line: that crate is built for WebAssembly and can't be this one's
//! dependency). A test holds it to IronRDP's, on payloads as they are and spoiled.

/// A planar payload's RGBA (opaque) into `out`, when it is run-length planes of R, G and B as
/// they are (no colour loss level), after an alpha plane or not: whether it was. False for any
/// other kind, and for one whose planes don't decode; `out` is then of no use. `planes` is the
/// planes' room, kept from call to call.
pub fn rle(
    payload: &[u8],
    width: usize,
    height: usize,
    planes: &mut Vec<u8>,
    out: &mut Vec<u8>,
) -> bool {
    decode(payload, width, height, planes, out).is_some()
}

fn decode(
    payload: &[u8],
    width: usize,
    height: usize,
    planes: &mut Vec<u8>,
    out: &mut Vec<u8>,
) -> Option<()> {
    let (&header, mut coded) = payload.split_first()?;
    // Run-length planes, colour loss level 0; the subsampling bit means nothing without one.
    if header & 0x17 != 0x10 {
        return None;
    }
    let alpha = header & 0x20 == 0;
    // The reference's own check: a segment gives 47 values at most, so a line takes this many.
    if coded.len() < height * width.div_ceil(47) * (3 + usize::from(alpha)) {
        return None;
    }
    let size = width * height;
    planes.resize(size * 3, 0);
    if alpha {
        // Read, as the reference reads it, and left out: the picture is opaque. R's values
        // take its place.
        coded = &coded[planar_plane(coded, width, height, &mut planes[..size])?..];
    }
    for plane in planes.chunks_exact_mut(size) {
        coded = &coded[planar_plane(coded, width, height, plane)?..];
    }
    let (r, rest) = planes.split_at(size);
    let (g, b) = rest.split_at(size);
    out.resize(size * 4, 0);
    let rgba = out.as_chunks_mut::<4>().0.iter_mut();
    for (((pixel, r), g), b) in rgba.zip(r).zip(g).zip(b) {
        *pixel = [*r, *g, *b, 255];
    }
    Some(())
}

/// One run-length plane of `width` × `height` values at the start of `coded`, written to
/// `plane`: the bytes it takes, or `None` if a line's segments don't end at its end, or the
/// bytes do before the lines.
fn planar_plane(coded: &[u8], width: usize, height: usize, plane: &mut [u8]) -> Option<usize> {
    // A delta's value: its sign is its lowest bit.
    let value = |delta: u8| {
        if delta & 1 == 1 {
            255 - (delta >> 1)
        } else {
            delta >> 1
        }
    };
    let mut pos = 0;
    for row in 0..height {
        let rest = &coded[pos..];
        pos += if row == 0 {
            // The first line's values are themselves.
            let line = &mut plane[..width];
            planar_line(rest, width, |column, raw, run, last| {
                let (values, again) =
                    line[column..column + raw.len() + run].split_at_mut(raw.len());
                values.copy_from_slice(raw);
                again.fill(last);
            })?
        } else {
            // Every other line's are deltas from the line above.
            let (above, line) = plane[(row - 1) * width..].split_at_mut(width);
            planar_line(rest, width, |column, raw, run, last| {
                let (run_from, end) = (column + raw.len(), column + raw.len() + run);
                let values = line[column..run_from].iter_mut();
                for ((pixel, above), delta) in values.zip(&above[column..run_from]).zip(raw) {
                    *pixel = above.wrapping_add(value(*delta));
                }
                let delta = value(last);
                let again = line[run_from..end].iter_mut();
                for (pixel, above) in again.zip(&above[run_from..end]) {
                    *pixel = above.wrapping_add(delta);
                }
            })?
        };
    }
    Some(pos)
}

/// One line's segments (MS-RDPEGDI 2.2.2.5.1.2) at the start of `line`, each given to `segment`:
/// the column it starts at, its raw values, and how many times the last value comes again after
/// them (the line's last raw value so far, or 0). Returns the bytes the line takes, or `None` if
/// its segments pass `width`, one has no header, or the bytes end first.
fn planar_line(
    line: &[u8],
    width: usize,
    mut segment: impl FnMut(usize, &[u8], usize, u8),
) -> Option<usize> {
    let (mut pos, mut column, mut last) = (0, 0, 0);
    while column < width {
        let control = *line.get(pos)?;
        if control == 0 {
            return None;
        }
        // A run of 16 or 32 and more has no raw values: their count's bits are the run's.
        let (run, raw) = match (usize::from(control & 15), usize::from(control >> 4)) {
            (1, more) => (16 + more, 0),
            (2, more) => (32 + more, 0),
            (run, raw) => (run, raw),
        };
        if column + raw + run > width {
            return None;
        }
        let raw = line.get(pos + 1..pos + 1 + raw)?;
        last = raw.last().copied().unwrap_or(last);
        segment(column, raw, run, last);
        pos += 1 + raw.len();
        column += raw.len() + run;
    }
    Some(pos)
}

#[cfg(test)]
mod tests {
    use ironrdp_graphics::rdp6::BitmapStreamDecoder;

    use super::*;

    /// A plane's lines as run-length segments: raw values, then a run of the last.
    fn plane(values: &[u8], width: usize, out: &mut Vec<u8>) {
        let value = |above: u8, v: u8| match v.wrapping_sub(above) {
            d @ 0..=127 => d * 2,
            d => (255 - d) * 2 + 1,
        };
        for (row, line) in values.chunks_exact(width).enumerate() {
            let deltas: Vec<u8> = (0..width)
                .map(|x| match row {
                    0 => line[x],
                    _ => value(values[(row - 1) * width + x], line[x]),
                })
                .collect();
            let mut x = 0;
            while x < width {
                // Up to 15 raw values, then how often the last comes again (up to 15).
                let mut raw = 1;
                while raw < 15 && x + raw < width && deltas[x + raw] != deltas[x + raw - 1] {
                    raw += 1;
                }
                let mut run = 0;
                while run < 15
                    && x + raw + run < width
                    && deltas[x + raw + run] == deltas[x + raw - 1]
                {
                    run += 1;
                }
                // (A run of 1 or 2 is a long run's control: those values go raw, next.)
                if run < 3 {
                    run = 0;
                }
                out.push((raw as u8) << 4 | run as u8);
                out.extend_from_slice(&deltas[x..x + raw]);
                x += raw + run;
            }
        }
    }

    /// What it decodes is what IronRDP's decoder gives, pixel for pixel, with an alpha plane
    /// and without; and what it refuses or IronRDP refuses of spoiled payloads never differs
    /// where both decode.
    #[test]
    fn run_length_planes_decode_as_ironrdp_s_do() {
        let mut seed = 0x1234_5678u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as u8
        };
        let mut reference = BitmapStreamDecoder::default();
        let (mut planes, mut out, mut rgb) = (Vec::new(), Vec::new(), Vec::new());
        let mut compared = 0;
        for (w, h) in [
            (64usize, 64usize),
            (1, 1),
            (47, 3),
            (48, 5),
            (130, 9),
            (64, 17),
        ] {
            for alpha in [false, true] {
                // Text-like planes: long runs, with noise in places.
                let mut payload = vec![if alpha { 0x10 } else { 0x30 }];
                let mut picture = vec![vec![0u8; w * h]; 3];
                for p in &mut picture {
                    let mut v = next();
                    for px in p.iter_mut() {
                        if next() < 40 {
                            v = next();
                        }
                        *px = v;
                    }
                }
                if alpha {
                    plane(&vec![255; w * h], w, &mut payload);
                }
                for p in &picture {
                    plane(p, w, &mut payload);
                }
                for spoil in 0..40 {
                    let mut spoiled = payload.clone();
                    if spoil > 0 {
                        let at = usize::from(next()) * 251 % spoiled.len();
                        spoiled[at] = next();
                    }
                    rgb.clear();
                    let theirs = reference
                        .decode_bitmap_stream_to_rgb24(&spoiled, &mut rgb, w, h)
                        .is_ok()
                        && rgb.len() == w * h * 3;
                    let ours = rle(&spoiled, w, h, &mut planes, &mut out);
                    if spoil == 0 {
                        assert!(ours && theirs, "{w}x{h} alpha {alpha}: both decode");
                        let want: Vec<u8> = (0..w * h)
                            .flat_map(|i| [picture[0][i], picture[1][i], picture[2][i], 255])
                            .collect();
                        assert_eq!(out, want, "{w}x{h} alpha {alpha}");
                    }
                    if ours && theirs {
                        compared += 1;
                        let want: Vec<u8> = (rgb.as_chunks::<3>().0.iter())
                            .flat_map(|p| [p[0], p[1], p[2], 255])
                            .collect();
                        assert_eq!(out, want, "{w}x{h} alpha {alpha} spoil {spoil}");
                    }
                }
            }
        }
        assert!(compared > 100, "{compared} payloads compared");
    }
}
