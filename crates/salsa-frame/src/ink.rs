//! What a `type_secret` drew, found wherever it is: what is new
//! on the picture since the one kept before its first key ([`of`]), and the places a field's
//! [`Ink`] is in the picture now ([`find`]), so that an observation blanks a secret's echo after
//! its terminal scrolled it, or its form moved.
//!
//! A block's hash is a polynomial over its pixels' colours, a row's along the row and the rows'
//! down the block, so that [`find`] rolls it across the picture in two passes: a few operations
//! for each pixel, whatever the blocks. Pixels must be the same, which an agent's session's
//! lossless display keeps.

use std::collections::HashMap;

use salsa_ipc::frame::{Ink, Laid, MAX_BLANKS, MAX_INK_BLOCKS, MAX_INKS, ink_block, ink_blocks};
use salsa_ipc::picture::Rect;

use crate::model::Surface;

/// The hash's factors along a row and down the rows: odd, so that each step is invertible.
const ALONG: u64 = 0x0000_0100_0000_01b3;
const DOWN: u64 = 0x9e37_79b9_7f4a_7c15;

/// The bits of [`find`]'s quick test of a hash: 2^16 of them, few set by a few thousand blocks.
const MAYBE_BITS: u32 = 16;

/// The most places one ink is blanked at: the best-matched first.
pub const MAX_PLACES: usize = 16;

/// The least blocks that must have moved by the same shift for it to be one of the picture's
/// motions ([`of`]): a terminal's scroll, a window moved. Fewer than a few words' worth.
const MOTION_VOTES: usize = 12;
/// The most motions [`of`] tells apart: the most-voted.
const MAX_MOTIONS: usize = 8;

/// The least change of a pixel's lightness (of 255) for its block to hold something new
/// ([`of`]): a glyph drawn on a field's background, or over its placeholder, changes some pixel by
/// far more. Text only drawn again changes less: a browser that turns its subpixel (coloured)
/// anti-aliasing into grey once the field has the focus moves a pixel's lightness by at most about
/// 50, its colour by over 100 (the paragraph under a form's field).
const NEW_LIGHTNESS: i32 = 96;

/// A pixel's colour as a term of the hash: never 0.
fn colour(pixels: &[u8], at: usize) -> u64 {
    (u64::from(pixels[at]) << 16 | u64::from(pixels[at + 1]) << 8 | u64::from(pixels[at + 2])) + 1
}

/// A pixel's shape as a term of the hash: whether its colour is the same as the pixel's left of
/// it, and as the one's above it (the same when there is none). Colours swapped or changed one
/// for one (a terminal's reverse video, its selection) keep it.
fn shape(s: &Surface, x: usize, y: usize) -> u64 {
    let stride = usize::from(s.width) * 4;
    let at = y * stride + x * 4;
    let here = &s.pixels[at..at + 3];
    let left = x == 0 || s.pixels[at - 4..at - 1] == *here;
    let up = y == 0 || s.pixels[at - stride..at - stride + 3] == *here;
    1 + u64::from(left) + 2 * u64::from(up)
}

/// A pixel's term of the hash: its colour's, or its shape's.
#[derive(Clone, Copy)]
enum By {
    Colour,
    Shape,
}

impl By {
    fn of(self, s: &Surface, x: usize, y: usize) -> u64 {
        match self {
            Self::Colour => colour(&s.pixels, (y * usize::from(s.width) + x) * 4),
            Self::Shape => shape(s, x, y),
        }
    }

    /// The terms of the row `y` of `s`, into `out`: as [`By::of`] makes each, in one pass.
    fn row(self, s: &Surface, y: usize, out: &mut [u64]) {
        let stride = usize::from(s.width) * 4;
        let here = &s.pixels[y * stride..(y + 1) * stride];
        match self {
            Self::Colour => {
                for (t, p) in out.iter_mut().zip(here.as_chunks::<4>().0) {
                    *t = (u64::from(p[0]) << 16 | u64::from(p[1]) << 8 | u64::from(p[2])) + 1;
                }
            }
            Self::Shape => {
                let above = if y == 0 {
                    here
                } else {
                    &s.pixels[(y - 1) * stride..y * stride]
                };
                let mut left = &here.as_chunks::<4>().0[0];
                for ((t, p), a) in out
                    .iter_mut()
                    .zip(here.as_chunks::<4>().0)
                    .zip(above.as_chunks::<4>().0)
                {
                    *t = 1 + u64::from(p[..3] == left[..3]) + 2 * u64::from(p[..3] == a[..3]);
                    left = p;
                }
            }
        }
    }
}

/// The hash of the `w` × `h` block at `x`, `y` on `s`, which is on it, by `term`.
fn hash_by(term: By, s: &Surface, x: usize, y: usize, w: usize, h: usize) -> u64 {
    let mut hash = 0u64;
    for row in y..y + h {
        let mut r = 0u64;
        for col in x..x + w {
            r = r.wrapping_mul(ALONG).wrapping_add(term.of(s, col, row));
        }
        hash = hash.wrapping_mul(DOWN).wrapping_add(r);
    }
    hash
}

/// The hash of the `w` × `h` block at `x`, `y`, which is on the picture; `None` when it is one
/// colour.
fn block_hash(s: &Surface, x: usize, y: usize, w: usize, h: usize) -> Option<u64> {
    let stride = usize::from(s.width) * 4;
    let first = &s.pixels[y * stride + x * 4..y * stride + x * 4 + 3];
    let one = (y..y + h).all(|row| {
        (x..x + w).all(|col| s.pixels[row * stride + col * 4..row * stride + col * 4 + 3] == *first)
    });
    (!one).then(|| hash_by(By::Colour, s, x, y, w, h))
}

/// The hashes of `field`'s blocks on `s`, in [`ink_blocks`] order: `None` for a block of one
/// colour. Empty when the field isn't all on the picture.
pub fn blocks(s: &Surface, field: Rect) -> Vec<Option<u64>> {
    if field.width == 0
        || field.height == 0
        || field.right() > u32::from(s.width)
        || field.bottom() > u32::from(s.height)
    {
        return Vec::new();
    }
    let (w, h) = ink_block(field);
    ink_blocks(field)
        .into_iter()
        .map(|(x, y)| block_hash(s, x.into(), y.into(), w.into(), h.into()))
        .collect()
}

/// A pixel's lightness, 0 to 255 (Rec. 601's weights).
fn lightness(pixels: &[u8], at: usize) -> i32 {
    (i32::from(pixels[at]) * 299
        + i32::from(pixels[at + 1]) * 587
        + i32::from(pixels[at + 2]) * 114)
        / 1000
}

/// The widest line of a box's outline ([`new_blocks`]): a browser's focus ring (Chromium's: 2 px
/// over the field's border and the pixel inside it), its rounded corners too.
const OUTLINE_WIDTH: usize = 4;
/// The least side of an outline's box: room inside it, which an outline leaves as it was.
const OUTLINE_LEAST: usize = 3 * OUTLINE_WIDTH;
/// The widest a line taken away is, and the least it is long ([`new_blocks`]): a text field's
/// caret (Chromium's: 1 px by a line's height), a spelling mistake's wavy underline (4 px).
const LINE_WIDTH: usize = 4;
const LINE_LEAST: usize = 8;
/// How near changed pixels are to be one mark ([`new_blocks`]): across pixels between them that
/// changed less, as a line's anti-aliased ones do. The wavy underline Chromium draws under a
/// 15 px font's word changes by [`NEW_LIGHTNESS`] one pixel in three along it.
const MARK_REACH: i32 = 3;

/// Which of the `w` × `h` blocks at `corners` hold something new on `after` since `before`, of
/// those that `drew` (the others don't): a pixel at least [`NEW_LIGHTNESS`] lighter or darker, not
/// only part of a box's outline or of a line taken away.
///
/// The changed pixels are marks, each those within [`MARK_REACH`] of another. A mark that holds
/// a box's outline ([`outline`]: its outer layer, at most [`OUTLINE_WIDTH`] thick, around an
/// inside mostly empty, square, rounded or a pill, the box at least [`OUTLINE_LEAST`] across)
/// holds a focus ring that went or came: the type_secret's click moves the focus from the field an agent
/// typed its user name into, and a ring holds no text. What else the mark holds, inside the
/// ring, is judged on its own, as marks again: the caret Chromium draws a row from its ring, or
/// text typed into a field whose ring came. A thin line taken away
/// ([`taken_away`]: the field's caret, the wavy underline of a word its spelling check didn't
/// know, gone with the focus), which `after` shows as what is beside it, holds none either, nor
/// does a line across that only thinned or thickened (a Material field's line under it, 2 px of
/// blue while it has the focus and 1 px of grey once it hasn't); nor
/// do lines down taken away in a mark with more ([`lines_down`]: a caret that the underline of
/// the word before it touches), whose rest is judged on its own. A line drawn, a glyph's `l` or
/// `_`, stands out from what is beside it, and a glyph's mark is no box's outline.
fn new_blocks(
    before: &Surface,
    after: &Surface,
    corners: &[(u16, u16)],
    drew: &[bool],
    (w, h): (usize, usize),
) -> Vec<bool> {
    const AS_WAS: u8 = 0;
    const CHANGED: u8 = 1;
    const NEW: u8 = 2;
    const ONLY_A_MARK: u8 = 3;
    let (width, height) = (usize::from(after.width), usize::from(after.height));
    let mut state = vec![AS_WAS; width * height];
    let mut changed = Vec::new();
    for (&(x, y), _) in corners.iter().zip(drew).filter(|(_, drew)| **drew) {
        let (x, y) = (usize::from(x), usize::from(y));
        for row in y..y + h {
            let start = row * width + x;
            for (p, at) in (start..).zip(&mut state[start..start + w]) {
                if *at == AS_WAS
                    && (lightness(&before.pixels, p * 4) - lightness(&after.pixels, p * 4)).abs()
                        >= NEW_LIGHTNESS
                {
                    *at = CHANGED;
                    changed.push(p);
                }
            }
        }
    }
    let mut mark = Vec::new();
    while let Some(seed) = changed.pop() {
        if state[seed] != CHANGED {
            continue;
        }
        state[seed] = NEW;
        mark.clear();
        mark.push(seed);
        let mut next = 0;
        while next < mark.len() {
            let (x, y) = ((mark[next] % width) as i32, (mark[next] / width) as i32);
            next += 1;
            for ny in (y - MARK_REACH).max(0)..=(y + MARK_REACH).min(height as i32 - 1) {
                for nx in (x - MARK_REACH).max(0)..=(x + MARK_REACH).min(width as i32 - 1) {
                    let n = ny as usize * width + nx as usize;
                    if state[n] == CHANGED {
                        state[n] = NEW;
                        mark.push(n);
                    }
                }
            }
        }
        let rest = outline(&mark, width)
            .or_else(|| taken_away(before, after, &mark).then(Vec::new))
            .or_else(|| lines_down(before, after, &mark, width));
        if let Some(rest) = rest {
            for &p in &mark {
                state[p] = ONLY_A_MARK;
            }
            // What the ring held, or the lines touched, to be marks of its own.
            for p in rest {
                state[p] = CHANGED;
                changed.push(p);
            }
        }
    }
    corners
        .iter()
        .zip(drew)
        .map(|(&(x, y), &drew)| {
            let (x, y) = (usize::from(x), usize::from(y));
            drew && (y..y + h).any(|row| state[row * width + x..row * width + x + w].contains(&NEW))
        })
        .collect()
}

/// The box of the pixels `mark` (indices on a picture `width` wide): its left, top, right and
/// bottom, inclusive.
fn bounds(mark: &[usize], width: usize) -> (usize, usize, usize, usize) {
    mark.iter()
        .fold((usize::MAX, usize::MAX, 0, 0), |(l, t, r, b), &p| {
            let (x, y) = (p % width, p / width);
            (l.min(x), t.min(y), r.max(x), b.max(y))
        })
}

/// Whether the pixels `mark` (indices on a picture `width` wide) hold a box's outline
/// ([`new_blocks`]), and if so the pixels of `mark` that aren't of it: None, or those inside it.
///
/// The outline is the mark's outer layer, at most [`OUTLINE_WIDTH`] thick, around one inside
/// that is mostly empty, whatever its corners' radius: a square field's ring, a rounded one's, a
/// pill's. What isn't the mark's, reached from around its box, is outside it; to be reached, a
/// way passes no pixel next to the mark's, as an anti-aliased corner's gaps don't let one. The
/// rest of its box is the shape the outline goes around, which has no notch: on each row of the
/// box, and each column, it is one run. Of the outline are the mark's pixels within
/// [`OUTLINE_WIDTH`] of the outside; three quarters of them are within as far of the inside's
/// empty pixels (so a thick frame isn't one), which are at least as many as the mark's pixels in
/// it. A box filled, or a word (what is between its glyphs is outside), has none.
fn outline(mark: &[usize], width: usize) -> Option<Vec<usize>> {
    const AWAY: usize = 2;
    let (l, t, r, b) = bounds(mark, width);
    if r - l + 1 < OUTLINE_LEAST || b - t + 1 < OUTLINE_LEAST {
        return None;
    }
    // The box, with AWAY pixels around it, so that its edges' outside is in it.
    let (w, h) = (r - l + 1 + 2 * AWAY, b - t + 1 + 2 * AWAY);
    let index = |p: usize| (p / width - t + AWAY) * w + p % width - l + AWAY;
    let mut on = vec![false; w * h];
    for &p in mark {
        on[index(p)] = true;
    }
    let near = |i: usize, reach: usize| {
        let (x, y) = (i % w, i / w);
        (y.saturating_sub(reach)..=(y + reach).min(h - 1))
            .any(|y| (x.saturating_sub(reach)..=(x + reach).min(w - 1)).any(|x| on[y * w + x]))
    };
    // The outside: from the corner, past no pixel within a pixel of the mark's.
    let mut outside = vec![false; w * h];
    let mut todo = vec![0];
    outside[0] = true;
    while let Some(i) = todo.pop() {
        let (x, y) = (i % w, i / w);
        for n in [
            (x > 0).then(|| i - 1),
            (x + 1 < w).then(|| i + 1),
            (y > 0).then(|| i - w),
            (y + 1 < h).then(|| i + w),
        ]
        .into_iter()
        .flatten()
        {
            if !outside[n] && !near(n, 1) {
                outside[n] = true;
                todo.push(n);
            }
        }
    }
    // The shape inside the outside: one run on each row and each column.
    let one_run = |cells: &mut dyn Iterator<Item = bool>| {
        let mut runs = 0;
        let mut was = false;
        for inside in cells {
            runs += usize::from(inside && !was);
            was = inside;
        }
        runs <= 1
    };
    if !(0..h).all(|y| one_run(&mut (0..w).map(|x| !outside[y * w + x])))
        || !(0..w).all(|x| one_run(&mut (0..h).map(|y| !outside[y * w + x])))
    {
        return None;
    }
    // Each pixel's distance to the outside, and to the inside's empty pixels: as far as
    // OUTLINE_WIDTH and a pixel (the outside keeps a pixel from the mark).
    let reach = OUTLINE_WIDTH + 1;
    let far = |from: &dyn Fn(usize) -> bool| {
        let mut d = vec![usize::MAX; w * h];
        let mut ring: Vec<usize> = (0..w * h).filter(|&i| from(i)).collect();
        for &i in &ring {
            d[i] = 0;
        }
        for step in 1..=reach {
            let mut next = Vec::new();
            for i in ring {
                let (x, y) = (i % w, i / w);
                for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                    for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                        let n = ny * w + nx;
                        if d[n] == usize::MAX {
                            d[n] = step;
                            next.push(n);
                        }
                    }
                }
            }
            ring = next;
        }
        d
    };
    let from_outside = far(&|i| outside[i]);
    // Of the inside: what the outside was kept from beside the mark isn't.
    let empty = |i: usize| !on[i] && from_outside[i] > 1;
    let from_empty = far(&empty);
    let of_it: Vec<bool> = (0..w * h)
        .map(|i| on[i] && from_outside[i] <= reach)
        .collect();
    let ring = of_it.iter().filter(|&&o| o).count();
    let thin = (0..w * h)
        .filter(|&i| of_it[i] && from_empty[i] <= reach)
        .count();
    let empties = (0..w * h).filter(|&i| empty(i)).count();
    let held = mark.len() - ring;
    if empties == 0 || empties < held || thin * 4 < ring * 3 {
        return None;
    }
    Some(mark.iter().copied().filter(|&p| !of_it[index(p)]).collect())
}

/// Whether the pixels `mark` (indices on `after`) hold lines down taken away ([`taken_away`])
/// with more, and if so the pixels of `mark` that aren't of them: a caret that the spelling
/// check's underline under the word before it touches. Of a line down are, in each of at most
/// [`LINE_WIDTH`] columns side by side, the longest run of the mark's pixels down, of at least
/// [`LINE_LEAST`].
fn lines_down(
    before: &Surface,
    after: &Surface,
    mark: &[usize],
    width: usize,
) -> Option<Vec<usize>> {
    let (l, t, r, b) = bounds(mark, width);
    let (w, h) = (r - l + 1, b - t + 1);
    let mut on = vec![false; w * h];
    for &p in mark {
        on[(p / width - t) * w + p % width - l] = true;
    }
    // Each column's longest run down: its first row and its length.
    let runs: Vec<(usize, usize)> = (0..w)
        .map(|x| {
            let (mut best, mut start) = ((0, 0), 0);
            for y in 0..=h {
                if y < h && on[y * w + x] {
                    continue;
                }
                if y - start > best.1 {
                    best = (start, y - start);
                }
                start = y + 1;
            }
            best
        })
        .collect();
    let mut gone = vec![false; w * h];
    let mut x = 0;
    while x < w {
        let n = runs[x..]
            .iter()
            .take_while(|run| run.1 >= LINE_LEAST)
            .count();
        if (1..=LINE_WIDTH).contains(&n) {
            let line: Vec<usize> = (x..x + n)
                .flat_map(|x| {
                    let (start, len) = runs[x];
                    (start..start + len).map(move |y| (t + y) * width + l + x)
                })
                .collect();
            if taken_away(before, after, &line) {
                for &p in &line {
                    gone[(p / width - t) * w + p % width - l] = true;
                }
            }
        }
        x += n.max(1);
    }
    gone.contains(&true).then(|| {
        mark.iter()
            .copied()
            .filter(|&p| !gone[(p / width - t) * w + p % width - l])
            .collect()
    })
}

/// Whether the pixels `mark` are a line taken away ([`new_blocks`]): at most [`LINE_WIDTH`]
/// across and at least [`LINE_LEAST`] along, and on `after`, on three quarters of its rows (a
/// line down's) or columns (a line across'), each of its pixels within half of [`NEW_LIGHTNESS`]
/// of the pixels beside the line on both sides. Or a line across that only moved its edge, as a
/// field's line under it thins when the focus leaves it and thickens when it comes: each of its
/// pixels on `after` as the pixel beside it on one side, and on `before` as the one on the other
/// side, which is as it was. Not a line down: a glyph's stroke typed against another's would be
/// one.
fn taken_away(before: &Surface, after: &Surface, mark: &[usize]) -> bool {
    let (width, height) = (usize::from(after.width), usize::from(after.height));
    let (l, t, r, b) = bounds(mark, width);
    let (w, h) = (r - l + 1, b - t + 1);
    // Each of its pixels' line across it, and the pixels beside the line there.
    let down = w <= LINE_WIDTH && h >= LINE_LEAST && l > 0 && r + 1 < width;
    let (lines, across): (usize, &dyn Fn(usize) -> (usize, usize, usize)) = if down {
        (h, &|p| {
            let y = p / width;
            (y - t, y * width + l - 1, y * width + r + 1)
        })
    } else if h <= LINE_WIDTH && w >= LINE_LEAST && t > 0 && b + 1 < height {
        (w, &|p| {
            let x = p % width;
            (x - l, (t - 1) * width + x, (b + 1) * width + x)
        })
    } else {
        return false;
    };
    let near = |s: &Surface, p: usize, t: &Surface, q: usize| {
        (lightness(&s.pixels, p * 4) - lightness(&t.pixels, q * 4)).abs() < NEW_LIGHTNESS / 2
    };
    // Whether a pixel shows on `after` as the pixel `now` beside it, having been on `before` as
    // the one `was` on the other side, which is as it was.
    let moved = |p: usize, now: usize, was: usize| {
        near(after, p, after, now) && near(before, p, before, was) && near(before, was, after, was)
    };
    // Each line's: whether the mark is on it, and whether it shows as what is beside it there.
    let mut on = vec![(false, true); lines];
    for &p in mark {
        let (i, one, other) = across(p);
        on[i].0 = true;
        on[i].1 &= near(after, p, after, one) && near(after, p, after, other)
            || !down && (moved(p, one, other) || moved(p, other, one));
    }
    let marked = on.iter().filter(|l| l.0).count();
    let gone = on.iter().filter(|l| l.0 && l.1).count();
    gone * 4 >= marked * 3
}

/// Whether the `w` × `h` block at `a` on `s` has the same pixels as the one at `b` on `t`. Both
/// are on their pictures.
fn same(
    s: &Surface,
    a: (usize, usize),
    t: &Surface,
    b: (usize, usize),
    (w, h): (usize, usize),
) -> bool {
    let (ss, ts) = (usize::from(s.width) * 4, usize::from(t.width) * 4);
    (0..h).all(|r| {
        let sa = (a.1 + r) * ss + a.0 * 4;
        let tb = (b.1 + r) * ts + b.0 * 4;
        s.pixels[sa..sa + w * 4] == t.pixels[tb..tb + w * 4]
    })
}

/// A quick test of a hash before a map's lookup: a bit for each wanted hash's top bits, so that
/// most of a picture's places, which are none of them, are told at once.
struct Maybe(Vec<u64>);

impl Maybe {
    fn of<'a>(hashes: impl Iterator<Item = &'a u64>) -> Self {
        let mut bits = vec![0u64; 1 << (MAYBE_BITS - 6)];
        for &hash in hashes {
            let b = Self::bit(hash);
            bits[b >> 6] |= 1 << (b & 63);
        }
        Self(bits)
    }

    fn bit(hash: u64) -> usize {
        (hash.wrapping_mul(DOWN) >> (64 - MAYBE_BITS)) as usize
    }

    fn may(&self, hash: u64) -> bool {
        let b = Self::bit(hash);
        self.0[b >> 6] & (1 << (b & 63)) != 0
    }
}

/// How many blocks of each hash there are.
fn counts(hashes: &[Option<u64>]) -> HashMap<u64, usize> {
    let mut seen: HashMap<u64, usize> = HashMap::new();
    for h in hashes.iter().flatten() {
        *seen.entry(*h).or_default() += 1;
    }
    seen
}

/// Which of the blocks at `corners` (of [`ink_block`] of the picture) a typing drew on `after`
/// since `before`, of the same size: those that changed and didn't only move with one of the
/// picture's motions ([`of`]), whose hashes on `after` are `hashes`, how many of each `seen`.
fn drawn(
    before: &Surface,
    after: &Surface,
    corners: &[(u16, u16)],
    hashes: &[Option<u64>],
    seen: &HashMap<u64, usize>,
) -> Vec<bool> {
    let block = ink_block(after.rect());
    let size = (usize::from(block.0), usize::from(block.1));
    let at = |i: usize| (usize::from(corners[i].0), usize::from(corners[i].1));
    let changed: Vec<bool> = (0..corners.len())
        .map(|i| !same(before, at(i), after, at(i), size))
        .collect();
    // The motions: each changed block of more than one colour, alone on `after`, that is found
    // once on `before` votes for the shift from where it is to where it was.
    let alone = |i: usize| hashes[i].is_some_and(|h| seen[&h] == 1);
    let wanted: HashMap<u64, usize> = (0..corners.len())
        .filter(|&i| changed[i] && alone(i))
        .map(|i| (hashes[i].expect("alone"), i))
        .collect();
    let maybe = Maybe::of(wanted.keys());
    let mut found: HashMap<u64, (usize, (usize, usize))> = HashMap::new();
    scan(before, By::Colour, size, |x, y, hash| {
        if maybe.may(hash) && wanted.contains_key(&hash) {
            let f = found.entry(hash).or_insert((0, (x, y)));
            f.0 += 1;
        }
    });
    let mut votes: HashMap<(i32, i32), usize> = HashMap::new();
    for (hash, (n, (x, y))) in found {
        if n == 1 {
            let (cx, cy) = at(wanted[&hash]);
            *votes
                .entry((x as i32 - cx as i32, y as i32 - cy as i32))
                .or_default() += 1;
        }
    }
    let mut motions: Vec<((i32, i32), usize)> = votes
        .into_iter()
        .filter(|&(_, n)| n >= MOTION_VOTES)
        .collect();
    motions.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    motions.truncate(MAX_MOTIONS);
    let (width, height) = (i32::from(after.width), i32::from(after.height));
    let moved = |i: usize| {
        let (x, y) = at(i);
        motions.iter().any(|&((dx, dy), _)| {
            let (sx, sy) = (x as i32 + dx, y as i32 + dy);
            sx >= 0
                && sy >= 0
                && sx + size.0 as i32 <= width
                && sy + size.1 as i32 <= height
                && same(before, (sx as usize, sy as usize), after, (x, y), size)
        })
    };
    (0..corners.len())
        .map(|i| changed[i] && !moved(i))
        .collect()
}

/// What a typing drew on the picture `after`, since the picture `before` its first key: one
/// [`Ink`] for each group of the picture's blocks that changed into something new, so
/// that an echo, the field's dots and the terminal's cursor are each found where they are.
///
/// What was on the picture before and only moved isn't new: a terminal's lines when its typing
/// wrapped and scrolled it, a window that moved. Such a motion is a shift that many of the changed
/// blocks (at least [`MOTION_VOTES`]) moved by, each found once in `before`; a changed block whose
/// pixels are those that were a motion's shift away in `before` moved. A changed block whose
/// pixels' lightness each changed by less than [`NEW_LIGHTNESS`] is what was there drawn again (a
/// browser's text that lost its coloured anti-aliasing when the field took the focus), not new;
/// nor is one whose only such pixels are a focus ring that went or came, or a line taken away
/// ([`new_blocks`]: the click moved the focus from another field). The new blocks of more than
/// one colour that are within two blocks across or one down of each other are a group, in the box
/// of their blocks, found by those of them that no other block of the picture is the same as; a
/// group with fewer than two of those has none. Each has what is around it ([`Ink::around`]). The
/// largest [`MAX_INKS`] of them; none when the pictures' sizes differ.
pub fn of(before: &Surface, after: &Surface) -> Vec<Ink> {
    if (before.width, before.height) != (after.width, after.height) {
        return Vec::new();
    }
    let area = after.rect();
    let corners = ink_blocks(area);
    if corners.is_empty() {
        return Vec::new();
    }
    let block = ink_block(area);
    let size = (usize::from(block.0), usize::from(block.1));
    let cols = corners.iter().take_while(|c| c.1 == corners[0].1).count();
    let hashes = blocks(after, area);
    let seen = counts(&hashes);
    let alone = |i: usize| hashes[i].is_some_and(|h| seen[&h] == 1);
    let drew = drawn(before, after, &corners, &hashes, &seen);
    let new: Vec<bool> = new_blocks(before, after, &corners, &drew, size)
        .into_iter()
        .zip(&hashes)
        .map(|(new, hash)| new && hash.is_some())
        .collect();

    let rect = |i: usize| Rect {
        x: corners[i].0,
        y: corners[i].1,
        width: block.0,
        height: block.1,
    };
    let mut grouped = vec![false; corners.len()];
    let mut inks = Vec::new();
    for start in 0..corners.len() {
        if !new[start] || grouped[start] {
            continue;
        }
        // The group: new blocks reached from `start`, two blocks across or one down at a time.
        grouped[start] = true;
        let mut group = vec![start];
        let mut next = 0;
        while next < group.len() {
            let i = group[next];
            next += 1;
            let (r, c) = ((i / cols) as i64, (i % cols) as i64);
            for dr in -1..=1 {
                for dc in -2..=2 {
                    let (nr, nc) = (r + dr, c + dc);
                    if nr < 0 || nc < 0 || nc >= cols as i64 {
                        continue;
                    }
                    let n = nr as usize * cols + nc as usize;
                    if n < corners.len() && new[n] && !grouped[n] {
                        grouped[n] = true;
                        group.push(n);
                    }
                }
            }
        }
        group.sort_unstable();
        let by: Vec<usize> = group.iter().copied().filter(|&i| alone(i)).collect();
        if by.len() < 2 {
            continue;
        }
        // A large group's: evenly spread, at most MAX_INK_BLOCKS.
        let step = by.len().div_ceil(MAX_INK_BLOCKS).max(1);
        let at = group
            .iter()
            .map(|&i| rect(i))
            .reduce(Rect::union)
            .expect("a group has a block");
        let blocks: Vec<(u16, u16, u64)> = by
            .into_iter()
            .step_by(step)
            .map(|i| {
                let (x, y) = corners[i];
                (x - at.x, y - at.y, hashes[i].expect("alone"))
            })
            .collect();
        let shapes = blocks
            .iter()
            .map(|&(x, y, _)| {
                let (x, y) = (usize::from(at.x + x), usize::from(at.y + y));
                hash_by(By::Shape, after, x, y, size.0, size.1)
            })
            .collect();
        inks.push(Ink {
            at,
            block,
            blocks,
            shapes,
            around: None,
            laid: None,
        });
    }
    inks.sort_by_key(|i: &Ink| std::cmp::Reverse(i.blocks.len()));
    inks.truncate(MAX_INKS);
    for ink in &mut inks {
        ink.around = around_in(after, &corners, block, &hashes, &seen, &drew, ink.at).map(Box::new);
    }
    inks
}

/// What is around `rect` on `s`: the picture's blocks on the [`around_rows`] above and below it,
/// the whole width (not on its own rows: a terminal's prompt beside it comes back on every new
/// line), of more than one colour and alone on the picture, and not drawn since `before` (the
/// picture before the typing, when there is one of its size: what the typing drew, a terminal's
/// cursor under a field's rows or a form's focus ring, goes with it; what only moved, a
/// terminal's lines it scrolled, stays), as an [`Ink`] (with none around it) whose place
/// tells where `rect` is now, whatever it shows. A typed field's (`TileHashes::around`) is found
/// in place while its dots are shown as text or its text is selected, moved with its form or a
/// terminal's lines, and nowhere once the page went or the terminal scrolled it off; an
/// [`Ink::around`] alike. `None` with fewer than two such blocks.
pub fn around(before: Option<&Surface>, s: &Surface, rect: Rect) -> Option<Ink> {
    let area = s.rect();
    let corners = ink_blocks(area);
    let hashes = blocks(s, area);
    if corners.is_empty() || hashes.len() != corners.len() {
        return None;
    }
    let seen = counts(&hashes);
    let drew = match before {
        Some(b) if (b.width, b.height) == (s.width, s.height) => {
            drawn(b, s, &corners, &hashes, &seen)
        }
        _ => vec![false; corners.len()],
    };
    around_in(s, &corners, ink_block(area), &hashes, &seen, &drew, rect)
}

/// How far above and below a box what is around it reaches: twice its height, at least
/// [`AROUND_MIN`] pixels. A terminal's line has the lines next to it, a form's field its label and
/// what is under it.
fn around_rows(rect: Rect) -> u16 {
    rect.height.saturating_mul(2).max(AROUND_MIN)
}

/// The least reach of what is around a box ([`around_rows`]): a terminal's line or so.
const AROUND_MIN: u16 = 16;

/// [`around`], on `s`, whose blocks' corners are `corners`, of size `block`, their hashes
/// `hashes`, how many of each there are `seen`, and whether the typing drew each `drew`.
fn around_in(
    s: &Surface,
    corners: &[(u16, u16)],
    block: (u16, u16),
    hashes: &[Option<u64>],
    seen: &HashMap<u64, usize>,
    drew: &[bool],
    rect: Rect,
) -> Option<Ink> {
    let reach = u32::from(around_rows(rect));
    let (top, bottom) = (
        u32::from(rect.y).saturating_sub(reach),
        rect.bottom() + reach,
    );
    let rect_of = |i: usize| Rect {
        x: corners[i].0,
        y: corners[i].1,
        width: block.0,
        height: block.1,
    };
    // The blocks above and below it, by which its layout is told; those of more than one
    // colour alone on the picture, by which it is found.
    let band: Vec<usize> = (0..corners.len())
        .filter(|&i| in_band(rect_of(i), top, bottom, rect))
        .collect();
    let by: Vec<usize> = band
        .iter()
        .copied()
        .filter(|&i| !drew[i] && hashes[i].is_some_and(|h| seen[&h] == 1))
        .collect();
    if by.len() < 2 {
        return None;
    }
    let at = by.iter().map(|&i| rect_of(i)).reduce(Rect::union)?;
    let step = by.len().div_ceil(MAX_INK_BLOCKS).max(1);
    let blocks: Vec<(u16, u16, u64)> = by
        .into_iter()
        .step_by(step)
        .map(|i| {
            let (x, y) = corners[i];
            (x - at.x, y - at.y, hashes[i].expect("alone"))
        })
        .collect();
    let (w, h) = (usize::from(block.0), usize::from(block.1));
    let marks = blocks
        .iter()
        .map(|&(x, y, _)| marks(s, usize::from(at.x + x), usize::from(at.y + y), w, h))
        .collect();
    let mut bits = vec![0u64; band.len().div_ceil(64)];
    for (n, &i) in band.iter().enumerate() {
        if hashes[i].is_some() {
            bits[n / 64] |= 1 << (n % 64);
        }
    }
    Some(Ink {
        at,
        block,
        blocks,
        shapes: Vec::new(),
        around: None,
        laid: Some(Laid {
            top: top as u16,
            bottom: bottom.min(u32::from(u16::MAX)) as u16,
            hole: rect,
            bits,
            marks,
        }),
    })
}

/// The marks of the `w` × `h` block at `x`, `y` on `s`, which is on it ([`Laid::marks`]): a bit
/// for each pixel, row by row, whose lightness is at least half of [`NEW_LIGHTNESS`] from that of
/// the block's commonest colour. A glyph's on the field or page behind it, as a selection or
/// another theme draws it again, whatever its anti-aliasing.
fn marks(s: &Surface, x: usize, y: usize, w: usize, h: usize) -> u32 {
    let stride = usize::from(s.width) * 4;
    let pixels: Vec<usize> = (y..y + h)
        .flat_map(|row| (x..x + w).map(move |col| row * stride + col * 4))
        .take(32)
        .collect();
    let rgb = |at: usize| &s.pixels[at..at + 3];
    let commonest = pixels
        .iter()
        .max_by_key(|&&a| pixels.iter().filter(|&&b| rgb(a) == rgb(b)).count())
        .map_or(0, |&at| lightness(&s.pixels, at));
    pixels.iter().enumerate().fold(0, |m, (n, &at)| {
        let stands_out = (lightness(&s.pixels, at) - commonest).abs() >= NEW_LIGHTNESS / 2;
        m | u32::from(stands_out) << n
    })
}

/// Whether two blocks' [`marks`] are alike: those of either that the other hasn't are at most a
/// quarter of those of both, or none: a selection's other anti-aliasing changes a glyph's edge,
/// another glyph is elsewhere.
fn marks_alike(a: u32, b: u32) -> bool {
    (a ^ b).count_ones() * 4 <= (a | b).count_ones()
}

/// Whether the block `b` is within the rows `top` to `bottom` and not on `hole`'s rows: what is
/// beside `hole` there (a terminal's prompt, a form's Show button) comes back on another line, or
/// changes with it.
fn in_band(b: Rect, top: u32, bottom: u32, hole: Rect) -> bool {
    let on_hole = u32::from(b.y) < hole.bottom() && u32::from(hole.y) < b.bottom();
    u32::from(b.y) >= top && b.bottom() <= bottom && !on_hole
}

/// How much of what is around something's layout ([`Laid`]) must be as it was for it to be in
/// place, though none of its blocks is the same: at least three quarters of its blocks of more
/// than one colour still are, and blocks that weren't and now are number at most half of them. A
/// browser's selection, which draws its text again white on blue with other
/// anti-aliasing, keeps about 85% and adds about 16% (the selection's edges); a terminal's lines
/// that scrolled, or longer lines printed where they were, keep few or add many.
const LAID_KEPT: (usize, usize) = (3, 4);
const LAID_NEW: (usize, usize) = (1, 2);
/// How many of the blocks what is around something is found by must still be of their marks
/// ([`Laid::marks`]) for its layout to be in place: half. A page selected keeps most; another
/// page whose fields are where its were, but not its labels or what is in its fields, few.
const LAID_MARKED: (usize, usize) = (1, 2);
/// The least blocks of more than one colour a layout ([`Laid`]) is told by: a few short lines
/// (a terminal's `59` and `60`) have the layout of any other lines as short (`39` and `40`).
const LAID_LEAST: usize = 48;

/// Whether what is around something ([`around`]) is in place on `s` by its layout alone
/// ([`Ink::laid`], [`LAID_KEPT`]): selected, or drawn again in other colours, where it was. Its
/// blocks of more than one colour are, and the blocks it is found by are of their marks
/// ([`LAID_MARKED`]), when it has them: another page whose fields are where its were (their
/// borders, blocks of more than one colour) isn't it, its labels and texts are other marks.
pub fn laid_in_place(s: &Surface, around: &Ink) -> bool {
    let Some(laid) = &around.laid else {
        return false;
    };
    let corners = ink_blocks(s.rect());
    let (w, h) = ink_block(s.rect());
    if (w, h) != around.block {
        return false;
    }
    let (mut was, mut kept, mut new, mut n) = (0, 0, 0, 0);
    for &(x, y) in &corners {
        let b = Rect {
            x,
            y,
            width: w,
            height: h,
        };
        if !in_band(b, laid.top.into(), laid.bottom.into(), laid.hole) {
            continue;
        }
        let Some(word) = laid.bits.get(n / 64) else {
            return false;
        };
        let then = word & (1 << (n % 64)) != 0;
        n += 1;
        let now = block_hash(s, x.into(), y.into(), w.into(), h.into()).is_some();
        was += usize::from(then);
        kept += usize::from(then && now);
        new += usize::from(!then && now);
    }
    // The blocks it is found by: how many are still of their marks.
    let (bw, bh) = (usize::from(w), usize::from(h));
    let alike = around
        .blocks
        .iter()
        .zip(&laid.marks)
        .filter(|&(&(x, y, _), &was)| {
            let (x, y) = (around.at.x + x, around.at.y + y);
            u32::from(x) + u32::from(w) <= u32::from(s.width)
                && u32::from(y) + u32::from(h) <= u32::from(s.height)
                && marks_alike(was, marks(s, x.into(), y.into(), bw, bh))
        })
        .count();
    n.div_ceil(64) == laid.bits.len()
        && was >= LAID_LEAST
        && kept * LAID_KEPT.1 >= was * LAID_KEPT.0
        && new * LAID_NEW.1 <= was * LAID_NEW.0
        && (laid.marks.is_empty()
            || laid.marks.len() == around.blocks.len()
                && alike * LAID_MARKED.1 >= laid.marks.len() * LAID_MARKED.0)
}

/// Where each of `arounds` (what is around typed fields and inks, [`around`]) is on `s`: as
/// [`find`] finds them, or where they were when none of them is found but their layout is in
/// place ([`laid_in_place`]): the page selected, or drawn again in other colours.
pub fn find_arounds(s: &Surface, arounds: &[Ink]) -> Vec<Vec<(i32, i32)>> {
    let mut places = find(s, arounds);
    for (found, around) in places.iter_mut().zip(arounds) {
        if found.is_empty() && laid_in_place(s, around) {
            found.push((0, 0));
        }
    }
    places
}

/// The boxes `inks` (what typings drew, at most [`MAX_BLANKS`] of them) are greyed at on `s`:
/// wherever each is found ([`find`]), and wherever what was around it is ([`Ink::around`]): selected
/// or drawn again in other colours, it isn't found by its own pixels.
/// Each box once, clipped to `s`.
pub fn boxes(s: &Surface, inks: &[Ink]) -> Vec<Rect> {
    let inks = &inks[..inks.len().min(MAX_BLANKS)];
    let mut out = Vec::new();
    if inks.is_empty() {
        return out;
    }
    let arounds: Vec<(usize, Ink)> = inks
        .iter()
        .enumerate()
        .filter_map(|(n, ink)| Some((n, ink.around.as_deref()?.clone())))
        .collect();
    // One pass over the picture for both: what a typing drew has no layout ([`Ink::laid`]), so
    // only what is around it is also found by that.
    let mut wanted = inks.to_vec();
    wanted.extend(arounds.iter().map(|(_, a)| a.clone()));
    let mut places = find_arounds(s, &wanted);
    let around_places = places.split_off(inks.len());
    for ((n, _), found) in arounds.iter().zip(around_places) {
        // The best-matched place of what is around it: where the ink is, whatever it shows.
        if let Some(&by) = found.first()
            && !places[*n].contains(&by)
        {
            places[*n].push(by);
        }
    }
    for (ink, places) in inks.iter().zip(places) {
        for by in places {
            if let Some(b) = moved(ink.at, by, s.width, s.height)
                && !out.contains(&b)
            {
                out.push(b);
            }
        }
    }
    out
}

/// Where each of `inks` is on `s`: the offsets from where it was drawn ([`Ink::at`]) at which at
/// least [`Ink::needs`] of its blocks are, each where it was in the box, by their pixels or by
/// their shapes ([`Ink::shapes`]: drawn again in other colours); the most-matched first, at most
/// [`MAX_PLACES`] of them.
pub fn find(s: &Surface, inks: &[Ink]) -> Vec<Vec<(i32, i32)>> {
    let mut counts: Vec<HashMap<(i32, i32), usize>> = vec![HashMap::new(); inks.len()];
    let mut sizes: Vec<(u16, u16)> = inks.iter().map(|i| i.block).collect();
    sizes.sort_unstable();
    sizes.dedup();
    for (bw, bh) in sizes {
        for term in [By::Colour, By::Shape] {
            // The blocks of this size, by hash: which ink, and its corner on the picture as drawn.
            let mut wanted: HashMap<u64, Vec<(usize, i32, i32)>> = HashMap::new();
            for (n, ink) in inks.iter().enumerate().filter(|(_, i)| i.block == (bw, bh)) {
                let hashes: Vec<u64> = match term {
                    By::Colour => ink.blocks.iter().map(|b| b.2).collect(),
                    By::Shape => ink.shapes.clone(),
                };
                for (&(dx, dy, _), hash) in ink.blocks.iter().zip(hashes) {
                    let x = i32::from(ink.at.x) + i32::from(dx);
                    let y = i32::from(ink.at.y) + i32::from(dy);
                    wanted.entry(hash).or_default().push((n, x, y));
                }
            }
            if wanted.is_empty() {
                continue;
            }
            // A place's count is the more of its two: by pixels, or by shapes.
            let mut found: Vec<HashMap<(i32, i32), usize>> = vec![HashMap::new(); inks.len()];
            let maybe = Maybe::of(wanted.keys());
            scan(s, term, (bw.into(), bh.into()), |x, y, hash| {
                if !maybe.may(hash) {
                    return;
                }
                if let Some(at) = wanted.get(&hash) {
                    for &(n, bx, by) in at {
                        *found[n].entry((x as i32 - bx, y as i32 - by)).or_default() += 1;
                    }
                }
            });
            for (counts, found) in counts.iter_mut().zip(found) {
                for (place, n) in found {
                    let c = counts.entry(place).or_default();
                    *c = (*c).max(n);
                }
            }
        }
    }
    inks.iter()
        .zip(counts)
        .map(|(ink, counts)| {
            let mut places: Vec<((i32, i32), usize)> = counts
                .into_iter()
                .filter(|&(_, n)| n >= ink.needs())
                .collect();
            places.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            places.truncate(MAX_PLACES);
            places.into_iter().map(|(p, _)| p).collect()
        })
        .collect()
}

/// Calls `hit` with each `w` × `h` block's corner and hash by `term` on `s`, but those of one
/// colour's hashes too: a rolling hash, a row's across and the rows' down, as [`hash_by`] makes
/// it.
fn scan(s: &Surface, term: By, (w, h): (usize, usize), mut hit: impl FnMut(usize, usize, u64)) {
    let (width, height) = (usize::from(s.width), usize::from(s.height));
    if w == 0 || h == 0 || w > width || h > height {
        return;
    }
    let across = width - w + 1;
    let out_along = ALONG.wrapping_pow(w as u32 - 1);
    let out_down = DOWN.wrapping_pow(h as u32 - 1);
    // Each row's terms, then its hashes of its `w` wide windows.
    let mut terms = vec![0u64; width];
    let mut row = |y: usize, out: &mut [u64]| {
        term.row(s, y, &mut terms);
        let mut r = 0u64;
        for &t in &terms[..w] {
            r = r.wrapping_mul(ALONG).wrapping_add(t);
        }
        out[0] = r;
        for (x, slot) in out.iter_mut().enumerate().take(across).skip(1) {
            let gone = terms[x - 1].wrapping_mul(out_along);
            r = r
                .wrapping_sub(gone)
                .wrapping_mul(ALONG)
                .wrapping_add(terms[x + w - 1]);
            *slot = r;
        }
    };
    // The last `h` rows' hashes, and their sum down: the blocks' hashes at the top row `y`.
    let mut rows = vec![vec![0u64; across]; h];
    let mut sums = vec![0u64; across];
    for (y, r) in rows.iter_mut().enumerate() {
        row(y, r);
        for (sum, &v) in sums.iter_mut().zip(r.iter()) {
            *sum = sum.wrapping_mul(DOWN).wrapping_add(v);
        }
    }
    let mut next = vec![0u64; across];
    for y in 0..=height - h {
        for (x, &sum) in sums.iter().enumerate() {
            hit(x, y, sum);
        }
        if y + h < height {
            row(y + h, &mut next);
            let oldest = &mut rows[y % h];
            for ((sum, &old), &new) in sums.iter_mut().zip(oldest.iter()).zip(next.iter()) {
                *sum = sum
                    .wrapping_sub(old.wrapping_mul(out_down))
                    .wrapping_mul(DOWN)
                    .wrapping_add(new);
            }
            std::mem::swap(oldest, &mut next);
        }
    }
}

/// The rect `at` moved by `by`, one pixel wider on every side, clipped to a `width` × `height`
/// picture: `None` when nothing of it is on it.
pub fn moved(at: Rect, by: (i32, i32), width: u16, height: u16) -> Option<Rect> {
    let x0 = (i32::from(at.x) + by.0 - 1).max(0);
    let y0 = (i32::from(at.y) + by.1 - 1).max(0);
    let x1 = (i32::from(at.x) + i32::from(at.width) + by.0 + 1).min(width.into());
    let y1 = (i32::from(at.y) + i32::from(at.height) + by.1 + 1).min(height.into());
    (x0 < x1 && y0 < y1).then(|| Rect {
        x: x0 as u16,
        y: y0 as u16,
        width: (x1 - x0) as u16,
        height: (y1 - y0) as u16,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A white picture.
    fn white(width: u16, height: u16) -> Surface {
        Surface {
            id: 0,
            width,
            height,
            pixels: vec![255; usize::from(width) * usize::from(height) * 4],
        }
    }

    /// Writes `text` as 6 × 13 glyphs at `x`, `y`: each character's own pattern of dark pixels,
    /// as a terminal's font draws it, the same wherever it is; a space all white.
    fn write(s: &mut Surface, x: u16, y: u16, text: &str) {
        write_in(s, x, y, text, [20, 20, 20]);
    }

    /// [`write`], its glyphs' dark pixels of the colour `rgb`.
    fn write_in(s: &mut Surface, x: u16, y: u16, text: &str, rgb: [u8; 3]) {
        for (n, c) in text.bytes().enumerate() {
            for gy in 0..13u16 {
                for gx in 0..6u16 {
                    let bit = u32::from(c)
                        .wrapping_mul(2_654_435_761u32)
                        .rotate_left(u32::from(gy * 6 + gx) % 32)
                        & 1;
                    let on = c != b' ' && gy > 1 && gy < 11 && gx > 0 && bit == 1;
                    let px = (usize::from(y + gy) * usize::from(s.width)
                        + usize::from(x + n as u16 * 6 + gx))
                        * 4;
                    let v = if on { rgb } else { [255; 3] };
                    s.pixels[px..px + 3].copy_from_slice(&v);
                }
            }
        }
    }

    /// A block of the cursor: solid.
    fn cursor(s: &mut Surface, x: u16, y: u16) {
        for gy in 0..13u16 {
            for gx in 0..6u16 {
                let px = (usize::from(y + gy) * usize::from(s.width) + usize::from(x + gx)) * 4;
                s.pixels[px..px + 3].copy_from_slice(&[0, 0, 0]);
            }
        }
    }

    /// Moves the picture's rows up by `by` (a terminal scrolling), white below.
    fn scroll(s: &mut Surface, by: u16) {
        let stride = usize::from(s.width) * 4;
        let by = usize::from(by) * stride;
        s.pixels.copy_within(by.., 0);
        let len = s.pixels.len();
        s.pixels[len - by..].fill(255);
    }

    #[test]
    fn the_rolling_hash_is_the_blocks_own() {
        let mut s = white(97, 41);
        write(&mut s, 3, 5, "abc xyz 0123");
        write(&mut s, 1, 22, "Q!");
        for (w, h) in [(8, 13), (8, 24), (3, 2), (1, 1), (97, 41)] {
            for term in [By::Colour, By::Shape] {
                let mut seen = 0;
                scan(&s, term, (w, h), |x, y, hash| {
                    seen += 1;
                    assert_eq!(hash_by(term, &s, x, y, w, h), hash, "{w}x{h} at {x},{y}");
                    if let By::Colour = term {
                        let own = block_hash(&s, x, y, w, h);
                        assert!(own.is_none_or(|own| own == hash), "{w}x{h} at {x},{y}");
                    }
                });
                assert_eq!(seen, (97 - w + 1) * (41 - h + 1));
            }
        }
    }

    /// A block's shape is the same with its colours swapped, or each changed for another, and
    /// not with the same colours in another shape.
    #[test]
    fn a_shape_is_kept_by_other_colours() {
        let mut s = white(60, 20);
        write(&mut s, 3, 3, "Zq-7");
        let mut swapped = white(60, 20);
        write_on(&mut swapped, 3, 3, "Zq-7", [255; 3], [20, 20, 20]);
        let mut other = white(60, 20);
        write(&mut other, 3, 3, "Zq-8");
        for x in 4..20 {
            let (a, b) = (
                hash_by(By::Shape, &s, x, 5, 8, 4),
                hash_by(By::Shape, &swapped, x, 5, 8, 4),
            );
            assert_eq!(a, b, "at {x}");
            assert_ne!(
                hash_by(By::Colour, &s, x, 5, 8, 4),
                hash_by(By::Colour, &swapped, x, 5, 8, 4)
            );
        }
        assert_ne!(
            hash_by(By::Shape, &s, 21, 5, 8, 4),
            hash_by(By::Shape, &other, 21, 5, 8, 4)
        );
    }

    /// A secret echoed in a terminal's line, the cursor after it: found where it was, then one
    /// line up after the terminal scrolled (the cursor gone from it), and nowhere once scrolled
    /// off the picture.
    #[test]
    fn an_echoed_secret_is_found_where_it_scrolled() {
        let (width, height) = (600, 400);
        let mut s = white(width, height);
        write(&mut s, 0, 366, "$ seq 1 60; read -r P");
        write(&mut s, 0, 380, "$ ");
        cursor(&mut s, 12, 380);
        let before = s.clone();
        write(&mut s, 12, 380, "fifth-bottom-OTP-555");
        cursor(&mut s, 132, 380);
        let inks = of(&before, &s);
        assert_eq!(inks.len(), 1);
        let ink = inks[0].clone();
        assert!(ink.at.x <= 12 && ink.at.right() >= 138, "{:?}", ink.at);
        assert_eq!(find(&s, std::slice::from_ref(&ink)), [vec![(0, 0)]]);

        // Return: the cursor goes to a new line, and the screen scrolls by a line.
        cursor(&mut s, 132, 380);
        write(&mut s, 132, 380, " ");
        scroll(&mut s, 13);
        write(&mut s, 0, 380, "$ ");
        cursor(&mut s, 12, 380);
        assert_eq!(find(&s, std::slice::from_ref(&ink)), [vec![(0, -13)]]);
        // A long part of it elsewhere (over a quarter of its blocks) is found there too, the
        // whole place first; a short one (a common word) isn't.
        write(&mut s, 0, 100, "OTP-555 fifth-bottom");
        write(&mut s, 0, 200, "fifth");
        assert_eq!(
            find(&s, std::slice::from_ref(&ink)),
            [vec![(0, -13), (48 - 12, 100 - 380)]]
        );
        // Scrolled off: nowhere.
        scroll(&mut s, 390);
        assert_eq!(find(&s, &[ink]), [Vec::<(i32, i32)>::new()]);
    }

    /// The image `observe` makes of all of `s`, blanking `inks`: its pixels' colours, by x, y.
    fn observed(s: &Surface, inks: Vec<Ink>) -> impl Fn(u32, u32) -> [u8; 3] + use<> {
        observed_with(s, Vec::new(), inks)
    }

    /// An observation of all of `s`, blanking `blank` and `inks`.
    fn whole(s: &Surface, blank: Vec<Rect>, inks: Vec<Ink>) -> salsa_ipc::frame::ObserveRequest {
        salsa_ipc::frame::ObserveRequest {
            id: 1,
            region: None,
            box_width: s.width,
            box_height: s.height,
            cursor: None,
            max_bytes: salsa_ipc::frame::MAX_OBSERVE_BYTES,
            unless_frame: None,
            blank,
            inks,
        }
    }

    /// [`observed`], blanking the rects `blank` too: the edge's typed fields, where it found them.
    fn observed_with(
        s: &Surface,
        blank: Vec<Rect>,
        inks: Vec<Ink>,
    ) -> impl Fn(u32, u32) -> [u8; 3] + use<> {
        let image = crate::observe::observe(Some(s), 1, 0, &whole(s, blank, inks))
            .image
            .unwrap();
        let decoder = png::Decoder::new(std::io::Cursor::new(image.data));
        let mut reader = decoder.read_info().unwrap();
        let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut rgb).unwrap();
        assert_eq!(info.color_type, png::ColorType::Rgb);
        let width = info.width;
        move |x, y| {
            let at = ((y * width + x) * 3) as usize;
            [rgb[at], rgb[at + 1], rgb[at + 2]]
        }
    }

    /// Two terminals: the echoed secret stays blanked after the screen around it
    /// changed and after it scrolled a line up, where the field then holds a new prompt, which
    /// shows. (The field itself is the edge's to blank, wherever what is around it is.)
    #[test]
    fn an_observation_blanks_the_secret_where_it_is() {
        use crate::observe::BLANK_RGB;
        let mut s = white(600, 400);
        write(&mut s, 0, 380, "$ ");
        cursor(&mut s, 12, 380);
        let before = s.clone();
        write(&mut s, 12, 380, "fifth-bottom-OTP-555");
        cursor(&mut s, 132, 380);
        let ink = of(&before, &s).remove(0);
        // The secret's pixels, and the field's beyond it.
        let (text, beyond) = ((20, 386), (400, 386));

        let px = observed(&s, vec![ink.clone()]);
        assert_eq!(px(text.0, text.1), BLANK_RGB);
        assert_eq!(px(beyond.0, beyond.1), [255; 3]);
        // What is around the field changed: the secret is still blanked.
        write(&mut s, 0, 10, "for i in 1 2 3 4 5 6 7 8; do printf");
        let px = observed(&s, vec![ink.clone()]);
        assert_eq!(px(text.0, text.1), BLANK_RGB);
        assert_eq!(px(beyond.0, beyond.1), [255; 3]);

        // Return, and the screen scrolls a line: the secret is blanked a line up, the new prompt
        // in the field shows.
        write(&mut s, 132, 380, " ");
        scroll(&mut s, 13);
        write(&mut s, 0, 380, "$ ");
        let px = observed(&s, vec![ink.clone()]);
        assert_eq!(px(text.0, text.1 - 13), BLANK_RGB);
        assert_eq!(px(beyond.0, beyond.1), [255; 3]);
        assert_ne!(px(3, 386), BLANK_RGB, "the prompt shows");
        // The answer says where it painted it, each
        // place once; an answer with no image, nowhere.
        let mut request = whole(&s, Vec::new(), vec![ink.clone(), ink.clone()]);
        let up = moved(ink.at, (0, -13), s.width, s.height).unwrap();
        assert_eq!(crate::observe::observe(Some(&s), 1, 0, &request).inks, [up]);
        request.unless_frame = Some(1);
        assert!(
            crate::observe::observe(Some(&s), 1, 0, &request)
                .inks
                .is_empty()
        );
    }

    /// A terminal with no `clear`: the field the agent named is the top line, but the
    /// terminal's cursor, where the keys go, is lower down. What the typing drew there is an ink
    /// of its own, blanked where it is (the field, nothing drawn in it, is the edge's to blank).
    #[test]
    fn an_echo_outside_the_field_is_blanked_where_it_is() {
        use crate::observe::BLANK_RGB;
        let field = Rect {
            x: 0,
            y: 0,
            width: 600,
            height: 14,
        };
        let mut s = white(600, 400);
        write(&mut s, 0, 1, "60");
        write(&mut s, 0, 243, "$ read -r P");
        cursor(&mut s, 0, 256);
        let before = s.clone();
        write(&mut s, 0, 256, "fourth-echoed-OTP-777");
        cursor(&mut s, 126, 256);
        let inks = of(&before, &s);
        assert_eq!(inks.len(), 1);
        assert!(
            u32::from(inks[0].at.y) >= field.bottom(),
            "it isn't in the field"
        );
        let px = observed(&s, inks);
        assert_eq!(px(30, 262), BLANK_RGB);
        assert_ne!(px(30, 249), BLANK_RGB, "the line above shows");
    }

    /// A terminal of 100 × 30 cells of 6 × 13 pixels on a 600 × 400 picture, as xterm draws it:
    /// lines wrap at its edge, and it scrolls when its cursor goes below its last line.
    struct Term {
        lines: Vec<String>,
        /// The rows of the line each character typed by [`Term::secret`] is on, and its column.
        secret: Vec<(usize, usize)>,
    }

    impl Term {
        const COLS: usize = 100;
        const ROWS: usize = 30;

        fn new() -> Self {
            Self {
                lines: vec![String::new()],
                secret: Vec::new(),
            }
        }

        fn put(&mut self, c: char) {
            if c == '\n' {
                self.lines.push(String::new());
            } else {
                if self.lines.last().unwrap().len() == Self::COLS {
                    self.lines.push(String::new());
                }
                self.lines.last_mut().unwrap().push(c);
            }
            if self.lines.len() > Self::ROWS {
                self.lines.remove(0);
                for at in &mut self.secret {
                    at.0 = at.0.wrapping_sub(1);
                }
            }
        }

        fn print(&mut self, text: &str) {
            text.chars().for_each(|c| self.put(c));
        }

        /// Types `text` as an echoed secret: where each character went is kept.
        fn secret(&mut self, text: &str) {
            for c in text.chars() {
                if self.lines.last().unwrap().len() == Self::COLS {
                    self.put('\n');
                }
                self.put(c);
                let row = self.lines.len() - 1;
                self.secret.push((row, self.lines[row].len() - 1));
            }
        }

        fn y(row: usize) -> u16 {
            1 + 13 * row as u16
        }

        /// The picture: each line, and the cursor after the last.
        fn picture(&self) -> Surface {
            let mut s = white(600, 400);
            for (row, line) in self.lines.iter().enumerate() {
                write(&mut s, 0, Self::y(row), line);
            }
            let last = self.lines.len() - 1;
            let col = self.lines[last].len().min(Self::COLS - 1);
            cursor(&mut s, col as u16 * 6, Self::y(last));
            s
        }

        /// The secret's characters on the picture now: the dark pixels of each, as `write` draws
        /// them.
        fn secret_pixels(&self, s: &Surface) -> Vec<(u32, u32)> {
            let mut out = Vec::new();
            for &(row, col) in self.secret.iter().filter(|a| a.0 < Self::ROWS) {
                for gy in 0..13 {
                    for gx in 0..6 {
                        let (x, y) = (col as u32 * 6 + gx, u32::from(Self::y(row)) + gy);
                        let px = (y as usize * usize::from(s.width) + x as usize) * 4;
                        if s.pixels[px] < 128 {
                            out.push((x, y));
                        }
                    }
                }
            }
            out
        }
    }

    /// What a typing drew is the new: what only moved isn't. Text in the field and an echo
    /// lower down, apart, are two inks, each with what is around it; a lone changed block (one to
    /// find it by) is none. Nothing changed, or pictures of other sizes: none.
    #[test]
    fn a_fields_ink_is_what_typing_changed_in_it() {
        let mut s = white(600, 400);
        write(&mut s, 0, 1, "$ ");
        write(&mut s, 0, 200, "$ read -r P");
        let before = s.clone();
        write(&mut s, 12, 1, "typed");
        write(&mut s, 0, 213, "echoed");
        // One pixel: a block to find it by, alone.
        let px = (300 * 600 + 300) * 4;
        s.pixels[px..px + 3].copy_from_slice(&[0, 0, 0]);
        let inks = of(&before, &s);
        let got: Vec<_> = inks.iter().map(|i| i.at).collect();
        assert_eq!(got.len(), 2, "{inks:?}");
        for at in [
            Rect {
                x: 8,
                y: 0,
                width: 40,
                height: 12,
            },
            Rect {
                x: 0,
                y: 212,
                width: 40,
                height: 12,
            },
        ] {
            assert!(got.contains(&at), "{got:?}");
        }
        assert!(inks.iter().all(|i| i.block == (8, 4) && i.needs() >= 2));
        // What is around each: the echo's, the line above it, outside its box.
        let around = inks
            .iter()
            .find(|i| i.at.y == 212)
            .and_then(|i| i.around.as_deref())
            .expect("the echo has the line above it around it");
        assert!(
            around.at.y <= 200 && around.at.bottom() <= 213 + 24,
            "{around:?}"
        );
        let shown = format!("{:?}", inks[0]);
        assert!(
            shown.contains("blocks: ") && !shown.contains("blocks: ["),
            "{shown}"
        );
        assert!(of(&s, &s).is_empty());
        assert!(of(&white(600, 399), &s).is_empty());
    }

    /// A browser form: the text under the field, drawn again once the field took
    /// the focus (its coloured anti-aliasing turned grey: each pixel's colour changed, its
    /// lightness barely), isn't ink; what was typed into the field, over its placeholder too, is.
    #[test]
    fn text_drawn_again_isnt_ink() {
        let mut s = white(600, 200);
        write_in(&mut s, 100, 41, "one-time code", [117, 117, 117]);
        write_in(&mut s, 10, 80, "Waiting for the code.", [60, 15, 0]);
        let before = s.clone();
        write(&mut s, 100, 41, "             ");
        write(&mut s, 100, 41, "Q7-secret-81");
        write_in(&mut s, 10, 80, "Waiting for the code.", [20, 20, 20]);
        let inks = of(&before, &s);
        let got: Vec<_> = inks.iter().map(|i| i.at).collect();
        assert_eq!(
            got,
            [Rect {
                x: 96,
                y: 40,
                width: 80,
                height: 12
            }],
            "{inks:?}"
        );
    }

    /// A terminal whose typing wrapped and scrolled it: what moved isn't drawn, so
    /// that only the echo is blanked, its two parts where they are, and none of the terminal's
    /// other lines in any later picture, as its output scrolls the echo up and off.
    #[test]
    fn a_typing_that_scrolls_inks_only_what_it_drew() {
        use crate::observe::BLANK_RGB;
        let mut t = Term::new();
        t.print("salsa-test$ seq 1 40; printf 'Enter the one-time code ...'; read -r P\n");
        for n in 1..=40 {
            t.print(&format!("{n}\n"));
        }
        t.print("Enter the one-time code for deploy@build-host-42.internal.example.com (expires 5 min): ");
        let before = t.picture();
        t.secret("Zq9-Secret-Wrap-7731");
        let after = t.picture();
        let inks = of(&before, &after);
        // The echo's two parts: the end of the prompt's line, and the start of the next.
        let (end, start) = (Term::y(Term::ROWS - 2), Term::y(Term::ROWS - 1));
        assert_eq!(inks.len(), 2, "{inks:?}");
        for ink in &inks {
            let first = ink.at.y <= end + 13
                && u32::from(ink.at.y) + u32::from(ink.at.height) >= u32::from(end)
                && ink.at.x >= 87 * 6 - 8;
            let second = ink.at.y + 4 >= start && ink.at.right() <= 8 * 6 + 8;
            assert!(first || second, "{:?} isn't the echo's", ink.at);
        }

        // Each later picture: the echo blanked wherever it is, and no other line touched.
        let check = |t: &Term| {
            let s = t.picture();
            let px = observed(&s, inks.clone());
            for (x, y) in t.secret_pixels(&s) {
                assert_eq!(px(x, y), BLANK_RGB, "the echo at {x},{y}");
            }
            let echo_rows: Vec<usize> = t.secret.iter().map(|a| a.0).collect();
            for row in (0..t.lines.len()).filter(|r| !echo_rows.iter().any(|e| e.abs_diff(*r) <= 1))
            {
                let y0 = u32::from(Term::y(row));
                for y in y0..y0 + 13 {
                    for x in 0..600 {
                        assert_ne!(
                            px(x, y),
                            BLANK_RGB,
                            "row {row} ({:?}) at {x},{y}",
                            t.lines[row]
                        );
                    }
                }
            }
        };
        check(&t);
        t.print("\nsalsa-test$ ");
        check(&t);
        for (from, to) in [(1, 3), (101, 107), (201, 207), (301, 305)] {
            t.print(&format!("seq {from} {to}\n"));
            for n in from..=to {
                t.print(&format!("{n}\n"));
            }
            t.print("salsa-test$ ");
            check(&t);
        }
        t.print(&"x\n".repeat(40));
        check(&t);
    }

    /// A code among 60 lines of digits: typed at the bottom line after a prompt, then
    /// scrolled up line by line by more digits, blanked where it is each time, and the digits
    /// under it shown.
    #[test]
    fn a_code_among_digits_is_blanked_as_it_scrolls() {
        // (A line that holds most of the code in a row, as 400123 does 001234's, is blanked too:
        // the safe side.)
        for code in ["482913", "130457", "905521"] {
            code_among_digits(code);
        }
    }

    fn code_among_digits(code: &str) {
        use crate::observe::BLANK_RGB;
        let mut t = Term::new();
        for n in 400_000..=400_060 {
            t.print(&format!("{n}\n"));
        }
        t.print("Code: ");
        let before = t.picture();
        t.secret(code);
        let inks = of(&before, &t.picture());
        assert_eq!(inks.len(), 1, "{inks:?}");
        assert!(inks[0].at.x >= 32 && inks[0].at.y + 16 >= Term::y(Term::ROWS - 1));
        for n in 0..32 {
            let s = t.picture();
            let px = observed(&s, inks.clone());
            let shown = t.secret_pixels(&s);
            assert_eq!(shown.is_empty(), n > 29, "after {n} lines");
            for (x, y) in shown {
                assert_eq!(px(x, y), BLANK_RGB, "after {n} lines, at {x},{y}");
            }
            // A line of digits under it shows.
            let below = u32::from(Term::y(Term::ROWS - 1)) + 6;
            assert!(
                n == 0 || (0..36).any(|x| px(x, below) != BLANK_RGB && px(x, below) != [255; 3]),
                "{code} after {n} lines, the last line is blanked: {:?}",
                (0..36).map(|x| px(x, below)).collect::<Vec<_>>()
            );
            t.print(&format!("\n{}", 400_100 + n));
        }
    }

    /// What is around a field tells where it is: an echo-less field (`read -rs`) on a terminal's
    /// last line is in place until Return scrolls it a line up, and not once more lines took its
    /// place; a form's password field is, while its dots are shown as text and what is beside it
    /// changed, but not once the page goes.
    #[test]
    fn a_fields_line_tells_whether_it_is_where_it_was() {
        let mut t = Term::new();
        for n in 1..=40 {
            t.print(&format!("{n}\n"));
        }
        t.print("Secret: ");
        let y = Term::y(Term::ROWS - 1);
        let field = Rect {
            x: 48,
            y: y - 1,
            width: 400,
            height: 15,
        };
        let s = t.picture();
        let at = around(None, &s, field).expect("the line has blocks to tell it by");
        assert_eq!(find(&s, std::slice::from_ref(&at)), [vec![(0, 0)]]);
        t.print("\nsalsa-test$ ");
        let places = find(&t.picture(), std::slice::from_ref(&at)).remove(0);
        assert_eq!(places, [(0, -13)]);
        t.print("echo LAST-LINE-VISIBLE?\nLAST-LINE-VISIBLE?\nsalsa-test$ ");
        assert!(!find(&t.picture(), std::slice::from_ref(&at))[0].contains(&(0, 0)));

        // A form: a heading above, a label, the field's box, its dots; other things along its
        // row; a link under it.
        let mut s = white(600, 400);
        write(&mut s, 10, 172, "Sign in to build-host-42");
        write(&mut s, 10, 226, "Forgot your password?");
        write(&mut s, 10, 200, "Password:");
        for x in 80..330 {
            for y in [198, 214] {
                let px = (y * 600 + x) * 4;
                s.pixels[px..px + 3].copy_from_slice(&[90, 90, 90]);
            }
        }
        write(&mut s, 90, 200, "**********");
        write(&mut s, 350, 200, "[x] Remember me   [Help]");
        let field = Rect {
            x: 80,
            y: 198,
            width: 250,
            height: 17,
        };
        let at =
            around(None, &s, field).expect("the form has blocks around the field to tell it by");
        write(&mut s, 90, 200, "Pa55-word!");
        write(&mut s, 350, 200, "[ ] Remember me   [Help]");
        assert!(
            find(&s, std::slice::from_ref(&at))[0].contains(&(0, 0)),
            "shown"
        );
        assert!(find(&white(600, 400), &[at])[0].is_empty(), "the page went");
        // Rows of one colour tell nothing, nor what is on the field's own rows alone.
        assert!(around(None, &white(600, 400), field).is_none());
        let mut row = white(600, 400);
        write(&mut row, 10, 200, "Password:");
        write(&mut row, 350, 200, "[x] Remember me   [Help]");
        assert!(around(None, &row, field).is_none());
    }

    /// [`write`], its glyphs' pixels `fg` on `bg`: a selection's, a terminal's reverse video.
    fn write_on(s: &mut Surface, x: u16, y: u16, text: &str, fg: [u8; 3], bg: [u8; 3]) {
        let mut glyphs = white(6 * text.len() as u16, 13);
        write(&mut glyphs, 0, 0, text);
        for gy in 0..13usize {
            for gx in 0..usize::from(glyphs.width) {
                let on = glyphs.pixels[(gy * usize::from(glyphs.width) + gx) * 4] < 128;
                let px = ((usize::from(y) + gy) * usize::from(s.width) + usize::from(x) + gx) * 4;
                s.pixels[px..px + 3].copy_from_slice(if on { &fg } else { &bg });
            }
        }
    }

    /// Every pixel of the glyphs [`write`] draws of `text` at `x`, `y` is blanked in `px`.
    fn all_blanked(px: &impl Fn(u32, u32) -> [u8; 3], x: u16, y: u16, text: &str, what: &str) {
        let mut glyphs = white(6 * text.len() as u16, 13);
        write(&mut glyphs, 0, 0, text);
        for gy in 0..13u32 {
            for gx in 0..u32::from(glyphs.width) {
                if glyphs.pixels[(gy * u32::from(glyphs.width) + gx) as usize * 4] < 128 {
                    let (x, y) = (u32::from(x) + gx, u32::from(y) + gy);
                    assert_eq!(px(x, y), crate::observe::BLANK_RGB, "{what} at {x},{y}");
                }
            }
        }
    }

    /// What a type_secret typed in place:
    /// a password's Show button that shows the typed value in the field, and the typed
    /// text selected (white on blue), leave what is around the field in place, so the edge
    /// blanks the field where it was whatever it shows; the whole page selected leaves its
    /// layout in place; and what the typing drew is blanked where what was around it is, though
    /// its own pixels, selected, aren't found. Another page is none of it.
    #[test]
    fn a_shown_or_selected_secret_stays_blanked_where_it_was() {
        let field = Rect {
            x: 43,
            y: 324,
            width: 349,
            height: 41,
        };
        let value = "Zq6-2f89c3d4-25490";
        let form = |shown: &str, button: &str| {
            let mut s = white(600, 500);
            write(&mut s, 42, 290, "Sign in to the deploy console");
            write(&mut s, 42, 306, "One-time password");
            for x in 42..393 {
                for y in [323, 365] {
                    let px = (y * 600 + x) * 4;
                    s.pixels[px..px + 3].copy_from_slice(&[118, 118, 118]);
                }
            }
            write(&mut s, 50, 338, shown);
            write(&mut s, 410, 338, button);
            write(&mut s, 42, 380, "Forgot your password? Ask an admin");
            write(&mut s, 42, 400, "[ Sign in ]");
            s
        };
        let before = form("", "[Show]");
        let dots = "*".repeat(value.len());
        let typed = form(&dots, "[Show]");
        let inks = of(&before, &typed);
        let at =
            around(Some(&before), &typed, field).expect("the form has blocks around the field");
        // Shown: what is around the field is in place, its button's label changed too.
        let shown = form(value, "[Hide]");
        let places = find(&shown, std::slice::from_ref(&at)).remove(0);
        assert_eq!(places.first(), Some(&(0, 0)), "{places:?}");
        assert!(
            find(&shown, &inks).iter().all(Vec::is_empty),
            "the dots are gone"
        );
        let px = observed_with(&shown, vec![field], inks.clone());
        all_blanked(&px, 50, 338, value, "the shown password");
        let shows = |x0: u32, y: u32| {
            (x0..x0 + 30).any(|x| ![crate::observe::BLANK_RGB, [255; 3]].contains(&px(x, y)))
        };
        assert!(shows(42, 296), "the heading shows");
        assert!(shows(410, 344), "the button shows");
        // The page went: nowhere, by its blocks or its layout.
        assert!(find_arounds(&white(600, 500), std::slice::from_ref(&at))[0].is_empty());
        let mut other = white(600, 500);
        for (n, line) in ["Deploys", "build-host-42  ok  3 min ago", "Sign out"]
            .iter()
            .enumerate()
        {
            write(&mut other, 42, 200 + 40 * n as u16, line);
        }
        assert!(find_arounds(&other, std::slice::from_ref(&at))[0].is_empty());
        // The whole page selected, the password shown: none of what is around the field is the
        // same, but its layout is in place, so the field is.
        let mut all = shown.clone();
        for (x, y, text) in [
            (42, 290, "Sign in to the deploy console"),
            (42, 306, "One-time password"),
            (50, 338, value),
            (410, 338, "[Hide]"),
            (42, 380, "Forgot your password? Ask an admin"),
            (42, 400, "[ Sign in ]"),
        ] {
            // A browser's selection: its line's box blue, taller than the glyphs.
            for py in y - 4..y + 17 {
                for px in x - 1..x + 6 * text.len() as u16 + 1 {
                    let i = (usize::from(py) * 600 + usize::from(px)) * 4;
                    all.pixels[i..i + 3].copy_from_slice(&[51, 103, 214]);
                }
            }
            write_on(&mut all, x, y, text, [255; 3], [51, 103, 214]);
        }
        assert!(find(&all, std::slice::from_ref(&at))[0].is_empty());
        assert_eq!(
            find_arounds(&all, std::slice::from_ref(&at)),
            [vec![(0, 0)]]
        );

        // A text field (its value shown as typed), the value selected: white on blue.
        let typed = form(value, "[Show]");
        let inks = of(&before, &typed);
        let mut selected = typed.clone();
        write_on(&mut selected, 50, 338, value, [255; 3], [51, 103, 214]);
        assert_eq!(
            find(&selected, std::slice::from_ref(&at))[0].first(),
            Some(&(0, 0))
        );
        let px = observed_with(&selected, Vec::new(), inks);
        all_blanked(
            &px,
            50,
            338,
            value,
            "the selected value, by what is around it",
        );
    }

    /// A secret typed after a shell's prompt on its last line: what is around its echo is the
    /// lines above, not the prompt beside it, so a later prompt on the last line, the command
    /// being typed after it, isn't blanked where the echo was.
    #[test]
    fn a_later_prompt_isnt_blanked_where_an_echo_was() {
        use crate::observe::BLANK_RGB;
        let mut t = Term::new();
        for n in 1..=40 {
            t.print(&format!("line {n}\n"));
        }
        t.print("salsa-test$ ");
        let before = t.picture();
        t.secret("prompt-OTP-777001");
        let inks = of(&before, &t.picture());
        assert_eq!(inks.len(), 1, "{inks:?}");
        t.print("\nbash: prompt-OTP-777001: command not found\nsalsa-test$ seq 1 30\n");
        for n in 1..=30 {
            t.print(&format!("{n}\n"));
        }
        t.print("salsa-test$ echo next");
        let s = t.picture();
        let px = observed(&s, inks);
        // The last lines' glyphs: what the command printed, and the new prompt and its command.
        for row in Term::ROWS - 5..Term::ROWS {
            let y0 = u32::from(Term::y(row));
            for (x, y) in (0..600).flat_map(|x| (y0 + 2..y0 + 11).map(move |y| (x, y))) {
                assert_ne!(px(x, y), BLANK_RGB, "{:?} blanked at {x},{y}", t.lines[row]);
            }
        }
    }

    /// An xterm: `seq 1 60; read -r P` with the field on the last line, the secret typed,
    /// Return (the terminal scrolls the echo a line up), and the echo's line selected (reverse
    /// video): its pixels aren't the echo's, but its shape is, and what was around it moved with
    /// it, so it stays blanked there by either, and what is around the field tells the edge it is a line up, not over the
    /// new prompt; and once longer lines took its place, that it is gone.
    #[test]
    fn a_selected_echo_stays_blanked_where_it_scrolled() {
        use crate::observe::BLANK_RGB;
        let mut t = Term::new();
        t.print("salsa-test$ seq 1 60; read -r P\n");
        for n in 1..=60 {
            t.print(&format!("{n}\n"));
        }
        let before = t.picture();
        let y = Term::y(Term::ROWS - 1);
        let field = Rect {
            x: 0,
            y: y - 1,
            width: 600,
            height: 15,
        };
        let value = "xsel-OTP-480213";
        t.secret(value);
        let after = t.picture();
        let inks = of(&before, &after);
        let at = around(Some(&before), &after, field).expect("the lines above the field");
        t.print("\nsalsa-test$ ");
        let mut s = t.picture();
        assert_eq!(
            find(&s, std::slice::from_ref(&at))[0].first(),
            Some(&(0, -13))
        );
        write_on(&mut s, 0, y - 13, value, [255; 3], [20, 20, 20]);
        assert_eq!(
            find(&s, &inks)[0].first(),
            Some(&(0, -13)),
            "selected, found by its shape"
        );
        all_blanked(&observed(&s, inks.clone()), 0, y - 13, value, "the echo");
        // Drawn again in another shape too (a browser's selection, other anti-aliasing): not
        // found by its own blocks, but where what was around it is.
        let shapeless: Vec<Ink> = inks
            .iter()
            .cloned()
            .map(|mut i| {
                i.shapes.clear();
                i
            })
            .collect();
        assert!(
            find(&s, &shapeless).iter().all(Vec::is_empty),
            "selected, not found by its pixels"
        );
        let px = observed(&s, shapeless);
        all_blanked(&px, 0, y - 13, value, "the selected echo");
        // The new prompt, the lines above: shown.
        assert_ne!(px(3, u32::from(y) + 6), BLANK_RGB, "the new prompt shows");
        assert!(
            (0..60).any(|x| px(x, u32::from(y) - 26 + 6) != BLANK_RGB
                && px(x, u32::from(y) - 26 + 6) != [255; 3]),
            "the line above shows"
        );
        // Longer lines printed over where it was, the echo scrolled off: gone, by its blocks and
        // by its layout, so the edge's field no longer hides the last line.
        t.print("seq 400000 400040; echo LAST-LINE-VISIBLE\n");
        for n in 400_000..=400_040 {
            t.print(&format!("{n}\n"));
        }
        t.print("LAST-LINE-VISIBLE\nsalsa-test$ ");
        assert_eq!(
            find_arounds(&t.picture(), std::slice::from_ref(&at)),
            [Vec::<(i32, i32)>::new()]
        );
        // Lines as short as those around it then (`39` and `40` for `59` and `60`), in another
        // command's output: not it, though laid out alike.
        let mut t = Term::new();
        t.print("salsa-test$ clear; seq 1 40; printf 'Secret: '; read -rs P\n");
        for n in 1..=40 {
            t.print(&format!("{n}\n"));
        }
        t.print("Secret: ");
        let arounds: Vec<Ink> = inks
            .iter()
            .filter_map(|i| i.around.as_deref().cloned())
            .collect();
        assert!(!arounds.is_empty());
        let s = t.picture();
        assert!(find_arounds(&s, &arounds).iter().all(Vec::is_empty));
        assert!(find_arounds(&s, std::slice::from_ref(&at))[0].is_empty());
    }

    /// An xterm: a secret typed on a cleared
    /// screen's first line, or below blank lines, has nothing around it to find it by. After
    /// Return and long lines printed under it, the echo selected in place (reverse video) is
    /// found by its shape, the colours swapped, and blanked; the lines under it show.
    #[test]
    fn a_selected_echo_with_nothing_around_it_stays_blanked() {
        use crate::observe::BLANK_RGB;
        for (blank_lines, value) in [(0, "again-OTP-61208"), (5, "blank-OTP-27759")] {
            let mut t = Term::new();
            t.print(&"\n".repeat(blank_lines));
            let before = t.picture();
            t.secret(value);
            let inks = of(&before, &t.picture());
            assert_eq!(inks.len(), 1, "{inks:?}");
            assert!(inks[0].around.is_none(), "nothing around it");
            t.print(&format!("\nGOT-{}\nsalsa-test$ ", value.len()));
            t.print("for i in 1 2 3 4 5 6 7 8; do printf %090d\\\\n $i; done\n");
            for i in 1..=8 {
                t.print(&format!("{i:090}\n"));
            }
            t.print("salsa-test$ ");
            let y = Term::y(blank_lines);
            let mut s = t.picture();
            let px = observed(&s, inks.clone());
            all_blanked(&px, 0, y, value, "the echo");
            // Drag-selected in place, as xterm draws it: reverse video, on to where the drag
            // ended.
            write_on(&mut s, 0, y, value, [255; 3], [20, 20, 20]);
            write_on(
                &mut s,
                6 * value.len() as u16,
                y,
                &" ".repeat(26),
                [255; 3],
                [20, 20, 20],
            );
            let px = observed(&s, inks.clone());
            all_blanked(&px, 0, y, value, "the selected echo");
            // The lines under it show.
            for row in blank_lines + 1..t.lines.len() {
                let y0 = u32::from(Term::y(row));
                assert!(
                    (0..600)
                        .any(|x| (y0 + 2..y0 + 11)
                            .any(|y| ![BLANK_RGB, [255; 3]].contains(&px(x, y)))),
                    "{:?} shows",
                    t.lines[row]
                );
                for x in 0..600 {
                    assert_ne!(px(x, y0 + 6), BLANK_RGB, "{:?} at {x}", t.lines[row]);
                }
            }
        }
    }

    /// An xterm, mid-screen below blank lines: its cursor, taller than the field
    /// the agent named, sticks out under the field's rows, and on a blank screen its edges are the
    /// only blocks there alone. What the typing drew isn't what is around the field: so the field
    /// isn't found where the cursor went later (a new prompt's, the field's grey over it), and
    /// with nothing else around it, it has nothing around it.
    #[test]
    fn a_fields_around_isnt_what_the_typing_drew() {
        let field = Rect {
            x: 0,
            y: 65,
            width: 600,
            height: 13,
        };
        let tall_cursor = |s: &mut Surface, x: u16, y: u16| {
            for gy in 0..17u16 {
                for gx in 0..6u16 {
                    let px = (usize::from(y + gy) * usize::from(s.width) + usize::from(x + gx)) * 4;
                    s.pixels[px..px + 3].copy_from_slice(&[0, 0, 0]);
                }
            }
        };
        let mut before = white(600, 400);
        tall_cursor(&mut before, 0, 66);
        let mut after = white(600, 400);
        write(&mut after, 0, 66, "blank-OTP-27759");
        tall_cursor(&mut after, 92, 66);
        let taken = around(None, &after, field).expect("the cursor's edges, alone");
        let mut later = white(600, 400);
        write(&mut later, 0, 66, "blank-OTP-27759");
        write(&mut later, 0, 209, "salsa-test$ ");
        tall_cursor(&mut later, 72, 209);
        assert!(
            !find(&later, std::slice::from_ref(&taken))[0].is_empty(),
            "the cursor is found where it went"
        );
        assert_eq!(around(Some(&before), &after, field), None);
        // What was there before stays around it: a label above the field.
        write(&mut before, 0, 40, "Enter the deploy code:");
        write(&mut after, 0, 40, "Enter the deploy code:");
        let at = around(Some(&before), &after, field).expect("the label");
        assert!(at.at.bottom() <= u32::from(field.y), "{at:?}");
        // What only moved stays around it: a terminal's lines its typing wrapped and scrolled.
        let mut t = Term::new();
        for n in 1..=40 {
            t.print(&format!("line {n}\n"));
        }
        t.print(&"x".repeat(95));
        let before = t.picture();
        t.secret("wrap-OTP-123456");
        let after = t.picture();
        let y = Term::y(Term::ROWS - 1);
        let field = Rect {
            x: 0,
            y: y - 1,
            width: 600,
            height: 15,
        };
        assert!(around(Some(&before), &after, field).is_some());
    }

    /// The sizes of a sign-in form's fields, as Chromium draws them on dev-vnc (measured): a
    /// field's height, and how many rows are between its focus ring and its caret's ends.
    /// Chromium's default input (25 px, the caret a row from the ring), a 16 px font's (29 px,
    /// the same), one padded by 8 px (36 px, 6 rows), and a caret that touches the ring.
    const FIELDS: [(u16, u16); 4] = [(25, 1), (29, 1), (36, 6), (25, 0)];

    /// A sign-in form's three fields of 360 × `height` at x 40, y 40, 110 and 200, as Chromium
    /// draws them on dev-vnc (measured): a 1 px grey border; the `ring` field's 2 px dark ring
    /// over its border and the pixel inside it, its corners rounded; a 1 px caret in the `caret`
    /// field, `gap` rows from the ring at each end, after the last glyph, over its anti-aliased
    /// edge; and with `underline`, the spelling check's wavy line under the user name's first
    /// word, which shows while it has the focus. Each field's text from x 44, in the middle of
    /// its height: the user name's and another's typed before, the password's `password`.
    fn form(
        (height, gap): (u16, u16),
        ring: Option<usize>,
        caret: Option<usize>,
        underline: bool,
        password: &str,
    ) -> Surface {
        let mut s = white(600, 300);
        let texts = ["alice-agent", password, "someone-else"];
        let put = |s: &mut Surface, x: u16, y: u16, v: u8| {
            let px = (usize::from(y) * 600 + usize::from(x)) * 4;
            s.pixels[px..px + 3].copy_from_slice(&[v; 3]);
        };
        for (n, (top, text)) in TOPS.into_iter().zip(texts).enumerate() {
            let (l, t, r, b) = (40, top, 399, top + height - 1);
            let text_y = top + (height - 13) / 2;
            for x in l..=r {
                put(&mut s, x, t, 118);
                put(&mut s, x, b, 118);
            }
            for y in t..=b {
                put(&mut s, l, y, 118);
                put(&mut s, r, y, 118);
            }
            write(&mut s, 44, text_y, text);
            if ring == Some(n) {
                for d in 0..2 {
                    for x in l + 2..=r - 2 {
                        put(&mut s, x, t + d, 16);
                        put(&mut s, x, b - d, 16);
                    }
                    for y in t + 2..=b - 2 {
                        put(&mut s, l + d, y, 16);
                        put(&mut s, r - d, y, 16);
                    }
                }
            }
            // The last glyph's anti-aliasing, two pixels past its cell's edge, and the caret there.
            let x = 44 + 6 * text.len() as u16 + 1;
            put(&mut s, x, text_y + 4, 160);
            put(&mut s, x, text_y + 5, 160);
            if caret == Some(n) {
                for y in t + 2 + gap..=b - 2 - gap {
                    put(&mut s, x, y, 0);
                }
            }
            if underline && n == 0 {
                for x in 44..74 {
                    put(
                        &mut s,
                        x,
                        text_y + 12 + [0, 1, 2, 1][usize::from(x / 2 % 4)],
                        88,
                    );
                }
            }
        }
        s
    }

    /// The tops of [`form`]'s fields: the user name's, the password's and another's.
    const TOPS: [u16; 3] = [40, 110, 200];

    /// A secret typed into the field after another's: an agent types its user name, then
    /// type_secrets the password into the next field, whose click takes the user name's field's
    /// focus ring, caret and spelling underline away. That isn't ink: the user name, and another
    /// field of its style, show in every observation, while the password typed (and its field's
    /// ring and caret, which came) is blanked. So on each of [`FIELDS`]: a caret a row from the
    /// ring, or touching it, is a mark with it, and the two are told apart.
    #[test]
    fn a_focus_ring_or_caret_taken_away_isnt_ink() {
        use crate::observe::BLANK_RGB;
        for size in FIELDS {
            let (height, _) = size;
            let before = form(size, Some(0), Some(0), true, "");
            let after = form(size, Some(1), Some(1), false, "Zq9-ring-41207");
            let inks = of(&before, &after);
            assert!(!inks.is_empty(), "{size:?}");
            for ink in &inks {
                assert!(
                    ink.at.y + 5 >= TOPS[1] && ink.at.bottom() <= u32::from(TOPS[1] + height + 5),
                    "{size:?}: only in the password's field: {inks:?}"
                );
            }
            let px = observed(&after, inks.clone());
            let text_y = (height - 13) / 2;
            all_blanked(&px, 44, TOPS[1] + text_y, "Zq9-ring-41207", "the password");
            for (top, text) in [(TOPS[0], "alice-agent"), (TOPS[2], "someone-else")] {
                for x in 40..400 {
                    for y in top..top + height {
                        assert_ne!(px(x, y.into()), BLANK_RGB, "{size:?}: {text} at {x}, {y}");
                    }
                }
            }
            // Each alone, the ring and caret together, and the ring that came alone.
            let unfocused = form(size, None, None, false, "");
            for (ring, caret, underline) in [
                (Some(0), None, false),
                (None, Some(0), false),
                (None, None, true),
                (Some(0), Some(0), false),
            ] {
                let before = form(size, ring, caret, underline, "");
                assert!(
                    of(&before, &unfocused).is_empty(),
                    "{size:?}: {ring:?} {caret:?} {underline}"
                );
            }
            assert!(of(&unfocused, &form(size, Some(1), None, false, "")).is_empty());
        }
    }

    /// What a line taken away or a ring is told from: a line drawn stands out from what is
    /// beside it, dark on light or light on dark, and a box's outline is thin. A
    /// secret of strokes (`l`, `|`, `1` as a sans-serif font draws them, 1 px wide) and
    /// underscores is ink; a caret taken away among them, dark or light, is none.
    #[test]
    fn a_line_drawn_is_ink_though_a_caret_taken_away_isnt() {
        let fill = |s: &mut Surface, r: Rect, v: u8| {
            for y in r.y..r.y + r.height {
                for x in r.x..r.x + r.width {
                    let px = (usize::from(y) * 600 + usize::from(x)) * 4;
                    s.pixels[px..px + 3].copy_from_slice(&[v; 3]);
                }
            }
        };
        let line = |x: u16| Rect {
            x,
            y: 52,
            width: 1,
            height: 12,
        };
        // Strokes as a proportional font sets them: at uneven steps, of a few heights.
        let strokes = [48, 51, 57, 60, 66, 70, 73, 79, 84, 87, 93, 98];
        for (field, ink) in [(255, 20), (30, 235)] {
            let mut before = white(600, 200);
            write(&mut before, 46, 20, "Paste the code:");
            fill(
                &mut before,
                Rect {
                    x: 40,
                    y: 44,
                    width: 360,
                    height: 28,
                },
                field,
            );
            let mut after = before.clone();
            for (n, x) in strokes.into_iter().enumerate() {
                let mut l = line(x);
                l.y += n as u16 % 3;
                l.height -= n as u16 % 2 * 2;
                fill(&mut after, l, ink);
            }
            // And a line across under them, as underscores draw it.
            let under = Rect {
                x: 48,
                y: 68,
                width: 52,
                height: 1,
            };
            fill(&mut after, under, ink);
            let inks = of(&before, &after);
            assert_eq!(inks.len(), 1, "{field}: {inks:?}");
            let at = inks[0].at;
            assert!(
                at.x <= 48 && at.right() > 98 && at.bottom() > 68,
                "{inks:?}"
            );
            // A caret of the field's ink among them, taken away.
            let mut caret = after.clone();
            fill(
                &mut caret,
                Rect {
                    x: 62,
                    y: 48,
                    width: 1,
                    height: 20,
                },
                ink,
            );
            assert!(of(&caret, &after).is_empty(), "{field}");
            // A caret that an underline touches, as a misspelled last word's: taken away, the
            // caret is a line down and the underline the rest; drawn, neither is.
            let mut touching = before.clone();
            let caret = Rect {
                x: 300,
                y: 48,
                width: 1,
                height: 20,
            };
            let under = Rect {
                x: 250,
                y: 66,
                width: 50,
                height: 2,
            };
            fill(&mut touching, caret, ink);
            fill(&mut touching, under, ink);
            let mark: Vec<usize> = [caret, under]
                .iter()
                .flat_map(|r| {
                    (r.y..r.y + r.height).flat_map(move |y| {
                        (r.x..r.x + r.width).map(move |x| usize::from(y) * 600 + usize::from(x))
                    })
                })
                .collect();
            let rest = lines_down(&touching, &before, &mark, 600).expect("a caret taken away");
            assert_eq!(rest.len(), 100, "{field}: the underline");
            assert_eq!(
                lines_down(&before, &touching, &mark, 600),
                None,
                "{field}: drawn"
            );
            assert!(of(&touching, &before).is_empty(), "{field}");
        }
        // A box drawn with something in it is no outline.
        let mut before = white(600, 200);
        write(&mut before, 46, 20, "Paste the code:");
        let mut after = before.clone();
        for r in [
            Rect {
                x: 40,
                y: 44,
                width: 200,
                height: 2,
            },
            Rect {
                x: 40,
                y: 70,
                width: 200,
                height: 2,
            },
            Rect {
                x: 40,
                y: 44,
                width: 2,
                height: 28,
            },
            Rect {
                x: 238,
                y: 44,
                width: 2,
                height: 28,
            },
        ] {
            fill(&mut after, r, 16);
        }
        assert!(of(&before, &after).is_empty(), "an outline alone");
        // A box filled holds none, though lines run along its every edge: they go on inward.
        let filled: Vec<usize> = (44..72)
            .flat_map(|y| (40..240).map(move |x| y * 600 + x))
            .collect();
        assert_eq!(outline(&filled, 600), None, "a box filled");
        write(&mut after, 46, 52, "boxed-41207");
        let inks = of(&before, &after);
        assert_eq!(inks.len(), 1, "{inks:?}");
    }

    /// The pixels on a picture 600 wide of a ring `thick` pixels thick along the edge of the box
    /// `l`, `t` to `r`, `b` (inclusive), its corners rounded by `radius`.
    fn ring((l, t, r, b): (usize, usize, usize, usize), radius: usize, thick: usize) -> Vec<usize> {
        let radius = radius as f64;
        (t..=b)
            .flat_map(|y| (l..=r).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
                let cx = px.clamp(l as f64 + radius, (r + 1) as f64 - radius);
                let cy = py.clamp(t as f64 + radius, (b + 1) as f64 - radius);
                let edge = (px - cx).hypot(py - cy);
                // How far in from the edge: along the sides, from the nearest side.
                let depth = if edge > 0.0 {
                    radius - edge
                } else {
                    (px - l as f64)
                        .min((r + 1) as f64 - px)
                        .min(py - t as f64)
                        .min((b + 1) as f64 - py)
                };
                (0.0..thick as f64).contains(&depth)
            })
            .map(|(x, y)| y * 600 + x)
            .collect()
    }

    /// A focus ring is told by its shape, whatever its corners' radius (a square field's, 16 px
    /// as Tailwind's `rounded-2xl`, a pill's): what it holds, a caret touching it, is the rest.
    /// A word of round glyphs, text between two lines across, a thick frame are none.
    #[test]
    fn an_outline_is_a_rings_whatever_its_corners() {
        let caret: Vec<usize> = (42..=75).map(|y| y * 600 + 120).collect();
        for radius in [0, 2, 6, 8, 16, 19] {
            let mut mark = ring((40, 40, 359, 77), radius, 2);
            mark.extend(&caret);
            let rest = outline(&mark, 600).unwrap_or_else(|| panic!("radius {radius}"));
            assert!(
                rest.iter().all(|p| caret.contains(p)) && rest.len() + 8 >= caret.len(),
                "radius {radius}: {} of the caret's {}",
                rest.len(),
                caret.len()
            );
        }
        // A word of `O`s, 2 pixels apart.
        let word: Vec<usize> = (0..5)
            .flat_map(|n| ring((40 + n * 14, 40, 51 + n * 14, 55), 6, 2))
            .collect();
        assert_eq!(outline(&word, 600), None, "a word");
        // Strokes between two lines across, near them, the ends open.
        let mut between: Vec<usize> = (40..300)
            .flat_map(|x| [40 * 600 + x, 62 * 600 + x])
            .collect();
        for x in (44..296).step_by(5) {
            between.extend((43..=59).map(|y| y * 600 + x));
        }
        assert_eq!(outline(&between, 600), None, "text between lines");
        assert_eq!(
            outline(&ring((40, 40, 359, 77), 6, 8), 600),
            None,
            "a thick frame"
        );
    }

    /// A PNG of `testdata/ink` as a picture.
    fn picture(png: &[u8]) -> Surface {
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .unwrap();
        let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut rgb).unwrap();
        assert_eq!(info.color_type, png::ColorType::Rgb);
        Surface {
            id: 0,
            width: info.width as u16,
            height: info.height as u16,
            pixels: rgb[..info.buffer_size()]
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|&[r, g, b]| [r, g, b, 255])
                .collect(),
        }
    }

    /// A form of `testdata/ink`: its name, and its PNGs before and after.
    macro_rules! chromium_form {
        ($name:literal) => {
            (
                $name,
                include_bytes!(concat!("../testdata/ink/", $name, "-before.png")).as_slice(),
                include_bytes!(concat!("../testdata/ink/", $name, "-after.png")).as_slice(),
            )
        };
    }

    /// Chromium's sign-in forms on an X display (`testdata/ink`, 360 × 220 of `desk chromium`'s
    /// screen, Chromium 156): before, the user name typed into its field (after `somebody` into
    /// another), which has the focus, its caret showing; after, the password field clicked and
    /// `Zq9-ring-41207` typed into it. Each form, the top of its user name's field, password's
    /// and other's, and their left, right and height, their rings' too, and their corners' radius. The user name is
    /// `alice-agent`, the spelling check's wavy underline under `alice`; or, in a form named
    /// `…w`, `frobnitzer`, the underline under all of it, touching the caret.
    #[allow(clippy::type_complexity)]
    const CHROMIUM_FORMS: [((&str, &[u8], &[u8]), [u32; 3], (u32, u32, u32, u32)); 10] = [
        // Chromium's default input: its ring, its caret a row from it.
        (chromium_form!("default"), [35, 81, 127], (20, 225, 24, 0)),
        (chromium_form!("defaultw"), [35, 81, 127], (20, 225, 24, 0)),
        // `font-size: 16px`.
        (chromium_form!("px16"), [35, 95, 155], (20, 327, 28, 0)),
        (chromium_form!("px16w"), [35, 95, 155], (20, 327, 28, 0)),
        // A dark page's: `border-radius: 6px`, `outline: 2px solid #8cf` around it, no
        // spelling check.
        (chromium_form!("dark"), [33, 99, 165], (18, 281, 34, 6)),
        // A light page's: `border-radius: 8px`, Chromium's own ring, `font-size: 15px`, whose
        // underline's pixels changed by [`NEW_LIGHTNESS`] are 3 apart.
        (chromium_form!("light"), [35, 103, 171], (20, 291, 32, 8)),
        (chromium_form!("lightw"), [35, 103, 171], (20, 291, 32, 8)),
        // Pill-shaped fields: `border-radius: 999px`, Chromium's own ring.
        (chromium_form!("pill"), [35, 103, 171], (20, 329, 34, 17)),
        // `border-radius: 16px` (Tailwind's `rounded-2xl`), Chromium's own ring.
        (chromium_form!("r16"), [35, 106, 177], (20, 317, 37, 16)),
        // Material's: no ring, a grey line under the field that the focus makes 2 px of blue.
        (chromium_form!("mat"), [35, 104, 173], (18, 301, 35, 0)),
    ];

    /// A secret typed into the field after another's, on what Chromium draws
    /// ([`CHROMIUM_FORMS`]): square and rounded rings (6, 8 and 16 px, and a pill's), light and
    /// dark, and Material's line under the field. The click
    /// takes away the user name's ring, caret and underline: every pixel of the user name's
    /// field and the other's shows as it is, and every pixel the password's typing changed
    /// inside its field is blanked.
    #[test]
    fn chromiums_forms_show_all_but_the_password() {
        use crate::observe::BLANK_RGB;
        for ((form, before, after), [user, password, other], (left, right, height, radius)) in
            CHROMIUM_FORMS
        {
            let (before, after) = (picture(before), picture(after));
            let inks = of(&before, &after);
            assert!(!inks.is_empty(), "{form}");
            let px = observed(&after, inks.clone());
            let at = |x: u32, y: u32| (y * u32::from(after.width) + x) as usize * 4;
            for top in [user, other] {
                for y in top..top + height {
                    for x in left..=right {
                        assert_eq!(
                            px(x, y),
                            after.pixels[at(x, y)..at(x, y) + 3],
                            "{form}: {x}, {y}: {inks:?}"
                        );
                    }
                }
            }
            // What the typing drew, inside the password's field and its ring: 5 pixels in from
            // the field's edges, its rounded corners too.
            let inside = |x: u32, y: u32| {
                let dx = (left + radius)
                    .saturating_sub(x)
                    .max(x.saturating_sub(right - radius));
                let (top, bottom) = (password, password + height - 1);
                let dy = (top + radius)
                    .saturating_sub(y)
                    .max(y.saturating_sub(bottom - radius));
                (left + 5..=right - 5).contains(&x)
                    && (top + 5..=bottom - 5).contains(&y)
                    && (dx * dx + dy * dy) as f64 <= f64::from(radius.saturating_sub(5)).powi(2)
            };
            let mut drawn = 0;
            for y in password..password + height {
                for x in left..=right {
                    if inside(x, y)
                        && (lightness(&before.pixels, at(x, y))
                            - lightness(&after.pixels, at(x, y)))
                        .abs()
                            >= NEW_LIGHTNESS
                    {
                        assert_eq!(px(x, y), BLANK_RGB, "{form}: the password at {x}, {y}");
                        drawn += 1;
                    }
                }
            }
            assert!(drawn > 50, "{form}: {drawn}");
        }
    }

    /// A secret's ink and another page's fields, on what Chromium draws
    /// (`testdata/ink/page-*`, as [`CHROMIUM_FORMS`]): a password typed into a light page's form
    /// (`border-radius: 8px`), then the page selected (Ctrl+A: its text white on blue, with
    /// other anti-aliasing), and a new tab of another page whose fields are where the form's
    /// were (labels Email, Name and Code, `border-radius: 6px`), nothing typed on it. Selected,
    /// the dots are where what is around them was laid out, and are blanked; the other page's
    /// labels and fields aren't the form's, and every pixel of it shows.
    #[test]
    fn a_secrets_ink_isnt_painted_on_another_page_laid_out_alike() {
        use crate::observe::BLANK_RGB;
        let page = |png: &[u8]| picture(png);
        let before = page(include_bytes!("../testdata/ink/page-before.png"));
        let after = page(include_bytes!("../testdata/ink/page-after.png"));
        let selected = page(include_bytes!("../testdata/ink/page-selected.png"));
        let other = page(include_bytes!("../testdata/ink/page-other.png"));
        let inks = of(&before, &after);
        // The password's field: its top and height.
        let (password, height) = (101, 32);
        let dots = inks
            .iter()
            .find(|i| u32::from(i.at.y) + 5 >= password && i.at.bottom() <= password + height + 5)
            .unwrap_or_else(|| panic!("the password's dots: {inks:?}"));
        let around = dots.around.as_deref().expect("what is around the dots");
        assert!(laid_in_place(&selected, around), "the page selected");
        assert!(!laid_in_place(&other, around), "another page");
        let px = observed(&other, inks.clone());
        let at = |x: u32, y: u32| (y * u32::from(other.width) + x) as usize * 4;
        for y in 0..u32::from(other.height) {
            for x in 0..u32::from(other.width) {
                assert_eq!(px(x, y), other.pixels[at(x, y)..at(x, y) + 3], "{x}, {y}");
            }
        }
        let px = observed(&selected, inks.clone());
        let r = dots.at;
        for y in u32::from(r.y)..r.bottom() {
            for x in u32::from(r.x)..r.right() {
                assert_eq!(px(x, y), BLANK_RGB, "the selected dots at {x}, {y}");
            }
        }
    }

    #[test]
    fn a_moved_box_is_clipped_to_the_picture() {
        let at = Rect {
            x: 10,
            y: 10,
            width: 20,
            height: 5,
        };
        assert_eq!(
            moved(at, (0, -13), 100, 100),
            Some(Rect {
                x: 9,
                y: 0,
                width: 22,
                height: 3
            })
        );
        assert_eq!(moved(at, (0, -20), 100, 100), None);
        assert_eq!(
            moved(at, (75, 0), 100, 100),
            Some(Rect {
                x: 84,
                y: 9,
                width: 16,
                height: 7
            })
        );
    }
}
