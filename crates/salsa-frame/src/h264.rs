//! H.264 on a surface: one OpenH264 decoder per surface, made at its first
//! view (after the sandbox), and FreeRDP's client's conversion of a main view's region rects into
//! the surface's pixels.
//!
//! OpenH264 sees only views `salsa-h264` has checked (rule 6), and each surface's stream starts
//! with an IDR that carries its SPS and PPS (rule 8).
//!
//! The decoder is the crate's `h264-decoder` feature, which no build Salsa ships has: without
//! it a surface that is sent H.264 fails ([`NO_DECODER`]). The server asks a host for none then
//! (`[rdp] h264_decoder` is refused) but for a lean session, which has no `salsa frame`: the
//! gateway relays its host's H.264 to the browser's decoder. So only a recording of an H.264
//! session, replayed by such a build, meets it; and `salsa rdp probe`, which then counts a
//! host's views and draws none ([`crate::model::Model::count_h264`]).

/// Why a build without the `h264-decoder` feature decodes no H.264.
pub const NO_DECODER: &str = "this build has no H.264 decoder: OpenH264's is a cargo feature, \
     `h264`, that the builds Salsa ships leave out";

/// Whether this build decodes H.264 (the `h264-decoder` feature).
pub const DECODES: bool = cfg!(feature = "h264-decoder");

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

pub use decoder::{Picture, Stream};

#[cfg(feature = "h264-decoder")]
mod decoder {
    use openh264::OpenH264API;
    use openh264::decoder::{DecodedYUV, Decoder, DecoderConfig};
    use openh264::formats::YUVSource;

    use super::yuv_to_rgb;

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
            let decoder =
                Decoder::with_api_config(OpenH264API::from_source(), DecoderConfig::new())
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
}

#[cfg(not(feature = "h264-decoder"))]
mod decoder {
    use super::NO_DECODER;

    /// A decoded picture: none is made in a build without the decoder.
    pub struct Picture<'a> {
        pub width: usize,
        pub height: usize,
        never: std::convert::Infallible,
        stream: std::marker::PhantomData<&'a ()>,
    }

    impl Picture<'_> {
        /// Row `row` of the rect from `x`, `width` pixels, as RGBA (opaque), appended to `out`.
        pub fn rgba_row(&self, _x: usize, _row: usize, _width: usize, _out: &mut Vec<u8>) {
            let _ = self.stream;
            match self.never {}
        }
    }

    /// A surface's H.264 stream, which a build without the decoder refuses.
    pub struct Stream {
        pub picture: (u32, u32),
    }

    impl Stream {
        /// Always [`NO_DECODER`].
        pub fn new(_picture: (u32, u32)) -> Result<Self, String> {
            Err(NO_DECODER.into())
        }

        /// Always [`NO_DECODER`].
        pub fn decode(&mut self, _access_unit: &[u8]) -> Result<Picture<'_>, String> {
            Err(NO_DECODER.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A build without the decoder makes none: a surface sent H.264 fails, saying why.
    #[cfg(not(feature = "h264-decoder"))]
    #[test]
    fn a_build_without_the_decoder_refuses_h264() {
        assert_eq!(Stream::new((64, 48)).err().as_deref(), Some(NO_DECODER));
        assert!(NO_DECODER.contains("no H.264 decoder"));
    }

    #[test]
    fn the_conversion_is_freerdps() {
        assert_eq!(yuv_to_rgb(0, 128, 128), [0, 0, 0]);
        assert_eq!(yuv_to_rgb(255, 128, 128), [255, 255, 255]);
        assert_eq!(yuv_to_rgb(128, 128, 255), [255, 68, 128]);
    }
}
