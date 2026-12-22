//! The rich clipboard's image: a Windows `CF_DIB` ⇄ a PNG, both made and read here, in
//! the adapter's sandbox, never at the edge.
//!
//! - **Bounds, before anything is allocated for the pixels:** a side of 1 to [`MAX_SIDE`]
//!   pixels, at most [`MAX_PIXELS`] in all, and a DIB of at most [`MAX_DIB`] bytes. A PNG made
//!   here is at most [`salsa_ipc::MAX_CLIPBOARD_IMAGE`] bytes; one read here has at most that
//!   many, and the PNG decoder's own allocations are limited to what the pixels need.
//! - **`CF_DIB` read:** a `BITMAPINFOHEADER` (or its V4 and V5 successors), 24 or 32 bits a
//!   pixel, `BI_RGB` or `BI_BITFIELDS` with 8-bit masks, bottom-up or top-down. Anything else
//!   (palettes, 16 bits, RLE, JPEG or PNG inside) is [`ImageError::Unsupported`]. The image
//!   becomes an 8-bit RGB PNG: an alpha channel is dropped, as most of Windows' copies have
//!   none (their fourth byte is zero).
//! - **`CF_DIB` made:** 32 bits a pixel, `BI_RGB`, bottom-up, from any PNG the decoder reads (a
//!   palette, grey, 16 bits); a pixel with alpha is laid over white, as Windows ignores the
//!   fourth byte.

use std::io::Cursor;

use salsa_ipc::MAX_CLIPBOARD_IMAGE;
use zeroize::Zeroizing;

/// The widest and tallest image that crosses.
pub const MAX_SIDE: u32 = 16_384;
/// The most pixels an image that crosses has: a 4K screen's.
pub const MAX_PIXELS: u64 = 3840 * 2160;
/// The largest `CF_DIB` read or made: [`MAX_PIXELS`] at 32 bits, its largest header and masks.
pub const MAX_DIB: usize = MAX_PIXELS as usize * 4 + 124 + 16;

const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;

/// Why an image didn't cross.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageError {
    /// Over a bound: a side, the pixels, the DIB's or the PNG's bytes.
    TooLarge,
    /// A kind of image this module doesn't read.
    Unsupported,
    /// Not what it says it is.
    Malformed,
}

/// The pixel count of `width` × `height`, if both sides and it are within the bounds.
fn check_size(width: u32, height: u32) -> Result<usize, ImageError> {
    if width == 0 || height == 0 {
        return Err(ImageError::Malformed);
    }
    let pixels = u64::from(width) * u64::from(height);
    if width > MAX_SIDE || height > MAX_SIDE || pixels > MAX_PIXELS {
        return Err(ImageError::TooLarge);
    }
    Ok(pixels as usize)
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// One 8-bit channel's mask: its shift, if it is eight bits on a byte's boundary.
fn channel(mask: u32) -> Result<u32, ImageError> {
    match mask {
        0x0000_00ff => Ok(0),
        0x0000_ff00 => Ok(8),
        0x00ff_0000 => Ok(16),
        0xff00_0000 => Ok(24),
        _ => Err(ImageError::Unsupported),
    }
}

/// `CF_DIB` data as a PNG.
pub fn dib_to_png(dib: &[u8]) -> Result<Vec<u8>, ImageError> {
    if dib.len() > MAX_DIB {
        return Err(ImageError::TooLarge);
    }
    let header = u32_at(dib, 0).ok_or(ImageError::Malformed)? as usize;
    if !(40..=124).contains(&header) || dib.len() < header {
        return Err(ImageError::Malformed);
    }
    let width = u32_at(dib, 4).ok_or(ImageError::Malformed)? as i32;
    let height = u32_at(dib, 8).ok_or(ImageError::Malformed)? as i32;
    let bits = u16_at(dib, 14).ok_or(ImageError::Malformed)?;
    let compression = u32_at(dib, 16).ok_or(ImageError::Malformed)?;
    let colours_used = u32_at(dib, 32).ok_or(ImageError::Malformed)?;
    if width <= 0 || height == i32::MIN {
        return Err(ImageError::Malformed);
    }
    let (width, top_down) = (width as u32, height < 0);
    let height = height.unsigned_abs();
    let pixels = check_size(width, height)?;
    // Where the pixels start: after the header, BI_BITFIELDS' three masks in a plain header,
    // and a palette (none of the depths read here needs one, but one may be there).
    let (shifts, masks_after) = match (bits, compression) {
        (24, BI_RGB) => ([16, 8, 0], 0),
        (32, BI_RGB) => ([16, 8, 0], 0),
        (32, BI_BITFIELDS) => {
            // After a plain header, or inside a V4 or V5 one: at 40 either way.
            let mask = |i: usize| u32_at(dib, 40 + 4 * i).ok_or(ImageError::Malformed);
            let shifts = [channel(mask(0)?)?, channel(mask(1)?)?, channel(mask(2)?)?];
            (shifts, if header == 40 { 12 } else { 0 })
        }
        _ => return Err(ImageError::Unsupported),
    };
    let palette = colours_used as usize * 4;
    let start = header
        .checked_add(masks_after)
        .and_then(|n| n.checked_add(palette))
        .ok_or(ImageError::Malformed)?;
    let bytes_per_pixel = usize::from(bits / 8);
    let stride = (width as usize * usize::from(bits)).div_ceil(32) * 4;
    let need = stride
        .checked_mul(height as usize)
        .and_then(|n| n.checked_add(start))
        .ok_or(ImageError::Malformed)?;
    // The last row may lack its padding (some programs leave it out).
    let last_row = width as usize * bytes_per_pixel;
    if dib.len() < need - (stride - last_row) {
        return Err(ImageError::Malformed);
    }
    let mut rgb = Zeroizing::new(vec![0u8; pixels * 3]);
    for y in 0..height as usize {
        let src_row = if top_down { y } else { height as usize - 1 - y };
        let row = &dib[start + src_row * stride..][..last_row];
        let out = &mut rgb[y * width as usize * 3..][..width as usize * 3];
        for (px, out) in row
            .chunks_exact(bytes_per_pixel)
            .zip(out.as_chunks_mut::<3>().0)
        {
            let value = if bytes_per_pixel == 4 {
                u32::from_le_bytes([px[0], px[1], px[2], px[3]])
            } else {
                u32::from_le_bytes([px[0], px[1], px[2], 0])
            };
            for (o, shift) in out.iter_mut().zip(shifts) {
                *o = (value >> shift) as u8;
            }
        }
    }
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(|_| ImageError::Malformed)?;
    writer
        .write_image_data(&rgb)
        .map_err(|_| ImageError::Malformed)?;
    writer.finish().map_err(|_| ImageError::Malformed)?;
    if png.len() > MAX_CLIPBOARD_IMAGE as usize {
        zeroize::Zeroize::zeroize(&mut png);
        return Err(ImageError::TooLarge);
    }
    Ok(png)
}

/// Whether [`png_to_dib`] can take `png`, from its size and its header alone: what is checked
/// before the image is offered to the server, so that one beyond the bounds is never offered.
pub fn check_png(png: &[u8]) -> Result<(), ImageError> {
    if png.len() > MAX_CLIPBOARD_IMAGE as usize {
        return Err(ImageError::TooLarge);
    }
    let mut decoder = png::Decoder::new(Cursor::new(png));
    let header = decoder
        .read_header_info()
        .map_err(|_| ImageError::Malformed)?;
    check_size(header.width, header.height).map(drop)
}

/// A PNG as `CF_DIB` data: 32 bits a pixel, `BI_RGB`, bottom-up.
pub fn png_to_dib(png: &[u8]) -> Result<Zeroizing<Vec<u8>>, ImageError> {
    if png.len() > MAX_CLIPBOARD_IMAGE as usize {
        return Err(ImageError::TooLarge);
    }
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(png),
        png::Limits {
            // The pixels at their widest (16-bit RGBA before they are cut to 8), and the
            // decoder's own rows.
            bytes: MAX_PIXELS as usize * 8 + 4 * MAX_SIDE as usize * 8,
        },
    );
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let header = decoder
        .read_header_info()
        .map_err(|_| ImageError::Malformed)?;
    let (width, height) = (header.width, header.height);
    let pixels = check_size(width, height)?;
    let mut reader = decoder.read_info().map_err(|_| ImageError::Malformed)?;
    let size = reader.output_buffer_size().ok_or(ImageError::TooLarge)?;
    let mut buf = Zeroizing::new(vec![0u8; size]);
    let info = reader
        .next_frame(&mut buf)
        .map_err(|_| ImageError::Malformed)?;
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return Err(ImageError::Unsupported),
    };
    if info.bit_depth != png::BitDepth::Eight {
        return Err(ImageError::Unsupported);
    }
    let line = info.line_size;
    let mut dib = Zeroizing::new(Vec::with_capacity(40 + pixels * 4));
    // BITMAPINFOHEADER: its size, the sides (a positive height: bottom-up), one plane, 32 bits,
    // BI_RGB, the pixels' bytes, 2835 pixels a metre (72 dpi) each way, no palette.
    for v in [40u32, width, height] {
        dib.extend_from_slice(&v.to_le_bytes());
    }
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&32u16.to_le_bytes());
    for v in [BI_RGB, (pixels * 4) as u32, 2835, 2835, 0, 0] {
        dib.extend_from_slice(&v.to_le_bytes());
    }
    let over_white = |c: u8, a: u8| -> u8 {
        let (c, a) = (u32::from(c), u32::from(a));
        ((c * a + 255 * (255 - a) + 127) / 255) as u8
    };
    for y in (0..height as usize).rev() {
        let row = &buf[y * line..][..width as usize * channels];
        for px in row.chunks_exact(channels) {
            let (r, g, b, a) = match *px {
                [v] => (v, v, v, 255),
                [v, a] => (v, v, v, a),
                [r, g, b] => (r, g, b, 255),
                [r, g, b, a] => (r, g, b, a),
                _ => unreachable!("one to four channels"),
            };
            dib.extend_from_slice(&[over_white(b, a), over_white(g, a), over_white(r, a), 0]);
        }
    }
    Ok(dib)
}

/// A PNG's signature and `IHDR` alone (8-bit RGB, `width` × `height`): what a header check
/// reads, without the pixels a real one of that size would take to make.
#[cfg(test)]
pub(crate) fn png_header(width: u32, height: u32) -> Vec<u8> {
    let mut ihdr = b"IHDR".to_vec();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&13u32.to_be_bytes());
    png.extend_from_slice(&ihdr);
    png.extend_from_slice(&crc32(&ihdr).to_be_bytes());
    png
}

/// PNG's CRC-32 (ISO 3309), bit by bit.
#[cfg(test)]
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `width` × `height` DIB of `bits` bits (24 or 32, BI_RGB) whose pixel (x, y) is
    /// (x, y, x + y), bottom-up unless `top_down`.
    fn dib(width: u32, height: u32, bits: u16, top_down: bool) -> Vec<u8> {
        let stride = (width as usize * usize::from(bits)).div_ceil(32) * 4;
        let mut out = Vec::new();
        let h = if top_down {
            -(height as i32)
        } else {
            height as i32
        };
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&h.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(&[0; 24]);
        for row in 0..height {
            let y = if top_down { row } else { height - 1 - row };
            let mut line = Vec::new();
            for x in 0..width {
                line.extend_from_slice(&[(x + y) as u8, y as u8, x as u8]);
                if bits == 32 {
                    line.push(0);
                }
            }
            line.resize(stride, 0);
            out.extend_from_slice(&line);
        }
        out
    }

    fn decode(png: &[u8]) -> (u32, u32, Vec<u8>) {
        let decoder = png::Decoder::new(Cursor::new(png));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!(info.color_type, png::ColorType::Rgb);
        buf.truncate(info.buffer_size());
        (info.width, info.height, buf)
    }

    #[test]
    fn a_dib_becomes_a_png_and_back() {
        for (bits, top_down) in [(24, false), (32, false), (24, true), (32, true)] {
            let (w, h) = (5, 3);
            let png = dib_to_png(&dib(w, h, bits, top_down)).unwrap();
            let (pw, ph, rgb) = decode(&png);
            assert_eq!((pw, ph), (w, h));
            for y in 0..h {
                for x in 0..w {
                    let i = ((y * w + x) * 3) as usize;
                    assert_eq!(
                        rgb[i..i + 3],
                        [x as u8, y as u8, (x + y) as u8],
                        "{bits} {x},{y}"
                    );
                }
            }
            // And back: 32 bits, bottom-up, the same pixels.
            let back = png_to_dib(&png).unwrap();
            let want = dib(w, h, 32, false);
            assert_eq!(
                back[..16],
                want[..16],
                "the header's size, sides, plane and bits"
            );
            assert_eq!(back[40..], want[40..], "{bits}");
        }
    }

    #[test]
    fn bitfields_masks_and_alpha_over_white() {
        // BI_BITFIELDS with the masks after a plain header: red in the low byte.
        let mut d = dib(2, 1, 32, false);
        d[16..20].copy_from_slice(&BI_BITFIELDS.to_le_bytes());
        let masks: Vec<u8> = [0xffu32, 0xff00, 0xff_0000]
            .iter()
            .flat_map(|m| m.to_le_bytes())
            .collect();
        d.splice(40..40, masks);
        let (_, _, rgb) = decode(&dib_to_png(&d).unwrap());
        // Pixel 1's bytes are (1, 0, 1, 0): red is the low byte, blue the third.
        assert_eq!(rgb[3..6], [1, 0, 1]);
        let mut bad = d.clone();
        bad[40..44].copy_from_slice(&0x1fu32.to_le_bytes());
        assert_eq!(dib_to_png(&bad), Err(ImageError::Unsupported));

        // A half-transparent black RGBA pixel lies over white: mid grey.
        let mut png = Vec::new();
        let mut e = png::Encoder::new(&mut png, 1, 1);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        let mut w = e.write_header().unwrap();
        w.write_image_data(&[0, 0, 0, 128]).unwrap();
        w.finish().unwrap();
        let back = png_to_dib(&png).unwrap();
        assert_eq!(back[40..44], [127, 127, 127, 0]);
    }

    #[test]
    fn the_bounds_hold_before_the_pixels_are_read() {
        // Sides and pixel counts, from the header alone.
        let mut d = dib(1, 1, 32, false);
        d[4..8].copy_from_slice(&(MAX_SIDE + 1).to_le_bytes());
        assert_eq!(dib_to_png(&d), Err(ImageError::TooLarge));
        d[4..8].copy_from_slice(&4000u32.to_le_bytes());
        d[8..12].copy_from_slice(&4000u32.to_le_bytes());
        assert_eq!(dib_to_png(&d), Err(ImageError::TooLarge), "16 MP");
        d[4..8].copy_from_slice(&100u32.to_le_bytes());
        d[8..12].copy_from_slice(&100u32.to_le_bytes());
        assert_eq!(dib_to_png(&d), Err(ImageError::Malformed), "rows missing");
        d[4..8].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(dib_to_png(&d), Err(ImageError::Malformed));
        assert_eq!(dib_to_png(&[0; 10]), Err(ImageError::Malformed));
        assert_eq!(dib_to_png(&vec![0; MAX_DIB + 1]), Err(ImageError::TooLarge));
        // 8 bits with a palette, and RLE, aren't read.
        let mut d = dib(1, 1, 24, false);
        d[14..16].copy_from_slice(&8u16.to_le_bytes());
        assert_eq!(dib_to_png(&d), Err(ImageError::Unsupported));
        let mut d = dib(1, 1, 24, false);
        d[16..20].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(dib_to_png(&d), Err(ImageError::Unsupported));

        // A PNG whose header says 20000 × 1: refused before its pixels.
        let mut png = Vec::new();
        let mut e = png::Encoder::new(&mut png, MAX_SIDE + 1, 1);
        e.set_color(png::ColorType::Grayscale);
        e.set_depth(png::BitDepth::Eight);
        let mut w = e.write_header().unwrap();
        w.write_image_data(&vec![0; MAX_SIDE as usize + 1]).unwrap();
        w.finish().unwrap();
        assert_eq!(png_to_dib(&png), Err(ImageError::TooLarge));
        assert_eq!(check_png(&png), Err(ImageError::TooLarge));
        // A 5K screenshot's header (5120 × 2880: sides within MAX_SIDE, pixels over), checked
        // before it is offered; and a 4K one passes.
        assert_eq!(
            check_png(&png_header(5120, 2880)),
            Err(ImageError::TooLarge)
        );
        assert_eq!(check_png(&png_header(3840, 2160)), Ok(()));
        assert_eq!(
            check_png(&png_header(MAX_SIDE + 1, 1)),
            Err(ImageError::TooLarge)
        );
        assert_eq!(
            check_png(b"\x89PNG\r\n\x1a\nnot"),
            Err(ImageError::Malformed)
        );
        assert_eq!(
            png_to_dib(b"\x89PNG\r\n\x1a\nnot"),
            Err(ImageError::Malformed)
        );
        assert_eq!(
            png_to_dib(&vec![0; MAX_CLIPBOARD_IMAGE as usize + 1]),
            Err(ImageError::TooLarge)
        );
    }
}
