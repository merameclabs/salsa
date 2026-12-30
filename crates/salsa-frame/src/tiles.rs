//! The picture's tile hashes and Progressive's refining tiles.
//!
//! - **The grid:** 64 × 64 squares of the picture from its top left ([`TILE`]); the last column
//!   and row are narrower or shorter. Tile `i = ty · cols + tx`.
//! - **A tile's hash:** 64 bits of its R, G and B bytes, rows top to bottom, alpha left out:
//!   `rustc-hash`'s `FxHasher` over the pixels' RGB, two pixels a word, four hashers side by
//!   side ([`hash_tile`]). Fast, and equal for equal pixels within a build; no hash leaves the
//!   gateway.
//! - **Kept current from the damage:** after each `FrameEnd` that makes a picture ready, the tiles
//!   its damage touches are hashed again, and one whose hash differs is changed. At an epoch's
//!   first `FrameEnd`, or when the picture's size differs from the last, the grid is made anew and
//!   every tile is changed. Only damaged tiles are hashed.
//! - **Refining:** the Progressive tiles whose newest pass wasn't final, and when it came; one
//!   counts for [`REFINE_FOR`] after its pass.

use std::collections::HashMap;
use std::hash::Hasher as _;
use std::time::Instant;

use rustc_hash::FxHasher;
use salsa_ipc::frame::{CELL, TILE, grid, tiles_of};
use salsa_ipc::picture::Rect;

/// How long a tile whose newest pass isn't final counts as refining: a tile the host
/// never upgrades (overdrawn by another codec, say) stops holding a settle after this.
pub use salsa_ipc::frame::REFINE_FOR;

/// The picture's tile hashes, and the tiles changed since the last [`Tiles::take_changed`].
#[derive(Debug, Default)]
pub struct Tiles {
    width: u16,
    height: u16,
    cols: usize,
    rows: usize,
    hashes: Vec<u64>,
    /// Bit `i % 8` of byte `i / 8` is tile `i`; ⌈cols · rows / 8⌉ bytes, or none when no tile
    /// changed.
    changed: Vec<u8>,
    /// The damaged tiles of an update, before they are hashed: reused.
    touched: Vec<usize>,
    /// The tiles whose hash the last update changed, in order ([`Tiles::trim`]).
    last: Vec<usize>,
}

impl Tiles {
    /// The picture's size, (0, 0) before there is one.
    pub fn size(&self) -> (u16, u16) {
        (self.width, self.height)
    }

    /// The grid: (cols, rows).
    pub fn grid(&self) -> (usize, usize) {
        (self.cols, self.rows)
    }

    /// The hashes, row-major: cols · rows of them, none before a picture.
    pub fn hashes(&self) -> &[u64] {
        &self.hashes
    }

    /// Brings the hashes up to date with a picture that is ready: `damage` is what changed since
    /// the last, in picture pixels; `whole` makes the grid anew (an epoch's first `FrameEnd`), as
    /// does a size that differs from the last. Whether a tile's hash changed.
    pub fn update(
        &mut self,
        pixels: &[u8],
        width: u16,
        height: u16,
        damage: &[Rect],
        whole: bool,
    ) -> bool {
        if whole || (width, height) != (self.width, self.height) {
            let (cols, rows) = grid(width, height);
            self.width = width;
            self.height = height;
            self.cols = cols;
            self.rows = rows;
            self.hashes = (0..cols * rows)
                .map(|i| self.hash(pixels, i % cols, i / cols))
                .collect();
            // Every tile changed, and no bit past the grid is set.
            let n = cols * rows;
            self.changed = vec![0; n.div_ceil(8)];
            for i in 0..n {
                self.changed[i / 8] |= 1 << (i % 8);
            }
            self.last = (0..n).collect();
            return true;
        }
        self.touched.clear();
        for &r in damage {
            self.touched.extend(tiles_of(r, width, height));
        }
        self.touched.sort_unstable();
        self.touched.dedup();
        let touched = std::mem::take(&mut self.touched);
        let mut any = false;
        self.last.clear();
        for &i in &touched {
            let hash = self.hash(pixels, i % self.cols, i / self.cols);
            if self.hashes[i] != hash {
                any = true;
                self.last.push(i);
                self.hashes[i] = hash;
                if self.changed.is_empty() {
                    self.changed = vec![0; (self.cols * self.rows).div_ceil(8)];
                }
                self.changed[i / 8] |= 1 << (i % 8);
            }
        }
        self.touched = touched;
        any
    }

    /// What of `rect` the last update (one of damage, not a grid made anew) changed: the rect
    /// within the tiles of its own whose hash changed, a rect for each run of them in a row of
    /// tiles (one for the same run in the rows under it); none when none did. A target that
    /// draws again what is there (a window repainted as another closes over it) damages pixels
    /// that stay as they were: a picture of those is bytes for nothing, and the viewer's exact
    /// pixels there would be the video's again.
    pub fn trim(&self, rect: Rect) -> Vec<Rect> {
        let side = usize::from(TILE);
        let (x0, y0) = (usize::from(rect.x), usize::from(rect.y));
        let x1 = (rect.right() as usize).min(usize::from(self.width));
        let y1 = (rect.bottom() as usize).min(usize::from(self.height));
        let mut out: Vec<Rect> = Vec::new();
        if x0 >= x1 || y0 >= y1 || self.cols == 0 {
            return out;
        }
        let changed =
            |tx: usize, ty: usize| self.last.binary_search(&(ty * self.cols + tx)).is_ok();
        let (tx0, tx1) = (x0 / side, (x1 - 1) / side + 1);
        for ty in y0 / side..(y1 - 1) / side + 1 {
            let (top, bottom) = ((ty * side).max(y0), ((ty + 1) * side).min(y1));
            let mut tx = tx0;
            while tx < tx1 {
                if !changed(tx, ty) {
                    tx += 1;
                    continue;
                }
                let start = tx;
                while tx < tx1 && changed(tx, ty) {
                    tx += 1;
                }
                let (left, right) = ((start * side).max(x0), (tx * side).min(x1));
                let run = Rect {
                    x: left as u16,
                    y: top as u16,
                    width: (right - left) as u16,
                    height: (bottom - top) as u16,
                };
                // The same run in the row above: one rect of both.
                let above = out.iter_mut().find(|r| {
                    r.x == run.x && r.width == run.width && usize::from(r.y + r.height) == top
                });
                match above {
                    Some(r) => r.height += run.height,
                    None => out.push(run),
                }
            }
        }
        out
    }

    /// Whether the picture is blank: it has a whole 64 × 64 tile, and every whole tile has the
    /// same hash (one colour, as Windows' black or plain screens while it logs on or reconnects).
    /// The narrower last column and shorter last row aren't compared.
    pub fn blank(&self) -> bool {
        let side = usize::from(TILE);
        let (full_cols, full_rows) = (
            usize::from(self.width) / side,
            usize::from(self.height) / side,
        );
        let Some(&first) = self.hashes.first() else {
            return false;
        };
        full_cols > 0
            && full_rows > 0
            && (0..full_rows).all(|ty| {
                self.hashes[ty * self.cols..ty * self.cols + full_cols]
                    .iter()
                    .all(|&h| h == first)
            })
    }

    /// How plain the picture is: the whole tiles the commonest hash has, and the whole tiles (the
    /// narrower last column and shorter last row aren't counted, as in [`Self::blank`]).
    pub fn plain(&self) -> (usize, usize) {
        let side = usize::from(TILE);
        let (full_cols, full_rows) = (
            usize::from(self.width) / side,
            usize::from(self.height) / side,
        );
        let mut counts: HashMap<u64, usize> = HashMap::new();
        for ty in 0..full_rows {
            let row = ty * self.cols;
            for &h in self.hashes.get(row..row + full_cols).unwrap_or_default() {
                *counts.entry(h).or_default() += 1;
            }
        }
        let most = counts.values().copied().max().unwrap_or(0);
        (most, full_cols * full_rows)
    }

    /// The tiles changed since the last call (a `Done`'s `changed`): empty when none did.
    pub fn take_changed(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.changed)
    }

    /// Tile (tx, ty)'s hash on the current grid.
    fn hash(&self, pixels: &[u8], tx: usize, ty: usize) -> u64 {
        hash_tile(
            pixels,
            usize::from(self.width),
            tx,
            ty,
            usize::from(self.height),
        )
    }
}

/// The hash of tile (tx, ty) of an RGBA picture `width` × `height`: its R, G and B, rows top to
/// bottom, two pixels a word, the words dealt in turn to four hashers whose hashes are hashed
/// together at the end. One hasher takes a word only once it has the one before, a multiply
/// each, one after another: 2.3 µs for a tile's 2,048 words, and 0.18 ms of each picture of a
/// dragged window for the tiles its damage touches. Four take four words at once: 0.6 µs a
/// tile.
pub fn hash_tile(pixels: &[u8], width: usize, tx: usize, ty: usize, height: usize) -> u64 {
    let side = usize::from(TILE);
    let (x0, y0) = (tx * side, ty * side);
    let (x1, y1) = ((x0 + side).min(width), (y0 + side).min(height));
    let word = |pair: &[u8; 8]| u64::from_le_bytes(*pair) & 0x00ff_ffff_00ff_ffff;
    let mut lanes: [FxHasher; 4] = Default::default();
    for y in y0..y1 {
        let row = &pixels[(y * width + x0) * 4..(y * width + x1) * 4];
        let (pairs, rest) = row.as_chunks::<8>();
        let (fours, more) = pairs.as_chunks::<4>();
        for four in fours {
            for (lane, pair) in lanes.iter_mut().zip(four) {
                lane.write_u64(word(pair));
            }
        }
        for (lane, pair) in lanes.iter_mut().zip(more) {
            lane.write_u64(word(pair));
        }
        if let [r, g, b, _] = *rest {
            lanes[3].write_u64(u64::from(u32::from_le_bytes([r, g, b, 0])));
        }
    }
    let mut h = FxHasher::default();
    for lane in lanes {
        h.write_u64(lane.finish());
    }
    h.finish()
}

/// How an RGBA picture's cells ([`CELL`]) look, row-major: the mean luma of a cell's left half in
/// the high byte and of its right half in the low one.
pub fn cells(pixels: &[u8], width: u16, height: u16) -> Vec<u16> {
    const HALF: usize = CELL as usize / 2;
    let (width, height) = (usize::from(width), usize::from(height));
    let halves = width.div_ceil(HALF);
    let mut out = Vec::with_capacity(halves.div_ceil(2) * height.div_ceil(2 * HALF));
    let mut sums = vec![0u32; halves];
    for band in pixels[..width * height * 4].chunks(width.max(1) * 4 * 2 * HALF) {
        sums.fill(0);
        let mut lines = 0;
        for line in band.chunks_exact(width * 4) {
            lines += 1;
            for (sum, half) in sums.iter_mut().zip(line.chunks(4 * HALF)) {
                for &[r, g, b, _] in half.as_chunks::<4>().0 {
                    *sum += 77 * u32::from(r) + 150 * u32::from(g) + 29 * u32::from(b);
                }
            }
        }
        // The last column's half may be narrower, or have no right one: 0 then, as in every
        // picture of this size.
        let mean = |i: usize| {
            let columns = width.saturating_sub(i * HALF).min(HALF) as u32;
            let sum = sums.get(i).copied().unwrap_or(0);
            (sum / (256 * columns * lines).max(1)) as u16
        };
        out.extend((0..halves.div_ceil(2)).map(|i| (mean(2 * i) << 8) | mean(2 * i + 1)));
    }
    out
}

/// Progressive's tiles still being refined, and the passes decoded.
#[derive(Debug, Default)]
pub struct Refining {
    /// (surface, x_idx, y_idx) of each tile whose newest pass wasn't final, and when it came.
    partial: HashMap<(u16, u16, u16), Instant>,
    /// The passes decoded in the session that weren't, and were, final.
    pub passes_partial: u64,
    pub passes_final: u64,
}

impl Refining {
    /// A tile's pass came at `at`.
    pub fn pass(&mut self, surface: u16, x_idx: u16, y_idx: u16, final_pass: bool, at: Instant) {
        if final_pass {
            self.passes_final += 1;
            self.partial.remove(&(surface, x_idx, y_idx));
        } else {
            self.passes_partial += 1;
            self.partial.insert((surface, x_idx, y_idx), at);
        }
    }

    /// A `DeleteSurface`: its tiles go.
    pub fn delete_surface(&mut self, surface: u16) {
        self.partial.retain(|&(s, _, _), _| s != surface);
    }

    /// An `Epoch`: every tile goes.
    pub fn clear(&mut self) {
        self.partial.clear();
    }

    /// The tiles whose newest pass isn't final and came less than [`REFINE_FOR`] before `now`.
    /// Those older are forgotten: no later time counts them again.
    pub fn count(&mut self, now: Instant) -> u32 {
        self.partial
            .retain(|_, at| now.saturating_duration_since(*at) < REFINE_FOR);
        u32::try_from(self.partial.len()).unwrap_or(u32::MAX)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// An RGBA picture filled with one colour, alpha 255.
    fn picture(width: u16, height: u16, rgb: [u8; 3]) -> Vec<u8> {
        let n = usize::from(width) * usize::from(height);
        (0..n).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect()
    }

    fn set(pixels: &mut [u8], width: u16, x: usize, y: usize, rgba: [u8; 4]) {
        let at = (y * usize::from(width) + x) * 4;
        pixels[at..at + 4].copy_from_slice(&rgba);
    }

    fn bits(changed: &[u8], n: usize) -> Vec<usize> {
        (0..n)
            .filter(|&i| salsa_ipc::frame::changed_has(changed, i))
            .collect()
    }

    fn rect(x: u16, y: u16, width: u16, height: u16) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn tiles_hash_each_64_pixel_square_of_the_picture() {
        // 130 × 70: 3 columns (64, 64, 2) and 2 rows (64, 6).
        let (w, h) = (130u16, 70u16);
        let mut px = picture(w, h, [10, 20, 30]);
        let mut t = Tiles::default();
        t.update(&px, w, h, &[], true);
        assert_eq!(t.grid(), (3, 2));
        assert_eq!(t.size(), (130, 70));
        assert_eq!(t.hashes().len(), 6);
        // Equal pixels, equal hashes: the full squares agree; the narrower edge tiles hash fewer
        // pixels, and differ from them.
        assert_eq!(t.hashes()[0], t.hashes()[1]);
        assert_ne!(t.hashes()[0], t.hashes()[2]);
        assert_ne!(t.hashes()[0], t.hashes()[3]);
        assert_ne!(t.hashes()[2], t.hashes()[5]);
        // A tile's hash is its own pixels': the same square elsewhere, or in another picture of
        // another size, hashes alike.
        let other = picture(64, 64, [10, 20, 30]);
        assert_eq!(hash_tile(&other, 64, 0, 0, 64), t.hashes()[0]);
        // The edge tile (128..130, 0..64) is its own 2 × 64 pixels.
        let edge = picture(2, 64, [10, 20, 30]);
        assert_eq!(hash_tile(&edge, 2, 0, 0, 64), t.hashes()[2]);
        // Alpha is left out.
        let before = t.hashes().to_vec();
        set(&mut px, w, 5, 5, [10, 20, 30, 0]);
        set(&mut px, w, 129, 69, [10, 20, 30, 7]);
        t.update(&px, w, h, &[rect(5, 5, 1, 1), rect(129, 69, 1, 1)], false);
        assert_eq!(t.hashes(), &before[..]);
        assert!(
            t.take_changed().iter().all(|&b| b == 0b11_1111),
            "only the first picture's"
        );
        // Each of R, G and B counts, at any place in the tile, the last column and row too.
        for (x, y, rgba) in [
            (0, 0, [11, 20, 30, 255]),
            (63, 63, [10, 21, 30, 255]),
            (64, 0, [10, 20, 31, 255]),
            (129, 69, [0, 0, 0, 255]),
            (1, 64, [10, 20, 29, 255]),
        ] {
            let mut p = px.clone();
            set(&mut p, w, x, y, rgba);
            let mut u = Tiles::default();
            u.update(&p, w, h, &[], true);
            let i = (y / 64) * 3 + x / 64;
            assert_ne!(u.hashes()[i], before[i], "({x}, {y})");
            for j in (0..6).filter(|&j| j != i) {
                assert_eq!(u.hashes()[j], before[j], "({x}, {y}) moved tile {j}");
            }
        }
        // Where a pixel is counts: two that change places, side by side, eight apart (the same
        // hasher's next word) or a row apart, are another tile.
        for (a, b) in [
            ((0, 0), (1, 0)),
            ((0, 0), (8, 0)),
            ((3, 2), (3, 3)),
            ((128, 0), (129, 0)),
        ] {
            let mut p = px.clone();
            set(&mut p, w, a.0, a.1, [1, 2, 3, 255]);
            set(&mut p, w, b.0, b.1, [4, 5, 6, 255]);
            let mut q = px.clone();
            set(&mut q, w, a.0, a.1, [4, 5, 6, 255]);
            set(&mut q, w, b.0, b.1, [1, 2, 3, 255]);
            let i = (a.1 / 64) * 3 + a.0 / 64;
            let hash = |p: &[u8]| hash_tile(p, w.into(), a.0 / 64, a.1 / 64, h.into());
            assert_ne!(hash(&p), hash(&q), "{a:?} and {b:?}");
            assert_ne!(hash(&p), before[i]);
        }
        // No picture: no grid.
        let mut none = Tiles::default();
        none.update(&[], 0, 0, &[], true);
        assert_eq!(none.grid(), (0, 0));
        assert!(none.hashes().is_empty() && none.take_changed().is_empty());
    }

    #[test]
    fn cells_say_how_light_each_half_of_an_8_pixel_square_is() {
        // 20 x 17: three columns and three rows, the last of 4 and of 1 pixels.
        let mut p = picture(20, 17, [100, 100, 100]);
        let grey = 100 << 8 | 100;
        let plain = [grey, grey, 100 << 8].repeat(3);
        assert_eq!(cells(&p, 20, 17), plain);
        // Alpha says nothing; a pixel's colour does, by its luma and in its half alone.
        set(&mut p, 20, 9, 8, [100, 100, 100, 0]);
        assert_eq!(cells(&p, 20, 17), plain);
        for (x, y, cell, looks) in [
            (9, 8, 4, 104 << 8 | 100),
            (15, 0, 1, 100 << 8 | 104),
            (19, 16, 8, 138 << 8),
        ] {
            let mut p = p.clone();
            set(&mut p, 20, x, y, [255, 255, 255, 255]);
            let mut want = plain.clone();
            want[cell] = looks;
            assert_eq!(cells(&p, 20, 17), want);
        }
        assert!(cells(&[], 0, 0).is_empty());
        // The cells a place overlaps, clipped to the picture.
        let of = |r| salsa_ipc::frame::cells_of(r, 20, 17).collect::<Vec<_>>();
        assert_eq!(of(rect(7, 7, 2, 2)), [0, 1, 3, 4]);
        assert_eq!(of(rect(16, 16, 50, 50)), [8]);
        assert_eq!(of(rect(20, 0, 5, 5)), [0; 0]);
    }

    /// A tls target's sign-in: how plain a picture is counts whole tiles alone, the commonest
    /// hash's against all of them.
    #[test]
    fn plain_counts_the_commonest_whole_tile() {
        let (w, h) = (200u16, 130u16); // 3 × 2 whole tiles, an edge column and row
        let mut px = picture(w, h, [0, 0, 0]);
        let mut t = Tiles::default();
        assert_eq!(t.plain(), (0, 0), "no picture");
        t.update(&px, w, h, &[], true);
        assert_eq!(t.plain(), (6, 6));
        set(&mut px, w, 199, 10, [255, 255, 255, 255]);
        set(&mut px, w, 1, 1, [255, 255, 255, 255]);
        set(&mut px, w, 65, 65, [255, 255, 255, 255]);
        t.update(&px, w, h, &[], true);
        assert_eq!(
            t.plain(),
            (4, 6),
            "two whole tiles differ; the edge isn't counted"
        );
    }

    /// A picture is blank when every whole tile has one hash; the narrower last
    /// column and shorter last row don't count, and a picture with no whole tile is never blank.
    #[test]
    fn a_picture_of_one_colour_is_blank() {
        let (w, h) = (200u16, 130u16); // 3 × 2 whole tiles, an edge column and row
        let mut px = picture(w, h, [0, 0, 0]);
        let mut t = Tiles::default();
        assert!(!t.blank(), "no picture");
        t.update(&px, w, h, &[], true);
        assert!(t.blank(), "black");
        // A pixel in the edge column or row: still blank.
        set(&mut px, w, 199, 10, [255, 255, 255, 255]);
        set(&mut px, w, 10, 129, [255, 255, 255, 255]);
        t.update(
            &px,
            w,
            h,
            &[rect(199, 10, 1, 1), rect(10, 129, 1, 1)],
            false,
        );
        assert!(t.blank(), "the edge tiles aren't compared");
        // A pixel in any whole tile: not blank.
        for (x, y) in [(0, 0), (191, 127), (64, 64)] {
            let mut p = px.clone();
            set(&mut p, w, x, y, [1, 0, 0, 255]);
            let mut u = Tiles::default();
            u.update(&p, w, h, &[], true);
            assert!(!u.blank(), "({x}, {y})");
        }
        // Another colour, every whole tile: blank too.
        let grey = picture(w, h, [96, 96, 96]);
        t.update(&grey, w, h, &[rect(0, 0, w, h)], false);
        assert!(t.blank());
        // No whole tile: never blank.
        let small = picture(63, 300, [0, 0, 0]);
        let mut s = Tiles::default();
        s.update(&small, 63, 300, &[], true);
        assert!(!s.blank());
    }

    #[test]
    fn tiles_report_only_what_changed() {
        let (w, h) = (200u16, 130u16); // 4 × 3 tiles
        let mut px = picture(w, h, [1, 2, 3]);
        let mut t = Tiles::default();
        // An epoch's first FrameEnd: every tile changed, and no bit past the grid.
        t.update(&px, w, h, &[rect(0, 0, w, h)], true);
        let changed = t.take_changed();
        assert_eq!(changed.len(), 2);
        assert_eq!(bits(&changed, 16), (0..12).collect::<Vec<_>>());
        assert!(t.take_changed().is_empty(), "taken");

        // A pixel in tile 5 (x 64..128, y 64..128) and one in tile 11; the damage also covers
        // tiles it didn't change.
        set(&mut px, w, 70, 70, [9, 9, 9, 255]);
        set(&mut px, w, 199, 129, [9, 9, 9, 255]);
        t.update(
            &px,
            w,
            h,
            &[rect(0, 0, 130, 100), rect(150, 120, 50, 10)],
            false,
        );
        assert_eq!(bits(&t.take_changed(), 12), vec![5, 11]);

        // A redraw with the same pixels changes none.
        t.update(&px, w, h, &[rect(0, 0, w, h)], false);
        assert!(t.take_changed().is_empty());

        // Two pictures before a Done: their changes together.
        set(&mut px, w, 0, 0, [7, 7, 7, 255]);
        t.update(&px, w, h, &[rect(0, 0, 1, 1)], false);
        set(&mut px, w, 199, 0, [7, 7, 7, 255]);
        t.update(&px, w, h, &[rect(199, 0, 1, 1)], false);
        assert_eq!(bits(&t.take_changed(), 12), vec![0, 3]);

        // A change the damage doesn't name isn't seen: only damaged tiles are hashed.
        set(&mut px, w, 100, 10, [5, 5, 5, 255]);
        t.update(&px, w, h, &[rect(0, 100, 10, 10)], false);
        assert!(t.take_changed().is_empty());

        // A resize: the grid anew, every tile changed, whatever the damage says.
        let px = picture(70, 64, [1, 2, 3]);
        t.update(&px, 70, 64, &[], false);
        assert_eq!(t.grid(), (2, 1));
        assert_eq!(bits(&t.take_changed(), 8), vec![0, 1]);
        // An epoch's first frame of the same size: every tile changed too.
        t.update(&px, 70, 64, &[], true);
        assert_eq!(bits(&t.take_changed(), 8), vec![0, 1]);
    }

    #[test]
    fn progressive_tiles_refine_until_their_final_pass() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut r = Refining::default();
        assert_eq!(r.count(t0), 0);
        // Three tiles' first passes, partial.
        r.pass(1, 0, 0, false, t0);
        r.pass(1, 1, 0, false, t0);
        r.pass(2, 0, 0, false, ms(100));
        assert_eq!(r.count(ms(10)), 3);
        // A tile's final pass drops it.
        r.pass(1, 1, 0, true, ms(500));
        assert_eq!(r.count(ms(500)), 2);
        // An upgrade that still isn't final keeps it, from its own time.
        r.pass(1, 0, 0, false, ms(1500));
        assert_eq!(r.count(ms(1999)), 2);
        // 2,000 ms after its pass, a tile no longer counts: surface 2's at 2,100 ms.
        assert_eq!(r.count(ms(2100)), 1);
        assert_eq!(r.count(ms(3499)), 1);
        assert_eq!(r.count(ms(3500)), 0);
        assert_eq!((r.passes_partial, r.passes_final), (4, 1));
        // A tile final from the start (a TILE_SIMPLE) never counts.
        r.pass(1, 5, 5, true, ms(4000));
        assert_eq!(r.count(ms(4000)), 0);

        // DeleteSurface and Epoch clear them, through the model: a layout epoch with surfaces 1
        // and 2, each with a refining tile.
        use salsa_proto::display::{DisplayMessage as D, EpochReason};
        let mut m = crate::model::Model::default();
        for msg in [
            D::Epoch {
                epoch: 1,
                reason: EpochReason::Start,
            },
            D::Layout {
                width: 128,
                height: 64,
            },
            D::CreateSurface {
                surface: 1,
                width: 64,
                height: 64,
            },
            D::CreateSurface {
                surface: 2,
                width: 64,
                height: 64,
            },
        ] {
            m.apply(&msg).unwrap();
        }
        let now = Instant::now();
        m.refining.pass(1, 0, 0, false, now);
        m.refining.pass(2, 0, 0, false, now);
        assert_eq!(m.refining.count(now), 2);
        m.apply(&D::DeleteSurface { surface: 2 }).unwrap();
        assert_eq!(m.refining.count(now), 1, "surface 2's tile went with it");
        m.apply(&D::Epoch {
            epoch: 2,
            reason: EpochReason::Refresh,
        })
        .unwrap();
        assert_eq!(m.refining.count(now), 0, "an Epoch clears them all");
    }

    /// A rect is trimmed to the tiles of its own that the last update changed: drawn again as
    /// it was, it is none; changed in one corner, it is that corner's tiles within it; and
    /// after a grid made anew, all of it.
    #[test]
    fn a_rect_is_trimmed_to_the_tiles_the_update_changed() {
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        let (w, h) = (300u16, 200u16);
        let mut pixels = vec![7u8; usize::from(w) * usize::from(h) * 4];
        let mut tiles = Tiles::default();
        let all = rect(0, 0, w, h);
        assert!(tiles.update(&pixels, w, h, &[all], true));
        assert_eq!(tiles.trim(rect(10, 10, 100, 100)), [rect(10, 10, 100, 100)]);
        // Drawn again as it was.
        let window = rect(30, 20, 200, 150);
        assert!(!tiles.update(&pixels, w, h, &[window], false));
        assert!(tiles.trim(window).is_empty());
        // One pixel of tile (2, 1) changes: x 128..192, y 64..128.
        pixels[(100 * usize::from(w) + 150) * 4] = 9;
        assert!(tiles.update(&pixels, w, h, &[window, rect(0, 0, 20, 20)], false));
        assert_eq!(tiles.trim(window), [rect(128, 64, 64, 64)]);
        assert_eq!(tiles.trim(rect(140, 90, 20, 20)), [rect(140, 90, 20, 20)]);
        assert!(tiles.trim(rect(0, 0, 20, 20)).is_empty());
        // Tiles (0, 0), (1, 0), (0, 1), (1, 1) and (3, 1) change: a run of two in two rows is
        // one rect, and the tile apart is another; each within the rect.
        for (x, y) in [(40, 30), (100, 30), (40, 100), (100, 100), (200, 100)] {
            pixels[(y * usize::from(w) + x) * 4] = 11;
        }
        assert!(tiles.update(&pixels, w, h, &[window], false));
        assert_eq!(
            tiles.trim(window),
            [rect(30, 20, 98, 108), rect(192, 64, 38, 64)]
        );
    }
}
