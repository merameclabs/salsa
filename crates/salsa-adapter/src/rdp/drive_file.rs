//! What is held of a file the remote writes to the drive ([`super::drive`]): a window of its
//! bytes, from the last one the person took to at most [`WINDOW`] past it. Nothing of it is ever
//! on a disk.
//!
//! - Writes land anywhere in the window, in any order, over each other: programs set the length
//!   first, and their writes overtake each other. What was never written inside it is zeros, as
//!   on a disk.
//! - A file of up to [`WINDOW`] bytes is held whole, also once the person took it, so it can be
//!   written again in any order, renamed and read back; [`Held::shed`] lets go of what was taken.
//! - Of a longer one, what the person took is gone: it can't be written again or read back.

use std::collections::BTreeMap;

/// The most held of one file.
pub const WINDOW: u64 = 4 * 1024 * 1024;
/// The unit the window is held in.
const BLOCK: u64 = 16 * 1024;
/// The largest single write taken: with [`BLOCK`]'s rounding, one always fits an empty window.
pub const MAX_WRITE: usize = 2 * 1024 * 1024;
/// The most separate runs of written bytes: a program that leaves more gaps is refused.
const MAX_RUNS: usize = 256;

/// Whether a write can be taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    Now,
    /// Once the person has taken more, or the writes before it have come.
    Later,
    /// It rewrites what the person already took.
    Taken,
    /// It leaves too many gaps, or ends past any file.
    TooFar,
}

/// The held bytes of one file.
#[derive(Debug, Default, Clone)]
pub struct Held {
    /// By offset / [`BLOCK`], zeros where nothing was written.
    blocks: BTreeMap<u64, Box<[u8]>>,
    /// The written bytes, released ones included: sorted, none touching another.
    runs: Vec<(u64, u64)>,
    /// The file's length.
    len: u64,
    /// The person took the bytes below this.
    taken: u64,
    /// Nothing below this is held: a multiple of [`BLOCK`].
    floor: u64,
}

impl Held {
    /// The file's length.
    pub fn size(&self) -> u64 {
        self.len
    }

    /// The bytes the person took.
    pub fn taken(&self) -> u64 {
        self.taken
    }

    /// Every byte of it is still here.
    pub fn whole(&self) -> bool {
        self.floor == 0
    }

    /// The memory it takes.
    pub fn bytes(&self) -> u64 {
        self.blocks.len() as u64 * BLOCK
    }

    /// The end of the bytes written without a gap from the start.
    pub fn in_order(&self) -> u64 {
        match self.runs.first() {
            Some(&(0, end)) => end,
            _ => 0,
        }
    }

    /// The end of the last byte written.
    fn written(&self) -> u64 {
        self.runs.last().map_or(0, |&(_, end)| end)
    }

    /// Whether `len` bytes at `offset` can be written.
    pub fn fit(&self, offset: u64, len: usize) -> Fit {
        let Some(end) = offset.checked_add(len as u64) else {
            return Fit::TooFar;
        };
        if len == 0 {
            return Fit::Now;
        }
        if offset < self.taken {
            return Fit::Taken;
        }
        if end > block_start(self.taken) + WINDOW {
            return Fit::Later;
        }
        if self.runs.len() >= MAX_RUNS && !self.touches(offset, end) {
            return Fit::TooFar;
        }
        Fit::Now
    }

    fn touches(&self, start: u64, end: u64) -> bool {
        self.runs.iter().any(|&(s, e)| s <= end && start <= e)
    }

    /// Writes `data` at `offset`, where it must [`fit`](Self::fit) now.
    pub fn write(&mut self, offset: u64, data: &[u8]) {
        debug_assert_eq!(self.fit(offset, data.len()), Fit::Now);
        if data.is_empty() {
            return;
        }
        let end = offset + data.len() as u64;
        let (mut at, mut rest) = (offset, data);
        while !rest.is_empty() {
            let inside = (at % BLOCK) as usize;
            let n = rest.len().min(BLOCK as usize - inside);
            let block = self
                .blocks
                .entry(at / BLOCK)
                .or_insert_with(|| vec![0; BLOCK as usize].into_boxed_slice());
            block[inside..inside + n].copy_from_slice(&rest[..n]);
            at += n as u64;
            rest = &rest[n..];
        }
        self.run(offset, end);
        self.len = self.len.max(end);
        // Longer than is held whole: what was taken goes.
        if self.written() > WINDOW {
            self.shed();
        }
    }

    /// Adds a run, joined with those it touches.
    fn run(&mut self, mut start: u64, mut end: u64) {
        self.runs.retain(|&(s, e)| {
            let apart = e < start || end < s;
            if !apart {
                start = start.min(s);
                end = end.max(e);
            }
            apart
        });
        let at = self.runs.partition_point(|&(s, _)| s < start);
        self.runs.insert(at, (start, end));
    }

    /// Sets the file's length; false when it would cut off what the person already took.
    pub fn set_len(&mut self, len: u64) -> bool {
        if len < self.taken {
            return false;
        }
        if len < self.len {
            self.runs.retain_mut(|run| {
                run.1 = run.1.min(len);
                run.0 < run.1
            });
            self.blocks.retain(|&i, _| i * BLOCK < len);
            if let Some(block) = self.blocks.get_mut(&(len / BLOCK)) {
                block[(len % BLOCK) as usize..].fill(0);
            }
        }
        self.len = len;
        true
    }

    /// Nobody writes it any more: gaps between what was written are zeros. False when the end of
    /// it never came, as when a copy was broken off.
    pub fn finish(&mut self) -> bool {
        if self.written() < self.len {
            return false;
        }
        if self.len > 0 {
            self.runs = vec![(0, self.len)];
        }
        true
    }

    /// Up to `max` bytes at `offset` of what is written in order; `None` where nothing is held
    /// of them, empty at the end of what there is.
    pub fn read_in_order(&self, offset: u64, max: usize) -> Option<Vec<u8>> {
        self.read_to(offset, max, self.in_order())
    }

    /// Up to `max` bytes at `offset`, as the remote reads its own file back: zeros where nothing
    /// was written yet. `None` where they are gone, empty at the file's end.
    pub fn read_back(&self, offset: u64, max: usize) -> Option<Vec<u8>> {
        self.read_to(offset, max, self.len)
    }

    fn read_to(&self, offset: u64, max: usize, end: u64) -> Option<Vec<u8>> {
        if offset >= end {
            return Some(Vec::new());
        }
        if offset < self.floor {
            return None;
        }
        let n = max.min(usize::try_from(end - offset).unwrap_or(usize::MAX));
        let mut out = vec![0; n];
        let mut done = 0;
        while done < n {
            let at = offset + done as u64;
            let inside = (at % BLOCK) as usize;
            let part = (n - done).min(BLOCK as usize - inside);
            if let Some(block) = self.blocks.get(&(at / BLOCK)) {
                out[done..done + part].copy_from_slice(&block[inside..inside + part]);
            }
            done += part;
        }
        Some(out)
    }

    /// The person took the bytes below `to`.
    pub fn take(&mut self, to: u64) {
        debug_assert!(to <= self.in_order());
        self.taken = self.taken.max(to);
        if self.floor > 0 || self.written() > WINDOW {
            self.shed();
        }
    }

    /// Lets go of what the person took. The file isn't whole here any more.
    pub fn shed(&mut self) {
        let floor = block_start(self.taken);
        if floor > self.floor {
            self.floor = floor;
            self.blocks = self.blocks.split_off(&(floor / BLOCK));
        }
    }

    /// Lets go of all of it: the person took it to its end.
    pub fn clear(&mut self) {
        debug_assert_eq!(self.taken, self.len);
        self.floor = self.len.next_multiple_of(BLOCK);
        self.blocks.clear();
    }

    /// A new version of a file held whole, to be written over: nothing of it is taken.
    pub fn again(&self) -> Option<Self> {
        self.whole().then(|| Self {
            taken: 0,
            ..self.clone()
        })
    }
}

fn block_start(offset: u64) -> u64 {
    offset / BLOCK * BLOCK
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(offset: u64, len: usize) -> Vec<u8> {
        (offset..offset + len as u64)
            .map(|i| (i.wrapping_mul(31) >> 3) as u8)
            .collect()
    }

    #[test]
    fn writes_out_of_order_come_out_in_order() {
        let mut h = Held::default();
        assert!(h.set_len(300_000));
        for (at, n) in [
            (100_000, 100_000),
            (200_000, 100_000),
            (0, 65_537),
            (65_537, 34_463),
        ] {
            assert_eq!(h.fit(at, n), Fit::Now);
            h.write(at, &pattern(at, n));
        }
        assert_eq!(h.in_order(), 300_000);
        assert!(h.finish());
        assert_eq!(h.read_in_order(0, 1 << 20).unwrap(), pattern(0, 300_000));
    }

    #[test]
    fn a_long_file_goes_through_a_bounded_window() {
        let mut h = Held::default();
        let total = 5 * WINDOW + 12_345;
        let (mut wrote, mut took) = (0u64, 0u64);
        while took < total {
            loop {
                let n = (total - wrote).min(1 << 20) as usize;
                if n == 0 || h.fit(wrote, n) != Fit::Now {
                    break;
                }
                h.write(wrote, &pattern(wrote, n));
                wrote += n as u64;
            }
            let piece = h.read_in_order(took, 256 * 1024).unwrap();
            assert!(!piece.is_empty());
            assert_eq!(piece, pattern(took, piece.len()));
            took += piece.len() as u64;
            h.take(took);
            assert!(h.bytes() <= WINDOW + BLOCK, "{}", h.bytes());
        }
        assert!(h.finish());
        assert!(!h.whole());
        assert_eq!(h.read_back(0, 10), None);
        assert!(h.again().is_none());
    }

    #[test]
    fn what_cannot_be_held_is_told_apart() {
        let mut h = Held::default();
        assert_eq!(h.fit(WINDOW, 1), Fit::Later);
        assert_eq!(h.fit(WINDOW + 1, 1), Fit::Later);
        assert_eq!(h.fit(u64::MAX, 2), Fit::TooFar);
        h.write(0, &[1; 1000]);
        h.take(1000);
        assert_eq!(h.fit(999, 1), Fit::Taken);
        assert_eq!(h.fit(1000, MAX_WRITE), Fit::Now);
        assert!(!h.set_len(999));
        assert!(h.set_len(1000));
    }

    #[test]
    fn many_gaps_are_refused() {
        let mut h = Held::default();
        for i in 0..MAX_RUNS as u64 {
            assert_eq!(h.fit(i * 2, 1), Fit::Now);
            h.write(i * 2, &[1]);
        }
        assert_eq!(h.fit(4096, 1), Fit::TooFar);
        // One that closes a gap still goes.
        assert_eq!(h.fit(1, 1), Fit::Now);
    }

    #[test]
    fn a_cut_forgets_the_bytes_beyond_it() {
        let mut h = Held::default();
        h.write(0, &[7; 100_000]);
        assert!(h.set_len(10));
        assert!(h.set_len(20));
        h.write(15, &[9; 5]);
        assert!(h.finish());
        let mut want = vec![7; 10];
        want.extend([0; 5]);
        want.extend([9; 5]);
        assert_eq!(h.read_in_order(0, 100).unwrap(), want);
    }

    #[test]
    fn an_end_that_never_came_is_not_whole() {
        let mut h = Held::default();
        assert!(h.set_len(10));
        h.write(0, &[1; 9]);
        assert!(!h.finish());
        assert!(Held::default().finish());
    }

    #[test]
    fn a_small_file_can_be_written_again() {
        let mut h = Held::default();
        h.write(0, b"first");
        h.take(5);
        let mut again = h.again().unwrap();
        assert_eq!(again.fit(0, 1), Fit::Now);
        again.write(0, b"F");
        assert_eq!(again.read_back(0, 9).unwrap(), b"First");
        h.shed();
        assert!(h.whole(), "nothing under one block is let go");
    }
}
