//! What a picture's change looks like: text, moving
//! pictures, or neither. The native rung paces only text nobody is typing at
//! ([`crate::stream::OUTPUT_PACE`]): a video or an animation keeps every picture the desktop
//! draws.
//!
//! It is told from the brightness steps between neighbouring pixels, along sampled rows of the
//! damaged rects. Text is edges, close together: from a row's first big step to its last, a pair
//! in four or so is one (a glyph's strokes), and the small steps (anti-aliasing, a lossy codec's
//! ringing) are fewer, or about as many. A video's frame, a photograph or a gradient
//! is small steps nearly everywhere, with a big one here and there. A flat shape that moves (a
//! window dragged, a chart, a pointer) has few steps of either kind, far apart: it is neither,
//! and isn't paced.
//!
//! Measured on `just dev-ssh`'s desktops and the Guacamole pair's stand-in, per picture (the
//! median), as edges / span, edges / all steps and small steps / pairs:
//!
//! | What changes | edges / span | edges / steps | small / pairs |
//! |---|---|---|---|
//! | an xterm's scrolling text, VNC (the damage is the glyphs that changed) | 0.57 | 1.00 | 0 |
//! | the same on RDP (whole lines) | 0.27 | 1.00 | 0 |
//! | the same through RDP's lossy Progressive codec | 0.38 | 0.46 | 0.28 |
//! | xfce4-terminal's, anti-aliased, VNC | 0.64 | 0.67 | 0.15 |
//! | ffplay's testsrc2, VNC | 0.06 | 0.05 | 0.37 |
//! | the same on RDP | 0.014 | 0.09 | 0.10 |
//! | a film, VNC and RDP | few edges | 0.001 | 0.58 |
//! | a flat box that moves | no steps | | |

use salsa_ipc::picture::Rect;

use crate::picture::Memfd;

/// About how many rows are sampled of one picture's damage, evenly spaced down its rects (and
/// at least one of each rect): a 4K screen that changes whole costs the look 0.4 M pixels.
pub const ROWS: u32 = 96;
/// A step between neighbours of at least this much is an edge: a quarter of the range, in
/// R + 2G + B (0 to 1020).
pub const EDGE: u32 = 256;
/// Text has at least this many edges in what was sampled: fewer say nothing (a cursor, a clock's
/// digit).
pub const TEXT_EDGES: u32 = 64;
/// Moving pictures have at least this many small steps in what was sampled.
pub const PICTURE_STEPS: u32 = 256;

/// What a picture's change looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// Text, and nothing that looks like moving pictures.
    Text,
    /// A video's frame, a photograph, a gradient: in one of its rects, or in all together.
    Pictures,
    /// Too little to tell, or a flat shape.
    Neither,
}

/// The steps along sampled rows.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Steps {
    /// Neighbouring pairs looked at.
    pub pairs: u32,
    /// Those that differ, by less than [`EDGE`].
    pub soft: u32,
    /// Those that differ by at least [`EDGE`].
    pub edges: u32,
    /// The pairs from each row's first edge to its last: where its ink is.
    pub span: u32,
}

impl Steps {
    /// Text: at least [`TEXT_EDGES`] edges, an eighth of the pairs or more where the rows' ink
    /// is, and at least a third as many as the small steps.
    pub fn text(&self) -> bool {
        self.edges >= TEXT_EDGES && self.edges * 8 >= self.span && self.edges * 3 >= self.soft
    }

    /// Moving pictures: at least [`PICTURE_STEPS`] small steps, on at least a quarter of the
    /// pairs, and at least four to each edge.
    pub fn pictures(&self) -> bool {
        self.soft >= PICTURE_STEPS && self.soft * 4 >= self.pairs && self.soft >= self.edges * 4
    }

    fn add(&mut self, other: Self) {
        self.pairs += other.pairs;
        self.soft += other.soft;
        self.edges += other.edges;
        self.span += other.span;
    }

    /// Counts one row's steps: `rgba` is its pixels, four bytes each.
    pub fn row(&mut self, rgba: &[u8]) {
        let mut last = None;
        let mut ink = None;
        for (i, px) in rgba.as_chunks::<4>().0.iter().enumerate() {
            let v = u32::from(px[0]) + 2 * u32::from(px[1]) + u32::from(px[2]);
            if let Some(last) = last {
                let step = v.abs_diff(last);
                self.pairs += 1;
                if step >= EDGE {
                    self.edges += 1;
                    ink = Some((ink.map_or(i, |(first, _)| first), i));
                } else if step > 0 {
                    self.soft += 1;
                }
            }
            last = Some(v);
        }
        if let Some((first, last)) = ink {
            self.span += (last - first + 1) as u32;
        }
    }
}

/// The steps of `rect` (within the memfd's picture), along one of `every` of its rows.
pub fn steps(memfd: &Memfd, rect: Rect, every: u32, row: &mut Vec<u8>) -> std::io::Result<Steps> {
    let mut steps = Steps::default();
    let height = u32::from(rect.height);
    let mut y = (every / 2).min(height.saturating_sub(1));
    while y < height {
        memfd.read_row(u32::from(rect.y) + y, u32::from(rect.x), rect.right(), row)?;
        steps.row(row);
        y += every;
    }
    Ok(steps)
}

/// What the picture's `damage` (rects within the memfd's picture) looks like: moving pictures
/// when one rect does, or all of them together (a video beside text that scrolls is a video);
/// else text when all of them together do.
pub fn look(memfd: &Memfd, damage: &[Rect], row: &mut Vec<u8>) -> std::io::Result<Look> {
    let rows: u32 = damage.iter().map(|r| u32::from(r.height)).sum();
    let every = rows.div_ceil(ROWS).max(1);
    let mut all = Steps::default();
    let mut pictures = false;
    for rect in damage.iter().filter(|r| r.height > 0) {
        let steps = steps(memfd, *rect, every, row)?;
        pictures |= steps.pictures();
        all.add(steps);
    }
    Ok(if pictures || all.pictures() {
        Look::Pictures
    } else if all.text() {
        Look::Text
    } else {
        Look::Neither
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row of `n` pixels, each grey `f(i)`.
    fn row(n: usize, f: impl Fn(usize) -> u8) -> Vec<u8> {
        (0..n).flat_map(|i| [f(i), f(i), f(i), 255]).collect()
    }

    fn steps_of(rows: &[Vec<u8>]) -> Steps {
        let mut s = Steps::default();
        for r in rows {
            s.row(r);
        }
        s
    }

    #[test]
    fn text_is_edges_close_together() {
        // A bitmap font's strokes: two pixels of ink in every six, on white.
        let bitmap = steps_of(&vec![row(240, |i| if i % 6 < 2 { 0 } else { 255 }); 8]);
        assert_eq!(bitmap.soft, 0);
        assert!(bitmap.text() && !bitmap.pictures(), "{bitmap:?}");
        // Anti-aliased: each stroke has a grey pixel on one side, a small step and a big one.
        let smooth = steps_of(&vec![
            row(240, |i| match i % 6 {
                0 => 200,
                1 => 0,
                _ => 255,
            });
            8
        ]);
        assert!(
            smooth.soft > 0 && smooth.text() && !smooth.pictures(),
            "{smooth:?}"
        );
        // Light grey on dark grey, as a dim theme has it: 112 levels apart.
        let dim = steps_of(&vec![row(240, |i| if i % 6 < 2 { 160 } else { 48 }); 8]);
        assert!(dim.text(), "{dim:?}");
        // A short line in a wide window is as much text: the blank beyond it isn't counted.
        let short = steps_of(&vec![
            row(1920, |i| if i < 240 && i % 6 < 2 {
                0
            } else {
                255
            });
            8
        ]);
        assert!(short.edges * 8 < short.pairs && short.text(), "{short:?}");
    }

    #[test]
    fn moving_pictures_are_small_steps_nearly_everywhere() {
        // A gradient with noise, and an object's outline now and then.
        let frame = steps_of(
            &(0..16)
                .map(|y| {
                    row(320, |i| {
                        let noise = ((i * 7 + y * 13) % 5) as u8;
                        if i % 80 == 79 {
                            250
                        } else {
                            (i / 2) as u8 + noise
                        }
                    })
                })
                .collect::<Vec<_>>(),
        );
        assert!(
            frame.edges > 0 && frame.pictures() && !frame.text(),
            "{frame:?}"
        );
    }

    #[test]
    fn a_flat_shape_or_a_few_steps_are_neither() {
        // A dragged window's edge, a chart's bars: a big step every 60 pixels.
        let flat = steps_of(&vec![row(240, |i| if i % 120 < 60 { 30 } else { 220 }); 48]);
        assert!(flat.edges >= TEXT_EDGES, "{flat:?}");
        assert!(!flat.text() && !flat.pictures(), "{flat:?}");
        // A box's two sides in every row, 80 pixels apart.
        let boxed = steps_of(&vec![
            row(240, |i| if (80..160).contains(&i) {
                230
            } else {
                20
            });
            48
        ]);
        assert!(boxed.edges >= TEXT_EDGES && !boxed.text(), "{boxed:?}");
        // A cursor: text's steps, too few to say.
        let cursor = steps_of(&vec![row(12, |i| if i % 6 < 2 { 0 } else { 255 }); 4]);
        assert!(!cursor.text() && !cursor.pictures(), "{cursor:?}");
        // One colour: no steps.
        let blank = steps_of(&vec![row(240, |_| 255); 8]);
        assert_eq!((blank.soft, blank.edges), (0, 0));
        assert!(!blank.text() && !blank.pictures());
    }
}
