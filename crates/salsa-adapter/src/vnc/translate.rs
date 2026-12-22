//! The translation of RFB rects into SWP's display model: Raw into
//! zstd-raw tiles, ZRLE and Tight's lossless forms into the same tiles, Tight's JPEG into one
//! `jpeg` codec as it came, CopyRect into `SurfaceToSurface`, and the Cursor
//! pseudo-encoding into `CursorShape`. Each takes a rect its caller has checked, and returns its
//! messages; the caller forwards them only once the rect has been read whole.
//!
//! No framebuffer: a Raw, ZRLE or Tight rect is read in bands of at most [`TILE`] rows, into one buffer
//! reused for every band.

use salsa_ipc::DisplayOut;
use salsa_proto::channel::{CURSOR, DISPLAY};
use salsa_proto::cursor::{CursorMessage, CursorShape};
use salsa_proto::display::{CODEC_JPEG, CODEC_ZSTD_RAW, Codec, DisplayMessage};

use super::rfb::{ReadError, Reader, Rect};
use super::tight::{self, Tight};
use super::zrle::{self, Zrle};

/// A tile's largest side, and the most rows a band holds.
pub const TILE: u16 = 256;
/// The zstd level: level 3 buys nothing on a desktop.
const ZSTD_LEVEL: i32 = 1;

/// The surface every message names: one per epoch.
pub const SURFACE: u16 = 1;

pub fn display(m: &DisplayMessage) -> DisplayOut {
    DisplayOut {
        channel: DISPLAY,
        message: m.encode(),
    }
}

pub fn cursor(shape: CursorShape) -> DisplayOut {
    DisplayOut {
        channel: CURSOR,
        message: CursorMessage::CursorShape(shape).encode(),
    }
}

/// The translator's reused state: one zstd context, the band, a tile's pixels, and the
/// connection's ZRLE and Tight streams.
pub struct Translator {
    zstd: zstd::bulk::Compressor<'static>,
    band: Vec<u8>,
    tile: Vec<u8>,
    zrle: Zrle,
    tight: Tight,
}

impl Translator {
    pub fn new() -> std::io::Result<Self> {
        let mut zstd = zstd::bulk::Compressor::new(ZSTD_LEVEL)?;
        // The content size goes in each frame's header.
        zstd.include_contentsize(true)?;
        Ok(Self {
            zstd,
            band: Vec::new(),
            tile: Vec::new(),
            zrle: Zrle::new(),
            tight: Tight::new(),
        })
    }

    /// A Raw rect of non-zero area within the framebuffer: `Codec` tiles of at most 256 × 256,
    /// row by row from its top left, each one zstd frame of its pixels as R, G, B, 255.
    pub fn raw(&mut self, reader: &mut Reader, rect: Rect) -> Result<Vec<DisplayOut>, ReadError> {
        let (w, h) = (usize::from(rect.width), usize::from(rect.height));
        let mut out = Vec::new();
        for band_y in (0..h).step_by(TILE.into()) {
            let rows = (h - band_y).min(TILE.into());
            self.band.resize(w * rows * 4, 0);
            reader.exact(&mut self.band)?;
            self.emit_band(rect, band_y, rows, &mut out)?;
        }
        self.shrink();
        Ok(out)
    }

    /// A ZRLE rect within the framebuffer: its 64 × 64 tiles decoded into bands of up to 256
    /// rows, which become the same `Codec` tiles as Raw's (none for an empty rect, whose data
    /// must inflate to nothing). Nothing of it is returned unless the whole rect decodes.
    pub fn zrle(&mut self, reader: &mut Reader, rect: Rect) -> Result<Vec<DisplayOut>, ReadError> {
        let (w, h) = (usize::from(rect.width), usize::from(rect.height));
        let mut out = Vec::new();
        self.zrle.begin(reader, rect)?;
        for band_y in (0..h).step_by(TILE.into()) {
            let rows = (h - band_y).min(TILE.into());
            self.band.resize(w * rows * 4, 0);
            for tile_y in (0..rows).step_by(zrle::TILE) {
                let th = (rows - tile_y).min(zrle::TILE);
                for tile_x in (0..w).step_by(zrle::TILE) {
                    let tw = (w - tile_x).min(zrle::TILE);
                    let at = (tile_y * w + tile_x) * 4;
                    self.zrle
                        .tile(reader, &mut self.band, w * 4, at, (tw, th))?;
                }
            }
            self.emit_band(rect, band_y, rows, &mut out)?;
        }
        self.zrle.end(reader)?;
        self.shrink();
        Ok(out)
    }

    /// A Tight rect within the framebuffer: a fill or a basic rect, decoded in bands of up to
    /// 256 rows into the same `Codec` tiles as Raw's (none for an empty rect, which has no data:
    /// under 12 bytes, it comes uncompressed). Nothing of it is returned unless the whole rect
    /// decodes. Its form comes with its tiles.
    pub fn tight(
        &mut self,
        reader: &mut Reader,
        rect: Rect,
        jpeg: bool,
    ) -> Result<(Vec<DisplayOut>, tight::Kind), ReadError> {
        let (w, h) = (usize::from(rect.width), usize::from(rect.height));
        let mut out = Vec::new();
        let kind = match self.tight.begin(reader, rect, jpeg)? {
            tight::Form::Jpeg(payload) => {
                out.push(display(&DisplayMessage::Codec(Codec {
                    surface: SURFACE,
                    codec: CODEC_JPEG,
                    x: rect.x,
                    y: rect.y,
                    width: rect.width,
                    height: rect.height,
                    payload,
                })));
                tight::Kind::Jpeg
            }
            tight::Form::Fill(rgb) => {
                for band_y in (0..h).step_by(TILE.into()) {
                    let rows = (h - band_y).min(TILE.into());
                    self.band.resize(w * rows * 4, 0);
                    for p in self.band.as_chunks_mut::<4>().0 {
                        p[..3].copy_from_slice(&rgb);
                    }
                    self.emit_band(rect, band_y, rows, &mut out)?;
                }
                tight::Kind::Fill
            }
            tight::Form::Basic => {
                // An empty rect has no rows, and no data (`begin` read its none).
                let h = if w == 0 { 0 } else { h };
                for band_y in (0..h).step_by(TILE.into()) {
                    let rows = (h - band_y).min(TILE.into());
                    self.band.resize(w * rows * 4, 0);
                    for row in self.band.chunks_exact_mut(w * 4) {
                        self.tight.row(reader, row)?;
                    }
                    self.emit_band(rect, band_y, rows, &mut out)?;
                }
                self.tight.end(reader)?;
                self.tight.basic_kind()
            }
        };
        self.shrink();
        Ok((out, kind))
    }

    /// The band, `rows` rows of the rect from `band_y`, as `Codec` tiles of at most 256 wide.
    fn emit_band(
        &mut self,
        rect: Rect,
        band_y: usize,
        rows: usize,
        out: &mut Vec<DisplayOut>,
    ) -> Result<(), ReadError> {
        let w = usize::from(rect.width);
        for tile_x in (0..w).step_by(TILE.into()) {
            let cols = (w - tile_x).min(TILE.into());
            self.tile.clear();
            for row in 0..rows {
                let start = (row * w + tile_x) * 4;
                let pixels = &self.band[start..start + cols * 4];
                self.tile.extend_from_slice(pixels);
            }
            for alpha in self.tile.iter_mut().skip(3).step_by(4) {
                *alpha = 255;
            }
            let payload = self
                .zstd
                .compress(&self.tile)
                .map_err(|e| ReadError::Cut(format!("compressing a tile: {e}")))?;
            out.push(display(&DisplayMessage::Codec(Codec {
                surface: SURFACE,
                codec: CODEC_ZSTD_RAW,
                x: rect.x + tile_x as u16,
                y: rect.y + band_y as u16,
                width: cols as u16,
                height: rows as u16,
                payload,
            })));
        }
        Ok(())
    }

    /// A large band isn't kept between updates.
    fn shrink(&mut self) {
        if self.band.capacity() > 1 << 20 {
            self.band = Vec::new();
        }
    }
}

/// A CopyRect of non-zero area, its source and destination within the framebuffer.
pub fn copy_rect(rect: Rect, source: (u16, u16)) -> DisplayOut {
    display(&DisplayMessage::SurfaceToSurface {
        source: SURFACE,
        rect: [source.0, source.1, rect.width, rect.height],
        destination: SURFACE,
        points: vec![rect.x, rect.y],
    })
}

/// The Cursor pseudo-encoding: `rect`'s x and y are the hotspot, clamped into the shape; its
/// pixels are R, G, B, X, and its bitmask (rows of `(w + 7) / 8` bytes, most significant bit
/// first) gives each pixel's alpha, 255 or 0. A 0 × 0 cursor hides it.
pub fn cursor_shape(rect: Rect, pixels: &[u8], mask: &[u8]) -> CursorShape {
    let (w, h) = (usize::from(rect.width), usize::from(rect.height));
    if w == 0 || h == 0 {
        return CursorShape::default();
    }
    let row_bytes = w.div_ceil(8);
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let opaque = mask[y * row_bytes + x / 8] & (0x80 >> (x % 8)) != 0;
            let p = &pixels[(y * w + x) * 4..][..3];
            if opaque {
                rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
            } else {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    CursorShape {
        width: rect.width,
        height: rect.height,
        hot_x: rect.x.min(rect.width - 1),
        hot_y: rect.y.min(rect.height - 1),
        pixels: rgba,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_alpha_comes_from_the_mask() {
        // 9 × 2: two mask bytes a row; the hotspot (20, 1) is clamped to (8, 1).
        let rect = Rect {
            x: 20,
            y: 1,
            width: 9,
            height: 2,
            encoding: -239,
        };
        let pixels: Vec<u8> = (0..18).flat_map(|i| [i, 1, 2, 99]).collect();
        let mask = [0b1000_0000, 0b1000_0000, 0b0000_0001, 0];
        let shape = cursor_shape(rect, &pixels, &mask);
        assert_eq!((shape.hot_x, shape.hot_y), (8, 1));
        assert_eq!(&shape.pixels[..4], &[0, 1, 2, 255]);
        assert_eq!(&shape.pixels[4..8], &[0, 0, 0, 0]);
        assert_eq!(&shape.pixels[8 * 4..9 * 4], &[8, 1, 2, 255]);
        assert_eq!(&shape.pixels[(9 + 7) * 4..(9 + 8) * 4], &[16, 1, 2, 255]);
        assert_eq!(&shape.pixels[(9 + 8) * 4..], &[0, 0, 0, 0]);
        let hidden = Rect {
            width: 0,
            height: 0,
            ..rect
        };
        assert_eq!(cursor_shape(hidden, &[], &[]), CursorShape::default());
    }
}
