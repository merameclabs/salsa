//! A small change of a still screen, as it is (`docs/design/display-and-media.md` §7.2,
//! "Exact"): a key's glyph, a caret that moved, a tooltip. Left to the video, it was coded as an
//! access unit and then, once it had been left alone, sent again as an exact part: two
//! pictures of one change, the first of them soft. While the video's viewer takes exact parts
//! ([`salsa_ipc::frame::ToFrame::Direct`]), `salsa frame` sends such a change's own rects as
//! PNGs at the frame's end ([`salsa_ipc::frame::FromFrame::Direct`]), and tells `salsa encode`
//! that the stream needn't code them ([`salsa_ipc::picture::FrameToEncode::Quiet`]).
//!
//! - **Small:** at most [`MAX_RECTS`] rects of [`MAX_AREA`] pixels together, whose PNGs come to
//!   [`MAX_BYTES`] at most. More is the video's: it costs less there.
//! - **Of a still screen:** the last frame that went to the video ended [`QUIET_FOR`] ago or
//!   more, and no picture waits for `salsa encode`. A change among others is theirs.
//! - **Not a run of them:** [`MAX_FRAMES`] such frames within [`RUN`], or [`MAX_RATE`] bytes
//!   of them within a second, are something that plays (a spinner, a progress bar), and the
//!   video's. A caret's blink is neither: two small parts in 1.2 s, each less than the access
//!   unit it was (which the hub then had refined, and acknowledged by the page).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use salsa_ipc::picture::Rect;

use crate::model::Surface;

/// The most rects of a change sent as it is.
pub const MAX_RECTS: usize = 8;
/// The most pixels of them together: 128 × 128.
pub const MAX_AREA: u32 = 128 * 128;
/// The most bytes of their PNGs together.
pub const MAX_BYTES: usize = 4096;
/// The screen is still once the last frame that went to the video ended this long ago.
pub const QUIET_FOR: Duration = Duration::from_millis(150);
/// This many frames sent as they are within [`RUN`] are a run: the next is the video's.
pub const MAX_FRAMES: usize = 8;
pub const RUN: Duration = Duration::from_millis(500);
/// And so are this many bytes of them within a second.
pub const MAX_RATE: usize = 8192;

/// What decides whether a frame's change goes as it is.
#[derive(Debug, Default)]
pub struct Direct {
    on: bool,
    /// When a frame last went to the video.
    video: Option<Instant>,
    /// (when, bytes) of the frames sent as they are within the last second.
    recent: VecDeque<(Instant, usize)>,
    /// Frames sent as they are, and their bytes, for the stats.
    pub frames: u64,
    pub bytes: u64,
}

impl Direct {
    /// `Direct{on}`.
    pub fn set(&mut self, on: bool) {
        self.on = on;
    }

    /// A frame ended with `damage` on `picture`, at `now`; `idle` when no picture waits for
    /// `salsa encode` or is with it. The frame's parts, if it is a small change of a still
    /// screen and no run of them; else none, and the frame is the video's.
    pub fn parts(
        &mut self,
        picture: &Surface,
        damage: &[Rect],
        idle: bool,
        now: Instant,
    ) -> Option<Vec<(Rect, Vec<u8>)>> {
        let still = self.video.is_none_or(|t| now >= t + QUIET_FOR);
        let area: u32 = (damage.iter())
            .map(|r| u32::from(r.width) * u32::from(r.height))
            .sum();
        let within =
            |r: &Rect| r.within(picture.width, picture.height) && r.width > 0 && r.height > 0;
        let small = !damage.is_empty()
            && damage.len() <= MAX_RECTS
            && area <= MAX_AREA
            && damage.iter().all(within);
        if !self.on || !idle || !still || !small {
            self.video = Some(now);
            return None;
        }
        // A run of them is something that plays: the video's, from this one.
        while (self.recent.front()).is_some_and(|r| now >= r.0 + Duration::from_secs(1)) {
            self.recent.pop_front();
        }
        let run = self.recent.iter().filter(|r| now < r.0 + RUN).count() >= MAX_FRAMES;
        let rate: usize = self.recent.iter().map(|r| r.1).sum();
        if run || rate >= MAX_RATE {
            self.video = Some(now);
            return None;
        }
        let mut parts = Vec::with_capacity(damage.len());
        let mut bytes = 0;
        for r in damage {
            let png = crate::exact::png(picture, *r)?;
            bytes += png.len();
            parts.push((*r, png));
        }
        if bytes > MAX_BYTES {
            self.video = Some(now);
            return None;
        }
        self.recent.push_back((now, bytes));
        self.frames += 1;
        self.bytes += bytes as u64;
        Some(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(seed: u8) -> Surface {
        let (w, h) = (256u16, 128u16);
        let mut pixels = Vec::new();
        for i in 0..usize::from(w) * usize::from(h) {
            pixels.extend_from_slice(&[(i % 7) as u8 * 30, seed, (i % 3) as u8 * 80, 255]);
        }
        Surface {
            id: 1,
            width: w,
            height: h,
            pixels,
        }
    }

    fn rect(x: u16, y: u16, width: u16, height: u16) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    /// A small change of a still screen goes as it is, each rect a PNG; not before the viewer
    /// takes such parts, not while a picture waits for the encoder, not within 150 ms of a
    /// frame that went to the video, and not a large one.
    #[test]
    fn a_small_change_of_a_still_screen_goes_as_it_is() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        let key = [rect(16, 32, 10, 18), rect(26, 32, 2, 18)];
        let mut d = Direct::default();
        assert!(
            d.parts(&picture(1), &key, true, t).is_none(),
            "not asked for"
        );
        d.set(true);
        assert!(
            d.parts(&picture(2), &key, true, t + ms(10)).is_none(),
            "the video's, just now"
        );
        let parts = d
            .parts(&picture(3), &key, true, t + ms(200))
            .expect("still");
        assert_eq!(parts.iter().map(|p| p.0).collect::<Vec<_>>(), key);
        assert!(parts.iter().all(|p| p.1.starts_with(b"\x89PNG")));
        assert_eq!(
            (d.frames, d.bytes),
            (1, parts.iter().map(|p| p.1.len() as u64).sum())
        );
        // The next key, at once: the screen is still, however fast a person types.
        assert!(d.parts(&picture(4), &key, true, t + ms(260)).is_some());
        assert!(
            d.parts(&picture(5), &key, false, t + ms(500)).is_none(),
            "a picture waits"
        );
        assert!(
            d.parts(&picture(6), &key, true, t + ms(550)).is_none(),
            "and that was the video's"
        );
        // Large, or many, or off the picture: the video's.
        let t = t + ms(1000);
        assert!(
            d.parts(&picture(7), &[rect(0, 0, 200, 100)], true, t)
                .is_none()
        );
        let many: Vec<Rect> = (0..9).map(|i| rect(i * 8, 0, 4, 4)).collect();
        assert!(d.parts(&picture(8), &many, true, t + ms(300)).is_none());
        assert!(
            d.parts(&picture(9), &[rect(250, 0, 10, 4)], true, t + ms(600))
                .is_none()
        );
        assert!(d.parts(&picture(9), &[], true, t + ms(900)).is_none());
    }

    /// A caret's blink goes as it is, every time; a run of small changes (a spinner: eight
    /// frames within half a second) is the video's from the ninth, and a screen that plays is
    /// not still again until 150 ms after it stops.
    #[test]
    fn a_blink_goes_as_it_is_and_a_run_of_changes_is_the_video_s() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        let caret = [rect(40, 32, 2, 18)];
        let mut d = Direct::default();
        d.set(true);
        for i in 0..8u64 {
            let p = picture((i % 2) as u8);
            assert!(
                d.parts(&p, &caret, true, t + ms(600 * i)).is_some(),
                "blink {i}"
            );
        }
        // A spinner, 20 a second.
        let t = t + ms(10_000);
        let spinner = [rect(100, 40, 16, 16)];
        let sent: Vec<bool> = (0..20u64)
            .map(|i| {
                d.parts(&picture(i as u8), &spinner, true, t + ms(50 * i))
                    .is_some()
            })
            .collect();
        assert_eq!(sent.iter().filter(|s| **s).count(), 8, "{sent:?}");
        assert!(
            sent[..8].iter().all(|s| *s) && sent[8..].iter().all(|s| !*s),
            "{sent:?}"
        );
        // It stopped: a key 200 ms on goes as it is.
        assert!(
            d.parts(&picture(99), &caret, true, t + ms(50 * 19 + 200))
                .is_some()
        );
    }
}
