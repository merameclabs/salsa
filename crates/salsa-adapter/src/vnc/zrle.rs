//! ZRLE (RFC 6143 §7.7.6): one zlib stream for the whole connection, inflated here, in
//! the sandbox, and its 64 × 64 tiles decoded into the caller's band of R, G, B, X pixels.
//!
//! The pixel format is the one the handshake set (32 bpp, depth 24, little-endian, shifts 0, 8
//! and 16), so a CPIXEL is three bytes: R, G, B. Every count is checked before it is used: a
//! rect's compressed length against what its tiles can take, a palette index against the
//! palette, a run against its tile. Nothing is inflated beyond the rect's own bytes, and what
//! the rect's bytes inflate to must be its tiles exactly.

use flate2::Decompress;

use super::inflate::Inflow;
use super::rfb::{ReadError, Reader, Rect};

/// ZRLE's tile side.
pub const TILE: usize = 64;
/// The most a tile's data can be: a subencoding byte, then plain RLE's worst, a CPIXEL and a
/// run byte for each pixel.
const MAX_TILE_DATA: u64 = 1 + 4 * (TILE * TILE) as u64;

fn violation(detail: impl Into<String>) -> ReadError {
    ReadError::Cut(detail.into())
}

/// The most compressed data a rect may carry: its tiles' worst case, plus deflate's overhead.
pub fn max_compressed(rect: Rect) -> u64 {
    let tiles = usize::from(rect.width).div_ceil(TILE) as u64
        * usize::from(rect.height).div_ceil(TILE) as u64;
    let data = tiles * MAX_TILE_DATA;
    data + data / 16 + 4096
}

/// The connection's ZRLE state: the inflater, and its buffers.
pub struct Zrle {
    inflate: Decompress,
    flow: Inflow,
    /// A tile's palette, and one row of its packed indices or raw pixels.
    palette: Vec<[u8; 3]>,
    row: Vec<u8>,
}

impl Default for Zrle {
    fn default() -> Self {
        Self::new()
    }
}

impl Zrle {
    pub fn new() -> Self {
        Self {
            inflate: Decompress::new(true),
            flow: Inflow::new("ZRLE"),
            palette: Vec::with_capacity(127),
            row: Vec::with_capacity(TILE * 3),
        }
    }

    /// Begins a rect: reads its length and checks it.
    pub fn begin(&mut self, reader: &mut Reader, rect: Rect) -> Result<(), ReadError> {
        let mut len = [0u8; 4];
        reader.exact(&mut len)?;
        let len = u64::from(u32::from_be_bytes(len));
        if len > max_compressed(rect) {
            return Err(violation(format!(
                "a ZRLE rect of {} × {} with {len} bytes of data",
                rect.width, rect.height
            )));
        }
        self.flow.begin(len);
        Ok(())
    }

    fn exact(&mut self, reader: &mut Reader, buf: &mut [u8]) -> Result<(), ReadError> {
        self.flow.exact(&mut self.inflate, reader, buf)
    }

    fn byte(&mut self, reader: &mut Reader) -> Result<u8, ReadError> {
        self.flow.byte(&mut self.inflate, reader)
    }

    fn cpixel(&mut self, reader: &mut Reader) -> Result<[u8; 3], ReadError> {
        let mut p = [0u8; 3];
        self.exact(reader, &mut p)?;
        Ok(p)
    }

    /// A run's length: 1 plus bytes summed until one under 255.
    fn run(&mut self, reader: &mut Reader, most: usize) -> Result<usize, ReadError> {
        let mut run = 1usize;
        loop {
            let b = self.byte(reader)?;
            run += usize::from(b);
            if run > most {
                return Err(violation(format!(
                    "a ZRLE run of {run} pixels in a tile of {most}"
                )));
            }
            if b != 255 {
                return Ok(run);
            }
        }
    }

    fn read_palette(&mut self, reader: &mut Reader, n: usize) -> Result<(), ReadError> {
        self.palette.clear();
        for _ in 0..n {
            let p = self.cpixel(reader)?;
            self.palette.push(p);
        }
        Ok(())
    }

    /// One tile of `tw` × `th`, into `band` (rows of `stride` bytes) at byte offset `at`.
    pub fn tile(
        &mut self,
        reader: &mut Reader,
        band: &mut [u8],
        stride: usize,
        at: usize,
        (tw, th): (usize, usize),
    ) -> Result<(), ReadError> {
        let put = |band: &mut [u8], i: usize, p: [u8; 3]| {
            let o = at + (i / tw) * stride + (i % tw) * 4;
            band[o..o + 3].copy_from_slice(&p);
        };
        let count = tw * th;
        match self.byte(reader)? {
            // Raw CPIXELs.
            0 => {
                let mut row = std::mem::take(&mut self.row);
                row.resize(tw * 3, 0);
                for y in 0..th {
                    self.exact(reader, &mut row)?;
                    for (x, p) in row.as_chunks::<3>().0.iter().enumerate() {
                        put(band, y * tw + x, *p);
                    }
                }
                self.row = row;
            }
            // One colour.
            1 => {
                let p = self.cpixel(reader)?;
                for i in 0..count {
                    put(band, i, p);
                }
            }
            // A packed palette of 2 to 16 colours: rows of 1, 2 or 4 bits an index, MSB first,
            // each row padded to a byte.
            n @ 2..=16 => {
                let n = usize::from(n);
                self.read_palette(reader, n)?;
                let bits = match n {
                    2 => 1,
                    3..=4 => 2,
                    _ => 4,
                };
                let mut row = std::mem::take(&mut self.row);
                row.resize((tw * bits).div_ceil(8), 0);
                for y in 0..th {
                    self.exact(reader, &mut row)?;
                    for x in 0..tw {
                        let bit = x * bits;
                        let index =
                            usize::from(row[bit / 8] >> (8 - bits - bit % 8)) & ((1 << bits) - 1);
                        let Some(&p) = self.palette.get(index) else {
                            self.row = row;
                            return Err(violation(format!(
                                "a ZRLE palette index {index} of {n} colours"
                            )));
                        };
                        put(band, y * tw + x, p);
                    }
                }
                self.row = row;
            }
            // Plain RLE: a CPIXEL and its run, until the tile is full.
            128 => {
                let mut i = 0;
                while i < count {
                    let p = self.cpixel(reader)?;
                    let run = self.run(reader, count - i)?;
                    for j in i..i + run {
                        put(band, j, p);
                    }
                    i += run;
                }
            }
            // Palette RLE: 2 to 127 colours, then indices, each with a run if its top bit is set.
            sub @ 130..=255 => {
                let n = usize::from(sub - 128);
                self.read_palette(reader, n)?;
                let mut i = 0;
                while i < count {
                    let b = self.byte(reader)?;
                    let index = usize::from(b & 0x7f);
                    let Some(&p) = self.palette.get(index) else {
                        return Err(violation(format!(
                            "a ZRLE palette index {index} of {n} colours"
                        )));
                    };
                    let run = if b & 0x80 != 0 {
                        self.run(reader, count - i)?
                    } else {
                        1
                    };
                    for j in i..i + run {
                        put(band, j, p);
                    }
                    i += run;
                }
            }
            other => {
                return Err(violation(format!("a ZRLE subencoding of {other}")));
            }
        }
        Ok(())
    }

    /// Ends a rect: the rest of its bytes must inflate to nothing.
    pub fn end(&mut self, reader: &mut Reader) -> Result<(), ReadError> {
        self.flow.end(&mut self.inflate, reader)
    }
}
