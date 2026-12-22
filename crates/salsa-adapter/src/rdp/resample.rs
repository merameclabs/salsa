//! Band-limited resampling of the host's PCM to 48 kHz: a polyphase
//! windowed sinc, [`HALF`] taps a side, Kaiser-windowed, never linear interpolation. Each rate
//! the host may send (8,000–48,000 Hz) is an upsampling to 48 kHz by a ratio L/M in lowest terms,
//! so the filter keeps the input's band, 95% of its Nyquist, and its state carries across waves:
//! a block boundary makes no click.

/// Taps on each side of a phase's centre: 32 taps a phase.
pub const HALF: usize = 16;
/// The output rate.
pub const OUT_RATE: u32 = 48_000;
/// The pass band, a fraction of the input's Nyquist.
const CUTOFF: f64 = 0.95;
/// Kaiser's β: about 80 dB of stop band.
const BETA: f64 = 8.0;

/// A stereo resampler from one rate to [`OUT_RATE`].
#[derive(Debug, Clone)]
pub struct Resampler {
    rate: u32,
    /// Output samples per `m` input samples: `OUT_RATE / rate` in lowest terms is `l / m`.
    l: usize,
    m: usize,
    /// `l` phases of `2 × HALF` taps each, phase-major.
    table: Vec<f32>,
    /// Input frames not yet past every output that needs them, the oldest first.
    buf: Vec<[f32; 2]>,
    /// The input frame the next output is at, in `buf`, and how far past it, in `1/l` of a frame.
    at: usize,
    phase: usize,
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// The modified Bessel function of the first kind, order 0 (Kaiser's window).
fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > sum * 1e-12 {
        term *= (x / (2.0 * k)).powi(2);
        sum += term;
        k += 1.0;
    }
    sum
}

impl Resampler {
    /// A resampler from `rate` (1–48,000 Hz) to 48 kHz.
    pub fn new(rate: u32) -> Self {
        assert!(
            rate > 0 && rate <= OUT_RATE,
            "{rate} Hz isn't an input rate"
        );
        let g = gcd(u64::from(OUT_RATE), u64::from(rate));
        let (l, m) = (
            (u64::from(OUT_RATE) / g) as usize,
            (u64::from(rate) / g) as usize,
        );
        let taps = 2 * HALF;
        let mut table = vec![0f32; l * taps];
        let i0_beta = bessel_i0(BETA);
        for p in 0..l {
            let row = &mut table[p * taps..(p + 1) * taps];
            let mut sum = 0.0;
            for (j, tap) in row.iter_mut().enumerate() {
                // Tap j weighs input frame `at − HALF + 1 + j`, at this distance from the output.
                let d = (HALF as f64 - 1.0 - j as f64) + p as f64 / l as f64;
                let x = CUTOFF * d;
                let sinc = if x.abs() < 1e-12 {
                    1.0
                } else {
                    (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
                };
                let r = d / HALF as f64;
                let window = if r.abs() >= 1.0 {
                    0.0
                } else {
                    bessel_i0(BETA * (1.0 - r * r).sqrt()) / i0_beta
                };
                let h = CUTOFF * sinc * window;
                *tap = h as f32;
                sum += h;
            }
            // Each phase passes DC at unit gain.
            for tap in row.iter_mut() {
                *tap = (f64::from(*tap) / sum) as f32;
            }
        }
        Self {
            rate,
            l,
            m,
            table,
            // Silence before the first frame: the first output is at it.
            buf: vec![[0.0; 2]; HALF],
            at: HALF,
            phase: 0,
        }
    }

    /// The input rate.
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Adds input frames and appends the output they complete, interleaved left and right.
    pub fn process(&mut self, input: &[[f32; 2]], out: &mut Vec<f32>) {
        self.buf.extend_from_slice(input);
        let taps = 2 * HALF;
        while self.at + HALF < self.buf.len() {
            let row = &self.table[self.phase * taps..(self.phase + 1) * taps];
            let frames = &self.buf[self.at + 1 - HALF..=self.at + HALF];
            let (mut left, mut right) = (0f32, 0f32);
            for (h, [l, r]) in row.iter().zip(frames) {
                left += h * l;
                right += h * r;
            }
            out.push(left);
            out.push(right);
            self.phase += self.m;
            self.at += self.phase / self.l;
            self.phase %= self.l;
        }
        // Drop what no later output needs.
        let done = self.at + 1 - HALF;
        if done > 0 {
            self.buf.drain(..done);
            self.at -= done;
        }
    }

    /// What is still inside the filter: [`HALF`] frames of silence push it out.
    pub fn drain(&mut self, out: &mut Vec<f32>) {
        self.process(&[[0.0; 2]; HALF], out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sine at `hz`, `n` frames at `rate`, from frame `from`.
    fn sine(hz: f64, rate: u32, from: usize, n: usize) -> Vec<[f32; 2]> {
        (from..from + n)
            .map(|i| {
                let s = (std::f64::consts::TAU * hz * i as f64 / f64::from(rate)).sin() as f32;
                [0.25 * s, -0.25 * s]
            })
            .collect()
    }

    #[test]
    fn resampling_keeps_a_tone_across_blocks() {
        for rate in [8_000, 11_025, 16_000, 22_050, 32_000, 44_100] {
            let mut r = Resampler::new(rate);
            let mut out = Vec::new();
            // One second, in blocks of odd sizes: the state carries across them.
            let mut from = 0;
            for n in [1usize, 7, 441, 2205, 100].iter().cycle() {
                let n = (*n).min(rate as usize - from);
                if n == 0 {
                    break;
                }
                r.process(&sine(1000.0, rate, from, n), &mut out);
                from += n;
            }
            // All of it but what the filter still holds: HALF input frames.
            let frames = out.len() / 2;
            let held = HALF * 48_000 / rate as usize;
            assert!(
                (48_000 - held - 2..=48_000 - held + 2).contains(&frames),
                "{rate}: {frames} frames"
            );
            // After the filter's start: the tone's amplitude, no click, a mirrored right channel.
            let left: Vec<f32> = out.iter().step_by(2).copied().collect();
            let steady = &left[1000..frames - 100];
            let peak = steady.iter().fold(0f32, |m, s| m.max(s.abs()));
            assert!((0.245..=0.255).contains(&peak), "{rate}: peak {peak}");
            let ups = steady
                .windows(2)
                .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
                .count();
            let hz = ups as f64 * 48_000.0 / steady.len() as f64;
            assert!((hz - 1000.0).abs() < 3.0, "{rate}: {hz} Hz");
            // Against the ideal sine at 48 kHz: small error everywhere.
            let worst = steady
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let t = (i + 1000) as f64 / 48_000.0;
                    let ideal = 0.25 * (std::f64::consts::TAU * 1000.0 * t).sin();
                    (f64::from(*s) - ideal).abs()
                })
                .fold(0f64, f64::max);
            assert!(worst < 0.01, "{rate}: off by {worst}");
            for (l, r) in out.chunks(2).map(|c| (c[0], c[1])) {
                assert!((l + r).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn draining_pushes_the_tail_out() {
        let mut r = Resampler::new(44_100);
        let mut out = Vec::new();
        r.process(&sine(1000.0, 44_100, 0, 441), &mut out);
        let before = out.len() / 2;
        r.drain(&mut out);
        // 441 frames at 44.1 kHz are 480 at 48 kHz, all of them out once drained.
        assert!(
            before < 480 && out.len() / 2 >= 480,
            "{before} {}",
            out.len() / 2
        );
    }
}
