//! What the viewers show: OpenH264 is given only what
//! changed. Its input is the stream's reference (its last access unit, decoded: the picture every
//! viewer's decoder shows) wherever the picture hasn't changed since refinement last settled it,
//! and the picture itself in the 16 × 16 blocks that did.
//!
//! Without it, OpenH264's rate control, which a desktop's small changes leave far under its
//! bitrate, lowers the QP to its floor, and at that QP an unchanged but noisy area (a wallpaper's
//! gradient, dithered) never converges: every access unit, a typed key's or a refinement of a
//! still picture, coded the same residual again. On the Guacamole pair's Xfce desktop that was
//! about 2.2 kB an access unit, where the key's own change takes about 100 bytes; given the
//! reference there, the encoder has nothing to code and skips those blocks. The picture viewers
//! see is the same: refinement still sharpens every block that changed, until the stream ends it
//! ([`crate::stream::Refine`]), and a key frame is encoded from the picture whole.
//!
//! Nor is a picture refined that needs none: once every changed block decodes within
//! [`GOOD_MSE`] of the picture, the blocks are settled at once. A typed key, which the rate
//! control's low QP codes nearly losslessly, is then one access unit, not two.

use openh264::decoder::Decoder;
use openh264::formats::YUVSource;

use crate::picture::{Geometry, I420, damage_area};

/// A block's side, in picture pixels: a macroblock's.
pub const BLOCK: u32 = 16;

/// The largest picture given only what changed, in pixels: 2560 × 1600. The decoder holds about
/// as much as the encoder (94 MB at 3840 × 2160), which a 4K native rung and its watch rung
/// together can't afford within `salsa encode`'s 256 MiB; a larger picture is encoded whole, as
/// before this module.
pub const MAX_PIXELS: u32 = 2560 * 1600;

/// Whether a picture of `geometry` is given only what changed.
pub fn applies(geometry: &Geometry) -> bool {
    u32::from(geometry.coded_width) * u32::from(geometry.coded_height) <= MAX_PIXELS
}

/// A changed block that decodes within this mean squared error of the picture (Y, Cb and Cr
/// samples together: 48 dB) needs no refinement.
pub const GOOD_MSE: u64 = 1;

/// The reference, the encoder's input made from it, and which blocks changed.
pub struct Shown {
    geometry: Geometry,
    /// The input: the reference, with the changed blocks' pixels of the picture. It holds the
    /// reference only while `reference` is true.
    input: I420,
    reference: bool,
    decoder: Option<Decoder>,
    /// Blocks across and down.
    across: usize,
    down: usize,
    /// Per block, row by row: changed since refinement last settled it.
    changed: Vec<bool>,
}

impl Shown {
    pub fn new(geometry: Geometry, picture: &I420) -> Self {
        let across = u32::from(geometry.coded_width).div_ceil(BLOCK) as usize;
        let down = u32::from(geometry.coded_height).div_ceil(BLOCK) as usize;
        Self {
            geometry,
            input: I420::with_color(geometry, picture.color, false),
            reference: false,
            decoder: None,
            across,
            down,
            changed: vec![true; across * down],
        }
    }

    /// The picture's `area` (picture pixels, as [`damage_area`] gives it) changed.
    pub fn damaged(&mut self, area: (u32, u32, u32, u32)) {
        let (x0, y0, x1, y1) = area;
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let (bx0, by0) = ((x0 / BLOCK) as usize, (y0 / BLOCK) as usize);
        let bx1 = (x1.div_ceil(BLOCK) as usize).min(self.across);
        let by1 = (y1.div_ceil(BLOCK) as usize).min(self.down);
        for by in by0..by1 {
            self.changed[by * self.across + bx0..by * self.across + bx1].fill(true);
        }
    }

    /// The surface rects of a picture changed: [`Shown::damaged`] of each one's area.
    pub fn damaged_rects(&mut self, rects: &[salsa_ipc::picture::Rect]) {
        for r in rects {
            self.damaged(damage_area(&self.geometry, *r));
        }
    }

    /// Refinement ended: every block is as good as the stream makes it.
    pub fn settled(&mut self) {
        self.changed.fill(false);
    }

    /// The blocks changed since refinement last settled them.
    pub fn changed(&self) -> usize {
        self.changed.iter().filter(|c| **c).count()
    }

    /// The input for an access unit that isn't a key frame: the reference with the changed
    /// blocks of `picture`; `picture` itself when there is no reference.
    pub fn input<'a>(&'a mut self, picture: &'a I420) -> &'a I420 {
        if !self.reference {
            return picture;
        }
        let cw = usize::from(self.geometry.coded_width);
        let ch = usize::from(self.geometry.coded_height);
        let b = BLOCK as usize;
        for by in 0..self.down {
            for bx in 0..self.across {
                if !self.changed[by * self.across + bx] {
                    continue;
                }
                let (x0, x1) = (bx * b, ((bx + 1) * b).min(cw));
                for y in by * b..((by + 1) * b).min(ch) {
                    let row = y * cw;
                    self.input.y[row + x0..row + x1]
                        .copy_from_slice(&picture.y[row + x0..row + x1]);
                }
                let (cx0, cx1, cstride) = (x0 / 2, x1 / 2, cw / 2);
                for y in by * b / 2..(((by + 1) * b).min(ch) / 2) {
                    let row = y * cstride;
                    self.input.u[row + cx0..row + cx1]
                        .copy_from_slice(&picture.u[row + cx0..row + cx1]);
                    self.input.v[row + cx0..row + cx1]
                        .copy_from_slice(&picture.v[row + cx0..row + cx1]);
                }
            }
        }
        &self.input
    }

    /// An access unit of `picture` went out: it is decoded, and becomes the reference (unless no
    /// later one refers to it: then it changes nothing). A key
    /// frame's every block is changed, for refinement to sharpen. When every changed block
    /// decodes within [`GOOD_MSE`] of the picture, they are settled. Should it not decode to a
    /// picture of the geometry's size (it always does), there is no reference until the next key
    /// frame, and each input is the picture whole, as before this module.
    pub fn sent(&mut self, data: &[u8], key: bool, picture: &I420) {
        if key {
            // A key frame starts the stream afresh, as for a viewer's joining decoder: an IDR
            // refers to nothing before it, so the decoder that has its memory already decodes it.
            self.changed.fill(true);
        }
        if !key && !self.reference && self.decoder.is_none() {
            // Nothing to decode it against.
            return;
        }
        if !key && salsa_h264::nal::droppable(data) {
            // The watch rung's upper layer: no access unit refers to it, so the next
            // is coded against the reference before it, as a viewer that drops it decodes.
            return;
        }
        self.reference = self.decode(data).is_some();
        if !self.reference {
            // Its decoder missed a picture: what it decodes next isn't what the viewers show.
            self.decoder = None;
        }
        if self.reference && self.all_good(picture) {
            self.settled();
        }
    }

    /// The access unit of a primed encoder ([`crate::backend::Picture::prime`]), which no viewer
    /// is sent: decoded, so that the decoder is made and its memory touched before the stream's
    /// first access unit. No reference comes of it.
    pub fn prime(&mut self, data: &[u8]) {
        if self.decode(data).is_none() {
            self.decoder = None;
        }
        self.reference = false;
    }

    /// Whether it has a decoder of the stream.
    #[cfg(test)]
    pub(crate) fn decoding(&self) -> bool {
        self.decoder.is_some()
    }

    /// Whether refinement would sharpen anything: a block changed since it was settled.
    pub fn refining(&self) -> bool {
        self.changed.contains(&true)
    }

    /// Every changed block of the reference within [`GOOD_MSE`] of `picture`'s.
    fn all_good(&self, picture: &I420) -> bool {
        let cw = usize::from(self.geometry.coded_width);
        let ch = usize::from(self.geometry.coded_height);
        let b = BLOCK as usize;
        let sq = |a: &[u8], b: &[u8]| -> u64 {
            a.iter()
                .zip(b)
                .map(|(x, y)| u64::from(x.abs_diff(*y)).pow(2))
                .sum()
        };
        (0..self.down).all(|by| {
            (0..self.across).all(|bx| {
                if !self.changed[by * self.across + bx] {
                    return true;
                }
                let (x0, x1) = (bx * b, ((bx + 1) * b).min(cw));
                let (y0, y1) = (by * b, ((by + 1) * b).min(ch));
                let mut sse = 0;
                let mut n = 0;
                for y in y0..y1 {
                    let r = y * cw;
                    sse += sq(&self.input.y[r + x0..r + x1], &picture.y[r + x0..r + x1]);
                    n += (x1 - x0) as u64;
                }
                let c = cw / 2;
                for y in y0 / 2..y1 / 2 {
                    let r = y * c;
                    let (a, z) = (r + x0 / 2, r + x1 / 2);
                    sse += sq(&self.input.u[a..z], &picture.u[a..z]);
                    sse += sq(&self.input.v[a..z], &picture.v[a..z]);
                    n += 2 * (z - a) as u64;
                }
                sse <= GOOD_MSE * n
            })
        })
    }

    /// No encoder: its next access unit is a key frame, and until it there is no reference.
    pub fn reset(&mut self) {
        self.reference = false;
        self.decoder = None;
        self.changed.fill(true);
    }

    fn decode(&mut self, data: &[u8]) -> Option<()> {
        if self.decoder.is_none() {
            self.decoder = Some(Decoder::new().ok()?);
        }
        let decoded = self.decoder.as_mut()?.decode(data).ok()??;
        let (cw, ch) = (
            usize::from(self.geometry.coded_width),
            usize::from(self.geometry.coded_height),
        );
        if decoded.dimensions() != (cw, ch) {
            return None;
        }
        let (sy, su, sv) = decoded.strides();
        for y in 0..ch {
            self.input.y[y * cw..(y + 1) * cw].copy_from_slice(&decoded.y()[y * sy..y * sy + cw]);
        }
        let c = cw / 2;
        for y in 0..ch / 2 {
            self.input.u[y * c..(y + 1) * c].copy_from_slice(&decoded.u()[y * su..y * su + c]);
            self.input.v[y * c..(y + 1) * c].copy_from_slice(&decoded.v()[y * sv..y * sv + c]);
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use salsa_ipc::encode::Rung;

    use super::*;

    #[test]
    fn damage_marks_the_blocks_it_touches() {
        // 1600 × 900: 100 blocks across, 57 down, the last row of blocks 4 pixels high.
        let g = Geometry::fit(1600, 900, Rung::Native.fit_box());
        let picture = I420::new(g);
        let mut s = Shown::new(g, &picture);
        assert_eq!(s.changed(), 100 * 57, "a new picture is all changed");
        assert!(s.refining());
        s.settled();
        assert_eq!(s.changed(), 0);
        assert!(!s.refining());
        s.damaged((4, 4, 4, 9));
        assert_eq!(s.changed(), 0, "an empty area");
        s.damaged((14, 14, 18, 18));
        assert_eq!(s.changed(), 4, "the corner of four blocks");
        s.damaged((1598, 898, 1600, 900));
        assert_eq!(s.changed(), 5, "the last, partial, block");
        assert!(s.changed[56 * 100 + 99]);
        // A scaled rung's damage is in surface pixels: 3840 × 2160 on the watch rung is half.
        let g = Geometry::fit(3840, 2160, Rung::Watch.fit_box());
        let mut s = Shown::new(g, &I420::new(g));
        s.settled();
        s.damaged_rects(&[salsa_ipc::picture::Rect {
            x: 64,
            y: 64,
            width: 32,
            height: 32,
        }]);
        assert_eq!(s.changed(), 1, "(32, 32) to (48, 48) at half scale");
    }

    #[test]
    fn pictures_up_to_2560_by_1600_are_given_only_what_changed() {
        let fit = |w, h, rung: Rung| Geometry::fit(w, h, rung.fit_box());
        assert!(applies(&fit(2560, 1600, Rung::Native)));
        assert!(applies(&fit(1600, 2560, Rung::Native)), "upright");
        assert!(applies(&fit(1920, 1080, Rung::Watch)));
        assert!(
            !applies(&fit(3840, 2160, Rung::Native)),
            "4K is encoded whole"
        );
        assert!(!applies(&fit(2560, 1602, Rung::Native)));
    }

    #[test]
    fn without_a_reference_the_input_is_the_picture() {
        let g = Geometry::fit(64, 48, Rung::Native.fit_box());
        let picture = I420::new(g);
        let mut s = Shown::new(g, &picture);
        assert!(std::ptr::eq(s.input(&picture), &picture));
        // An access unit that doesn't decode leaves none.
        s.sent(&[0, 0, 0, 1, 0x65, 0, 0], true, &picture);
        assert!(std::ptr::eq(s.input(&picture), &picture));
        assert_eq!(s.changed(), 12, "a key frame's every block is changed");
    }

    #[test]
    fn an_access_unit_that_doesnt_decode_leaves_no_reference_until_a_key_frame() {
        let g = Geometry::fit(64, 48, Rung::Native.fit_box());
        let mut picture = I420::new(g);
        let settings = crate::backend::Settings {
            qp_floor: 0,
            bitrate: 1_000_000,
            max_fps: 30.0,
            layers: 1,
            qp: None,
        };
        let mut h264 = None;
        let mut au = |picture: &mut I420, at_ms: u64, key| {
            for (i, y) in picture.y.iter_mut().enumerate() {
                *y = (i as u64 * 7 + at_ms * 13) as u8;
            }
            crate::backend::encode_i420(&mut h264, picture, &settings, at_ms, key)
                .unwrap()
                .expect("an access unit")
        };
        let mut s = Shown::new(g, &picture);
        let idr = au(&mut picture, 0, true);
        s.sent(&idr.data, true, &picture);
        assert!(
            !std::ptr::eq(s.input(&picture), &picture),
            "the key frame decoded"
        );
        // An access unit cut short: the decoder lost its picture, so what it decodes after it
        // isn't what the viewers show.
        let p = au(&mut picture, 33, false);
        s.sent(&p.data[..p.data.len() / 2], false, &picture);
        assert!(std::ptr::eq(s.input(&picture), &picture));
        let p = au(&mut picture, 66, false);
        s.sent(&p.data, false, &picture);
        assert!(
            std::ptr::eq(s.input(&picture), &picture),
            "no reference until the next key frame"
        );
        let idr = au(&mut picture, 99, true);
        s.sent(&idr.data, true, &picture);
        assert!(!std::ptr::eq(s.input(&picture), &picture));
    }
}
