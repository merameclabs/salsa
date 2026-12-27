//! The picture `salsa encode` reads: the sealed memfd's checks, the scaling
//! of desktops beyond H.264's limits, and the conversion into I420: BT.709 at full range, or
//! BT.601 at limited range for the GPU broker's software stand-in, which also scales
//! into its own surfaces with [`scale_into`].
//!
//! The memfd is read only with `pread`, and only the rects a `Picture` names, widened to whole
//! f × f blocks and 2 × 2 chroma cells. It is never mapped.

use std::fs::File;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;

use nix::fcntl::{FcntlArg, SealFlag, fcntl};
use salsa_ipc::encode::VideoColor;
use salsa_ipc::picture::Rect;

/// The largest side `Geometry` may name.
pub const MAX_SIDE: u16 = 8192;

/// The seals the memfd must have.
fn required_seals() -> SealFlag {
    SealFlag::F_SEAL_SHRINK | SealFlag::F_SEAL_GROW | SealFlag::F_SEAL_SEAL
}

/// The memfd of one geometry, checked: sealed, and exactly width × height × 4 bytes.
#[derive(Debug)]
pub struct Memfd {
    file: File,
    pub width: u16,
    pub height: u16,
}

impl Memfd {
    /// Checks `fd` against `Geometry{width, height}`. The error is `bad picture memfd`'s detail.
    pub fn check(fd: OwnedFd, width: u16, height: u16) -> Result<Self, String> {
        if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
            return Err(format!(
                "a geometry of {width}x{height}: each side must be 1-{MAX_SIDE}"
            ));
        }
        let file = File::from(fd);
        let seals = fcntl(&file, FcntlArg::F_GET_SEALS)
            .map_err(|e| format!("F_GET_SEALS: {e} (not a sealable memfd)"))?;
        let seals = SealFlag::from_bits_truncate(seals);
        if !seals.contains(required_seals()) {
            return Err(format!(
                "seals {seals:?}: F_SEAL_SHRINK, F_SEAL_GROW and F_SEAL_SEAL are required"
            ));
        }
        let size = file.metadata().map_err(|e| format!("fstat: {e}"))?.len();
        let want = u64::from(width) * u64::from(height) * 4;
        if size != want {
            return Err(format!("{size} bytes, not {want} for {width}x{height}"));
        }
        Ok(Self {
            file,
            width,
            height,
        })
    }

    /// Reads row `y`'s pixels from column `x0` to `x1` (exclusive) into `out`.
    pub fn read_row(&self, y: u32, x0: u32, x1: u32, out: &mut Vec<u8>) -> std::io::Result<()> {
        out.resize(((x1 - x0) * 4) as usize, 0);
        let at = (u64::from(y) * u64::from(self.width) + u64::from(x0)) * 4;
        self.file.read_exact_at(out, at)
    }

    /// Reads rows `y0` to `y1` (exclusive) whole into `out`, in one read.
    pub fn read_rows(&self, y0: u32, y1: u32, out: &mut Vec<u8>) -> std::io::Result<()> {
        let stride = usize::from(self.width) * 4;
        out.resize((y1 - y0) as usize * stride, 0);
        self.file.read_exact_at(out, u64::from(y0) * stride as u64)
    }
}

/// A surface no wider than this many bytes a row is read whole rows at a time, [`BLOCK_ROWS`] to
/// a read, whatever the area's width; a wider one where the area is half its width or more. A
/// read of the memfd costs about what copying 8 kB does, so a row of 1280 pixels read whole
/// (5 kB) costs less than the read that would fetch a part of it: a dragged window's damage was
/// 880 reads a picture, and three fifths of the time its conversion took.
const WHOLE_ROWS: usize = 8192;
const BLOCK_ROWS: u32 = 32;

/// Whether columns `x0` to `x1` of an unscaled surface's rows are read as whole rows.
fn whole_rows(g: &Geometry, x0: u32, x1: u32) -> bool {
    let stride = usize::from(g.width) * 4;
    stride <= WHOLE_ROWS || (x1.saturating_sub(x0) as usize * 4) * 2 >= stride
}

/// How a surface becomes the encoded picture: the whole-factor fit, which lives in
/// `salsa_ipc::encode` so that the edge's frame budget uses the same rule.
pub use salsa_ipc::encode::Geometry;

/// Y, Cb and Cr of one RGB colour, BT.709 full range, each rounded and clamped.
pub fn bt709(r: f32, g: f32, b: f32) -> (u8, u8, u8) {
    let y = luma(r, g, b);
    (
        clamp(y),
        clamp((b - y) / 1.8556 + 128.0),
        clamp((r - y) / 1.5748 + 128.0),
    )
}

/// Y = 0.2126 R + 0.7152 G + 0.0722 B.
pub fn luma(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Y, Cb and Cr of one RGB colour (0–255 each), BT.601 at limited range, as NVENC converts RGB
/// input: Y = 16 + 219 · Y′, Cb = 128 + 224 · (B′ − Y′) / 1.772, Cr = 128 +
/// 224 · (R′ − Y′) / 1.402, with Y′ = 0.299 R′ + 0.587 G′ + 0.114 B′ and R′, G′, B′ in 0–1, each
/// rounded and clamped.
pub fn bt601_limited(r: f32, g: f32, b: f32) -> (u8, u8, u8) {
    let (r, g, b) = (r / 255.0, g / 255.0, b / 255.0);
    let y = luma601(r, g, b);
    (
        clamp(16.0 + 219.0 * y),
        clamp(128.0 + 224.0 * (b - y) / 1.772),
        clamp(128.0 + 224.0 * (r - y) / 1.402),
    )
}

/// Y′ = 0.299 R′ + 0.587 G′ + 0.114 B′.
fn luma601(r: f32, g: f32, b: f32) -> f32 {
    0.299 * r + 0.587 * g + 0.114 * b
}

/// `v` rounded to the nearest whole number (a half away from zero) and clamped to a byte: what
/// `v.round().clamp(0.0, 255.0) as u8` gives, for every `v`.
///
/// Without `round`: where the target has no instruction for it (x86-64 before SSE4.1, the
/// x86-64 Salsa is built for) it is a call into libm for every sample, 21 of them in the
/// compiled loop of a row's Y, and none so. (aarch64 has the instruction: there a 1280 × 800
/// picture converts in 0.77 ns a pixel so, 0.72 with it.) Clamped first, `v` is in 0–255, where
/// its whole part and what is left of it are exact, and rounding is the whole part and one more
/// from a half up.
#[inline(always)]
fn clamp(v: f32) -> u8 {
    let v = v.clamp(0.0, 255.0);
    let whole = v as i32;
    (whole + i32::from(v - whole as f32 >= 0.5)) as u8
}

/// The picture area a surface rect touches, widened to whole f × f blocks and 2 × 2 chroma
/// cells: (x0, y0, x1, y1) in picture pixels, with x1 and y1 at most the picture's sides.
pub fn damage_area(g: &Geometry, rect: Rect) -> (u32, u32, u32, u32) {
    let f = u32::from(g.scale);
    let x0 = (u32::from(rect.x) / f) & !1;
    let y0 = (u32::from(rect.y) / f) & !1;
    let x1 = (rect.right().div_ceil(f).next_multiple_of(2)).min(u32::from(g.picture_width));
    let y1 = (rect.bottom().div_ceil(f).next_multiple_of(2)).min(u32::from(g.picture_height));
    (x0, y0, x1, y1)
}

/// Buffers [`scale_into`] reuses between calls.
#[derive(Debug, Default)]
pub struct Scratch {
    /// A row read from the memfd.
    row: Vec<u8>,
    /// Per-column sums of one block row, for scaling.
    sums: Vec<u32>,
    /// A scaled row's means.
    mean: Vec<u8>,
}

/// Reads the picture's `area` from the memfd, a row at a time: `row(py, rgba)` gets picture row
/// `py`'s pixels from column x0 to x1 as R, G, B and A bytes, each the mean of its f × f surface
/// block, clipped at the surface's edges. The memfd is read only with `pread`.
pub fn scale_rows<E: From<std::io::Error>>(
    memfd: &Memfd,
    g: &Geometry,
    (x0, y0, x1, y1): (u32, u32, u32, u32),
    scratch: &mut Scratch,
    mut row: impl FnMut(u32, &[u8]) -> Result<(), E>,
) -> Result<(), E> {
    let f = u32::from(g.scale);
    let (sw, sh) = (u32::from(g.width), u32::from(g.height));
    let (sx0, sx1) = (x0 * f, (x1 * f).min(sw));
    let stride = sw as usize * 4;
    let (at, len) = (sx0 as usize * 4, (sx1 - sx0) as usize * 4);
    if f == 1 && whole_rows(g, x0, x1) {
        let mut py = y0;
        while py < y1 {
            let end = (py + BLOCK_ROWS).min(y1);
            memfd.read_rows(py, end, &mut scratch.row)?;
            for (i, whole) in scratch.row.chunks_exact(stride).enumerate() {
                row(py + i as u32, &whole[at..at + len])?;
            }
            py = end;
        }
        return Ok(());
    }
    for py in y0..y1 {
        let (sy0, sy1) = (py * f, ((py + 1) * f).min(sh));
        if f == 1 {
            memfd.read_row(sy0, sx0, sx1, &mut scratch.row)?;
            row(py, &scratch.row)?;
            continue;
        }
        let n = ((x1 - x0) * 4) as usize;
        scratch.sums.clear();
        scratch.sums.resize(n, 0);
        for sy in sy0..sy1 {
            memfd.read_row(sy, sx0, sx1, &mut scratch.row)?;
            for (i, px) in scratch.row.as_chunks::<4>().0.iter().enumerate() {
                let at = i / f as usize * 4;
                for (sum, &v) in scratch.sums[at..at + 4].iter_mut().zip(px) {
                    *sum += u32::from(v);
                }
            }
        }
        let rows = sy1 - sy0;
        scratch.mean.clear();
        for i in 0..(x1 - x0) as usize {
            let px = x0 + i as u32;
            let cols = ((px + 1) * f).min(sw) - px * f;
            let count = rows * cols;
            for c in 0..4 {
                scratch
                    .mean
                    .push(((scratch.sums[i * 4 + c] + count / 2) / count) as u8);
            }
        }
        row(py, &scratch.mean)?;
    }
    Ok(())
}

/// Fills the picture's `area` in `dst` from the memfd ([`scale_rows`]). `dst` holds the picture's
/// pixels at `bpp` bytes each (3: R, G, B; 4: R, G, B and A, as the memfd and NVENC's ABGR have
/// them), rows `pitch` bytes apart from its top-left pixel.
pub fn scale_into(
    memfd: &Memfd,
    g: &Geometry,
    area: (u32, u32, u32, u32),
    dst: &mut [u8],
    pitch: usize,
    bpp: usize,
    scratch: &mut Scratch,
) -> std::io::Result<()> {
    let (x0, x1) = (area.0 as usize, area.2 as usize);
    scale_rows(memfd, g, area, scratch, |py, rgba: &[u8]| {
        let out = &mut dst[py as usize * pitch + x0 * bpp..py as usize * pitch + x1 * bpp];
        if bpp == 4 {
            out.copy_from_slice(rgba);
        } else if bpp == 3 {
            for (o, i) in (out.as_chunks_mut::<3>().0.iter_mut()).zip(rgba.as_chunks::<4>().0) {
                *o = [i[0], i[1], i[2]];
            }
        } else {
            for (o, i) in out.chunks_exact_mut(bpp).zip(rgba.as_chunks::<4>().0) {
                o.copy_from_slice(&i[..bpp]);
            }
        }
        Ok::<(), std::io::Error>(())
    })
}

/// An RGB picture to convert from: `picture_width` × `picture_height` pixels at `bpp` bytes each
/// (R, G, B first), rows `pitch` bytes apart.
#[derive(Debug, Clone, Copy)]
pub struct RgbSource<'a> {
    pub data: &'a [u8],
    pub pitch: usize,
    pub bpp: usize,
}

/// The I420 picture the encoder takes, and the RGB picture it is made from.
#[derive(Debug)]
pub struct I420 {
    pub geometry: Geometry,
    /// The matrix and range of the conversion: BT.709 at full range for `salsa
    /// encode`, BT.601 at limited range for the GPU broker's software stand-in.
    pub color: VideoColor,
    /// The picture's RGB, picture_width × picture_height × 3, when this I420 holds its own.
    rgb: Vec<u8>,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
    scratch: Scratch,
}

impl I420 {
    /// A black picture of `geometry`, BT.709 at full range, with an RGB picture of its own.
    pub fn new(geometry: Geometry) -> Self {
        Self::with_color(geometry, VideoColor::Bt709Full, true)
    }

    /// A black picture of `geometry` converted at `color`; with an RGB picture of its own when
    /// `own_rgb` (for [`I420::update`]), else converted from another's ([`I420::convert_from`]).
    pub fn with_color(geometry: Geometry, color: VideoColor, own_rgb: bool) -> Self {
        let (cw, ch) = (
            usize::from(geometry.coded_width),
            usize::from(geometry.coded_height),
        );
        let picture = usize::from(geometry.picture_width) * usize::from(geometry.picture_height);
        let (black, _, _) = Self::yuv(color, 0.0, 0.0, 0.0);
        Self {
            geometry,
            color,
            rgb: if own_rgb {
                vec![0; picture * 3]
            } else {
                Vec::new()
            },
            y: vec![black; cw * ch],
            u: vec![128; cw / 2 * (ch / 2)],
            v: vec![128; cw / 2 * (ch / 2)],
            scratch: Scratch::default(),
        }
    }

    fn yuv(color: VideoColor, r: f32, g: f32, b: f32) -> (u8, u8, u8) {
        match color {
            VideoColor::Bt709Full => bt709(r, g, b),
            VideoColor::Bt601Limited => bt601_limited(r, g, b),
        }
    }

    /// Reads `damage` (surface rects, each within it) from the memfd into its own RGB picture
    /// and converts it. The rects are widened to whole f × f blocks and 2 × 2 chroma cells, and
    /// the padding follows the picture's last column and row.
    ///
    /// The rects that are read whole rows at a time ([`whole_rows`]) are read together, each
    /// row of the memfd once however many of them it crosses: a dragged window's damage is a
    /// rect down each of its sides and more between, and read a rect at a time its rows were
    /// read twice over (1,152 rows for the 640 they cross, the reads 0.30 ms of the 0.55 ms a
    /// 1280 × 800 picture's update took).
    pub fn update(&mut self, memfd: &Memfd, damage: &[Rect]) -> std::io::Result<()> {
        let g = self.geometry;
        let pitch = usize::from(g.picture_width) * 3;
        let areas: Vec<_> = damage.iter().map(|r| damage_area(&g, *r)).collect();
        let together = |a: &(u32, u32, u32, u32)| g.scale == 1 && whole_rows(&g, a.0, a.2);
        // The rows those rects cross, in order, as spans that don't meet.
        let mut spans: Vec<(u32, u32)> = (areas.iter().filter(|a| together(a)))
            .filter(|a| a.0 < a.2 && a.1 < a.3)
            .map(|a| (a.1, a.3))
            .collect();
        spans.sort_unstable();
        let mut rows: Vec<(u32, u32)> = Vec::with_capacity(spans.len());
        for (y0, y1) in spans {
            match rows.last_mut() {
                Some(last) if y0 <= last.1 => last.1 = last.1.max(y1),
                _ => rows.push((y0, y1)),
            }
        }
        let stride = usize::from(g.width) * 4;
        for (y0, y1) in rows {
            let mut py = y0;
            while py < y1 {
                let end = (py + BLOCK_ROWS).min(y1);
                memfd.read_rows(py, end, &mut self.scratch.row)?;
                for a in areas.iter().filter(|a| together(a)) {
                    let (x0, x1) = (a.0 as usize, a.2 as usize);
                    for y in py.max(a.1)..end.min(a.3) {
                        let from = &self.scratch.row[(y - py) as usize * stride..][x0 * 4..x1 * 4];
                        let to = &mut self.rgb[y as usize * pitch..][x0 * 3..x1 * 3];
                        for (o, i) in
                            (to.as_chunks_mut::<3>().0.iter_mut()).zip(from.as_chunks::<4>().0)
                        {
                            *o = [i[0], i[1], i[2]];
                        }
                    }
                }
                py = end;
            }
        }
        for area in areas {
            if !together(&area) {
                scale_into(memfd, &g, area, &mut self.rgb, pitch, 3, &mut self.scratch)?;
            }
            let rgb = std::mem::take(&mut self.rgb);
            self.convert_from(
                RgbSource {
                    data: &rgb,
                    pitch,
                    bpp: 3,
                },
                area,
            );
            self.rgb = rgb;
        }
        Ok(())
    }

    /// Converts `src`'s `area` (picture pixels, as [`damage_area`] gives it) into Y, Cb and Cr.
    /// Where it reaches the picture's last column or row, the padding beyond repeats them.
    ///
    /// A row at a time, over slices: a drag's or a scroll's damage is half a million pixels
    /// thirty times a second, and a pixel looked up by its coordinates (each clamped to the
    /// picture, each read checked) took four times as long as its arithmetic.
    pub fn convert_from(&mut self, src: RgbSource<'_>, (x0, y0, x1, y1): (u32, u32, u32, u32)) {
        let g = self.geometry;
        let (pw, ph) = (usize::from(g.picture_width), usize::from(g.picture_height));
        let (cw, ch) = (usize::from(g.coded_width), usize::from(g.coded_height));
        let (x0, y0) = (x0 as usize, y0 as usize);
        let x1 = if x1 as usize >= pw { cw } else { x1 as usize };
        let y1 = if y1 as usize >= ph { ch } else { y1 as usize };
        if x0 >= x1.min(pw) || y0 >= y1 {
            return;
        }
        let (color, bpp) = (self.color, src.bpp);
        // The picture's own columns of the area; the padding's repeat its last.
        let own = x1.min(pw);
        let row_of = |y: usize| &src.data[y.min(ph - 1) * src.pitch..][..pw * bpp];
        for y in y0..y1 {
            let row = row_of(y);
            let (out, pad) = self.y[y * cw + x0..y * cw + x1].split_at_mut(own - x0);
            match bpp {
                3 => luma_row::<3>(color, &row[x0 * 3..own * 3], out),
                4 => luma_row::<4>(color, &row[x0 * 4..own * 4], out),
                _ => {
                    for (o, p) in out.iter_mut().zip(row[x0 * bpp..].chunks_exact(bpp)) {
                        *o = luma_of(color, p[0], p[1], p[2]);
                    }
                }
            }
            let last = &row[(pw - 1) * bpp..];
            pad.fill(luma_of(color, last[0], last[1], last[2]));
        }
        let half = cw / 2;
        // The chroma cells whose four pixels are the picture's own, and those at its edge.
        let (cx0, cx1) = (x0 / 2, x1.div_ceil(2));
        let whole = cx1.min(pw / 2);
        for cy in y0 / 2..y1.div_ceil(2) {
            let (top, bottom) = (row_of(2 * cy), row_of(2 * cy + 1));
            let at = cy * half;
            let (u, v) = (
                &mut self.u[at + cx0..at + whole],
                &mut self.v[at + cx0..at + whole],
            );
            let cells = cx0 * 2 * bpp..whole * 2 * bpp;
            match bpp {
                3 => chroma_row::<3>(color, &top[cells.clone()], &bottom[cells], u, v),
                4 => chroma_row::<4>(color, &top[cells.clone()], &bottom[cells], u, v),
                _ => {
                    let pairs = (top[cells.clone()].chunks_exact(2 * bpp))
                        .zip(bottom[cells].chunks_exact(2 * bpp));
                    for ((u, v), (t, b)) in u.iter_mut().zip(v.iter_mut()).zip(pairs) {
                        let sum = |c: usize| {
                            u32::from(t[c])
                                + u32::from(t[bpp + c])
                                + u32::from(b[c])
                                + u32::from(b[bpp + c])
                        };
                        (*u, *v) = chroma_of(color, sum(0), sum(1), sum(2));
                    }
                }
            }
            for cx in whole.max(cx0)..cx1 {
                let (xa, xb) = ((2 * cx).min(pw - 1) * bpp, (2 * cx + 1).min(pw - 1) * bpp);
                let sum = |c: usize| {
                    u32::from(top[xa + c])
                        + u32::from(top[xb + c])
                        + u32::from(bottom[xa + c])
                        + u32::from(bottom[xb + c])
                };
                (self.u[at + cx], self.v[at + cx]) = chroma_of(color, sum(0), sum(1), sum(2));
            }
        }
    }
}

/// Y of one pixel.
#[inline(always)]
fn luma_of(color: VideoColor, r: u8, g: u8, b: u8) -> u8 {
    let (r, g, b) = (f32::from(r), f32::from(g), f32::from(b));
    match color {
        VideoColor::Bt709Full => clamp(luma(r, g, b)),
        VideoColor::Bt601Limited => bt601_limited(r, g, b).0,
    }
}

/// Cb and Cr of a 2 × 2 cell, from the sums of its four pixels' R, G and B: of their mean.
#[inline(always)]
fn chroma_of(color: VideoColor, r: u32, g: u32, b: u32) -> (u8, u8) {
    let (r, g, b) = (r as f32 / 4.0, g as f32 / 4.0, b as f32 / 4.0);
    let (_, cb, cr) = match color {
        VideoColor::Bt709Full => bt709(r, g, b),
        VideoColor::Bt601Limited => bt601_limited(r, g, b),
    };
    (cb, cr)
}

/// A row's Y, from pixels of `B` bytes each (R, G, B first).
fn luma_row<const B: usize>(color: VideoColor, row: &[u8], out: &mut [u8]) {
    for (o, p) in out.iter_mut().zip(row.as_chunks::<B>().0) {
        *o = luma_of(color, p[0], p[1], p[2]);
    }
}

/// A row of chroma cells, from the two rows of pixels (`B` bytes each) they cover.
fn chroma_row<const B: usize>(
    color: VideoColor,
    top: &[u8],
    bottom: &[u8],
    u: &mut [u8],
    v: &mut [u8],
) {
    let pairs = (top.as_chunks::<B>().0.as_chunks::<2>().0.iter())
        .zip(bottom.as_chunks::<B>().0.as_chunks::<2>().0);
    for ((u, v), (t, b)) in u.iter_mut().zip(v.iter_mut()).zip(pairs) {
        let sum = |c: usize| {
            u32::from(t[0][c]) + u32::from(t[1][c]) + u32::from(b[0][c]) + u32::from(b[1][c])
        };
        (*u, *v) = chroma_of(color, sum(0), sum(1), sum(2));
    }
}

#[cfg(feature = "h264")]
impl openh264::formats::YUVSource for I420 {
    fn dimensions(&self) -> (usize, usize) {
        (
            usize::from(self.geometry.coded_width),
            usize::from(self.geometry.coded_height),
        )
    }

    fn strides(&self) -> (usize, usize, usize) {
        let w = usize::from(self.geometry.coded_width);
        (w, w / 2, w / 2)
    }

    fn y(&self) -> &[u8] {
        &self.y
    }

    fn u(&self) -> &[u8] {
        &self.u
    }

    fn v(&self) -> &[u8] {
        &self.v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nix::fcntl::FcntlArg;

    /// The conversion a pixel at a time, by its coordinates: what [`I420::convert_from`] must
    /// give, byte for byte.
    fn by_pixels(i: &mut I420, src: RgbSource<'_>, (x0, y0, mut x1, mut y1): (u32, u32, u32, u32)) {
        let g = i.geometry;
        let (pw, ph) = (u32::from(g.picture_width), u32::from(g.picture_height));
        let (cw, ch) = (u32::from(g.coded_width), u32::from(g.coded_height));
        if x1 >= pw {
            x1 = cw;
        }
        if y1 >= ph {
            y1 = ch;
        }
        let at = |x: u32, y: u32| -> (f32, f32, f32) {
            let i = y.min(ph - 1) as usize * src.pitch + x.min(pw - 1) as usize * src.bpp;
            (
                f32::from(src.data[i]),
                f32::from(src.data[i + 1]),
                f32::from(src.data[i + 2]),
            )
        };
        for y in y0..y1 {
            for x in x0..x1 {
                let (r, g, b) = at(x, y);
                i.y[(y * cw + x) as usize] = I420::yuv(i.color, r, g, b).0;
            }
        }
        let half = cw / 2;
        for cy in y0 / 2..y1.div_ceil(2) {
            for cx in x0 / 2..x1.div_ceil(2) {
                let (mut r, mut g, mut b) = (0.0, 0.0, 0.0);
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let p = at(2 * cx + dx, 2 * cy + dy);
                    r += p.0;
                    g += p.1;
                    b += p.2;
                }
                let (_, cb, cr) = I420::yuv(i.color, r / 4.0, g / 4.0, b / 4.0);
                i.u[(cy * half + cx) as usize] = cb;
                i.v[(cy * half + cx) as usize] = cr;
            }
        }
    }

    /// A row at a time gives what a pixel at a time gives: for both colours, 3 and 4 bytes a
    /// pixel, a pitch wider than the picture, a picture of odd sides (whose padding repeats its
    /// last column and row), and areas at its corners, in its middle and of all of it.
    #[test]
    fn a_row_at_a_time_converts_as_a_pixel_at_a_time_does() {
        let mut seed = 0x2545_f491u32;
        for (w, h) in [(64u16, 48u16), (37, 21), (2, 2), (130, 7)] {
            let g = Geometry::of(w, h);
            let (pw, ph) = (u32::from(g.picture_width), u32::from(g.picture_height));
            for color in [VideoColor::Bt709Full, VideoColor::Bt601Limited] {
                for bpp in [3usize, 4] {
                    let pitch = usize::from(g.picture_width) * bpp + 5;
                    let mut data = vec![0u8; pitch * usize::from(g.picture_height)];
                    for b in &mut data {
                        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        *b = (seed >> 24) as u8;
                    }
                    let src = RgbSource {
                        data: &data,
                        pitch,
                        bpp,
                    };
                    let areas = [
                        (0, 0, pw.next_multiple_of(2).min(pw), ph),
                        (0, 0, 2.min(pw), 2.min(ph)),
                        (pw.saturating_sub(3) & !1, ph.saturating_sub(3) & !1, pw, ph),
                        (
                            (pw / 4) & !1,
                            (ph / 4) & !1,
                            (pw / 2).next_multiple_of(2).min(pw),
                            ph / 2,
                        ),
                        (0, ph.saturating_sub(1) & !1, pw, ph),
                    ];
                    for area in areas {
                        let mut fast = I420::with_color(g, color, false);
                        let mut slow = I420::with_color(g, color, false);
                        fast.convert_from(src, area);
                        by_pixels(&mut slow, src, area);
                        let what = format!("{w}x{h} {color:?} bpp {bpp} area {area:?}");
                        assert_eq!(fast.y, slow.y, "{what}: Y");
                        assert_eq!(fast.u, slow.u, "{what}: Cb");
                        assert_eq!(fast.v, slow.v, "{what}: Cr");
                    }
                }
            }
        }
    }

    /// The rounding without `round` is `round`'s, for every sample a conversion can make and
    /// those it can't: each side of every half from under 0 to over 255, steps of a 1024th
    /// between, and what is no number.
    #[test]
    fn rounding_without_round_is_round_s() {
        let round = |v: f32| v.round().clamp(0.0, 255.0) as u8;
        for half in -8..=520 {
            let at = half as f32 / 2.0;
            let (mut under, mut over) = (at, at);
            assert_eq!(clamp(at), round(at), "{at}");
            for _ in 0..4 {
                (under, over) = (under.next_down(), over.next_up());
                assert_eq!(clamp(under), round(under), "{under:e}");
                assert_eq!(clamp(over), round(over), "{over:e}");
            }
        }
        for i in -4 * 1024..260 * 1024 {
            let v = i as f32 / 1024.0;
            assert_eq!(clamp(v), round(v), "{v}");
        }
        for v in [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            -0.0,
            1e30,
            -1e30,
            f32::MIN_POSITIVE,
        ] {
            assert_eq!(clamp(v), round(v), "{v}");
        }
        // And BT.709's Y, Cb and Cr of colours across the cube, in the quarters a cell's mean
        // of four pixels has.
        let exact = |r: f32, g: f32, b: f32| {
            let y = luma(r, g, b);
            [y, (b - y) / 1.8556 + 128.0, (r - y) / 1.5748 + 128.0].map(round)
        };
        for r in (0..=1020).step_by(15) {
            for g in (0..=1020).step_by(17) {
                for b in (0..=1020).step_by(3) {
                    let (r, g, b) = (r as f32 / 4.0, g as f32 / 4.0, b as f32 / 4.0);
                    let (y, cb, cr) = bt709(r, g, b);
                    assert_eq!([y, cb, cr], exact(r, g, b), "({r}, {g}, {b})");
                }
            }
        }
    }

    /// A sealed memfd of `width` × `height` pixels, holding `rgba`.
    fn memfd_of(width: u16, height: u16, rgba: &[u8]) -> Memfd {
        use nix::sys::memfd::{MFdFlags, memfd_create};
        use std::os::unix::fs::FileExt;
        let fd = memfd_create("test", MFdFlags::MFD_CLOEXEC | MFdFlags::MFD_ALLOW_SEALING).unwrap();
        let file = File::from(fd);
        file.set_len(rgba.len() as u64).unwrap();
        file.write_all_at(rgba, 0).unwrap();
        fcntl(&file, FcntlArg::F_ADD_SEALS(required_seals())).unwrap();
        Memfd::check(file.into(), width, height).unwrap()
    }

    /// Rects that share rows are read together, and the picture is what each rect by itself
    /// makes it: the damage's pixels are the memfd's, and no other pixel changes. On a surface
    /// narrow enough for whole rows always, and on one so wide that only a wide rect is.
    #[test]
    fn rects_that_share_rows_update_as_each_alone_does() {
        let mut seed = 0x9e37_79b9u32;
        let mut noise = |n: usize| -> Vec<u8> {
            (0..n)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 24) as u8
                })
                .collect()
        };
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        for (w, h) in [(200u16, 120u16), (2200, 80)] {
            let g = Geometry::of(w, h);
            assert_eq!(g.scale, 1);
            let whole = [rect(0, 0, w, h)];
            let (old, new) = (
                noise(w as usize * h as usize * 4),
                noise(w as usize * h as usize * 4),
            );
            // Down both sides of a window and across its top, a rect inside another's rows, one
            // that is the same rows again, one apart from all, and (on the wide surface) one
            // wide enough to be read as whole rows beside ones that aren't.
            let damage = [
                rect(16, 8, 10, 70),
                rect(150, 8, 34, 70),
                rect(26, 8, 124, 12),
                rect(64, 30, 7, 9),
                rect(150, 8, 34, 70),
                rect(3, 100, 5, 3),
                rect(40, 20, w - 60, 50),
            ];
            let mut together = I420::new(g);
            together.update(&memfd_of(w, h, &old), &whole).unwrap();
            let mut alone = I420::new(g);
            alone.update(&memfd_of(w, h, &old), &whole).unwrap();
            let memfd = memfd_of(w, h, &new);
            together.update(&memfd, &damage).unwrap();
            for r in damage {
                alone.update(&memfd, &[r]).unwrap();
            }
            assert_eq!(together.y, alone.y, "{w}x{h}: Y");
            assert_eq!(together.u, alone.u, "{w}x{h}: Cb");
            assert_eq!(together.v, alone.v, "{w}x{h}: Cr");
            assert_eq!(together.rgb, alone.rgb, "{w}x{h}: RGB");
            // And the damage's pixels are the new picture's, the others the old one's.
            let mut all_new = I420::new(g);
            all_new.update(&memfd, &whole).unwrap();
            let mut all_old = I420::new(g);
            all_old.update(&memfd_of(w, h, &old), &whole).unwrap();
            let cw = usize::from(g.coded_width);
            for y in 0..usize::from(h) {
                for x in 0..usize::from(w) {
                    let inside = damage.iter().any(|r| {
                        let a = damage_area(&g, *r);
                        (a.0 as usize..a.2 as usize).contains(&x)
                            && (a.1 as usize..a.3 as usize).contains(&y)
                    });
                    let want = if inside { &all_new } else { &all_old };
                    assert_eq!(
                        together.y[y * cw + x],
                        want.y[y * cw + x],
                        "{w}x{h} ({x}, {y})"
                    );
                }
            }
        }
    }
}
