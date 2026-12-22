//! `salsa-dev tone`: a test sound for the patched shadow server's FIFO.
//! Signed 16-bit stereo PCM at 44,100 Hz, written in 20 ms pieces (882 frames), each when it is
//! due in real time, for `--ms`; then the file is closed, so a FIFO's reader sees its end. A sine
//! of `--hz` at `--amplitude` of full scale; with `--burst-ms` and `--every-ms`, exact zeros except
//! the tone for the first `--burst-ms` of each `--every-ms`, the first burst after one `--every-ms`
//! of silence.

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

/// The sample rate.
pub const RATE: u32 = 44_100;
/// Frames in one 20 ms piece.
pub const PIECE_FRAMES: u32 = 882;

/// What to play.
#[derive(Debug, Clone)]
pub struct Tone {
    pub out: PathBuf,
    pub hz: f64,
    pub ms: u64,
    pub amplitude: f64,
    /// `(burst_ms, every_ms)`.
    pub bursts: Option<(u64, u64)>,
}

impl Tone {
    /// Checks the options.
    pub fn check(&self) -> Result<()> {
        if !(self.hz > 0.0 && self.hz < f64::from(RATE) / 2.0) {
            bail!("--hz must be above 0 and below {}", RATE / 2);
        }
        if !(0.0..=1.0).contains(&self.amplitude) {
            bail!("--amplitude must be 0 to 1");
        }
        if let Some((burst, every)) = self.bursts
            && (burst == 0 || every == 0 || burst > every)
        {
            bail!("--burst-ms must be from 1 to --every-ms");
        }
        Ok(())
    }

    /// The frames to write in all.
    pub fn frames(&self) -> u64 {
        self.ms * u64::from(RATE) / 1000
    }

    /// Frame `n`'s sample, the same on both channels.
    pub fn sample(&self, n: u64) -> i16 {
        if let Some((burst, every)) = self.bursts {
            // In ms × the rate, to stay exact: frame n is at n / RATE s.
            let at = n * 1000;
            let every = every * u64::from(RATE);
            let (cycle, into) = (at / every, at % every);
            if cycle == 0 || into >= burst * u64::from(RATE) {
                return 0;
            }
        }
        let phase = std::f64::consts::TAU * self.hz * n as f64 / f64::from(RATE);
        (self.amplitude * 32767.0 * phase.sin()).round() as i16
    }

    /// Piece `k`'s bytes: up to [`PIECE_FRAMES`] frames, left then right, little-endian.
    pub fn piece(&self, k: u64) -> Vec<u8> {
        let first = k * u64::from(PIECE_FRAMES);
        let last = (first + u64::from(PIECE_FRAMES)).min(self.frames());
        let mut out = Vec::with_capacity(((last - first) * 4) as usize);
        for n in first..last {
            let s = self.sample(n).to_le_bytes();
            out.extend_from_slice(&s);
            out.extend_from_slice(&s);
        }
        out
    }

    /// Opens `out` (a FIFO waits for its reader), writes every piece when it is due, and closes
    /// it. Blocking: the caller runs it off any async runtime's threads.
    pub fn play(&self) -> Result<u64> {
        self.check()?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(&self.out)
            .with_context(|| format!("opening {}", self.out.display()))?;
        let pieces = self.frames().div_ceil(u64::from(PIECE_FRAMES));
        let start = Instant::now();
        for k in 0..pieces {
            let due = start + Duration::from_millis(20 * k);
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            file.write_all(&self.piece(k))
                .with_context(|| format!("writing {}", self.out.display()))?;
        }
        file.flush()?;
        Ok(pieces)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(bursts: Option<(u64, u64)>) -> Tone {
        Tone {
            out: PathBuf::new(),
            hz: 1000.0,
            ms: 3000,
            amplitude: 0.25,
            bursts,
        }
    }

    #[test]
    fn a_steady_tone_and_bursts() {
        let t = tone(None);
        assert_eq!(t.frames(), 132_300);
        // A quarter of full scale, crossing zero upward 1,000 times a second.
        let samples: Vec<i16> = (0..u64::from(RATE)).map(|n| t.sample(n)).collect();
        let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!((8180..=8192).contains(&peak), "{peak}");
        let ups = samples.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
        assert!((999..=1001).contains(&ups), "{ups}");
        // Pieces: 882 frames, both channels the same.
        let p = t.piece(1);
        assert_eq!(p.len(), 3528);
        assert_eq!(p[0..2], p[2..4]);
        assert_eq!(t.piece(149).len(), 3528);
        assert_eq!(t.piece(150).len(), 0);
        // Bursts: silence for the first `every`, then the tone for `burst` of each.
        let b = tone(Some((200, 1000)));
        assert!((0..44_100).all(|n| b.sample(n) == 0));
        let burst: Vec<i16> = (44_100..44_100 + 8820).map(|n| b.sample(n)).collect();
        assert!(burst.iter().any(|&s| s != 0));
        assert!((44_100 + 8820..88_200).all(|n| b.sample(n) == 0));
        assert!((88_200..88_200 + 8820).any(|n| b.sample(n) != 0));
        assert!(tone(Some((0, 10))).check().is_err());
        assert!(tone(Some((20, 10))).check().is_err());
    }
}
