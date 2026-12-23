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

fn clamp(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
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
    pub fn update(&mut self, memfd: &Memfd, damage: &[Rect]) -> std::io::Result<()> {
        let g = self.geometry;
        let pitch = usize::from(g.picture_width) * 3;
        for rect in damage {
            let area = damage_area(&g, *rect);
            scale_into(memfd, &g, area, &mut self.rgb, pitch, 3, &mut self.scratch)?;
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
    pub fn convert_from(
        &mut self,
        src: RgbSource<'_>,
        (x0, y0, mut x1, mut y1): (u32, u32, u32, u32),
    ) {
        let g = self.geometry;
        let (pw, ph) = (u32::from(g.picture_width), u32::from(g.picture_height));
        let (cw, ch) = (u32::from(g.coded_width), u32::from(g.coded_height));
        if x1 >= pw {
            x1 = cw;
        }
        if y1 >= ph {
            y1 = ch;
        }
        let color = self.color;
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
                self.y[(y * cw + x) as usize] = match color {
                    VideoColor::Bt709Full => clamp(luma(r, g, b)),
                    VideoColor::Bt601Limited => bt601_limited(r, g, b).0,
                };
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
                let (_, cb, cr) = Self::yuv(color, r / 4.0, g / 4.0, b / 4.0);
                self.u[(cy * half + cx) as usize] = cb;
                self.v[(cy * half + cx) as usize] = cr;
            }
        }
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
