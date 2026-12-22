//! Masking secrets in job output.
//!
//! - **What:** each byte of each occurrence of a secret's value in the output becomes `*`,
//!   overlapping occurrences included. Offsets don't change.
//! - **Across a window's edges:** a range `[from, to)` is masked from the bytes
//!   [`Masker::widen`] names, up to `len − 1` more on each side, so occurrences that start before
//!   it or end after it are found too ([`Masker::window`]).
//! - **Holding back:** while a job runs, a window that reaches the output's end stops before
//!   final bytes that are a proper prefix of a secret ([`Masker::hold_back`]); later output, or
//!   the job's end, shows whether they are one.

use memchr::memmem;
use salsa_ipc::Secret;

/// The secrets to mask: those bound to the session's target when it opened, and every sudo
/// secret a job of it was given since.
#[derive(Clone, Default)]
pub struct Masker {
    secrets: Vec<Secret>,
}

/// How many secrets, never their values.
impl std::fmt::Debug for Masker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Masker")
            .field("secrets", &self.secrets.len())
            .finish()
    }
}

impl Masker {
    /// Empty values are ignored: they can't occur.
    pub fn new(secrets: impl IntoIterator<Item = Secret>) -> Self {
        Self {
            secrets: secrets
                .into_iter()
                .filter(|s| !s.expose().is_empty())
                .collect(),
        }
    }

    /// Masks `secret` too, from now on: a sudo job's value, read when the job started.
    /// A value the masker has is kept once; an empty one is ignored.
    pub fn add(&mut self, secret: Secret) {
        if !secret.expose().is_empty() && !self.secrets.contains(&secret) {
            self.secrets.push(secret);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.secrets.is_empty()
    }

    /// How many bytes beyond a range can belong to an occurrence that overlaps it. This is also
    /// how many final bytes [`Masker::hold_back`] needs to see.
    pub fn reach(&self) -> u64 {
        self.secrets
            .iter()
            .map(|s| s.expose().len() as u64)
            .max()
            .unwrap_or(1)
            - 1
    }

    /// The bytes to read to mask `[from, to)` of an output of `size` bytes.
    pub fn widen(&self, (from, to): (u64, u64), size: u64) -> (u64, u64) {
        if to <= from {
            return (from, to);
        }
        let r = self.reach();
        (
            from.saturating_sub(r),
            to.saturating_add(r).min(size).max(to),
        )
    }

    /// The output bytes `[from, to)`, masked, from `wide`: the bytes of [`Masker::widen`]'s range,
    /// which starts at `wide_from`.
    pub fn window(&self, mut wide: Vec<u8>, wide_from: u64, (from, to): (u64, u64)) -> Vec<u8> {
        let start = (from - wide_from) as usize;
        let end = (start + (to - from) as usize).min(wide.len());
        self.mask(&mut wide);
        wide.truncate(end);
        wide.drain(..start);
        wide
    }

    /// Masks every occurrence in `buf`, overlapping ones included. Occurrences are found in the
    /// bytes as they were, before any `*` is written.
    pub fn mask(&self, buf: &mut [u8]) {
        let mut hits: Vec<(usize, usize)> = Vec::new();
        for secret in &self.secrets {
            let needle = secret.expose();
            let finder = memmem::Finder::new(needle);
            let mut at = 0;
            while let Some(i) = finder.find(&buf[at..]) {
                hits.push((at + i, at + i + needle.len()));
                at += i + 1;
            }
        }
        for (from, to) in hits {
            buf[from..to].fill(b'*');
        }
    }

    /// How many of the output's final bytes, `tail`, to hold back while the job runs: the longest
    /// that is a proper prefix of a secret. `tail` should be the last `len − 1` bytes or more.
    pub fn hold_back(&self, tail: &[u8]) -> usize {
        self.secrets
            .iter()
            .filter_map(|s| {
                let s = s.expose();
                (1..s.len())
                    .rev()
                    .find(|&k| k <= tail.len() && tail.ends_with(&s[..k]))
            })
            .max()
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use salsa_term::differential::Rng;

    use super::*;

    fn masker(secrets: &[&[u8]]) -> Masker {
        Masker::new(secrets.iter().map(|s| Secret::new(s.to_vec())))
    }

    /// Deterministic pseudo-random bytes from a small alphabet, so secrets' pieces recur.
    fn noise(len: usize, seed: u64) -> Vec<u8> {
        let mut rng = Rng::new(seed);
        (0..len).map(|_| *rng.pick(b"abcx*\n")).collect()
    }

    #[test]
    fn secret_mask_across_windows() {
        let one: &[u8] = b"abab";
        let two: &[u8] = b"cabx";
        let m = masker(&[one, two]);
        // Random output with both secrets inserted: overlapping each other (ababab, abab then
        // cabx sharing bytes), next to each other, and at the ends.
        let mut out = b"ababab".to_vec();
        out.extend(noise(40, 7));
        out.extend_from_slice(b"ccababx");
        out.extend(noise(30, 11));
        out.extend_from_slice(b"cabxabab");
        out.extend(noise(25, 13));
        out.extend_from_slice(b"abab");
        // The fully masked output, by brute force: every byte covered by any occurrence.
        let mut want = out.clone();
        for secret in [one, two] {
            for i in 0..=out.len() - secret.len() {
                if &out[i..i + secret.len()] == secret {
                    want[i..i + secret.len()].fill(b'*');
                }
            }
        }
        assert_eq!(&want[..6], b"******", "overlapping occurrences");
        let mut whole = out.clone();
        m.mask(&mut whole);
        assert_eq!(whole, want);
        // Each window, at every offset and length, equals the masked output's bytes.
        let size = out.len() as u64;
        for from in 0..=size {
            for to in from..=size {
                let (wf, wt) = m.widen((from, to), size);
                assert!(wf <= from && to <= wt && wt <= size);
                let got = m.window(out[wf as usize..wt as usize].to_vec(), wf, (from, to));
                assert_eq!(
                    got,
                    &want[from as usize..to as usize],
                    "window [{from}, {to})"
                );
            }
        }

        // A running job's window never ends in a secret's proper prefix that later output could
        // complete: no byte it shows starts one at the output's end. An ended job's window holds
        // nothing back.
        let mut held_some = false;
        for end in 0..=out.len() {
            let so_far = &out[..end];
            let tail_from = end.saturating_sub(m.reach() as usize);
            let k = m.hold_back(&so_far[tail_from..]);
            held_some |= k > 0;
            let pending = |i: usize| {
                [one, two]
                    .iter()
                    .any(|s| s.len() > end - i && s.starts_with(&so_far[i..]))
            };
            for i in 0..end - k {
                assert!(
                    !pending(i),
                    "at {end}: byte {i} is shown, and may start a secret"
                );
            }
            if k > 0 {
                assert!(
                    pending(end - k),
                    "at {end}: {k} bytes held back for nothing"
                );
            }
        }
        assert!(held_some, "the output exercises holding back");
        // The output ends in "abab": a whole secret, but also "ab", a proper prefix of it. A
        // running job holds back those 2 bytes; an ended job shows everything, masked.
        assert_eq!(m.hold_back(&out[out.len() - 3..]), 2);
        assert_eq!(&whole[whole.len() - 4..], b"****");
        // No secrets: nothing changes, nothing is held back, nothing is widened.
        let none = Masker::default();
        assert_eq!(none.widen((3, 5), 10), (3, 5));
        assert_eq!(none.window(b"abcde".to_vec(), 3, (3, 5)), b"ab");
        assert_eq!(none.hold_back(b"abab"), 0);
    }
}
