//! Tight (encoding 7, `rfbproto` §"Tight Encoding"): four zlib streams for the whole connection,
//! inflated here, in the sandbox, and a rect's pixels decoded row by row into the caller's band of
//! R, G, B, X pixels; or a JPEG, checked and passed on as it came (SWP's `jpeg`), in a person's
//! session that has asked for it (a JPEG quality level, [`super::rfb::encoding::JPEG_QUALITY`]).
//! A server that sends one to a session that never asked breaks the protocol.
//!
//! The pixel format is the one the handshake set (32 bpp, depth 24, maxima 255), so a TPIXEL is
//! three bytes: R, G, B. A rect's first byte, its compression control, resets any of the four
//! streams (bits 0–3) and names its form (bits 4–7):
//!
//! - **basic** (0–7): its stream (bits 4–5) and, with bit 6, a filter: copy (0), palette (1) of
//!   1 to 256 colours, 1 bit an index for 2 and 8 bits otherwise, rows padded to a byte, or
//!   gradient (2), each component the difference from `left + above − above-left`, clamped. Data
//!   under 12 bytes comes as it is; more is a compact length, then that much of the stream.
//! - **fill** (8): one TPIXEL for the whole rect.
//! - **JPEG** (9): a compact length, then a JPEG of exactly the rect's size, whose frame is SOF0
//!   to SOF2 of 8 bits with 1 or 3 components ([`JpegHeader`]): the decoders' (`salsa frame`'s
//!   and the browser's). Refused in a session that hasn't asked for it.
//!
//! Every count is checked before it is used, as ZRLE's are: a compact length against what the
//! rect's data can take, a palette index against the palette, the width of a basic rect against
//! Tight's 2048. Nothing is inflated beyond the rect's own bytes, and what they inflate to must be
//! its rows exactly.

use flate2::Decompress;
use salsa_proto::display::JpegHeader;

use super::inflate::Inflow;
use super::rfb::{ReadError, Reader, Rect};

/// The widest rect basic compression may carry (`rfbproto`'s, and TigerVNC's `TIGHT_MAX_WIDTH`).
pub const MAX_WIDTH: u16 = 2048;
/// Data shorter than this comes uncompressed.
const MIN_TO_COMPRESS: u64 = 12;
/// The largest compact length: 22 bits.
pub const MAX_LENGTH: u64 = (1 << 22) - 1;

const FILL: u8 = 8;
const JPEG: u8 = 9;
const FILTER_COPY: u8 = 0;
const FILTER_PALETTE: u8 = 1;
const FILTER_GRADIENT: u8 = 2;

fn violation(detail: impl Into<String>) -> ReadError {
    ReadError::Cut(detail.into())
}

/// The most compressed data a rect's `raw` bytes may come as: deflate's overhead on top.
pub fn max_compressed(raw: u64) -> u64 {
    (raw + raw / 16 + 4096).min(MAX_LENGTH)
}

/// The most bytes a JPEG of a `w` × `h` rect may come as. A JPEG isn't bounded by its rect's
/// pixels as deflated data is: it codes whole units of 16 × 16 (a rect a few rows high is mostly
/// its padding: TigerVNC sent 1000 × 6 in 24,487 bytes and 480 × 3 in 9,381), carries its tables
/// (a few hundred bytes, whatever its size), and at a high quality spends more than a byte a
/// sample. So: 8 bytes for each sample of its three components at its padded size, which no
/// baseline or progressive coder reaches, and 4096 for its tables; and never more than a Tight
/// length holds.
pub fn max_jpeg(w: u64, h: u64) -> u64 {
    let padded = w.div_ceil(16) * 16 * (h.div_ceil(16) * 16);
    (padded * 3 * 8 + 4096).min(MAX_LENGTH)
}

/// What a rect's header said it is.
#[derive(Debug, PartialEq, Eq)]
pub enum Form {
    /// One colour.
    Fill([u8; 3]),
    /// Rows to read with [`Tight::row`], then [`Tight::end`].
    Basic,
    /// A JPEG of the rect, checked.
    Jpeg(Vec<u8>),
}

/// A rect's form, as the dev stats count it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Fill,
    Copy,
    Palette,
    Gradient,
    Jpeg,
}

/// A basic rect's filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filter {
    Copy,
    /// 1 bit an index (two colours) or 8.
    Palette {
        bits: usize,
    },
    Gradient,
}

/// Where a basic rect's data is: under 12 bytes, read whole; else one of the streams.
#[derive(Debug, Clone, Copy)]
enum Data {
    Small { at: usize, len: usize },
    Stream(usize),
}

/// The connection's Tight state: its four streams, and a rect's buffers.
pub struct Tight {
    streams: [Decompress; 4],
    flow: Inflow,
    filter: Filter,
    data: Data,
    width: usize,
    small: [u8; MIN_TO_COMPRESS as usize],
    palette: Vec<[u8; 3]>,
    /// One row of the rect's data, and the row above it (R, G, B), for the gradient.
    row: Vec<u8>,
    above: Vec<u8>,
}

impl Default for Tight {
    fn default() -> Self {
        Self::new()
    }
}

impl Tight {
    pub fn new() -> Self {
        Self {
            streams: std::array::from_fn(|_| Decompress::new(true)),
            flow: Inflow::new("Tight"),
            filter: Filter::Copy,
            data: Data::Small { at: 0, len: 0 },
            width: 0,
            small: [0; MIN_TO_COMPRESS as usize],
            palette: Vec::with_capacity(256),
            row: Vec::new(),
            above: Vec::new(),
        }
    }

    /// Begins a rect: its control byte, and what its form reads before its rows. A basic rect's
    /// rows follow ([`Self::row`], one for each of its rows, then [`Self::end`]). A JPEG is read
    /// whole, and refused unless the session has asked for JPEG (`jpeg`).
    pub fn begin(
        &mut self,
        reader: &mut Reader,
        rect: Rect,
        jpeg: bool,
    ) -> Result<Form, ReadError> {
        let control = read_u8(reader)?;
        for (i, stream) in self.streams.iter_mut().enumerate() {
            if control & (1 << i) != 0 {
                stream.reset(true);
            }
        }
        let (w, h) = (u64::from(rect.width), u64::from(rect.height));
        match control >> 4 {
            FILL => Ok(Form::Fill(tpixel(reader)?)),
            JPEG if !jpeg => Err(violation(
                "a Tight JPEG rect, which the session didn't ask for",
            )),
            JPEG => {
                let len = compact_length(reader)?;
                if len > max_jpeg(w, h) {
                    return Err(violation(format!(
                        "a Tight JPEG of {w} × {h} in {len} bytes"
                    )));
                }
                let mut data = vec![0u8; len as usize];
                reader.exact(&mut data)?;
                match JpegHeader::parse(&data) {
                    Some(head) if (head.width, head.height) == (rect.width, rect.height) => {
                        Ok(Form::Jpeg(data))
                    }
                    Some(head) => Err(violation(format!(
                        "a Tight JPEG of {} × {} for a rect of {w} × {h}",
                        head.width, head.height
                    ))),
                    None => Err(violation(
                        "a Tight JPEG whose frame isn't SOF0 to SOF2 of 8 bits with 1 or 3 \
                         components",
                    )),
                }
            }
            basic @ 0..=7 => {
                if rect.width > MAX_WIDTH {
                    return Err(violation(format!(
                        "a Tight rect of {} pixels wide (basic compression takes {MAX_WIDTH})",
                        rect.width
                    )));
                }
                let stream = usize::from(basic & 3);
                self.filter = if basic & 4 == 0 {
                    Filter::Copy
                } else {
                    match read_u8(reader)? {
                        FILTER_COPY => Filter::Copy,
                        FILTER_PALETTE => {
                            let n = usize::from(read_u8(reader)?) + 1;
                            self.palette.clear();
                            for _ in 0..n {
                                let p = tpixel(reader)?;
                                self.palette.push(p);
                            }
                            Filter::Palette {
                                bits: if n == 2 { 1 } else { 8 },
                            }
                        }
                        FILTER_GRADIENT => Filter::Gradient,
                        other => {
                            return Err(violation(format!("a Tight filter of {other}")));
                        }
                    }
                };
                let row_bytes = self.row_bytes(rect.width);
                let raw = row_bytes as u64 * h;
                self.data = if raw < MIN_TO_COMPRESS {
                    let len = raw as usize;
                    reader.exact(&mut self.small[..len])?;
                    Data::Small { at: 0, len }
                } else {
                    let len = compact_length(reader)?;
                    if len > max_compressed(raw) {
                        return Err(violation(format!(
                            "a Tight rect of {w} × {h} with {len} bytes of data"
                        )));
                    }
                    self.flow.begin(len);
                    Data::Stream(stream)
                };
                self.width = usize::from(rect.width);
                self.row.resize(row_bytes, 0);
                if self.filter == Filter::Gradient {
                    self.above.clear();
                    self.above.resize(row_bytes, 0);
                }
                Ok(Form::Basic)
            }
            other => Err(violation(format!("a Tight compression of {other}"))),
        }
    }

    /// The form of the rect [`Self::begin`] began, if it was basic.
    pub fn basic_kind(&self) -> Kind {
        match self.filter {
            Filter::Copy => Kind::Copy,
            Filter::Palette { .. } => Kind::Palette,
            Filter::Gradient => Kind::Gradient,
        }
    }

    /// The bytes of one row of the rect's data, as its filter has them.
    fn row_bytes(&self, width: u16) -> usize {
        let w = usize::from(width);
        match self.filter {
            Filter::Copy | Filter::Gradient => w * 3,
            Filter::Palette { bits: 1 } => w.div_ceil(8),
            Filter::Palette { .. } => w,
        }
    }

    /// The next row of a basic rect, into `out` (R, G, B, X: four bytes a pixel).
    pub fn row(&mut self, reader: &mut Reader, out: &mut [u8]) -> Result<(), ReadError> {
        let mut row = std::mem::take(&mut self.row);
        let read = self.data(reader, &mut row);
        let drawn = read.and_then(|()| self.draw(&row, out));
        self.row = row;
        drawn
    }

    fn data(&mut self, reader: &mut Reader, buf: &mut [u8]) -> Result<(), ReadError> {
        match &mut self.data {
            Data::Stream(i) => self.flow.exact(&mut self.streams[*i], reader, buf),
            Data::Small { at, len } => {
                let Some(bytes) = self.small[..*len].get(*at..*at + buf.len()) else {
                    return Err(violation("a Tight rect read past its data"));
                };
                buf.copy_from_slice(bytes);
                *at += buf.len();
                Ok(())
            }
        }
    }

    fn draw(&mut self, row: &[u8], out: &mut [u8]) -> Result<(), ReadError> {
        let w = self.width;
        let pixels = out.as_chunks_mut::<4>().0;
        match self.filter {
            Filter::Copy => {
                for (p, rgb) in pixels.iter_mut().zip(row.as_chunks::<3>().0) {
                    p[..3].copy_from_slice(rgb);
                }
            }
            Filter::Palette { bits } => {
                for (x, p) in pixels.iter_mut().enumerate().take(w) {
                    let index = if bits == 1 {
                        usize::from(row[x / 8] >> (7 - x % 8) & 1)
                    } else {
                        usize::from(row[x])
                    };
                    let Some(colour) = self.palette.get(index) else {
                        return Err(violation(format!(
                            "a Tight palette index {index} of {} colours",
                            self.palette.len()
                        )));
                    };
                    p[..3].copy_from_slice(colour);
                }
            }
            Filter::Gradient => {
                let above = &mut self.above;
                let mut left = [0u8; 3];
                for x in 0..w {
                    for c in 0..3 {
                        let up = i16::from(above[x * 3 + c]);
                        let corner = if x == 0 {
                            0
                        } else {
                            i16::from(above[(x - 1) * 3 + c])
                        };
                        let guess = (i16::from(left[c]) + up - corner).clamp(0, 255) as u8;
                        left[c] = row[x * 3 + c].wrapping_add(guess);
                    }
                    pixels[x][..3].copy_from_slice(&left);
                }
                // This row is the next one's above.
                for (rgb, p) in above.as_chunks_mut::<3>().0.iter_mut().zip(pixels) {
                    rgb.copy_from_slice(&p[..3]);
                }
            }
        }
        Ok(())
    }

    /// Ends a basic rect: the rest of its bytes must inflate to nothing.
    pub fn end(&mut self, reader: &mut Reader) -> Result<(), ReadError> {
        match self.data {
            Data::Stream(i) => self.flow.end(&mut self.streams[i], reader),
            Data::Small { at, len } if at == len => Ok(()),
            Data::Small { .. } => Err(violation("a Tight rect's data runs past its rows")),
        }
    }
}

fn read_u8(reader: &mut Reader) -> Result<u8, ReadError> {
    let mut b = [0u8; 1];
    reader.exact(&mut b)?;
    Ok(b[0])
}

fn tpixel(reader: &mut Reader) -> Result<[u8; 3], ReadError> {
    let mut p = [0u8; 3];
    reader.exact(&mut p)?;
    Ok(p)
}

/// A compact length: 7 bits a byte, low first, while the top bit is set; the third byte's 8.
fn compact_length(reader: &mut Reader) -> Result<u64, ReadError> {
    let mut len = 0u64;
    for i in 0..3 {
        let b = read_u8(reader)?;
        if i == 2 {
            return Ok(len | u64::from(b) << 14);
        }
        len |= u64::from(b & 0x7f) << (7 * i);
        if b & 0x80 == 0 {
            break;
        }
    }
    Ok(len)
}
