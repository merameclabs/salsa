//! The browser's RDP codecs: IronRDP's decoders, the ones `salsa frame`
//! runs, compiled to WebAssembly for the page's display worker and its Progressive pool.
//!
//! - [`codec`] is the pure Rust core, with no `wasm-bindgen` type in it, so the native tests run
//!   it. [`unpack`] is the packed display stream's zstd, as pure.
//! - This module is the thin `#[wasm_bindgen]` layer over it, which turns the core's errors into
//!   `JsError`. `JsError::new` panics off wasm32, so nothing native calls it.
//!
//! `web/scripts/codecs.mjs` builds it (`npm run codecs`), with SIMD, into
//! `web/packages/client/src/display/codecs/`.

use wasm_bindgen::prelude::*;

pub mod codec;
pub mod unpack;

fn js(e: codec::CodecError) -> JsError {
    JsError::new(&e.0)
}

/// The decoders of one epoch: ClearCodec keeps its V-bar and glyph caches from call to call.
#[wasm_bindgen]
#[derive(Default)]
pub struct Decoders {
    inner: codec::Decoders,
}

#[wasm_bindgen]
impl Decoders {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Decoders {
        Self::default()
    }

    /// A Codec payload for a width × height rect: RGBA, R, G, B and 255, rows top to bottom,
    /// exactly as `salsa frame` draws it. codec 2 uncompressed, 3 planar, 4 clearcodec; 6 alpha
    /// checks the stream and returns no bytes. Any other codec, or a payload salsa frame refuses,
    /// is an error.
    pub fn decode(
        &mut self,
        codec: u8,
        width: u16,
        height: u16,
        payload: &[u8],
    ) -> Result<Vec<u8>, JsError> {
        self.inner.decode(codec, width, height, payload).map_err(js)
    }
}

/// One attachment's packed display stream (`Packed`): its zstd frame, unpacked a message at a
/// time.
#[wasm_bindgen]
#[derive(Default)]
pub struct Unpack {
    inner: unpack::Unpack,
}

#[wasm_bindgen]
impl Unpack {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Unpack {
        Self::default()
    }

    /// The message a `Packed`'s data carries, of at most `max` bytes. An error leaves the stream
    /// of no use.
    pub fn unpack(&mut self, data: &[u8], max: u32) -> Result<Vec<u8>, JsError> {
        self.inner.unpack(data, max as usize).map_err(js)
    }
}

/// A `Screen`'s picture (README §6c): the `width` × `height` surface as RGBA, from its tiles
/// (`tiles`: each one's x, y, width, height and its bytes of `data`, where their zstd frames
/// follow one another). An error for a tile outside the surface, one that isn't exactly its
/// rect's pixels, or data that isn't exactly the tiles'.
#[wasm_bindgen]
pub fn screen(width: u16, height: u16, tiles: &[u32], data: &[u8]) -> Result<Vec<u8>, JsError> {
    unpack::screen(width.into(), height.into(), tiles, data).map_err(js)
}

/// A Progressive payload as `parts` payloads, part k keeping every block but only the tiles of
/// the REGION blocks whose (x_idx + y_idx) % parts is k: each a u32 LE length, then the bytes.
/// parts is 1–8.
#[wasm_bindgen]
pub fn progressive_split(payload: &[u8], parts: u8) -> Result<Vec<u8>, JsError> {
    codec::progressive_split(payload, parts).map_err(js)
}

/// An AVC payload's views for a surface of width × height: rule 6's structure and
/// limits checked, each view packed in stream order (`codec::avc_views` has the layout). A
/// payload that breaks rule 6 is an error.
#[wasm_bindgen]
pub fn avc_views(codec: u8, width: u16, height: u16, payload: &[u8]) -> Result<Vec<u8>, JsError> {
    codec::avc_views(codec, width, height, payload).map_err(js)
}

/// One pool worker's Progressive state, for one epoch.
#[wasm_bindgen]
#[derive(Default)]
pub struct ProgressiveTiles {
    inner: codec::ProgressiveTiles,
}

#[wasm_bindgen]
impl ProgressiveTiles {
    #[wasm_bindgen(constructor)]
    pub fn new() -> ProgressiveTiles {
        Self::default()
    }

    pub fn begin_frame(&mut self) {
        self.inner.begin_frame();
    }

    pub fn end_frame(&mut self) {
        self.inner.end_frame();
    }

    pub fn delete_surface(&mut self, surface: u16) {
        self.inner.delete_surface(surface);
    }

    /// Decodes a payload, or a part of one, for surface `surface` (SWP's id) of width × height.
    /// Returns its tiles packed, in the decoder's order: for each, x_idx, y_idx and a count n
    /// (u16 LE each), n rects (left, top, right, bottom: u16 LE, right and bottom exclusive, in
    /// surface pixels, clipped to the tile and the surface as salsa frame clips them; empty ones
    /// left out), then the tile's 64 × 64 × 4 RGBA bytes. A tile with no rect is left out.
    pub fn decode(
        &mut self,
        surface: u16,
        width: u16,
        height: u16,
        payload: &[u8],
    ) -> Result<Vec<u8>, JsError> {
        self.inner
            .decode(surface, width, height, payload)
            .map_err(js)
    }
}
