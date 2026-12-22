//! What `salsa frame` greys between the agent's screens:
//! the audit track's pictures and the display checkpoints are painted over where the agent's last
//! screen was, and the edge records where in the session's recording (`secret_blanks`,
//! `salsa_rec::blanks`), which the players and `salsa replay`'s video grey.
//!
//! - **What:** the last observation with an image's blanks (the fields a `type_secret` typed into,
//!   where the edge placed them) and the fields typed since (`Typing::Before`), and what the
//!   typings drew (its inks: a terminal's echo, a password's dots) wherever it is found.
//! - **Found again** as the picture changes: a terminal's echo that the next lines scroll is greyed
//!   at its new place, not only at the agent's next screen. The inks looked for are the last
//!   observation's and what a typing drew since (`Typing::Drew`). Finding them takes a pass over
//!   the picture (about 25 ms at 1920 × 1080), so a change is looked at once at most
//!   every [`FOLLOW_MS`], and those passes take at most a [`SHARE`]th of the time. Besides them, the
//!   picture is looked at before each of the audit track's pictures (2 a second) and each
//!   checkpoint tick (1 a second) when it changed, so that neither ever shows what moved.
//! - **The edge is told** each time the boxes found change (`FromFrame::Greyed`).

use std::time::{Duration, Instant};

use salsa_ipc::frame::{Ink, MAX_BLANKS};
use salsa_ipc::picture::Rect;

use crate::model::Surface;

/// The least time between two passes that look for the inks again.
pub const FOLLOW_MS: u64 = 100;
/// The passes take at most a `SHARE`th of the time: the next waits this many times the last's.
pub const SHARE: u32 = 5;

/// What is greyed now. See the module's docs.
#[derive(Default)]
pub struct Greying {
    /// The last observation's fields, then those typed since.
    fields: Vec<Rect>,
    /// What the typings drew, to look for.
    inks: Vec<Ink>,
    /// Where they were last found.
    found: Vec<Rect>,
    /// The picture changed since they were last looked for.
    stale: bool,
    /// The earliest the next pass may begin.
    next: Option<Instant>,
}

impl Greying {
    /// An observation with an image greyed `fields`, and the inks `inks` at `found`: from now,
    /// what is greyed. They were just looked for: the next pass waits [`FOLLOW_MS`].
    pub fn observed(&mut self, fields: &[Rect], inks: &[Ink], found: Vec<Rect>) {
        self.fields = fields[..fields.len().min(MAX_BLANKS)].to_vec();
        self.inks = inks[..inks.len().min(MAX_BLANKS)].to_vec();
        self.found = found;
        self.stale = false;
        self.passed(Instant::now(), Duration::ZERO);
    }

    /// A `type_secret` is about to type into `field`: greyed from before its first key, as the
    /// agent's screens have it, until an observation's blanks take the place of these.
    pub fn typing(&mut self, field: Rect) {
        if !self.fields.contains(&field) {
            self.fields.push(field);
        }
    }

    /// A typing drew `inks`, where they are now: looked for too, from now. Whether what is found
    /// changed (the edge is to be told).
    pub fn drew(&mut self, inks: &[Ink]) -> bool {
        let before = self.found.len();
        for ink in inks {
            if self.inks.contains(ink) {
                continue;
            }
            if self.inks.len() == MAX_BLANKS {
                break;
            }
            self.inks.push(ink.clone());
            if !self.found.contains(&ink.at) {
                self.found.push(ink.at);
            }
        }
        self.found.len() != before
    }

    /// The picture changed.
    pub fn changed(&mut self) {
        self.stale |= !self.inks.is_empty();
    }

    /// When the inks are next looked for: `None` while the picture is as they were found on.
    pub fn due(&self) -> Option<Instant> {
        self.stale.then(|| self.next.unwrap_or_else(Instant::now))
    }

    /// Looks for the inks again on `picture`, if it changed since they were last looked for:
    /// whether what is found changed.
    /// A picture half drawn is looked at once its frame ends (it changes then).
    pub fn follow(&mut self, picture: Option<&Surface>) -> bool {
        if !std::mem::take(&mut self.stale) {
            return false;
        }
        let Some(picture) = picture else {
            return false;
        };
        let begun = Instant::now();
        let found = crate::ink::boxes(picture, &self.inks);
        self.passed(begun, begun.elapsed());
        if found == self.found {
            return false;
        }
        self.found = found;
        true
    }

    fn passed(&mut self, begun: Instant, took: Duration) {
        let wait = (took * SHARE).max(Duration::from_millis(FOLLOW_MS));
        self.next = Some(begun + wait);
    }

    /// Where the inks were last found.
    pub fn found(&self) -> &[Rect] {
        &self.found
    }

    /// Everything greyed: the fields, then the inks' boxes.
    pub fn rects(&self) -> Vec<Rect> {
        self.fields.iter().chain(&self.found).copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(y: u16) -> Rect {
        Rect {
            x: 8,
            y,
            width: 40,
            height: 8,
        }
    }

    fn ink(y: u16) -> Ink {
        Ink {
            at: rect(y),
            block: (8, 4),
            blocks: Vec::new(),
            shapes: Vec::new(),
            around: None,
            laid: None,
        }
    }

    /// Nothing is looked for until there are inks and the picture changed; a pass waits at least
    /// FOLLOW_MS after the last; a half-drawn picture is looked at once its frame ends; what a
    /// typing drew is greyed where it is at once, each ink once.
    #[test]
    fn the_inks_are_looked_for_again_only_when_the_picture_changed() {
        let mut g = Greying::default();
        g.changed();
        assert_eq!(g.due(), None, "no inks");
        g.typing(rect(100));
        g.typing(rect(100));
        assert_eq!(g.rects(), [rect(100)]);
        assert!(g.drew(&[ink(20)]));
        assert!(!g.drew(&[ink(20)]));
        assert_eq!(g.rects(), [rect(100), rect(20)]);
        assert_eq!(g.due(), None, "the picture didn't change");
        let begun = Instant::now();
        g.observed(&[rect(50)], &[ink(20)], vec![rect(30)]);
        assert_eq!(g.rects(), [rect(50), rect(30)]);
        g.changed();
        let due = g.due().expect("changed");
        assert!(due >= begun + Duration::from_millis(FOLLOW_MS));
        // Half drawn: nothing found, and not looked for again until it changes.
        assert!(!g.follow(None));
        assert_eq!(g.due(), None);
        assert_eq!(g.found(), [rect(30)]);
    }
}
