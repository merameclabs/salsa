//! A job's output on its way into an agent session's recording, masked.
//!
//! A [`Tape`] takes a job's output bytes by offset, in any pieces, and gives back the bytes it
//! has settled: masked as a window over the whole output shows them, each exactly once, in offset
//! order. While the output may go on, its last `reach()` bytes are held back, since they could
//! begin a secret that later output completes; the job's end releases them.

use crate::mask::Masker;

pub(crate) struct Tape {
    /// The output bytes before this are settled.
    settled: u64,
    /// The raw bytes `[buf_start, fetched)`: the unsettled ones, and up to `reach()` bytes before
    /// them, where an occurrence that runs into them may start.
    buf: Vec<u8>,
    buf_start: u64,
}

impl Tape {
    /// A tape whose first byte is at offset `from`, where the job's stream started. It takes the
    /// `reach` bytes before it too, where an occurrence that runs into it may start.
    pub(crate) fn new(from: u64, reach: u64) -> Self {
        Self {
            settled: from,
            buf: Vec::new(),
            buf_start: from.saturating_sub(reach),
        }
    }

    /// The offset of the next byte it needs.
    pub(crate) fn fetched(&self) -> u64 {
        self.buf_start + self.buf.len() as u64
    }

    /// Takes the output bytes `data` at offset `from`, skipping those it already has: a piece that
    /// starts past [`Tape::fetched`] would leave a gap, so it is ignored. Returns the bytes this
    /// settles, masked, and their offset. With `ended`, the output ends with `data`, and nothing
    /// is held back.
    pub(crate) fn feed(
        &mut self,
        from: u64,
        data: &[u8],
        masker: &Masker,
        ended: bool,
    ) -> (u64, Vec<u8>) {
        let fetched = self.fetched();
        if from <= fetched && from + data.len() as u64 > fetched {
            self.buf
                .extend_from_slice(&data[(fetched - from) as usize..]);
        }
        let fetched = self.fetched();
        let hold = if ended { 0 } else { masker.reach() };
        let to = fetched.saturating_sub(hold).max(self.settled);
        let at = self.settled;
        let (from_i, to_i) = (
            (self.settled - self.buf_start) as usize,
            (to - self.buf_start) as usize,
        );
        let out = if from_i == to_i {
            Vec::new()
        } else if masker.is_empty() {
            self.buf[from_i..to_i].to_vec()
        } else {
            // Masked with every byte it has: occurrences across either edge are found too.
            masker.window(self.buf.clone(), self.buf_start, (at, to))
        };
        self.settled = to;
        // Keep `reach()` bytes before what is unsettled.
        let keep_from = to.saturating_sub(masker.reach()).max(self.buf_start);
        self.buf.drain(..(keep_from - self.buf_start) as usize);
        self.buf_start = keep_from;
        (at, out)
    }
}

#[cfg(test)]
mod tests {
    use salsa_ipc::Secret;
    use salsa_term::differential::Rng;

    use super::*;

    fn masker(secrets: &[&[u8]]) -> Masker {
        Masker::new(secrets.iter().map(|s| Secret::new(s.to_vec())))
    }

    #[test]
    fn job_output_is_recorded_masked() {
        let one: &[u8] = b"Swordfish-4711";
        let two: &[u8] = b"fishfin";
        let three: &[u8] = b"xx";
        let m = masker(&[one, two, three]);
        for seed in 1..200u64 {
            let mut rng = Rng::new(seed);
            // Output from a small alphabet, with the secrets inserted: overlapping ones
            // (`Swordfishfin`), next to each other, and at the end.
            let mut out = Vec::new();
            while out.len() < 2000 {
                match rng.range(0, 6) {
                    0 => out.extend_from_slice(one),
                    1 => out.extend_from_slice(two),
                    2 => out.extend_from_slice(b"Swordfishfin-4711"),
                    _ => out.extend((0..rng.range(0, 40)).map(|_| *rng.pick(b"Sfix\n-4"))),
                }
            }
            if seed % 3 == 0 {
                out.extend_from_slice(&one[..5]);
            } else if seed % 3 == 1 {
                out.extend_from_slice(one);
            }
            let mut want = out.clone();
            m.mask(&mut want);

            // A stream that starts at `start`, in random pieces, some sent again from below what
            // the tape has (a stream that starts below what is recorded).
            let start = if seed % 4 == 0 { 0 } else { rng.range(0, 300) };
            let first = start.saturating_sub(m.reach() as usize);
            let mut tape = Tape::new(start as u64, m.reach());
            let mut got: Vec<u8> = Vec::new();
            let mut next = start as u64;
            let take = |next: &mut u64, got: &mut Vec<u8>, (at, bytes): (u64, Vec<u8>)| {
                assert_eq!(at, *next, "seed {seed}: settled bytes in order, once");
                *next += bytes.len() as u64;
                got.extend(bytes);
            };
            let mut at = first;
            while at < out.len() {
                let n = (1 + rng.range(0, 90)).min(out.len() - at);
                let from = if rng.range(0, 4) == 0 {
                    at.saturating_sub(rng.range(0, 50)).max(first)
                } else {
                    at
                };
                take(
                    &mut next,
                    &mut got,
                    tape.feed(from as u64, &out[from..at + n], &m, false),
                );
                // A piece past what it has leaves a gap: ignored.
                if at + n + 5 < out.len() {
                    let (_, none) =
                        tape.feed((at + n + 3) as u64, &out[at + n + 3..at + n + 5], &m, false);
                    assert!(none.is_empty());
                }
                at += n;
                // While running, the last reach() bytes are held back.
                let held = tape.fetched().saturating_sub(next);
                assert!(held <= m.reach(), "seed {seed}: held back {held} bytes");
            }
            // The end releases them.
            take(
                &mut next,
                &mut got,
                tape.feed(out.len() as u64, &[], &m, true),
            );
            assert_eq!(next, out.len() as u64, "seed {seed}");
            assert_eq!(got, &want[start..], "seed {seed}");
            assert!(!got.windows(one.len()).any(|w| w == one), "seed {seed}");
        }

        // Without secrets nothing is held back; with an empty end nothing more comes.
        let none = Masker::default();
        let mut tape = Tape::new(10, none.reach());
        assert_eq!(tape.feed(10, b"abc", &none, false), (10, b"abc".to_vec()));
        assert_eq!(tape.feed(12, b"cde", &none, false), (13, b"de".to_vec()));
        assert_eq!(tape.feed(15, b"", &none, true), (15, Vec::new()));

        // A secret split across two pieces is masked, its first bytes held back meanwhile.
        let m = masker(&[b"Swordfish"]);
        let mut tape = Tape::new(0, m.reach());
        assert_eq!(tape.feed(0, b"pw: Sword", &m, false), (0, b"p".to_vec()));
        assert_eq!(tape.feed(9, b"fish!\n", &m, false), (1, b"w: ***".to_vec()));
        assert_eq!(tape.feed(15, b"", &m, true), (7, b"******!\n".to_vec()));
    }
}
