//! NSCodec (MS-RDPNSC), the bitmap codec a legacy RDP host may send in Set or Stream Surface Bits
//! (RemoteFX and NSCodec): decoded here, inside `salsa frame`'s sandbox, as FreeRDP's
//! `nsc_process_message` decodes it.
//!
//! A stream (2.2.1) is four planes' byte counts (luma, orange chroma, green chroma, alpha; u32 LE
//! each), a colour loss level (1–7), a chroma subsampling level (0 or 1) and two reserved bytes,
//! then the planes. A plane whose count is 0 is all 0xFF; one shorter than its raw size is run
//! length encoded (3.1.9.1.2); one as long is raw. With subsampling, the luma plane's rows are the
//! width rounded up to 8, and each chroma plane is half as wide and half as high (the height
//! rounded up to 2 first). Colour is YCoCg with the chroma shifted by the loss level (3.1.9.1.4).

/// Why a stream doesn't decode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NscError(pub &'static str);

impl std::fmt::Display for NscError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

/// The stream's header: 4 counts, 2 levels, 2 reserved bytes.
const HEADER: usize = 20;

/// Each plane's decoded size: luma, orange chroma, green chroma, alpha.
fn plane_sizes(width: usize, height: usize, subsampled: bool) -> [usize; 4] {
    if subsampled {
        let (w8, h2) = (width.next_multiple_of(8), height.next_multiple_of(2));
        let chroma = (w8 / 2) * (h2 / 2);
        [w8 * height, chroma, chroma, width * height]
    } else {
        [width * height; 4]
    }
}

/// Decodes one run-length-encoded plane of `out.len()` bytes (MS-RDPNSC 3.1.9.1.2, as FreeRDP's
/// `nsc_rle_decode`): runs and literals up to the last 4 bytes, which come raw.
fn rle(mut input: &[u8], out: &mut [u8]) -> Result<(), NscError> {
    let bad = NscError("a plane's run-length encoding is short or overruns it");
    let mut at = 0;
    let mut left = out.len();
    while left > 4 {
        let (&value, rest) = input.split_first().ok_or(bad.clone())?;
        input = rest;
        if left == 5 || input.first() != Some(&value) {
            out[at] = value;
            at += 1;
            left -= 1;
            continue;
        }
        // A run: the value twice, then its length less 2 in a byte, or 0xFF and a u32 LE.
        let (&count, rest) = input[1..].split_first().ok_or(bad.clone())?;
        input = rest;
        let len = if count < 0xFF {
            usize::from(count) + 2
        } else {
            let (bytes, rest) = input.split_first_chunk::<4>().ok_or(bad.clone())?;
            input = rest;
            u32::from_le_bytes(*bytes) as usize
        };
        if len > left {
            return Err(bad);
        }
        out[at..at + len].fill(value);
        at += len;
        left -= len;
    }
    let tail = input.get(..left).ok_or(bad)?;
    out[at..].copy_from_slice(tail);
    Ok(())
}

/// Decodes a `width` × `height` NSCodec stream into `out`: RGBA, opaque, rows top to bottom.
/// `planes` is scratch, kept across calls.
pub fn decode(
    stream: &[u8],
    width: u16,
    height: u16,
    planes: &mut [Vec<u8>; 4],
    out: &mut Vec<u8>,
) -> Result<(), NscError> {
    let Some((head, mut data)) = stream.split_first_chunk::<HEADER>() else {
        return Err(NscError("a stream shorter than its header"));
    };
    let count = |i: usize| {
        u32::from_le_bytes([
            head[i * 4],
            head[i * 4 + 1],
            head[i * 4 + 2],
            head[i * 4 + 3],
        ]) as usize
    };
    let (loss, subsampling) = (head[16], head[17]);
    if !(1..=7).contains(&loss) {
        return Err(NscError("a colour loss level outside 1–7"));
    }
    if subsampling > 1 {
        return Err(NscError("a chroma subsampling level other than 0 or 1"));
    }
    let subsampled = subsampling == 1;
    let (w, h) = (usize::from(width), usize::from(height));
    let sizes = plane_sizes(w, h, subsampled);
    for (i, (plane, size)) in planes.iter_mut().zip(sizes).enumerate() {
        let n = count(i);
        let Some((bytes, rest)) = data.split_at_checked(n) else {
            return Err(NscError("a plane longer than the stream"));
        };
        data = rest;
        plane.clear();
        plane.resize(size, 0xFF);
        if n == 0 {
            continue;
        }
        if n < size {
            rle(bytes, plane)?;
        } else {
            plane.copy_from_slice(&bytes[..size]);
        }
    }
    let shift = loss - 1;
    let [luma, co, cg, _alpha] = &*planes;
    let luma_row = if subsampled { w.next_multiple_of(8) } else { w };
    let chroma_row = if subsampled { luma_row / 2 } else { w };
    out.clear();
    out.reserve(w * h * 4);
    for y in 0..h {
        let ys = &luma[y * luma_row..][..w];
        let cy = if subsampled { y / 2 } else { y };
        let (cos, cgs) = (&co[cy * chroma_row..], &cg[cy * chroma_row..]);
        for (x, &l) in ys.iter().enumerate() {
            let cx = if subsampled { x / 2 } else { x };
            // The chroma is shifted back as an i8, as FreeRDP's `nsc_decode` does.
            let co = i16::from((cos[cx] << shift) as i8);
            let cg = i16::from((cgs[cx] << shift) as i8);
            let l = i16::from(l);
            let clamp = |v: i16| v.clamp(0, 255) as u8;
            out.extend_from_slice(&[clamp(l + co - cg), clamp(l + cg), clamp(l - co - cg), 255]);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stream of raw planes: `luma`, `co`, `cg`, and no alpha plane (all 0xFF).
    fn raw(loss: u8, subsampling: u8, luma: &[u8], co: &[u8], cg: &[u8]) -> Vec<u8> {
        let mut s = Vec::new();
        for n in [luma.len(), co.len(), cg.len(), 0] {
            s.extend_from_slice(&(n as u32).to_le_bytes());
        }
        s.extend_from_slice(&[loss, subsampling, 0, 0]);
        for p in [luma, co, cg] {
            s.extend_from_slice(p);
        }
        s
    }

    fn decoded(stream: &[u8], w: u16, h: u16) -> Result<Vec<u8>, NscError> {
        let mut planes = Default::default();
        let mut out = Vec::new();
        decode(stream, w, h, &mut planes, &mut out).map(|()| out)
    }

    /// YCoCg to RGB: grey where the chroma is 0; Co moves red against blue, Cg green against both.
    #[test]
    fn raw_planes_convert_from_ycocg() {
        let s = raw(1, 0, &[100, 100, 100], &[0, 20, 0], &[0, 0, 10]);
        assert_eq!(
            decoded(&s, 3, 1).unwrap(),
            [100, 100, 100, 255, 120, 100, 80, 255, 90, 110, 90, 255]
        );
        // The loss level shifts the chroma back, as an i8: 0x30 << 2 is -64.
        let s = raw(3, 0, &[100], &[0x30], &[0]);
        assert_eq!(decoded(&s, 1, 1).unwrap(), [36, 100, 164, 255]);
        // Clamped to 0–255.
        let s = raw(1, 0, &[250], &[100], &[0]);
        assert_eq!(decoded(&s, 1, 1).unwrap(), [255, 250, 150, 255]);
    }

    /// With subsampling, luma rows are the width rounded up to 8, and one chroma sample covers
    /// 2 × 2 pixels.
    #[test]
    fn subsampled_chroma_covers_two_by_two() {
        let mut luma = vec![0; 16];
        luma[..3].copy_from_slice(&[10, 20, 30]);
        luma[8..11].copy_from_slice(&[40, 50, 60]);
        let s = raw(1, 1, &luma, &[0, 4, 0, 0], &[0; 4]);
        let out = decoded(&s, 3, 2).unwrap();
        let red: Vec<u8> = out.chunks(4).map(|p| p[0]).collect();
        assert_eq!(red, [10, 20, 34, 40, 50, 64]);
    }

    /// Runs: the value twice and the length less 2, or 0xFF and a u32; the last 4 bytes raw.
    #[test]
    fn run_length_planes() {
        let mut out = [0u8; 11];
        rle(&[7, 7, 3, 1, 2, 9, 9, 9, 9], &mut out).unwrap();
        assert_eq!(out, [7, 7, 7, 7, 7, 1, 2, 9, 9, 9, 9]);
        let mut out = [0u8; 300];
        let mut input = vec![5, 5, 0xFF];
        input.extend_from_slice(&296u32.to_le_bytes());
        input.extend_from_slice(&[1, 2, 3, 4]);
        rle(&input, &mut out).unwrap();
        assert!(out[..296].iter().all(|&b| b == 5));
        assert_eq!(out[296..], [1, 2, 3, 4]);
        // A run past the plane, or a stream that stops short.
        assert!(rle(&[5, 5, 20, 1, 2, 3, 4], &mut [0u8; 12]).is_err());
        assert!(rle(&[5, 6], &mut [0u8; 12]).is_err());
    }

    #[test]
    fn broken_streams_are_refused() {
        assert!(decoded(&[0; 19], 1, 1).is_err());
        assert!(decoded(&raw(0, 0, &[1], &[1], &[1]), 1, 1).is_err());
        assert!(decoded(&raw(8, 0, &[1], &[1], &[1]), 1, 1).is_err());
        assert!(decoded(&raw(1, 2, &[1], &[1], &[1]), 1, 1).is_err());
        // A count past the stream's end.
        let mut s = raw(1, 0, &[1], &[1], &[1]);
        s[0] = 9;
        assert!(decoded(&s, 1, 1).is_err());
        // A plane too short for its size, but not a valid run-length encoding of it.
        assert!(decoded(&raw(1, 0, &[1, 2], &[0; 3], &[0; 3]), 3, 1).is_err());
    }
}
