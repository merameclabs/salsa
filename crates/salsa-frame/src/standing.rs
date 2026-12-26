//! Whether an epoch's picture stands on one frame: a frame that redraws the whole output from its
//! own bytes, after which nothing sent before it is needed to draw what follows.
//!
//! xrdp draws its own blank screen while it logs an account on, then the desktop, each a whole
//! screen. A tls target's open is held meanwhile (the edge's `hub_signin`), and its opener then
//! got both, to decode one after the other: the blank screen was about a third of the bytes and
//! half of the wait. When the desktop's frame stands alone, the edge sends the opener the stream
//! from that frame on, with the epoch's structure before it.
//!
//! **What may be left out** is every drawing message before the frame, when all of this holds:
//!
//! - *The epoch has been plain up to the frame.* Nothing came but the epoch's structure
//!   (`Layout`, `CreateSurface`, `MapSurfaceToOutput`), frames' edges, `SolidFill`s, and `Codec`s
//!   of uncompressed, planar or Progressive. Those leave three things behind: pixels, each
//!   Progressive tile's coefficients, and each surface's Progressive band layout (its CONTEXT).
//!   Anything else leaves more, which a later message may read: a cache slot, a ClearCodec
//!   glyph, an H.264 or RemoteFX context, a surface removed. One such message, and nothing in the
//!   epoch stands alone again.
//! - *The frame draws on the one surface there is,* which is placed at the output's top left and
//!   is the output's size, and the epoch's structure doesn't change inside the frame.
//! - *The frame writes every pixel of that surface,* with draws that read nothing: a
//!   `SolidFill`, an uncompressed or planar `Codec`, a Progressive tile drawn whole. Each pixel
//!   is then what the frame's own messages made it, in their order.
//! - *None of its Progressive streams builds on a tile's earlier pass:* no upgrade pass and no
//!   first pass coded as a difference (`StreamReads::tiles`). Each tile it sends is then decoded
//!   from its own bytes, and replaces that tile's coefficients.
//! - *No tile's coefficients are left from before it:* either no Progressive stream came in the
//!   epoch before the frame, or the frame sends every tile of the surface and draws each whole.
//!
//! That leaves the band layout. A Progressive stream with no CONTEXT block of its own (xrdp sends
//! one once) decodes with the layout its surface was last given: the frame *needs* it, and the
//! model then gives it again in a `Codec` of a SYNC and a CONTEXT block alone
//! ([`context_stream`](ironrdp_graphics::progressive::context_stream)), which draws nothing.
//! With that message in the frame's place for it, a decoder that never saw the earlier frames
//! is in the state of one that did, for everything the frame and what follows it read.
//!
//! The pixels a frame wrote are counted on a bitmap of the surface, for the epoch's first
//! [`FRAMES`] frames only: a held open is released by one of its first pictures, and a session's
//! later frames aren't looked at.

use std::collections::BTreeSet;

use ironrdp_graphics::progressive::StreamReads;

/// How many of an epoch's frames are looked at.
pub(crate) const FRAMES: u32 = 32;

/// The pixels of a surface a frame wrote: a bit each, rows of whole words.
#[derive(Debug)]
struct Written {
    width: u16,
    height: u16,
    words: Vec<u64>,
    count: u64,
}

impl Written {
    fn new(width: u16, height: u16) -> Self {
        Self {
            width,
            height,
            words: vec![0; Self::row(width) * usize::from(height)],
            count: 0,
        }
    }

    fn row(width: u16) -> usize {
        usize::from(width).div_ceil(64)
    }

    /// Marks `[x, y, width, height]`, clipped to the surface.
    fn mark(&mut self, [x, y, w, h]: [u16; 4]) {
        let (x0, x1) = (x.min(self.width), x.saturating_add(w).min(self.width));
        let (y0, y1) = (y.min(self.height), y.saturating_add(h).min(self.height));
        if x0 >= x1 {
            return;
        }
        let row = Self::row(self.width);
        for line in usize::from(y0)..usize::from(y1) {
            let words = &mut self.words[line * row..(line + 1) * row];
            let (first, last) = (usize::from(x0) / 64, usize::from(x1 - 1) / 64);
            for (i, word) in words.iter_mut().enumerate().take(last + 1).skip(first) {
                let from = if i == first { u32::from(x0) % 64 } else { 0 };
                let to = if i == last {
                    u32::from(x1 - 1) % 64
                } else {
                    63
                };
                let mask = (u64::MAX >> (63 - to)) & (u64::MAX << from);
                self.count += u64::from((mask & !*word).count_ones());
                *word |= mask;
            }
        }
    }

    fn all(&self) -> bool {
        self.count == u64::from(self.width) * u64::from(self.height)
    }
}

/// The frame that is open, while it may yet stand alone.
#[derive(Debug)]
struct Open {
    /// The surface it draws on: one only.
    surface: u16,
    written: Written,
    /// The Progressive tiles it sent and drew whole.
    tiles: BTreeSet<(u16, u16)>,
    /// One of its Progressive streams had no CONTEXT block.
    needs_context: bool,
}

/// A frame that stands alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Alone {
    pub(crate) frame: u64,
    pub(crate) surface: u16,
    /// Its Progressive streams took the surface's band layout from an earlier one.
    pub(crate) needs_context: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Standing {
    /// The epoch is plain so far. False before the first `Epoch`.
    plain: bool,
    /// The epoch's frames begun.
    frames: u32,
    /// A Progressive stream came in a frame that has ended: some tile has coefficients.
    tiles_kept: bool,
    /// A frame is open, and may stand alone: `Some(None)` before its first draw.
    open: Option<Option<Open>>,
    /// The open frame decoded a Progressive stream.
    progressive: bool,
    alone: Option<Alone>,
    /// Why the newest frame didn't stand alone, for the log.
    why: Option<String>,
}

impl Standing {
    /// An `Epoch`: everything starts again.
    pub(crate) fn epoch(&mut self) {
        *self = Self {
            plain: true,
            ..Self::default()
        };
    }

    /// The epoch's structure changed (`Layout`, `CreateSurface`, `MapSurfaceToOutput`): the
    /// frame that stood stands no more, and a frame it came in isn't one that will.
    pub(crate) fn structure(&mut self, what: &str) {
        self.alone = None;
        self.not_this_frame(|| format!("its frame had a {what} in it"));
    }

    /// A message that leaves more behind than pixels and tiles: nothing in the epoch stands
    /// alone again. The frame that stood still does: what came after it is sent as it is.
    pub(crate) fn other(&mut self, what: &str) {
        if self.plain {
            self.why = Some(format!(
                "the epoch kept more than pixels and tiles: a {what}"
            ));
        }
        self.plain = false;
        self.open = None;
    }

    /// A `FrameBegin`.
    pub(crate) fn frame_begin(&mut self) {
        self.frames = self.frames.saturating_add(1);
        self.progressive = false;
        self.open = (self.plain && self.frames <= FRAMES).then_some(None);
    }

    /// The open frame's state for a draw on `surface` (`width` × `height`), if it may yet stand.
    fn drawing(&mut self, surface: u16, width: u16, height: u16) -> Option<&mut Open> {
        let other = matches!(&self.open, Some(Some(open)) if open.surface != surface);
        if other {
            self.not_this_frame(|| "its frame drew on two surfaces".into());
            return None;
        }
        let frame = self.open.as_mut()?;
        Some(frame.get_or_insert_with(|| Open {
            surface,
            written: Written::new(width, height),
            tiles: BTreeSet::new(),
            needs_context: false,
        }))
    }

    /// A draw that reads nothing (`SolidFill`, an uncompressed or planar `Codec`) wrote `rects`
    /// (x, y, width, height) of `surface`, which is `width` × `height`.
    pub(crate) fn draw(
        &mut self,
        surface: u16,
        (width, height): (u16, u16),
        rects: impl Iterator<Item = [u16; 4]>,
    ) {
        if let Some(open) = self.drawing(surface, width, height) {
            for rect in rects {
                open.written.mark(rect);
            }
        }
    }

    /// A Progressive stream was decoded for `surface` (`width` × `height`): what it read of
    /// earlier state, and the tiles it drew whole, each with its rect.
    pub(crate) fn progressive(
        &mut self,
        surface: u16,
        (width, height): (u16, u16),
        reads: StreamReads,
        whole_tiles: impl Iterator<Item = ((u16, u16), [u16; 4])>,
    ) {
        self.progressive = true;
        if reads.tiles {
            self.not_this_frame(|| "its frame built on a tile's earlier pass".into());
            return;
        }
        if let Some(open) = self.drawing(surface, width, height) {
            open.needs_context |= reads.context;
            for (tile, rect) in whole_tiles {
                open.tiles.insert(tile);
                open.written.mark(rect);
            }
        }
    }

    /// The open frame isn't one that stands alone.
    fn not_this_frame(&mut self, why: impl FnOnce() -> String) {
        if self.open.take().is_some() {
            self.why = Some(why());
        }
    }

    /// The `FrameEnd` of `frame`. `only`: the one surface there is, when it is placed at the
    /// output's top left and is the output's size, and how many tiles it has.
    pub(crate) fn frame_end(&mut self, frame: u64, only: Option<(u16, usize)>) {
        let tiles_kept = self.tiles_kept;
        self.tiles_kept |= self.progressive;
        let Some(open) = self.open.take() else {
            return;
        };
        let why = match (open, only) {
            (None, _) => "its frame drew nothing".into(),
            (Some(_), None) => "no one surface is the whole output".into(),
            (Some(open), Some((only, _))) if open.surface != only => {
                "its frame drew on a surface that isn't the whole output".into()
            }
            (Some(open), Some(_)) if !open.written.all() => format!(
                "its frame wrote {} of the surface's {} pixels",
                open.written.count,
                u64::from(open.written.width) * u64::from(open.written.height)
            ),
            (Some(open), Some((_, tiles))) if tiles_kept && open.tiles.len() != tiles => format!(
                "its frame sent {} of the surface's {tiles} tiles, and earlier ones are kept",
                open.tiles.len()
            ),
            (Some(open), Some(_)) => {
                self.alone = Some(Alone {
                    frame,
                    surface: open.surface,
                    needs_context: open.needs_context,
                });
                self.why = None;
                return;
            }
        };
        self.why = Some(why);
    }

    /// The newest frame that stands alone, if the epoch has one.
    pub(crate) fn alone(&self) -> Option<Alone> {
        self.alone
    }

    /// Why the newest frame didn't stand alone, when it didn't.
    pub(crate) fn why_not(&self) -> Option<&str> {
        self.why.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: StreamReads = StreamReads {
        context: false,
        tiles: false,
    };
    const NO_CONTEXT: StreamReads = StreamReads {
        context: true,
        tiles: false,
    };
    const BUILDS: StreamReads = StreamReads {
        context: true,
        tiles: true,
    };
    /// The surface: 3 × 2 tiles, the last column and row cut.
    const SIZE: (u16, u16) = (160, 100);
    const WHOLE: [u16; 4] = [0, 0, 160, 100];

    fn grid() -> impl Iterator<Item = ((u16, u16), [u16; 4])> {
        (0..2u16).flat_map(|y| {
            (0..3u16).map(move |x| {
                let (left, top) = (x * 64, y * 64);
                let rect = [left, top, 64.min(SIZE.0 - left), 64.min(SIZE.1 - top)];
                ((x, y), rect)
            })
        })
    }

    /// A started epoch with its one surface.
    fn started() -> Standing {
        let mut s = Standing::default();
        s.epoch();
        s.structure("Layout");
        s
    }

    fn tiles_frame(s: &mut Standing, frame: u64, reads: StreamReads) {
        s.frame_begin();
        s.progressive(1, SIZE, reads, grid());
        s.frame_end(frame, Some((1, 6)));
    }

    fn rects_frame(s: &mut Standing, frame: u64, rects: &[[u16; 4]]) {
        s.frame_begin();
        s.draw(1, SIZE, rects.iter().copied());
        s.frame_end(frame, Some((1, 6)));
    }

    #[test]
    fn the_pixels_a_frame_wrote_are_counted_once_each() {
        let mut w = Written::new(130, 3);
        assert!(!w.all());
        w.mark([0, 0, 130, 1]);
        assert_eq!(w.count, 130);
        // Over a word's edge, over what is written already, and past the surface's edges.
        w.mark([60, 1, 10, 1]);
        w.mark([62, 0, 70, 2]);
        assert_eq!(w.count, 130 + 70);
        w.mark([0, 1, 62, 5]);
        w.mark([132, 1, 5, 1]);
        w.mark([128, 1, 500, 500]);
        // The first two rows whole, and 64 of the third.
        assert_eq!(w.count, 130 + 130 + 62 + 2, "{w:?}");
        w.mark([0, 0, u16::MAX, u16::MAX]);
        assert!(w.all());
        assert_eq!(w.count, 390);
        // A width of whole words.
        let mut w = Written::new(128, 1);
        w.mark([0, 0, 64, 1]);
        w.mark([64, 0, 64, 1]);
        assert!(w.all());
    }

    #[test]
    fn a_frame_that_writes_every_pixel_from_its_own_bytes_stands_alone() {
        let mut s = started();
        assert_eq!(s.alone(), None);
        // xrdp's own screen, then the desktop: each a whole screen of rects that read nothing.
        rects_frame(&mut s, 1, &[WHOLE]);
        assert_eq!(
            s.alone(),
            Some(Alone {
                frame: 1,
                surface: 1,
                needs_context: false
            })
        );
        rects_frame(
            &mut s,
            2,
            &[[0, 0, 160, 40], [0, 40, 100, 60], [100, 40, 60, 60]],
        );
        assert_eq!(s.alone().map(|a| a.frame), Some(2));
        // A whole screen of Progressive tiles, with the CONTEXT and without; in several streams;
        // with rects that read nothing before the tiles and over them.
        tiles_frame(&mut s, 3, OWN);
        assert_eq!(
            s.alone().map(|a| (a.frame, a.needs_context)),
            Some((3, false))
        );
        tiles_frame(&mut s, 4, NO_CONTEXT);
        assert_eq!(
            s.alone().map(|a| (a.frame, a.needs_context)),
            Some((4, true))
        );
        s.frame_begin();
        s.draw(1, SIZE, [[0, 0, 10, 10]].into_iter());
        s.progressive(1, SIZE, NO_CONTEXT, grid().take(3));
        s.progressive(1, SIZE, OWN, grid().skip(3));
        s.draw(1, SIZE, [[5, 5, 10, 10]].into_iter());
        s.frame_end(5, Some((1, 6)));
        assert_eq!(
            s.alone().map(|a| (a.frame, a.needs_context)),
            Some((5, true))
        );
    }

    #[test]
    fn a_frame_that_builds_on_what_came_or_leaves_some_of_it_does_not() {
        let mut s = started();
        rects_frame(&mut s, 1, &[WHOLE]);
        // Part of the screen.
        rects_frame(&mut s, 2, &[[0, 0, 160, 99]]);
        assert_eq!(
            s.why_not(),
            Some("its frame wrote 15840 of the surface's 16000 pixels")
        );
        // An upgrade or a difference.
        tiles_frame(&mut s, 3, BUILDS);
        // Tiles are kept from frame 3: a whole screen of rects no longer does, nor five tiles of
        // six with the sixth's pixels from a rect; every tile does.
        rects_frame(&mut s, 4, &[WHOLE]);
        s.frame_begin();
        s.progressive(1, SIZE, OWN, grid().skip(1));
        s.draw(1, SIZE, [[0, 0, 64, 64]].into_iter());
        s.frame_end(5, Some((1, 6)));
        assert_eq!(s.alone().map(|a| a.frame), Some(1));
        assert_eq!(
            s.why_not(),
            Some("its frame sent 5 of the surface's 6 tiles, and earlier ones are kept")
        );
        tiles_frame(&mut s, 6, OWN);
        assert_eq!(s.alone().map(|a| a.frame), Some(6));
        // Two surfaces drawn on; a surface that isn't the whole output; none that is; nothing.
        s.frame_begin();
        s.progressive(1, SIZE, OWN, grid());
        s.draw(2, SIZE, [WHOLE].into_iter());
        s.frame_end(7, Some((1, 6)));
        s.frame_begin();
        s.draw(2, SIZE, [WHOLE].into_iter());
        s.frame_end(8, Some((1, 6)));
        s.frame_begin();
        s.progressive(1, SIZE, OWN, grid());
        s.frame_end(9, None);
        s.frame_begin();
        s.frame_end(10, Some((1, 6)));
        assert_eq!(s.alone().map(|a| a.frame), Some(6));
        // The structure changes: inside a frame, that frame doesn't stand, and the one that
        // stood stands no more. The next whole frame does.
        s.frame_begin();
        s.progressive(1, SIZE, OWN, grid());
        s.structure("MapSurfaceToOutput");
        s.frame_end(11, Some((1, 6)));
        assert_eq!(s.alone(), None);
        tiles_frame(&mut s, 12, NO_CONTEXT);
        assert_eq!(s.alone().map(|a| a.frame), Some(12));
    }

    #[test]
    fn nothing_stands_alone_once_the_epoch_kept_more_than_pixels_and_tiles() {
        let mut s = started();
        rects_frame(&mut s, 1, &[WHOLE]);
        // A cache slot, a ClearCodec glyph, an H.264 view: a later message may read it.
        s.other("SurfaceToCache");
        // The frame that stood still does: what came after it is sent as it is.
        assert_eq!(s.alone().map(|a| a.frame), Some(1));
        rects_frame(&mut s, 2, &[WHOLE]);
        assert_eq!(s.alone().map(|a| a.frame), Some(1));
        // The next epoch starts plain; before any epoch nothing does.
        s.epoch();
        assert_eq!(s.alone(), None);
        s.structure("Layout");
        rects_frame(&mut s, 3, &[WHOLE]);
        assert_eq!(s.alone().map(|a| a.frame), Some(3));
        let mut none = Standing::default();
        rects_frame(&mut none, 1, &[WHOLE]);
        assert_eq!(none.alone(), None);
    }

    #[test]
    fn only_an_epochs_first_frames_are_looked_at() {
        let mut s = started();
        for frame in 1..=u64::from(FRAMES) {
            rects_frame(&mut s, frame, &[WHOLE]);
        }
        assert_eq!(s.alone().map(|a| a.frame), Some(u64::from(FRAMES)));
        rects_frame(&mut s, u64::from(FRAMES) + 1, &[WHOLE]);
        assert_eq!(s.alone().map(|a| a.frame), Some(u64::from(FRAMES)));
    }
}
