//! What the viewers show: the encoder is given only what
//! changed. Its input is the stream's reference (what its last access unit decodes to: the picture
//! every viewer's decoder shows) wherever the picture hasn't changed since refinement last settled
//! it, and the picture itself in the 16 × 16 blocks that did.
//!
//! Without it, an encoder's rate control, which a desktop's small changes leave far under its
//! bitrate, lowers the QP to its floor, and at that QP an unchanged but noisy area (a wallpaper's
//! gradient, dithered) never converges: every access unit, a typed key's or a refinement of a
//! still picture, coded the same residual again. With OpenH264, on the Guacamole pair's Xfce
//! desktop that was about 2.2 kB an access unit, where the key's own change takes about 100
//! bytes; given the reference there, the encoder has nothing to code and skips those blocks. The
//! picture viewers see is the same: refinement still sharpens every block that changed, until the
//! stream ends it ([`crate::stream::Refine`]), and a key frame is encoded from the picture whole.
//!
//! Nor is a picture refined that needs none: once every changed block decodes within
//! [`GOOD_MSE`] of the picture, the blocks are settled at once. A typed key, which the rate
//! control's low QP codes nearly losslessly, is then one access unit, not two.
//!
//! What an access unit decodes to is its backend's to say ([`Shows`]): an encoder's own
//! reconstruction of it, or a decoder's picture of it.

use crate::picture::{Geometry, I420, damage_area};

/// A block's side, in picture pixels: a macroblock's.
pub const BLOCK: u32 = 16;

/// The largest H.264 picture given only what changed, in pixels: 2560 × 1600. OpenH264's decoder,
/// which says what its access units show, holds about as much as its encoder (94 MB at
/// 3840 × 2160), more than a 4K native rung and its watch rung together were given; a larger
/// picture is encoded whole, as before this module. (An AV1 picture of any size is given only
/// what changed: its encoder says what it shows.)
pub const MAX_PIXELS: u32 = 2560 * 1600;

/// Whether a picture of `geometry` is given only what changed.
pub fn applies(geometry: &Geometry) -> bool {
    u32::from(geometry.coded_width) * u32::from(geometry.coded_height) <= MAX_PIXELS
}

/// A changed block that decodes within this mean squared error of the picture (Y, Cb and Cr
/// samples together: 48 dB) needs no refinement.
pub const GOOD_MSE: u64 = 1;

/// What an access unit decodes to: the planes of a 4:2:0 picture, each row `stride` bytes apart.
#[derive(Clone, Copy)]
pub struct Shows<'a> {
    pub y: &'a [u8],
    pub u: &'a [u8],
    pub v: &'a [u8],
    /// The rows' strides: Y's, U's and V's.
    pub strides: (usize, usize, usize),
    /// The picture's size, which is the geometry's coded size.
    pub width: usize,
    pub height: usize,
}

/// What an access unit that went out did to the picture later ones are coded against.
pub enum Sent<'a> {
    /// Nothing: no later access unit refers to it (the watch rung's top layer), so the next is
    /// coded against the reference before it, as a viewer that drops it decodes; or there was
    /// nothing to decode it against.
    Unchanged,
    /// It is the reference now, and decodes to this; `None` when its backend can't say (its
    /// decoder lost a picture): then there is no reference until the next key frame's.
    Shows(Option<Shows<'a>>),
}

/// The reference, the encoder's input made from it, and which blocks changed.
pub struct Shown {
    geometry: Geometry,
    /// The input: the reference, with the changed blocks' pixels of the picture. It holds the
    /// reference only while `reference` is true.
    input: I420,
    reference: bool,
    /// Blocks across and down.
    across: usize,
    down: usize,
    /// Per block, row by row: changed since refinement last settled it.
    changed: Vec<bool>,
    /// Per block: damaged since the last access unit that later ones refer to went out. What a
    /// content access unit has to code; the other changed blocks wait for refinement.
    fresh: Vec<bool>,
    /// Per block: damaged, and the viewer was sent that change as it is
    /// ([`salsa_ipc::picture::FrameToEncode::Quiet`]). The reference doesn't show it, and no
    /// access unit codes it for its own sake; one that would show the block anew (it lies in
    /// what the access unit codes, [`Shown::coded`]) codes it too ([`Shown::with_quiet`]).
    quiet: Vec<bool>,
}

impl Shown {
    pub fn new(geometry: Geometry, picture: &I420) -> Self {
        let across = u32::from(geometry.coded_width).div_ceil(BLOCK) as usize;
        let down = u32::from(geometry.coded_height).div_ceil(BLOCK) as usize;
        Self {
            geometry,
            input: I420::with_color(geometry, picture.color, false),
            reference: false,
            across,
            down,
            changed: vec![true; across * down],
            fresh: vec![true; across * down],
            quiet: vec![false; across * down],
        }
    }

    /// The blocks `area` (picture pixels) touches, as (first column, first row, past the last
    /// column, past the last row); none for an empty area.
    fn blocks_of(&self, area: (u32, u32, u32, u32)) -> Option<(usize, usize, usize, usize)> {
        let (x0, y0, x1, y1) = area;
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (bx0, by0) = ((x0 / BLOCK) as usize, (y0 / BLOCK) as usize);
        let bx1 = (x1.div_ceil(BLOCK) as usize).min(self.across);
        let by1 = (y1.div_ceil(BLOCK) as usize).min(self.down);
        Some((bx0, by0, bx1, by1))
    }

    /// The picture's `area` changed, and the viewer was sent the change as it is: its blocks
    /// are quiet, but those an access unit has to code anyway (damaged since the last one).
    pub fn quiet(&mut self, area: (u32, u32, u32, u32)) {
        let Some((bx0, by0, bx1, by1)) = self.blocks_of(area) else {
            return;
        };
        for by in by0..by1 {
            for i in by * self.across + bx0..by * self.across + bx1 {
                self.quiet[i] = !self.fresh[i];
            }
        }
    }

    /// The surface rects of a picture changed and went to the viewer as they are:
    /// [`Shown::quiet`] of each one's area.
    pub fn quiet_rects(&mut self, rects: &[salsa_ipc::picture::Rect]) {
        for r in rects {
            self.quiet(damage_area(&self.geometry, *r));
        }
    }

    /// Every quiet block is to be coded after all (the viewer takes no exact parts any more):
    /// whether there was one.
    pub fn unquiet(&mut self) -> bool {
        let mut any = false;
        for i in 0..self.quiet.len() {
            if std::mem::take(&mut self.quiet[i]) {
                (self.fresh[i], self.changed[i], any) = (true, true, true);
            }
        }
        any
    }

    /// `blocks` and the quiet blocks that an access unit coding them would show anew: those in
    /// what it codes ([`Shown::coded`]: the superblocks of its blocks and a ring around them),
    /// and so on from those. They are quiet no longer: damaged, for this access unit to code.
    /// A viewer draws what an access unit codes, and would draw the reference's old picture
    /// of a quiet block over the exact part it was sent.
    pub fn with_quiet(&mut self, blocks: &[bool], most: usize) -> Vec<bool> {
        let mut blocks = blocks.to_vec();
        if !self.quiet.contains(&true) {
            return blocks;
        }
        loop {
            let coded = self.coded(&blocks, most);
            let mut more = false;
            for by in 0..self.down {
                for bx in 0..self.across {
                    let i = by * self.across + bx;
                    if !self.quiet[i] {
                        continue;
                    }
                    // The block, in picture pixels as the coded rects are.
                    let (x0, y0) = (bx as u32 * BLOCK, by as u32 * BLOCK);
                    let (x1, y1) = (x0 + BLOCK, y0 + BLOCK);
                    let inside = coded.as_ref().is_none_or(|rects| {
                        rects.iter().any(|r| {
                            u32::from(r.x) < x1
                                && x0 < r.right()
                                && u32::from(r.y) < y1
                                && y0 < r.bottom()
                        })
                    });
                    if inside {
                        (self.quiet[i], self.fresh[i], self.changed[i]) = (false, true, true);
                        blocks[i] = true;
                        more = true;
                    }
                }
            }
            if !more || coded.is_none() {
                return blocks;
            }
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
            self.fresh[by * self.across + bx0..by * self.across + bx1].fill(true);
            self.quiet[by * self.across + bx0..by * self.across + bx1].fill(false);
        }
    }

    /// The surface rects of a picture changed: [`Shown::damaged`] of each one's area.
    pub fn damaged_rects(&mut self, rects: &[salsa_ipc::picture::Rect]) {
        for r in rects {
            self.damaged(damage_area(&self.geometry, *r));
        }
    }

    /// The viewer has `area` (picture pixels) of the picture exact, by another way than the
    /// stream: the blocks wholly inside it need no refinement, but those damaged since the last
    /// access unit, whose change the viewer has not been sent.
    pub fn exact(&mut self, area: (u32, u32, u32, u32)) {
        let (x0, y0, x1, y1) = area;
        // A block at the picture's edge is whole where the area reaches the edge.
        let whole = |v: u32, side: u16| match v >= u32::from(side) {
            true => v.div_ceil(BLOCK),
            false => v / BLOCK,
        };
        let (bx0, by0) = (x0.div_ceil(BLOCK) as usize, y0.div_ceil(BLOCK) as usize);
        let bx1 = (whole(x1, self.geometry.picture_width) as usize).min(self.across);
        let by1 = (whole(y1, self.geometry.picture_height) as usize).min(self.down);
        for by in by0..by1 {
            for bx in bx0..bx1 {
                let i = by * self.across + bx;
                self.changed[i] &= self.fresh[i];
            }
        }
    }

    /// Refinement ended: every block is as good as the stream makes it.
    pub fn settled(&mut self) {
        self.changed.fill(false);
    }

    /// Each block, row by row: whether it changed since refinement last settled it.
    pub fn blocks(&self) -> &[bool] {
        &self.changed
    }

    /// Each block, row by row: whether it was damaged since the last access unit that later
    /// ones refer to went out.
    pub fn fresh(&self) -> &[bool] {
        &self.fresh
    }

    /// The parts of the picture an access unit shows anew when its encoder codes `blocks` alone
    /// and skips the others, as at most `most` rects of picture pixels; `None` when they are
    /// more than that, or the whole picture. They are more than the blocks: libaom codes a block
    /// of up to a 64 × 64 superblock where any part of it is to be coded, and the decoder's
    /// deblocking reaches from a coded block's edge into the skipped one beside it. So: every
    /// superblock that holds a block to code, and a ring of blocks around it. Outside them the
    /// access unit decodes to what the one before it does, but for a level's change in a few
    /// samples at block edges (the deblocking again), which nobody sees and no later access
    /// unit builds on outside what it codes itself.
    pub fn coded(&self, blocks: &[bool], most: usize) -> Option<Vec<salsa_ipc::picture::Rect>> {
        let (across, down) = (self.across, self.down);
        // A superblock is four blocks a side.
        const SUPER: usize = 64 / BLOCK as usize;
        let mut supers = vec![false; across.div_ceil(SUPER) * down.div_ceil(SUPER)];
        let wide = across.div_ceil(SUPER);
        for (i, _) in blocks.iter().enumerate().filter(|(_, b)| **b) {
            supers[(i / across) / SUPER * wide + (i % across) / SUPER] = true;
        }
        let at = |x: usize, y: usize| supers[y / SUPER * wide + x / SUPER];
        // A block is shown anew when it or one of the eight around it is in such a superblock.
        let near = |x: usize, y: usize| {
            (y.saturating_sub(1)..=(y + 1).min(down - 1))
                .any(|j| (x.saturating_sub(1)..=(x + 1).min(across - 1)).any(|i| at(i, j)))
        };
        let (pw, ph) = (self.geometry.picture_width, self.geometry.picture_height);
        let b = BLOCK as usize;
        // Runs of each row, joined to the run above when it is the same.
        let mut rects: Vec<salsa_ipc::picture::Rect> = Vec::new();
        let mut above: Vec<(usize, usize, usize)> = Vec::new();
        for y in 0..down {
            let mut row = Vec::new();
            let mut x = 0;
            while x < across {
                if !near(x, y) {
                    x += 1;
                    continue;
                }
                let x0 = x;
                while x < across && near(x, y) {
                    x += 1;
                }
                let (left, right) = ((x0 * b) as u16, ((x * b) as u16).min(pw));
                let (top, bottom) = ((y * b) as u16, (((y + 1) * b) as u16).min(ph));
                if left >= right || top >= bottom {
                    continue;
                }
                match above.iter().find(|a| (a.0, a.1) == (x0, x)) {
                    Some(&(_, _, i)) => {
                        rects[i].height = bottom - rects[i].y;
                        row.push((x0, x, i));
                    }
                    None => {
                        row.push((x0, x, rects.len()));
                        rects.push(salsa_ipc::picture::Rect {
                            x: left,
                            y: top,
                            width: right - left,
                            height: bottom - top,
                        });
                    }
                }
            }
            above = row;
        }
        let whole = rects.len() == 1 && (rects[0].width, rects[0].height) == (pw, ph);
        (!whole && rects.len() <= most).then_some(rects)
    }

    /// The first changed blocks, row by row, that hold about `pixels`: a band of the picture for
    /// one refinement to sharpen ([`Shown::settle`]). At least one block, if any is changed.
    pub fn band(&self, pixels: f64) -> Vec<bool> {
        let mut left = (pixels / f64::from(BLOCK * BLOCK)).ceil().max(1.0) as usize;
        self.changed
            .iter()
            .map(|changed| {
                let take = *changed && left > 0;
                left -= usize::from(take);
                take
            })
            .collect()
    }

    /// Refinement sharpened `band`'s blocks as far as it does: they are settled.
    pub fn settle(&mut self, band: &[bool]) {
        for (changed, done) in self.changed.iter_mut().zip(band) {
            *changed &= !done;
        }
    }

    /// Settles each changed block that the reference shows within [`GOOD_MSE`] of `picture`'s,
    /// block by block: a part of what changed that is shown well needs no refinement, whatever
    /// the rest needs.
    pub fn settle_good(&mut self, picture: &I420) {
        if !self.reference {
            return;
        }
        for i in 0..self.changed.len() {
            if self.changed[i] && self.good(picture, i % self.across, i / self.across) {
                self.changed[i] = false;
            }
        }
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

    /// An access unit of `picture` went out, and `sent` says what it decodes to: that becomes
    /// the reference ([`Sent::Shows`]), unless no later one refers to it ([`Sent::Unchanged`]). A
    /// key frame's every block is changed, for refinement to sharpen. When every changed block
    /// decodes within [`GOOD_MSE`] of the picture, they are settled. Should it not decode to a
    /// picture of the geometry's size (it always does), there is no reference until the next key
    /// frame, and each input is the picture whole, as before this module.
    pub fn sent(&mut self, key: bool, sent: Sent<'_>, picture: &I420) {
        if key {
            // A key frame starts the stream afresh, as for a viewer's joining decoder.
            self.changed.fill(true);
            self.quiet.fill(false);
        }
        let Sent::Shows(shows) = sent else {
            return;
        };
        // What it coded is in the picture later ones refer to.
        self.fresh.fill(false);
        self.reference = shows.is_some_and(|shows| self.take(shows));
        if self.reference && self.all_good(picture) {
            self.settled();
        }
    }

    /// Whether there is a reference: the last access unit that is one decoded.
    pub fn has_reference(&self) -> bool {
        self.reference
    }

    /// Whether refinement would sharpen anything: a block changed since it was settled.
    pub fn refining(&self) -> bool {
        self.changed.contains(&true)
    }

    /// Every changed block of the reference within [`GOOD_MSE`] of `picture`'s.
    fn all_good(&self, picture: &I420) -> bool {
        (0..self.down).all(|by| {
            (0..self.across)
                .all(|bx| !self.changed[by * self.across + bx] || self.good(picture, bx, by))
        })
    }

    /// Block (`bx`, `by`) of the reference within [`GOOD_MSE`] of `picture`'s.
    fn good(&self, picture: &I420, bx: usize, by: usize) -> bool {
        let cw = usize::from(self.geometry.coded_width);
        let ch = usize::from(self.geometry.coded_height);
        let b = BLOCK as usize;
        let sq = |a: &[u8], b: &[u8]| -> u64 {
            a.iter()
                .zip(b)
                .map(|(x, y)| u64::from(x.abs_diff(*y)).pow(2))
                .sum()
        };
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
    }

    /// No encoder: its next access unit is a key frame, and until it there is no reference.
    pub fn reset(&mut self) {
        self.reference = false;
        self.changed.fill(true);
        self.fresh.fill(true);
        self.quiet.fill(false);
    }

    /// Copies what an access unit decodes to into the input; false if it isn't a picture of the
    /// geometry's size.
    fn take(&mut self, shows: Shows<'_>) -> bool {
        let (cw, ch) = (
            usize::from(self.geometry.coded_width),
            usize::from(self.geometry.coded_height),
        );
        let (sy, su, sv) = shows.strides;
        let c = cw / 2;
        let rows = |plane: &[u8], stride: usize, w: usize, h: usize| {
            stride >= w && h > 0 && plane.len() >= (h - 1) * stride + w
        };
        if (shows.width, shows.height) != (cw, ch)
            || !rows(shows.y, sy, cw, ch)
            || !rows(shows.u, su, c, ch / 2)
            || !rows(shows.v, sv, c, ch / 2)
        {
            return false;
        }
        for y in 0..ch {
            self.input.y[y * cw..(y + 1) * cw].copy_from_slice(&shows.y[y * sy..y * sy + cw]);
        }
        for y in 0..ch / 2 {
            self.input.u[y * c..(y + 1) * c].copy_from_slice(&shows.u[y * su..y * su + c]);
            self.input.v[y * c..(y + 1) * c].copy_from_slice(&shows.v[y * sv..y * sv + c]);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use salsa_ipc::encode::Rung;

    use super::*;

    /// What the viewer has exact needs no refinement: the blocks wholly inside it, the
    /// picture's partial edge blocks among them, but those damaged since the last access unit.
    #[test]
    fn what_the_viewer_has_exact_needs_no_refinement() {
        let g = Geometry::fit(1600, 900, Rung::Native.fit_box());
        let picture = I420::new(g);
        let mut s = Shown::new(g, &picture);
        s.sent(true, Sent::Shows(None), &picture);
        assert_eq!(s.changed(), 100 * 57);
        s.exact((14, 14, 50, 50));
        assert_eq!(s.changed(), 100 * 57 - 4, "blocks 1 and 2, across and down");
        s.damaged((16, 16, 20, 20));
        s.exact((0, 0, 1600, 900));
        assert_eq!(s.changed(), 1, "all but the block damaged since");
        assert!(s.changed[100 + 1]);
    }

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

    /// What `picture` decodes to when it is coded exactly.
    fn shows(picture: &I420) -> Shows<'_> {
        let (w, h) = (
            usize::from(picture.geometry.coded_width),
            usize::from(picture.geometry.coded_height),
        );
        Shows {
            y: &picture.y,
            u: &picture.u,
            v: &picture.v,
            strides: (w, w / 2, w / 2),
            width: w,
            height: h,
        }
    }

    #[test]
    fn without_a_reference_the_input_is_the_picture() {
        let g = Geometry::fit(64, 48, Rung::Native.fit_box());
        let picture = I420::new(g);
        let mut s = Shown::new(g, &picture);
        assert!(std::ptr::eq(s.input(&picture), &picture));
        // An access unit that doesn't decode leaves none.
        s.sent(true, Sent::Shows(None), &picture);
        assert!(std::ptr::eq(s.input(&picture), &picture));
        assert!(!s.has_reference());
        assert_eq!(s.changed(), 12, "a key frame's every block is changed");
        // Nor does one of another size.
        let other = I420::new(Geometry::fit(32, 48, Rung::Native.fit_box()));
        s.sent(true, Sent::Shows(Some(shows(&other))), &picture);
        assert!(!s.has_reference());
    }

    #[test]
    fn the_reference_is_what_the_last_reference_access_unit_shows() {
        let g = Geometry::fit(64, 48, Rung::Native.fit_box());
        let mut picture = I420::new(g);
        picture.y.fill(100);
        let mut s = Shown::new(g, &picture);
        // A key frame that decodes to the picture exactly: a reference, and nothing to refine.
        s.sent(true, Sent::Shows(Some(shows(&picture))), &picture);
        assert!(s.has_reference());
        assert!(!s.refining(), "every block within the bar: settled");
        // A block changes: the input is the reference with that block of the picture.
        let before = picture.y.clone();
        picture.y[..16].fill(30);
        s.damaged((0, 0, 16, 1));
        assert_eq!(s.changed(), 1);
        let mut coarse = I420::new(g);
        coarse.y.copy_from_slice(&before);
        let input = s.input(&picture);
        assert_eq!(input.y[..16], [30; 16]);
        assert_eq!(input.y[16..], before[16..]);
        // Its access unit decodes coarsely: the block stays changed, for refinement.
        coarse.y[..16].fill(40);
        s.sent(false, Sent::Shows(Some(shows(&coarse))), &picture);
        assert!(s.refining());
        // One no later access unit refers to changes nothing, whatever it shows.
        s.sent(false, Sent::Unchanged, &picture);
        assert!(s.has_reference() && s.refining());
        assert_eq!(s.input(&picture).y[..16], [30; 16]);
        // A refinement that decodes within the bar settles it.
        s.sent(false, Sent::Shows(Some(shows(&picture))), &picture);
        assert!(!s.refining());
        // One its backend can't say the picture of leaves no reference until a key frame's.
        s.sent(false, Sent::Shows(None), &picture);
        assert!(std::ptr::eq(s.input(&picture), &picture));
        s.sent(false, Sent::Unchanged, &picture);
        assert!(!s.has_reference());
        s.sent(true, Sent::Shows(Some(shows(&picture))), &picture);
        assert!(s.has_reference());
        s.reset();
        assert!(!s.has_reference() && s.refining());
    }

    /// The blocks damaged since the last reference access unit are the fresh ones; a band is the
    /// first changed blocks, which a refinement settles; and the changed blocks shown well are
    /// settled one by one.
    #[test]
    fn fresh_blocks_bands_and_blocks_shown_well() {
        let g = Geometry::fit(64, 48, Rung::Native.fit_box());
        let mut picture = I420::new(g);
        let mut s = Shown::new(g, &picture);
        assert_eq!(s.fresh().iter().filter(|f| **f).count(), 12);
        // A key frame shown coarsely in its first row of blocks: they stay changed, the rest
        // settle, and nothing is fresh.
        let mut coarse = I420::new(g);
        coarse.y[..64 * 16].fill(40);
        s.sent(true, Sent::Shows(Some(shows(&coarse))), &picture);
        assert!(s.refining());
        s.settle_good(&picture);
        assert_eq!(s.blocks()[..5], [true, true, true, true, false]);
        assert_eq!(s.changed(), 4);
        assert!(s.fresh().iter().all(|f| !f));
        // Damage: fresh, and changed.
        picture.y[64 * 32 + 16..64 * 32 + 32].fill(200);
        s.damaged((16, 32, 32, 33));
        assert_eq!(s.changed(), 5);
        let fresh: Vec<usize> = (0..12).filter(|i| s.fresh()[*i]).collect();
        assert_eq!(fresh, [9]);
        // One no later access unit refers to leaves it fresh; a reference one doesn't.
        s.sent(false, Sent::Unchanged, &picture);
        assert!(s.fresh()[9]);
        s.sent(false, Sent::Shows(Some(shows(&coarse))), &picture);
        assert!(s.fresh().iter().all(|f| !f));
        // Bands: the first changed blocks that hold the pixels, at least one.
        let band = s.band(600.0);
        assert_eq!(
            (0..12).filter(|i| band[*i]).collect::<Vec<_>>(),
            [0, 1, 2],
            "600 pixels are three blocks"
        );
        assert_eq!(s.band(0.0).iter().filter(|b| **b).count(), 1);
        s.settle(&band);
        assert_eq!(
            (0..12).filter(|i| s.blocks()[*i]).collect::<Vec<_>>(),
            [3, 9]
        );
        s.settle(&s.band(1e9));
        assert!(!s.refining());
        assert!(s.band(1e9).iter().all(|b| !b));
    }
}
