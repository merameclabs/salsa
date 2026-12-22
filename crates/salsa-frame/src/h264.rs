//! H.264 on a surface: one OpenH264 decoder per surface, made at its first
//! view (after the sandbox), and FreeRDP's client's conversion of a main view's region rects into
//! the surface's pixels.
//!
//! OpenH264 sees only views `salsa-h264` has checked (rule 6), and each surface's stream starts
//! with an IDR that carries its SPS and PPS (rule 8).

use openh264::OpenH264API;
use openh264::decoder::{DecodedYUV, Decoder, DecoderConfig};
use openh264::formats::YUVSource;

/// FreeRDP's client's BT.709 full-range conversion, in integers (`prim_internal.h`):
/// one pixel from its Y and its 2 × 2 block's U and V.
pub fn yuv_to_rgb(y: u8, u: u8, v: u8) -> [u8; 3] {
    let (y, d, e) = (256 * i32::from(y), i32::from(u) - 128, i32::from(v) - 128);
    let clip = |n: i32| (n >> 8).clamp(0, 255) as u8;
    [
        clip(y + 403 * e),
        clip(y - 48 * d - 120 * e),
        clip(y + 475 * d),
    ]
}

/// A decoded picture, borrowed from the decoder until the next view.
pub struct Picture<'a> {
    pub width: usize,
    pub height: usize,
    decoded: DecodedYUV<'a>,
}

impl Picture<'_> {
    /// Row `row` of the rect from `x`, `width` pixels, as RGBA (opaque), appended to `out`. The
    /// caller keeps the rect within the picture.
    pub fn rgba_row(&self, x: usize, row: usize, width: usize, out: &mut Vec<u8>) {
        let (ys, us, vs) = self.decoded.strides();
        let (y, u, v) = (self.decoded.y(), self.decoded.u(), self.decoded.v());
        let (yr, ur, vr) = (row * ys, (row / 2) * us, (row / 2) * vs);
        for col in x..x + width {
            let [r, g, b] = yuv_to_rgb(y[yr + col], u[ur + col / 2], v[vr + col / 2]);
            out.extend([r, g, b, 255]);
        }
    }
}

/// A surface's H.264 stream: its decoder, and its newest SPS's picture size.
pub struct Stream {
    decoder: Decoder,
    pub picture: (u32, u32),
}

impl Stream {
    /// A new decoder, for a stream whose first SPS gives `picture`.
    pub fn new(picture: (u32, u32)) -> Result<Self, String> {
        let decoder = Decoder::with_api_config(OpenH264API::from_source(), DecoderConfig::new())
            .map_err(|e| format!("OpenH264's decoder: {e}"))?;
        Ok(Self { decoder, picture })
    }

    /// Decodes one view's access unit: its picture, which must be the SPS's size. `None` when the
    /// view doesn't decode or gives no picture.
    pub fn decode(&mut self, access_unit: &[u8]) -> Result<Picture<'_>, String> {
        let (pw, ph) = (self.picture.0 as usize, self.picture.1 as usize);
        let decoded = self
            .decoder
            .decode(access_unit)
            .map_err(|e| format!("a view that doesn't decode: {e}"))?
            .ok_or("a view that gives no picture")?;
        let (w, h) = decoded.dimensions();
        if (w, h) != (pw, ph) {
            return Err(format!(
                "a view whose picture is {w}x{h}, not its SPS's {pw}x{ph}"
            ));
        }
        let (ys, us, vs) = decoded.strides();
        // The planes hold what the strides say: the converter indexes them within these.
        let short = decoded.y().len() < ys * (h - 1) + w
            || decoded.u().len() < us * (h.div_ceil(2) - 1) + w.div_ceil(2)
            || decoded.v().len() < vs * (h.div_ceil(2) - 1) + w.div_ceil(2);
        if short {
            return Err("a picture whose planes are shorter than its size".into());
        }
        Ok(Picture {
            width: w,
            height: h,
            decoded,
        })
    }
}
