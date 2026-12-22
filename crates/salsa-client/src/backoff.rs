//! When the client dials its link again: portable, so the Windows client and
//! the tests on other platforms share it.
//!
//! - **A link that dropped** is dialed again after a wait that starts at [`FIRST`] and doubles up to
//!   [`MAX`], each wait a random time in its upper half: after a node's restart, the thousands of
//!   clients it held come back spread over the wait, not in the same instant. A link that opens
//!   sets the wait back to [`FIRST`].
//! - **A link the server asked to move** (it is stopping: close code 4003) is dialed again within
//!   [`MOVE_WITHIN`], spread the same way, and the wait isn't doubled: the next node answers.

use std::time::Duration;

/// The first wait after a link drops.
pub const FIRST: Duration = Duration::from_secs(1);
/// The longest wait between two tries of the link.
pub const MAX: Duration = Duration::from_secs(30);
/// How soon a link the server asked to move is dialed again, at most.
pub const MOVE_WITHIN: Duration = Duration::from_secs(1);

/// The waits between tries of the link.
#[derive(Debug, Clone)]
pub struct Backoff {
    /// The upper bound of the next wait.
    ceiling: Duration,
    /// Where the next random number comes from.
    random: Random,
}

impl Backoff {
    /// Waits drawn from `seed` (any value: [`Random::seed`] gives each process its own).
    pub fn new(seed: u64) -> Self {
        Self {
            ceiling: FIRST,
            random: Random(seed | 1),
        }
    }

    /// The link opened: the next drop waits [`FIRST`] again.
    pub fn reset(&mut self) {
        self.ceiling = FIRST;
    }

    /// The wait before the next try after a drop: between half the ceiling and the ceiling, which
    /// then doubles, up to [`MAX`].
    pub fn dropped(&mut self) -> Duration {
        let wait = spread(self.ceiling / 2, self.ceiling, self.random.next());
        self.ceiling = (self.ceiling * 2).min(MAX);
        wait
    }

    /// The wait before the next try after the server asked the link to move: under
    /// [`MOVE_WITHIN`], and the ceiling is left as it is.
    pub fn moved(&mut self) -> Duration {
        spread(Duration::ZERO, MOVE_WITHIN, self.random.next())
    }
}

/// A time from `low` to `high`, placed by `r`.
fn spread(low: Duration, high: Duration, r: u64) -> Duration {
    let span = high.saturating_sub(low).as_millis() as u64;
    low + Duration::from_millis(if span == 0 { 0 } else { r % (span + 1) })
}

/// A small generator (xorshift64*): the waits need spread, not secrecy.
#[derive(Debug, Clone)]
pub struct Random(u64);

impl Random {
    /// A seed of this process's own: std's per-process random hasher keys, and the time.
    pub fn seed() -> u64 {
        use std::hash::{BuildHasher, Hasher};
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        hasher.write_u128(now);
        hasher.write_u32(std::process::id());
        hasher.finish()
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each wait is in the upper half of a ceiling that doubles from 1 s to 30 s, and a link that
    /// opened starts again from 1 s.
    #[test]
    fn a_dropped_link_waits_in_the_upper_half_of_a_doubling_ceiling() {
        let mut backoff = Backoff::new(Random::seed());
        let ceilings = [1, 2, 4, 8, 16, 30, 30, 30];
        for ceiling in ceilings {
            let ceiling = Duration::from_secs(ceiling);
            let wait = backoff.dropped();
            assert!(
                wait >= ceiling / 2 && wait <= ceiling,
                "{wait:?} for {ceiling:?}"
            );
        }
        backoff.reset();
        assert!(backoff.dropped() <= FIRST);
    }

    /// A thousand clients that lost their node at once come back spread over the wait: no
    /// instant holds more than a few of them, and the waits fill the half they are drawn from.
    #[test]
    fn many_clients_dropped_at_once_come_back_spread() {
        let mut seeds = Random(0x5eed);
        let waits: Vec<u128> = (0..1000)
            .map(|_| Backoff::new(seeds.next()).dropped().as_millis())
            .collect();
        let (low, high) = (*waits.iter().min().unwrap(), *waits.iter().max().unwrap());
        assert!(low >= 500 && high <= 1000, "{low}..{high}");
        assert!(high - low > 400, "{low}..{high}: not spread");
        // In 50 ms slices, none holds more than a fifth of them (a tenth each, if even).
        let mut slices = [0usize; 11];
        for w in &waits {
            slices[((w - 500) / 50) as usize] += 1;
        }
        assert!(slices.iter().all(|&n| n < 200), "{slices:?}");
        // And two processes' seeds aren't one.
        assert_ne!(Random::seed(), Random::seed());
    }

    /// A link the server asked to move is dialed again within a second, spread too, and that
    /// doesn't lengthen the next drop's wait.
    #[test]
    fn a_moved_link_comes_back_within_a_second_without_doubling() {
        let mut backoff = Backoff::new(7);
        let moves: Vec<Duration> = (0..200).map(|_| backoff.moved()).collect();
        assert!(moves.iter().all(|m| *m <= MOVE_WITHIN), "{moves:?}");
        assert!(moves.iter().any(|m| *m < MOVE_WITHIN / 2));
        assert!(moves.iter().any(|m| *m > MOVE_WITHIN / 2));
        assert!(backoff.dropped() <= FIRST);
    }
}
