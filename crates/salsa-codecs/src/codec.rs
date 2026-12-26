//! The pure Rust core: no `wasm-bindgen` type in it, so the native tests run it.
//! Each decoder draws exactly what `salsa frame`'s model draws for the same `Codec`
//! message: RGBA, R, G, B and 255, rows top to bottom.

use ironrdp_graphics::clearcodec::ClearCodecDecoder;
use ironrdp_graphics::progressive::{ProgressiveDecoder, TILE_DIM};
use ironrdp_graphics::rdp6::BitmapStreamDecoder;
use ironrdp_pdu::codecs::rfx::progressive::{
    ProgressiveBlock, decode_progressive_stream, encode_progressive_stream,
};

/// SWP's codec numbers (`crates/salsa-proto/README.md` §6b).
pub const CODEC_UNCOMPRESSED: u8 = 2;
pub const CODEC_PLANAR: u8 = 3;
pub const CODEC_CLEARCODEC: u8 = 4;
pub const CODEC_PROGRESSIVE: u8 = 5;
pub const CODEC_ALPHA: u8 = 6;

/// SWP's largest side (`MAX_SIDE`): the browser checks every rect before it decodes, and this
/// holds the size arithmetic within a 32-bit `usize`.
pub const MAX_SIDE: u16 = 8192;

/// The most parts a Progressive payload splits into.
pub const MAX_PARTS: u8 = 8;

/// A tile's side, in pixels.
pub const TILE: usize = TILE_DIM as usize;

/// A tile's RGBA bytes.
pub const TILE_BYTES: usize = TILE * TILE * 4;

/// Why a payload didn't decode: what `salsa frame` reports as rule 6, or a call out of range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodecError(pub String);

impl std::fmt::Display for CodecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CodecError {}

fn error(detail: impl Into<String>) -> CodecError {
    CodecError(detail.into())
}

/// A rect's size, 1–[`MAX_SIDE`] each way, or an error.
fn size(width: u16, height: u16) -> Result<usize, CodecError> {
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return Err(error(format!("a {width}x{height} rect")));
    }
    Ok(usize::from(width) * usize::from(height))
}

/// BGRA pixels as RGBA, opaque.
fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
    bgra.as_chunks::<4>()
        .0
        .iter()
        .flat_map(|px| [px[2], px[1], px[0], 255])
        .collect()
}

/// A planar payload's RGBA, when it is the kind a desktop's pixels come as: run-length planes of
/// R, G and B as they are (no colour loss level, so no chroma to convert or to stretch), after
/// an alpha plane or not. `None` for any other kind, and for one whose planes don't decode:
/// IronRDP's decoder, which `salsa frame` runs, answers those, and refuses what it refuses.
///
/// What this gives is what that decoder gives, a few times sooner: a full-screen update is a
/// megapixel of these. Each line's values go straight to their place in their plane, added to
/// the line above (MS-RDPEGDI 3.1.9.2.3) a run at a time, and the planes become pixels in one
/// pass. `planes` is the planes' room, kept from call to call.
pub fn planar_rle(
    payload: &[u8],
    width: usize,
    height: usize,
    planes: &mut Vec<u8>,
) -> Option<Vec<u8>> {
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
    let mut pixels = vec![0; size * 4];
    let rgba = pixels.as_chunks_mut::<4>().0.iter_mut();
    for (((pixel, r), g), b) in rgba.zip(r).zip(g).zip(b) {
        *pixel = [*r, *g, *b, 255];
    }
    Some(pixels)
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

/// The decoders of one epoch: ClearCodec keeps its V-bar and glyph caches from call to call.
#[derive(Default)]
pub struct Decoders {
    planar: BitmapStreamDecoder,
    /// Made at the epoch's first ClearCodec payload, as `salsa frame` makes it: its caches are
    /// over a megabyte.
    clearcodec: Option<ClearCodecDecoder>,
    rgb: Vec<u8>,
    /// A planar payload's planes, while they become pixels.
    planes: Vec<u8>,
}

impl Decoders {
    pub fn new() -> Self {
        Self::default()
    }

    /// A `Codec` payload for a `width` × `height` rect, as RGBA. Codec 2 uncompressed, 3 planar,
    /// 4 clearcodec; 6 alpha checks the stream and returns no bytes. Any other codec, or a
    /// payload `salsa frame` refuses, is an error.
    pub fn decode(
        &mut self,
        codec: u8,
        width: u16,
        height: u16,
        payload: &[u8],
    ) -> Result<Vec<u8>, CodecError> {
        let pixels = size(width, height)?;
        match codec {
            CODEC_UNCOMPRESSED => {
                if payload.len() != pixels * 4 {
                    return Err(error(format!(
                        "an uncompressed payload of {} bytes for {width}x{height}",
                        payload.len()
                    )));
                }
                Ok(bgra_to_rgba(payload))
            }
            CODEC_PLANAR => {
                let (w, h) = (usize::from(width), usize::from(height));
                if let Some(rgba) = planar_rle(payload, w, h, &mut self.planes) {
                    return Ok(rgba);
                }
                self.rgb.clear();
                let decoded = self.planar.decode_bitmap_stream_to_rgb24(
                    payload,
                    &mut self.rgb,
                    usize::from(width),
                    usize::from(height),
                );
                if decoded.is_err() || self.rgb.len() != pixels * 3 {
                    return Err(error(format!(
                        "a planar payload that doesn't decode to {width}x{height}"
                    )));
                }
                Ok(self
                    .rgb
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .flat_map(|px| [px[0], px[1], px[2], 255])
                    .collect())
            }
            CODEC_CLEARCODEC => {
                let decoder = self.clearcodec.get_or_insert_with(ClearCodecDecoder::new);
                match decoder.decode(payload, width, height) {
                    Ok(bgra) if bgra.len() == pixels * 4 => Ok(bgra_to_rgba(&bgra)),
                    Ok(_) => Err(error(format!(
                        "a clearcodec payload that doesn't decode to {width}x{height}"
                    ))),
                    Err(e) => Err(error(format!(
                        "a clearcodec payload that doesn't decode to {width}x{height}: {e}"
                    ))),
                }
            }
            CODEC_ALPHA => {
                // Opacity only, and the output is opaque: checked, and nothing drawn.
                ironrdp_graphics::alpha::decode(payload, width, height, |_, _| {})
                    .map(|()| Vec::new())
                    .map_err(|e| {
                        error(format!(
                            "an alpha payload that doesn't decode for {width}x{height}: {e}"
                        ))
                    })
            }
            other => Err(error(format!("codec {other}"))),
        }
    }
}

/// A Progressive payload as `parts` payloads, part k keeping every block but only the tiles of
/// the REGION blocks whose `(x_idx + y_idx) % parts` is k: each a u32 LE length, then the bytes.
/// `parts` is 1–[`MAX_PARTS`].
///
/// Every part keeps every block, REGIONs without its tiles included: `decode_bitmap` clips each
/// REGION's rectangles against every tile its decoder took in the frame, so a REGION still
/// redraws a decoder's earlier tiles, and a CONTEXT block sets the band layout.
pub fn progressive_split(payload: &[u8], parts: u8) -> Result<Vec<u8>, CodecError> {
    if !(1..=MAX_PARTS).contains(&parts) {
        return Err(error(format!("{parts} parts")));
    }
    let blocks = decode_progressive_stream(payload)
        .map_err(|e| error(format!("a progressive payload that doesn't decode: {e}")))?;
    let mut out = Vec::with_capacity(payload.len() + usize::from(parts) * 64);
    for k in 0..u32::from(parts) {
        let part: Vec<ProgressiveBlock<'_>> = blocks
            .iter()
            .map(|block| match block {
                ProgressiveBlock::Region(region) => {
                    let mut region = region.clone();
                    region.tiles.retain(|t| {
                        (u32::from(t.x_idx()) + u32::from(t.y_idx())) % u32::from(parts) == k
                    });
                    ProgressiveBlock::Region(region)
                }
                other => other.clone(),
            })
            .collect();
        let bytes = encode_progressive_stream(&part)
            .map_err(|e| error(format!("a progressive part that doesn't encode: {e}")))?;
        let len = u32::try_from(bytes.len()).map_err(|_| error("a part over 4 GiB"))?;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&bytes);
    }
    Ok(out)
}

/// The parts [`progressive_split`] packed, as slices.
pub fn unpack_parts(packed: &[u8]) -> Option<Vec<&[u8]>> {
    let mut parts = Vec::new();
    let mut rest = packed;
    while !rest.is_empty() {
        let (len, tail) = rest.split_first_chunk::<4>()?;
        let len = usize::try_from(u32::from_le_bytes(*len)).ok()?;
        if tail.len() < len {
            return None;
        }
        let (part, tail) = tail.split_at(len);
        parts.push(part);
        rest = tail;
    }
    Some(parts)
}

/// One rect of a decoded tile, in surface pixels: left, top, right and bottom, the right and
/// bottom exclusive.
pub type TileRect = [u16; 4];

/// One pool worker's Progressive state, for one epoch.
#[derive(Default)]
pub struct ProgressiveTiles {
    decoder: ProgressiveDecoder,
}

impl ProgressiveTiles {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin_frame(&mut self) {
        self.decoder.begin_frame();
    }

    pub fn end_frame(&mut self) {
        self.decoder.end_frame();
    }

    pub fn delete_surface(&mut self, surface: u16) {
        self.decoder.delete_surface(surface);
    }

    /// Decodes a payload, or a part of one, for surface `surface` (SWP's id) of `width` ×
    /// `height`. Returns its tiles packed, in the decoder's order: for each, `x_idx`, `y_idx` and
    /// a count n (u16 LE each), n rects ([`TileRect`], u16 LE each, clipped to the tile and the
    /// surface as `salsa frame` clips them, empty ones left out), then the tile's 64 × 64 × 4
    /// RGBA bytes. A tile with no rect to draw is left out, as `salsa frame` draws nothing of it.
    pub fn decode(
        &mut self,
        surface: u16,
        width: u16,
        height: u16,
        payload: &[u8],
    ) -> Result<Vec<u8>, CodecError> {
        size(width, height)?;
        let tiles = self
            .decoder
            .decode_bitmap(surface, 0, width, height, payload)
            .map_err(|e| error(format!("a progressive payload that doesn't decode: {e}")))?;
        // Each tile's header and one rect, at least, before its pixels.
        let mut out = Vec::with_capacity(tiles.len() * (6 + 8 + TILE_BYTES));
        for tile in &tiles {
            if tile.pixels.len() != TILE_BYTES {
                continue;
            }
            let rects: Vec<TileRect> = tile
                .update_rectangles
                .iter()
                .filter_map(|r| {
                    clip(
                        tile.x_idx,
                        tile.y_idx,
                        [r.left, r.top, r.right, r.bottom],
                        width,
                        height,
                    )
                })
                .collect();
            if rects.is_empty() {
                continue;
            }
            let count = u16::try_from(rects.len()).map_err(|_| error("a tile of 65536 rects"))?;
            for v in [tile.x_idx, tile.y_idx, count] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            for rect in &rects {
                for v in rect {
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
            out.extend_from_slice(&tile.pixels);
        }
        Ok(out)
    }
}

/// A tile's update rectangle clipped as `salsa frame` clips it: to the tile's 64 × 64 square and
/// to the surface, or `None` when nothing is left.
pub fn clip(
    x_idx: u16,
    y_idx: u16,
    [left, top, right, bottom]: TileRect,
    width: u16,
    height: u16,
) -> Option<TileRect> {
    let side = u32::from(TILE_DIM);
    let (tx, ty) = (u32::from(x_idx) * side, u32::from(y_idx) * side);
    let x0 = u32::from(left).max(tx);
    let y0 = u32::from(top).max(ty);
    let x1 = u32::from(right).min(tx + side).min(width.into());
    let y1 = u32::from(bottom).min(ty + side).min(height.into());
    if x0 >= x1 || y0 >= y1 {
        return None;
    }
    // Each is at most the surface's side, a u16.
    Some([x0 as u16, y0 as u16, x1 as u16, y1 as u16])
}

/// One tile of [`ProgressiveTiles::decode`]'s output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedTile<'a> {
    pub x_idx: u16,
    pub y_idx: u16,
    pub rects: Vec<TileRect>,
    pub pixels: &'a [u8],
}

/// Reads [`ProgressiveTiles::decode`]'s packed tiles back, or `None` if they're cut.
pub fn unpack_tiles(mut packed: &[u8]) -> Option<Vec<PackedTile<'_>>> {
    fn u16_at(b: &[u8], i: usize) -> u16 {
        u16::from_le_bytes([b[i], b[i + 1]])
    }
    let mut tiles = Vec::new();
    while !packed.is_empty() {
        if packed.len() < 6 {
            return None;
        }
        let (x_idx, y_idx, n) = (
            u16_at(packed, 0),
            u16_at(packed, 2),
            usize::from(u16_at(packed, 4)),
        );
        let need = 6 + n * 8 + TILE_BYTES;
        if packed.len() < need {
            return None;
        }
        let rects = (0..n)
            .map(|i| {
                let at = 6 + i * 8;
                [
                    u16_at(packed, at),
                    u16_at(packed, at + 2),
                    u16_at(packed, at + 4),
                    u16_at(packed, at + 6),
                ]
            })
            .collect();
        tiles.push(PackedTile {
            x_idx,
            y_idx,
            rects,
            pixels: &packed[6 + n * 8..need],
        });
        packed = &packed[need..];
    }
    Some(tiles)
}

/// Draws packed tiles onto a `width`-wide RGBA surface, as `salsa frame` draws them: each rect
/// from the tile's pixels at the same place.
pub fn draw_tiles(tiles: &[PackedTile<'_>], surface: &mut [u8], width: u16) {
    let stride = usize::from(width) * 4;
    for tile in tiles {
        let (tx, ty) = (
            usize::from(tile.x_idx) * TILE,
            usize::from(tile.y_idx) * TILE,
        );
        for &[x0, y0, x1, y1] in &tile.rects {
            let (x0, y0, x1, y1) = (
                usize::from(x0),
                usize::from(y0),
                usize::from(x1),
                usize::from(y1),
            );
            let row = (x1 - x0) * 4;
            for y in y0..y1 {
                let from = ((y - ty) * TILE + (x0 - tx)) * 4;
                let to = y * stride + x0 * 4;
                surface[to..to + row].copy_from_slice(&tile.pixels[from..from + row]);
            }
        }
    }
}

/// An AVC payload's views, checked by `salsa-h264` for a surface of
/// `width` × `height` (rule 6's structure and limits), in stream order, packed for the display
/// worker. Each view: its kind (u8: 0 main, 1 auxiliary); flags (u8: 1 IDR, 2 has an SPS, 4 has a
/// PPS); its region rect count (u32 LE) and rects (left, top, right, bottom: u16 LE each, right and
/// bottom exclusive); the codec string of its last SPS (a u8 length, then ASCII; 0 without one);
/// that SPS's picture size (u32 LE each; 0 without one); then its access unit (a u32 LE length,
/// then the Annex B bytes).
pub fn avc_views(
    codec: u8,
    width: u16,
    height: u16,
    payload: &[u8],
) -> Result<Vec<u8>, CodecError> {
    let Some(avc) = salsa_h264::AvcCodec::from_swp(u64::from(codec)) else {
        return Err(error(format!("codec {codec} isn't an avc codec")));
    };
    size(width, height)?;
    let (parsed, infos) =
        salsa_h264::avc::checked(avc, width, height, payload).map_err(|e| error(e.to_string()))?;
    let mut out = Vec::with_capacity(payload.len() + 64);
    for (view, info) in parsed.views.iter().zip(&infos) {
        out.push(match view.kind {
            salsa_h264::ViewKind::Main => 0,
            salsa_h264::ViewKind::Aux => 1,
        });
        out.push(u8::from(info.idr) | u8::from(info.sps) << 1 | u8::from(info.pps) << 2);
        out.extend((view.rects.len() as u32).to_le_bytes());
        for r in &view.rects {
            for v in [r.left, r.top, r.right, r.bottom] {
                out.extend(v.to_le_bytes());
            }
        }
        let codec = info.codec.as_deref().unwrap_or("");
        out.push(codec.len() as u8);
        out.extend(codec.as_bytes());
        let (pw, ph) = info.picture.unwrap_or((0, 0));
        out.extend(pw.to_le_bytes());
        out.extend(ph.to_le_bytes());
        out.extend((view.access_unit.len() as u32).to_le_bytes());
        out.extend(view.access_unit);
    }
    Ok(out)
}
